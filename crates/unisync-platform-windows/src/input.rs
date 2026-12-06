use crate::PlatformError;
use std::mem::size_of;
use windows_sys::Win32::Foundation::{GetLastError, HWND, POINT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};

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

fn make_key_input(vk: u16, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Injects a clean synthetic `Ctrl+V` into the currently focused application using Win32 `SendInput`.
/// Releases any physically held Shift/Alt/Win modifiers first so global hotkeys (like `Ctrl+Shift+V`)
/// never accidentally trigger `Ctrl+Shift+V` inside the target app.
pub fn simulate_paste_ctrl_v() -> Result<(), PlatformError> {
    let mut inputs: Vec<INPUT> = Vec::with_capacity(12);

    // Release any currently held modifier keys cleanly
    let modifiers = [
        VK_LSHIFT,
        VK_RSHIFT,
        VK_SHIFT,
        VK_LMENU,
        VK_RMENU,
        VK_MENU,
        VK_LWIN,
        VK_RWIN,
        VK_LCONTROL,
        VK_RCONTROL,
    ];
    for vk in modifiers {
        let state = unsafe { GetAsyncKeyState(vk as i32) };
        if (state as u16 & 0x8000) != 0 {
            inputs.push(make_key_input(vk, true));
        }
    }

    // Press Ctrl+V cleanly
    const VK_V: u16 = 0x56;
    inputs.push(make_key_input(VK_CONTROL, false));
    inputs.push(make_key_input(VK_V, false));
    inputs.push(make_key_input(VK_V, true));
    inputs.push(make_key_input(VK_CONTROL, true));

    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(PlatformError::Win32 {
            api: "SendInput",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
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
}
