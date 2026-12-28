//! Files received from teammates: size limits, sealed storage and cleanup.
//!
//! A received file is kept as a sealed blob in `<data_dir>/team-blobs`. It is
//! written in readable form when somebody asks for a copy, and removed as soon
//! as no visible Team Inbox item needs it. Readable copies that an earlier
//! release made in `<data_dir>/team-inbox` stay where they are.
use super::*;

/// Room for text recognized in images and for formatting. Earlier releases do
/// not always count them.
const TEAM_SIZE_ALLOWANCE: u64 = 1024 * 1024;
/// Receiving must never take the last space the system needs.
const FREE_SPACE_RESERVE: u64 = 512 * 1024 * 1024;

pub(super) fn total_size(sizes: impl IntoIterator<Item = u64>) -> u64 {
    sizes.into_iter().fold(0, u64::saturating_add)
}

/// The bytes a payload brings along, counted from its actual content.
pub(super) fn payload_bytes(payload: &TeamItemPayload) -> u64 {
    let inline = payload.representations.iter()
        .filter_map(|r| r.inline_data.as_ref())
        .map(|b| b.len() as u64);
    let files = expected_blobs_for_payload(payload.item_index, payload)
        .into_iter()
        .map(|(_, (_, size, _))| size);
    // A large text travels as a file next to a short inline preview.
    total_size(files).max(total_size(inline))
}

/// Whether the accepted payloads are no larger than what was offered. This looks
/// at what actually arrives. How much may arrive depends on the free space.
pub(super) fn matches_offered_size(items: &[(u64, u64)]) -> bool {
    items.iter().all(|(actual, offered)| *actual <= offered.saturating_add(TEAM_SIZE_ALLOWANCE))
        && total_size(items.iter().map(|(actual, _)| *actual))
            <= total_size(items.iter().map(|(_, offered)| *offered)).saturating_add(TEAM_SIZE_ALLOWANCE)
}

/// Whether the inline content is what the offer and the receipt name. Text that
/// is partly stored as a file is checked by [`stored_content_matches`] once
/// everything has arrived.
pub(super) fn inline_content_matches(payload: &TeamItemPayload) -> bool {
    let reps = &payload.representations;
    if reps.is_empty()
        || reps.iter().any(|r| match (&r.inline_data, &r.blob_ref) {
            (Some(bytes), None) => bytes.len() as u64 != r.size_bytes,
            (None, None) => true,
            _ => false,
        })
    {
        return false;
    }
    if matches!(payload.primary_type, PasteType::Image | PasteType::File)
        || reps.iter().any(|r| r.blob_ref.is_some())
    {
        return true;
    }
    let inline = |wanted: &[PasteType]| reps.iter()
        .find(|r| wanted.contains(&r.rep_type))
        .and_then(|r| r.inline_data.as_deref());
    let Some(plain) = inline(&[PasteType::Text, PasteType::Url, PasteType::Color]) else {
        return false;
    };
    let rich = [PasteType::Html, PasteType::Rtf].into_iter()
        .filter_map(|kind| Some((kind, inline(&[kind])?)));
    if crate::storage::text_content_hash(plain, rich) == payload.content_hash {
        return true;
    }
    // A verification code is identified without its spaces and dashes.
    plain.len() <= 64
        && std::str::from_utf8(plain).is_ok_and(|code| {
            *blake3::hash(crate::otp::normalize_otp_code(code).as_bytes()).as_bytes()
                == payload.content_hash
        })
}

fn is_text(kind: PasteType) -> bool {
    !matches!(kind, PasteType::Image | PasteType::File)
}

fn has_stored_text(payload: &TeamItemPayload) -> bool {
    payload.representations.iter().any(|r| is_text(r.rep_type) && r.blob_ref.is_some())
}

