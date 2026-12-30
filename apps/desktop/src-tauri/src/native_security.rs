use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use uuid::Uuid;

const WAKE_FILE_NAME: &str = "desktop-wake.json";
const MAX_WAKE_LINE_BYTES: usize = 256;

/// Validates an external URL strictly to `http://` or `https://` with a non-empty host
/// and zero ASCII control characters.
pub(crate) fn validate_http_url(raw: &str) -> Result<tauri::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err("Invalid URL".into());
    }
    let url = tauri::Url::parse(trimmed).map_err(|e| format!("Invalid URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return Err("Only HTTP and HTTPS links can be opened".into());
    }
    Ok(url)
}

/// Returns `true` if `raw` looks like a URI scheme, contains NUL/control characters,
/// or points to a Windows UNC / NT device namespace path (including mixed-slash variants such as
/// `/\server\share`, `\/server\share`, `//?/UNC/...`, `\??\...`, or `\\.\...`).
pub(crate) fn is_unc_or_scheme_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return true;
    }
    if trimmed.contains("://") {
        return true;
    }
    let normalized = trimmed.replace('/', "\\");
    let lower = normalized.to_ascii_lowercase();
    if lower.starts_with(r"\\?\unc\")
        || lower.starts_with(r"\\.\")
        || lower.starts_with(r"\??\")
    {
        return true;
    }
    if let Some(rest) = normalized.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        let is_drive_verbatim =
            b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
        if !is_drive_verbatim {
            return true;
        }
    } else if normalized.starts_with(r"\\") {
        return true;
    }
    false
}

fn is_canonical_unc(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let lower = s.to_ascii_lowercase();
    lower.starts_with(r"\\?\unc\") || (s.starts_with(r"\\") && !s.starts_with(r"\\?\"))
}

/// Validates that `raw_path` refers to an existing local (non-UNC) path whose canonical location
/// is contained inside at least one directory in `allowed_roots` or equals an entry in
/// `exact_allowed_paths`.
pub(crate) fn validate_local_path_in_roots(
    raw_path: &str,
    allowed_roots: &[PathBuf],
    exact_allowed_paths: &[PathBuf],
) -> Result<PathBuf, String> {
    if is_unc_or_scheme_path(raw_path) {
        return Err("Only local UniSync file paths can be opened".into());
    }
    let candidate = Path::new(raw_path.trim());
    let canonical = fs::canonicalize(candidate)
        .map_err(|_| format!("File or folder no longer exists: {}", candidate.display()))?;
    if is_canonical_unc(&canonical) {
        return Err("Network UNC paths cannot be opened directly".into());
    }

    for root in allowed_roots {
        if let Ok(canon_root) = fs::canonicalize(root) {
            if canonical == canon_root || canonical.starts_with(&canon_root) {
                return Ok(canonical);
            }
        }
    }

    for exact in exact_allowed_paths {
        if let Ok(canon_exact) = fs::canonicalize(exact) {
            if canonical == canon_exact {
                return Ok(canonical);
            }
        }
    }

    Err("Access denied: path is outside UniSync’s managed folders".into())
}

/// Removes stale staged directories older than `max_age` under `staging_root` so temporary
/// materialized clipboard file bundles never grow unboundedly on disk.
pub(crate) fn prune_stale_staging_dirs(staging_root: &Path, max_age: Duration) -> usize {
    prune_stale_staging_dirs_if(staging_root, max_age, |_| true)
}

pub(crate) fn prune_stale_staging_dirs_if(
    staging_root: &Path,
    max_age: Duration,
    can_remove: impl Fn(&Path) -> bool,
) -> usize {
    let Ok(entries) = fs::read_dir(staging_root) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !can_remove(&path) {
            continue;
        }
        if entry.file_name() == "automatic-clipboard" {
            removed += unisync_desktop_clipboard::prune_stale_automatic_bundles(&path, max_age);
            continue;
        }
        let latest = latest_entry_mtime(&path).unwrap_or(SystemTime::UNIX_EPOCH);
        let age = now.duration_since(latest).unwrap_or_default();
        if age >= max_age {
            let ok = if path.is_dir() {
                fs::remove_dir_all(&path).is_ok()
            } else {
                fs::remove_file(&path).is_ok()
            };
            if ok {
                removed += 1;
            }
        }
    }
    removed
}

fn latest_entry_mtime(path: &Path) -> Option<SystemTime> {
    let mut newest = fs::symlink_metadata(path).ok()?.modified().ok()?;
    if path.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for child in entries.flatten() {
                if let Ok(meta) = child.metadata() {
                    if let Ok(m) = meta.modified() {
                        if m > newest {
                            newest = m;
                        }
                    }
                }
            }
        }
    }
    Some(newest)
}

