use super::{lock_unpoisoned, AppState, PasteTarget};
use std::{
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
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

pub(super) fn wait_for_hotkey_release() -> bool {
    let deadline = Instant::now() + Duration::from_millis(250);
    loop {
        let released = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } >= 0);
        if released {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
