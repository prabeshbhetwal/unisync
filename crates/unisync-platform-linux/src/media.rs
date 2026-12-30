//! Pure-Rust Linux clipboard media codec, Freedesktop file-URI parser/formatter,
//! HTML/RTF decoder, capture selection policy, and payload fingerprinting.
//!
//! Compiled unconditionally across all platforms so Linux capture/write fidelity,
//! MIME sniffing, file-URI roundtrips, and rich-format selection regressions run
//! in unit tests without requiring a live X11 or Wayland display.

use image::{DynamicImage, GenericImageView, ImageFormat};
use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use unisync_protocol::{PasteRecord, PasteType};

/// Supported clipboard image formats exchanged across Linux, macOS, Windows, and mobile peers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxImageFormat {
    Png,
    Jpeg,
    Bmp,
    Tiff,
}

impl LinuxImageFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Bmp => "image/bmp",
            Self::Tiff => "image/tiff",
        }
    }

    pub fn from_mime(mime: &str) -> Option<Self> {
        let lower = mime.trim().to_ascii_lowercase();
        let base = lower.split(';').next().unwrap_or("").trim();
        match base {
            "image/png" | "png" => Some(Self::Png),
            "image/jpeg" | "image/jpg" | "jpeg" | "jfif" => Some(Self::Jpeg),
            "image/bmp" | "image/x-ms-bmp" | "image/x-bmp" | "bmp" => Some(Self::Bmp),
            "image/tiff" | "image/tif" | "tiff" => Some(Self::Tiff),
            _ => None,
        }
    }

    fn to_image_format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Bmp => ImageFormat::Bmp,
            Self::Tiff => ImageFormat::Tiff,
        }
    }
}

/// Verified image payload ready for `UniSyncEngine::capture_local_image`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedLinuxImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Verified, MIME-correct image representations prepared BEFORE touching the Linux clipboard,
/// ensuring fetch or decode failures never destructively replace existing clipboard contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedLinuxImageWrite {
    pub source_format: LinuxImageFormat,
    pub primary_mime: &'static str,
    /// Lossless original source bytes (identical SHA-256 to synced blob).
    pub primary_bytes: Vec<u8>,
    /// Valid PNG bytes (identical to `primary_bytes` for PNG; transcoded PNG for JPEG/BMP/TIFF
    /// so PNG-only Linux apps always paste cleanly on X11).
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Sniffs the true image format strictly from magic bytes (never trusting mismatched labels).
pub fn sniff_image_format(bytes: &[u8]) -> Option<LinuxImageFormat> {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(LinuxImageFormat::Png)
    } else if bytes.len() >= 54 && bytes.starts_with(b"BM") {
        Some(LinuxImageFormat::Bmp)
    } else if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some(LinuxImageFormat::Jpeg)
    } else if bytes.len() >= 8 && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")) {
        Some(LinuxImageFormat::Tiff)
    } else {
        None
    }
}

