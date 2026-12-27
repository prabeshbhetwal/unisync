use crate::PlatformError;
use serde::Serialize;
use std::ffi::c_void;
use std::mem::{size_of, size_of_val};
use std::ptr;
use std::time::{Duration, Instant};
use tracing::debug;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER,
    ERROR_INVALID_WINDOW_HANDLE, HWND, POINT,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWCP_ROUND, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindow, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    GWL_EXSTYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

const VK_V: u16 = 0x56;
/// Benign unassigned VK used to mask Win-key release so Windows Explorer never opens the Start Menu.
const VK_WIN_MASK: u16 = 0xFF;

/// Marks a floating quick-picker HWND as non-activating (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`)
/// so summoning or clicking a clipboard card never steals focus from the user's active app.
pub fn make_hwnd_non_activating(hwnd: isize) -> Result<(), PlatformError> {
    if hwnd == 0 || unsafe { IsWindow(hwnd as HWND) } == 0 {
        return Err(PlatformError::Win32 {
            api: "IsWindow",
            code: ERROR_INVALID_WINDOW_HANDLE,
        });
    }
    let hwnd = hwnd as HWND;
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let updated = ex_style | (WS_EX_NOACTIVATE as isize) | (WS_EX_TOOLWINDOW as isize);
        SetLastError(0);
        let prev = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, updated);
        if prev == 0 {
            let err = GetLastError();
            if err != 0 {
                return Err(PlatformError::Win32 {
                    api: "SetWindowLongPtrW",
                    code: err,
                });
            }
        }
    }
    Ok(())
}

/// Disables Windows DWM show/hide transition animations (`DWMWA_TRANSITIONS_FORCEDISABLED = 1`)
/// for instant `0ms` snap and requests Windows 11 rounded corners (`DWMWCP_ROUND`), treating
/// unsupported corner-preference responses on Windows 10 as a graceful no-op.
pub fn disable_dwm_transitions_and_round(hwnd: isize) -> Result<(), PlatformError> {
    if hwnd == 0 || unsafe { IsWindow(hwnd as HWND) } == 0 {
        return Err(PlatformError::Win32 {
            api: "IsWindow",
            code: ERROR_INVALID_WINDOW_HANDLE,
        });
    }
    let hwnd_win = hwnd as HWND;

    let force_disabled: i32 = 1;
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd_win,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            &force_disabled as *const i32 as *const c_void,
            size_of::<i32>() as u32,
        )
    };
    if hr < 0 {
        return Err(PlatformError::Win32 {
            api: "DwmSetWindowAttribute(DWMWA_TRANSITIONS_FORCEDISABLED)",
            code: hr as u32,
        });
    }

    let corner_pref = DWMWCP_ROUND;
    let round_hr = unsafe {
        DwmSetWindowAttribute(
            hwnd_win,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner_pref as *const _ as *const c_void,
            size_of_val(&corner_pref) as u32,
        )
    };
    if round_hr < 0 {
        debug!(
            hresult = format_args!("0x{:08X}", round_hr as u32),
            "DWMWA_WINDOW_CORNER_PREFERENCE unavailable on this Windows build; continuing"
        );
    }

    Ok(())
}

/// Configures an interactive quick-overlay window (`WS_EX_TOOLWINDOW | WS_EX_TOPMOST`, explicitly
/// clearing `WS_EX_NOACTIVATE` and `WS_EX_APPWINDOW`) so WebView2 receives native keyboard and
/// IME input with zero global keyboard hooks, applies topmost frame flags via `SetWindowPos`,
/// and disables DWM fade animations with rounded corners.
pub fn configure_instant_overlay_window(hwnd: isize) -> Result<(), PlatformError> {
    if hwnd == 0 || unsafe { IsWindow(hwnd as HWND) } == 0 {
        return Err(PlatformError::Win32 {
            api: "IsWindow",
            code: ERROR_INVALID_WINDOW_HANDLE,
        });
    }
    let hwnd_win = hwnd as HWND;

    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE);
        let updated = (ex_style
            & !(WS_EX_NOACTIVATE as isize)
            & !(WS_EX_APPWINDOW as isize))
            | (WS_EX_TOOLWINDOW as isize)
            | (WS_EX_TOPMOST as isize);
        SetLastError(0);
        let prev = SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, updated);
        if prev == 0 {
            let err = GetLastError();
            if err != 0 {
                return Err(PlatformError::Win32 {
                    api: "SetWindowLongPtrW",
                    code: err,
                });
            }
        }

        let ok = SetWindowPos(
            hwnd_win,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
        if ok == 0 {
            return Err(PlatformError::Win32 {
                api: "SetWindowPos",
                code: GetLastError(),
            });
        }
    }

    disable_dwm_transitions_and_round(hwnd)
}

