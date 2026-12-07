//! Pure-Rust clipboard media codec, format sniffing, DIB/BMP conversion, and rich-format
//! capture fidelity helpers for Windows.
//!
//! Compiled unconditionally across platforms so native-byte roundtrips and capture-fidelity
//! regressions run in unit tests without touching the live OS clipboard.

use image::{DynamicImage, GenericImageView, ImageFormat};
use std::io::Cursor;

/// Supported clipboard image formats exchanged across Windows, macOS, and other peers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardImageFormat {
    Png,
    Bmp,
    Tiff,
    Jpeg,
}

impl ClipboardImageFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Bmp => "image/bmp",
            Self::Tiff => "image/tiff",
            Self::Jpeg => "image/jpeg",
        }
    }

    pub fn from_mime(mime: &str) -> Option<Self> {
        let lower = mime.trim().to_ascii_lowercase();
        match lower.as_str() {
            "image/png" | "public.png" | "png" => Some(Self::Png),
            "image/bmp" | "image/x-ms-bmp" | "image/x-bmp" | "com.microsoft.bmp" | "public.bmp"
            | "bmp" => Some(Self::Bmp),
            "image/tiff" | "image/tif" | "public.tiff" | "tiff" => Some(Self::Tiff),
            "image/jpeg" | "image/jpg" | "public.jpeg" | "jpeg" | "jfif" => Some(Self::Jpeg),
            _ => None,
        }
    }

    fn to_image_format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Bmp => ImageFormat::Bmp,
            Self::Tiff => ImageFormat::Tiff,
            Self::Jpeg => ImageFormat::Jpeg,
        }
    }
}

/// Verified image payload ready for `UniSyncEngine::capture_local_image`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedImagePayload {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Verified, MIME-correct Win32 clipboard image representations prepared BEFORE calling
/// `OpenClipboard` / `EmptyClipboard`, ensuring fetch or decode failures never destructively
/// replace the existing clipboard contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedWindowsImageWrite {
    pub source_format: ClipboardImageFormat,
    pub width: u32,
    pub height: u32,
    /// Valid PNG bytes for registered clipboard format `"PNG"`.
    pub png_bytes: Vec<u8>,
    /// Valid Win32 DIB bytes (BMP without 14-byte `BITMAPFILEHEADER`) for `CF_DIB`.
    pub dib_bytes: Vec<u8>,
    /// Original JPEG bytes when source is JPEG (for registered `"JFIF"` / `"image/jpeg"`).
    pub jpeg_bytes: Option<Vec<u8>>,
    /// Original TIFF bytes when source is TIFF (for standard Win32 `CF_TIFF`).
    pub tiff_bytes: Option<Vec<u8>>,
}

/// Sniffs the true image format strictly from magic bytes (never trusting mismatched labels).
pub fn sniff_image_format(bytes: &[u8]) -> Option<ClipboardImageFormat> {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ClipboardImageFormat::Png)
    } else if bytes.len() >= 54 && bytes.starts_with(b"BM") {
        Some(ClipboardImageFormat::Bmp)
    } else if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some(ClipboardImageFormat::Jpeg)
    } else if bytes.len() >= 8 && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")) {
        Some(ClipboardImageFormat::Tiff)
    } else {
        None
    }
}

/// Trims trailing Win32 `GlobalSize` heap padding after the PNG `IEND` chunk.
pub fn trim_png_trailing_padding(bytes: &[u8]) -> &[u8] {
    if bytes.len() < 8 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return bytes;
    }
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let Some(next) = pos
            .checked_add(12)
            .and_then(|v| v.checked_add(len))
        else {
            return bytes;
        };
        if next > bytes.len() {
            return bytes;
        }
        if chunk_type == b"IEND" {
            return &bytes[..next];
        }
        pos = next;
    }
    bytes
}

