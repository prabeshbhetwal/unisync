use crate::ffi;
use crate::PlatformError;

/// Runs the fast Apple Vision text-recognition path on encoded image bytes.
pub fn recognize_text_from_image_bytes(image_bytes: &[u8]) -> Result<String, PlatformError> {
    recognize_text(image_bytes, false)
}

/// Runs Apple Vision with language detection and correction for a more thorough scan.
pub fn recognize_text_thoroughly(image_bytes: &[u8]) -> Result<String, PlatformError> {
    recognize_text(image_bytes, true)
}

fn recognize_text(image_bytes: &[u8], thorough: bool) -> Result<String, PlatformError> {
    if image_bytes.is_empty() {
        return Err(PlatformError::InvalidArgument(
            "image_bytes must not be empty".into(),
        ));
    }

    let (status, buf) = ffi::call_swift_buf(|out_ptr, out_len| unsafe {
        ffi::unisync_macos_vision_ocr(
            image_bytes.as_ptr(),
            image_bytes.len(),
            thorough,
            out_ptr,
            out_len,
        )
    });

    if status == 0 {
        Ok(buf.to_string_lossy())
    } else {
        Err(PlatformError::Ocr(format!(
            "Vision OCR failed (status {status}): {}",
            buf.to_string_lossy()
        )))
    }
}

/// Programmatically renders high-contrast black text on a white background into raw PNG bytes
/// via CoreGraphics + CoreText (headless, useful for Vision OCR testing & diagnostics).
pub fn render_text_png(text: &str, width: i32, height: i32) -> Result<Vec<u8>, PlatformError> {
    if text.is_empty() || width <= 0 || height <= 0 {
        return Err(PlatformError::InvalidArgument(
            "text must be non-empty and dimensions positive".into(),
        ));
    }

    let (status, buf) = ffi::call_swift_buf(|out_ptr, out_len| unsafe {
        ffi::unisync_macos_render_text_png(
            text.as_ptr(),
            text.len(),
            width,
            height,
            out_ptr,
            out_len,
        )
    });

    if status == 0 {
        Ok(buf.to_vec())
    } else {
        Err(PlatformError::Ocr(format!(
            "failed to render test PNG (status {status}): {}",
            buf.to_string_lossy()
        )))
    }
}