/// Metadata describing a target Win32 foreground window for truthful overlay target labeling
/// (e.g. `"Paste → VS Code"`) and UIPI elevation handling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForegroundAppInfo {
    pub hwnd: isize,
    pub process_name: String,
    pub executable_name: String,
    pub window_title: String,
    pub is_elevated: bool,
}

fn extract_executable_name(exe_path_or_name: &str) -> String {
    let trimmed = exe_path_or_name.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .rsplit(['\\', '/'])
        .find(|seg| !seg.is_empty())
        .unwrap_or("")
        .to_string()
}

fn title_case_token(token: &str) -> String {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(token.len());
    for upper in first.to_uppercase() {
        out.push(upper);
    }
    out.push_str(chars.as_str());
    out
}

/// Converts a Windows executable path or filename (e.g. `C:\...\Code.exe`, `msedge.exe`,
/// `WindowsTerminal.exe`) into a concise human-friendly application display name.
pub fn normalize_process_display_name(exe_path_or_name: &str) -> String {
    let filename = extract_executable_name(exe_path_or_name);
    if filename.is_empty() {
        return String::new();
    }
    let bytes = filename.as_bytes();
    let stem = if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
        &filename[..filename.len() - 4]
    } else {
        filename.as_str()
    };
    let stem = stem.trim();
    if stem.is_empty() {
        return String::new();
    }

    let lower = stem.to_ascii_lowercase();
    let known = match lower.as_str() {
        "code" => Some("VS Code"),
        "code - insiders" | "code-insiders" => Some("VS Code Insiders"),
        "cursor" => Some("Cursor"),
        "windsurf" => Some("Windsurf"),
        "zed" => Some("Zed"),
        "chrome" => Some("Chrome"),
        "msedge" => Some("Edge"),
        "firefox" => Some("Firefox"),
        "brave" => Some("Brave"),
        "arc" => Some("Arc"),
        "opera" => Some("Opera"),
        "vivaldi" => Some("Vivaldi"),
        "windowsterminal" | "wt" => Some("Windows Terminal"),
        "powershell" | "pwsh" => Some("PowerShell"),
        "cmd" => Some("Command Prompt"),
        "wezterm-gui" | "wezterm" => Some("WezTerm"),
        "alacritty" => Some("Alacritty"),
        "mintty" => Some("Git Bash"),
        "explorer" => Some("File Explorer"),
        "notepad" => Some("Notepad"),
        "notepad++" => Some("Notepad++"),
        "sublime_text" => Some("Sublime Text"),
        "winword" => Some("Word"),
        "excel" => Some("Excel"),
        "powerpnt" => Some("PowerPoint"),
        "outlook" | "olk" => Some("Outlook"),
        "onenote" => Some("OneNote"),
        "ms-teams" | "teams" => Some("Teams"),
        "slack" => Some("Slack"),
        "discord" => Some("Discord"),
        "telegram" => Some("Telegram"),
        "whatsapp" => Some("WhatsApp"),
        "signal" => Some("Signal"),
        "figma" => Some("Figma"),
        "notion" => Some("Notion"),
        "obsidian" => Some("Obsidian"),
        "linear" => Some("Linear"),
        "postman" => Some("Postman"),
        "idea64" => Some("IntelliJ IDEA"),
        "pycharm64" => Some("PyCharm"),
        "webstorm64" => Some("WebStorm"),
        "rustrover64" => Some("RustRover"),
        "clion64" => Some("CLion"),
        "goland64" => Some("GoLand"),
        "rider64" => Some("Rider"),
        "devenv" => Some("Visual Studio"),
        "taskmgr" => Some("Task Manager"),
        "mmc" => Some("Management Console"),
        "regedit" => Some("Registry Editor"),
        "1password" => Some("1Password"),
        "bitwarden" => Some("Bitwarden"),
        "keepassxc" => Some("KeePassXC"),
        "keepass" => Some("KeePass"),
        "putty" => Some("PuTTY"),
        "unisync" | "unisync-desktop" => Some("UniSync"),
        _ => None,
    };
    if let Some(name) = known {
        return name.to_string();
    }

    stem.split(['_', '-'])
        .flat_map(|part| part.split_whitespace())
        .filter(|part| !part.is_empty())
        .map(title_case_token)
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
        .trim()
        .to_string()
}

