use std::ffi::{c_char, c_void};
use std::ptr;

type CfRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(allocator: CfRef, text: *const c_char, encoding: u32) -> CfRef;
    fn CFRelease(value: CfRef);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> CfRef;
    fn AXUIElementCopyAttributeValue(element: CfRef, attribute: CfRef, value: *mut CfRef) -> i32;
    fn AXUIElementGetPid(element: CfRef, pid: *mut i32) -> i32;
    fn CGEventCreateKeyboardEvent(source: CfRef, key: u16, key_down: bool) -> CfRef;
    fn CGEventSetFlags(event: CfRef, flags: u64);
    fn CGEventPostToPid(pid: i32, event: CfRef);
}

struct OwnedCf(CfRef);

impl OwnedCf {
    fn new(value: CfRef) -> Option<Self> {
        (!value.is_null()).then(|| Self(value))
    }
}

impl Drop for OwnedCf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub(super) fn focused_pid() -> Option<i32> {
    const UTF8: u32 = 0x0800_0100;
    unsafe {
        let system = OwnedCf::new(AXUIElementCreateSystemWide())?;
        let attribute = OwnedCf::new(CFStringCreateWithCString(
            ptr::null(),
            c"AXFocusedApplication".as_ptr(),
            UTF8,
        ))?;
        let mut result = ptr::null();
        if AXUIElementCopyAttributeValue(system.0, attribute.0, &mut result) != 0 {
            return None;
        }
        let app = OwnedCf::new(result)?;
        let mut pid = 0;
        (AXUIElementGetPid(app.0, &mut pid) == 0 && pid > 0).then_some(pid)
    }
}

pub(super) fn paste_to_focused(pid: i32) -> Option<()> {
    const COMMAND: u64 = 0x0010_0000;
    let key = unisync_platform_macos::resolve_paste_keycode();
    unsafe {
        let down = OwnedCf::new(CGEventCreateKeyboardEvent(ptr::null(), key, true))?;
        let up = OwnedCf::new(CGEventCreateKeyboardEvent(ptr::null(), key, false))?;
        CGEventSetFlags(down.0, COMMAND);
        CGEventSetFlags(up.0, COMMAND);
        if focused_pid() != Some(pid) {
            return None;
        }
        CGEventPostToPid(pid, down.0);
        CGEventPostToPid(pid, up.0);
    }
    Some(())
}
