#![cfg(target_os = "linux")]

//! Native Linux runtime integration tests.
//!
//! Run against an isolated X11 server (`Xvfb :99`, `WAYLAND_DISPLAY=""`) or an isolated headless
//! Wayland compositor (`WLR_BACKENDS=headless sway`) so the host desktop clipboard is NEVER touched.
//!
//! Marked `#[ignore]` by default so standard headless CI without an X11/Wayland server stays green;
//! execute explicitly with:
//! `cargo test -p unisync-platform-linux --test linux_native -- --ignored --test-threads=1 --nocapture`

use image::{DynamicImage, ImageBuffer, ImageFormat, Rgba};
use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use unisync_core::{EngineConfig, PrivacyPolicyConfig, SearchFilter, UniSyncEngine};
use unisync_platform_linux::{
    detect_display_backend, open_path_in_os, read_clipboard_snapshot,
    recognize_text_from_image_bytes, set_autostart, write_clipboard_files, write_clipboard_image,
    write_clipboard_text, DisplayBackend, LinuxClipboardService,
};
use unisync_protocol::{PairingMode, PasteType, PlatformKind};

fn make_png(width: u32, height: u32) -> Vec<u8> {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        Rgba([
            ((x * 13 + y * 7) % 256) as u8,
            ((x * 5 + y * 19) % 256) as u8,
            ((x * 29 + y * 3) % 256) as u8,
            255,
        ])
    });
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(img)
        .write_to(&mut out, ImageFormat::Png)
        .expect("encode png");
    out.into_inner()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let out = Command::new("sha256sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(bytes)?;
            }
            child.wait_with_output()
        })
        .expect("sha256sum");
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

fn copy_external_x11(mime: &str, data: &[u8]) {
    use std::io::Write;
    let mut child = Command::new("xclip")
        .args(["-i", "-selection", "clipboard", "-t", mime])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn xclip");
    child.stdin.take().unwrap().write_all(data).unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "xclip -i -t {mime} failed: {status}");
}

fn read_external_x11(mime: &str) -> Vec<u8> {
    let out = Command::new("xclip")
        .args(["-o", "-selection", "clipboard", "-t", mime])
        .output()
        .expect("xclip -o");
    assert!(
        out.status.success(),
        "xclip -o -t {mime} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn copy_external_wayland(mime: &str, data: &[u8]) {
    use std::io::Write;
    let mut child = Command::new("wl-copy")
        .args(["--type", mime])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn wl-copy");
    child.stdin.take().unwrap().write_all(data).unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "wl-copy --type {mime} failed: {status}");
}