fn query_process_image_path(proc_handle: *mut c_void) -> Option<String> {
    let mut cap = 512usize;
    for _ in 0..4 {
        let mut buf = vec![0u16; cap];
        let mut size = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(proc_handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut size)
        };
        if ok != 0 {
            let path = String::from_utf16_lossy(&buf[..size as usize]);
            if !path.is_empty() {
                return Some(path);
            }
            return None;
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_INSUFFICIENT_BUFFER && cap < 4096 {
            cap = (cap * 2).min(4096);
            continue;
        }
        return None;
    }
    None
}

/// Inspects a specific Win32 `HWND` and returns its display process name, executable name,
/// window title, and UIPI elevation state (`ERROR_ACCESS_DENIED` handled cleanly as elevated).
pub fn get_app_info_for_hwnd(hwnd: isize) -> Option<ForegroundAppInfo> {
    if hwnd == 0 {
        return None;
    }
    let hwnd_win = hwnd as HWND;
    if unsafe { IsWindow(hwnd_win) } == 0 {
        return None;
    }

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd_win, &mut pid);
    }
    if pid == 0 {
        return None;
    }

    let window_title = read_window_title(hwnd_win);
    let self_elevated = process_is_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false);
    let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };

    if proc_handle.is_null() {
        let err = unsafe { GetLastError() };
        let is_elevated = !self_elevated && err == ERROR_ACCESS_DENIED;
        let process_name = if !window_title.is_empty() {
            window_title.clone()
        } else if is_elevated {
            "Administrator".to_string()
        } else {
            String::new()
        };
        return Some(ForegroundAppInfo {
            hwnd,
            process_name,
            executable_name: String::new(),
            window_title,
            is_elevated,
        });
    }

    let full_path = query_process_image_path(proc_handle);
    let is_elevated = if self_elevated {
        false
    } else {
        match process_is_elevated(proc_handle) {
            Ok(elevated) => elevated,
            Err(err) => err == ERROR_ACCESS_DENIED,
        }
    };
    unsafe {
        CloseHandle(proc_handle);
    }

    let executable_name = full_path
        .as_deref()
        .map(extract_executable_name)
        .unwrap_or_default();
    let mut process_name = full_path
        .as_deref()
        .map(normalize_process_display_name)
        .unwrap_or_default();

    if !window_title.is_empty()
        && (executable_name.eq_ignore_ascii_case("ApplicationFrameHost.exe")
            || process_name.is_empty())
    {
        process_name = window_title.clone();
    }

    Some(ForegroundAppInfo {
        hwnd,
        process_name,
        executable_name,
        window_title,
        is_elevated,
    })
}

/// Captures [`ForegroundAppInfo`] for the currently focused Win32 foreground window.
/// Returns `None` cleanly when no foreground window exists (e.g. locked desktop / UAC screen).
pub fn get_foreground_app_info() -> Option<ForegroundAppInfo> {
    get_foreground_hwnd().and_then(get_app_info_for_hwnd)
}

/// Returns the current physical cursor position `(x, y)` in virtual-screen coordinates
/// for anchoring the default compact vertical quick-picker popover.
pub fn get_cursor_screen_pos() -> Result<(i32, i32), PlatformError> {
    let mut pt = POINT { x: 0, y: 0 };
    let ok = unsafe { GetCursorPos(&mut pt) };
    if ok == 0 {
        return Err(PlatformError::Win32 {
            api: "GetCursorPos",
            code: unsafe { GetLastError() },
        });
    }
    Ok((pt.x, pt.y))
}

/// Captures the currently focused top-level Win32 `HWND` before showing UniSync so auto-paste
/// can explicitly restore focus to the user's target application.
pub fn get_foreground_hwnd() -> Option<isize> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        None
    } else {
        Some(hwnd as isize)
    }
}

/// Explicitly restores foreground focus to `hwnd` and polls `GetForegroundWindow()` up to
/// `timeout` so `SendInput` does not race DWM window activation.
pub fn restore_foreground_hwnd(hwnd_raw: isize, timeout: Duration) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = hwnd_raw as HWND;
    if unsafe { IsWindow(hwnd) } == 0 {
        return false;
    }
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let deadline = Instant::now() + timeout;
    loop {
        if unsafe { GetForegroundWindow() } == hwnd {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10).min(deadline - now));
    }
}

