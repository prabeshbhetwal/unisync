use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn unisync_bin() -> &'static str {
    env!("CARGO_BIN_EXE_unisync")
}

struct DaemonGuard {
    child: Option<Child>,
    data_dir: PathBuf,
}

impl DaemonGuard {
    fn spawn(data_dir: &Path, name: &str) -> Self {
        let mut cmd = Command::new(unisync_bin());
        cmd.arg("--data-dir")
            .arg(data_dir)
            .args([
                "daemon",
                "--name",
                name,
                "--port",
                "0",
                "--no-mdns",
                "--no-iroh",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }

        let child = spawn(&mut cmd);
        let guard = Self {
            child: Some(child),
            data_dir: data_dir.to_path_buf(),
        };
        guard.wait_ready(Duration::from_secs(20));
        guard
    }

    fn wait_ready(&self, timeout: Duration) {
        let ep = self.data_dir.join("cli-endpoint.json");
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if ep.is_file() {
                let out = run_cli_raw(&self.data_dir, &["status"], None);
                if out.status.success() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        panic!(
            "timed out waiting for unisync daemon IPC at {}",
            ep.display()
        );
    }

    fn shutdown_gracefully(mut self) {
        // Keep the child in the guard until reaped, including on a failed assertion.
        let child = self.child.as_mut().expect("daemon child");
        assert!(
            child.try_wait().unwrap().is_none(),
            "daemon exited before signal"
        );
        if !send_graceful_signal(child.id()) {
            // Windows CI services can run without a console. Drop still kills and reaps.
            eprintln!("no attached console, skipping OS signal assertions");
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().expect("wait for daemon shutdown") {
                break status;
            }
            assert!(Instant::now() < deadline, "daemon ignored shutdown signal");
            std::thread::sleep(Duration::from_millis(40));
        };
        self.child.take();
        assert!(
            status.success(),
            "unclean shutdown after signal: {status:?}"
        );
        assert!(!self.data_dir.join("cli-endpoint.json").exists());
        assert!(unisync_presence::read_live_owner(&self.data_dir).is_none());
    }

    fn kill_abruptly(mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(unix)]
fn send_graceful_signal(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGTERM: i32 = 15;
    // SAFETY: Sending SIGTERM to the child daemon PID we spawned.
    assert_eq!(unsafe { kill(pid as i32, SIGTERM) }, 0, "SIGTERM failed");
    true
}

#[cfg(windows)]
fn send_graceful_signal(pid: u32) -> bool {
    const CTRL_BREAK_EVENT: u32 = 1;
    #[link(name = "kernel32")]
    extern "system" {
        fn GenerateConsoleCtrlEvent(dw_ctrl_event: u32, dw_process_group_id: u32) -> i32;
        fn GetConsoleProcessList(process_list: *mut u32, process_count: u32) -> u32;
    }
    // SAFETY: the buffer holds one DWORD. A larger result still means a console is attached.
    if unsafe { GetConsoleProcessList(&mut 0u32, 1) } == 0 {
        return false;
    }
    // SAFETY: Child was spawned with CREATE_NEW_PROCESS_GROUP so its PID is its process group ID.
    assert_ne!(
        unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) },
        0,
        "CTRL_BREAK_EVENT failed: {}",
        std::io::Error::last_os_error()
    );
    true
}

#[cfg(not(any(unix, windows)))]
fn send_graceful_signal(_pid: u32) -> bool {
    false
}

/// Starts one program at a time. macOS cannot create a pipe that is private from the start, so a
/// program started at the same moment on another thread can inherit it. The reader then waits until
/// that other program ends too, which for a pairing request is a whole minute.
fn spawn(cmd: &mut Command) -> Child {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    cmd.spawn().expect("spawn unisync")
}

fn run_cli_raw(data_dir: &Path, args: &[&str], stdin_bytes: Option<&[u8]>) -> Output {
    let mut cmd = Command::new(unisync_bin());
    cmd.arg("--data-dir")
        .arg(data_dir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = spawn(&mut cmd);
    if let Some(bytes) = stdin_bytes {
        use std::io::Write;
        if let Some(mut s) = child.stdin.take() {
            s.write_all(bytes).unwrap();
        }
    }
    child.wait_with_output().expect("wait unisync cli")
}

fn run_cli_json(data_dir: &Path, args: &[&str], stdin_bytes: Option<&[u8]>) -> Value {
    let out = run_cli_raw(data_dir, args, stdin_bytes);
    assert!(
        out.status.success(),
        "CLI {:?} failed (code {:?}): stdout={} stderr={}",
        args,
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("UTF-8 CLI stdout");
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
        panic!("CLI {:?} did not return valid JSON ({e}): {stdout}", args)
    })
}

#[test]
fn e2e_real_daemon_binary_ipc_commands_concurrent_load_and_clean_shutdown() {
    let root = tempdir().unwrap();
    let data_dir = root.path().join("daemon-a");
    let daemon = DaemonGuard::spawn(&data_dir, "E2E-Daemon-Alpha");

    // 1. status reports live daemon identity, QUIC port, and endpoint file
    let status = run_cli_json(&data_dir, &["status"], None);
    assert_eq!(status["device_name"], "E2E-Daemon-Alpha");
    assert!(status["device_id"].as_str().unwrap().len() >= 16);
    assert!(status["quic_addr"].as_str().unwrap().contains(':'));
    assert!(data_dir.join("cli-endpoint.json").is_file());

    // 2. copy (positional text + stdin + --file), paste, history, search
    let copied = run_cli_json(&data_dir, &["copy", "Live daemon IPC payload 1"], None);
    let id1 = copied["id"].as_str().unwrap().to_string();

    let copied_stdin = run_cli_json(&data_dir, &["copy"], Some(b"Piped stdin clipboard entry"));
    let id2 = copied_stdin["id"].as_str().unwrap().to_string();
    assert_ne!(id1, id2);

    let sample_file = root.path().join("sample-clip.txt");
    std::fs::write(&sample_file, b"File copied via CLI --file flag").unwrap();
    let sample_file_str = sample_file.to_string_lossy().to_string();
    let copied_file = run_cli_json(&data_dir, &["copy", "--file", &sample_file_str], None);
    assert_eq!(copied_file["type"], "File");

    let pasted_json = run_cli_json(&data_dir, &["paste", "--id", &id1, "--json"], None);
    assert_eq!(pasted_json["text"], "Live daemon IPC payload 1");

    let pasted_plain = run_cli_raw(&data_dir, &["paste", "--id", &id2], None);
    assert!(pasted_plain.status.success());
    assert_eq!(
        String::from_utf8(pasted_plain.stdout).unwrap(),
        "Piped stdin clipboard entry"
    );

    let hist = run_cli_json(&data_dir, &["history", "--limit", "10", "--json"], None);
    assert_eq!(hist.as_array().unwrap().len(), 3);

    let search = run_cli_json(&data_dir, &["search", "Piped", "--limit", "5"], None);
    assert_eq!(search.as_array().unwrap().len(), 1);
    assert_eq!(search[0]["id"], id2);

    // 3. pin, tag, space set, history --space work
    let pinned = run_cli_json(&data_dir, &["pin", &id1], None);
    assert_eq!(pinned["pinned"], true);

    let tagged = run_cli_json(&data_dir, &["tag", &id1, "cli-e2e", "important"], None);
    assert_eq!(tagged["tags"].as_array().unwrap().len(), 2);

    let moved = run_cli_json(&data_dir, &["space", "set", &id1, "work", "--json"], None);
    assert_eq!(moved["space"], "work");
    assert_eq!(moved["changed"], true);

    let work_hist = run_cli_json(
        &data_dir,
        &["history", "--space", "work", "--json"],
        None,
    );
    assert_eq!(work_hist.as_array().unwrap().len(), 1);
    assert_eq!(work_hist[0]["id"], id1);

    // 4. OTP lifecycle through live daemon IPC (capture -> list -> consume -> dismiss)
    let otp = run_cli_json(
        &data_dir,
        &[
            "otp",
            "capture",
            "Your Acme verification code is 842916. Valid for 5 minutes.",
            "--channel",
            "sms",
            "--sender",
            "Acme",
        ],
        None,
    );
    let otp_id = otp["id"].as_str().unwrap().to_string();
    assert_eq!(otp["otp_info"]["normalized_code"], "842916");

    let active_otps = run_cli_json(&data_dir, &["otp", "list", "--json"], None);
    assert_eq!(active_otps.as_array().unwrap().len(), 1);

    let consumed = run_cli_json(&data_dir, &["otp", "consume", &otp_id], None);
    assert_eq!(consumed["consumed"], true);

    let dismissed = run_cli_json(&data_dir, &["otp", "dismiss", &otp_id], None);
    assert_eq!(dismissed["dismissed"], true);

    let active_after = run_cli_json(&data_dir, &["otp", "list", "--json"], None);
    assert!(active_after.as_array().unwrap().is_empty());

    // 5. Pairing offers (PIN + QR) & Team / Space inspection commands
    let pin_offer = run_cli_json(&data_dir, &["pair", "show-pin", "--ttl", "60"], None);
    assert_eq!(pin_offer["pin6"].as_str().unwrap().len(), 6);

    let qr_offer = run_cli_json(&data_dir, &["pair", "show-qr", "--ttl", "60"], None);
    assert!(qr_offer["qr_uri"]
        .as_str()
        .unwrap()
        .starts_with("unisync://pair/v1/"));

    let team_list = run_cli_json(&data_dir, &["team", "list", "--json"], None);
    assert!(team_list.as_array().unwrap().is_empty());

    let team_inbox = run_cli_json(&data_dir, &["team", "inbox", "--json"], None);
    assert!(team_inbox.as_array().unwrap().is_empty());

    let space_rules = run_cli_json(&data_dir, &["space", "list-rules", "--json"], None);
    assert!(space_rules.as_array().unwrap().is_empty());

    // 6. Encrypted backup export via daemon IPC
    let backup_path = root.path().join("daemon.unisync-backup");
    let backup_str = backup_path.to_string_lossy().to_string();
    let exported = run_cli_json(
        &data_dir,
        &["backup", "export", &backup_str, "daemon-backup-secret"],
        None,
    );
    assert!(exported["bytes"].as_u64().unwrap() > 0);
    assert!(backup_path.is_file());

    // 7. Concurrent CLI IPC load against live daemon (12 parallel invocations)
    let handles: Vec<_> = (0..12)
        .map(|i| {
            let dir = data_dir.clone();
            std::thread::spawn(move || {
                if i % 3 == 0 {
                    let s = run_cli_json(&dir, &["status"], None);
                    assert_eq!(s["device_name"], "E2E-Daemon-Alpha");
                } else if i % 3 == 1 {
                    let h = run_cli_json(&dir, &["history", "--limit", "5", "--json"], None);
                    assert!(!h.as_array().unwrap().is_empty());
                } else {
                    let msg = format!("Concurrent daemon clip #{i}");
                    let c = run_cli_json(&dir, &["copy", &msg], None);
                    assert!(c["id"].as_str().is_some());
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("concurrent CLI worker succeeded");
    }

    // 8. Delete item & verify it is hidden from paste
    let del = run_cli_json(&data_dir, &["delete", &id2], None);
    assert_eq!(del["deleted"], true);
    let ghost = run_cli_raw(&data_dir, &["paste", "--id", &id2, "--json"], None);
    assert!(!ghost.status.success());

    // 9. Clean shutdown removes cli-endpoint.json & releases data dir lock
    daemon.shutdown_gracefully();
    assert!(
        unisync_presence::read_live_owner(&data_dir).is_none(),
        "data dir lock must be released after daemon exits"
    );
}

#[test]
fn e2e_two_real_daemon_binaries_pair_sync_live_and_recover_from_stale_endpoint() {
    let root = tempdir().unwrap();
    let dir_a = root.path().join("daemon-peer-a");
    let dir_b = root.path().join("daemon-peer-b");

    let daemon_a = DaemonGuard::spawn(&dir_a, "Daemon-A");
    let daemon_b = DaemonGuard::spawn(&dir_b, "Daemon-B");

    // 1. Pair Daemon B to Daemon A via real CLI commands (`pair show-pin` + `pair pin`)
    let status_a = run_cli_json(&dir_a, &["status"], None);
    let quic_a = status_a["quic_addr"].as_str().unwrap();
    let port_a: u16 = quic_a
        .rsplit_once(':')
        .expect("host:port")
        .1
        .parse()
        .expect("numeric QUIC port");
    let dial_a = format!("127.0.0.1:{port_a}");

    let offer = run_cli_json(&dir_a, &["pair", "show-pin", "--ttl", "120"], None);
    let pin = offer["pin6"].as_str().unwrap();

    let waiting = run_cli_json(&dir_a, &["pair", "request"], None);
    assert!(waiting["request"].is_null(), "{waiting}");
    let joining = std::thread::spawn({
        let (dir_b, pin) = (dir_b.clone(), pin.to_string());
        move || run_cli_json(&dir_b, &["pair", "pin", &dial_a, &pin], None)
    });
    // Nothing is shared until Daemon A's user has seen who is joining and approved.
    let deadline = Instant::now() + Duration::from_secs(20);
    let request = loop {
        let waiting = run_cli_json(&dir_a, &["pair", "request"], None);
        if !waiting["request"].is_null() {
            break waiting["request"].clone();
        }
        assert!(Instant::now() < deadline, "Daemon A never showed the request");
        std::thread::sleep(Duration::from_millis(60));
    };
    assert_eq!(request["device_name"], "Daemon-B");
    let request_id = request["request_id"].as_str().unwrap();
    let approved = run_cli_json(&dir_a, &["pair", "approve", request_id], None);
    assert_eq!(approved["approved"], true);

    let paired = joining.join().expect("pairing succeeded");
    assert_eq!(paired["paired_with"], "Daemon-A");
    assert_eq!(paired["circle_members"], 2);

    // 2. Copy on Daemon A -> live background delivery to Daemon B!
    let copied = run_cli_json(
        &dir_a,
        &["copy", "Cross-daemon live background sync works!"],
        None,
    );
    let synced_id = copied["id"].as_str().unwrap().to_string();

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut arrived = false;
    while Instant::now() < deadline {
        let out = run_cli_raw(&dir_b, &["paste", "--id", &synced_id, "--json"], None);
        if out.status.success() {
            let val: Value = serde_json::from_slice(&out.stdout).unwrap();
            if val["text"] == "Cross-daemon live background sync works!" {
                arrived = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    assert!(arrived, "Daemon B did not receive live clip from Daemon A");

    // 3. Kill Daemon B abruptly (leaving stale cli-endpoint.json on disk!), then verify:
    //    (a) offline fallback CLI commands (`otp list --json`, `space list-rules --json`)
    //        automatically detect and clean up the stale endpoint and succeed cleanly!
    //    (b) restarting Daemon B re-acquires the directory and serves fresh IPC cleanly!
    daemon_b.kill_abruptly();
    assert!(
        dir_b.join("cli-endpoint.json").is_file(),
        "abrupt kill leaves stale cli-endpoint.json to test recovery"
    );

    let offline_otp = run_cli_raw(&dir_b, &["otp", "list", "--json"], None);
    assert!(
        offline_otp.status.success(),
        "offline OTP list should recover from stale cli-endpoint.json; stderr={}",
        String::from_utf8_lossy(&offline_otp.stderr)
    );
    assert!(
        !dir_b.join("cli-endpoint.json").exists(),
        "stale cli-endpoint.json must be cleaned up when no live owner exists"
    );

    let daemon_b_restarted = DaemonGuard::spawn(&dir_b, "Daemon-B");
    let restarted_paste = run_cli_json(&dir_b, &["paste", "--id", &synced_id, "--json"], None);
    assert_eq!(
        restarted_paste["text"],
        "Cross-daemon live background sync works!"
    );

    daemon_b_restarted.shutdown_gracefully();
    daemon_a.shutdown_gracefully();
}
