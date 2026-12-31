//! Local image-viewer backend helpers for item 13 (Linear PRO-56).
//!
//! Provides strictly local base64/data-URL image decoding & validation, synthetic
//! inline `PasteRecord` construction for origin-tagged local OS clipboard writes,
//! and unified local platform OCR execution shared between `run_ocr` and
//! `run_ocr_image_bytes`. Never performs network requests, uploads, or history DB
//! mutations.

use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use base64::Engine;
use std::borrow::Cow;
use unisync_protocol::{DeviceId, HlcTimestamp, PasteRecord, PasteRepresentation, PasteType};
use uuid::Uuid;

/// Maximum decoded image payload accepted from the desktop ImageViewer (64 MiB).
pub(crate) const MAX_IMAGE_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;

const IMAGE_B64_ENGINE: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Validated image bytes decoded from a raw base64 string or `data:image/*;base64,...` URL,
/// paired with the canonical MIME type sniffed strictly from its magic header bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecodedImagePayload {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
}

fn format_oversized_error(max_bytes: usize) -> String {
    if max_bytes == MAX_IMAGE_PAYLOAD_BYTES {
        "Image exceeds maximum size limit (64 MiB)".to_string()
    } else {
        format!("Image exceeds maximum size limit ({max_bytes} bytes)")
    }
}

fn is_valid_image_mime(raw: &str) -> bool {
    let essence = raw.split(';').next().unwrap_or("").trim();
    let Some(subtype) = essence
        .get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case("image/"))
        .and_then(|_| essence.get(6..))
    else {
        return false;
    };
    !subtype.is_empty()
        && subtype
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
}

fn strip_optional_image_data_url(input: &str) -> Result<&str, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Image data is empty".into());
    }
    if trimmed
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        let Some((header, payload)) = trimmed.split_once(',') else {
            return Err("Invalid image data URL".into());
        };
        let header_body = &header[5..];
        let mut parts = header_body.split(';').map(str::trim);
        let media_type = parts.next().unwrap_or("");
        let params: Vec<&str> = parts.collect();
        if !params
            .last()
            .is_some_and(|param| param.eq_ignore_ascii_case("base64"))
        {
            return Err("Image data URL must be base64-encoded".into());
        }
        if !is_valid_image_mime(media_type) {
            return Err("Unsupported image MIME type".into());
        }
        return Ok(payload.trim());
    }
    Ok(trimmed)
}

fn exact_decoded_len_if_valid_alignment(cleaned: &[u8]) -> Option<usize> {
    match cleaned.len() % 4 {
        0 => {
            let pad = cleaned
                .iter()
                .rev()
                .take(2)
                .take_while(|&&b| b == b'=')
                .count();
            Some(
                (cleaned.len() / 4)
                    .saturating_mul(3)
                    .saturating_sub(pad),
            )
        }
        2 => Some((cleaned.len() / 4).saturating_mul(3).saturating_add(1)),
        3 => Some((cleaned.len() / 4).saturating_mul(3).saturating_add(2)),
        _ => None,
    }
}

/// Sniffs canonical image MIME type strictly from header magic bytes.
///
/// Supports PNG, JPEG, WEBP, GIF (87a/89a), BMP, and TIFF (little/big-endian).
pub(crate) fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        Some("image/gif")
    } else if bytes.len() >= 26
        && bytes.starts_with(b"BM")
        && u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) >= 12
    {
        Some("image/bmp")
    } else if bytes.len() >= 8 && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")) {
        Some("image/tiff")
    } else {
        None
    }
}

/// Decodes and validates a base64 or `data:image/*;base64,...` image payload using the default
/// 64 MiB safety limit.
pub(crate) fn decode_and_validate_image_payload(
    image_base64: &str,
    mime_type: Option<&str>,
) -> Result<DecodedImagePayload, String> {
    decode_and_validate_image_payload_with_limit(image_base64, mime_type, MAX_IMAGE_PAYLOAD_BYTES)
}

