use crate::PlatformError;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_SZ,
};

fn to_wide_nul(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Enables or disables UniSync login autostart in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn set_autostart(enabled: bool, exe_path: &Path) -> Result<(), PlatformError> {
    let subkey = to_wide_nul(OsStr::new(
        r"Software\Microsoft\Windows\CurrentVersion\Run",
    ));
    let value_name = to_wide_nul(OsStr::new("UniSync"));

    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if status != 0 {
        return Err(PlatformError::Win32 {
            api: "RegOpenKeyExW",
            code: status,
        });
    }

    let result = if enabled {
        let cmd = format!("\"{}\" --minimized", exe_path.display());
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

/// On-demand built-in Windows OCR using WinRT `Windows.Media.Ocr.OcrEngine` (zero Tesseract bundle!).
/// Accepts raw PNG/JPEG/BMP bytes and returns recognized text.
pub fn recognize_text_from_image_bytes(image_bytes: &[u8]) -> Result<String, PlatformError> {
    let tmp_path = std::env::temp_dir().join(format!(
        "unisync-ocr-{}.png",
        uuid::Uuid::now_v7()
    ));
    std::fs::write(&tmp_path, image_bytes)?;

    let script = r#"
$ErrorActionPreference = 'Stop'
$path = $env:UNISYNC_OCR_IMAGE
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]
function Await($WinRtTask, $ResultType) {
    $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
    $netTask.Result
}
[Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime] | Out-Null
[Windows.Media.Ocr.OcrEngine,Windows.Media.Ocr,ContentType=WindowsRuntime] | Out-Null
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($path)) ([Windows.Storage.StorageFile])
$stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if ($null -eq $engine) { throw 'WinRT OcrEngine unavailable for user profile languages' }
$res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Write-Output $res.Text
"#;

    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("UNISYNC_OCR_IMAGE", &tmp_path)
        .output();

    let _ = std::fs::remove_file(&tmp_path);

    let output = output.map_err(|e| PlatformError::Ocr(e.to_string()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PlatformError::Ocr(stderr.trim().to_string()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}