fn process_is_elevated(process: *mut c_void) -> Result<bool, u32> {
    let mut token: *mut c_void = ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
        return Err(unsafe { GetLastError() });
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut TOKEN_ELEVATION as *mut c_void,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };
    let last_err = if ok == 0 {
        unsafe { GetLastError() }
    } else {
        0
    };
    unsafe {
        CloseHandle(token);
    }
    if ok == 0 {
        Err(last_err)
    } else {
        Ok(elevation.TokenIsElevated != 0)
    }
}

/// Returns `true` if the currently focused window runs at a higher privilege level (elevated Admin
/// while UniSync runs standard-user), where Windows UIPI silently drops `SendInput` keystrokes.
pub fn is_foreground_window_elevated() -> bool {
    let self_elevated = process_is_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false);
    if self_elevated {
        return false;
    }
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(fg, &mut pid);
    }
    if pid == 0 {
        return false;
    }
    let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if proc_handle.is_null() {
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    let elevated = match process_is_elevated(proc_handle) {
        Ok(elevated) => elevated,
        Err(err) => err == ERROR_ACCESS_DENIED,
    };
    unsafe {
        CloseHandle(proc_handle);
    }
    elevated
}

fn is_extended_vk(vk: u16) -> bool {
    matches!(vk, VK_RCONTROL | VK_RMENU | VK_LWIN | VK_RWIN)
}

