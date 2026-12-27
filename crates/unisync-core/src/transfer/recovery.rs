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
        if self.snapshot.direction != TransferDirection::Incoming {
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
        self.snapshot.direction == TransferDirection::Outgoing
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
        for mut record in journal.load()? {
            let id = record.snapshot.transfer_id;
            if record.incoming_expired(now_unix_ms())
                || record.scope.is_none()
                || journal.scope(record.snapshot.peer_device_id) != record.scope
            {
                journal.forget(id)?;
                record.discard_parts();
                continue;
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
            .filter_map(|(id, s)| s.installing.is_some().then_some(*id))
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

    pub(crate) fn prune_expired_incoming(&self) {
        let now = now_unix_ms();
        let mut discarded = Vec::new();
        self.transfers
            .write()
            .expect("transfers")
            .retain(|id, state| {
                if !state.incoming_expired(now) || state.receive_lock.try_lock().is_err() {
                    return true;
                }
                if self
                    .journal
                    .as_ref()
                    .is_some_and(|journal| journal.forget(*id).is_err())
                {
                    return true;
                }
                discarded.push(state.record.clone());
                false
            });
        for record in discarded {
            record.discard_parts();
        }
    }

    pub(crate) fn stop(&self) {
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

    pub(crate) fn recovered_workers(&self, peer: DeviceId) -> Vec<RecoveredTransferWorker> {
        let mut map = self.transfers.write().expect("transfers");
        map.values_mut()
            .filter(|s| s.restart_worker && s.snapshot.peer_device_id == peer && self.authorized(s))
            .map(|state| {
                state.restart_worker = false;
                let (tx, rx) = oneshot::channel();
                state.response_tx = Some(tx);
                (
                    state.snapshot.clone(),
                    state.cancel_flag.clone(),
                    state.cancel_notify.clone(),
                    rx,
                )
            })
            .collect()
    }

    /// Re-arms a failed outgoing transfer so the user can manually retry and resume from any
    /// partial receiver offsets without starting over from scratch.
    pub(crate) fn prepare_retry(&self, id: Uuid) -> Result<RecoveredTransferWorker, String> {
        let mut map = self.transfers.write().expect("transfers");
        let state = map.get_mut(&id).ok_or("transfer not found")?;
        if !self.authorized(state) {
            return Err("transfer peer is no longer authorized".into());
        }
        if state.snapshot.direction != TransferDirection::Outgoing {
            return Err("only outgoing transfers can be retried from the sender".into());
        }
        if state.snapshot.status != TransferStatus::Failed {
            return Err("transfer is not in a failed state".into());
        }
        let mut next = state.record.clone();
        next.snapshot.status = TransferStatus::Offered;
        next.snapshot.error = None;
        next.snapshot.bytes_per_sec = 0;
        next.snapshot.eta_secs = None;
        next.snapshot.updated_at_ms = now_unix_ms();
        self.save(&next).map_err(|e| e.to_string())?;
        state.record = next;
        state.restart_worker = false;
        state.cancel_flag = Arc::new(AtomicBool::new(false));
        state.cancel_notify = Arc::new(Notify::new());
        let (tx, rx) = oneshot::channel();
        state.response_tx = Some(tx);
        Ok((
            state.snapshot.clone(),
            state.cancel_flag.clone(),
            state.cancel_notify.clone(),
            rx,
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
        if !self.authorized(state)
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
        if state.snapshot.direction != TransferDirection::Incoming
            || state.snapshot.status != TransferStatus::Offered
            || state.cancel_flag.load(Ordering::Acquire)
        {
            return Err("offer already decided".into());
        }
        let mut next = state.record.clone();
        next.snapshot.updated_at_ms = now_unix_ms();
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
