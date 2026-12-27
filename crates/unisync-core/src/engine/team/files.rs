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

/// Whether the inline content is what the offer and the receipt name. Content
/// sent as a file is checked against its own hash while it arrives.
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

pub(super) fn has_room_for(dir: &Path, bytes: u64) -> bool {
    free_space(dir).is_none_or(|free| free >= bytes.saturating_add(FREE_SPACE_RESERVE))
}

/// `None` when the system does not say.
#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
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
fn free_space(dir: &Path) -> Option<u64> {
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