/// Checks a clip whose text or formatting arrived partly as a file against the
/// hash that the receipt names. It covers all parts together.
pub(super) fn stored_content_matches(
    payload: &TeamItemPayload,
    store: &BlobStore,
) -> Result<bool, EngineError> {
    if !is_text(payload.primary_type) || !has_stored_text(payload) {
        return Ok(true);
    }
    let find = |wanted: &[PasteType]| payload.representations.iter().find(|r| wanted.contains(&r.rep_type));
    let feed = |hash: &mut blake3::Hasher, rep: &PasteRepresentation| -> Result<(), EngineError> {
        match (&rep.blob_ref, &rep.inline_data) {
            (Some(blob), _) => read_stored(store, blob, |bytes| {
                hash.update(bytes);
                true
            }),
            (None, inline) => {
                hash.update(inline.as_deref().unwrap_or_default());
                Ok(())
            }
        }
    };
    let size = |rep: &PasteRepresentation| match (&rep.blob_ref, &rep.inline_data) {
        (Some(blob), _) => blob.total_size_bytes,
        (None, inline) => inline.as_ref().map_or(0, |b| b.len() as u64),
    };
    let Some(plain) = find(&[PasteType::Text, PasteType::Url, PasteType::Color]) else {
        return Ok(false);
    };
    let rich: Vec<_> = [PasteType::Html, PasteType::Rtf].into_iter()
        .filter_map(|kind| Some((kind, find(&[kind])?)))
        .collect();
    let mut hash = blake3::Hasher::new();
    // The same layout as `storage::text_content_hash`, without holding the text.
    if rich.is_empty() {
        feed(&mut hash, plain)?;
    } else {
        hash.update(b"unisync-rich-text-v1");
        hash.update(&size(plain).to_be_bytes());
        feed(&mut hash, plain)?;
        for (kind, rep) in rich {
            hash.update(&[kind.as_u8()]);
            hash.update(&size(rep).to_be_bytes());
            feed(&mut hash, rep)?;
        }
    }
    Ok(*hash.finalize().as_bytes() == payload.content_hash)
}

/// Passes a stored text on in parts until `part` returns `false`.
fn read_stored(
    store: &BlobStore,
    blob: &BlobRef,
    mut part: impl FnMut(&[u8]) -> bool,
) -> Result<(), EngineError> {
    let mut offset = 0;
    while offset < blob.total_size_bytes {
        let (bytes, _, _) = store.read_chunk(&blob.blob_hash, None, offset, STREAM_CHUNK_SIZE as u32)?;
        if bytes.is_empty() {
            return Err(EngineError::State("A stored Team text is incomplete".into()));
        }
        offset += bytes.len() as u64;
        if !part(&bytes) {
            break;
        }
    }
    Ok(())
}

/// Space set aside for a file that is arriving. Several transfers must not
/// count on the same free space.
pub(super) struct ReservedSpace(Arc<Mutex<u64>>, u64);

impl Drop for ReservedSpace {
    fn drop(&mut self) {
        *self.0.lock().expect("reserved space lock") -= self.1;
    }
}

pub(super) fn reserve_space(
    free: impl FnOnce() -> Option<u64>,
    reserved: &Arc<Mutex<u64>>,
    bytes: u64,
) -> Option<ReservedSpace> {
    let mut total = reserved.lock().expect("reserved space lock");
    let wanted = total.checked_add(bytes)?;
    // Measured under the lock. A transfer that ends has then either written its
    // file already or still counts as reserved.
    if free().is_some_and(|free| free < wanted.saturating_add(FREE_SPACE_RESERVE)) {
        return None;
    }
    *total = wanted;
    Some(ReservedSpace(reserved.clone(), bytes))
}

pub(super) fn has_room_for(dir: &Path, bytes: u64) -> bool {
    free_space(dir).is_none_or(|free| free >= bytes.saturating_add(FREE_SPACE_RESERVE))
}

