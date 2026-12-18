//! Desktop image IPC. Only the display copy is converted, never the synced representation.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;
use std::sync::Arc;
use tokio::sync::Semaphore;
use unisync_core::UniSyncEngine;
use unisync_protocol::{PasteRecord, PasteType};

const MAX_SOURCE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHED_BYTES: usize = 4 * 1024 * 1024;
const MAX_THUMBNAIL_BYTES: usize = 64 * 1024;
const TOO_LARGE: &str = "This image exceeds the preview limit";
const INVALID: &str = "This image format cannot be previewed";

// History can request many visible rows at once. Bound concurrent reads and pixel buffers.
static PREVIEWS: Semaphore = Semaphore::const_new(2);

pub(super) async fn load(
    engine: &Arc<UniSyncEngine>,
    record: PasteRecord,
    cached_only: bool,
    on_pull: impl FnOnce(),
) -> Result<String, String> {
    let image = record
        .representations
        .into_iter()
        .find(|rep| rep.rep_type == PasteType::Image)
        .ok_or("No image is available")?;
    let permit = PREVIEWS.acquire().await.map_err(|e| e.to_string())?;
    let bytes = if let Some(blob) = image.blob_ref {
        if blob.total_size_bytes > MAX_SOURCE_BYTES as u64 {
            return Err(TOO_LARGE.into());
        }
        if cached_only {
            let engine = engine.clone();
            tokio::task::spawn_blocking(move || {
                engine.read_local_blob(blob.blob_hash, blob.total_size_bytes)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?
            .ok_or("Image is not downloaded on this device yet")?
        } else {
            let bytes = engine
                .pull_remote_blob(
                    record.id,
                    blob.blob_hash,
                    blob.total_size_bytes,
                    Some(record.origin_device_id),
                )
                .await
                .map_err(|e| e.to_string())?;
            on_pull();
            bytes
        }
    } else {
        image.inline_data.ok_or("No image data is available")?
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let kind = if cached_only {
            Preview::Cached
        } else {
            Preview::Full
        };
        data_url(&bytes, kind).map_err(String::from)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(super) fn thumbnail(bytes: &[u8]) -> Option<String> {
    // An invalid thumbnail mustn't suppress the UI's cached-image fallback.
    data_url(bytes, Preview::Thumbnail).ok()
}

#[derive(Clone, Copy)]
enum Preview {
    Thumbnail,
    Cached,
    Full,
}

fn data_url(bytes: &[u8], kind: Preview) -> Result<String, &'static str> {
    // Keep the small IPC budget for automatic previews, but allow larger local sources.
    let (max_input, max_edge, max_alloc) = match kind {
        Preview::Thumbnail => (MAX_THUMBNAIL_BYTES, 1024, 4 * 1024 * 1024),
        Preview::Cached | Preview::Full => (MAX_SOURCE_BYTES, 16_384, 128 * 1024 * 1024),
    };
    // Leave room for PNG overhead even for incompressible RGBA previews.
    let (max_output, output_edge) = match kind {
        Preview::Thumbnail => (MAX_THUMBNAIL_BYTES, 120),
        Preview::Cached => (MAX_CACHED_BYTES, 960),
        Preview::Full => (MAX_SOURCE_BYTES, max_edge),
    };
    if bytes.len() > max_input {
        return Err(TOO_LARGE);
    }

    // Older peers name even TIFF captures image-*.png. Neither that name nor the
    // declared MIME type is authoritative, including for inline WebP thumbnails.
    let format = image::guess_format(bytes).map_err(|_| INVALID)?;
    let convert = match format {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP => false,
        ImageFormat::Tiff | ImageFormat::Bmp => true,
        _ => return Err(INVALID),
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_edge);
    limits.max_image_height = Some(max_edge);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|error| match error {
        image::ImageError::Limits(_) => TOO_LARGE,
        _ => INVALID,
    })?;
    let (width, height) = decoder.dimensions();
    // Check the actual pixel allocation before from_decoder, including high bit
    // depths and the RGBA8 conversion of highly compressed grayscale images.
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > max_alloc / 4
        || decoder.total_bytes() > max_alloc
    {
        return Err(TOO_LARGE);
    }
    let passthrough = !convert && bytes.len() <= max_output;
    let orientation = if passthrough {
        None
    } else {
        decoder.orientation().ok()
    };
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
    if passthrough {
        // Preserve the native format (including animation and color profiles).
        drop(image);
        return Ok(encode(format, bytes));
    }

    if width.max(height) > output_edge {
        image = image.thumbnail(output_edge, output_edge);
    }
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    let mut png = Vec::new();
    image
        .into_rgba8()
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|_| INVALID)?;
    if png.len() > max_output {
        return Err(TOO_LARGE);
    }
    Ok(encode(ImageFormat::Png, &png))
}

fn encode(format: ImageFormat, bytes: &[u8]) -> String {
    let mut url = format!("data:{};base64,", format.to_mime_type());
    B64.encode_string(bytes, &mut url);
    url
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_engine;
    use image::{Rgba, RgbaImage};
    use std::time::Duration;
    use unisync_core::{ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardProbe};
    use unisync_protocol::{PairingMode, PlatformKind};

    fn fixture(format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let image = RgbaImage::from_raw(2, 1, vec![1, 2, 3, 255, 127, 128, 129, 64]).unwrap();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    fn decode_png(url: &str) -> RgbaImage {
        let payload = url.strip_prefix("data:image/png;base64,").unwrap();
        let bytes = B64.decode(payload).unwrap();
        image::load_from_memory_with_format(&bytes, ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    }

    #[test]
    fn thumbnails_use_their_own_format_and_reject_invalid_or_oversize_data() {
        for format in [
            ImageFormat::Png,
            ImageFormat::WebP,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
        ] {
            let bytes = fixture(format);
            assert_eq!(thumbnail(&bytes).unwrap(), encode(format, &bytes));
        }
        let tiff = fixture(ImageFormat::Tiff);
        let pixels = decode_png(&thumbnail(&tiff).unwrap());
        assert_eq!(pixels.dimensions(), (2, 1));
        assert_eq!(pixels[(1, 0)], Rgba([127, 128, 129, 64]));
        assert!(thumbnail(&vec![0; MAX_THUMBNAIL_BYTES + 1]).is_none());
        assert!(thumbnail(b"\x89PNG\r\n\x1a\ncorrupt").is_none());
    }

    #[test]
    fn rejects_unsupported_corrupt_and_excessive_pixel_buffers_before_rendering() {
        for bytes in [
            b"<svg/>".as_slice(),
            b"II*\0\xff\xff\xff\xff",
            b"\x89PNG\r\n\x1a\n",
        ] {
            assert!(data_url(bytes, Preview::Full).is_err());
        }
        let mut bmp = fixture(ImageFormat::Bmp);
        assert_eq!(
            decode_png(&data_url(&bmp, Preview::Full).unwrap()).dimensions(),
            (2, 1)
        );
        // Both axes fit the dimension limit, but the actual header requests 64 Mpixels.
        bmp[18..22].copy_from_slice(&8192u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&8192u32.to_le_bytes());
        assert_eq!(data_url(&bmp, Preview::Full), Err(TOO_LARGE));
        bmp[18..22].copy_from_slice(&16385u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(data_url(&bmp, Preview::Cached), Err(TOO_LARGE));
    }

    #[test]
    fn cached_preview_bounds_large_png_without_downscaling_full_size() {
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        let mut png = Vec::new();
        let encoder = PngEncoder::new_with_quality(
            &mut png,
            CompressionType::Uncompressed,
            FilterType::NoFilter,
        );
        RgbaImage::from_pixel(1536, 768, Rgba([120, 88, 57, 128]))
            .write_with_encoder(encoder)
            .unwrap();
        assert!(png.len() > MAX_CACHED_BYTES);
        let cached = data_url(&png, Preview::Cached).unwrap();
        let pixels = decode_png(&cached);
        assert_eq!(pixels.dimensions(), (960, 480));
        assert_eq!(pixels[(0, 0)], Rgba([120, 88, 57, 128]));
        assert_eq!(
            data_url(&png, Preview::Full).unwrap(),
            encode(ImageFormat::Png, &png)
        );
    }

    #[tokio::test]
    async fn mac_to_windows_preview_preserves_local_and_received_images() {
        let (_mac_dir, mac) = test_engine("Preview sender", PlatformKind::MacOs).await;
        let (_win_dir, win) = test_engine("Preview receiver", PlatformKind::Windows).await;
        let offer = mac.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
        win.pair_with_pin(mac.local_quic_addr(), &offer.pin6.unwrap())
            .await
            .unwrap();
        win.set_clipboard_download_policy(
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::TextOnly,
                limit_bytes: 0,
            },
            false,
        )
        .unwrap();

        for format in [ImageFormat::Png, ImageFormat::Tiff] {
            let bytes = fixture(format);
            let sent = mac
                .capture_local_image(
                    bytes.clone(),
                    format.to_mime_type().into(),
                    Some(2),
                    Some(1),
                    None,
                    &ClipboardProbe::default(),
                )
                .await
                .unwrap()
                .unwrap();
            let received = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if let Some(record) = win.storage().get_item(sent.id).unwrap() {
                        break record;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .expect("receive image metadata");
            let blob = received.representations[0].blob_ref.as_ref().unwrap();
            assert!(blob.file_name.as_deref().unwrap().ends_with(".png"));
            let local = load(&mac, sent.clone(), true, || panic!("unexpected pull"))
                .await
                .unwrap();
            assert_eq!(decode_png(&local)[(1, 0)], Rgba([127, 128, 129, 64]));
            assert!(
                load(&win, received.clone(), true, || panic!("unexpected pull"))
                    .await
                    .is_err()
            );
            assert!(!win.bundle_available(blob));
            let full = load(&win, received.clone(), false, || {}).await.unwrap();
            assert_eq!(full, local);
            assert_eq!(
                load(&win, received.clone(), true, || panic!("unexpected pull"))
                    .await
                    .unwrap(),
                local
            );
            assert_eq!(win.blob_store().get_bytes(&blob.blob_hash).unwrap(), bytes);
            assert_eq!(
                win.storage()
                    .get_item(sent.id)
                    .unwrap()
                    .unwrap()
                    .representations,
                sent.representations
            );

            // Older inline records may also have an incorrect MIME type and no filename.
            let mut inline = received;
            let rep = &mut inline.representations[0];
            rep.blob_ref = None;
            rep.inline_data = Some(bytes);
            rep.mime_type = "application/octet-stream".into();
            assert_eq!(
                load(&win, inline, true, || panic!("unexpected pull"))
                    .await
                    .unwrap(),
                local
            );
        }
        mac.shutdown();
        win.shutdown();
    }
}