pub(crate) type MonitorRect = ((i32, i32), (u32, u32));

/// Computes whether a window rectangle has at least an 80×80px intersection with any monitor.
/// If off-screen (e.g. external display disconnected), returns centered coordinates on the
/// first available monitor; otherwise returns `None` so the user's position is preserved.
pub(crate) fn clamp_window_to_monitors(
    win_pos: (i32, i32),
    win_size: (u32, u32),
    monitors: &[MonitorRect],
) -> Option<(i32, i32)> {
    if monitors.is_empty() {
        return None;
    }
    let w = win_size.0.max(1) as i64;
    let h = win_size.1.max(1) as i64;
    let wx1 = win_pos.0 as i64;
    let wy1 = win_pos.1 as i64;
    let wx2 = wx1 + w;
    let wy2 = wy1 + h;

    let min_vis_w = w.min(80);
    let min_vis_h = h.min(80);

    for &((mx, my), (mw, mh)) in monitors {
        let mx1 = mx as i64;
        let my1 = my as i64;
        let mx2 = mx1 + mw as i64;
        let my2 = my1 + mh as i64;
        let overlap_w = (wx2.min(mx2) - wx1.max(mx1)).max(0);
        let overlap_h = (wy2.min(my2) - wy1.max(my1)).max(0);
        if overlap_w >= min_vis_w && overlap_h >= min_vis_h {
            return None;
        }
    }

    let ((mx, my), (mw, mh)) = monitors[0];
    let target_x = mx + ((mw as i64 - w) / 2).max(0) as i32;
    let target_y = my + ((mh as i64 - h) / 2).max(0) as i32;
    Some((target_x, target_y))
}

// -----------------------------------------------------------------------------
// Single-Instance Focus-Wake Loopback Endpoint
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WakeEndpoint {
    port: u16,
    token: String,
    pid: u32,
}

fn wake_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(WAKE_FILE_NAME)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn write_atomic_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4().simple()));
    let mut file = {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&tmp)?
    };
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// Attempts to wake and focus an already-running UniSync desktop instance owning `data_dir`.
/// Returns `true` if the existing instance acknowledged the focus request cleanly.
pub(crate) fn try_wake_existing_desktop(data_dir: &Path) -> bool {
    let path = wake_file_path(data_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return false;
    };
    let Ok(endpoint) = serde_json::from_str::<WakeEndpoint>(&raw) else {
        return false;
    };
    if endpoint.port == 0 || endpoint.token.is_empty() {
        return false;
    }

    // On Windows, transfer foreground activation permission from this newly launched process
    // to the running tray instance so SetForegroundWindow succeeds cleanly instead of flashing taskbar.
    #[cfg(windows)]
    {
        if endpoint.pid != 0 {
            let _ = unsafe {
                windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(endpoint.pid)
            };
        }
    }

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), endpoint.port);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let payload = format!("{} show\n", endpoint.token);
    if stream.write_all(payload.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    let mut reader = BufReader::new(stream.take(32));
    reader.read_line(&mut reply).is_ok() && reply.trim() == "ok"
}

pub(crate) struct WakeListener {
    task: JoinHandle<()>,
    path: PathBuf,
}

impl WakeListener {
    pub(crate) async fn start<F>(data_dir: &Path, on_wake: F) -> std::io::Result<Self>
    where
        F: Fn() + Send + Sync + 'static,
    {
        let listener =
            TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).await?;
        let port = listener.local_addr()?.port();
        // 256-bit unguessable token from two v4 UUIDs
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let endpoint = WakeEndpoint {
            port,
            token: token.clone(),
            pid: std::process::id(),
        };
        let path = wake_file_path(data_dir);
        let json = serde_json::to_vec(&endpoint).map_err(std::io::Error::other)?;
        write_atomic_private(&path, &json)?;

