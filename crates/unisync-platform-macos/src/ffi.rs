use std::ffi::c_void;
use std::ptr;

pub type LazyFileProvideFn =
    extern "C" fn(token: u64, out_path_ptr: *mut *mut u8, out_path_len: *mut usize) -> i32;
pub type LazyFileFreePathFn = extern "C" fn(path_ptr: *mut u8, path_len: usize);
pub type LazyFileReleaseFn = extern "C" fn(token: u64);
pub type WakeCallbackFn = extern "C" fn(context: *mut c_void);

extern "C" {
    pub fn unisync_macos_free_buffer(ptr: *mut u8, len: usize);

    pub fn unisync_macos_pb_change_count() -> i64;
    pub fn unisync_macos_pb_probe(out_ptr: *mut *mut u8, out_len: *mut usize) -> i32;
    pub fn unisync_macos_pb_read_snapshot(out_ptr: *mut *mut u8, out_len: *mut usize) -> i32;

    pub fn unisync_macos_pb_write_text_if_unchanged(
        origin_ptr: *const u8,
        origin_len: usize,
        plain_ptr: *const u8,
        plain_len: usize,
        url_ptr: *const u8,
        url_len: usize,
        html_ptr: *const u8,
        html_len: usize,
        rtf_ptr: *const u8,
        rtf_len: usize,
        expected_change_count: i64,
    ) -> i64;

    pub fn unisync_macos_pb_write_otp(
        origin_ptr: *const u8,
        origin_len: usize,
        code_ptr: *const u8,
        code_len: usize,
    ) -> i64;

    pub fn unisync_macos_pb_clear_if_matches(
        code_ptr: *const u8,
        code_len: usize,
        expected_change_count: i64,
    ) -> i32;

    pub fn unisync_macos_decode_attributed_body(
        data_ptr: *const u8,
        data_len: usize,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;

    pub fn unisync_macos_pb_write_image(
        origin_ptr: *const u8,
        origin_len: usize,
        bytes_ptr: *const u8,
        bytes_len: usize,
        uti_ptr: *const u8,
        uti_len: usize,
        expected_change_count: i64,
    ) -> i64;

    pub fn unisync_macos_pb_write_lazy_files(
        origin_ptr: *const u8,
        origin_len: usize,
        tokens_ptr: *const u64,
        token_count: usize,
        provide_fn: LazyFileProvideFn,
        free_path_fn: LazyFileFreePathFn,
        release_fn: LazyFileReleaseFn,
        expected_change_count: i64,
    ) -> i64;

    pub fn unisync_macos_pb_write_file_urls(
        origin_ptr: *const u8,
        origin_len: usize,
        urls_ptr: *const u8,
        urls_len: usize,
        expected_change_count: i64,
    ) -> i64;

    pub fn unisync_macos_pb_backup() -> *mut c_void;
    pub fn unisync_macos_pb_restore(handle: *mut c_void);

    pub fn unisync_macos_make_window_non_activating(window_ptr: *mut c_void) -> i32;
    pub fn unisync_macos_configure_non_activating_floating_panel(window_ptr: *mut c_void) -> i32;
    pub fn unisync_macos_configure_key_only_panel(window_ptr: *mut c_void) -> i32;
    pub fn unisync_macos_configure_passive_hud_panel(window_ptr: *mut c_void) -> i32;
    pub fn unisync_macos_summon_key_only_panel(window_ptr: *mut c_void) -> i32;
    pub fn unisync_macos_summon_passive_hud_panel(window_ptr: *mut c_void) -> i32;
    pub fn unisync_macos_dismiss_panel(window_ptr: *mut c_void) -> i32;
    pub fn unisync_macos_panel_self_test(out_ptr: *mut *mut u8, out_len: *mut usize) -> i32;
    pub fn unisync_macos_get_cursor_pos(out_x: *mut f64, out_y: *mut f64) -> i32;
    pub fn unisync_macos_is_accessibility_trusted(prompt: bool) -> bool;
    pub fn unisync_macos_remember_frontmost_app() -> i32;
    pub fn unisync_macos_deactivate_and_activate_previous() -> i32;
    pub fn unisync_macos_resolve_paste_keycode() -> u16;
    pub fn unisync_macos_simulate_paste_cmd_v() -> i32;

    pub fn unisync_macos_begin_background_activity(
        reason_ptr: *const u8,
        reason_len: usize,
    ) -> u64;
    pub fn unisync_macos_end_background_activity(handle: u64) -> bool;
    pub fn unisync_macos_background_activity_active_count() -> u64;
    pub fn unisync_macos_register_wake_observer(
        callback: WakeCallbackFn,
        context: *mut c_void,
    ) -> *mut c_void;
    pub fn unisync_macos_unregister_wake_observer(handle: *mut c_void);

    pub fn unisync_macos_keychain_set(
        service_ptr: *const u8,
        service_len: usize,
        account_ptr: *const u8,
        account_len: usize,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32;

    pub fn unisync_macos_keychain_get(
        service_ptr: *const u8,
        service_len: usize,
        account_ptr: *const u8,
        account_len: usize,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;

    pub fn unisync_macos_keychain_delete(
        service_ptr: *const u8,
        service_len: usize,
        account_ptr: *const u8,
        account_len: usize,
    ) -> i32;

    pub fn unisync_macos_vision_ocr(
        image_ptr: *const u8,
        image_len: usize,
        thorough: bool,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;

    pub fn unisync_macos_render_text_png(
        text_ptr: *const u8,
        text_len: usize,
        width: i32,
        height: i32,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;

    pub fn unisync_macos_sparkle_is_available() -> bool;
    pub fn unisync_macos_sparkle_start() -> i32;
    pub fn unisync_macos_sparkle_check_updates() -> i32;

    pub fn unisync_macos_get_caret_rect(
        out_x: *mut f64,
        out_y: *mut f64,
        out_width: *mut f64,
        out_height: *mut f64,
        out_source: *mut i32,
    ) -> i32;
    pub fn unisync_macos_get_frontmost_app_info(
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;
    pub fn unisync_macos_visible_frame_for_point(
        cg_x: f64,
        cg_y: f64,
        out_x: *mut f64,
        out_y: *mut f64,
        out_width: *mut f64,
        out_height: *mut f64,
    ) -> i32;
}

/// RAII owner for a byte buffer allocated in Swift via `Darwin.malloc`.
pub struct SwiftBuffer {
    ptr: *mut u8,
    len: usize,
}

impl SwiftBuffer {
    pub unsafe fn from_raw(ptr: *mut u8, len: usize) -> Self {
        Self { ptr, len }
    }

    pub fn as_slice(&self) -> &[u8] {
        if self.ptr.is_null() || self.len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    pub fn to_vec(&self) -> Vec<u8> {
        self.as_slice().to_vec()
    }

    pub(crate) fn zeroize(&mut self) {
        if !self.ptr.is_null() && self.len != 0 {
            use zeroize::Zeroize;
            unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }.zeroize();
        }
    }

    pub fn to_string_lossy(&self) -> String {
        String::from_utf8_lossy(self.as_slice()).into_owned()
    }
}

impl Drop for SwiftBuffer {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                unisync_macos_free_buffer(self.ptr, self.len);
            }
            self.ptr = ptr::null_mut();
            self.len = 0;
        }
    }
}

/// Helper to invoke a Swift FFI function returning `(status, out_ptr, out_len)`.
pub fn call_swift_buf<F>(f: F) -> (i32, SwiftBuffer)
where
    F: FnOnce(*mut *mut u8, *mut usize) -> i32,
{
    let mut ptr: *mut u8 = ptr::null_mut();
    let mut len: usize = 0;
    let status = f(&mut ptr, &mut len);
    let buf = unsafe { SwiftBuffer::from_raw(ptr, len) };
    (status, buf)
}
