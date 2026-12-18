use super::*;
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Mutex as AsyncMutex};
use unisync_protocol::{HlcTimestamp, SignedClipboardDownloadPolicy};

pub use unisync_protocol::{ClipboardDownloadMode, ClipboardDownloadPolicy};

const MIB: u64 = 1024 * 1024;
const LOCAL_RULE: &str = "clipboard-download/local";
const POLICY_SIGNATURE_DOMAIN: &[u8] = b"unisync-clipboard-download-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardDownloadPolicyState {
    pub local: ClipboardDownloadPolicy,
    pub shared: Option<ClipboardDownloadPolicy>,
    pub effective: ClipboardDownloadPolicy,
    pub uses_shared: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeviceRule {
    policy: ClipboardDownloadPolicy,
    overrides: Option<HlcTimestamp>,
}

type ExchangeState = (CircleId, Option<HlcTimestamp>, Instant);

pub(super) struct ClipboardDownloads {
    policy_lock: Mutex<()>,
    exchanges: Mutex<HashMap<DeviceId, ExchangeState>>,
    policy_changed: watch::Sender<u64>,
    preempt: watch::Sender<u64>,
    operation: AsyncMutex<()>,
}

impl Default for ClipboardDownloads {
    fn default() -> Self {
        Self {
            policy_lock: Mutex::new(()),
            exchanges: Mutex::new(HashMap::new()),
            policy_changed: watch::channel(0).0,
            preempt: watch::channel(0).0,
            operation: AsyncMutex::new(()),
        }
    }
}

fn shared_rule_key(circle: CircleId) -> String {
    format!("clipboard-download/shared/{circle}")
}

fn signed_rule_bytes(
    circle: CircleId,
    revision: HlcTimestamp,
    policy: ClipboardDownloadPolicy,
) -> Result<Vec<u8>, StorageError> {
    let mut bytes = POLICY_SIGNATURE_DOMAIN.to_vec();
    ciborium::into_writer(&(circle, revision, policy), &mut bytes)
        .map_err(|error| StorageError::Cbor(error.to_string()))?;
    Ok(bytes)
}

fn attachment(record: &PasteRecord) -> Option<(&BlobRef, u64)> {
    if record.is_deleted || !matches!(record.primary_type, PasteType::File | PasteType::Image) {
        return None;
    }
    let rep = record.representations.iter().find(|rep| {
        rep.rep_type == record.primary_type && rep.mime_type != super::SPILLED_MANIFEST_MIME
    })?;
    let blob = rep.blob_ref.as_ref()?;
    let bytes = if blob.file_manifest.is_empty() || record.primary_type == PasteType::Image {
        blob.total_size_bytes
    } else {
        blob.file_manifest
            .iter()
            .filter(|entry| !entry.is_dir)
            .try_fold(0u64, |total, entry| total.checked_add(entry.size_bytes))?
    };
    (bytes == blob.total_size_bytes && bytes == rep.size_bytes && bytes == record.total_size_bytes)
        .then_some((blob, bytes))
}

impl UniSyncEngine {
    fn read_clipboard_rule<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<T>, StorageError> {
        self.storage
            .read_config(key)?
            .map(|value| {
                serde_json::from_str(&value).map_err(|error| StorageError::Cbor(error.to_string()))
            })
            .transpose()
    }

    fn write_clipboard_rule(&self, key: &str, rule: &impl Serialize) -> Result<(), StorageError> {
        let value =
            serde_json::to_string(rule).map_err(|error| StorageError::Cbor(error.to_string()))?;
        self.storage.write_config(key, &value)
    }

    pub(super) fn shared_clipboard_rule(
        &self,
        circle: CircleId,
    ) -> Result<Option<SignedClipboardDownloadPolicy>, StorageError> {
        self.read_clipboard_rule(&shared_rule_key(circle))
    }

    fn default_clipboard_rule(&self) -> ClipboardDownloadPolicy {
        ClipboardDownloadPolicy::for_platform(self.config.read().expect("cfg lock").platform)
    }