/// Computes the expected byte offset from the start of a DIB (`BITMAPINFOHEADER` / V4 / V5)
/// to the start of its pixel array, including `BI_BITFIELDS` / `BI_ALPHABITFIELDS` masks and
/// color palette entries.
fn expected_dib_pixel_offset(dib: &[u8]) -> Option<usize> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]) as usize;
    if header_size < 40 || header_size > dib.len() {
        return None;
    }
    let bpp = u16::from_le_bytes([dib[14], dib[15]]);
    let compression = u32::from_le_bytes([dib[16], dib[17], dib[18], dib[19]]);
    let colors_used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]) as usize;

    // For BITMAPINFOHEADER (40 bytes), BI_BITFIELDS (3) appends 3 DWORD color masks (12 bytes)
    // and BI_ALPHABITFIELDS (6) appends 4 DWORD color masks (16 bytes). V4/V5 headers already
    // include these masks inside `header_size`.
    let mask_bytes: usize = if header_size == 40 {
        match compression {
            3 => 12,
            6 => 16,
            _ => 0,
        }
    } else {
        0
    };

    let palette_entries: usize = if colors_used > 0 {
        colors_used
    } else if bpp > 0 && bpp <= 8 {
        1usize << bpp
    } else {
        0
    };

    let palette_bytes = palette_entries.checked_mul(4)?;
    let offset = header_size
        .checked_add(mask_bytes)?
        .checked_add(palette_bytes)?;
    if offset > dib.len() {
        return None;
    }
    Some(offset)
}

/// Wraps raw Win32 `CF_DIB` or `CF_DIBV5` bytes into a complete BMP file (`BITMAPFILEHEADER` + DIB).
pub fn parse_dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let dib_pixel_offset = expected_dib_pixel_offset(dib)?;
    let pixel_offset = 14usize.checked_add(dib_pixel_offset)?;
    let file_size = 14usize.checked_add(dib.len())?;
    let pixel_offset_u32 = u32::try_from(pixel_offset).ok()?;
    let file_size_u32 = u32::try_from(file_size).ok()?;

    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size_u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_offset_u32.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

/// Extracts raw `CF_DIB` bytes from a standard BMP file if its `bfOffBits` matches contiguous
/// DIB layout (no gap between header/palette and pixels).
pub fn extract_standard_dib_from_bmp(bmp: &[u8]) -> Option<Vec<u8>> {
    if bmp.len() < 14 + 40 || !bmp.starts_with(b"BM") {
        return None;
    }
    let bf_off_bits = u32::from_le_bytes([bmp[10], bmp[11], bmp[12], bmp[13]]) as usize;
    let dib = &bmp[14..];
    let expected = 14usize.checked_add(expected_dib_pixel_offset(dib)?)?;
    if bf_off_bits != expected || bf_off_bits > bmp.len() {
        return None;
    }
    Some(dib.to_vec())
}

/// Validates and decodes captured image bytes (BMP/PNG/TIFF/JPEG), enforcing MIME accuracy
/// from the actual bytes and extracting exact pixel dimensions.
pub fn decode_and_normalize_captured_image(raw: &[u8]) -> Option<CapturedImagePayload> {
    let format = sniff_image_format(raw)?;
    let clean = match format {
        ClipboardImageFormat::Png => trim_png_trailing_padding(raw),
        _ => raw,
    };
    let decoded = image::load_from_memory_with_format(clean, format.to_image_format()).ok()?;
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    Some(CapturedImagePayload {
        bytes: clean.to_vec(),
        mime_type: format.mime_type().to_string(),
        width: Some(width),
        height: Some(height),
    })
}

fn encode_image_bytes(img: &DynamicImage, fmt: ImageFormat) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, fmt)
        .map_err(|e| format!("failed to encode {fmt:?}: {e}"))?;
    Ok(out.into_inner())
}

