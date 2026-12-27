use super::COPY_ONLY;
use serde_json::Value;
use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Sway { node: u64, pid: u64 },
    Hyprland { address: u64, pid: u64 },
}

fn compositor_status(program: &str, arguments: &[&str]) -> Option<Value> {
    // A large Sway tree may fill a pipe before the process can exit.
    let mut output = tempfile::tempfile().ok()?;
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(output.try_clone().ok()?)
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(350);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    use std::io::{Read, Seek};
    output.rewind().ok()?;
    serde_json::from_reader(output.take(4 * 1024 * 1024)).ok()
}

fn external_pid(window: &Value, app: Option<&str>) -> Option<u64> {
    let pid = window["pid"].as_u64()?;
    (pid != 0
        && pid != u64::from(std::process::id())
        && !app.is_some_and(|name| name.to_ascii_lowercase().contains("unisync")))
    .then_some(pid)
}

fn focused_sway_window(node: &Value) -> Option<&Value> {
    if node["focused"].as_bool() == Some(true) {
        return Some(node);
    }
    ["nodes", "floating_nodes"]
        .into_iter()
        .filter_map(|key| node[key].as_array())
        .flatten()
        .find_map(focused_sway_window)
}

pub(super) fn capture() -> Option<Target> {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        let window = compositor_status("hyprctl", &["-j", "activewindow"])?;
        let address =
            u64::from_str_radix(window["address"].as_str()?.strip_prefix("0x")?, 16).ok()?;
        if address == 0 {
            return None;
        }
        return Some(Target::Hyprland {
            address,
            pid: external_pid(&window, window["class"].as_str())?,
        });
    }
    if std::env::var_os("SWAYSOCK").is_some() {
        let tree = compositor_status("swaymsg", &["-r", "-t", "get_tree"])?;
        let window = focused_sway_window(&tree)?;
        return Some(Target::Sway {
            node: window["id"].as_u64()?,
            pid: external_pid(
                window,
                window["app_id"]
                    .as_str()
                    .or_else(|| window["window_properties"]["class"].as_str()),
            )?,
        });
    }
    None
}

pub(super) fn paste_to_focused(target: Target) -> Result<(), String> {
    // The compositor may take a moment to return focus after UniSync hides its window.
    let deadline = Instant::now() + Duration::from_millis(250);
    loop {
        match capture() {
            Some(current) if current == target => {
                return unisync_platform_linux::simulate_paste_ctrl_v()
                    .map_err(|error| format!("Copied to the clipboard. Use Ctrl+V. {error}"));
            }
            Some(_) => break,
            None if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            None => break,
        }
    }
    Err(COPY_ONLY.into())
}