/// `None` when the system does not say.
#[cfg(windows)]
pub(super) fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `path` is NUL-terminated and `free` outlives the call. The other
    // two results are optional.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

/// `None` when the system does not say.
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // The field widths differ between platforms.
pub(super) fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is NUL-terminated, and `info` is read only after success.
    let info = unsafe {
        if libc::statvfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return None;
        }
        info.assume_init()
    };
    Some((info.f_bavail as u64).saturating_mul(info.f_frsize as u64))
}

/// Removes partial files of interrupted transfers before the engine starts.
pub(super) fn remove_partial_files(data_dir: &Path) {
    for path in blob_files(&data_dir.join("team-blobs")) {
        if path.extension().is_none_or(|ext| ext != "enc") {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn blob_files(root: &Path) -> Vec<PathBuf> {
    let entries = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    entries(root).filter(|p| p.is_dir()).flat_map(|p| entries(&p).collect::<Vec<_>>()).collect()
}

impl UniSyncEngine {
    /// Asks the next periodic pass to remove files that nothing needs anymore.
    pub(super) fn request_team_file_cleanup(&self) {
        self.team_runtime.files_changed.store(true, Ordering::Release);
    }

    /// Checks texts that arrived as files before a delivery is published. The
    /// error is the reason to refuse it, or `None` when the engine is closing.
    pub(super) async fn check_stored_texts(
        &self,
        payloads: &HashMap<u32, TeamItemPayload>,
    ) -> Result<(), Option<&'static str>> {
        let store = self.team_runtime.team_blob_store.clone();
        let texts: Vec<_> = payloads.values().filter(|p| has_stored_text(p)).cloned().collect();
        let check = move || -> Result<bool, EngineError> {
            for payload in &texts {
                if !stored_content_matches(payload, &store)? {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        match tokio::task::spawn_blocking(check).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(Some("Team content does not match its receipt")),
            Ok(Err(err)) => {
                warn!("Could not check received Team items: {err}");
                Err(Some("Could not read Team items"))
            }
            Err(_) => Err(None),
        }
    }

    /// Ends a delivery that cannot be published and tells the sender.
    pub(super) async fn refuse_incoming(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        reason: &str,
    ) {
        let _ = self.transition_team_dispatch(dispatch_id, TeamDispatchStatus::Failed, Some(reason));
        self.request_team_file_cleanup();
        let Ok(Some(row)) = self.load_team_dispatch(dispatch_id) else { return };
        let nack = TeamWireMessage::TeamDispatchCompleteAck {
            dispatch_id,
            verified_items: Vec::new(),
            aggregate_blake3: [0u8; 32],
            ok: false,
            error: Some(reason.into()),
        };
        let _ = self.send_team_message_to_peer(row.sender_device_id, row.team_circle_id, &nack).await;
    }

    /// Lets go of deliveries that ended without arriving completely, together
    /// with the files they had received. A stream that is still open gets the
    /// exact reason for a short while.
    pub(super) fn release_finished_incoming(&self, now: u64) {
        const GRACE_MS: u64 = 60_000;
        let mut collectors = self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock");
        let before = collectors.len();
        collectors.retain(|id, col| {
            col.expires_at_ms.is_some_and(|exp| now < exp.saturating_add(GRACE_MS)) || !self.dispatch_finished(*id)
        });
        let released = collectors.len() < before;
        drop(collectors);
        if released {
            self.request_team_file_cleanup();
        }
    }

    pub(super) fn clean_up_team_files(&self) {
        // Receiving holds the other side of this lock from the moment a file is
        // stored until an inbox item refers to it.
        let Ok(_files) = self.team_runtime.files_in_use.try_write() else { return };
        if !self.team_runtime.files_changed.swap(false, Ordering::AcqRel) {
            return;
        }
        let mut needed = match self.storage.referenced_team_files(now_unix_ms()) {
            Ok(needed) => needed,
            Err(err) => {
                warn!("Could not check which Team files are needed: {err}");
                self.request_team_file_cleanup();
                return;
            }
        };
        for col in self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock").values() {
            needed.extend(col.expected_blobs.values().map(|(hash, _, _)| *hash));
        }
        for path in blob_files(&self.team_runtime.data_dir.join("team-blobs")) {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            let Some(hash) = hex::decode(stem).ok().and_then(|h| <[u8; 32]>::try_from(h).ok()) else {
                continue;
            };
            if path.extension().is_some_and(|ext| ext == "enc") && !needed.contains(&hash) {
                if let Err(err) = self.team_runtime.team_blob_store.delete_blob(&hash) {
                    warn!("Could not remove an unused Team file: {err}");
                    self.request_team_file_cleanup();
                }
            }
        }
    }

    /// Writes readable copies of an item's files into `dest`, which the user
    /// chose, and returns their paths. An existing file is never replaced.
    pub fn save_team_item_files(
        &self,
        team_item_id: Uuid,
        dest: &Path,
    ) -> Result<Vec<PathBuf>, EngineError> {
        let item = self.load_team_inbox_item(team_item_id)?
            .filter(|i| !i.is_dismissed && i.expires_at_ms.is_none_or(|exp| exp > now_unix_ms()))
            .ok_or_else(|| EngineError::State("Team item no longer available".into()))?;
        let mut saved = Vec::new();
        for (_, (hash, size, name)) in expected_blobs_for_payload(0, &item.payload) {
            let Some(name) = name else { continue };
            validate_relative_path(&name).map_err(EngineError::State)?;
            let path = join_relative_path(dest, &name);
            let staged = path.with_file_name(format!(".{}.unisync_part", Uuid::new_v4()));
            let staged = self.team_runtime.team_blob_store.materialize_sized(&hash, size, &staged)?;
            saved.push(publish_as_new(tempfile::TempPath::try_from_path(staged)?, &path)?);
        }
        Ok(saved)
    }

    /// Keeps the Personal clean-up from removing a file that no clip refers to
    /// yet. A clean-up that is already running is given time to end.
    pub(in crate::engine) fn keep_personal_files(&self) -> Result<tokio::sync::RwLockReadGuard<'_, ()>, EngineError> {
        for _ in 0..200 {
            if let Ok(guard) = self.blob_lifecycle.try_read() {
                return Ok(guard);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Err(EngineError::State("Clean-up is running. Try again in a moment.".into()))
    }

    /// Copies an item's file into the Personal store without holding it in memory.
    pub(super) fn copy_team_blob_to_personal(&self, hash: &[u8; 32], size: u64) -> Result<(), EngineError> {
        if self.blob_store.has_blob(hash) {
            return Ok(());
        }
        let source = &self.team_runtime.team_blob_store;
        let mut copy = self.blob_store.sealed_writer(*hash, size)?;
        let mut offset = 0;
        while offset < size {
            let (bytes, _, _) = source.read_chunk(hash, None, offset, STREAM_CHUNK_SIZE as u32)?;
            if bytes.is_empty() {
                return Err(EngineError::State("A file of this item is incomplete".into()));
            }
            copy.push(&bytes)?;
            offset += bytes.len() as u64;
        }
        copy.finish()?;
        Ok(())
    }
}

/// Moves a finished file to `path`, or to the next free name beside it. Another
/// program can take a name at any time, so the move itself must not replace.
pub(super) fn publish_as_new(mut staged: tempfile::TempPath, path: &Path) -> std::io::Result<PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut number = 1u32;
    loop {
        let candidate = match number {
            1 => path.to_path_buf(),
            n => path.with_file_name(format!("{stem} ({n}){ext}")),
        };
        number += 1;
        if candidate.symlink_metadata().is_ok() {
            continue;
        }
        match staged.persist_noclobber(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => staged = err.path,
            Err(err) => return Err(err.error),
        }
    }
}