/// Prepares all MIME-correct Win32 clipboard formats for an outbound image write.
///
/// Must be called BEFORE `OpenClipboard` / `EmptyClipboard` so any corrupt/unrecognized
/// payload fails cleanly without wiping the existing Windows clipboard.
pub fn prepare_windows_image_write(
    raw_bytes: &[u8],
    declared_mime: &str,
) -> Result<PreparedWindowsImageWrite, String> {
    if raw_bytes.is_empty() {
        return Err("image payload is empty".into());
    }

    let source_format = sniff_image_format(raw_bytes).ok_or_else(|| {
        format!(
            "image payload does not match supported BMP/PNG/TIFF/JPEG signatures (declared={declared_mime:?})"
        )
    })?;

    let clean = match source_format {
        ClipboardImageFormat::Png => trim_png_trailing_padding(raw_bytes),
        _ => raw_bytes,
    };

    let decoded = image::load_from_memory_with_format(clean, source_format.to_image_format())
        .map_err(|e| format!("failed to decode {} image: {e}", source_format.mime_type()))?;
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 {
        return Err("decoded image has zero dimensions".into());
    }

    // Preserve exact lossless PNG bytes when source is PNG; otherwise transcode to valid PNG
    // so PNG-preferring Win32/Electron/Chromium apps always receive genuine PNG bytes.
    let png_bytes = if source_format == ClipboardImageFormat::Png {
        clean.to_vec()
    } else {
        encode_image_bytes(&decoded, ImageFormat::Png)?
    };

    // Always provide a valid CF_DIB representation so every native Win32 app can paste.
    let dib_bytes = if source_format == ClipboardImageFormat::Bmp {
        match extract_standard_dib_from_bmp(clean) {
            Some(dib) => dib,
            None => {
                let bmp = encode_image_bytes(&decoded, ImageFormat::Bmp)?;
                extract_standard_dib_from_bmp(&bmp)
                    .ok_or_else(|| "failed to extract CF_DIB from encoded BMP".to_string())?
            }
        }
    } else {
        let bmp = encode_image_bytes(&decoded, ImageFormat::Bmp)?;
        extract_standard_dib_from_bmp(&bmp)
            .ok_or_else(|| "failed to extract CF_DIB from encoded BMP".to_string())?
    };

    let jpeg_bytes = (source_format == ClipboardImageFormat::Jpeg).then(|| clean.to_vec());
    let tiff_bytes = (source_format == ClipboardImageFormat::Tiff).then(|| clean.to_vec());

    Ok(PreparedWindowsImageWrite {
        source_format,
        width,
        height,
        png_bytes,
        dib_bytes,
        jpeg_bytes,
        tiff_bytes,
    })
}

/// Trims Win32 `GlobalSize` trailing NUL padding from `Rich Text Format` bytes.
pub fn trim_rtf_nul_padding(mut raw: Vec<u8>) -> Option<Vec<u8>> {
    if let Some(pos) = raw.iter().position(|&b| b == 0) {
        raw.truncate(pos);
    }
    if raw.is_empty() {
        None
    } else {
        Some(raw)
    }
}

/// Ensures Win32 `Rich Text Format` bytes carry a single NUL terminator.
pub fn encode_win32_rtf(rtf: &[u8]) -> Vec<u8> {
    let trimmed = match rtf.iter().position(|&b| b == 0) {
        Some(pos) => &rtf[..pos],
        None => rtf,
    };
    let mut out = Vec::with_capacity(trimmed.len() + 1);
    out.extend_from_slice(trimmed);
    out.push(0);
    out
}

/// Returns true when an HTML fragment is purely an image wrapper (e.g., Chrome/Edge/Safari
/// "Copy Image" putting `<img src="..."/>` with no visible text outside tags).
pub fn is_image_wrapper_html(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("<img") {
        return false;
    }
    // Strip all HTML tags and check whether any visible non-whitespace text remains.
    let mut stripped = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }
    let cleaned = stripped
        .replace("&nbsp;", " ")
        .replace("&#160;", " ");
    cleaned.trim().is_empty()
}