pub(crate) fn decode_and_validate_image_payload_with_limit(
    image_base64: &str,
    mime_type: Option<&str>,
    max_bytes: usize,
) -> Result<DecodedImagePayload, String> {
    if let Some(hint) = mime_type.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_valid_image_mime(hint) {
            return Err("Unsupported image MIME type".into());
        }
    }

    let raw_b64 = strip_optional_image_data_url(image_base64)?;
    if raw_b64.is_empty() {
        return Err("Image data is empty".into());
    }

    let max_encoded_bytes = max_bytes.div_ceil(3).saturating_mul(4);
    let cleaned: Cow<'_, [u8]> = if raw_b64.bytes().any(|b| b.is_ascii_whitespace()) {
        let non_ws_len = raw_b64
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .count();
        if non_ws_len == 0 {
            return Err("Image data is empty".into());
        }
        if non_ws_len > max_encoded_bytes {
            return Err(format_oversized_error(max_bytes));
        }
        let stripped: Vec<u8> = raw_b64
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
        Cow::Owned(stripped)
    } else {
        if raw_b64.len() > max_encoded_bytes {
            return Err(format_oversized_error(max_bytes));
        }
        Cow::Borrowed(raw_b64.as_bytes())
    };

    if let Some(estimated_decoded) = exact_decoded_len_if_valid_alignment(&cleaned) {
        if estimated_decoded > max_bytes {
            return Err(format_oversized_error(max_bytes));
        }
    }

    let bytes = IMAGE_B64_ENGINE
        .decode(&*cleaned)
        .map_err(|e| format!("Invalid base64 image payload: {e}"))?;

    if bytes.is_empty() {
        return Err("Image data is empty".into());
    }
    if bytes.len() > max_bytes {
        return Err(format_oversized_error(max_bytes));
    }

    let detected_mime =
        sniff_image_mime(&bytes).ok_or_else(|| "Unsupported or unrecognized image format".to_string())?;

    Ok(DecodedImagePayload {
        bytes,
        mime_type: detected_mime,
    })
}

/// Builds a synthetic inline `PasteRecord` for writing image bytes directly to the local OS
/// clipboard through UniSync's origin-tagged platform bridge (`write_to_os_clipboard`).
///
/// The record intentionally has `inline_data: Some(bytes)` and `blob_ref: None` so platform
/// bridges never touch `BlobStore`, clipboard history storage, or network transfers.
pub(crate) fn build_local_image_clipboard_record(
    device: DeviceId,
    payload: DecodedImagePayload,
) -> PasteRecord {
    let stamp = HlcTimestamp::zero(device);
    let size = payload.bytes.len() as u64;
    PasteRecord {
        id: Uuid::now_v7(),
        origin_device_id: device,
        created_hlc: stamp,
        updated_hlc: stamp,
        copied_hlc: None,
        primary_type: PasteType::Image,
        content_hash: [0; 32],
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Image,
            mime_type: payload.mime_type.to_string(),
            inline_data: Some(payload.bytes),
            blob_ref: None,
            size_bytes: size,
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
        total_size_bytes: size,
        expires_at_ms: None,
        relay_seen: Vec::new(),
        otp_info: None,
    }
}

