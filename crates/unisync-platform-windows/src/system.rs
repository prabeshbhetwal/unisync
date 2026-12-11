use crate::media::{sniff_image_format, ClipboardImageFormat};
use crate::PlatformError;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const OCR_TIMEOUT: Duration = Duration::from_secs(15);

fn to_wide_nul(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub(crate) fn format_autostart_command(exe_path: &Path) -> String {
    let raw = exe_path.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"');
    format!("\"{trimmed}\" --minimized")
}

/// Enables or disables UniSync login autostart in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn set_autostart(enabled: bool, exe_path: &Path) -> Result<(), PlatformError> {
    let subkey = to_wide_nul(OsStr::new(
        r"Software\Microsoft\Windows\CurrentVersion\Run",
    ));
    let value_name = to_wide_nul(OsStr::new("UniSync"));

    let mut hkey: HKEY = std::ptr::null_mut();
    let status = if enabled {
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        }
    } else {
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        }
    };
    if status != 0 {
        // When disabling, missing Run key means autostart is already absent.
        if !enabled && status == 2 {
            return Ok(());
        }
        return Err(PlatformError::Win32 {
            api: if enabled {
                "RegCreateKeyExW"
            } else {
                "RegOpenKeyExW"
            },
            code: status,
        });
    }

    let result = if enabled {
        let cmd = format_autostart_command(exe_path);
        let wide_val = to_wide_nul(OsStr::new(&cmd));
        let byte_len = (wide_val.len() * 2) as u32;
        let rc = unsafe {
            RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                wide_val.as_ptr() as *const u8,
                byte_len,
            )
        };
        if rc != 0 {
            Err(PlatformError::Win32 {
                api: "RegSetValueExW",
                code: rc,
            })
        } else {
            Ok(())
        }
    } else {
        let rc = unsafe { RegDeleteValueW(hkey, value_name.as_ptr()) };
        // ERROR_FILE_NOT_FOUND (2) is fine when disabling
        if rc != 0 && rc != 2 {
            Err(PlatformError::Win32 {
                api: "RegDeleteValueW",
                code: rc,
            })
        } else {
            Ok(())
        }
    };

    unsafe {
        RegCloseKey(hkey);
    }
    result
}

pub(crate) fn image_extension_for_bytes(bytes: &[u8]) -> &'static str {
    match sniff_image_format(bytes) {
        Some(ClipboardImageFormat::Png) => "png",
        Some(ClipboardImageFormat::Jpeg) => "jpg",
        Some(ClipboardImageFormat::Bmp) => "bmp",
        Some(ClipboardImageFormat::Tiff) => "tif",
        None => "png",
    }
}

fn resolve_powershell_path() -> PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("powershell.exe")
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// On-demand built-in Windows OCR using WinRT `Windows.Media.Ocr.OcrEngine` (zero Tesseract bundle!).
/// Accepts raw PNG/JPEG/BMP/TIFF bytes and returns recognized text.
///
/// Spawns PowerShell silently (`CREATE_NO_WINDOW`), enforces a strict 15-second timeout with
/// forced process termination, writes UTF-8 output via a private RAII-cleaned temp directory
/// (avoiding `[Console]::OutputEncoding` errors under `windows_subsystem = "windows"`).
pub fn recognize_text_from_image_bytes(image_bytes: &[u8]) -> Result<String, PlatformError> {
    if image_bytes.is_empty() {
        return Err(PlatformError::Ocr("image data is empty".into()));
    }

    let work_dir = std::env::temp_dir().join(format!("unisync-ocr-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&work_dir)?;
    let _cleanup = TempDirGuard(work_dir.clone());

    let ext = image_extension_for_bytes(image_bytes);
    let img_path = work_dir.join(format!("input.{ext}"));
    let out_path = work_dir.join("result.txt");
    std::fs::write(&img_path, image_bytes)?;

    let script = r#"
$ErrorActionPreference = 'Stop'
$path = $env:UNISYNC_OCR_IMAGE
$outPath = $env:UNISYNC_OCR_OUT
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]
function Await($WinRtTask, $ResultType) {
    $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    if (-not $netTask.Wait(12000)) { throw 'WinRT OCR operation timed out' }
    $netTask.Result
}
[Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime] | Out-Null
[Windows.Media.Ocr.OcrEngine,Windows.Media.Ocr,ContentType=WindowsRuntime] | Out-Null
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($path)) ([Windows.Storage.StorageFile])
$stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
try {
    $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
    $bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
    try {
        $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
        if ($null -eq $engine) { throw 'WinRT OcrEngine unavailable for user profile languages' }
        $res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
        [System.IO.File]::WriteAllText($outPath, $res.Text, [System.Text.UTF8Encoding]::new($false))
    } finally {
        if ($null -ne $bitmap) { $bitmap.Dispose() }
    }
} finally {
    if ($null -ne $stream) { $stream.Dispose() }
}
"#;

    let mut child = Command::new(resolve_powershell_path())
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("UNISYNC_OCR_IMAGE", &img_path)
        .env("UNISYNC_OCR_OUT", &out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| PlatformError::Ocr(e.to_string()))?;

    // Drain stderr on a helper thread so large error output never fills the OS pipe buffer.
    let stderr_handle = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = std::io::Read::read_to_string(&mut err, &mut buf);
            buf
        })
    });

    let deadline = Instant::now() + OCR_TIMEOUT;
    let status = loop {
        match child.try_wait().map_err(|e| PlatformError::Ocr(e.to_string()))? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    return Err(PlatformError::Ocr("Windows OCR timed out after 15s".into()));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };

    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let msg = stderr.trim();
        return Err(PlatformError::Ocr(if msg.is_empty() {
            format!("Windows OCR exited with {status}")
        } else {
            msg.to_string()
        }));
    }

    let recognized = std::fs::read_to_string(&out_path)
        .map_err(|e| PlatformError::Ocr(format!("failed reading OCR output: {e}")))?;
    Ok(recognized.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_command_quotes_paths_with_spaces_cleanly() {
        assert_eq!(
            format_autostart_command(Path::new(r"C:\Program Files\UniSync\UniSync.exe")),
            r#""C:\Program Files\UniSync\UniSync.exe" --minimized"#
        );
        assert_eq!(
            format_autostart_command(Path::new(r#""C:\UniSync\UniSync.exe""#)),
            r#""C:\UniSync\UniSync.exe" --minimized"#
        );
    }

    #[test]
    fn ocr_extension_sniffing_and_empty_input_validation() {
        assert_eq!(image_extension_for_bytes(b"\x89PNG\r\n\x1a\n1234"), "png");
        assert_eq!(image_extension_for_bytes(b"\xFF\xD8\xFF\xE0"), "jpg");
        assert_eq!(image_extension_for_bytes(b"II*\0rest"), "tif");
        let mut bmp = vec![0u8; 54];
        bmp[0] = b'B';
        bmp[1] = b'M';
        assert_eq!(image_extension_for_bytes(&bmp), "bmp");

        let err = recognize_text_from_image_bytes(b"").unwrap_err();
        assert!(err.to_string().contains("empty"));
    }

    #[test]
    fn temp_dir_guard_cleans_up_on_drop() {
        let dir = std::env::temp_dir().join(format!("unisync-guard-test-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sample.bin"), b"test").unwrap();
        {
            let _guard = TempDirGuard(dir.clone());
            assert!(dir.exists());
        }
        assert!(!dir.exists());
    }
}