/// Selected capture dispatch kind for a multi-representation clipboard snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureSelection {
    Files,
    Image,
    RichText,
    Empty,
}

/// Chooses the highest-fidelity representation when a clipboard carries multiple formats.
///
/// - Files win when present.
/// - Rich formatted text (Office/Word/Excel/OneNote/browsers with `text` + `HTML`/`RTF`
///   and a companion `CF_DIB`/`PNG` preview) stays `RichText` instead of losing formatting
///   as a raster image.
/// - Browser "Copy Image" (which puts `PNG`/`DIB` + `<img src="...">` HTML wrapper with no
///   plain text) stays `Image`.
/// - HTML-only or RTF-only copies without `CF_UNICODETEXT` are preserved as `RichText`.
pub fn select_capture_kind(
    has_files: bool,
    image_mime: Option<&str>,
    plain_text: Option<&str>,
    html: Option<&str>,
    has_rtf: bool,
) -> CaptureSelection {
    if has_files {
        return CaptureSelection::Files;
    }

    let has_plain = plain_text.is_some_and(|s| !s.is_empty());
    let has_html = html.is_some_and(|s| !s.trim().is_empty());
    let has_rich = has_html || has_rtf;
    let has_text_like = has_plain || has_rich;

    if let Some(mime) = image_mime {
        if !has_text_like {
            return CaptureSelection::Image;
        }
        // Browser "Copy Image": image + `<img ...>` HTML wrapper with no plain text or RTF.
        if !has_plain && !has_rtf && html.is_some_and(is_image_wrapper_html) {
            return CaptureSelection::Image;
        }
        // Rich text (Word/Excel/PowerPoint/OneNote/browser text selection) with companion bitmap.
        if has_rich {
            return CaptureSelection::RichText;
        }
        // Image + plain text only (e.g. image URL or alt text alongside PNG/JPEG vs fallback DIB).
        if matches!(mime, "image/png" | "image/jpeg") {
            return CaptureSelection::Image;
        }
        return CaptureSelection::RichText;
    }

    if has_text_like {
        CaptureSelection::RichText
    } else {
        CaptureSelection::Empty
    }
}

/// Prepared plain/HTML/RTF representations for a non-image, non-file Windows clipboard write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedTextWrite {
    pub plain: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<Vec<u8>>,
}