        let callback = Arc::new(on_wake);
        let expected_token = Arc::new(token);
        let conn_limit = Arc::new(tokio::sync::Semaphore::new(8));
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let Ok(permit) = conn_limit.clone().try_acquire_owned() else {
                    drop(stream);
                    continue;
                };
                let cb = callback.clone();
                let tok = expected_token.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let (reader, mut writer) = stream.into_split();
                    let mut buf = Vec::with_capacity(MAX_WAKE_LINE_BYTES);
                    let mut limited = TokioBufReader::new(
                        tokio::io::AsyncReadExt::take(reader, MAX_WAKE_LINE_BYTES as u64),
                    );
                    let read_res = tokio::time::timeout(
                        Duration::from_millis(800),
                        limited.read_until(b'\n', &mut buf),
                    )
                    .await;
                    if let Ok(Ok(_)) = read_res {
                        let line = String::from_utf8_lossy(&buf);
                        let trimmed = line.trim();
                        if let Some((provided, cmd)) = trimmed.split_once(' ') {
                            if constant_time_eq(provided.as_bytes(), tok.as_bytes())
                                && cmd == "show"
                            {
                                debug!("received authenticated single-instance wake request");
                                cb();
                                let _ = writer.write_all(b"ok\n").await;
                                return;
                            }
                        }
                    }
                    warn!("rejected unauthenticated or malformed desktop wake connection");
                });
            }
        });

        Ok(Self { task, path })
    }

    pub(crate) fn stop(&mut self) {
        self.task.abort();
        let _ = fs::remove_file(&self.path);
    }
}

impl Drop for WakeListener {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn validate_http_url_blocks_dangerous_schemes_and_control_chars() {
        assert!(validate_http_url("https://github.com/prabeshbhetwal/unisync").is_ok());
        assert!(validate_http_url("http://127.0.0.1:8080/health").is_ok());

