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
