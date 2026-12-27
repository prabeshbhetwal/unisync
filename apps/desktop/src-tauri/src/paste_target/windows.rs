use super::{lock_unpoisoned, send_if_focused, AppState, PasteTarget, COPY_ONLY};
use std::{
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD,
            KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL,
            VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
        },
        WindowsAndMessaging::{
            GetClassNameW, GetWindowThreadProcessId, EVENT_SYSTEM_FOREGROUND,
            WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
        },
    },
};

static TRACKED_STATE: Mutex<Option<Weak<AppState>>> = Mutex::new(None);

pub(super) fn window_pid(hwnd: isize) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(hwnd as _), Some(&mut pid)) };
    pid
}

pub(super) fn target_for_window(hwnd: isize) -> Option<PasteTarget> {
    let pid = window_pid(hwnd);
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let mut class = [0; 128];
    let len = unsafe { GetClassNameW(HWND(hwnd as _), &mut class) } as usize;
    if matches!(
        String::from_utf16_lossy(&class[..len]).as_str(),
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
    ) {
        return None;
    }
    Some(PasteTarget::Windows { hwnd, pid })
}

unsafe extern "system" fn track_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    window: HWND,
    _object: i32,
    _child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let Some(target) = target_for_window(window.0 as isize) else {
        return;
    };
    if let Some(state) = lock_unpoisoned(&TRACKED_STATE)
        .as_ref()
        .and_then(Weak::upgrade)
    {
        *lock_unpoisoned(&state.last_external_paste_target) = Some(target);
    }
}

pub(crate) struct ForegroundTracker(isize);

impl ForegroundTracker {
    pub(crate) fn start(state: &Arc<AppState>) -> Option<Self> {
        let handle = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(track_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if handle.0.is_null() {
            return None;
        }
        *lock_unpoisoned(&TRACKED_STATE) = Some(Arc::downgrade(state));
        Some(Self(handle.0 as isize))
    }
}

impl Drop for ForegroundTracker {
    fn drop(&mut self) {
        *lock_unpoisoned(&TRACKED_STATE) = None;
        let _ = unsafe { UnhookWinEvent(HWINEVENTHOOK(self.0 as _)) };
    }
}

const MODIFIERS: [VIRTUAL_KEY; 5] = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN];

fn modifiers_released() -> bool {
    MODIFIERS
        .into_iter()
        .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } >= 0)
}

fn wait_for_hotkey_release(focused: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        if !focused() {
            return false;
        }
        if modifiers_released() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn paste_to_focused(hwnd: isize, pid: u32) -> Result<(), String> {
    use unisync_platform_windows::{
        get_foreground_hwnd, is_foreground_window_elevated, restore_foreground_hwnd,
    };

    let focused = || get_foreground_hwnd() == Some(hwnd) && window_pid(hwnd) == pid;
    if window_pid(hwnd) != pid
        || (!focused() && !restore_foreground_hwnd(hwnd, Duration::from_millis(250)))
        || !wait_for_hotkey_release(focused)
    {
        return Err(COPY_ONLY.into());
    }
    if is_foreground_window_elevated() {
        return Err(
            "Copied to the clipboard. The target runs as Administrator. Use Ctrl+V.".into(),
        );
    }

    let key = |virtual_key: VIRTUAL_KEY, release: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: virtual_key,
                wScan: unsafe { MapVirtualKeyW(u32::from(virtual_key.0), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: if release {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                ..Default::default()
            },
        },
    };
    let paste = [
        key(VK_LCONTROL, false),
        key(VK_V, false),
        key(VK_V, true),
        key(VK_LCONTROL, true),
    ];
    // Send one batch after the last foreground check. Do not release somebody else's modifiers.
    send_if_focused(
        || modifiers_released() && focused(),
        || {
            let sent = unsafe { SendInput(&paste, std::mem::size_of::<INPUT>() as i32) };
            if sent == paste.len() as u32 {
                Ok(())
            } else {
                Err(COPY_ONLY.into())
            }
        },
    )
}
