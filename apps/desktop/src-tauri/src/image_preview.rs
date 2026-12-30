//! Desktop image IPC. Only the display copy is converted, never the synced representation.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits};
use std::io::{self, Cursor, Write};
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
static REMOTE_PULLS: Semaphore = Semaphore::const_new(2);

pub(super) async fn load(
    engine: &Arc<UniSyncEngine>,
    record: PasteRecord,
    kind: Preview,
    file_index: Option<usize>,
    on_pull: impl FnOnce(),
) -> Result<String, String> {
    let mut permit = PREVIEWS.acquire().await.map_err(|e| e.to_string())?;
    let item_id = record.id;
    let origin = record.origin_device_id;
    let (source, inline) = if let Some(index) = file_index {
        let local = engine.clone();
        let component = tokio::task::spawn_blocking(move || local.file_component(&record, index))
            .await
            .map_err(|e| e.to_string())?
            .ok_or(INVALID)?;
        (Some(component), None)
    } else {
        let image = record
            .representations
            .into_iter()
            .find(|rep| rep.rep_type == PasteType::Image)
            .ok_or("No image is available")?;
        (
            image.blob_ref.map(|b| (b.blob_hash, b.total_size_bytes)),
            image.inline_data,
        )
    };
    let size = source
        .map(|(_, size)| size)
        .or_else(|| inline.as_ref().map(|data| data.len() as u64))
        .ok_or("No image data is available")?;
    if size > MAX_SOURCE_BYTES as u64 {
        return Err(TOO_LARGE.into());
    }
    let bytes = if let Some((hash, _)) = source {
        let local = engine.clone();
        let cached = tokio::task::spawn_blocking(move || local.read_local_blob(hash, size))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        if let Some(bytes) = cached {
            bytes
        } else if !matches!(kind, Preview::Full) {
            return Err("Image is not downloaded on this device yet".into());
        } else {
            // A slow peer must never hold a slot needed by a local preview.
            drop(permit);
            let _transfer = REMOTE_PULLS.acquire().await.map_err(|e| e.to_string())?;
            let bytes = engine
                .pull_remote_blob(item_id, hash, size, Some(origin))
                .await
                .map_err(|e| e.to_string())?;
            on_pull();
            permit = PREVIEWS.acquire().await.map_err(|e| e.to_string())?;
            bytes
        }
    } else {
        inline.ok_or("No image data is available")?
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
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
pub(super) enum Preview {
    Thumbnail,
    Badge,
    Tile,
    Cached,
    Full,
}

fn image_error(error: ImageError) -> &'static str {
    match error {
        ImageError::Limits(_) => TOO_LARGE,
        _ => INVALID,
    }
}

// image-webp can seek beyond EOF and allocate the declared EXIF length on
// orientation(). Walk padded RIFF chunks and parse only a borrowed slice instead.
fn webp_orientation(bytes: &[u8]) -> Result<Option<Orientation>, &'static str> {
    let (header, mut chunks) = bytes.split_first_chunk::<12>().ok_or(INVALID)?;
    let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if &header[..4] != b"RIFF" || &header[8..] != b"WEBP" || size != bytes.len() - 8 {
        return Err(INVALID);
    }
    let mut orientation = None;
    while !chunks.is_empty() {
        let (header, rest) = chunks.split_first_chunk::<8>().ok_or(INVALID)?;
        let len = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        let payload = rest.get(..len).ok_or(INVALID)?;
        chunks = rest.get(len + (len & 1)..).ok_or(INVALID)?;
        if &header[..4] == b"EXIF" {
            let exif = payload.strip_prefix(b"Exif\0\0").unwrap_or(payload);
            orientation = Orientation::from_exif_chunk(exif);
        }
    }
    Ok(orientation)
}