/// Extracts exact text, HTML, and RTF representations from a `PasteRecord` without leaking
/// synthetic fallback filenames (e.g., `image-123.png`) onto the text clipboard.
pub fn prepare_text_write(
    rec: &unisync_protocol::PasteRecord,
    plain_text_only: bool,
) -> Result<PreparedTextWrite, String> {
    use unisync_protocol::PasteType;

    let mut plain: Option<String> = None;
    let mut html: Option<String> = None;
    let mut rtf: Option<Vec<u8>> = None;

    for rep in &rec.representations {
        let Some(bytes) = &rep.inline_data else {
            continue;
        };
        match rep.rep_type {
            PasteType::Text | PasteType::Url | PasteType::Color if plain.is_none() => {
                plain = String::from_utf8(bytes.clone()).ok();
            }
            PasteType::Html if !plain_text_only && html.is_none() => {
                html = String::from_utf8(bytes.clone()).ok();
            }
            PasteType::Rtf if !plain_text_only && rtf.is_none() => {
                rtf = trim_rtf_nul_padding(bytes.clone());
            }
            _ => {}
        }
    }

    if plain.is_none() && (plain_text_only || (html.is_none() && rtf.is_none())) {
        if rec.primary_type == PasteType::Image {
            // For image plain-text paste (e.g. Copy OCR text), only use OCR text, never fake filename.
            plain = rec.ocr_text.clone().filter(|s| !s.is_empty());
        } else {
            plain = rec.plain_text_preview().filter(|s| !s.is_empty());
        }
    }

    if plain.is_none() && html.is_none() && rtf.is_none() {
        return Err("record contains no writable text, HTML, or RTF representation".into());
    }

    Ok(PreparedTextWrite { plain, html, rtf })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb, Rgba};
    use unisync_protocol::{BlobRef, DeviceId, HlcTimestamp, PasteRecord, PasteRepresentation, PasteType};
    use uuid::Uuid;

    fn sample_rgb_image() -> DynamicImage {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(4, 3, |x, y| {
            Rgb([(x * 60) as u8, (y * 80) as u8, ((x + y) * 30) as u8])
        });
        DynamicImage::ImageRgb8(img)
    }

    fn sample_rgba_image() -> DynamicImage {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(4, 3, |x, y| {
            Rgba([
                (x * 60) as u8,
                (y * 80) as u8,
                ((x + y) * 30) as u8,
                if (x + y) % 2 == 0 { 255 } else { 128 },
            ])
        });
        DynamicImage::ImageRgba8(img)
    }

    fn encode(img: &DynamicImage, fmt: ImageFormat) -> Vec<u8> {
        encode_image_bytes(img, fmt).expect("encode fixture")
    }

    #[test]
    fn roundtrip_png_bmp_tiff_jpeg_both_directions_mime_correct() {
        let rgb = sample_rgb_image();
        let cases = [
            (ClipboardImageFormat::Png, encode(&rgb, ImageFormat::Png)),
            (ClipboardImageFormat::Bmp, encode(&rgb, ImageFormat::Bmp)),
            (ClipboardImageFormat::Tiff, encode(&rgb, ImageFormat::Tiff)),
            (ClipboardImageFormat::Jpeg, encode(&rgb, ImageFormat::Jpeg)),
        ];

        for (expected_fmt, raw) in cases {
            // Capture direction: sniffing, MIME, and dimensions
            let captured = decode_and_normalize_captured_image(&raw)
                .unwrap_or_else(|| panic!("capture failed for {expected_fmt:?}"));
            assert_eq!(captured.mime_type, expected_fmt.mime_type());
            assert_eq!(captured.width, Some(4));
            assert_eq!(captured.height, Some(3));

            // Outbound write direction: even if declared MIME is wrong, output slots are MIME-correct
            let prepared = prepare_windows_image_write(&raw, "application/octet-stream")
                .unwrap_or_else(|e| panic!("prepare failed for {expected_fmt:?}: {e}"));
            assert_eq!(prepared.source_format, expected_fmt);
            assert_eq!(prepared.width, 4);
            assert_eq!(prepared.height, 3);

            // PNG slot always holds valid PNG bytes
            assert_eq!(sniff_image_format(&prepared.png_bytes), Some(ClipboardImageFormat::Png));
            let dec_png = image::load_from_memory_with_format(&prepared.png_bytes, ImageFormat::Png)
                .expect("valid PNG slot");
            assert_eq!(dec_png.dimensions(), (4, 3));

            // CF_DIB slot always wraps cleanly back into a valid decodable BMP
            let roundtrip_bmp = parse_dib_to_bmp(&prepared.dib_bytes).expect("wrap CF_DIB as BMP");
            assert_eq!(sniff_image_format(&roundtrip_bmp), Some(ClipboardImageFormat::Bmp));
            let dec_bmp = image::load_from_memory_with_format(&roundtrip_bmp, ImageFormat::Bmp)
                .expect("valid CF_DIB slot");
            assert_eq!(dec_bmp.dimensions(), (4, 3));

            // Source-specific native slots are present and exact
            match expected_fmt {
                ClipboardImageFormat::Png => {
                    assert_eq!(prepared.png_bytes, raw, "PNG passthrough must be lossless");
                    assert!(prepared.jpeg_bytes.is_none());
                    assert!(prepared.tiff_bytes.is_none());
                }
                ClipboardImageFormat::Jpeg => {
                    assert_eq!(prepared.jpeg_bytes.as_deref(), Some(raw.as_slice()));
                    assert!(prepared.tiff_bytes.is_none());
                }
                ClipboardImageFormat::Tiff => {
                    assert_eq!(prepared.tiff_bytes.as_deref(), Some(raw.as_slice()));
                    assert!(prepared.jpeg_bytes.is_none());
                }
                ClipboardImageFormat::Bmp => {
                    assert!(prepared.jpeg_bytes.is_none());
                    assert!(prepared.tiff_bytes.is_none());
                }
            }
        }
    }

    #[test]
    fn rgba_png_to_cf_dib_roundtrip_and_png_heap_padding_trimmed() {
        let rgba = sample_rgba_image();
        let mut padded_png = encode(&rgba, ImageFormat::Png);
        let exact_len = padded_png.len();
        padded_png.extend_from_slice(&[0u8; 16]); // simulate Win32 GlobalSize rounding

        let captured = decode_and_normalize_captured_image(&padded_png).expect("capture padded png");
        assert_eq!(captured.bytes.len(), exact_len);
        assert_eq!(captured.mime_type, "image/png");
        assert_eq!(captured.width, Some(4));
        assert_eq!(captured.height, Some(3));

        let prepared = prepare_windows_image_write(&captured.bytes, "image/png").expect("prepare");
        let bmp = parse_dib_to_bmp(&prepared.dib_bytes).expect("CF_DIB -> BMP");
        let dec = image::load_from_memory_with_format(&bmp, ImageFormat::Bmp).expect("decode BMP");
        assert_eq!(dec.dimensions(), (4, 3));
    }

    #[test]
    fn dib_with_bi_bitfields_accounts_for_12_byte_masks() {
        // Construct a minimal 2x1 32bpp BITMAPINFOHEADER (40 bytes) with BI_BITFIELDS (3) + 12-byte masks
        let mut dib = vec![0u8; 40 + 12 + 8];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes()); // biSize = 40
        dib[4..8].copy_from_slice(&2i32.to_le_bytes()); // biWidth = 2
        dib[8..12].copy_from_slice(&1i32.to_le_bytes()); // biHeight = 1
        dib[12..14].copy_from_slice(&1u16.to_le_bytes()); // biPlanes = 1
        dib[14..16].copy_from_slice(&32u16.to_le_bytes()); // biBitCount = 32
        dib[16..20].copy_from_slice(&3u32.to_le_bytes()); // biCompression = BI_BITFIELDS
        // RGB masks (BGRA layout: R=0x00FF0000, G=0x0000FF00, B=0x000000FF)
        dib[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        dib[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        dib[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        // Pixel 0 = red (0x00FF0000), Pixel 1 = blue (0x000000FF)
        dib[52..56].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        dib[56..60].copy_from_slice(&0x0000_00FFu32.to_le_bytes());

        let bmp = parse_dib_to_bmp(&dib).expect("BI_BITFIELDS DIB should wrap cleanly");
        let bf_off_bits = u32::from_le_bytes([bmp[10], bmp[11], bmp[12], bmp[13]]);
        assert_eq!(bf_off_bits, 14 + 40 + 12);

        let decoded = image::load_from_memory_with_format(&bmp, ImageFormat::Bmp)
            .expect("BI_BITFIELDS BMP must decode cleanly")
            .to_rgb8();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 0, 255]);
    }

    #[test]
    fn corrupt_and_empty_image_writes_fail_before_clipboard_touch() {
        assert!(prepare_windows_image_write(b"", "image/png").is_err());
        assert!(prepare_windows_image_write(b"not an image", "image/png").is_err());
        // Valid PNG magic header followed by truncated/corrupt garbage
        let corrupt_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDRcorrupt";
        assert!(prepare_windows_image_write(corrupt_png, "image/png").is_err());
        assert!(decode_and_normalize_captured_image(corrupt_png).is_none());
        // Valid JPEG magic header followed by garbage
        let corrupt_jpeg = b"\xFF\xD8\xFF\xE0\x00\x02broken";
        assert!(prepare_windows_image_write(corrupt_jpeg, "image/jpeg").is_err());
        // Valid TIFF magic header followed by garbage
        let corrupt_tiff = b"II*\0\xFF\xFF\xFF\xFF";
        assert!(prepare_windows_image_write(corrupt_tiff, "image/tiff").is_err());
    }

    #[test]
    fn rtf_nul_trimming_and_encoding_fidelity() {
        let raw_padded = b"{\\rtf1\\ansi Hello}\\0\0\0\0".to_vec();
        let trimmed = trim_rtf_nul_padding(raw_padded).expect("trimmed rtf");
        assert_eq!(trimmed, b"{\\rtf1\\ansi Hello}\\0");
        let encoded = encode_win32_rtf(&trimmed);
        assert_eq!(encoded, b"{\\rtf1\\ansi Hello}\\0\0");
        assert!(trim_rtf_nul_padding(vec![0, 0, 0]).is_none());
    }

    #[test]
    fn capture_selection_preserves_rich_formats_and_browser_copy_image() {
        // Word/Excel rich text with companion CF_DIB preview -> RichText
        assert_eq!(
            select_capture_kind(
                false,
                Some("image/bmp"),
                Some("Budget Q4"),
                Some("<table><tr><td>Budget Q4</td></tr></table>"),
                true,
            ),
            CaptureSelection::RichText
        );

        // Chrome/Edge "Copy Image" (PNG + `<img src="...">` HTML wrapper, no plain text) -> Image
        assert_eq!(
            select_capture_kind(
                false,
                Some("image/png"),
                None,
                Some("<img src=\"https://example.com/photo.png\" alt=\"photo\"/>"),
                false,
            ),
            CaptureSelection::Image
        );

        // HTML-only copy without CF_UNICODETEXT -> RichText (never dropped!)
        assert_eq!(
            select_capture_kind(false, None, None, Some("<b>Bold only</b>"), false),
            CaptureSelection::RichText
        );

        // RTF-only copy without CF_UNICODETEXT -> RichText (never dropped!)
        assert_eq!(
            select_capture_kind(false, None, None, None, true),
            CaptureSelection::RichText
        );

        // Plain screenshot BMP (CF_DIB only) -> Image
        assert_eq!(
            select_capture_kind(false, Some("image/bmp"), None, None, false),
            CaptureSelection::Image
        );
    }

    #[test]
    fn prepare_text_write_does_not_leak_image_filename_as_plain_text() {
        let dev = DeviceId::from_ed25519_pub(&[1u8; 32]);
        let hlc = HlcTimestamp::new(1000, 0, dev);
        let img_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Image,
            content_hash: [2u8; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Image,
                mime_type: "image/png".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: [2u8; 32],
                    total_size_bytes: 128,
                    file_name: Some("image-1000.png".into()),
                    image_width: Some(4),
                    image_height: Some(3),
                    thumbnail_bytes: None,
                    file_manifest: Vec::new(),
                }),
                size_bytes: 128,
            }],
            source_app_id: None,
            source_app_name: None,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: 128,
            expires_at_ms: None,
            relay_seen: Vec::new(),
        };

        // Without OCR text, plain_text_only on an image must error rather than pasting "image-1000.png"
        assert!(prepare_text_write(&img_rec, true).is_err());

        // With OCR text, plain_text_only writes the OCR text
        let mut with_ocr = img_rec.clone();
        with_ocr.ocr_text = Some("Invoice #42".into());
        let prepared = prepare_text_write(&with_ocr, true).expect("OCR plain text");
        assert_eq!(prepared.plain.as_deref(), Some("Invoice #42"));
        assert!(prepared.html.is_none());
        assert!(prepared.rtf.is_none());
    }
}