/// Executes strictly local platform OCR on raw encoded image bytes without touching any
/// history record, database, or network connection.
pub(crate) async fn run_local_ocr_on_bytes(
    bytes: Vec<u8>,
    thorough: bool,
) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("Image data is empty".into());
    }

    #[cfg(windows)]
    {
        let _ = thorough;
        tokio::task::spawn_blocking(move || {
            unisync_platform_windows::recognize_text_from_image_bytes(&bytes)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
    }

    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(move || {
            if thorough {
                unisync_platform_macos::recognize_text_thoroughly(&bytes)
            } else {
                unisync_platform_macos::recognize_text_from_image_bytes(&bytes)
            }
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
    }

    #[cfg(target_os = "linux")]
    {
        let _ = thorough;
        tokio::task::spawn_blocking(move || {
            unisync_platform_linux::recognize_text_from_image_bytes(&bytes)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        use tokio::io::AsyncWriteExt;
        let _ = thorough;
        let mut child = tokio::process::Command::new("tesseract")
            .args(["stdin", "stdout"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Install Tesseract to extract text on this desktop".to_string())?;
        let mut input = child.stdin.take().ok_or("OCR input is unavailable")?;
        let (write, output) = tokio::join!(
            async move { input.write_all(&bytes).await },
            child.wait_with_output()
        );
        write.map_err(|e| e.to_string())?;
        let output = output.map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err("Tesseract could not read this image".into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as B64;

    /// Valid 1×1 transparent RGBA PNG (67 bytes).
    fn sample_1x1_png() -> Vec<u8> {
        vec![
            // PNG signature (8 bytes)
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
            // IHDR chunk: length=13, 1x1, 8-bit RGBA, CRC=0x1F15C489
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
            0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89,
            // IDAT chunk: length=10, zlib-compressed scanline [0, 0, 0, 0, 0], CRC=0x0D0A2DB4
            0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00,
            0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4,
            // IEND chunk: length=0, CRC=0xAE426082
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ]
    }

    #[test]
    fn sample_1x1_png_fixture_decodes_as_valid_1x1_rgba_png() {
        let png = sample_1x1_png();
        assert_eq!(png.len(), 67);
        let decoded = tauri::image::Image::from_bytes(&png)
            .expect("sample_1x1_png fixture must decode as a valid PNG");
        assert_eq!(decoded.width(), 1);
        assert_eq!(decoded.height(), 1);
        assert_eq!(decoded.rgba(), &[0, 0, 0, 0]);
    }

    fn sample_bmp_header() -> Vec<u8> {
        let mut bmp = vec![0u8; 58];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[2..6].copy_from_slice(&(58u32).to_le_bytes());
        bmp[10..14].copy_from_slice(&(54u32).to_le_bytes());
        bmp[14..18].copy_from_slice(&(40u32).to_le_bytes()); // BITMAPINFOHEADER
        bmp[18..22].copy_from_slice(&(1i32).to_le_bytes());
        bmp[22..26].copy_from_slice(&(1i32).to_le_bytes());
        bmp[26..28].copy_from_slice(&(1u16).to_le_bytes());
        bmp[28..30].copy_from_slice(&(32u16).to_le_bytes());
        bmp
    }

    #[test]
    fn decodes_raw_base64_and_data_url_png_payloads() {
        let png = sample_1x1_png();
        let raw_b64 = B64.encode(&png);

        let decoded_raw = decode_and_validate_image_payload(&raw_b64, Some("image/png"))
            .expect("raw base64 PNG should decode");
        assert_eq!(decoded_raw.mime_type, "image/png");
        assert_eq!(decoded_raw.bytes, png);

        let data_url = format!("data:image/png;base64,{raw_b64}");
        let decoded_url = decode_and_validate_image_payload(&data_url, None)
            .expect("data URL PNG should decode");
        assert_eq!(decoded_url.mime_type, "image/png");
        assert_eq!(decoded_url.bytes, png);

        // Mixed-case data URL with extra parameter and embedded line breaks.
        let wrapped = format!(
            "  DATA:IMAGE/PNG;charset=binary;BASE64,\n{}\r\n{}  ",
            &raw_b64[..20],
            &raw_b64[20..]
        );
        let decoded_wrapped = decode_and_validate_image_payload(&wrapped, Some("  "))
            .expect("wrapped data URL should decode");
        assert_eq!(decoded_wrapped.bytes, png);

        // Unpadded base64 should also decode cleanly.
        let unpadded = raw_b64.trim_end_matches('=');
        let decoded_unpadded =
            decode_and_validate_image_payload(unpadded, None).expect("unpadded base64 should decode");
        assert_eq!(decoded_unpadded.bytes, png);

        // Canonical sniffed MIME takes precedence over mismatched image/* hint.
        let decoded_hint = decode_and_validate_image_payload(&raw_b64, Some("image/jpeg"))
            .expect("PNG with image/jpeg hint should normalize to image/png");
        assert_eq!(decoded_hint.mime_type, "image/png");
    }

    #[test]
    fn detects_all_supported_image_magic_headers() {
        let cases: &[(&str, Vec<u8>)] = &[
            ("image/png", sample_1x1_png()),
            ("image/jpeg", vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0xFF, 0xD9]),
            ("image/webp", b"RIFF\x14\x00\x00\x00WEBPVP8 \x08\x00\x00\x00".to_vec()),
            ("image/gif", b"GIF87a\x01\x00\x01\x00\x00\x00\x00;".to_vec()),
            ("image/gif", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec()),
            ("image/bmp", sample_bmp_header()),
            ("image/tiff", b"II*\0\x08\x00\x00\x00\x00\x00".to_vec()),
            ("image/tiff", b"MM\0*\x00\x00\x00\x08\x00\x00".to_vec()),
        ];

        for (expected_mime, bytes) in cases {
            assert_eq!(sniff_image_mime(bytes), Some(*expected_mime));
            let encoded = format!("data:{expected_mime};base64,{}", B64.encode(bytes));
            let decoded = decode_and_validate_image_payload(&encoded, Some(expected_mime))
                .expect("supported image header should decode");
            assert_eq!(decoded.mime_type, *expected_mime);
            assert_eq!(decoded.bytes, *bytes);
        }
    }

    #[test]
    fn rejects_empty_and_whitespace_only_payloads() {
        for input in [
            "",
            "   \n\t\r ",
            "data:image/png;base64,",
            "data:image/png;base64,   \n  ",
        ] {
            let err = decode_and_validate_image_payload(input, None)
                .expect_err("empty payload must be rejected");
            assert!(
                err.contains("empty"),
                "expected empty error for {input:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn rejects_malformed_data_urls_and_non_image_mime_types() {
        let valid_b64 = B64.encode(sample_1x1_png());

        assert_eq!(
            decode_and_validate_image_payload("data:image/png;base64", None).unwrap_err(),
            "Invalid image data URL"
        );
        assert_eq!(
            decode_and_validate_image_payload(&format!("data:image/png,{valid_b64}"), None)
                .unwrap_err(),
            "Image data URL must be base64-encoded"
        );
        assert_eq!(
            decode_and_validate_image_payload(&format!("data:text/plain;base64,{valid_b64}"), None)
                .unwrap_err(),
            "Unsupported image MIME type"
        );
        assert_eq!(
            decode_and_validate_image_payload(&format!("data:image/;base64,{valid_b64}"), None)
                .unwrap_err(),
            "Unsupported image MIME type"
        );
        assert_eq!(
            decode_and_validate_image_payload(&valid_b64, Some("text/plain")).unwrap_err(),
            "Unsupported image MIME type"
        );
        assert_eq!(
            decode_and_validate_image_payload(&valid_b64, Some("application/octet-stream"))
                .unwrap_err(),
            "Unsupported image MIME type"
        );
        assert_eq!(
            decode_and_validate_image_payload(&valid_b64, Some("image/")).unwrap_err(),
            "Unsupported image MIME type"
        );
    }

    #[test]
    fn rejects_invalid_base64_payloads() {
        for bad in [
            "not!valid@base64#chars",
            "a",
            "abcde",
            "abd",
            "ab=",
            "====",
        ] {
            let err = decode_and_validate_image_payload(bad, None)
                .expect_err("invalid base64 must be rejected");
            assert!(
                err.starts_with("Invalid base64 image payload:"),
                "expected base64 error for {bad:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn rejects_unrecognized_or_truncated_image_magic_bytes() {
        let bad_payloads: &[&[u8]] = &[
            b"Hello, plain text!",
            b"<html><body>not an image</body></html>",
            b"{\"json\":true}",
            b"\x89PNG\r\n",                 // truncated PNG magic
            b"RIFF\x08\x00\x00\x00WAVEfmt ", // RIFF WAVE, not WEBP
            b"GIF99a\x01\x00\x01\x00",       // invalid GIF version
            b"BMhello world",                // too short for BMP
            &{
                let mut bad_bmp = vec![0u8; 32];
                bad_bmp[0] = b'B';
                bad_bmp[1] = b'M';
                bad_bmp[14..18].copy_from_slice(&(4u32).to_le_bytes()); // invalid DIB size < 12
                bad_bmp
            },
        ];

        for raw in bad_payloads {
            assert_eq!(sniff_image_mime(raw), None);
            let err = decode_and_validate_image_payload(&B64.encode(raw), None)
                .expect_err("non-image payload must be rejected");
            assert_eq!(err, "Unsupported or unrecognized image format");
        }
    }

    #[test]
    fn rejects_oversized_payloads_across_all_base64_mod_alignments() {
        assert_eq!(MAX_IMAGE_PAYLOAD_BYTES, 64 * 1024 * 1024);
        assert_eq!(
            format_oversized_error(MAX_IMAGE_PAYLOAD_BYTES),
            "Image exceeds maximum size limit (64 MiB)"
        );

        // Test exact limit and limit+1 for all 3 mod-3 alignments (63, 64, 65 bytes).
        for limit in [63usize, 64, 65] {
            let mut exact = vec![0u8; limit];
            exact[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
            let exact_b64 = B64.encode(&exact);
            let ok = decode_and_validate_image_payload_with_limit(&exact_b64, None, limit)
                .expect("payload at exact limit should pass");
            assert_eq!(ok.bytes.len(), limit);

            let mut over = vec![0u8; limit + 1];
            over[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
            let over_b64 = B64.encode(&over);
            let err = decode_and_validate_image_payload_with_limit(&over_b64, None, limit)
                .expect_err("payload 1 byte over limit must be rejected");
            assert!(
                err.contains("maximum size limit"),
                "expected oversized error for limit={limit}, got {err:?}"
            );

            // Also verify unpadded and whitespace-wrapped oversized payloads are rejected.
            let over_unpadded = over_b64.trim_end_matches('=');
            assert!(
                decode_and_validate_image_payload_with_limit(over_unpadded, None, limit).is_err()
            );
            let over_wrapped = format!("  {}\n{}  ", &over_b64[..10], &over_b64[10..]);
            assert!(
                decode_and_validate_image_payload_with_limit(&over_wrapped, None, limit).is_err()
            );
        }
    }

    #[test]
    fn builds_local_inline_image_record_without_blob_ref_or_sync_state() {
        let png = sample_1x1_png();
        let payload = decode_and_validate_image_payload(&B64.encode(&png), Some("image/png"))
            .expect("decode 1x1 png");
        let device = DeviceId(*Uuid::now_v7().as_bytes());
        let record = build_local_image_clipboard_record(device, payload);

        assert_eq!(record.primary_type, PasteType::Image);
        assert_eq!(record.origin_device_id, device);
        assert_eq!(record.created_hlc, HlcTimestamp::zero(device));
        assert_eq!(record.updated_hlc, HlcTimestamp::zero(device));
        assert_eq!(record.total_size_bytes, png.len() as u64);
        assert!(record.relay_seen.is_empty());
        assert!(record.ocr_text.is_none());
        assert_eq!(record.representations.len(), 1);

        let rep = &record.representations[0];
        assert_eq!(rep.rep_type, PasteType::Image);
        assert_eq!(rep.mime_type, "image/png");
        assert_eq!(rep.inline_data.as_deref(), Some(png.as_slice()));
        assert!(
            rep.blob_ref.is_none(),
            "local image clipboard copy must use inline_data without blob_ref"
        );
        assert_eq!(rep.size_bytes, png.len() as u64);

        #[cfg(target_os = "macos")]
        {
            let resolved = unisync_platform_macos::clipboard_logic::validate_and_resolve_image_write(
                rep.inline_data.as_deref().unwrap(),
                &rep.mime_type,
            )
            .expect("macOS clipboard validator should accept inline 1x1 PNG");
            assert_eq!(resolved.mime_type(), "image/png");
        }
    }

    #[tokio::test]
    async fn run_local_ocr_on_bytes_rejects_empty_input() {
        let err = run_local_ocr_on_bytes(Vec::new(), false)
            .await
            .expect_err("empty bytes must fail OCR");
        assert_eq!(err, "Image data is empty");
    }

    #[tokio::test]
    async fn local_image_record_loads_inline_without_touching_engine_history_or_blobs() {
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};
        use unisync_core::{EngineConfig, SearchFilter, UniSyncEngine};
        use unisync_protocol::PlatformKind;

        let dir = tempfile::tempdir().expect("tempdir");
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "Desktop-ImageViewer-QA".into(),
            PlatformKind::MacOs,
        );
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.url_previews_enabled = false;
        let engine = UniSyncEngine::start(cfg).await.expect("start test engine");

        let png = sample_1x1_png();
        let data_url = format!("data:image/png;base64,{}", B64.encode(&png));
        let payload = decode_and_validate_image_payload(&data_url, Some("image/png"))
            .expect("decode PNG data URL");
        let record = build_local_image_clipboard_record(engine.device_id(), payload);

        // Mirrors what the macOS clipboard bridge does before writing to NSPasteboard:
        let loaded = engine
            .load_representation_bytes(
                record.id,
                &record.representations[0],
                Some(record.origin_device_id),
            )
            .await
            .expect("inline image record should resolve without blob_ref or network");
        assert_eq!(loaded, png);

        // Verify history DB remains completely untouched (zero captured items).
        let items = engine
            .search(&SearchFilter::default())
            .expect("query empty history");
        assert!(
            items.is_empty(),
            "local image clipboard record must never insert into clipboard history"
        );

        engine.shutdown();
    }
}
