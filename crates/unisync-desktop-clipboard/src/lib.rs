//! Lifetime of automatic clipboard work in native desktop services.

use std::{future::Future, sync::Arc};
use tokio::sync::{broadcast, watch, Mutex};
use unisync_core::{EngineEvent, UniSyncEngine};

pub struct AutomaticClipboardSync {
    engine: Arc<UniSyncEngine>,
    session: watch::Sender<Option<Arc<ClipboardSyncSession>>>,
}

pub struct ClipboardSyncSession {
    active: watch::Sender<bool>,
    events: Mutex<broadcast::Receiver<EngineEvent>>,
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
            events: Mutex::new(engine.subscribe()),
        })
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
                    Some(Ok(event)) => return Some((event, session)),
                    Some(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    Some(Err(broadcast::error::RecvError::Closed)) => return None,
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
    use std::sync::atomic::{AtomicUsize, Ordering};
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
}