fn read_external_wayland(mime: &str, no_newline: bool) -> Vec<u8> {
    let mut cmd = Command::new("wl-paste");
    if no_newline {
        cmd.arg("--no-newline");
    }
    cmd.args(["--type", mime]);
    let out = cmd.output().expect("wl-paste");
    assert!(
        out.status.success(),
        "wl-paste --type {mime} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn copy_external(mime: &str, data: &[u8]) {
    match detect_display_backend() {
        DisplayBackend::X11 => copy_external_x11(mime, data),
        DisplayBackend::Wayland => copy_external_wayland(mime, data),
    }
}

fn read_external(mime: &str, no_newline: bool) -> Vec<u8> {
    match detect_display_backend() {
        DisplayBackend::X11 => read_external_x11(mime),
        DisplayBackend::Wayland => read_external_wayland(mime, no_newline),
    }
}

async fn start_loopback_engine(name: &str) -> (tempfile::TempDir, std::sync::Arc<UniSyncEngine>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut cfg = EngineConfig::default_for(dir.path().to_path_buf(), name.into(), PlatformKind::Linux);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    let engine = UniSyncEngine::start(cfg).await.expect("start engine");
    (dir, engine)
}

async fn pair_loopback(
    host: &std::sync::Arc<UniSyncEngine>,
    joiner: &std::sync::Arc<UniSyncEngine>,
) {
    let offer = host
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .expect("pin offer");
    let pin = offer.pin6.expect("pin6");
    joiner
        .pair_with_pin(host.local_quic_addr(), &pin)
        .await
        .expect("pair with pin");
    tokio::time::sleep(Duration::from_millis(250)).await;
}

async fn wait_for_item<F>(
    engine: &std::sync::Arc<UniSyncEngine>,
    timeout: Duration,
    pred: F,
) -> unisync_protocol::PasteRecord
where
    F: Fn(&unisync_protocol::PasteRecord) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let items = engine
            .search(&SearchFilter {
                limit: 50,
                ..Default::default()
            })
            .expect("search");
        if let Some(found) = items.into_iter().find(&pred) {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for expected clipboard item");
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
}

#[tokio::test]
#[ignore = "requires isolated Xvfb or headless Wayland display"]
async fn native_linux_capture_dedup_write_and_two_peer_sync() {
    let backend = detect_display_backend();
    println!("=== Running native_linux_capture_dedup_write_and_two_peer_sync (backend={backend:?}) ===");

    let (dir_a, engine_a) = start_loopback_engine("Linux QA Host").await;
    let (_dir_b, engine_b) = start_loopback_engine("Linux QA Peer").await;
    pair_loopback(&engine_a, &engine_b).await;

    let text_mime = if backend == DisplayBackend::X11 {
        "UTF8_STRING"
    } else {
        "text/plain;charset=utf-8"
    };
    let startup_text = "UniSync Linux QA existing clipboard";
    copy_external(text_mime, startup_text.as_bytes());
    let svc_a = LinuxClipboardService::start(engine_a.clone(), dir_a.path().join("staging"))
        .expect("start LinuxClipboardService");
    assert!(
        tokio::time::timeout(Duration::from_secs(5), svc_a.wait_for_initial_baseline())
            .await
            .expect("clipboard monitor establishes its startup baseline")
    );

    // 1. Native Text + UTF-8 capture & sync
    let text_payload = "UniSync Linux QA UTF-8 — café 🚀";
    copy_external(text_mime, text_payload.as_bytes());
    let rec_text = wait_for_item(&engine_b, Duration::from_secs(5), |r| {
        r.primary_type == PasteType::Text && r.plain_text_preview().as_deref() == Some(text_payload)
    })
    .await;
    println!("Text synced -> id={} type={:?}", rec_text.id, rec_text.primary_type);
    assert!(
        engine_a
            .search(&SearchFilter { limit: 50, ..Default::default() })
            .expect("search local History")
            .iter()
            .all(|record| record.plain_text_preview().as_deref() != Some(startup_text)),
        "clipboard content already present at startup must stay out of History"
    );

    // 2. Native Link (URL) capture & sync
    let url_payload = "https://unisync.example.invalid/linux-qa?v=0.3.1";
    copy_external(
        if backend == DisplayBackend::X11 { "UTF8_STRING" } else { "text/plain;charset=utf-8" },
        url_payload.as_bytes(),
    );
    let rec_url = wait_for_item(&engine_b, Duration::from_secs(5), |r| {
        r.primary_type == PasteType::Url && r.plain_text_preview().as_deref() == Some(url_payload)
    })
    .await;
    println!("URL synced -> id={} type={:?}", rec_url.id, rec_url.primary_type);

    // 3. Native Image capture (large PNG > 256 KiB to exercise X11 INCR too!) & exact SHA-256 sync
    let png_bytes = make_png(384, 384);
    assert!(png_bytes.len() > 260_000, "fixture must exceed single X11 chunk to test INCR");
    let png_sha = sha256_hex(&png_bytes);
    copy_external("image/png", &png_bytes);
    let rec_img = wait_for_item(&engine_b, Duration::from_secs(6), |r| {
        r.primary_type == PasteType::Image
    })
    .await;
    let bref_img = rec_img
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Image)
        .and_then(|r| r.blob_ref.as_ref())
        .expect("image blob_ref");
    let pulled_img = engine_b
        .pull_remote_blob(
            rec_img.id,
            bref_img.blob_hash,
            bref_img.total_size_bytes,
            Some(rec_img.origin_device_id),
        )
        .await
        .expect("pull remote image");
    assert_eq!(sha256_hex(&pulled_img), png_sha);
    assert_eq!(bref_img.image_width, Some(384));
    assert_eq!(bref_img.image_height, Some(384));
    println!(
        "Large PNG synced -> id={} bytes={} sha256={} ({}x{})",
        rec_img.id,
        pulled_img.len(),
        png_sha,
        bref_img.image_width.unwrap(),
        bref_img.image_height.unwrap()
    );

    // 4. Native File copy (`text/uri-list`) + burst duplicate check -> MUST produce EXACTLY ONE File row!
    let fixture_dir = tempfile::tempdir().unwrap();
    let readme = fixture_dir.path().join("README.md");
    let readme_bytes = b"# UniSync Linux Native File Fixture\nExact bytes preserved for PR #7 QA.\n";
    std::fs::write(&readme, readme_bytes).unwrap();
    let readme_sha = sha256_hex(readme_bytes);
    let uri_payload = format!("file://{}\r\n", readme.display());
    // Burst copy twice within 100ms
    copy_external("text/uri-list", uri_payload.as_bytes());
    tokio::time::sleep(Duration::from_millis(80)).await;
    copy_external("text/uri-list", uri_payload.as_bytes());

    let rec_file = wait_for_item(&engine_b, Duration::from_secs(6), |r| {
        r.primary_type == PasteType::File
    })
    .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let all_files_a: Vec<_> = engine_a
        .search(&SearchFilter {
            paste_type: Some(PasteType::File),
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    let all_files_b: Vec<_> = engine_b
        .search(&SearchFilter {
            paste_type: Some(PasteType::File),
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all_files_a.len(), 1, "Linux file copy must produce exactly 1 row on sender");
    assert_eq!(all_files_b.len(), 1, "Linux file copy must produce exactly 1 row on receiver");

    let pulled_stage = engine_b
        .stage_file_bundle(&rec_file, &fixture_dir.path().join("pulled-b"))
        .await
        .expect("stage remote file on B");
    assert_eq!(pulled_stage.len(), 1);
    let pulled_bytes = std::fs::read(&pulled_stage[0]).unwrap();
    assert_eq!(sha256_hex(&pulled_bytes), readme_sha);
    println!(
        "File synced & deduped -> id={} bytes={} sha256={}",
        rec_file.id,
        pulled_bytes.len(),
        readme_sha
    );

    // 5. Incoming remote IMAGE from Peer B -> automatically materialized on Linux OS clipboard preserving exact PNG bytes + NO echo loop!
    let remote_png = make_png(64, 48);
    let remote_png_sha = sha256_hex(&remote_png);
    let count_b_before = engine_b
        .search(&SearchFilter { limit: 50, ..Default::default() })
        .unwrap()
        .len();
    engine_b
        .capture_local_image(
            remote_png.clone(),
            "image/png".into(),
            Some(64),
            Some(48),
            None,
            &Default::default(),
        )
        .await
        .expect("B capture image");

    wait_for_item(&engine_a, Duration::from_secs(5), |r| {
        r.primary_type == PasteType::Image && r.origin_device_id == engine_b.device_id()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let os_png = read_external("image/png", false);
    assert_eq!(sha256_hex(&os_png), remote_png_sha, "incoming remote PNG must be written bit-for-bit to Linux clipboard");

    // 6. Incoming remote FILE (`REMOTE.md`) from Peer B -> automatically staged & written as text/uri-list preserving exact bytes + NO echo loop!
    let remote_file_path = fixture_dir.path().join("REMOTE.md");
    let remote_file_bytes = b"Remote markdown from Peer B -> Linux native clipboard!\n";
    let remote_file_sha = sha256_hex(remote_file_bytes);
    std::fs::write(&remote_file_path, remote_file_bytes).unwrap();
    engine_b
        .capture_local_files(vec![remote_file_path.clone()], &Default::default())
        .await
        .expect("B capture file");

    wait_for_item(&engine_a, Duration::from_secs(5), |r| {
        r.primary_type == PasteType::File && r.origin_device_id == engine_b.device_id()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let os_uri_list = read_external("text/uri-list", true);
    let parsed_uris = unisync_platform_linux::media::parse_uri_list(&os_uri_list);
    assert_eq!(parsed_uris.paths.len(), 1, "incoming file must materialize as file:// URI");
    let staged_bytes = std::fs::read(&parsed_uris.paths[0]).expect("read staged incoming file");
    assert_eq!(sha256_hex(&staged_bytes), remote_file_sha);
    println!(
        "Incoming remote file materialized on OS clipboard -> path={} sha256={}",
        parsed_uris.paths[0].display(),
        remote_file_sha
    );

    // Wait > 1s and verify ZERO echo duplicates were sent back to Peer B!
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let count_b_after = engine_b
        .search(&SearchFilter { limit: 50, ..Default::default() })
        .unwrap()
        .len();
    assert_eq!(
        count_b_after,
        count_b_before + 2,
        "Peer B must only have its own +2 items (image + file) with ZERO echo back from Linux"
    );

    // A protected local selection must allow a newer remote clip without capturing the secret.
    let protected_text = "synthetic clipboard password";
    copy_external("x-kde-passwordManagerHint", protected_text.as_bytes());
    tokio::time::sleep(Duration::from_millis(400)).await;
    let newer_text = "Remote text after a protected copy";
    engine_b
        .capture_local_text(newer_text.into(), None, None, &Default::default())
        .await
        .expect("capture newer remote text");
    wait_for_item(&engine_a, Duration::from_secs(5), |record| {
        record.plain_text_preview().as_deref() == Some(newer_text)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(read_external(text_mime, true), newer_text.as_bytes());
    let history = engine_a
        .search(&SearchFilter { limit: 50, ..Default::default() })
        .expect("search local clipboard history");
    assert!(history
        .iter()
        .all(|record| record.plain_text_preview().as_deref() != Some(protected_text)));

    // 7. Explicit `write_record_and_wait` for Text, Image, and File
    svc_a
        .write_record_and_wait(rec_text.clone(), false)
        .await
        .expect("explicit text write");
    let readback_txt = String::from_utf8(read_external(
        if backend == DisplayBackend::X11 { "UTF8_STRING" } else { "text/plain;charset=utf-8" },
        true,
    ))
    .unwrap();
    assert_eq!(readback_txt, text_payload);

    // On X11, verify `application/x-unisync-origin` target is advertised!
    if backend == DisplayBackend::X11 {
        let targets = String::from_utf8_lossy(&read_external_x11("TARGETS")).into_owned();
        assert!(
            targets.contains("application/x-unisync-origin"),
            "X11 TARGETS must include application/x-unisync-origin, got:\n{targets}"
        );
    }

    drop(svc_a);
    engine_a.shutdown();
    engine_b.shutdown();
}

#[test]
#[ignore = "requires isolated Xvfb or headless Wayland display"]
fn native_otp_expiry_preserves_replacement_selection() {
    use unisync_platform_linux::{
        clear_clipboard_if_matches, clear_otp_item_if_matches, write_otp_item_to_clipboard,
        write_otp_to_clipboard,
    };

    let mime = match detect_display_backend() {
        DisplayBackend::X11 => "UTF8_STRING",
        DisplayBackend::Wayland => "text/plain;charset=utf-8",
    };
    write_otp_to_clipboard("654321").unwrap();
    assert_eq!(read_external(mime, true), b"654321");
    if detect_display_backend() == DisplayBackend::X11 {
        assert_eq!(read_external("x-kde-passwordManagerHint", true), b"secret");
    }
    assert!(!clear_clipboard_if_matches("654320").unwrap());
    assert!(clear_clipboard_if_matches("654321").unwrap());
    assert!(!clear_clipboard_if_matches("654321").unwrap());

    write_otp_item_to_clipboard(1, "654321").unwrap();
    write_otp_item_to_clipboard(2, "654321").unwrap();
    assert!(!clear_otp_item_if_matches(1, "654321").unwrap());
    assert!(!clear_clipboard_if_matches("654321").unwrap());
    assert_eq!(read_external(mime, true), b"654321");
    assert!(clear_otp_item_if_matches(2, "654321").unwrap());

    // Identical text is insufficient evidence that UniSync still owns it.
    write_otp_to_clipboard("654321").unwrap();
    copy_external(mime, b"654321");
    assert_eq!(read_external(mime, true), b"654321");
    clear_clipboard_if_matches("654321").unwrap();
    assert_eq!(read_external(mime, true), b"654321");
}

#[test]
#[ignore = "requires tesseract-ocr, xdg-utils, and isolated display"]
fn native_linux_ocr_open_autostart_and_direct_helpers() {
    let backend = detect_display_backend();
    println!("=== Running native_linux_ocr_open_autostart_and_direct_helpers (backend={backend:?}) ===");

    // 1. Direct write_clipboard_text / write_clipboard_image / write_clipboard_files roundtrips
    write_clipboard_text("Direct Linux UTF-8 check ✓").expect("write text");
    let read_txt = String::from_utf8(read_external(
        if backend == DisplayBackend::X11 { "UTF8_STRING" } else { "text/plain;charset=utf-8" },
        true,
    ))
    .unwrap();
    assert_eq!(read_txt, "Direct Linux UTF-8 check ✓");

    let png = make_png(40, 24);
    let png_sha = sha256_hex(&png);
    write_clipboard_image(&png, "image/png", "test-img").expect("write image");
    assert_eq!(sha256_hex(&read_external("image/png", false)), png_sha);

    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("sample space.md");
    std::fs::write(&f, b"exact file bytes").unwrap();
    write_clipboard_files(vec![f.clone()], "test-files").expect("write files");
    let uris = read_external("text/uri-list", true);
    let parsed = unisync_platform_linux::media::parse_uri_list(&uris);
    assert_eq!(parsed.paths, vec![f.clone()]);
    if backend == DisplayBackend::X11 {
        let gnome = read_external_x11("x-special/gnome-copied-files");
        let gparsed = unisync_platform_linux::media::parse_gnome_copied_files(&gnome);
        assert_eq!(gparsed.paths, vec![f.clone()]);
    }

    // 2. Verify privacy policy ignores self-written X11 clipboard (application/x-unisync-origin)
    if backend == DisplayBackend::X11 {
        let snap = read_clipboard_snapshot(&PrivacyPolicyConfig::default_enabled()).unwrap();
        assert!(snap.is_none(), "X11 self-owned clipboard must return None");
    }

    // 3. Real Linux Tesseract OCR benchmark on synthetic crisp text PNG (generated via ImageMagick `convert`)
    let ocr_png_path = tmp.path().join("ocr-fixture.png");
    let gen_status = Command::new("convert")
        .args([
            "-size",
            "640x160",
            "xc:white",
            "-font",
            "DejaVu-Sans-Bold",
            "-pointsize",
            "42",
            "-fill",
            "black",
            "-gravity",
            "center",
            "-annotate",
            "0",
            "UNISYNC LINUX OCR 2026",
            ocr_png_path.to_str().unwrap(),
        ])
        .status()
        .expect("imagemagick convert");
    assert!(gen_status.success(), "failed generating synthetic OCR image");
    let ocr_bytes = std::fs::read(&ocr_png_path).unwrap();
    let t0 = Instant::now();
    let ocr_text = recognize_text_from_image_bytes(&ocr_bytes).expect("tesseract OCR");
    let elapsed_ms = t0.elapsed().as_millis();
    println!("Linux Tesseract OCR elapsed={}ms text={:?}", elapsed_ms, ocr_text);
    assert!(
        ocr_text.to_uppercase().contains("UNISYNC") && ocr_text.contains("2026"),
        "expected OCR to read UNISYNC ... 2026, got: {ocr_text:?}"
    );
    assert!(
        elapsed_ms < 5000,
        "Linux Tesseract OCR took too long ({elapsed_ms}ms)"
    );

    // 4. Native Open/Reveal via isolated synthetic `xdg-open` + failure reporting
    let missing = tmp.path().join("does-not-exist.md");
    let err = open_path_in_os(&missing, false).unwrap_err();
    assert!(
        err.to_string().contains("no longer exists"),
        "expected clear missing-file error, got: {err}"
    );

    // Test real `xdg-open` success & failure propagation using an isolated PATH shim
    let shim_dir = tmp.path().join("shim-bin");
    std::fs::create_dir_all(&shim_dir).unwrap();
    let log_file = tmp.path().join("xdg-open.log");
    let shim_script = shim_dir.join("xdg-open");
    std::fs::write(
        &shim_script,
        format!(
            "#!/bin/sh\necho \"$1\" >> \"{}\"\nif [ \"${{UNISYNC_TEST_FAIL_OPEN:-0}}\" = \"1\" ]; then\n  echo \"no handler for mime\" >&2\n  exit 3\nfi\nexit 0\n",
            log_file.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shim_script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let old_path = std::env::var_os("PATH").unwrap_or_default();
    let mut new_path = std::ffi::OsString::from(shim_dir.as_os_str());
    new_path.push(":");
    new_path.push(&old_path);
    std::env::set_var("PATH", &new_path);

    // Open succeeds and passes exact file path
    open_path_in_os(&f, false).expect("open existing file via xdg-open");
    // Reveal falls back cleanly to parent directory when no FileManager1 D-Bus service runs
    open_path_in_os(&f, true).expect("reveal existing file parent via xdg-open");
    let logged = std::fs::read_to_string(&log_file).unwrap();
    assert!(logged.contains(&f.display().to_string()), "log={logged}");
    assert!(logged.contains(&tmp.path().display().to_string()), "log={logged}");

    // Non-zero exit code from xdg-open MUST be reported back to caller!
    std::env::set_var("UNISYNC_TEST_FAIL_OPEN", "1");
    let open_fail = open_path_in_os(&f, false).unwrap_err();
    assert!(
        open_fail.to_string().contains("no handler for mime"),
        "expected xdg-open stderr propagated, got: {open_fail}"
    );
    std::env::remove_var("UNISYNC_TEST_FAIL_OPEN");
    std::env::set_var("PATH", &old_path);

    // 5. XDG autostart enable/disable in isolated XDG_CONFIG_HOME
    let xdg_dir = tmp.path().join("xdg-config");
    std::env::set_var("XDG_CONFIG_HOME", &xdg_dir);
    let desktop_path = set_autostart(true, "/usr/bin/unisync-desktop").expect("enable autostart");
    assert!(desktop_path.exists());
    let contents = std::fs::read_to_string(&desktop_path).unwrap();
    assert!(contents.contains("Exec=/usr/bin/unisync-desktop --minimized"));
    set_autostart(false, "/usr/bin/unisync-desktop").expect("disable autostart");
    assert!(!desktop_path.exists());
    std::env::remove_var("XDG_CONFIG_HOME");
}
