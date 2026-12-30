//! Lifetime of automatic clipboard work in native desktop services.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{future::Future, sync::Arc};
use tokio::sync::{watch, Mutex};
use unisync_core::{EngineEvent, ReliableEngineEvent, ReliableEventStream, UniSyncEngine};

use unisync_protocol::{PasteRecord, PasteType, DEFAULT_MAX_INLINE_BYTES};

/// Keep the original clipboard baseline while a background download finishes.
/// Availability by itself must never turn an old history image into a live paste.
pub async fn load_clipboard_image_blob(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    blob: &unisync_protocol::BlobRef,
    passive: bool,
) -> Result<Vec<u8>, unisync_core::EngineError> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut arrivals = passive.then(|| engine.subscribe_reliable());
    let (hash, size) = (blob.blob_hash, blob.total_size_bytes);
    let error = match engine.pull_remote_blob(record.id, hash, size, Some(record.origin_device_id)).await {
        Ok(bytes) => return Ok(bytes),
        Err(error) => error,
    };
    let Some(events) = arrivals.as_mut() else { return Err(error) };
    if !engine.can_auto_download_clipboard(record) {
        return Err(error);
    }
    let wait = async {
        while let Some(ReliableEngineEvent::Event(event)) = events.recv().await {
            match *event {
                EngineEvent::ClipboardDownloadAvailabilityChanged(id) if id == record.id => {
                    let current = engine.downloaded_clipboard_image(id, record.updated_hlc)?;
                    if current.content_hash != record.content_hash {
                        return None;
                    }
                    let local = engine.clone();
                    return tokio::task::spawn_blocking(move || local.read_local_blob(hash, size))
                        .await.ok()?.ok()?;
                }
                EngineEvent::ClipboardDownloadPolicyChanged
                | EngineEvent::SpacesChanged(_)
                | EngineEvent::CircleUpdated { .. } => break,
                EngineEvent::LocalPasteCaptured(next) | EngineEvent::RemotePasteReceived(next)
                    if next.updated_hlc >= record.updated_hlc => break,
                _ => {}
            }
        }
        None
    };
    tokio::time::timeout_at(deadline, wait).await.ok().flatten().ok_or(error)
}

/// Keep the complete plain text when optional rich formats exceed the capture budget.
pub fn fit_rich_text_to_capture_limit(
    plain: &str,
    html: &mut Option<String>,
    rtf: &mut Option<Vec<u8>>,
) {
    let with_html = plain
        .len()
        .saturating_add(html.as_ref().map_or(0, String::len));
    if with_html.saturating_add(rtf.as_ref().map_or(0, Vec::len)) > DEFAULT_MAX_INLINE_BYTES {
        *rtf = None;
    }
    if with_html > DEFAULT_MAX_INLINE_BYTES {
        *html = None;
    }
}

#[cfg(test)]
mod rich_text_tests {
    use super::*;

    #[test]
    fn large_rich_formats_keep_plain_text_and_drop_rtf_first() {
        let plain = "copied text";
        let mut html = Some("<b>copied text</b>".to_string());
        let mut rtf = Some(vec![0; DEFAULT_MAX_INLINE_BYTES]);
        fit_rich_text_to_capture_limit(plain, &mut html, &mut rtf);
        assert!(html.is_some());
        assert!(rtf.is_none());

        let mut html = Some("x".repeat(DEFAULT_MAX_INLINE_BYTES));
        fit_rich_text_to_capture_limit(plain, &mut html, &mut rtf);
        assert!(html.is_none());
    }

    #[test]
    fn automatic_staging_counts_nested_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("staging");
        assert_eq!(staged_file_bytes(root.clone()).unwrap(), 0);

        let bundle = root.join("bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(root.join("file"), b"abc").unwrap();
        std::fs::write(bundle.join("nested"), b"defg").unwrap();

        assert_eq!(staged_file_bytes(root).unwrap(), 7);
    }

    #[test]
    fn automatic_staging_evicts_oldest_and_leaves_clipboard_files_available() {
        let temp = tempfile::tempdir().unwrap();
        let automatic = temp.path().join("automatic-clipboard");
        let older = automatic.join("a-older");
        let newer = automatic.join("b-newer");
        let published = automatic.join("c-published");
        let manual = temp.path().join("manual");
        for dir in [&older, &newer, &published, &manual] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("file"), b"abc").unwrap();
        }

        evict_automatic_bundles(&automatic, std::slice::from_ref(&published), 6, None).unwrap();
        assert!(!older.exists());
        assert!(newer.exists());
        assert!(published.exists());
        assert!(manual.exists());

        evict_automatic_bundles(&automatic, std::slice::from_ref(&published), 0, None).unwrap();
        assert!(!newer.exists());
        assert_eq!(std::fs::read(published.join("file")).unwrap(), b"abc");
    }
}

