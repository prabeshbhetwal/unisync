use crate::PlatformError;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HWND, POINT};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindow,
    SetForegroundWindow, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

const VK_V: u16 = 0x56;
/// Benign unassigned VK used to mask Win-key release so Windows Explorer never opens the Start Menu.
const VK_WIN_MASK: u16 = 0xFF;

/// Marks a floating quick-picker HWND as non-activating (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`)
/// so summoning or clicking a clipboard card never steals focus from the user's active app.
pub fn make_hwnd_non_activating(hwnd: isize) -> Result<(), PlatformError> {
    let hwnd = hwnd as HWND;
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let updated = ex_style | (WS_EX_NOACTIVATE as isize) | (WS_EX_TOOLWINDOW as isize);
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

fn process_is_elevated(process: *mut c_void) -> Option<bool> {
    let mut token: *mut c_void = ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
        return None;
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
    unsafe {
        CloseHandle(token);
    }
    if ok == 0 {
        None
    } else {
        Some(elevation.TokenIsElevated != 0)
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
        Some(elevated) => elevated,
        None => {
            let err = unsafe { GetLastError() };
            err == ERROR_ACCESS_DENIED
        }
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
}
