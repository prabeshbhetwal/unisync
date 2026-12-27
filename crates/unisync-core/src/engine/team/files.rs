//! Files received from teammates: size limits, sealed storage and cleanup.
//!
//! A received file exists only as a sealed blob in `<data_dir>/team-blobs`. It
//! is written in readable form when somebody asks for a copy, and removed as
//! soon as no visible Team Inbox item needs it.
use super::*;

/// Limits apply to what actually arrives, not to what the sender declares.
pub(super) const MAX_TEAM_ITEM_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub(super) const MAX_TEAM_DISPATCH_BYTES: u64 = 4 * 1024 * 1024 * 1024;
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

pub(super) fn within_limits(sizes: &[u64]) -> bool {
    sizes.iter().all(|&s| s <= MAX_TEAM_ITEM_BYTES)
        && total_size(sizes.iter().copied()) <= MAX_TEAM_DISPATCH_BYTES
}

/// Whether the accepted payloads are no larger than what was offered.
pub(super) fn matches_offered_size(items: &[(u64, u64)]) -> bool {
    let actual: Vec<u64> = items.iter().map(|(actual, _)| *actual).collect();
    within_limits(&actual)
        && items.iter().all(|(actual, offered)| *actual <= offered.saturating_add(TEAM_SIZE_ALLOWANCE))
        && total_size(actual)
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

pub(super) enum CheckedDelivery {
    /// The indices of the items that look sensitive.
    Complete(Box<IncomingDispatchCollector>, HashSet<u32>),
    Refused(&'static str),
    /// The engine is closing. The sender delivers this again later.
    Stopped,
}

/// Text beyond this size is not searched. The recipient is asked instead.
const MAX_SCREENED_TEXT_BYTES: u64 = 32 * 1024 * 1024;

/// Whether anything in a received clip suggests sensitive content, including
/// formatting and text that is stored as a file.
pub(super) fn received_content_looks_sensitive(
    payload: &TeamItemPayload,
    store: &BlobStore,
) -> Result<bool, EngineError> {
    if crate::team_shield::payload_looks_sensitive(payload) {
        return Ok(true);
    }
    for rep in payload.representations.iter().filter(|r| is_text(r.rep_type)) {
        let mut found = false;
        if let Some(blob) = &rep.blob_ref {
            if blob.total_size_bytes > MAX_SCREENED_TEXT_BYTES {
                return Ok(true);
            }
            // Keep the end of each part, so that a secret across two parts is seen.
            let mut carried = Vec::new();
            read_stored(store, blob, |bytes| {
                carried.extend_from_slice(bytes);
                found = crate::team_shield::text_looks_sensitive(&carried);
                let keep = carried.len().saturating_sub(crate::team_shield::SCREEN_OVERLAP_BYTES);
                carried.drain(..keep);
                !found
            })?;
        } else if let Some(bytes) = &rep.inline_data {
            found = crate::team_shield::text_looks_sensitive(bytes);
        }
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Space set aside for a file that is arriving. Several transfers must not
/// count on the same free space.
pub(super) struct ReservedSpace(Arc<AtomicU64>, u64);

impl Drop for ReservedSpace {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, Ordering::AcqRel);
    }
}

pub(super) fn reserve_space(
    free: Option<u64>,
    reserved: &Arc<AtomicU64>,
    bytes: u64,
) -> Option<ReservedSpace> {
    let total = reserved.fetch_add(bytes, Ordering::AcqRel).saturating_add(bytes);
    let space = ReservedSpace(reserved.clone(), bytes);
    free.is_none_or(|free| free >= total.saturating_add(FREE_SPACE_RESERVE)).then_some(space)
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

/// Earlier releases kept readable copies next to the sealed ones. Remove them,
/// and any partial file from an interrupted transfer, before the engine starts.
pub(super) fn clean_up_after_restart(storage: &Storage, data_dir: &Path) {
    let readable = data_dir.join("team-inbox");
    if readable.exists() {
        if let Err(err) = std::fs::remove_dir_all(&readable) {
            warn!("Could not remove readable Team files: {err}");
        }
    }
    if let Err(err) = storage.forget_team_file_dirs() {
        warn!("Could not update Team Inbox items: {err}");
    }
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

    /// Verifies and screens a complete delivery before it is published.
    pub(super) async fn check_incoming_content(&self, col: IncomingDispatchCollector) -> CheckedDelivery {
        let store = self.team_runtime.team_blob_store.clone();
        let check = move || -> Result<CheckedDelivery, EngineError> {
            let mut sensitive = HashSet::new();
            for (index, payload) in &col.payloads {
                if !stored_content_matches(payload, &store)? {
                    return Ok(CheckedDelivery::Refused("Team content does not match its receipt"));
                }
                if received_content_looks_sensitive(payload, &store)? {
                    sensitive.insert(*index);
                }
            }
            Ok(CheckedDelivery::Complete(Box::new(col), sensitive))
        };
        match tokio::task::spawn_blocking(check).await {
            Ok(Ok(checked)) => checked,
            Ok(Err(err)) => {
                warn!("Could not check received Team items: {err}");
                CheckedDelivery::Refused("Could not read Team items")
            }
            Err(_) => CheckedDelivery::Stopped,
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

    /// Asks the user about a delivery that was accepted automatically. The
    /// sender gets no receipt until the user decides.
    pub(super) fn hold_for_review(
        &self,
        dispatch_id: DispatchId,
        mut col: IncomingDispatchCollector,
        sensitive: &HashSet<u32>,
    ) {
        let monogram = self.team_circles.read().expect("team_circles lock")
            .get(&col.team_circle_id).map(|mgr| mgr.policy().monogram.clone()).unwrap_or_default();
        // A cancellation takes this lock too, so it either stops this or
        // removes the question again.
        let mut pending = self.team_runtime.pending_incoming_offers.lock().expect("pending offers lock");
        let row = match self.load_team_dispatch(dispatch_id) {
            Ok(Some(row)) if row.status == TeamDispatchStatus::Streaming => row,
            _ => {
                self.request_team_file_cleanup();
                return;
            }
        };
        let mut items: Vec<_> = col.summaries.values().cloned().collect();
        items.sort_by_key(|i| i.item_index);
        for item in &mut items {
            item.marked_sensitive |= sensitive.contains(&item.item_index);
        }
        let snapshot = build_arrival_offer_snapshot(&row, col.team_name.clone(), monogram, &items);
        col.finalized = false;
        col.held_for_review = true;
        self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock")
            .insert(dispatch_id, col);
        pending.insert(dispatch_id, PendingIncomingTeamOffer { snapshot: snapshot.clone(), items });
        drop(pending);
        let _ = self.events.send(EngineEvent::TeamOfferArrived(snapshot));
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
            let path = unused_path(join_relative_path(dest, &name));
            saved.push(self.team_runtime.team_blob_store.materialize_sized(&hash, size, &path)?);
        }
        Ok(saved)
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

fn unused_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..)
        .map(|n| path.with_file_name(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("an unused name")
}