/// Trims any trailing padding after the PNG `IEND` chunk.
pub fn trim_png_trailing_padding(bytes: &[u8]) -> &[u8] {
    if bytes.len() < 8 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return bytes;
    }
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let Some(next) = pos.checked_add(12).and_then(|v| v.checked_add(len)) else {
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

/// Validates and decodes captured Linux clipboard image bytes, enforcing MIME accuracy
/// strictly from magic bytes and extracting exact pixel dimensions.
pub fn decode_and_normalize_captured_image(raw: &[u8]) -> Option<CapturedLinuxImage> {
    let format = sniff_image_format(raw)?;
    let clean = match format {
        LinuxImageFormat::Png => trim_png_trailing_padding(raw),
        _ => raw,
    };
    let decoded = image::load_from_memory_with_format(clean, format.to_image_format()).ok()?;
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    Some(CapturedLinuxImage {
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

/// Prepares MIME-correct Linux clipboard image representations BEFORE replacing the clipboard.
pub fn prepare_linux_image_write(
    raw_bytes: &[u8],
    declared_mime: &str,
) -> Result<PreparedLinuxImageWrite, String> {
    if raw_bytes.is_empty() {
        return Err("image payload is empty".into());
    }
    let source_format = sniff_image_format(raw_bytes).ok_or_else(|| {
        format!(
            "image payload does not match supported PNG/JPEG/BMP/TIFF signatures (declared={declared_mime:?})"
        )
    })?;
    let clean = match source_format {
        LinuxImageFormat::Png => trim_png_trailing_padding(raw_bytes),
        _ => raw_bytes,
    };
    let decoded = image::load_from_memory_with_format(clean, source_format.to_image_format())
        .map_err(|e| format!("failed to decode {} image: {e}", source_format.mime_type()))?;
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 {
        return Err("decoded image has zero dimensions".into());
    }
    let png_bytes = if source_format == LinuxImageFormat::Png {
        clean.to_vec()
    } else {
        encode_image_bytes(&decoded, ImageFormat::Png)?
    };
    Ok(PreparedLinuxImageWrite {
        source_format,
        primary_mime: source_format.mime_type(),
        primary_bytes: clean.to_vec(),
        png_bytes,
        width,
        height,
    })
}

/// Decodes HTML bytes from X11/Wayland clipboard (UTF-8, UTF-8 BOM, UTF-16 LE/BE BOM).
pub fn decode_html_bytes(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let decoded = if raw.len() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
        let units: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16(&units).ok()?
    } else if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let units: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16(&units).ok()?
    } else {
        let trimmed = match raw.iter().position(|&b| b == 0) {
            Some(pos) => &raw[..pos],
            None => raw,
        };
        let s = std::str::from_utf8(trimmed).ok()?;
        s.strip_prefix('\u{FEFF}').unwrap_or(s).to_string()
    };

    if decoded.trim().is_empty() {
        None
    } else {
        Some(decoded)
    }
}

/// Trims trailing NUL padding from RTF clipboard bytes.
pub fn trim_rtf_nul_padding(mut raw: Vec<u8>) -> Option<Vec<u8>> {
    let end = raw.iter().rposition(|&byte| byte != 0)? + 1;
    raw.truncate(end);
    Some(raw)
}

/// Returns true when an HTML fragment is purely an `<img>` wrapper (e.g., Firefox/Chrome
/// "Copy Image" putting `<img src="..."/>` with no visible text outside tags).
pub fn is_image_wrapper_html(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("<img") {
        return false;
    }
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
    stripped
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .trim()
        .is_empty()
}

// -----------------------------------------------------------------------------
// Freedesktop File URI (`text/uri-list` & `x-special/gnome-copied-files`)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedUriList {
    pub paths: Vec<PathBuf>,
    /// True if at least one `file://` URI was present (even if it pointed to a remote host or
    /// missing path), distinguishing file-manager copies from `https://` link `text/uri-list`.
    pub has_file_uri: bool,
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn bytes_to_pathbuf(bytes: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

fn path_to_raw_bytes(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().replace('\\', "/").into_bytes()
    }
}

fn parse_single_file_uri(line: &str) -> (bool, Option<PathBuf>) {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return (false, None);
    }
    // Case-insensitive `file://` prefix check
    if !trimmed.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://")) {
        return (false, None);
    }
    let rest = &trimmed[7..];
    let path_part = if let Some(abs) = rest.strip_prefix('/') {
        format!("/{abs}")
    } else if let Some(after_localhost) = rest
        .strip_prefix("localhost/")
        .or_else(|| rest.strip_prefix("LOCALHOST/"))
    {
        format!("/{after_localhost}")
    } else {
        // Remote host `file://other-host/path` — recognized as file URI, not local path
        return (true, None);
    };
    let decoded = percent_decode_bytes(&path_part);
    if decoded.is_empty() || decoded.contains(&0) {
        return (true, None);
    }
    (true, Some(bytes_to_pathbuf(decoded)))
}