/// Fetch complete text representations while allowing rich formats to be unavailable.
pub async fn hydrate_clipboard_text(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    plain_text_only: bool,
) -> Result<PasteRecord, unisync_core::EngineError> {
    let mut hydrated = record.clone();
    let mut rich_failure = None;
    let mut has_text = false;
    for rep in &mut hydrated.representations {
        let rich = matches!(rep.rep_type, PasteType::Html | PasteType::Rtf);
        if rich && plain_text_only {
            continue;
        }
        if !rich && !matches!(rep.rep_type, PasteType::Text | PasteType::Url | PasteType::Color) {
            continue;
        }
        if rep.blob_ref.is_some() {
            match engine
                .load_representation_bytes(record.id, rep, Some(record.origin_device_id))
                .await
            {
                Ok(bytes) => rep.inline_data = Some(bytes),
                Err(error) if rich => {
                    rich_failure = Some(error);
                    // A spilled rich-format preview is incomplete markup.
                    rep.inline_data = None;
                }
                Err(error) => return Err(error),
            }
        }
        has_text |= rep.inline_data.as_ref().is_some_and(|bytes| !bytes.is_empty());
    }
    if let Some(error) = rich_failure {
        if !has_text {
            return Err(error);
        }
    }
    Ok(hydrated)
}

/// Makes the existing text of a file clip available independently of its attachment.
pub fn file_clipboard_text_fallback(record: &PasteRecord) -> Option<PasteRecord> {
    if record.primary_type != PasteType::File {
        return None;
    }
    let mut text = record.clone();
    text.representations.retain(|rep| {
        matches!(
            rep.rep_type,
            PasteType::Text | PasteType::Url | PasteType::Color | PasteType::Html | PasteType::Rtf
        ) && (rep.blob_ref.is_some() || rep.inline_data.as_ref().is_some_and(|data| !data.is_empty()))
    });
    if text.representations.is_empty() {
        return None;
    }
    text.primary_type = text.representations[0].rep_type;
    text.total_size_bytes = text
        .representations
        .iter()
        .fold(0u64, |size, rep| size.saturating_add(rep.size_bytes));
    Some(text)
}

const AUTOMATIC_FILE_STAGING_LIMIT: u64 = 512 * 1024 * 1024;
static AUTOMATIC_STAGING: Mutex<()> = Mutex::const_new(());

#[derive(Default)]
struct ClipboardStagingRetention {
    preparing: Vec<PathBuf>,
    published: Vec<PathBuf>,
}

static STAGING_RETENTION: std::sync::LazyLock<std::sync::Mutex<ClipboardStagingRetention>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(ClipboardStagingRetention::default()));

pub struct AutomaticStagedFiles {
    paths: Vec<PathBuf>,
    bundle: PathBuf,
}

impl AutomaticStagedFiles {
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn mark_published(&self) {
        let mut retention = STAGING_RETENTION
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        retention
            .published
            .retain(|path| path.parent() != self.bundle.parent());
        retention.published.push(self.bundle.clone());
    }
}

impl Drop for AutomaticStagedFiles {
    fn drop(&mut self) {
        STAGING_RETENTION
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .preparing
            .retain(|path| path != &self.bundle);
    }
}

/// Keep recently staged automatic offers within the budget while allowing
/// the current and next policy-approved offers to coexist.
pub async fn stage_automatic_clipboard_files(
    engine: &Arc<UniSyncEngine>,
    record: &PasteRecord,
    staging_root: &Path,
) -> Result<AutomaticStagedFiles, unisync_core::EngineError> {
    let requested = record
        .representations
        .iter()
        .filter(|rep| rep.rep_type == PasteType::File)
        .filter_map(|rep| rep.blob_ref.as_ref())
        .fold(0u64, |total, blob| {
            let manifest_size = blob
                .file_manifest
                .iter()
                .filter(|entry| !entry.is_dir)
                .fold(0u64, |bytes, entry| bytes.saturating_add(entry.size_bytes));
            total.saturating_add(blob.total_size_bytes.max(manifest_size))
        });
    let _reservation = AUTOMATIC_STAGING.lock().await;
    let root = staging_root.join("automatic-clipboard");
    let cleanup_root = root.clone();
    tokio::task::spawn_blocking(move || {
        evict_automatic_bundles(
            &cleanup_root,
            &protected_bundles(),
            AUTOMATIC_FILE_STAGING_LIMIT.saturating_sub(requested),
            None,
        )
    })
    .await
    .map_err(|error| {
        unisync_core::EngineError::State(format!("staging cleanup task failed: {error}"))
    })??;
    let paths = engine.stage_file_bundle(record, &root).await?;
    let bundle = paths
        .first()
        .and_then(|path| path.strip_prefix(&root).ok())
        .and_then(|relative| relative.components().next())
        .map(|name| root.join(name))
        .ok_or_else(|| unisync_core::EngineError::State("File staging produced no bundle".into()))?;
    STAGING_RETENTION
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .preparing
        .push(bundle.clone());
    Ok(AutomaticStagedFiles { bundle, paths })
}