        assert!(validate_http_url("file:///C:/Windows/System32/calc.exe").is_err());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("ms-msdt:/id PCWDiagnostic").is_err());
        assert!(validate_http_url(r"\\evil\share\payload.exe").is_err());
        assert!(validate_http_url("https://example.com/\r\nbad").is_err());
        assert!(validate_http_url("https://").is_err());
    }

    #[test]
    fn validate_local_path_in_roots_enforces_containment_and_blocks_unc() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();

        let allowed_file = root.path().join("report.pdf");
        fs::write(&allowed_file, b"pdf").unwrap();
        let outside_file = outside.path().join("secret.exe");
        fs::write(&outside_file, b"exe").unwrap();

        let roots = vec![root.path().to_path_buf()];
        assert!(
            validate_local_path_in_roots(allowed_file.to_str().unwrap(), &roots, &[]).is_ok()
        );
        assert!(
            validate_local_path_in_roots(outside_file.to_str().unwrap(), &roots, &[]).is_err()
        );
        // Traversal out of managed root must be rejected
        let traversal = root
            .path()
            .join("..")
            .join(outside.path().file_name().unwrap())
            .join("secret.exe");
        assert!(
            validate_local_path_in_roots(traversal.to_str().unwrap(), &roots, &[]).is_err()
        );
        // UNC / mixed-slash UNC / NT namespace / URI schemes rejected up front before canonicalize
        assert!(is_unc_or_scheme_path(r"\\attacker\share\pwn.exe"));
        assert!(is_unc_or_scheme_path(r"/\attacker\share\pwn.exe"));
        assert!(is_unc_or_scheme_path(r"\/attacker\share\pwn.exe"));
        assert!(is_unc_or_scheme_path("//?/UNC/attacker/share/pwn.exe"));
        assert!(is_unc_or_scheme_path(r"\??\UNC\attacker\share\pwn.exe"));
        assert!(is_unc_or_scheme_path(r"\\.\PhysicalDrive0"));
        assert!(validate_local_path_in_roots(r"\\attacker\share\pwn.exe", &roots, &[]).is_err());
        assert!(validate_local_path_in_roots(r"/\attacker\share\pwn.exe", &roots, &[]).is_err());
        assert!(validate_local_path_in_roots(r"\/attacker\share\pwn.exe", &roots, &[]).is_err());
        assert!(
            validate_local_path_in_roots(r"\\?\UNC\attacker\share\pwn.exe", &roots, &[]).is_err()
        );
        assert!(validate_local_path_in_roots("//?/UNC/attacker/share/pwn.exe", &roots, &[]).is_err());
        assert!(validate_local_path_in_roots("file:///etc/passwd", &roots, &[]).is_err());
        // Exact allowed path succeeds for that exact file or folder, without granting recursive
        // access to arbitrary unrelated files inside an exact-allowed directory (e.g. transfer save_dir)
        assert!(validate_local_path_in_roots(
            outside_file.to_str().unwrap(),
            &roots,
            std::slice::from_ref(&outside_file),
        )
        .is_ok());
        assert!(validate_local_path_in_roots(
            outside.path().to_str().unwrap(),
            &roots,
            &[outside.path().to_path_buf()],
        )
        .is_ok());
        assert!(validate_local_path_in_roots(
            outside_file.to_str().unwrap(),
            &roots,
            &[outside.path().to_path_buf()],
        )
        .is_err());
    }

    #[test]
    fn clamp_window_to_monitors_rescues_offscreen_window_and_preserves_visible() {
        let primary = ((0, 0), (1920, 1080));
        // Visible on primary monitor -> keep unchanged
        assert_eq!(
            clamp_window_to_monitors((100, 100), (1040, 720), &[primary]),
            None
        );
        // Stranded on disconnected second monitor at x=2500 -> rescue to primary center
        let rescued = clamp_window_to_monitors((2500, 200), (1040, 720), &[primary])
            .expect("off-screen window should be rescued");
        assert_eq!(rescued, ((1920 - 1040) / 2, (1080 - 720) / 2));
    }

    #[test]
    fn transfer_cleanup_preserves_only_the_owned_stage() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join("active");
        let done = dir.path().join("done");
        for stage in [&active, &done] {
            fs::create_dir(stage).unwrap();
            fs::write(stage.join("screenshot.png"), b"synthetic").unwrap();
        }
        assert_eq!(prune_stale_staging_dirs_if(dir.path(), Duration::ZERO, |p| p != active), 1);
        assert!(active.join("screenshot.png").exists());
        assert!(!done.exists());
    }

    #[test]
    fn prune_stale_staging_dirs_respects_age_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = dir.path().join("fresh");
        fs::create_dir(&fresh).unwrap();
        fs::write(fresh.join("a.txt"), b"ok").unwrap();

        // With 1-hour threshold, fresh dir stays
        assert_eq!(prune_stale_staging_dirs(dir.path(), Duration::from_secs(3600)), 0);
        assert!(fresh.exists());

        // With zero threshold, stale entry is removed
        assert_eq!(prune_stale_staging_dirs(dir.path(), Duration::ZERO), 1);
        assert!(!fresh.exists());
    }

    #[tokio::test]
    async fn staging_sweep_keeps_preparing_and_published_offers_until_replaced() {
        use unisync_desktop_clipboard::stage_automatic_clipboard_files;
        let (dir, engine) = crate::tests::test_engine("Staging", unisync_protocol::PlatformKind::MacOs).await;
        let root = dir.path().join("staging");
        let path = dir.path().join("sample.txt");
        fs::write(&path, b"synthetic").unwrap();
        let record = engine.capture_local_files(vec![path], &unisync_core::ClipboardProbe::default())
            .await.unwrap().unwrap();
        let first = stage_automatic_clipboard_files(&engine, &record, &root).await.unwrap();
        let previous = first.paths()[0].clone();
        first.mark_published();
        drop(first);
        let second = stage_automatic_clipboard_files(&engine, &record, &root).await.unwrap();
        let current = second.paths()[0].clone();
        assert_eq!(prune_stale_staging_dirs(&root, Duration::ZERO), 0);
        assert!(previous.exists() && current.exists());
        second.mark_published();
        drop(second);
        assert_eq!(prune_stale_staging_dirs(&root, Duration::from_secs(3600)), 0);
        assert_eq!(prune_stale_staging_dirs(&root, Duration::ZERO), 1);
        assert!(!previous.exists());
        assert_eq!(fs::read(current).unwrap(), b"synthetic");
        engine.shutdown();
    }

    #[tokio::test]
    async fn single_instance_wake_listener_authenticates_and_triggers_callback() {
        let dir = tempfile::tempdir().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = hits.clone();
        let mut listener = WakeListener::start(dir.path(), move || {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .expect("start wake listener");

        let dir_clone = dir.path().to_path_buf();
        let woke = tokio::task::spawn_blocking(move || try_wake_existing_desktop(&dir_clone))
            .await
            .unwrap();
        assert!(woke);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Wrong token must be rejected
        let raw = fs::read_to_string(wake_file_path(dir.path())).unwrap();
        let ep: WakeEndpoint = serde_json::from_str(&raw).unwrap();
        let port = ep.port;
        tokio::task::spawn_blocking(move || {
            let mut s = TcpStream::connect(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))
                .unwrap();
            let _ = s.write_all(b"wrongtoken show\n");
            let mut out = String::new();
            let _ = BufReader::new(s).read_line(&mut out);
            assert_ne!(out.trim(), "ok");
        })
        .await
        .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        listener.stop();
        assert!(!wake_file_path(dir.path()).exists());
    }
}
