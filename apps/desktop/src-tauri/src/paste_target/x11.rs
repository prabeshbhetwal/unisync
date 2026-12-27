use super::COPY_ONLY;
use std::{
    error::Error,
    thread,
    time::{Duration, Instant},
};
use unisync_platform_linux::{get_x11_active_window, restore_x11_active_window};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        xproto::{AtomEnum, ConnectionExt, KeyButMask, Window, KEY_PRESS_EVENT, KEY_RELEASE_EVENT},
        xtest::{ConnectionExt as XTestConnectionExt, X11_EXTENSION_NAME},
    },
    rust_connection::RustConnection,
    CURRENT_TIME,
};

pub(crate) fn x11_paste_available() -> bool {
    x11rb::connect(None).is_ok_and(|(connection, _)| {
        connection
            .extension_information(X11_EXTENSION_NAME)
            .is_ok_and(|extension| extension.is_some())
    })
}

pub(super) fn paste_to_focused(target: Window) -> Result<(), String> {
    if get_x11_active_window().ok().flatten() != Some(target) {
        restore_x11_active_window(target).map_err(|_| COPY_ONLY)?;
        thread::sleep(Duration::from_millis(50));
    }
    send_paste(target).map_err(|_| COPY_ONLY.into())
}

fn send_paste(target: Window) -> Result<(), Box<dyn Error>> {
    const LEFT_CONTROL: u32 = 0xffe3;
    const LOWERCASE_V: u32 = b'v' as u32;
    let (connection, screen) = x11rb::connect(None)?;
    let setup = connection.setup();
    let root = setup.roots[screen].root;
    let active_window = connection
        .intern_atom(true, b"_NET_ACTIVE_WINDOW")?
        .reply()?
        .atom;
    let modifier_mask = KeyButMask::SHIFT
        | KeyButMask::CONTROL
        | KeyButMask::MOD1
        | KeyButMask::MOD3
        | KeyButMask::MOD4
        | KeyButMask::MOD5;
    let modifiers_down = || -> Result<bool, Box<dyn Error>> {
        let pressed = connection.query_pointer(root)?.reply()?.mask;
        Ok(u16::from(pressed & modifier_mask) != 0)
    };
    let deadline = Instant::now() + Duration::from_millis(1500);
    while modifiers_down()? {
        if Instant::now() >= deadline || !has_input_focus(&connection, target, root)? {
            return Err("X11 paste shortcut is no longer ready".into());
        }
        thread::sleep(Duration::from_millis(10));
    }

    // The server processes the focus check and the synthetic key sequence with other
    // clients paused. Dropping this connection also releases the grab on any error.
    connection.grab_server()?.check()?;
    let active = connection
        .get_property(false, root, active_window, AtomEnum::WINDOW, 0, 1)?
        .reply()?;
    if active.value32().and_then(|mut windows| windows.next()) != Some(target)
        || modifiers_down()?
        || !has_input_focus(&connection, target, root)?
    {
        return Err("X11 paste target is not ready for keyboard input".into());
    }

    let first_keycode = setup.min_keycode;
    let keycode_count = setup.max_keycode - first_keycode + 1;
    let mapping = connection
        .get_keyboard_mapping(first_keycode, keycode_count)?
        .reply()?;
    if mapping.keysyms_per_keycode == 0 {
        return Err("X11 has no keyboard mapping".into());
    }
    let keycode = |symbol| {
        mapping
            .keysyms
            .chunks_exact(usize::from(mapping.keysyms_per_keycode))
            .position(|symbols| symbols[0] == symbol)
            .map(|index| first_keycode + index as u8)
            .ok_or("X11 has no keycode for the paste shortcut")
    };
    let (control, v) = (keycode(LEFT_CONTROL)?, keycode(LOWERCASE_V)?);

    for (event, code) in [
        (KEY_PRESS_EVENT, control),
        (KEY_PRESS_EVENT, v),
        (KEY_RELEASE_EVENT, v),
        (KEY_RELEASE_EVENT, control),
    ] {
        connection
            .xtest_fake_input(event, code, CURRENT_TIME, root, 0, 0, 0)?
            .check()?;
    }
    connection.ungrab_server()?.check()?;
    Ok(())
}

fn has_input_focus(
    connection: &RustConnection,
    target: Window,
    root: Window,
) -> Result<bool, Box<dyn Error>> {
    let mut focus = connection.get_input_focus()?.reply()?.focus;
    for _ in 0..32 {
        if focus == target {
            return Ok(true);
        }
        if focus <= 1 || focus == root {
            break;
        }
        focus = connection.query_tree(focus)?.reply()?.parent;
    }
    Ok(false)
}