fn protected_bundles() -> Vec<PathBuf> {
    let retention = STAGING_RETENTION.lock().unwrap_or_else(|error| error.into_inner());
    retention.preparing.iter().chain(&retention.published).cloned().collect()
}

/// The periodic desktop sweep must protect the same offers as budget eviction.
pub fn prune_stale_automatic_bundles(root: &Path, max_age: std::time::Duration) -> usize {
    let Ok(_reservation) = AUTOMATIC_STAGING.try_lock() else { return 0 };
    evict_automatic_bundles(root, &protected_bundles(), 0, Some(max_age)).unwrap_or_default()
}

fn evict_automatic_bundles(
    root: &Path,
    protected: &[PathBuf],
    target: u64,
    max_age: Option<std::time::Duration>,
) -> std::io::Result<usize> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let resolved_root = root.canonicalize()?;
    let resolved_parent = root.parent().map(std::fs::canonicalize).transpose()?;
    if resolved_root.parent() != resolved_parent.as_deref()
        || resolved_root.file_name() != root.file_name()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "automatic staging directory redirects outside its expected path",
        ));
    }
    let mut used = 0u64;
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        let modified = entry.metadata()?.modified()?;
        if max_age.is_some_and(|age| modified.elapsed().unwrap_or_default() < age) {
            continue;
        }
        let size = if max_age.is_some() { 0 } else { staged_file_bytes(path.clone())? };
        used = used.saturating_add(size);
        if !protected.contains(&path) {
            candidates.push((modified, path, size));
        }
    }
    candidates.sort_unstable();
    let mut removed = 0;
    for (_, path, size) in candidates {
        if max_age.is_none() && used <= target {
            break;
        }
        let Ok(resolved) = path.canonicalize() else {
            continue;
        };
        if resolved.parent() == Some(resolved_root.as_path())
            && resolved.file_name() == path.file_name()
            && std::fs::remove_dir_all(resolved).is_ok()
        {
            used = used.saturating_sub(size);
            removed += 1;
        }
    }
    Ok(removed)
}

fn staged_file_bytes(root: PathBuf) -> std::io::Result<u64> {
    let mut directories = vec![root];
    let mut bytes = 0u64;
    while let Some(directory) = directories.pop() {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                directories.push(entry.path());
            } else if kind.is_file() {
                bytes = bytes.saturating_add(entry.metadata()?.len());
            }
        }
    }
    Ok(bytes)
}

pub struct AutomaticClipboardSync {
    engine: Arc<UniSyncEngine>,
    session: watch::Sender<Option<Arc<ClipboardSyncSession>>>,
}

pub struct ClipboardSyncSession {
    active: watch::Sender<bool>,
    events: Mutex<ReliableEventStream>,
    urgent_skipped: AtomicU64,
}

impl AutomaticClipboardSync {
    pub fn new(engine: Arc<UniSyncEngine>, enabled: bool) -> Self {
        let (session, _) = watch::channel(enabled.then(|| ClipboardSyncSession::new(&engine)));
        Self { engine, session }
    }

    pub fn session(&self) -> Option<Arc<ClipboardSyncSession>> {
        self.session.borrow().clone()
    }

    pub async fn wait_until_enabled(&self) {
        let mut session = self.session.subscribe();
        let _ = session.wait_for(Option::is_some).await;
    }

    pub fn set_enabled(&self, enabled: bool, before_enable: impl FnOnce()) {
        self.session.send_if_modified(|current| {
            if current.is_some() == enabled {
                return false;
            }
            if let Some(previous) = current.take() {
                previous.active.send_replace(false);
            } else {
                before_enable();
                // Subscribe here so arrivals from the disabled interval cannot reach the worker.
                *current = Some(ClipboardSyncSession::new(&self.engine));
            }
            true
        });
    }

