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
    // An explicit local save can supersede an unreadable future rule without
    // destroying its signed bytes or enabling downloads on the initial read.
    #[serde(default)]
    overrides_invalid: bool,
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

// Manifest metadata is pulled in memory, unlike its streamed files. Bound
// it independently even for manual downloads and unlimited rules.
const MAX_MANIFEST_BYTES: u64 = 8 * MIB;

// Never derive a filename from an arbitrary (possibly remote) MIME suffix.
pub(super) fn image_extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/tiff" => "tiff",
        "image/bmp" => "bmp",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/heic" => "heic",
        "image/heif" => "heif",
        _ => "bin",
    }
}

pub(super) fn spilled_manifest(record: &PasteRecord) -> Result<Option<&BlobRef>, &'static str> {
    let mut reps = record
        .representations
        .iter()
        .filter(|rep| rep.mime_type == super::SPILLED_MANIFEST_MIME);
    let Some(rep) = reps.next() else {
        return Ok(None);
    };
    let blob = rep.blob_ref.as_ref().ok_or("missing spilled manifest")?;
    if reps.next().is_some()
        || record.primary_type != PasteType::File
        || rep.rep_type != PasteType::File
        || rep.size_bytes != blob.total_size_bytes
        || !(1..=MAX_MANIFEST_BYTES).contains(&blob.total_size_bytes)
        || !blob.file_manifest.is_empty()
        || rep.inline_data.is_some()
    {
        return Err("invalid or oversized spilled manifest");
    }
    Ok(Some(blob))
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
    if bytes != blob.total_size_bytes || bytes != rep.size_bytes || bytes != record.total_size_bytes
    {
        return None;
    }
    let manifest = spilled_manifest(record).ok()?;
    if manifest.is_some() && !blob.file_manifest.is_empty() {
        return None;
    }
    Some((
        blob,
        bytes.checked_add(manifest.map_or(0, |m| m.total_size_bytes))?,
    ))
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
        // Never broadcast a malformed rule or let it block a valid replacement.
        match self.saved_shared_rule(circle) {
            Err(StorageError::Cbor(_)) => Ok(None),
            result => result,
        }
    }

    fn saved_shared_rule(
        &self,
        circle: CircleId,
    ) -> Result<Option<SignedClipboardDownloadPolicy>, StorageError> {
        let rule =
            self.read_clipboard_rule::<SignedClipboardDownloadPolicy>(&shared_rule_key(circle))?;
        if rule
            .as_ref()
            .is_some_and(|rule| !rule.policy.is_valid() || rule.signature.len() != 64)
        {
            return Err(StorageError::Cbor("invalid shared clipboard rule".into()));
        }
        Ok(rule)
    }

    fn default_clipboard_rule(&self) -> ClipboardDownloadPolicy {
        ClipboardDownloadPolicy::for_platform(self.config.read().expect("cfg lock").platform)
    }

    fn saved_local_rule(&self) -> Result<DeviceRule, StorageError> {
        let local = self
            .read_clipboard_rule::<DeviceRule>(LOCAL_RULE)?
            .unwrap_or(DeviceRule {
                policy: self.default_clipboard_rule(),
                overrides: None,
                overrides_invalid: false,
            });
        if !local.policy.is_valid() {
            return Err(StorageError::Cbor("invalid local clipboard rule".into()));
        }
        Ok(local)
    }

    fn save_shared_rule(
        &self,
        circle: CircleId,
        rule: &SignedClipboardDownloadPolicy,
    ) -> Result<(), StorageError> {
        // A damaged local override must fail closed until a valid replacement
        // actually arrives. Keep its fallback private if this device leaves.
        let repair = match self.saved_local_rule() {
            Ok(local) if local.overrides_invalid => Some(local.policy),
            Ok(_) => None,
            Err(StorageError::Cbor(_)) => Some(ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::Off,
                limit_bytes: 0,
            }),
            Err(error) => return Err(error),
        };
        self.write_clipboard_rule(&shared_rule_key(circle), rule)?;
        if let Some(policy) = repair {
            self.write_clipboard_rule(
                LOCAL_RULE,
                &DeviceRule {
                    policy,
                    overrides: None,
                    overrides_invalid: false,
                },
            )?;
        }
        Ok(())
    }

    fn clipboard_policy_state(
        &self,
        circle: Option<CircleId>,
    ) -> Result<ClipboardDownloadPolicyState, StorageError> {
        let local = self.saved_local_rule()?;
        let shared = match circle.map(|id| self.saved_shared_rule(id)).transpose() {
            Err(StorageError::Cbor(_)) if local.overrides_invalid => None,
            result => result?.flatten(),
        };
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
        let guard = self.circle.read().expect("circle lock");
        let circle = guard.as_ref().map(CircleManager::circle_id);
        self.read_clipboard_policy(circle).unwrap_or_else(|error| {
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

    // All policy paths acquire membership before the policy mutex. Callers
    // already holding membership must never take another Circle read lock.
    pub(super) fn read_clipboard_policy(
        &self, circle: Option<CircleId>,
    ) -> Result<ClipboardDownloadPolicyState, StorageError> {
        let _lock = self
            .clipboard_downloads
            .policy_lock
            .lock()
            .expect("clipboard rule lock");
        self.clipboard_policy_state(circle)
    }

    pub fn set_clipboard_download_policy(
        &self,
        policy: ClipboardDownloadPolicy,
        apply_to_circle: bool,
    ) -> Result<ClipboardDownloadPolicyState, EngineError> {
        let guard = self.circle.read().expect("circle lock");
        let circle = guard.as_ref().ok_or_else(|| EngineError::State("no active circle".into()))?;
        self.set_clipboard_policy_for_circle(circle.circle_id(), policy, apply_to_circle)
    }

    pub(super) fn set_clipboard_policy_for_circle(
        &self,
        circle: CircleId,
        policy: ClipboardDownloadPolicy,
        apply_to_circle: bool,
    ) -> Result<ClipboardDownloadPolicyState, EngineError> {
        if !policy.is_valid() {
            return Err(EngineError::State(
                "invalid clipboard download limit".into(),
            ));
        }
        let _lock = self.clipboard_downloads.policy_lock.lock().expect("clipboard rule lock");
        let (current, overrides_invalid) = match self.saved_shared_rule(circle) {
            Err(StorageError::Cbor(_)) => (None, true),
            result => (result?, false),
        };
        if apply_to_circle {
            if let Some(current) = current {
                self.clock.observe(current.revision);
            }
            let revision = self.clock.tick();
            let signature = self
                .identity
                .sign(&signed_rule_bytes(circle, revision, policy)?);
            self.save_shared_rule(
                circle,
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
                    overrides_invalid,
                },
            )?;
        }
        self.clipboard_policy_changed();
        Ok(self.clipboard_policy_state(Some(circle))?)
    }

    pub(super) fn clipboard_policy_changed(&self) {
        if let Err(error) = self.storage.requeue_policy_clipboard_downloads() {
            tracing::warn!(%error, "could not reconsider queued clipboard attachments");
        }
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
        let guard = self.circle.read().expect("circle lock");
        let membership = guard.as_ref().ok_or_else(|| EngineError::State("no active circle".into()))?;
        let _lock = self
            .clipboard_downloads
            .policy_lock
            .lock()
            .expect("clipboard rule lock");
        if membership.circle_id() != circle || !rule.policy.is_valid() {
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
            membership.find_member(&rule.revision.node_id)
                .ok_or(NetworkError::UntrustedPeer(rule.revision.node_id))?.clone()
        };
        crate::crypto::verify_ed25519(
            &member.ed25519_pub,
            &signed_rule_bytes(circle, rule.revision, rule.policy)?,
            &rule.signature,
        )?;
        self.save_shared_rule(circle, &rule)?;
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

    /// Use the platform's file offer for images too large to safely decode
    /// into one or more native bitmap formats. The stored/wire record stays
    /// an image. Derive a safe filename locally, ignoring untrusted paths.
    pub fn large_image_file(record: &PasteRecord) -> Option<PasteRecord> {
        if record.primary_type != PasteType::Image {
            return None;
        }
        let image = record
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::Image)?;
        let blob = image.blob_ref.as_ref()?;
        if blob.total_size_bytes <= DEFAULT_LOCAL_REF_THRESHOLD_BYTES {
            return None;
        }
        let ext = image_extension(&image.mime_type);
        let mut file = record.clone();
        file.primary_type = PasteType::File;
        let mut rep = image.clone();
        rep.rep_type = PasteType::File;
        rep.inline_data = None;
        if let Some(blob) = &mut rep.blob_ref {
            blob.file_manifest.clear();
            blob.file_name = Some(format!("image-{}.{ext}", record.id));
        }
        file.representations = vec![rep];
        Some(file)
    }

    /// A policy is checked against the complete copied selection, including every file in a group.
    pub fn can_auto_download_clipboard(&self, record: &PasteRecord) -> bool {
        attachment(record).is_some_and(|(_, bytes)| {
            let budget = self.config.read().expect("cfg lock").max_storage_bytes;
            bytes <= budget
                && self
                    .clipboard_download_policy()
                    .effective
                    .allows_attachment(bytes)
        })
    }

    /// Resolve a previously announced image only if this exact revision is still
    /// visible, allowed and cached. A background download alone is not a live copy.
    pub fn downloaded_clipboard_image(
        &self,
        item: Uuid,
        revision: HlcTimestamp,
    ) -> Option<PasteRecord> {
        let (mut record, space) = self
            .storage
            .get_visible_item_with_space(item, now_unix_ms())
            .ok()??;
        if record.updated_hlc != revision {
            let (current, current_space, live_hlc) = self.storage
                .get_visible_live_item(item, now_unix_ms()).ok()??;
            if current_space != space || live_hlc != revision
                || !self.events.matches_live_image(&current, revision)
            {
                return None;
            }
            record = current;
            record.updated_hlc = revision;
        }
        if record.primary_type != PasteType::Image
            || !crate::spaces::can_sync_space_to_peer(space, self.local_allowed_spaces())
            || !self.can_auto_download_clipboard(&record)
            || !self.bundle_available(attachment(&record)?.0)
        {
            return None;
        }
        Some(record)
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
        let _blob_write = self.blob_lifecycle.read().await;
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
            let dir_for_fs = dir.clone();
            let attempt = tokio::task::spawn_blocking(move || -> std::io::Result<tempfile::TempDir> {
                std::fs::create_dir_all(&dir_for_fs)?;
                tempfile::tempdir_in(&dir_for_fs)
            })
            .await
            .map_err(|e| EngineError::State(e.to_string()))??;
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
                let store = self.blob_store.clone();
                tokio::task::spawn_blocking(move || store.put_bytes(&bytes))
                    .await
                    .map_err(|e| EngineError::State(e.to_string()))??;
            } else {
                let dir_for_fs = dir.clone();
                let attempt = tokio::task::spawn_blocking(move || -> std::io::Result<tempfile::TempDir> {
                    std::fs::create_dir_all(&dir_for_fs)?;
                    tempfile::tempdir_in(&dir_for_fs)
                })
                .await
                .map_err(|e| EngineError::State(e.to_string()))??;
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
            if self.storage.detach_evicted_cache(item, &entry.path())?
                || !self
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
                            .map(|b| {
                                !b.file_manifest.is_empty()
                                    && b.file_manifest.iter().all(|e| e.is_dir)
                            })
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
            let budget = self.config.read().expect("cfg lock").max_storage_bytes;
            if record.origin_device_id == self.device_id()
                || !self.storage.is_clipboard_item_visible(item)?
            {
                self.storage.finish_clipboard_download(item, false, 0)?;
                continue;
            }
            if !self.can_auto_download_clipboard(&record) || !self.storage.fits_download_budget(bytes, budget)? {
                self.storage.defer_clipboard_download_for_policy(item)?;
                if setting.has_changed().unwrap_or(false) {
                    self.storage.requeue_policy_clipboard_downloads()?;
                    return Ok(());
                }
                continue;
            }
            if self.peer_links.read().await.is_empty() && !self.bundle_available(blob) {
                return Ok(());
            }
            // Stop in-flight automatic requests before applying a changed receiving-device policy
            // or yielding to an explicit user `keep_clipboard_item_offline` call.
            let _blob_write = self.blob_lifecycle.read().await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn live_image_metadata_keeps_copy_order_and_rejects_later_changes() {
        let dir = tempfile::tempdir().unwrap();
        let engine = UniSyncEngine::start(super::super::transfer_recovery_tests::config(dir.path(), "image"))
            .await.unwrap();
        engine.set_clipboard_download_policy(ClipboardDownloadPolicy::UNLIMITED, false).unwrap();
        let image = engine.capture_local_image(
            b"synthetic image".to_vec(), "image/png".into(), None, None, None, &ClipboardProbe::default(),
        ).await.unwrap().unwrap();
        engine.set_pinned(image.id, true).await.unwrap();
        let stored = engine.storage.get_item(image.id).unwrap().unwrap();
        assert!(stored.updated_hlc > image.updated_hlc);
        engine.events.send_live_paste(stored.clone(), image.updated_hlc);
        let ready = engine.downloaded_clipboard_image(image.id, image.updated_hlc).unwrap();
        assert!(ready.is_pinned);
        assert_eq!(ready.updated_hlc, image.updated_hlc);
        engine.set_pinned(image.id, false).await.unwrap();
        assert!(engine.downloaded_clipboard_image(image.id, image.updated_hlc).is_none());
        engine.shutdown();
    }

    #[tokio::test]
    async fn peer_mutation_and_legacy_download_row_preserve_a_local_image_blob() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = super::super::transfer_recovery_tests::config(dir.path(), "owned-image");
        config.enable_clipboard_download_worker = false;
        let engine = UniSyncEngine::start(config).await.unwrap();
        let payload = b"synthetic image bytes";
        let image = engine.capture_local_image(
            payload.to_vec(), "image/png".into(), None, None, None, &ClipboardProbe::default(),
        ).await.unwrap().unwrap();
        let circle = engine.circle_id_and_epoch().unwrap().0;
        let peer = DeviceId([29; 16]);
        let local = engine.device_id();
        let mut replica = engine.storage.replica_for_delivery(circle, image.id).unwrap().unwrap();
        replica.mutations.push(unisync_protocol::PasteMutation::SetOcrText {
            item_id: image.id,
            ocr_text: "peer annotation".into(),
            hlc: unisync_protocol::HlcTimestamp::new(image.updated_hlc.physical_ms + 1, 0, peer),
        });
        engine.storage.accept_replica_with_bridge(&replica, Some(peer), false, Some(local)).unwrap();
        assert!(engine.storage.next_clipboard_download().unwrap().is_none());

        // This is the queue row an older build could leave on a local clip.
        engine.storage.with_conn(|conn| {
            conn.execute(
                "INSERT INTO clipboard_downloads (item_id, next_attempt_ms) VALUES (?1, 1)",
                [image.id.to_string()],
            )?;
            Ok(())
        }).unwrap();
        engine.process_clipboard_download().await.unwrap();
        assert!(engine.storage.next_clipboard_download().unwrap().is_none());

        let (blob, _) = attachment(&image).unwrap();
        let hash = hex::encode(blob.blob_hash);
        let cache_file = dir.path().join("blobs").join(&hash[..2]).join(format!("{hash}.enc"));
        std::fs::OpenOptions::new().write(true).open(cache_file).unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))
            .unwrap();
        engine.run_gc().unwrap();
        assert_eq!(engine.blob_store.get_bytes(&blob.blob_hash).unwrap(), payload);
        engine.shutdown();
    }

    #[tokio::test]
    async fn corrupt_clipboard_rules_fail_closed_but_allow_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let engine = UniSyncEngine::start(super::super::transfer_recovery_tests::config(
            dir.path(),
            "rules",
        ))
        .await
        .unwrap();
        let circle = engine.circle_id_and_epoch().unwrap().0;
        let key = shared_rule_key(circle);
        let unlimited = ClipboardDownloadPolicy::UNLIMITED;
        let off = ClipboardDownloadMode::Off;
        assert!(engine
            .set_clipboard_download_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::SizeLimit,
                    limit_bytes: 1 << 53
                },
                true
            )
            .is_err());
        engine
            .set_clipboard_download_policy(unlimited, true)
            .unwrap();
        let signed = engine.shared_clipboard_rule(circle).unwrap().unwrap();
        let mut invalid = signed.clone();
        invalid.policy.limit_bytes = 0;
        engine.write_clipboard_rule(&key, &invalid).unwrap();
        assert_eq!(engine.clipboard_download_policy().effective.mode, off);
        assert!(engine.shared_clipboard_rule(circle).unwrap().is_none());
        engine.accept_clipboard_rule(circle, signed).unwrap();
        assert_eq!(engine.clipboard_download_policy().effective, unlimited);

        let future = r#"{"policy":{"mode":"future","limit_bytes":0}}"#;
        engine.storage.write_config(LOCAL_RULE, future).unwrap();
        assert_eq!(engine.clipboard_download_policy().effective.mode, off);
        engine
            .set_clipboard_download_policy(unlimited, false)
            .unwrap();
        engine.storage.write_config(&key, future).unwrap();
        assert_eq!(engine.clipboard_download_policy().effective.mode, off);
        assert_eq!(
            engine
                .set_clipboard_download_policy(unlimited, false)
                .unwrap()
                .effective,
            unlimited
        );
        engine.storage.write_config(LOCAL_RULE, future).unwrap();
        assert_eq!(engine.clipboard_download_policy().effective.mode, off);
        let state = engine
            .set_clipboard_download_policy(unlimited, true)
            .unwrap();
        assert!(state.uses_shared);
        assert_eq!(state.local.mode, off);
        assert_eq!(state.effective, unlimited);
        engine.shutdown();
    }
}