// The TIFF decoder loads the first IFD before it accepts limits. Check every
// out-of-line value before it can reserve a vector based on the element count.
fn validate_tiff(bytes: &[u8], max_edge: u32) -> Result<(), &'static str> {
    let header = bytes.first_chunk::<8>().ok_or(INVALID)?;
    let little = match &header[..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return Err(INVALID),
    };
    let short = if little {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    let long = if little {
        u32::from_le_bytes
    } else {
        u32::from_be_bytes
    };
    let offset = long(header[4..].try_into().unwrap()) as usize;
    let (count, rest) = bytes
        .get(offset..)
        .and_then(|s| s.split_first_chunk::<2>())
        .ok_or(INVALID)?;
    let count = usize::from(short(*count));
    if offset < 8 || count == 0 || rest.len() < count * 12 + 4 {
        return Err(INVALID);
    }
    for entry in rest[..count * 12].as_chunks::<12>().0 {
        let tag = short([entry[0], entry[1]]);
        let ty = short([entry[2], entry[3]]);
        let elements = long(entry[4..8].try_into().unwrap()) as usize;
        let value = long(entry[8..12].try_into().unwrap());
        let unit = match ty {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 | 16..=18 => 8,
            _ => return Err(INVALID),
        };
        let len = elements.checked_mul(unit).ok_or(INVALID)?;
        if len > 4 && len > bytes.len().saturating_sub(value as usize) {
            return Err(INVALID);
        }
        // Strip/tile tables can contain one entry per row per plane. Other
        // decoder-consumed tags should be much smaller. ICC and XMP are opaque.
        if elements > 65_536 && !matches!(tag, 34675 | 700) {
            return Err(TOO_LARGE);
        }
        match tag {
            259 => {
                // JPEG-in-TIFF has an independent decoder with its own dimensions.
                if ty != 3 || elements != 1 || short([entry[8], entry[9]]) == 7 {
                    return Err(INVALID);
                }
            }
            256 | 257 | 322 | 323 => {
                let edge = match (ty, elements) {
                    (3, 1) => u32::from(short([entry[8], entry[9]])),
                    (4, 1) => value,
                    _ => return Err(INVALID),
                };
                if edge > max_edge {
                    return Err(TOO_LARGE);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn data_url(bytes: &[u8], kind: Preview) -> Result<String, &'static str> {
    // Keep the small IPC budget for automatic previews, but allow larger local sources.
    let (max_input, max_edge, max_alloc) = match kind {
        Preview::Thumbnail => (MAX_THUMBNAIL_BYTES, 1024, 4 * 1024 * 1024),
        Preview::Badge | Preview::Tile | Preview::Cached | Preview::Full => {
            (MAX_SOURCE_BYTES, 16_384, 128 * 1024 * 1024)
        }
    };
    // Leave room for PNG overhead even for incompressible RGBA previews.
    let (max_output, output_edge) = match kind {
        Preview::Thumbnail | Preview::Badge => (MAX_THUMBNAIL_BYTES, 120),
        Preview::Tile => (640 * 1024, 384),
        Preview::Cached => (MAX_CACHED_BYTES, 960),
        Preview::Full => (MAX_SOURCE_BYTES, max_edge),
    };
    if bytes.len() > max_input {
        return Err(TOO_LARGE);
    }

    // Older peers name even TIFF captures image-*.png. Neither that name nor the
    // declared MIME type is authoritative, including for inline WebP thumbnails.
    let format = image::guess_format(bytes).map_err(|_| INVALID)?;
    let webp_exif = match format {
        ImageFormat::WebP => webp_orientation(bytes)?,
        ImageFormat::Tiff => {
            validate_tiff(bytes, max_edge)?;
            None
        }
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Bmp => None,
        _ => return Err(INVALID),
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_edge);
    limits.max_image_height = Some(max_edge);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(image_error)?;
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
    if format == ImageFormat::Tiff {
        // TIFF holds the raw samples alongside the output (CMYK can exceed RGB).
        // Reserve the output first and leave room for compressed strips/tiles.
        let remaining = max_alloc - decoder.total_bytes();
        let sample_bytes = decoder.original_color_type().bits_per_pixel().div_ceil(8);
        let samples = u64::from(width) * u64::from(height) * u64::from(sample_bytes);
        if samples + bytes.len().min(64 * 1024) as u64 > remaining {
            return Err(TOO_LARGE);
        }
        limits.max_alloc = Some(remaining);
        decoder.set_limits(limits).map_err(image_error)?;
    }
    let passthrough = !matches!(format, ImageFormat::Tiff | ImageFormat::Bmp)
        && bytes.len() <= max_output
        && width.max(height) <= output_edge;
    let orientation = if passthrough {
        None
    } else if format == ImageFormat::WebP {
        webp_exif
    } else {
        Some(decoder.orientation().map_err(image_error)?)
    };
    let mut image = DynamicImage::from_decoder(decoder).map_err(image_error)?;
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
    let png = encode_png(image, max_output)?;
    Ok(encode(ImageFormat::Png, &png))
}

struct PngOutput {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl Write for PngOutput {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.exceeded || buf.len() > self.limit - self.bytes.len() {
            self.exceeded = true;
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode_png(image: DynamicImage, limit: usize) -> Result<Vec<u8>, &'static str> {
    let mut output = PngOutput {
        bytes: Vec::new(),
        limit,
        exceeded: false,
    };
    let encoder =
        PngEncoder::new_with_quality(&mut output, CompressionType::Default, FilterType::Adaptive);
    let color = image.color();
    let result = match (color.has_color(), color.has_alpha()) {
        (false, false) => image.into_luma8().write_with_encoder(encoder),
        (false, true) => image.into_luma_alpha8().write_with_encoder(encoder),
        (true, false) => image.into_rgb8().write_with_encoder(encoder),
        (true, true) => image.into_rgba8().write_with_encoder(encoder),
    };
    // The encoder can write IEND on drop, after returning its result.
    if output.exceeded {
        return Err(TOO_LARGE);
    }
    result.map_err(image_error)?;
    Ok(output.bytes)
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
    fn webp_orientation_is_borrowed_only_from_a_complete_chunk() {
        use image::{codecs::webp::WebPEncoder, ImageEncoder};
        let mut bytes = Vec::new();
        let mut encoder = WebPEncoder::new_lossless(&mut bytes);
        let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        encoder.set_exif_metadata(exif.to_vec()).unwrap();
        RgbaImage::new(2, 1).write_with_encoder(encoder).unwrap();
        assert_eq!(webp_orientation(&bytes), Ok(Some(Orientation::Rotate90)));
        // Cross the cached conversion threshold with a valid, padded ancillary chunk.
        bytes.extend_from_slice(b"JUNK");
        bytes.extend_from_slice(&(MAX_CACHED_BYTES as u32).to_le_bytes());
        bytes.resize(bytes.len() + MAX_CACHED_BYTES, 0);
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(
            decode_png(&data_url(&bytes, Preview::Cached).unwrap()).dimensions(),
            (1, 2)
        );
        let offset = bytes.windows(4).position(|w| w == b"EXIF").unwrap() + 4;
        bytes[offset..offset + 4].copy_from_slice(&size.to_le_bytes());
        assert_eq!(data_url(&bytes, Preview::Cached), Err(INVALID));
        assert_eq!(data_url(&bytes, Preview::Full), Err(INVALID));
    }

    fn tiff_entry(bytes: &mut [u8], tag: u16) -> &mut [u8] {
        assert_eq!(&bytes[..2], b"II");
        let offset = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        bytes[offset + 2..]
            .as_chunks_mut::<12>()
            .0
            .iter_mut()
            .find(|entry| entry[..2] == tag.to_le_bytes())
            .unwrap()
    }

    #[test]
    fn tiff_preflight_preserves_orientation_and_rejects_unsafe_directories() {
        let mut bytes = fixture(ImageFormat::Tiff);
        // Reuse the resolution unit entry (also a single SHORT) for orientation.
        let entry = tiff_entry(&mut bytes, 296);
        entry[..2].copy_from_slice(&274u16.to_le_bytes());
        entry[8..10].copy_from_slice(&6u16.to_le_bytes());
        assert_eq!(decode_png(&thumbnail(&bytes).unwrap()).dimensions(), (1, 2));
        tiff_entry(&mut bytes, 259)[8..10].copy_from_slice(&7u16.to_le_bytes());
        assert_eq!(validate_tiff(&bytes, 1024), Err(INVALID));
        assert!(thumbnail(&bytes).is_none());
        let mut bytes = fixture(ImageFormat::Tiff);
        let offsets = tiff_entry(&mut bytes, 273);
        offsets[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(validate_tiff(&bytes, 1024), Err(INVALID));
        let big_endian = b"MM\0*\0\0\0\x08\0\x01\x01\x03\0\x03\0\0\0\x01\0\x07\0\0\0\0\0\0";
        assert_eq!(validate_tiff(big_endian, 1024), Err(INVALID));
    }

    #[test]
    fn png_output_keeps_opaque_channels_and_enforces_the_limit_through_iend() {
        for image in [
            DynamicImage::new_rgb8(16, 8),
            DynamicImage::new_luma8(16, 8),
        ] {
            let png = encode_png(image.clone(), 1024).unwrap();
            assert_eq!(
                image::load_from_memory(&png).unwrap().color(),
                image.color()
            );
            assert_eq!(encode_png(image.clone(), png.len()).unwrap(), png);
            assert_eq!(encode_png(image, png.len() - 1), Err(TOO_LARGE));
        }
    }

    #[test]
    fn tiff_reserves_both_pixel_buffers_and_reports_decode_limits() {
        let mut bytes = fixture(ImageFormat::Tiff);
        for tag in [256, 257] {
            tiff_entry(&mut bytes, tag)[8..12].copy_from_slice(&1024u32.to_le_bytes());
        }
        assert_eq!(data_url(&bytes, Preview::Thumbnail), Err(TOO_LARGE));
        // A single oversized strip reaches the decoder's intermediate-buffer limit.
        let mut bytes = fixture(ImageFormat::Tiff);
        tiff_entry(&mut bytes, 279)[8..12].copy_from_slice(&(5u32 * 1024 * 1024).to_le_bytes());
        assert_eq!(data_url(&bytes, Preview::Thumbnail), Err(TOO_LARGE));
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
    async fn spilled_bundle_pages_keep_original_indexes_and_load_the_selected_image() {
        let (dir, engine) = test_engine("Gallery", PlatformKind::Windows).await;
        let jpeg = fixture(ImageFormat::Jpeg);
        let paths = (0..420)
            .map(|index| {
                let ext = if index % 2 == 0 { "txt" } else { "JPG" };
                let path = dir.path().join(format!("{index:04}-{}.{ext}", "a".repeat(170)));
                std::fs::write(&path, if index % 2 == 0 { &b"text"[..] } else { &jpeg }).unwrap();
                path
            })
            .collect();
        let record = engine
            .capture_local_files(paths, &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        assert!(record.representations.iter().any(|r| r.mime_type == unisync_core::SPILLED_MANIFEST_MIME));
        let page = engine.file_image_page(&record, 204, usize::MAX).unwrap();
        assert_eq!(page.total, 210);
        assert_eq!(page.entries.len(), 6);
        let last = &page.entries[5];
        assert_eq!(last.index, 419);
        assert!(last.relative_path.starts_with("0419-"));
        assert!(engine.file_image_page(&record, 210, 6).unwrap().entries.is_empty());
        assert_eq!(engine.file_image_page(&record, 0, usize::MAX).unwrap().entries.len(), 12);
        let image = load(&engine, record, Preview::Tile, Some(last.index), || panic!("unexpected pull"))
            .await
            .unwrap();
        assert_eq!(image, encode(ImageFormat::Jpeg, &jpeg));
        engine.shutdown();
    }

    #[test]
    fn compressed_images_still_respect_preview_pixel_limits() {
        let png = encode_png(DynamicImage::new_luma8(3840, 2160), MAX_CACHED_BYTES).unwrap();
        assert!(png.len() < MAX_THUMBNAIL_BYTES);
        for (preview, dims) in [(Preview::Cached, (960, 540)), (Preview::Tile, (384, 216)), (Preview::Badge, (120, 68))] {
            assert_eq!(decode_png(&data_url(&png, preview).unwrap()).dimensions(), dims);
        }
        assert_eq!(data_url(&png, Preview::Full).unwrap(), encode(ImageFormat::Png, &png));
    }

    #[tokio::test]
    async fn shared_images_open_individually_and_never_fetch_a_bundle_for_thumbnails() {
        let (dir, phone) = test_engine("Phone", PlatformKind::Android).await;
        let (_desktop_dir, desktop) = test_engine("Desktop", PlatformKind::MacOs).await;
        let offer = phone
            .start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap();
        desktop
            .pair_with_pin(phone.local_quic_addr(), &offer.pin6.unwrap())
            .await
            .unwrap();
        desktop
            .set_clipboard_download_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::TextOnly,
                    limit_bytes: 0,
                },
                false,
            )
            .unwrap();

        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(800, 400)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let files = [
            ("first.jpg", fixture(ImageFormat::Jpeg)),
            ("not-an-image.png", b"plain text".to_vec()),
            ("second.PNG", png.into_inner()),
        ];
        let paths = files
            .iter()
            .map(|(name, bytes)| {
                let path = dir.path().join(name);
                std::fs::write(&path, bytes).unwrap();
                path
            })
            .collect();
        let sent = phone
            .capture_local_files(paths, &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        let received = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(record) = desktop.storage().get_item(sent.id).unwrap() {
                    break record;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("receive file metadata");
        let manifest = &received.representations[0]
            .blob_ref
            .as_ref()
            .unwrap()
            .file_manifest;
        let index = |name: &str| manifest.iter().position(|e| e.relative_path == name);
        let first = index(files[0].0).unwrap();
        let page = phone.file_image_page(&sent, 1, 1).unwrap();
        assert_eq!(page.total, 3);
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].index, 1);
        let second = index(files[2].0).unwrap();
        let cached = |n| {
            load(&desktop, received.clone(), Preview::Tile, Some(n), || {
                panic!("automatic download")
            })
        };
        assert!(cached(first).await.is_err());
        assert!(cached(manifest.len()).await.is_err());
        assert!(load(&phone, sent.clone(), Preview::Tile, index(files[1].0), || {})
            .await
            .is_err());
        let full = load(&desktop, received.clone(), Preview::Full, Some(second), || {})
            .await
            .unwrap();
        assert_eq!(full, encode(ImageFormat::Png, &files[2].1));
        assert_eq!(
            decode_png(&cached(second).await.unwrap()).dimensions(),
            (384, 192)
        );
        assert!(cached(first).await.is_err());
        assert_eq!(
            load(&desktop, received.clone(), Preview::Full, Some(first), || {})
                .await
                .unwrap(),
            encode(ImageFormat::Jpeg, &files[0].1)
        );
        assert!(cached(first).await.unwrap().starts_with("data:image/jpeg;"));
        phone.shutdown();
        desktop.shutdown();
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

        for (format, suffix) in [
            (ImageFormat::Png, ".png"),
            (ImageFormat::Tiff, ".tiff"),
            (ImageFormat::Jpeg, ".jpg"),
        ] {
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
            assert!(blob.file_name.as_deref().unwrap().ends_with(suffix));
            let local = load(&mac, sent.clone(), Preview::Cached, None, || panic!("unexpected pull"))
                .await
                .unwrap();
            if format == ImageFormat::Jpeg {
                assert_eq!(local, encode(format, &bytes));
            } else {
                assert_eq!(decode_png(&local)[(1, 0)], Rgba([127, 128, 129, 64]));
            }
            assert!(load(&win, received.clone(), Preview::Cached, None, || panic!(
                "unexpected pull"
            ))
            .await
            .is_err());
            assert!(!win.bundle_available(blob));
            // Simulate a saturated transfer queue. A pending remote request must
            // release its local read permit before it waits for a transfer.
            let busy = REMOTE_PULLS.acquire_many(2).await.unwrap();
            tokio::select! {
                biased;
                _ = load(&win, received.clone(), Preview::Full, None, || {}) => panic!("unexpected transfer"),
                slots = tokio::time::timeout(Duration::from_secs(5), PREVIEWS.acquire_many(2)) => {
                    drop(slots.expect("local slots starved by remote pull").unwrap());
                }
            }
            drop(busy);
            let mut notified = false;
            let full = load(&win, received.clone(), Preview::Full, None, || notified = true)
                .await
                .unwrap();
            assert!(notified);
            assert_eq!(full, local);
            assert_eq!(
                load(&win, received.clone(), Preview::Full, None, || panic!(
                    "cache hit notified"
                ))
                .await
                .unwrap(),
                full
            );
            assert_eq!(
                load(&win, received.clone(), Preview::Cached, None, || panic!(
                    "unexpected pull"
                ))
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

            // Older peers named every capture .png, even when the original was TIFF or JPEG.
            if format != ImageFormat::Png {
                let mut legacy = received.clone();
                let blob = legacy.representations[0].blob_ref.as_mut().unwrap();
                blob.file_name = Some("image-1.png".into());
                assert_eq!(
                    load(&win, legacy, Preview::Cached, None, || panic!("unexpected pull"))
                        .await
                        .unwrap(),
                    local
                );
            }

            // Older inline records may also have an incorrect MIME type and no filename.
            let mut inline = received;
            let rep = &mut inline.representations[0];
            rep.blob_ref = None;
            rep.inline_data = Some(bytes);
            rep.mime_type = "application/octet-stream".into();
            assert_eq!(
                load(&win, inline, Preview::Cached, None, || panic!("unexpected pull"))
                    .await
                    .unwrap(),
                local
            );
        }
        mac.shutdown();
        win.shutdown();
    }
}