    pub fn events(&self) -> ClipboardSyncEvents {
        ClipboardSyncEvents(self.session.subscribe())
    }
}

impl ClipboardSyncSession {
    fn new(engine: &UniSyncEngine) -> Arc<Self> {
        Arc::new(Self {
            active: watch::channel(true).0,
            events: Mutex::new(engine.subscribe_reliable()),
            urgent_skipped: AtomicU64::new(0),
        })
    }

    /// Urgent events that could not be recovered within this enabled interval.
    pub fn urgent_skipped(&self) -> u64 {
        self.urgent_skipped.load(Ordering::Relaxed)
    }

    pub fn is_active(&self) -> bool {
        *self.active.borrow()
    }

    /// Serialize a native write or revision update with disabling this session.
    pub fn commit<T>(&self, write: impl FnOnce() -> T) -> Option<T> {
        let active = self.active.borrow();
        (*active).then(write)
    }

    pub async fn while_active<F: Future>(&self, work: F) -> Option<F::Output> {
        let mut active = self.active.subscribe();
        if !*active.borrow() {
            return None;
        }
        tokio::select! {
            biased;
            _ = active.changed() => None,
            result = work => Some(result),
        }
    }
}

pub struct ClipboardSyncEvents(watch::Receiver<Option<Arc<ClipboardSyncSession>>>);