/// Parses an RFC 2483 `text/uri-list` payload into local filesystem paths.
pub fn parse_uri_list(raw: &[u8]) -> ParsedUriList {
    let text = String::from_utf8_lossy(raw);
    let mut parsed = ParsedUriList::default();
    for line in text.lines() {
        let (is_file_uri, path) = parse_single_file_uri(line);
        if is_file_uri {
            parsed.has_file_uri = true;
        }
        if let Some(p) = path {
            parsed.paths.push(p);
        }
    }
    parsed
}

/// Parses Freedesktop/GTK `x-special/gnome-copied-files` (`copy\nfile:///...` or `cut\nfile:///...`).
pub fn parse_gnome_copied_files(raw: &[u8]) -> ParsedUriList {
    let text = String::from_utf8_lossy(raw);
    let mut parsed = ParsedUriList::default();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if idx == 0 && (trimmed.eq_ignore_ascii_case("copy") || trimmed.eq_ignore_ascii_case("cut"))
        {
            continue;
        }
        let (is_file_uri, path) = parse_single_file_uri(trimmed);
        if is_file_uri {
            parsed.has_file_uri = true;
        }
        if let Some(p) = path {
            parsed.paths.push(p);
        }
    }
    parsed
}

/// Encodes a single local path as a RFC 8089 `file:///...` URI with RFC 3986 percent-encoding.
pub fn format_single_file_uri(path: &Path) -> String {
    let raw = path_to_raw_bytes(path);
    let mut out = String::with_capacity(raw.len() + 16);
    out.push_str("file://");
    if !raw.starts_with(b"/") {
        out.push('/');
    }
    for &b in &raw {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(b as char);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// Formats paths as RFC 2483 `text/uri-list` (`file:///...\r\n`).
pub fn format_uri_list(paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for p in paths {
        out.push_str(&format_single_file_uri(p));
        out.push_str("\r\n");
    }
    out
}

/// Formats paths as Freedesktop/GTK `x-special/gnome-copied-files` (`copy\nfile:///...`).
pub fn format_gnome_copied_files(paths: &[PathBuf]) -> String {
    let mut out = String::from("copy");
    for p in paths {
        out.push('\n');
        out.push_str(&format_single_file_uri(p));
    }
    out
}

/// Deduplicates Linux file paths in order while preserving only existing entries.
pub fn normalize_existing_linux_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if !path.exists() {
            continue;
        }
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            out.push(path);
        }
    }
    out
}

// -----------------------------------------------------------------------------
// Capture Selection & Multi-Format Resolution
// -----------------------------------------------------------------------------

/// Returns true if advertised targets include Freedesktop file-manager copy targets.
pub fn advertised_has_gnome_file_format(advertised_formats: &[String]) -> bool {
    advertised_formats.iter().any(|fmt| {
        fmt.eq_ignore_ascii_case("x-special/gnome-copied-files")
            || fmt.eq_ignore_ascii_case("application/x-kde-cutselection")
    })
}

/// Returns true if advertised targets include `text/uri-list`.
pub fn advertised_has_uri_list_format(advertised_formats: &[String]) -> bool {
    advertised_formats
        .iter()
        .any(|fmt| fmt.eq_ignore_ascii_case("text/uri-list"))
}

/// Selected capture dispatch kind for a Linux clipboard snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxCaptureSelection {
    Files,
    Image,
    RichText,
    Empty,
}

/// Resolution for a Linux clipboard snapshot after checking advertised targets and materialized payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxSnapshotDisposition {
    Capture(LinuxCaptureSelection),
    IgnoreEmpty,
}