fn make_key_input_with_scan(vk: u16, scan: u16, key_up: bool) -> INPUT {
    let mut flags = if key_up { KEYEVENTF_KEYUP } else { 0 };
    if is_extended_vk(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn make_key_input(vk: u16, key_up: bool) -> INPUT {
    let scan = if vk == VK_WIN_MASK {
        0
    } else {
        unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 }
    };
    make_key_input_with_scan(vk, scan, key_up)
}

const SIDE_MODIFIERS: [u16; 8] = [
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LMENU,
    VK_RMENU,
    VK_LWIN,
    VK_RWIN,
    VK_LCONTROL,
    VK_RCONTROL,
];

/// Builds the modifier-release and `Ctrl+V` `INPUT` sequences using side-specific VKs,
/// hardware scan codes, `KEYEVENTF_EXTENDEDKEY` flags, and Win-key masking so releasing
/// `VK_LWIN`/`VK_RWIN` never opens the Windows Start Menu.
pub(crate) fn build_paste_input_batches(
    held_modifiers: &[u16],
    scan_lookup: impl Fn(u16) -> u16,
) -> (Vec<INPUT>, Vec<INPUT>) {
    let mut release = Vec::with_capacity(held_modifiers.len() + 2);
    let has_win = held_modifiers
        .iter()
        .any(|&vk| vk == VK_LWIN || vk == VK_RWIN);
    if has_win {
        // Inject a harmless non-Win key press/release before releasing Win so Explorer suppresses Start Menu.
        release.push(make_key_input_with_scan(VK_WIN_MASK, 0, false));
        release.push(make_key_input_with_scan(VK_WIN_MASK, 0, true));
    }
    for &vk in &SIDE_MODIFIERS {
        if held_modifiers.contains(&vk) {
            release.push(make_key_input_with_scan(vk, scan_lookup(vk), true));
        }
    }

    let ctrl_scan = scan_lookup(VK_LCONTROL);
    let v_scan = scan_lookup(VK_V);
    let paste = vec![
        make_key_input_with_scan(VK_LCONTROL, ctrl_scan, false),
        make_key_input_with_scan(VK_V, v_scan, false),
        make_key_input_with_scan(VK_V, v_scan, true),
        make_key_input_with_scan(VK_LCONTROL, ctrl_scan, true),
    ];
    (release, paste)
}

fn send_batch(inputs: &[INPUT]) -> Result<(), PlatformError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(PlatformError::Win32 {
            api: "SendInput",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

/// Injects a clean synthetic `Ctrl+V` into the currently focused application using Win32 `SendInput`.
/// Releases any physically held Shift/Alt/Win/Ctrl side modifiers first (masking Win-key release
/// to suppress the Start Menu), settles briefly, and rejects UIPI-elevated target windows cleanly.
pub fn simulate_paste_ctrl_v() -> Result<(), PlatformError> {
    if is_foreground_window_elevated() {
        return Err(PlatformError::Other(
            "Copied to clipboard — press Ctrl+V (target window runs as Administrator)".into(),
        ));
    }

    let mut held = Vec::with_capacity(SIDE_MODIFIERS.len());
    for vk in SIDE_MODIFIERS {
        let state = unsafe { GetAsyncKeyState(vk as i32) };
        if (state as u16 & 0x8000) != 0 {
            held.push(vk);
        }
    }

    let (release_batch, paste_batch) = build_paste_input_batches(&held, |vk| {
        if vk == VK_WIN_MASK {
            0
        } else {
            unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 }
        }
    });

    if !release_batch.is_empty() {
        send_batch(&release_batch)?;
        // Give the target app's input queue a brief settle window to process modifier key-ups.
        std::thread::sleep(Duration::from_millis(12));
    }

    // Keep make_key_input referenced cleanly if needed in single-key helpers.
    let _ = make_key_input;
    send_batch(&paste_batch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_screen_pos_handles_interactive_or_locked_desktop() {
        match get_cursor_screen_pos() {
            Ok((x, y)) => assert!(x > -32_000 && x < 32_000 && y > -32_000 && y < 32_000),
            // ERROR_ACCESS_DENIED (5) is expected when tests run while the Windows desktop is locked
            Err(PlatformError::Win32 { code: 5, .. }) => {}
            Err(other) => panic!("unexpected GetCursorPos error: {other}"),
        }
    }

    #[test]
    fn paste_input_batches_release_side_modifiers_mask_win_key_and_set_extended_flags() {
        let fake_scan = |vk: u16| match vk {
            VK_LSHIFT => 0x2A,
            VK_LCONTROL => 0x1D,
            VK_RCONTROL => 0x1D,
            VK_LWIN => 0x5B,
            VK_V => 0x2F,
            _ => 0,
        };

        let (release, paste) =
            build_paste_input_batches(&[VK_LSHIFT, VK_LWIN, VK_RCONTROL], fake_scan);

        // Must inject Win-key mask down+up BEFORE releasing VK_LWIN so Start Menu never opens.
        assert_eq!(release.len(), 5);
        unsafe {
            assert_eq!(release[0].Anonymous.ki.wVk, VK_WIN_MASK);
            assert_eq!(release[0].Anonymous.ki.dwFlags, 0);
            assert_eq!(release[1].Anonymous.ki.wVk, VK_WIN_MASK);
            assert_eq!(release[1].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);

            assert_eq!(release[2].Anonymous.ki.wVk, VK_LSHIFT);
            assert_eq!(release[2].Anonymous.ki.wScan, 0x2A);
            assert_eq!(release[2].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);

            assert_eq!(release[3].Anonymous.ki.wVk, VK_LWIN);
            assert_eq!(
                release[3].Anonymous.ki.dwFlags,
                KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY
            );

            assert_eq!(release[4].Anonymous.ki.wVk, VK_RCONTROL);
            assert_eq!(
                release[4].Anonymous.ki.dwFlags,
                KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY
            );

            // Paste batch: LControl down, V down, V up, LControl up with hardware scan codes.
            assert_eq!(paste.len(), 4);
            assert_eq!(paste[0].Anonymous.ki.wVk, VK_LCONTROL);
            assert_eq!(paste[0].Anonymous.ki.wScan, 0x1D);
            assert_eq!(paste[0].Anonymous.ki.dwFlags, 0);
            assert_eq!(paste[1].Anonymous.ki.wVk, VK_V);
            assert_eq!(paste[1].Anonymous.ki.wScan, 0x2F);
            assert_eq!(paste[1].Anonymous.ki.dwFlags, 0);
            assert_eq!(paste[2].Anonymous.ki.wVk, VK_V);
            assert_eq!(paste[2].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
            assert_eq!(paste[3].Anonymous.ki.wVk, VK_LCONTROL);
            assert_eq!(paste[3].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
        }
    }

    #[test]
    fn paste_input_batches_emit_empty_release_when_no_modifiers_held() {
        let (release, paste) = build_paste_input_batches(&[], |_| 0x10);
        assert!(release.is_empty());
        assert_eq!(paste.len(), 4);
    }

    #[test]
    fn normalize_process_display_name_maps_known_apps_and_paths() {
        assert_eq!(
            normalize_process_display_name(
                r"C:\Users\dev\AppData\Local\Programs\Microsoft VS Code\Code.exe"
            ),
            "VS Code"
        );
        assert_eq!(normalize_process_display_name("msedge.exe"), "Edge");
        assert_eq!(
            normalize_process_display_name("C:/Program Files/Google/Chrome/Application/chrome.EXE"),
            "Chrome"
        );
        assert_eq!(
            normalize_process_display_name("WindowsTerminal.exe"),
            "Windows Terminal"
        );
        assert_eq!(normalize_process_display_name("pwsh.exe"), "PowerShell");
        assert_eq!(normalize_process_display_name("notepad++.exe"), "Notepad++");
        assert_eq!(normalize_process_display_name("1Password.exe"), "1Password");
        assert_eq!(normalize_process_display_name("Taskmgr.exe"), "Task Manager");
        assert_eq!(
            normalize_process_display_name(r#""C:\Tools\my_custom-editor.exe""#),
            "My Custom Editor"
        );
        assert_eq!(normalize_process_display_name("MyApp.exe"), "MyApp");
        assert_eq!(normalize_process_display_name(""), "");
        assert_eq!(normalize_process_display_name("   .exe  "), "");
        // Non-ASCII / multi-byte UTF-8 names must never panic on char-boundary slicing.
        assert_eq!(normalize_process_display_name("日本語"), "日本語");
        assert_eq!(normalize_process_display_name(r"C:\Apps\日本語"), "日本語");
        assert_eq!(normalize_process_display_name("日本語.EXE"), "日本語");
        assert_eq!(normalize_process_display_name("ééa"), "Ééa");
        assert_eq!(normalize_process_display_name("アプリ.exe"), "アプリ");
    }

    #[test]
    fn dwm_and_overlay_reject_invalid_hwnds_cleanly() {
        for bad_hwnd in [0isize, -1isize, 0x0000_0000_0000_1337isize] {
            assert!(matches!(
                disable_dwm_transitions_and_round(bad_hwnd),
                Err(PlatformError::Win32 {
                    api: "IsWindow",
                    code: ERROR_INVALID_WINDOW_HANDLE,
                })
            ));
            assert!(matches!(
                configure_instant_overlay_window(bad_hwnd),
                Err(PlatformError::Win32 {
                    api: "IsWindow",
                    code: ERROR_INVALID_WINDOW_HANDLE,
                })
            ));
            assert!(get_app_info_for_hwnd(bad_hwnd).is_none());
        }
    }

    #[test]
    fn foreground_app_info_live_probe_is_locked_desktop_safe() {
        fn assert_app_info_traits<T: std::fmt::Debug + Clone + PartialEq + Eq + Serialize>() {}
        assert_app_info_traits::<ForegroundAppInfo>();

        if let Some(info) = get_foreground_app_info() {
            assert_ne!(info.hwnd, 0);
            // Round-trip via explicit HWND lookup should succeed consistently unless focus closed mid-test.
            let _ = get_app_info_for_hwnd(info.hwnd);
        }
    }

    #[test]
    fn configure_instant_overlay_and_app_info_work_on_real_hidden_hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_POPUP,
        };

        struct OwnedHwnd(HWND);
        impl Drop for OwnedHwnd {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        DestroyWindow(self.0);
                    }
                }
            }
        }

        let class_name: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "UniSync Instant Overlay Probe\0".encode_utf16().collect();
        let raw_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_APPWINDOW,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                332,
                200,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        assert!(!raw_hwnd.is_null(), "CreateWindowExW failed in test");
        let _guard = OwnedHwnd(raw_hwnd);
        let hwnd = raw_hwnd as isize;

        configure_instant_overlay_window(hwnd)
            .expect("configure_instant_overlay_window should succeed on a real popup HWND");

        let ex_style = unsafe { GetWindowLongPtrW(raw_hwnd, GWL_EXSTYLE) };
        assert_ne!(ex_style & (WS_EX_TOOLWINDOW as isize), 0);
        assert_ne!(ex_style & (WS_EX_TOPMOST as isize), 0);
        assert_eq!(ex_style & (WS_EX_NOACTIVATE as isize), 0);
        assert_eq!(ex_style & (WS_EX_APPWINDOW as isize), 0);

        let info = get_app_info_for_hwnd(hwnd)
            .expect("get_app_info_for_hwnd should resolve owned test window");
        assert_eq!(info.hwnd, hwnd);
        assert_eq!(info.window_title, "UniSync Instant Overlay Probe");
        assert!(
            info.executable_name.to_ascii_lowercase().ends_with(".exe"),
            "expected .exe executable name, got {:?}",
            info.executable_name
        );
        assert!(!info.process_name.is_empty());
        assert!(!info.is_elevated);
    }
}