impl ClipboardSyncEvents {
    pub async fn recv(&mut self) -> Option<(EngineEvent, Arc<ClipboardSyncSession>)> {
        loop {
            let session = self.0.borrow_and_update().clone();
            if let Some(session) = session {
                let event = session
                    .while_active(async { session.events.lock().await.recv().await })
                    .await;
                match event {
                    Some(Some(ReliableEngineEvent::Event(event))) => return Some((*event, session)),
                    Some(Some(ReliableEngineEvent::UrgentLagged { skipped })) => {
                        // Continue at the next retained live arrival. A history scan could
                        // write a local clip or one from a previous enabled interval.
                        session.urgent_skipped.fetch_add(skipped, Ordering::Relaxed);
                        continue;
                    }
                    Some(Some(ReliableEngineEvent::NonUrgentLagged { .. })) => continue,
                    Some(None) => return None,
                    None => continue,
                }
            }
            self.0.changed().await.ok()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;
    use tempfile::tempdir;
    use unisync_core::{ClipboardProbe, EngineConfig};
    use unisync_protocol::PlatformKind;

    async fn test_engine() -> (tempfile::TempDir, Arc<UniSyncEngine>) {
        let dir = tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "DesktopTest".to_string(),
            PlatformKind::Linux,
        );
        cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.url_previews_enabled = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        (dir, engine)
    }

    #[tokio::test]
    async fn late_image_download_only_recovers_a_still_current_live_copy() {
        let (_dir, engine) = test_engine().await;
        let bytes = b"synthetic image";
        let image = engine.capture_local_image(
            bytes.to_vec(), "image/png".into(), Some(2), Some(2), None, &ClipboardProbe::default(),
        ).await.unwrap().unwrap();
        let blob = image.representations[0].blob_ref.as_ref().unwrap();
        engine.blob_store().delete_blob(&blob.blob_hash).unwrap();
        assert!(load_clipboard_image_blob(&engine, &image, blob, false).await.is_err());
        for superseded in [false, true] {
            let pending = load_clipboard_image_blob(&engine, &image, blob, true);
            tokio::pin!(pending);
            assert!(tokio::time::timeout(Duration::from_millis(60), &mut pending).await.is_err());
            if superseded {
                engine.capture_local_text("Newer copy".into(), None, None, &ClipboardProbe::default())
                    .await.unwrap().unwrap();
            }
            engine.blob_store().put_bytes(bytes).unwrap();
            engine.keep_clipboard_item_offline(image.id).await.unwrap();
            let recovered = tokio::time::timeout(Duration::from_secs(2), pending).await.unwrap();
            if superseded {
                assert!(recovered.is_err());
            } else {
                assert_eq!(recovered.unwrap(), bytes);
            }
            engine.blob_store().delete_blob(&blob.blob_hash).unwrap();
        }
        engine.shutdown();
    }

    #[tokio::test]
    async fn toggle_suppresses_disabled_interval_arrivals_and_serializes_commit() {
        let (_dir, engine) = test_engine().await;
        let sync = AutomaticClipboardSync::new(engine.clone(), true);
        let mut events = sync.events();

        let first_session = sync.session().expect("enabled session");
        assert!(first_session.is_active());
        assert_eq!(first_session.commit(|| 42), Some(42));

        async fn next_local_paste(
            events: &mut ClipboardSyncEvents,
        ) -> (unisync_protocol::PasteRecord, Arc<ClipboardSyncSession>) {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let (ev, sess) = events.recv().await.expect("stream open");
                    if let EngineEvent::LocalPasteCaptured(rec) = ev {
                        return (rec, sess);
                    }
                }
            })
            .await
            .expect("timed out waiting for LocalPasteCaptured")
        }

        // While enabled, captured clipboard items are delivered.
        engine
            .capture_local_text(
                "before-disable".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap();
        let (rec1, sess) = next_local_paste(&mut events).await;
        assert_eq!(rec1.plain_text_preview().as_deref(), Some("before-disable"));
        assert!(Arc::ptr_eq(&sess, &first_session));

        // Disable automatic clipboard sync: previous session is invalidated immediately.
        sync.set_enabled(false, || panic!("before_enable must not run on disable"));
        assert!(sync.session().is_none());
        assert!(!first_session.is_active());
        assert_eq!(first_session.commit(|| 99), None);

        // Events produced during the disabled window must NOT be delivered after re-enable.
        engine
            .capture_local_text(
                "during-disable".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap();

        let before_enable_calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = before_enable_calls.clone();
        sync.set_enabled(true, move || {
            calls_clone.fetch_add(1, Ordering::SeqCst);
        });
        // Redundant enable is a no-op and does not invoke before_enable again.
        let calls_clone2 = before_enable_calls.clone();
        sync.set_enabled(true, move || {
            calls_clone2.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(before_enable_calls.load(Ordering::SeqCst), 1);

        // New event after re-enable arrives cleanly on the new session without leaking the disabled item.
        let second_session = sync.session().expect("re-enabled session");
        assert!(!Arc::ptr_eq(&first_session, &second_session));
        engine
            .capture_local_text(
                "after-enable".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap();
        let (rec2, sess2) = next_local_paste(&mut events).await;
        assert_eq!(
            rec2.plain_text_preview().as_deref(),
            Some("after-enable"),
            "disabled-interval event leaked into re-enabled session"
        );
        assert!(Arc::ptr_eq(&sess2, &second_session));

        engine.shutdown();
    }

    #[tokio::test]
    async fn while_active_cancels_on_disable_and_wait_until_enabled_wakes() {
        let (_dir, engine) = test_engine().await;
        let sync = Arc::new(AutomaticClipboardSync::new(engine.clone(), false));

        // wait_until_enabled blocks while disabled and wakes immediately upon enable.
        let waiter_sync = sync.clone();
        let waiter = tokio::spawn(async move {
            waiter_sync.wait_until_enabled().await;
        });
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!waiter.is_finished());

        sync.set_enabled(true, || {});
        tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("wait_until_enabled did not wake")
            .unwrap();

        // while_active returns None immediately when session is disabled mid-flight.
        let session = sync.session().expect("active session");
        let work_handle = tokio::spawn(async move {
            session
                .while_active(async {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    123
                })
                .await
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        sync.set_enabled(false, || {});
        let res = tokio::time::timeout(Duration::from_secs(2), work_handle)
            .await
            .expect("while_active did not cancel")
            .unwrap();
        assert_eq!(res, None);

        engine.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reliable_stream_delivers_urgent_arrivals_under_broadcast_ring_flood_and_respects_disable()
    {
        let (_rx_dir, receiver) = test_engine().await;
        let (_tx_dir, sender) = test_engine().await;

        let offer = receiver
            .start_pairing_acceptor(unisync_protocol::PairingMode::Pin6, 120)
            .unwrap();
        sender
            .pair_with_pin(receiver.local_quic_addr(), &offer.pin6.unwrap())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while receiver.connected_peers().await.is_empty()
                || sender.connected_peers().await.is_empty()
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("paired peers connected");

        let sync = AutomaticClipboardSync::new(receiver.clone(), true);
        let first_session = sync.session().expect("initial enabled session");
        let mut events = sync.events();

        // Send urgent Personal Clip and urgent OTP from paired peer before flooding the broadcast ring.
        let urgent_clip = sender
            .capture_local_text(
                "desktop-clip-survives-flood".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let urgent_otp = sender
            .capture_otp(unisync_core::OtpCaptureInput {
                raw_text: "Your DesktopBank verification code is 583921".into(),
                title: None,
                sender: Some("DesktopBank".into()),
                app_id: None,
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: unisync_core::now_unix_ms(),
            })
            .await
            .unwrap()
            .unwrap();

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let has_clip = receiver.storage().get_item(urgent_clip.id).unwrap().is_some();
                let has_otp = receiver.storage().get_item(urgent_otp.id).unwrap().is_some();
                if has_clip && has_otp {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("urgent arrivals landed on receiver");

        // Intentionally overflow the 8,192-slot broadcast ring with 9,000 non-urgent events
        // without draining `events` first.
        let rx_flood = Arc::clone(&receiver);
        tokio::task::spawn_blocking(move || {
            for i in 0..9_000usize {
                rx_flood
                    .update_spaces_preferences(Some(i % 2 == 0), None)
                    .unwrap();
            }
        })
        .await
        .unwrap();

        // Both urgent arrivals MUST still be delivered cleanly through ClipboardSyncEvents::recv()
        // with zero drops (and each delivered once, never duplicated by the broadcast lane).
        let mut clip_hits = 0usize;
        let mut otp_hits = 0usize;
        tokio::time::timeout(Duration::from_secs(5), async {
            while clip_hits == 0 || otp_hits == 0 {
                let (ev, sess) = events.recv().await.expect("stream open");
                assert!(Arc::ptr_eq(&sess, &first_session));
                match ev {
                    EngineEvent::RemotePasteReceived(rec) if rec.id == urgent_clip.id => {
                        clip_hits += 1;
                    }
                    EngineEvent::OtpReceived { record, .. } if record.id == urgent_otp.id => {
                        otp_hits += 1;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("both urgent clip and urgent OTP must survive >8,192-event broadcast flood");

        // Briefly drain any trailing queued events to verify neither urgent arrival was duplicated.
        while let Ok(Some((ev, _))) =
            tokio::time::timeout(Duration::from_millis(50), events.recv()).await
        {
            match ev {
                EngineEvent::RemotePasteReceived(rec) if rec.id == urgent_clip.id => clip_hits += 1,
                EngineEvent::OtpReceived { record, .. } if record.id == urgent_otp.id => {
                    otp_hits += 1;
                }
                _ => {}
            }
        }
        assert_eq!(clip_hits, 1, "urgent RemotePasteReceived delivered once");
        assert_eq!(otp_hits, 1, "urgent OtpReceived delivered once");

        // Disable sync: urgent arrivals during the disabled interval must NOT leak after re-enable.
        sync.set_enabled(false, || {});
        let suppressed_clip = sender
            .capture_local_text(
                "suppressed-while-disabled".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let suppressed_otp = sender
            .capture_otp(unisync_core::OtpCaptureInput {
                raw_text: "Your SuppressedSvc verification code is 774219".into(),
                title: None,
                sender: Some("SuppressedSvc".into()),
                app_id: None,
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: unisync_core::now_unix_ms(),
            })
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let has_clip = receiver
                    .storage()
                    .get_item(suppressed_clip.id)
                    .unwrap()
                    .is_some();
                let has_otp = receiver
                    .storage()
                    .get_item(suppressed_otp.id)
                    .unwrap()
                    .is_some();
                if has_clip && has_otp {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("suppressed arrivals landed on receiver storage");

        sync.set_enabled(true, || {});
        let second_session = sync.session().expect("re-enabled session");
        assert!(!Arc::ptr_eq(&first_session, &second_session));

        let resumed_clip = sender
            .capture_local_text(
                "resumed-after-reenable".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let (ev, sess) = events.recv().await.expect("stream open");
                assert!(Arc::ptr_eq(&sess, &second_session));
                match ev {
                    EngineEvent::RemotePasteReceived(rec) if rec.id == suppressed_clip.id => {
                        panic!("disabled-interval urgent clip leaked after re-enable");
                    }
                    EngineEvent::OtpReceived { record, .. } if record.id == suppressed_otp.id => {
                        panic!("disabled-interval urgent OTP leaked after re-enable");
                    }
                    EngineEvent::RemotePasteReceived(rec) if rec.id == resumed_clip.id => break,
                    _ => {}
                }
            }
        })
        .await
        .expect("post-re-enable urgent clip must arrive on new session");

        sender.shutdown();
        receiver.shutdown();
    }
}