    fn clipboard_policy_state(
        &self,
        circle: Option<CircleId>,
    ) -> Result<ClipboardDownloadPolicyState, StorageError> {
        let local = self
            .read_clipboard_rule::<DeviceRule>(LOCAL_RULE)?
            .unwrap_or(DeviceRule {
                policy: self.default_clipboard_rule(),
                overrides: None,
            });
        let shared = match circle {
            Some(circle) => self.shared_clipboard_rule(circle)?,
            None => None,
        };
        // A broken saved rule must not quietly enable the new default.
        if !local.policy.is_valid() || shared.as_ref().is_some_and(|rule| !rule.policy.is_valid()) {
            return Err(StorageError::Cbor(
                "invalid saved clipboard download rule".into(),
            ));
        }
        let active = shared
            .as_ref()
            .filter(|rule| local.overrides != Some(rule.revision));
        Ok(ClipboardDownloadPolicyState {
            local: local.policy,
            shared: shared.as_ref().map(|rule| rule.policy),
            effective: active.map_or(local.policy, |rule| rule.policy),
            uses_shared: active.is_some(),
        })
    }

    pub fn clipboard_download_policy(&self) -> ClipboardDownloadPolicyState {
        let _lock = self
            .clipboard_downloads
            .policy_lock
            .lock()
            .expect("clipboard rule lock");
        let circle = self.circle_id_and_epoch().ok().map(|(id, _)| id);
        self.clipboard_policy_state(circle).unwrap_or_else(|error| {
            warn!("could not load clipboard download setting: {error}");
            let off = ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::Off,
                limit_bytes: 0,
            };
            ClipboardDownloadPolicyState {
                local: off,
                shared: None,
                effective: off,
                uses_shared: false,
            }
        })
    }

    pub fn set_clipboard_download_policy(
        &self,
        policy: ClipboardDownloadPolicy,
        apply_to_circle: bool,
    ) -> Result<ClipboardDownloadPolicyState, EngineError> {
        if !policy.is_valid() {
            return Err(EngineError::State(
                "invalid clipboard download limit".into(),
            ));
        }
        let _lock = self
            .clipboard_downloads
            .policy_lock
            .lock()
            .expect("clipboard rule lock");
        let (circle, _) = self.circle_id_and_epoch()?;
        let current = self.shared_clipboard_rule(circle)?;
        if apply_to_circle {
            if let Some(current) = current {
                self.clock.observe(current.revision);
            }
            let revision = self.clock.tick();
            let signature = self
                .identity
                .sign(&signed_rule_bytes(circle, revision, policy)?);
            self.write_clipboard_rule(
                &shared_rule_key(circle),
                &SignedClipboardDownloadPolicy {
                    revision,
                    policy,
                    signature: signature.to_vec(),
                },
            )?;
            self.replica_wake.notify_one();
        } else {
            self.write_clipboard_rule(
                LOCAL_RULE,
                &DeviceRule {
                    policy,
                    overrides: current.map(|rule| rule.revision),
                },
            )?;
        }
        self.clipboard_policy_changed();
        Ok(self.clipboard_policy_state(Some(circle))?)
    }

    fn clipboard_policy_changed(&self) {
        self.clipboard_downloads
            .policy_changed
            .send_modify(|value| *value = value.wrapping_add(1));
        let _ = self
            .events
            .send(EngineEvent::ClipboardDownloadPolicyChanged);
    }

    pub(super) fn accept_clipboard_rule(
        &self,
        circle: CircleId,
        rule: SignedClipboardDownloadPolicy,
    ) -> Result<(), EngineError> {
        let _lock = self
            .clipboard_downloads
            .policy_lock
            .lock()
            .expect("clipboard rule lock");
        if self.circle_id_and_epoch()?.0 != circle || !rule.policy.is_valid() {
            return Ok(());
        }
        if self
            .shared_clipboard_rule(circle)?
            .is_some_and(|current| current.revision >= rule.revision)
        {
            return Ok(());
        }
        let member = if rule.revision.node_id == self.device_id() {
            self.local_profile()
        } else {
            self.member_profile(rule.revision.node_id)?
        };
        crate::crypto::verify_ed25519(
            &member.ed25519_pub,
            &signed_rule_bytes(circle, rule.revision, rule.policy)?,
            &rule.signature,
        )?;
        self.write_clipboard_rule(&shared_rule_key(circle), &rule)?;
        self.clock.observe(rule.revision);
        self.clipboard_policy_changed();
        self.replica_wake.notify_one();
        Ok(())
    }

    pub(super) fn reset_clipboard_policy_exchange(&self, peer: DeviceId) {
        self.clipboard_downloads
            .exchanges
            .lock()
            .expect("clipboard rule exchanges")
            .remove(&peer);
    }

    pub(super) async fn exchange_clipboard_rule(&self, link: &ActivePeerLink, circle: CircleId) {
        let Ok(update) = self.shared_clipboard_rule(circle) else {
            return;
        };
        let revision = update.as_ref().map(|rule| rule.revision);
        {
            let exchanges = self
                .clipboard_downloads
                .exchanges
                .lock()
                .expect("clipboard rule exchanges");
            if exchanges.get(&link.device_id).is_some_and(|last| {
                last.0 == circle && last.1 == revision && last.2.elapsed().as_secs() < 60
            }) {
                return;
            }
        }
        let message = WireMessage::ClipboardDownloadPolicyExchange {
            circle_id: circle,
            update,
        };
        if let Some(reply) = Self::replica_exchange(link, self, &message).await {
            self.clipboard_downloads
                .exchanges
                .lock()
                .expect("clipboard rule exchanges")
                .insert(link.device_id, (circle, revision, Instant::now()));
            if let WireMessage::ClipboardDownloadPolicyExchange {
                circle_id,
                update: Some(rule),
            } = reply
            {
                if circle_id == circle {
                    if let Err(error) = self.accept_clipboard_rule(circle, rule) {
                        debug!("clipboard download rule rejected: {error}");
                    }
                }
            }
        }
    }

    /// A policy is checked against the complete copied selection, including every file in a group.
    pub fn can_auto_download_clipboard(&self, record: &PasteRecord) -> bool {
        attachment(record).is_some_and(|(_, bytes)| {
            self.clipboard_download_policy()
                .effective
                .allows_attachment(bytes)
        })
    }

    pub fn clipboard_item_kept_offline(&self, item: Uuid) -> bool {
        self.storage
            .is_clipboard_download_kept(item)
            .unwrap_or(false)
            && self
                .storage
                .get_item(item)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    attachment(&record).is_some_and(|(blob, _)| self.bundle_available(blob))
                })
    }

    pub async fn keep_clipboard_item_offline(
        self: &Arc<Self>,
        item: Uuid,
    ) -> Result<(), EngineError> {
        // Preempt any lower-priority background auto-download so user-requested offline caching starts immediately.
        self.clipboard_downloads
            .preempt
            .send_modify(|v| *v = v.wrapping_add(1));
        let _operation = self.clipboard_downloads.operation.lock().await;
        if !self.storage.is_clipboard_item_visible(item)? {
            return Err(EngineError::State("clipboard item is unavailable".into()));
        }
        let record = self
            .storage
            .get_item(item)?
            .ok_or_else(|| EngineError::State("clipboard item is unavailable".into()))?;
        let (blob, bytes) = attachment(&record).ok_or_else(|| {
            EngineError::State("clipboard item has no downloadable attachment".into())
        })?;
        self.cache_clipboard_attachment(&record, blob, true).await?;
        if !self.storage.finish_clipboard_download(item, true, bytes)? {
            return Err(EngineError::State("clipboard item is unavailable".into()));
        }
        let _ = self
            .events
            .send(EngineEvent::ClipboardDownloadAvailabilityChanged(item));
        Ok(())
    }

    async fn cache_clipboard_attachment(
        self: &Arc<Self>,
        record: &PasteRecord,
        blob: &BlobRef,
        keep: bool,
    ) -> Result<(), EngineError> {
        if self.bundle_available(blob)
            && (!keep
                || self.clipboard_item_kept_offline(record.id)
                || self.storage.has_cached_clipboard_download(record.id)?)
        {
            return Ok(());
        }
        let dir = self.clipboard_cache_root().join(record.id.to_string());
        self.register_staging_root(&dir);
        if record.primary_type == PasteType::File {
            std::fs::create_dir_all(&dir)?;
            let attempt = tempfile::tempdir_in(&dir)?;
            self.stage_file_bundle(record, attempt.path()).await?;
            let _ = attempt.keep();
        } else if !self.blob_store.has_blob(&blob.blob_hash) {
            if blob.total_size_bytes <= self.blob_store.ref_threshold().min(32 * MIB) {
                let bytes = self
                    .pull_remote_blob(
                        record.id,
                        blob.blob_hash,
                        blob.total_size_bytes,
                        Some(record.origin_device_id),
                    )
                    .await?;
                self.blob_store.put_bytes(&bytes)?;
            } else {
                std::fs::create_dir_all(&dir)?;
                let attempt = tempfile::tempdir_in(&dir)?;
                let path = attempt.path().join("image");
                let path = self
                    .pull_remote_blob_to_path(
                        record.id,
                        blob.blob_hash,
                        blob.total_size_bytes,
                        Some(record.origin_device_id),
                        path,
                    )
                    .await?;
                self.storage
                    .remember_components(record.id, &[(blob.blob_hash, path)])?;
                let _ = attempt.keep();
            }
        }
        Ok(())
    }

    pub(super) fn clipboard_cache_root(&self) -> PathBuf {
        self.config
            .read()
            .expect("cfg lock")
            .data_dir
            .join("clipboard-downloads")
    }

    pub(super) fn clean_clipboard_cache(&self) -> Result<(), EngineError> {
        let Ok(_operation) = self.clipboard_downloads.operation.try_lock() else {
            return Ok(());
        };
        let entries = match std::fs::read_dir(self.clipboard_cache_root()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let undo_cutoff = now_unix_ms().saturating_sub(crate::storage::UNDO_GRACE_MS);
        for entry in entries {
            let entry = entry?;
            let Ok(item) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if !self
                .storage
                .is_clipboard_item_retained_or_undoable(item, undo_cutoff)?
            {
                std::fs::remove_dir_all(entry.path())?;
                continue;
            }
            let keep_empty_dir_bundle = self.storage.is_clipboard_download_kept(item)?
                && self
                    .storage
                    .get_item(item)?
                    .and_then(|rec| {
                        rec.representations
                            .first()
                            .and_then(|r| r.blob_ref.as_ref())
                            .map(|b| !b.file_manifest.is_empty() && b.file_manifest.iter().all(|e| e.is_dir))
                    })
                    .unwrap_or(false);
            if keep_empty_dir_bundle {
                continue;
            }
            for attempt in std::fs::read_dir(entry.path())? {
                let attempt = attempt?;
                if attempt.file_type()?.is_dir()
                    && !self
                        .storage
                        .has_clipboard_components_under(item, &attempt.path())?
                {
                    std::fs::remove_dir_all(attempt.path())?;
                }
            }
        }
        Ok(())
    }

    async fn process_clipboard_download(self: &Arc<Self>) -> Result<(), EngineError> {
        let mut preempt = self.clipboard_downloads.preempt.subscribe();
        let mut setting = self.clipboard_downloads.policy_changed.subscribe();
        for _ in 0..8 {
            let _operation = self.clipboard_downloads.operation.lock().await;
            let Some((item, attempts)) = self.storage.next_clipboard_download()? else {
                return Ok(());
            };
            let Some(record) = self.storage.get_item(item)? else {
                continue;
            };
            let Some((blob, bytes)) = attachment(&record) else {
                self.storage.finish_clipboard_download(item, false, 0)?;
                continue;
            };
            if !self.can_auto_download_clipboard(&record)
                || record.origin_device_id == self.device_id()
                || !self.storage.is_clipboard_item_visible(item)?
            {
                self.storage.finish_clipboard_download(item, false, 0)?;
                continue;
            }
            if self.peer_links.read().await.is_empty() && !self.bundle_available(blob) {
                return Ok(());
            }
            // Stop in-flight automatic requests before applying a changed receiving-device policy
            // or yielding to an explicit user `keep_clipboard_item_offline` call.
            let result = tokio::select! {
                biased;
                _ = preempt.changed() => return Ok(()),
                _ = setting.changed() => return Ok(()),
                result = self.cache_clipboard_attachment(&record, blob, false) => result,
            };
            match result {
                Ok(()) => {
                    self.storage.finish_clipboard_download(item, false, bytes)?;
                    let _ = self
                        .events
                        .send(EngineEvent::ClipboardDownloadAvailabilityChanged(item));
                }
                Err(error) => {
                    debug!(%item, "clipboard attachment not yet available: {error}");
                    self.storage.retry_clipboard_download(item, attempts)?;
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    pub(super) fn start_clipboard_download_worker(self: &Arc<Self>) {
        let engine = self.clone();
        let mut stop = self.shutdown_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
            loop {
                tokio::select! {
                    _ = stop.recv() => break,
                    _ = async {
                        tick.tick().await;
                        if let Err(error) = engine.process_clipboard_download().await {
                            warn!("clipboard download worker: {error}");
                        }
                    } => {}
                }
            }
        });
    }
}
