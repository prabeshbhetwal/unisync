use super::*;

fn reserve_incoming_folders(
    snapshot: &mut TransferSnapshot,
    root: &Path,
    created: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let mut reserved = HashMap::new();
    let mut prepared = HashSet::new();
    let mut used: HashSet<_> = snapshot
        .entries
        .iter()
        .filter_map(|entry| Some(entry.relative_path.split('/').next()?.to_lowercase()))
        .collect();
    let mut renamed = Vec::new();
    for entry in &mut snapshot.entries {
        let (first, tail) = entry
            .relative_path
            .split_once('/')
            .map_or((entry.relative_path.as_str(), None), |(first, tail)| {
                (first, Some(tail))
            });
        if tail.is_none() && !entry.is_dir {
            continue;
        }
        let folder = match reserved.entry(first.to_owned()) {
            std::collections::hash_map::Entry::Occupied(cell) => cell.into_mut(),
            std::collections::hash_map::Entry::Vacant(cell) => {
                let mut candidate = first.to_owned();
                loop {
                    let path = checked_destination(root, &candidate);
                    let path = match path {
                        Ok(path) => path,
                        Err(_) if std::fs::symlink_metadata(root.join(&candidate)).is_ok() => {
                            candidate = disambiguate_root_name(first, true, &mut used);
                            continue;
                        }
                        Err(e) => return Err(e),
                    };
                    match std::fs::create_dir(&path) {
                        Ok(()) => {
                            created.push(path);
                            break;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                            candidate = disambiguate_root_name(first, true, &mut used);
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                }
                if candidate != first && renamed.len() < 5 {
                    renamed.push(format!("{first:?} → {candidate:?}"));
                }
                cell.insert(candidate)
            }
        };
        entry.relative_path = match tail {
            Some(tail) => format!("{folder}/{tail}"),
            None => folder.clone(),
        };
        let parent = if entry.is_dir {
            Some(entry.relative_path.as_str())
        } else {
            entry
                .relative_path
                .rsplit_once('/')
                .map(|(parent, _)| parent)
        };
        if let Some(parent) = parent.filter(|parent| prepared.insert((*parent).to_owned())) {
            let directory = checked_destination(root, parent)?;
            let pending: Vec<_> = directory
                .ancestors()
                .take_while(|path| path.starts_with(root) && !path.exists())
                .map(Path::to_path_buf)
                .collect();
            for directory in pending.into_iter().rev() {
                match std::fs::create_dir(&directory) {
                    Ok(()) => created.push(directory),
                    Err(e)
                        if e.kind() == std::io::ErrorKind::AlreadyExists && directory.is_dir() => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
    }
    snapshot.note =
        append_transfer_note(snapshot.note.take(), "Created separate folders", &renamed);
    Ok(())
}

// A restored path is usable only while the selected directory and each existing
// component still resolve inside the original destination.
pub(crate) fn checked_destination(root: &Path, relative: &str) -> Result<PathBuf, String> {
    validate_relative_path(relative)?;
    if root.canonicalize().map_err(|e| e.to_string())? != root {
        return Err("download directory changed".into());
    }
    let mut path = root.to_owned();
    for segment in relative.split('/') {
        if !matches!(
            Path::new(segment).components().next(),
            Some(std::path::Component::Normal(_))
        ) {
            return Err("invalid destination component".into());
        }
        path.push(segment);
        match std::fs::symlink_metadata(&path) {
            Ok(_)
                if !path
                    .canonicalize()
                    .map_err(|e| e.to_string())?
                    .starts_with(root) =>
            {
                return Err("download path left selected directory".into())
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(path)
}

impl TransferRecord {
    fn incoming_expired(&self, now_ms: u64) -> bool {
        if self.tombstone || self.snapshot.direction != TransferDirection::Incoming {
            return false;
        }
        let age = now_ms.saturating_sub(self.snapshot.updated_at_ms);
        match self.snapshot.status {
            TransferStatus::Offered => age >= INCOMING_OFFER_RETENTION_MS,
            TransferStatus::Transferring | TransferStatus::Failed => {
                age >= INCOMING_PART_RETENTION_MS
            }
            _ => false,
        }
    }

    pub(super) fn tombstone_expired(&self, now_ms: u64) -> bool {
        self.tombstone
            && now_ms.saturating_sub(self.snapshot.updated_at_ms) >= INCOMING_TOMBSTONE_RETENTION_MS
    }

    fn effective_offer_started_at_ms(&self) -> u64 {
        if self.offer_started_at_ms != 0 {
            self.offer_started_at_ms
        } else if self.snapshot.updated_at_ms != 0 {
            self.snapshot.updated_at_ms
        } else {
            self.snapshot.created_at_ms
        }
    }

    fn outgoing_offer_expired(&self, now_ms: u64) -> bool {
        !self.tombstone
            && self.snapshot.direction == TransferDirection::Outgoing
            && self.snapshot.status == TransferStatus::Offered
            && !self.sender_accepted
            && now_ms.saturating_sub(self.effective_offer_started_at_ms()) >= OUTGOING_OFFER_TTL_MS
    }

    fn remaining_offer_wait_ms(&self, now_ms: u64) -> u64 {
        if self.sender_accepted {
            return OUTGOING_OFFER_TTL_MS;
        }
        OUTGOING_OFFER_TTL_MS
            .saturating_sub(now_ms.saturating_sub(self.effective_offer_started_at_ms()))
    }

    fn wire_offer_note(&self) -> Option<String> {
        if self.offer_note_recorded {
            self.offer_note.clone()
        } else {
            self.snapshot.note.clone()
        }
    }

    pub(super) fn as_tombstone(
        &self,
        status: TransferStatus,
        error: Option<String>,
        now_ms: u64,
    ) -> TransferRecord {
        TransferRecord {
            snapshot: TransferSnapshot {
                transfer_id: self.snapshot.transfer_id,
                direction: self.snapshot.direction,
                peer_device_id: self.snapshot.peer_device_id,
                peer_device_name: String::new(),
                entries: Vec::new(),
                total_files: 0,
                completed_files: 0,
                total_bytes: 0,
                transferred_bytes: 0,
                bytes_per_sec: 0,
                eta_secs: None,
                current_file: None,
                status,
                note: None,
                save_dir: None,
                saved_paths: Vec::new(),
                error,
                created_at_ms: self.snapshot.created_at_ms,
                updated_at_ms: now_ms,
            },
            scope: self.scope,
            finished_indices: HashSet::new(),
            local_sources: HashMap::new(),
            source_stamps: HashMap::new(),
            completed_file_bytes: 0,
            partial_key: None,
            use_staging_dir: false,
            sender_accepted: false,
            installing: None,
            offer_confirmed: true,
            offer_started_at_ms: self.snapshot.created_at_ms,
            withdrawal: self.withdrawal,
            offer_note: None,
            offer_note_recorded: false,
            source_items: Vec::new(),
            tombstone: true,
        }
    }

    fn staging_dir(&self) -> Option<PathBuf> {
        let root = self.snapshot.save_dir.as_deref()?;
        let key = self.partial_key?;
        let directory = checked_destination(root, &format!(".unisync-staging-{key}")).ok()?;
        if self.use_staging_dir && directory.canonicalize().ok().as_ref() == Some(&directory) {
            Some(directory)
        } else {
            None
        }
    }

    fn needs_outgoing_sources(&self) -> bool {
        !self.tombstone
            && self.snapshot.direction == TransferDirection::Outgoing
            && (!self.snapshot.is_terminal()
                || (self.snapshot.status == TransferStatus::Failed && self.sender_accepted))
    }

    fn part_path(&self, index: u32) -> Option<PathBuf> {
        let entry = self
            .snapshot
            .entries
            .iter()
            .find(|e| !e.is_dir && e.file_index == index)?;
        self.part_for(entry)
    }

    fn part_for(&self, entry: &TransferFileEntry) -> Option<PathBuf> {
        let key = self.partial_key?;
        if self.use_staging_dir {
            return Some(
                self.staging_dir()?
                    .join(format!("part-{}", entry.file_index)),
            );
        }
        let root = self.snapshot.save_dir.as_deref()?;
        let path = checked_destination(root, &entry.relative_path).ok()?;
        Some(path.with_file_name(format!(".unisync-part-{key}-{}.tmp", entry.file_index)))
    }

    pub(super) fn discard_parts(&self) {
        if self.partial_key.is_none() {
            return;
        }
        if self.use_staging_dir {
            if let Some(dir) = self.staging_dir() {
                for entry in self.snapshot.entries.iter().filter(|entry| !entry.is_dir) {
                    let _ = std::fs::remove_file(dir.join(format!("part-{}", entry.file_index)));
                }
                let _ = std::fs::remove_dir(dir);
            }
            return;
        }
        for entry in self
            .snapshot
            .entries
            .iter()
            .filter(|e| !e.is_dir && !self.finished_indices.contains(&e.file_index))
        {
            if let Some(path) = self.part_for(entry) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

impl FileTransferStore {
    pub(crate) fn open(
        dir: PathBuf,
        auto: bool,
        journal: TransferJournal,
    ) -> Result<Self, StorageError> {
        let mut store = Self::new(dir, auto);
        let now = now_unix_ms();
        for mut record in journal.load()? {
            let id = record.snapshot.transfer_id;
            if record.scope.is_none()
                || journal.scope(record.snapshot.peer_device_id) != record.scope
            {
                journal.forget(id)?;
                record.discard_parts();
                continue;
            }
            if record.tombstone {
                if record.tombstone_expired(now) {
                    journal.forget(id)?;
                    continue;
                }
                let state = TransferEntryState::from_record(record);
                store
                    .transfers
                    .get_mut()
                    .expect("transfers")
                    .insert(id, state);
                continue;
            }
            if record.incoming_expired(now) {
                record.discard_parts();
                let tombstone = record.as_tombstone(
                    TransferStatus::Cancelled,
                    Some("offer expired".into()),
                    now,
                );
                journal.save(&tombstone)?;
                let state = TransferEntryState::from_record(tombstone);
                store
                    .transfers
                    .get_mut()
                    .expect("transfers")
                    .insert(id, state);
                continue;
            }
            if record.outgoing_offer_expired(now) {
                record.snapshot.status = TransferStatus::Failed;
                record.snapshot.error = Some("offer expired".into());
                record.withdrawal = Withdrawal::Pending;
                record.snapshot.bytes_per_sec = 0;
                record.snapshot.eta_secs = None;
                record.snapshot.updated_at_ms = now;
                record.sender_accepted = false;
                journal.save(&record)?;
            }
            if record.sender_accepted {
                record.offer_confirmed = true;
            }
            if record.offer_started_at_ms == 0 {
                record.offer_started_at_ms = record.effective_offer_started_at_ms();
            }
            if record.snapshot.is_terminal() && record.snapshot.status != TransferStatus::Failed {
                record.discard_parts();
            }
            record.snapshot.bytes_per_sec = 0;
            record.snapshot.eta_secs = None;
            record.snapshot.transferred_bytes = record.completed_file_bytes;
            if let Some(current) = &record.snapshot.current_file {
                if let Some(entry) = record.snapshot.entries.iter().find(|e| {
                    &e.relative_path == current && !record.finished_indices.contains(&e.file_index)
                }) {
                    if let Some(size) = record
                        .part_for(entry)
                        .and_then(|p| std::fs::symlink_metadata(p).ok())
                        .filter(|m| m.is_file() && m.len() <= entry.size_bytes)
                        .map(|m| m.len())
                    {
                        record.snapshot.transferred_bytes += size;
                    }
                }
            }
            let volume = record.snapshot.save_dir.as_deref().and_then(transfer_volume);
            let mut state = TransferEntryState::from_record(record);
            state.destination_volume = volume;
            state.restart_worker = state.needs_outgoing_sources();
            store
                .transfers
                .get_mut()
                .expect("transfers")
                .insert(id, state);
        }
        store.journal = Some(journal);
        let installing: Vec<_> = store
            .transfers
            .get_mut()
            .expect("transfers")
            .iter()
            .filter_map(|(id, s)| (!s.tombstone && s.installing.is_some()).then_some(*id))
            .collect();
        for id in installing {
            if let Err(e) = store.reconcile_install(id) {
                tracing::warn!("could not reconcile transfer {id}: {e}");
            }
        }
        Ok(store)
    }

    pub(super) fn save(&self, record: &TransferRecord) -> Result<(), StorageError> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(StorageError::Corrupt("transfer store stopped".into()));
        }
        if let Some(journal) = &self.journal {
            if record.scope.is_none()
                || journal.scope(record.snapshot.peer_device_id) != record.scope
            {
                return Err(StorageError::Corrupt(
                    "transfer outside active circle".into(),
                ));
            }
            journal.save(record)?;
        }
        Ok(())
    }

    /// Retry a failed journal write on the five-second sweep and on shutdown.
    pub(crate) fn flush_failed_receipts(&self) {
        let mut map = self.transfers.write().expect("transfers");
        for state in map.values_mut().filter(|s| s.pending_failure_save) {
            if self.save(&state.record).is_ok() {
                state.pending_failure_save = false;
            }
        }
    }

    pub(crate) fn prune_expired_incoming(&self) {
        let now = now_unix_ms();
        let mut discarded = Vec::new();
        self.transfers
            .write()
            .expect("transfers")
            .retain(|id, state| {
                if state.tombstone {
                    if state.tombstone_expired(now)
                        && self
                            .journal
                            .as_ref()
                            .is_none_or(|journal| journal.forget(*id).is_ok())
                    {
                        return false;
                    }
                    return true;
                }
                if !state.incoming_expired(now) || state.receive_lock.try_lock().is_err() {
                    return true;
                }
                let tombstone = state.record.as_tombstone(
                    TransferStatus::Cancelled,
                    Some("offer expired".into()),
                    now,
                );
                if self.save(&tombstone).is_err() {
                    return true;
                }
                discarded.push(state.record.clone());
                state.record = tombstone;
                state.restart_worker = false;
                state.cancel_flag.store(true, Ordering::Release);
                state.cancel_notify.notify_waiters();
                true
            });
        for record in discarded {
            record.discard_parts();
        }
    }

    pub(crate) fn stop(&self) {
        self.flush_failed_receipts();
        let map = self.transfers.write().expect("transfers");
        self.stopped.store(true, Ordering::Release);
        for state in map.values() {
            state.cancel_flag.store(true, Ordering::Release);
            state.cancel_notify.notify_waiters();
        }
    }

    pub(crate) fn remove_unauthorized(&self) {
        let mut to_discard = Vec::new();
        {
            let mut map = self.transfers.write().expect("transfers");
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            map.retain(|id, state| {
                if self.authorized(state) {
                    return true;
                }
                state.cancel_flag.store(true, Ordering::Release);
                state.cancel_notify.notify_waiters();
                to_discard.push(state.record.clone());
                if let Some(journal) = &self.journal {
                    if let Err(e) = journal.forget(*id) {
                        tracing::warn!("forget revoked transfer receipt: {e}");
                    }
                }
                false
            });
        }
        for record in to_discard {
            record.discard_parts();
        }
    }

    pub(crate) fn needs_outgoing_sources(&self, id: Uuid) -> bool {
        self.transfers
            .read()
            .expect("transfers")
            .get(&id)
            .is_some_and(|state| state.needs_outgoing_sources() && self.authorized(state))
    }

    pub(crate) fn has_pending_send_to(&self, peer: DeviceId) -> bool {
        self.transfers.read().expect("transfers").values().any(|state| {
            state.snapshot.peer_device_id == peer && state.needs_outgoing_sources()
        })
    }

    /// Serialize retirement of a frame with registering a transfer of that frame.
    /// Ordinary captures never need the transfer lock.
    pub(crate) fn with_retained_frame<R>(
        &self,
        previous: Option<Uuid>,
        commit: impl FnOnce(Option<Uuid>) -> R,
    ) -> R {
        let Some(id) = previous else {
            return commit(None);
        };
        let transfers = self.transfers.read().expect("transfers");
        let retained = transfers.values().any(|state| {
            state.needs_outgoing_sources() && state.source_items.contains(&id)
        });
        commit(retained.then_some(id))
    }

    /// A second Send on an interrupted single-clip share must not start a
    /// second delivery alongside the worker that reconnect will resume.
    pub(crate) fn pending_clip_transfer(&self, peer: DeviceId, item: Uuid) -> Option<TransferSnapshot> {
        self.transfers.read().expect("transfers").values()
            .filter(|state| state.snapshot.peer_device_id == peer
                && state.source_items == [item] && state.wire_offer_note().is_none()
                && state.needs_outgoing_sources() && self.authorized(state))
            .max_by_key(|state| state.snapshot.created_at_ms)
            .map(|state| state.snapshot.clone())
    }

    /// Only return the direct children of this staging root used by live
    /// or retryable receipts. Transfer source paths are canonical at insert.
    pub(crate) fn retained_stages(&self, root: &Path) -> std::io::Result<HashSet<PathBuf>> {
        let canonical = root.canonicalize()?;
        let transfers = self.transfers.read().expect("transfers");
        Ok(transfers.values()
            .filter(|state| !state.tombstone && state.snapshot.direction == TransferDirection::Outgoing
                && (!state.snapshot.is_terminal() || state.snapshot.status == TransferStatus::Failed))
            .flat_map(|state| state.local_sources.values())
            .filter_map(|source| {
                let child = source.strip_prefix(&canonical).ok()?.components().next()?;
                Some(root.join(child))
            })
            .collect())
    }

    pub(crate) fn recovered_workers(
        &self,
        peer: DeviceId,
    ) -> (Vec<RecoveredTransferWorker>, Vec<TransferSnapshot>) {
        let now = now_unix_ms();
        let mut map = self.transfers.write().expect("transfers");
        let mut workers = Vec::new();
        let mut expired = Vec::new();
        for state in map.values_mut().filter(|s| {
            !s.tombstone && s.snapshot.direction == TransferDirection::Outgoing
                && s.snapshot.peer_device_id == peer && self.authorized(s)
        }) {
            // A failure racing this reconnect must either be claimed below
            // or see a newer epoch. Do both under the same transfer lock.
            if !state.restart_worker {
                if !state.snapshot.is_terminal() {
                    state.peer_ready_epoch = state.peer_ready_epoch.saturating_add(1);
                    state.peer_wake.notify_one();
                }
                continue;
            }
            if state.outgoing_offer_expired(now) {
                let mut next = state.record.clone();
                next.snapshot.status = TransferStatus::Failed;
                next.snapshot.error = Some("offer expired".into());
                next.withdrawal = Withdrawal::Pending;
                next.snapshot.bytes_per_sec = 0;
                next.snapshot.eta_secs = None;
                next.snapshot.updated_at_ms = now;
                next.sender_accepted = false;
                if self.save(&next).is_ok() {
                    state.record = next;
                    state.restart_worker = false;
                    expired.push(state.snapshot.clone());
                }
                continue;
            }
            // Claim a failed stream under the same lock as prepare_retry. A
            // reconnect may be triggered by Retry itself. Leaving it Failed
            // here would let a second worker replace our decision channel.
            if state.snapshot.status == TransferStatus::Failed {
                let mut next = state.record.clone();
                next.snapshot.status = TransferStatus::Transferring;
                next.snapshot.error = None;
                next.snapshot.updated_at_ms = now;
                if self.save(&next).is_err() {
                    continue;
                }
                state.record = next;
                state.pending_failure_save = false;
            }
            state.restart_worker = false;
            let (tx, rx) = oneshot::channel();
            state.response_tx = Some(tx);
            workers.push((
                state.snapshot.clone(),
                state.cancel_flag.clone(),
                state.cancel_notify.clone(),
                rx,
            ));
        }
        (workers, expired)
    }

    pub(crate) fn peer_ready_epoch(&self, id: Uuid) -> u64 {
        self.transfers
            .read()
            .expect("transfers")
            .get(&id)
            .filter(|state| !state.tombstone && self.authorized(state))
            .map_or(0, |state| state.peer_ready_epoch)
    }

    /// A rejected offer can only be retried with fresh consent. An interrupted
    /// stream keeps its existing checkpoint and can resume on reconnection.
    pub(crate) fn finalize_outgoing_failure_or_rearm(
        &self,
        id: Uuid,
        err: &str,
        resume: Option<(u64, &mut FileRetryBudget)>,
    ) -> OutgoingFailureOutcome {
        let mut map = self.transfers.write().expect("transfers lock");
        let Some(entry) = map.get_mut(&id) else {
            return OutgoingFailureOutcome::Done;
        };
        if entry.tombstone || !self.authorized(entry) || entry.snapshot.is_terminal()
            || entry.cancel_flag.load(Ordering::Acquire)
        {
            return OutgoingFailureOutcome::Done;
        }
        if let Some((epoch, budget)) = resume {
            if entry.peer_ready_epoch > epoch && budget.try_rearm_on_reconnect() {
                return OutgoingFailureOutcome::RetryNow;
            }
            entry.restart_worker = true;
        } else {
            entry.restart_worker = false;
            entry.sender_accepted = false;
            entry.withdrawal = Withdrawal::Confirmed;
        }
        entry.snapshot.status = TransferStatus::Failed;
        entry.snapshot.error = Some(err.to_owned());
        entry.snapshot.bytes_per_sec = 0;
        entry.snapshot.eta_secs = None;
        entry.snapshot.updated_at_ms = now_unix_ms();
        // The worker is exiting. A journal error must never leave its old
        // Transferring state visible. Retry persistence in the receipt sweep.
        entry.pending_failure_save = self.save(&entry.record).is_err();
        if entry.pending_failure_save {
            tracing::warn!("will retry saving failed transfer {id}");
        }
        OutgoingFailureOutcome::Updated(Box::new(entry.snapshot.clone()))
    }

    pub(crate) fn peer_wake(&self, id: Uuid) -> Option<Arc<Notify>> {
        self.transfers
            .read()
            .expect("transfers")
            .get(&id)
            .filter(|state| !state.tombstone && self.authorized(state))
            .map(|state| state.peer_wake.clone())
    }

    pub(crate) fn is_authorized_transfer(&self, id: Uuid) -> bool {
        self.transfers
            .read()
            .expect("transfers")
            .get(&id)
            .is_some_and(|state| !state.tombstone && self.authorized(state))
    }

    pub(crate) fn is_offer_confirmed(&self, id: Uuid) -> bool {
        self.transfers
            .read()
            .expect("transfers")
            .get(&id)
            .is_some_and(|state| !state.tombstone && (state.offer_confirmed || state.sender_accepted))
    }

    pub(crate) fn mark_offer_confirmed(&self, id: Uuid) {
        let mut map = self.transfers.write().expect("transfers");
        let Some(state) = map.get_mut(&id) else {
            return;
        };
        if state.tombstone
            || !self.authorized(state)
            || state.offer_confirmed
            || state.snapshot.direction != TransferDirection::Outgoing
        {
            return;
        }
        let mut next = state.record.clone();
        next.offer_confirmed = true;
        if self.save(&next).is_ok() {
            state.record = next;
        }
    }

    pub(crate) fn remaining_offer_wait(&self, id: Uuid) -> std::time::Duration {
        let now = now_unix_ms();
        let ms = self
            .transfers
            .read()
            .expect("transfers")
            .get(&id)
            .filter(|state| !state.tombstone && self.authorized(state))
            .map_or(0, |state| state.remaining_offer_wait_ms(now));
        std::time::Duration::from_millis(ms)
    }

    /// Validates whether an outgoing transfer may safely be re-offered with the same
    /// `transfer_id` to `expected_peer`. Filesystem metadata checks happen outside the store lock.
    pub(crate) fn prepare_reoffer(&self, id: Uuid, expected_peer: DeviceId) -> ReofferPlan {
        let (snapshot, note, sources, stamps) = {
            let map = self.transfers.read().expect("transfers");
            let Some(state) = map.get(&id) else {
                return ReofferPlan::NotNeeded;
            };
            if state.tombstone
                || state.snapshot.direction != TransferDirection::Outgoing
                || state.snapshot.peer_device_id != expected_peer
            {
                return ReofferPlan::NotNeeded;
            }
            if !self.authorized(state) {
                return ReofferPlan::Abort {
                    status: TransferStatus::Cancelled,
                    reason: "transfer peer is no longer authorized".into(),
                };
            }
            if state.cancel_flag.load(Ordering::Acquire)
                || state.snapshot.status != TransferStatus::Offered
                || state.sender_accepted
                || state.offer_confirmed
            {
                return ReofferPlan::NotNeeded;
            }
            if state.outgoing_offer_expired(now_unix_ms()) {
                return ReofferPlan::Abort {
                    status: TransferStatus::Failed,
                    reason: "timed out waiting for recipient to accept".into(),
                };
            }
            (
                state.snapshot.clone(),
                state.wire_offer_note(),
                state.local_sources.clone(),
                state.source_stamps.clone(),
            )
        };
        for (index, path) in &sources {
            let Ok(meta) = std::fs::metadata(path) else {
                return ReofferPlan::Abort {
                    status: TransferStatus::Failed,
                    reason: "source file changed since the offer".into(),
                };
            };
            let Ok(stamp) = SourceStamp::read(&meta) else {
                return ReofferPlan::Abort {
                    status: TransferStatus::Failed,
                    reason: "source file changed since the offer".into(),
                };
            };
            if stamps.get(index) != Some(&stamp) {
                return ReofferPlan::Abort {
                    status: TransferStatus::Failed,
                    reason: "source file changed since the offer".into(),
                };
            }
        }
        ReofferPlan::Send { snapshot: Box::new(snapshot), note }
    }

    /// Checks whether `transfer_id` already exists (live or tombstoned) before processing a
    /// `FileTransferOffer`, preserving peer binding, consent, expiry, and terminal outcomes.
    pub(crate) fn existing_offer_reply(&self, id: Uuid, peer: DeviceId) -> ExistingOfferAction {
        let now = now_unix_ms();
        let mut discarded = None;
        let action = {
            let mut map = self.transfers.write().expect("transfers");
            let Some(state) = map.get_mut(&id) else {
                return ExistingOfferAction::New;
            };
            if !self.authorized(state)
                || state.snapshot.direction != TransferDirection::Incoming
                || state.snapshot.peer_device_id != peer
            {
                return ExistingOfferAction::Ignore;
            }
            if !state.tombstone
                && state.incoming_expired(now)
                && state.receive_lock.try_lock().is_ok()
            {
                let tombstone = state.record.as_tombstone(
                    TransferStatus::Cancelled,
                    Some("offer expired".into()),
                    now,
                );
                if self.save(&tombstone).is_ok() {
                    discarded = Some(state.record.clone());
                    state.record = tombstone;
                    state.restart_worker = false;
                    state.cancel_flag.store(true, Ordering::Release);
                    state.cancel_notify.notify_waiters();
                }
                WireMessage::FileTransferResponse {
                    transfer_id: id,
                    accepted: false,
                    reason: Some("offer expired".into()),
                    resume_offsets: Vec::new(),
                }
            } else if state.snapshot.status == TransferStatus::Offered {
                WireMessage::FileTransferAck {
                    transfer_id: id,
                    file_index: None,
                    ok: true,
                    error: None,
                }
            } else {
                let accepted = state.snapshot.status == TransferStatus::Completed
                    || (matches!(state.snapshot.status, TransferStatus::Transferring | TransferStatus::Failed)
                        && state.snapshot.save_dir.is_some());
                WireMessage::FileTransferResponse {
                    transfer_id: id,
                    accepted,
                    reason: state.snapshot.error.clone(),
                    resume_offsets: Vec::new(),
                }
            }
        };
        if let Some(record) = discarded {
            record.discard_parts();
        }
        ExistingOfferAction::Reply(Box::new(action))
    }

    /// Expires a live incoming transfer (caller holds `receive_lock`) if past its retention window.
    pub(crate) fn expire_if_due(&self, id: Uuid, peer: DeviceId) -> Option<WireMessage> {
        let now = now_unix_ms();
        let mut discarded = None;
        let reply = {
            let mut map = self.transfers.write().expect("transfers");
            let state = map.get_mut(&id)?;
            if state.tombstone
                || !self.authorized(state)
                || state.snapshot.direction != TransferDirection::Incoming
                || state.snapshot.peer_device_id != peer
                || !state.incoming_expired(now)
            {
                return None;
            }
            let tombstone = state.record.as_tombstone(
                TransferStatus::Cancelled,
                Some("offer expired".into()),
                now,
            );
            if self.save(&tombstone).is_ok() {
                discarded = Some(state.record.clone());
                state.record = tombstone;
                state.restart_worker = false;
                state.cancel_flag.store(true, Ordering::Release);
                state.cancel_notify.notify_waiters();
            }
            Some(WireMessage::FileTransferResponse {
                transfer_id: id,
                accepted: false,
                reason: Some("offer expired".into()),
                resume_offsets: Vec::new(),
            })
        };
        if let Some(record) = discarded {
            record.discard_parts();
        }
        reply
    }

    /// A new peer may retry only after explicit confirmation that the ID was never seen.
    /// A cleared or expired receipt always answers with its original terminal decision.
    pub(crate) fn tombstone_query_reply(
        &self,
        id: Uuid,
        peer: DeviceId,
        file_index: Option<u32>,
    ) -> Option<WireMessage> {
        let map = self.transfers.read().expect("transfers");
        let Some(state) = map.get(&id) else {
            return file_index.is_none().then(|| WireMessage::FileTransferAck {
                transfer_id: id,
                file_index: None,
                ok: false,
                error: Some(MISSING_OFFER.into()),
            });
        };
        if !state.tombstone
            || !self.authorized(state)
            || state.snapshot.direction != TransferDirection::Incoming
            || state.snapshot.peer_device_id != peer
        {
            return None;
        }
        if state.snapshot.status == TransferStatus::Completed {
            return Some(match file_index {
                Some(index) => WireMessage::FileTransferCheckpoint {
                    transfer_id: id,
                    file_index: index,
                    offset: 0,
                    completed: true,
                    resume_ready: true,
                },
                None => WireMessage::FileTransferResponse {
                    transfer_id: id,
                    accepted: true,
                    reason: None,
                    resume_offsets: Vec::new(),
                },
            });
        }
        Some(WireMessage::FileTransferResponse {
            transfer_id: id,
            accepted: false,
            reason: state.snapshot.error.clone(),
            resume_offsets: Vec::new(),
        })
    }

    /// Records a bounded cancelled tombstone when a peer cancels an offer that has not arrived yet.
    pub(crate) fn record_early_cancel(&self, id: Uuid, peer: DeviceId, reason: Option<String>) -> bool {
        if self.stopped.load(Ordering::Acquire) {
            return false;
        }
        let scope = match &self.journal {
            Some(journal) => match journal.scope(peer) {
                Some(scope) => Some(scope),
                None => return false,
            },
            None => None,
        };
        let mut map = self.transfers.write().expect("transfers");
        if let Some(state) = map.get(&id) {
            return state.tombstone && state.snapshot.peer_device_id == peer && self.authorized(state);
        }
        let peer_tombstones = map
            .values()
            .filter(|state| state.tombstone && state.snapshot.peer_device_id == peer)
            .take(MAX_EARLY_CANCEL_TOMBSTONES_PER_PEER)
            .count();
        if peer_tombstones >= MAX_EARLY_CANCEL_TOMBSTONES_PER_PEER {
            return false;
        }
        let now = now_unix_ms();
        let record = TransferRecord {
            snapshot: TransferSnapshot {
                transfer_id: id,
                direction: TransferDirection::Incoming,
                peer_device_id: peer,
                peer_device_name: String::new(),
                entries: Vec::new(),
                total_files: 0,
                completed_files: 0,
                total_bytes: 0,
                transferred_bytes: 0,
                bytes_per_sec: 0,
                eta_secs: None,
                current_file: None,
                status: TransferStatus::Cancelled,
                note: None,
                save_dir: None,
                saved_paths: Vec::new(),
                error: reason,
                created_at_ms: now,
                updated_at_ms: now,
            },
            scope,
            finished_indices: HashSet::new(),
            local_sources: HashMap::new(),
            source_stamps: HashMap::new(),
            completed_file_bytes: 0,
            partial_key: None,
            use_staging_dir: false,
            sender_accepted: false,
            installing: None,
            offer_confirmed: true,
            offer_started_at_ms: now,
            withdrawal: Withdrawal::None,
            offer_note: None,
            offer_note_recorded: false,
            source_items: Vec::new(),
            tombstone: true,
        };
        if self.save(&record).is_err() {
            return false;
        }
        map.insert(id, TransferEntryState::from_record(record));
        true
    }

    pub(crate) fn pending_withdrawals(&self, peer: DeviceId) -> Vec<Uuid> {
        let now = now_unix_ms();
        self.transfers.read().expect("transfers").values()
            .filter(|s| s.snapshot.peer_device_id == peer && s.withdrawal == Withdrawal::Pending
                && now.saturating_sub(s.snapshot.updated_at_ms) < INCOMING_TOMBSTONE_RETENTION_MS
                && self.authorized(s))
            .map(|s| s.snapshot.transfer_id)
            .collect()
    }

    pub(crate) fn withdrawal_pending(&self, peer: DeviceId, id: Uuid) -> bool {
        self.transfers.read().expect("transfers").get(&id).is_some_and(|s| {
            s.snapshot.peer_device_id == peer && s.withdrawal == Withdrawal::Pending && self.authorized(s)
        })
    }

    pub(crate) fn confirm_withdrawal(&self, id: Uuid) {
        let mut map = self.transfers.write().expect("transfers");
        if let Some(state) = map.get_mut(&id).filter(|s| s.withdrawal == Withdrawal::Pending) {
            let mut next = state.record.clone();
            next.withdrawal = Withdrawal::Confirmed;
            if self.save(&next).is_ok() {
                state.record = next;
            }
        }
    }

    /// Re-arms a failed outgoing transfer so the user can manually retry and resume from any
    /// partial receiver offsets without starting over from scratch.
    pub(crate) fn prepare_retry(&self, id: Uuid) -> Result<(RecoveredTransferWorker, bool, Option<String>), String> {
        let mut map = self.transfers.write().expect("transfers");
        let state = map.get_mut(&id).ok_or("transfer not found")?;
        if state.tombstone || !self.authorized(state) {
            return Err("transfer peer is no longer authorized".into());
        }
        if state.snapshot.direction != TransferDirection::Outgoing {
            return Err("only outgoing transfers can be retried from the sender".into());
        }
        if state.snapshot.status != TransferStatus::Failed {
            return Err("transfer is not in a failed state".into());
        }
        let now = now_unix_ms();
        let mut next = state.record.clone();
        next.snapshot.status = TransferStatus::Offered;
        next.snapshot.error = None;
        next.snapshot.bytes_per_sec = 0;
        next.snapshot.eta_secs = None;
        next.snapshot.updated_at_ms = now;
        next.offer_started_at_ms = now;
        next.offer_confirmed = next.sender_accepted;
        // After expiry the old ID is permanently cancelled at the receiver.
        // A manual retry must request fresh consent. Accepted streams keep their
        // original ID so a retry can still use the receiver's checkpoint.
        let state = if !next.sender_accepted && next.withdrawal != Withdrawal::None {
            let new_id = Uuid::now_v7();
            next.snapshot.transfer_id = new_id;
            next.snapshot.created_at_ms = now;
            next.withdrawal = Withdrawal::None;
            let mut old = state.record.clone();
            old.snapshot.status = TransferStatus::Cancelled;
            old.snapshot.updated_at_ms = now;
            if let Some(journal) = &self.journal {
                journal.save_retry(&old, &next).map_err(|e| e.to_string())?;
            }
            state.record = old;
            map.entry(new_id).or_insert_with(|| TransferEntryState::from_record(next.clone()))
        } else {
            self.save(&next).map_err(|e| e.to_string())?;
            state
        };
        let offer_confirmed = next.offer_confirmed;
        let offer_note = next.wire_offer_note();
        state.record = next;
        state.pending_failure_save = false;
        state.restart_worker = false;
        state.cancel_flag = Arc::new(AtomicBool::new(false));
        state.cancel_notify = Arc::new(Notify::new());
        let (tx, rx) = oneshot::channel();
        state.response_tx = Some(tx);
        Ok((
            (
                state.snapshot.clone(),
                state.cancel_flag.clone(),
                state.cancel_notify.clone(),
                rx,
            ),
            offer_confirmed,
            offer_note,
        ))
    }

    pub(super) fn authorized(&self, state: &TransferEntryState) -> bool {
        !self.stopped.load(Ordering::Acquire)
            && self.journal.as_ref().is_none_or(|j| {
                state.scope.is_some() && j.scope(state.snapshot.peer_device_id) == state.scope
            })
    }

    pub(crate) fn authorize_source(
        &self,
        id: Uuid,
        index: u32,
        metadata: &std::fs::Metadata,
    ) -> Result<(), String> {
        let stamp = SourceStamp::read(metadata).map_err(|e| e.to_string())?;
        let map = self.transfers.read().expect("transfers");
        let state = map.get(&id).ok_or("missing transfer")?;
        if state.tombstone
            || !self.authorized(state)
            || state.cancel_flag.load(Ordering::Acquire)
            || !state.sender_accepted
        {
            return Err("transfer is no longer authorized".into());
        }
        if state.source_stamps.get(&index) != Some(&stamp) {
            return Err("source file changed since the offer".into());
        }
        Ok(())
    }

    pub(crate) fn decide_incoming(
        &self,
        id: Uuid,
        destination: Option<PathBuf>,
        reason: Option<String>,
    ) -> Result<TransferSnapshot, String> {
        let volume = destination.as_deref().and_then(transfer_volume);
        let mut map = self.transfers.write().expect("transfers");
        let reserved = destination.as_deref().map_or(0, |_| {
            map.values()
                .filter(|state| {
                    state.snapshot.direction == TransferDirection::Incoming
                        && matches!(
                            state.snapshot.status,
                            TransferStatus::Transferring | TransferStatus::Failed
                        )
                        && state.snapshot.save_dir.is_some()
                        && shares_transfer_volume(volume, state.destination_volume)
                })
                .fold(0u64, |reserved, state| {
                    reserved.saturating_add(
                        state.snapshot.total_bytes.saturating_sub(state.snapshot.transferred_bytes),
                    )
                })
        });
        let state = map.get_mut(&id).ok_or("transfer not found")?;
        if state.tombstone
            || state.snapshot.direction != TransferDirection::Incoming
            || state.snapshot.status != TransferStatus::Offered
            || state.cancel_flag.load(Ordering::Acquire)
        {
            return Err("offer already decided".into());
        }
        let now = now_unix_ms();
        if !self.authorized(state) || state.incoming_expired(now) {
            return Err("offer expired or no longer available".into());
        }
        let mut next = state.record.clone();
        next.snapshot.updated_at_ms = now;
        next.snapshot.error = reason;
        let mut created = Vec::new();
        if let Some(dir) = destination {
            if next.snapshot.total_bytes > MAX_TRANSFER_BYTES {
                return Err(TRANSFER_SIZE_LIMIT_MESSAGE.into());
            }
            if next.snapshot.total_bytes != 0 {
                check_transfer_space(&dir, next.snapshot.total_bytes.saturating_add(reserved))?;
            }
            if let Err(error) = reserve_incoming_folders(&mut next.snapshot, &dir, &mut created) {
                remove_empty_folders(created);
                return Err(error);
            }
            if next.snapshot.total_files != 0 {
                let key = Uuid::new_v4();
                let staging = dir.join(format!(".unisync-staging-{key}"));
                if let Err(error) = create_staging_dir(&staging) {
                    remove_empty_folders(created);
                    return Err(format!("could not prepare a transfer folder: {error}"));
                }
                created.push(staging);
                next.partial_key = Some(key);
                next.use_staging_dir = true;
            }
            next.snapshot.save_dir = Some(dir);
            next.snapshot.status = if next.snapshot.total_files == 0 {
                next.snapshot.eta_secs = Some(0);
                TransferStatus::Completed
            } else {
                TransferStatus::Transferring
            };
        } else {
            next.snapshot.status = TransferStatus::Declined;
        }
        if let Err(error) = self.save(&next) {
            remove_empty_folders(created);
            return Err(error.to_string());
        }
        state.record = next;
        state.destination_volume = volume;
        state.cancel_flag.store(
            state.snapshot.status == TransferStatus::Declined,
            Ordering::Release,
        );
        if state.snapshot.status == TransferStatus::Declined {
            state.cancel_notify.notify_waiters();
        }
        Ok(state.snapshot.clone())
    }

    pub(crate) fn partial_path(&self, id: Uuid, index: u32) -> Option<PathBuf> {
        let map = self.transfers.read().expect("transfers");
        let s = map.get(&id)?;
        if !self.authorized(s) {
            return None;
        }
        let path = s.record.part_path(index)?;
        if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.file_type().is_file()) {
            return None;
        }
        Some(path)
    }

    /// Record the verified digest and collision-safe destination before publishing
    /// the file. A crash after the rename can then be distinguished from a lost part.
    pub(crate) fn install_file(
        &self,
        id: Uuid,
        index: u32,
        part: &Path,
        digest: [u8; 32],
    ) -> Result<Option<TransferSnapshot>, String> {
        let mut map = self.transfers.write().expect("transfers");
        let state = map.get_mut(&id).ok_or("missing transfer")?;
        if !self.authorized(state) || state.cancel_flag.load(Ordering::Acquire) {
            return Err("inactive transfer".into());
        }
        let entry = state
            .snapshot
            .entries
            .iter()
            .find(|e| e.file_index == index)
            .ok_or("missing file")?;
        let dir = state
            .snapshot
            .save_dir
            .as_deref()
            .ok_or("offer not accepted")?;
        checked_destination(dir, &entry.relative_path)?;
        let path = resolve_collision_safe_path(dir, &entry.relative_path)?;
        quarantine_part(part)
            .map_err(|e| format!("could not mark the received file as downloaded: {e}"))?;
        let receipt = InstallReceipt {
            index,
            path: path.clone(),
            digest,
        };
        let mut next = state.record.clone();
        next.installing = Some(receipt.clone());
        self.save(&next).map_err(|e| e.to_string())?;
        state.record = next;
        let mut temp = tempfile::TempPath::try_from_path(part).map_err(|e| e.to_string())?;
        temp.disable_cleanup(true);
        temp.persist_noclobber(&path)
            .map_err(|e| e.error.to_string())?;
        self.record_install(state, receipt)?;
        if state.snapshot.is_terminal() || state.last_file_snapshot.elapsed().as_millis() >= 120 {
            state.last_file_snapshot = Instant::now();
            Ok(Some(state.snapshot.clone()))
        } else {
            Ok(None)
        }
    }

    fn record_install(
        &self,
        state: &mut TransferEntryState,
        receipt: InstallReceipt,
    ) -> Result<(), String> {
        let mut next = state.record.clone();
        let size = next
            .snapshot
            .entries
            .iter()
            .find(|e| e.file_index == receipt.index)
            .ok_or("missing file")?
            .size_bytes;
        if next.finished_indices.insert(receipt.index) {
            next.completed_file_bytes += size;
            next.snapshot.saved_paths.push(receipt.path);
        }
        next.snapshot.completed_files = next.finished_indices.len() as u32;
        next.snapshot.transferred_bytes = next.completed_file_bytes;
        next.snapshot.error = None;
        next.snapshot.current_file = None;
        next.snapshot.status = if next.snapshot.completed_files == next.snapshot.total_files {
            next.snapshot.bytes_per_sec = 0;
            next.snapshot.eta_secs = Some(0);
            TransferStatus::Completed
        } else {
            TransferStatus::Transferring
        };
        next.snapshot.updated_at_ms = now_unix_ms();
        next.installing = None;
        self.save(&next).map_err(|e| e.to_string())?;
        if next.snapshot.status == TransferStatus::Completed {
            if let Some(staging) = next.staging_dir() {
                let _ = std::fs::remove_dir(staging);
            }
        }
        state.record = next;
        state.active_file_bytes = 0;
        Ok(())
    }

    pub(crate) fn reconcile_install(&self, id: Uuid) -> Result<(), String> {
        let receipt = {
            let map = self.transfers.read().expect("transfers");
            let state = map.get(&id).ok_or("unknown offer")?;
            if !self.authorized(state) || state.cancel_flag.load(Ordering::Acquire) {
                return Ok(());
            }
            state.installing.clone()
        };
        let Some(receipt) = receipt else {
            return Ok(());
        };
        let part = self
            .partial_path(id, receipt.index)
            .ok_or("missing partial mapping")?;
        let final_file = std::fs::symlink_metadata(&receipt.path)
            .ok()
            .filter(|m| m.is_file());
        let part_file = std::fs::symlink_metadata(&part)
            .ok()
            .filter(|m| m.is_file());

        // On some Unix filesystems persist_noclobber installs by link + unlink.
        // A process death between those operations can leave both names live.
        #[cfg(unix)]
        if let (Some(src), Some(dst)) = (&part_file, &final_file) {
            use std::os::unix::fs::MetadataExt;
            if (src.dev(), src.ino()) == (dst.dev(), dst.ino()) {
                std::fs::remove_file(&part).map_err(|e| e.to_string())?;
            }
        }

        if part_file.is_some() && part.try_exists().map_err(|e| e.to_string())? {
            let (hash, _) =
                crate::blob_store::BlobStore::hash_local_file(&part).map_err(|e| e.to_string())?;
            if hash == receipt.digest {
                // Verified bytes were synced and the intent committed before the
                // process stopped. Finish locally even if the sender remains offline.
                self.install_file(id, receipt.index, &part, hash)?;
            }
        } else if final_file.is_some() {
            let (hash, _) = crate::blob_store::BlobStore::hash_local_file(&receipt.path)
                .map_err(|e| e.to_string())?;
            if hash == receipt.digest {
                let mut map = self.transfers.write().expect("transfers");
                let state = map.get_mut(&id).ok_or("unknown offer")?;
                if self.authorized(state)
                    && !state.cancel_flag.load(Ordering::Acquire)
                    && state.installing.is_some()
                {
                    self.record_install(state, receipt)?;
                }
            }
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn backdate_offer_for_test(&self, id: Uuid, timestamp_ms: u64) {
        let mut map = self.transfers.write().expect("transfers");
        if let Some(state) = map.get_mut(&id) {
            state.record.snapshot.created_at_ms = timestamp_ms;
            state.record.snapshot.updated_at_ms = timestamp_ms;
            state.record.offer_started_at_ms = timestamp_ms;
            let _ = self.save(&state.record);
        }
    }
}

fn remove_empty_folders(created: Vec<PathBuf>) {
    for path in created.into_iter().rev() {
        let _ = std::fs::remove_dir(path);
    }
}

fn create_staging_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // The NUL-terminated path remains live for the Windows API call.
        if unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) } == 0 {
            let error = std::io::Error::last_os_error();
            let _ = std::fs::remove_dir(path);
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn quarantine_part(path: &Path) -> std::io::Result<()> {
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    allow_unsupported_zone_identifier(std::fs::write(stream, b"[ZoneTransfer]\r\nZoneId=3\r\n"))
}

#[cfg(any(windows, test))]
fn allow_unsupported_zone_identifier(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error) if matches!(error.raw_os_error(), Some(1 | 50 | 123)) => {
            // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, or ERROR_INVALID_NAME
            // for the otherwise valid staging path with the stream suffix appended.
            tracing::warn!("The destination volume does not support marking downloaded files");
            Ok(())
        }
        result => result,
    }
}

#[cfg(target_os = "macos")]
fn quarantine_part(path: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let path = CString::new(path.as_os_str().as_bytes())?;
    let value = format!("0081;{:x};UniSync;", now_unix_ms() / 1000);
    // SAFETY: the path and attribute are NUL-terminated and the value is live for its full length.
    let result = unsafe {
        libc::setxattr(
            path.as_ptr(),
            c"com.apple.quarantine".as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn quarantine_part(_: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[test]
fn unsupported_windows_stream_allows_install_but_other_errors_surface() {
    for code in [1, 50, 123] {
        assert!(
            allow_unsupported_zone_identifier(Err(std::io::Error::from_raw_os_error(code))).is_ok()
        );
    }
    assert!(allow_unsupported_zone_identifier(Err(std::io::Error::from_raw_os_error(5))).is_err());
}

pub(crate) enum OutgoingFailureOutcome {
    Done,
    RetryNow,
    Updated(Box<TransferSnapshot>),
}

/// Bounds per-file retry attempts while resetting the consecutive failure budget
/// whenever the receiver confirms monotonically advancing checkpoint progress.
pub(crate) struct FileRetryBudget {
    best_confirmed_offset: u64,
    consecutive_failures: u32,
    total_attempts: u32,
    reconnect_rearms: u32,
}

impl FileRetryBudget {
    pub(crate) const MAX_CONSECUTIVE_FAILURES: u32 = 8;
    // Limit one active worker. A later, genuine peer reconnect can still resume.
    pub(crate) const MAX_WORKER_ATTEMPTS: u32 = 512;
    pub(crate) const MAX_RECONNECT_REARMS: u32 = 4;

    pub(crate) fn new(initial_offset: u64) -> Self {
        Self {
            best_confirmed_offset: initial_offset,
            consecutive_failures: 0,
            total_attempts: 0,
            reconnect_rearms: 0,
        }
    }

    pub(crate) fn needs_checkpoint_query(&self, recovering: bool, start_offset: u64) -> bool {
        recovering || self.total_attempts > 0 || start_offset > 0
    }

    pub(crate) fn start_attempt(&mut self) {
        self.total_attempts = self.total_attempts.saturating_add(1);
    }

    /// Records a receiver-confirmed checkpoint offset. Resets the consecutive
    /// failure and reconnect re-arm budgets only on strict forward progress.
    pub(crate) fn observe_confirmed_checkpoint(&mut self, offset: u64) -> bool {
        if offset > self.best_confirmed_offset {
            self.best_confirmed_offset = offset;
            self.consecutive_failures = 0;
            self.reconnect_rearms = 0;
            true
        } else {
            false
        }
    }

    /// Returns `Some(backoff)` if another retry is allowed, or `None` when the
    /// consecutive no-progress limit or hard total attempt cap is reached.
    pub(crate) fn record_failure(&mut self) -> Option<std::time::Duration> {
        if self.consecutive_failures >= Self::MAX_CONSECUTIVE_FAILURES
            || self.total_attempts >= Self::MAX_WORKER_ATTEMPTS
        {
            return None;
        }
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let delay_ms = (250u64 << self.consecutive_failures.min(5)).min(5_000);
        Some(std::time::Duration::from_millis(delay_ms))
    }

    /// Consumes one bounded re-arm when `resume_peer_transfers` raced with this
    /// worker finishing its last failing attempt.
    pub(crate) fn try_rearm_on_reconnect(&mut self) -> bool {
        if self.reconnect_rearms >= Self::MAX_RECONNECT_REARMS
            || self.total_attempts >= Self::MAX_WORKER_ATTEMPTS
        {
            return false;
        }
        self.reconnect_rearms = self.reconnect_rearms.saturating_add(1);
        self.consecutive_failures = 0;
        true
    }

    #[cfg(test)]
    pub(crate) fn best_confirmed_offset(&self) -> u64 {
        self.best_confirmed_offset
    }

    #[cfg(test)]
    pub(crate) fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    #[cfg(test)]
    pub(crate) fn total_attempts(&self) -> u32 {
        self.total_attempts
    }
}

#[cfg(test)]
mod retry_budget_tests {
    use super::FileRetryBudget;

    #[test]
    fn monotonic_confirmed_progress_resets_consecutive_failures() {
        let mut budget = FileRetryBudget::new(0);
        for step in 1..=15u64 {
            budget.start_attempt();
            if step > 1 {
                assert!(budget.observe_confirmed_checkpoint((step - 1) * 100));
                assert_eq!(budget.consecutive_failures(), 0);
            }
            assert!(budget.record_failure().is_some());
            assert_eq!(budget.consecutive_failures(), 1);
        }
        assert_eq!(budget.best_confirmed_offset(), 1400);
        assert_eq!(budget.total_attempts(), 15);
    }

    #[test]
    fn stalled_or_regressing_checkpoints_remain_bounded() {
        let mut budget = FileRetryBudget::new(500);
        // Initial offset 500 is not forward progress.
        assert!(!budget.observe_confirmed_checkpoint(500));
        assert!(!budget.observe_confirmed_checkpoint(400));

        // 1 initial + 8 retries = 9 attempts before stopping.
        for expected in 1..=8 {
            budget.start_attempt();
            assert!(!budget.observe_confirmed_checkpoint(500));
            assert!(budget.record_failure().is_some());
            assert_eq!(budget.consecutive_failures(), expected);
        }
        // Regressing and returning to 500 must not reset.
        budget.start_attempt();
        assert!(!budget.observe_confirmed_checkpoint(250));
        assert!(!budget.observe_confirmed_checkpoint(500));
        assert!(budget.record_failure().is_none());
    }

    #[test]
    fn total_attempt_cap_bounds_tiny_forward_progress() {
        let mut budget = FileRetryBudget::new(0);
        let mut offset = 0u64;
        loop {
            budget.start_attempt();
            offset += 1;
            budget.observe_confirmed_checkpoint(offset);
            if budget.record_failure().is_none() {
                break;
            }
        }
        assert_eq!(
            budget.total_attempts(),
            FileRetryBudget::MAX_WORKER_ATTEMPTS
        );
    }

    #[test]
    fn reconnect_rearm_is_bounded_and_resets_on_progress() {
        let mut budget = FileRetryBudget::new(0);
        for _ in 0..FileRetryBudget::MAX_RECONNECT_REARMS {
            assert!(budget.try_rearm_on_reconnect());
        }
        assert!(!budget.try_rearm_on_reconnect());
        // Confirmed forward progress restores the reconnect re-arm budget.
        assert!(budget.observe_confirmed_checkpoint(64));
        assert!(budget.try_rearm_on_reconnect());
    }
}