/// Returns true when text/HTML/RTF already guarantees `LinuxCaptureSelection::RichText`
/// regardless of whether a companion bitmap is advertised (avoiding expensive X11 INCR or
/// Wayland `wl-paste` image transfers for LibreOffice/browser rich-text selections).
pub fn text_preempts_linux_image(
    plain_text: Option<&str>,
    html: Option<&str>,
    has_rtf: bool,
) -> bool {
    let has_plain = plain_text.is_some_and(|s| !s.is_empty());
    let has_html = html.is_some_and(|s| !s.trim().is_empty());
    let has_rich = has_html || has_rtf;
    if !has_rich {
        return false;
    }
    if !has_plain && !has_rtf && html.is_some_and(is_image_wrapper_html) {
        return false;
    }
    true
}

/// Chooses the highest-fidelity representation when a Linux clipboard carries multiple formats.
///
/// Mirrors macOS (`select_macos_capture_kind`) and Windows (`select_capture_kind`):
/// - Files win when present.
/// - Browser "Copy Image" (image + `<img ...>` wrapper HTML without plain text or RTF) stays `Image`.
/// - Rich formatted text (LibreOffice/Firefox/Chrome text selection with companion bitmap) stays `RichText`.
/// - Image + plain text only (e.g. image URL/alt alongside PNG/JPEG) stays `Image`.
pub fn select_linux_capture_kind(
    has_existing_files: bool,
    image_mime: Option<&str>,
    plain_text: Option<&str>,
    html: Option<&str>,
    has_rtf: bool,
) -> LinuxCaptureSelection {
    if has_existing_files {
        return LinuxCaptureSelection::Files;
    }

    let has_plain = plain_text.is_some_and(|s| !s.is_empty());
    let has_html = html.is_some_and(|s| !s.trim().is_empty());
    let has_rich = has_html || has_rtf;
    let has_text_like = has_plain || has_rich;

    if let Some(mime) = image_mime {
        if !has_text_like {
            return LinuxCaptureSelection::Image;
        }
        if !has_plain && !has_rtf && html.is_some_and(is_image_wrapper_html) {
            return LinuxCaptureSelection::Image;
        }
        if has_rich {
            return LinuxCaptureSelection::RichText;
        }
        if matches!(mime, "image/png" | "image/jpeg") {
            return LinuxCaptureSelection::Image;
        }
        return LinuxCaptureSelection::RichText;
    }

    if has_text_like {
        LinuxCaptureSelection::RichText
    } else {
        LinuxCaptureSelection::Empty
    }
}

/// Resolves a Linux clipboard snapshot while preventing file-manager copies from degrading
/// into companion plain-text filenames/paths or thumbnail icons when files are stale/missing,
/// while still allowing `https://` `text/uri-list` browser links to fall through as URLs.
pub fn resolve_linux_snapshot_disposition(
    advertised_formats: &[String],
    has_file_uri: bool,
    has_existing_files: bool,
    image_mime: Option<&str>,
    plain_text: Option<&str>,
    html: Option<&str>,
    has_rtf: bool,
) -> LinuxSnapshotDisposition {
    if advertised_has_gnome_file_format(advertised_formats) || has_file_uri {
        if has_existing_files {
            return LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::Files);
        }
        return LinuxSnapshotDisposition::IgnoreEmpty;
    }

    match select_linux_capture_kind(has_existing_files, image_mime, plain_text, html, has_rtf) {
        LinuxCaptureSelection::Empty => LinuxSnapshotDisposition::IgnoreEmpty,
        selection => LinuxSnapshotDisposition::Capture(selection),
    }
}

// -----------------------------------------------------------------------------
// Outbound Text Preparation & Fingerprinting
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedLinuxTextWrite {
    pub plain: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<Vec<u8>>,
}

/// Extracts exact plain, HTML, and RTF representations from a `PasteRecord` without leaking
/// synthetic filenames onto the text clipboard.
pub fn prepare_linux_text_write(
    rec: &PasteRecord,
    plain_text_only: bool,
) -> Result<PreparedLinuxTextWrite, String> {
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
            plain = rec.ocr_text.clone().filter(|s| !s.is_empty());
        } else if rec.primary_type != PasteType::File {
            plain = rec.plain_text_preview().filter(|s| !s.is_empty());
        }
    }

    if plain.is_none() && html.is_none() && rtf.is_none() {
        return Err("record contains no writable text, HTML, or RTF representation".into());
    }

    Ok(PreparedLinuxTextWrite { plain, html, rtf })
}

/// Plain text fingerprint (compatible with `SelfWriteTracker::begin_write`).
pub fn fingerprint_text(text: &str) -> [u8; 32] {
    *blake3::hash(text.as_bytes()).as_bytes()
}

/// Rich text fingerprint (falls back to `fingerprint_text` when only plain text is present).
pub fn fingerprint_rich_text(
    plain: Option<&str>,
    html: Option<&str>,
    rtf: Option<&[u8]>,
) -> [u8; 32] {
    if html.is_none() && rtf.is_none() {
        return fingerprint_text(plain.unwrap_or(""));
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unisync-linux-rich\0");
    if let Some(p) = plain {
        hasher.update(&(p.len() as u64).to_le_bytes());
        hasher.update(p.as_bytes());
    } else {
        hasher.update(&u64::MAX.to_le_bytes());
    }
    if let Some(h) = html {
        // Strip leading UTF-8 BOM so outbound HTML matches `decode_html_bytes` readback on Wayland.
        let clean_h = h.strip_prefix('\u{FEFF}').unwrap_or(h);
        hasher.update(&(clean_h.len() as u64).to_le_bytes());
        hasher.update(clean_h.as_bytes());
    } else {
        hasher.update(&u64::MAX.to_le_bytes());
    }
    if let Some(r) = rtf {
        hasher.update(&(r.len() as u64).to_le_bytes());
        hasher.update(r);
    } else {
        hasher.update(&u64::MAX.to_le_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// Image payload fingerprint.
pub fn fingerprint_image(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unisync-linux-image\0");
    hasher.update(bytes);
    *hasher.finalize().as_bytes()
}

/// File-list fingerprint (canonicalizes existing paths for stability across symlinks/relative forms).
pub fn fingerprint_files(paths: &[PathBuf]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unisync-linux-files\0");
    for path in paths {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        let raw = path_to_raw_bytes(&canonical);
        hasher.update(&(raw.len() as u64).to_le_bytes());
        hasher.update(&raw);
    }
    *hasher.finalize().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_lists_ignore_non_file_schemes_with_multibyte_characters() {
        let parsed = parse_uri_list("smb://équipe/share\r\nfile:///tmp/local.txt\r\n".as_bytes());
        assert!(parsed.has_file_uri);
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/local.txt")]);
    }

    #[test]
    fn rtf_padding_removal_preserves_interior_binary_nul() {
        let input = b"{\\rtf1\\bin3 A\0B}\0\0";
        let expected = b"{\\rtf1\\bin3 A\0B}";
        assert_eq!(trim_rtf_nul_padding(input.to_vec()).as_deref(), Some(expected.as_slice()));
    }
    use image::{ImageBuffer, Rgb};
    use unisync_protocol::{BlobRef, DeviceId, HlcTimestamp, PasteRepresentation};
    use uuid::Uuid;

    fn sample_rgb_image() -> DynamicImage {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(6, 4, |x, y| {
            Rgb([(x * 40) as u8, (y * 60) as u8, ((x + y) * 25) as u8])
        });
        DynamicImage::ImageRgb8(img)
    }

    fn encode(img: &DynamicImage, fmt: ImageFormat) -> Vec<u8> {
        encode_image_bytes(img, fmt).expect("encode fixture")
    }

    #[test]
    fn roundtrip_png_jpeg_bmp_tiff_mime_correct_and_corrupt_rejected() {
        let rgb = sample_rgb_image();
        let cases = [
            (LinuxImageFormat::Png, encode(&rgb, ImageFormat::Png)),
            (LinuxImageFormat::Jpeg, encode(&rgb, ImageFormat::Jpeg)),
            (LinuxImageFormat::Bmp, encode(&rgb, ImageFormat::Bmp)),
            (LinuxImageFormat::Tiff, encode(&rgb, ImageFormat::Tiff)),
        ];

        for (expected_fmt, raw) in cases {
            let captured = decode_and_normalize_captured_image(&raw)
                .unwrap_or_else(|| panic!("capture failed for {expected_fmt:?}"));
            assert_eq!(captured.mime_type, expected_fmt.mime_type());
            assert_eq!(captured.width, Some(6));
            assert_eq!(captured.height, Some(4));

            let prepared = prepare_linux_image_write(&raw, "application/octet-stream")
                .unwrap_or_else(|e| panic!("prepare failed for {expected_fmt:?}: {e}"));
            assert_eq!(prepared.source_format, expected_fmt);
            assert_eq!(prepared.primary_mime, expected_fmt.mime_type());
            assert_eq!(prepared.primary_bytes, raw);
            assert_eq!(prepared.width, 6);
            assert_eq!(prepared.height, 4);
            assert_eq!(sniff_image_format(&prepared.png_bytes), Some(LinuxImageFormat::Png));
            if expected_fmt == LinuxImageFormat::Png {
                assert_eq!(prepared.png_bytes, raw);
            }
        }

        assert!(prepare_linux_image_write(b"", "image/png").is_err());
        assert!(prepare_linux_image_write(b"not-an-image", "image/png").is_err());
        assert!(prepare_linux_image_write(b"\x89PNG\r\n\x1a\nbroken", "image/png").is_err());
    }

    #[test]
    fn parses_and_formats_uri_list_and_gnome_copied_files_with_percent_encoding() {
        let raw = b"# comment\r\nfile:///tmp/hello%20world/README.md\r\nfile://localhost/tmp/caf%C3%A9.txt\r\nhttps://example.com/ignored\r\n";
        let parsed = parse_uri_list(raw);
        assert!(parsed.has_file_uri);
        assert_eq!(
            parsed.paths,
            vec![
                PathBuf::from("/tmp/hello world/README.md"),
                PathBuf::from("/tmp/café.txt"),
            ]
        );

        let gnome = b"copy\nfile:///tmp/my%20file%231.md\nfile:///tmp/plain.txt";
        let gparsed = parse_gnome_copied_files(gnome);
        assert!(gparsed.has_file_uri);
        assert_eq!(
            gparsed.paths,
            vec![
                PathBuf::from("/tmp/my file#1.md"),
                PathBuf::from("/tmp/plain.txt"),
            ]
        );

        let formatted_uri_list = format_uri_list(&gparsed.paths);
        assert_eq!(
            formatted_uri_list,
            "file:///tmp/my%20file%231.md\r\nfile:///tmp/plain.txt\r\n"
        );
        let formatted_gnome = format_gnome_copied_files(&gparsed.paths);
        assert_eq!(
            formatted_gnome,
            "copy\nfile:///tmp/my%20file%231.md\nfile:///tmp/plain.txt"
        );
        assert_eq!(parse_uri_list(formatted_uri_list.as_bytes()).paths, gparsed.paths);
        assert_eq!(parse_gnome_copied_files(formatted_gnome.as_bytes()).paths, gparsed.paths);
    }

    #[test]
    fn https_uri_list_falls_through_to_url_while_file_copy_never_degrades_to_text() {
        // Browser link copy advertising text/uri-list with https:// (no file://) -> RichText (URL)
        let web_uris = parse_uri_list(b"https://unisync.app/releases\r\n");
        assert!(!web_uris.has_file_uri);
        assert_eq!(
            resolve_linux_snapshot_disposition(
                &["text/uri-list".into(), "UTF8_STRING".into()],
                web_uris.has_file_uri,
                false,
                None,
                Some("https://unisync.app/releases"),
                None,
                false,
            ),
            LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::RichText)
        );

        // Nautilus/Dolphin file copy with deleted/missing file -> IgnoreEmpty, NEVER companion text
        let stale_uris = parse_uri_list(b"file:///nonexistent/README.md\r\n");
        assert!(stale_uris.has_file_uri);
        assert_eq!(
            resolve_linux_snapshot_disposition(
                &[
                    "x-special/gnome-copied-files".into(),
                    "text/uri-list".into(),
                    "UTF8_STRING".into(),
                ],
                stale_uris.has_file_uri,
                false,
                None,
                Some("/nonexistent/README.md"),
                None,
                false,
            ),
            LinuxSnapshotDisposition::IgnoreEmpty
        );

        // Existing file copy with companion plain text -> Capture(Files)
        assert_eq!(
            resolve_linux_snapshot_disposition(
                &[
                    "x-special/gnome-copied-files".into(),
                    "text/uri-list".into(),
                    "UTF8_STRING".into(),
                ],
                true,
                true,
                None,
                Some("/tmp/README.md"),
                None,
                false,
            ),
            LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::Files)
        );
    }

    #[test]
    fn capture_selection_handles_browser_copy_image_and_rich_text_with_bitmap() {
        assert_eq!(
            select_linux_capture_kind(
                false,
                Some("image/png"),
                None,
                Some("<img src=\"https://example.com/a.png\"/>"),
                false,
            ),
            LinuxCaptureSelection::Image
        );
        assert_eq!(
            select_linux_capture_kind(
                false,
                Some("image/bmp"),
                Some("Quarterly Summary"),
                Some("<h1>Quarterly Summary</h1>"),
                false,
            ),
            LinuxCaptureSelection::RichText
        );
        assert!(text_preempts_linux_image(
            Some("Quarterly Summary"),
            Some("<h1>Quarterly Summary</h1>"),
            false
        ));
        assert!(!text_preempts_linux_image(
            None,
            Some("<img src=\"https://example.com/a.png\"/>"),
            false
        ));
        assert_eq!(
            fingerprint_rich_text(None, Some("\u{FEFF}<b>Hi</b>"), None),
            fingerprint_rich_text(None, Some("<b>Hi</b>"), None)
        );
    }

    #[test]
    fn prepare_linux_text_write_never_leaks_image_or_file_names() {
        let dev = DeviceId::from_ed25519_pub(&[3u8; 32]);
        let hlc = HlcTimestamp::new(1000, 0, dev);
        let mk = |pt: PasteType, fname: &str| PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: pt,
            content_hash: [4u8; 32],
            representations: vec![PasteRepresentation {
                rep_type: pt,
                mime_type: if pt == PasteType::Image {
                    "image/png".into()
                } else {
                    "application/octet-stream".into()
                },
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: [4u8; 32],
                    total_size_bytes: 64,
                    file_name: Some(fname.into()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: Vec::new(),
                }),
                size_bytes: 64,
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
            total_size_bytes: 64,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };

        assert!(prepare_linux_text_write(&mk(PasteType::Image, "image-1.png"), true).is_err());
        assert!(prepare_linux_text_write(&mk(PasteType::File, "README.md"), true).is_err());

        let mut img_ocr = mk(PasteType::Image, "image-1.png");
        img_ocr.ocr_text = Some("Verified OCR".into());
        let prepared = prepare_linux_text_write(&img_ocr, true).expect("OCR text");
        assert_eq!(prepared.plain.as_deref(), Some("Verified OCR"));
    }

    #[test]
    fn normalize_existing_linux_paths_deduplicates_and_filters_missing() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("README.md");
        std::fs::write(&a, b"hello").unwrap();
        let missing = dir.path().join("missing.md");
        let res = normalize_existing_linux_paths(vec![a.clone(), missing, a.clone()]);
        assert_eq!(res, vec![a]);
    }
}
