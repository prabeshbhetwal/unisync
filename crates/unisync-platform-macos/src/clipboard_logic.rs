//! Pure-Rust, cross-platform macOS clipboard policy, binary snapshot parsing,
//! MIME/UTI validation, rich-format capture fidelity, and same-revision retry logic.
//!
//! Compiled on all host targets with zero macOS SDK dependencies so unit regressions
//! run everywhere without touching `NSPasteboard.general`.

use unisync_protocol::{
    validate_relative_path, ClipboardDownloadMode, ClipboardDownloadPolicy, FileEntry,
    HlcTimestamp, PasteRecord,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePastePolicyDecision {
    ApplyToClipboard,
    HistoryOnly { reason: &'static str },
}

impl RemotePastePolicyDecision {
    pub fn should_apply(self) -> bool {
        matches!(self, Self::ApplyToClipboard)
    }
}

/// Returns `true` when `record` carries a binary media/file attachment (as opposed to ordinary
/// text, link, rich text, or color — including >64 KiB text/HTML/RTF spilled into `BlobStore`).
pub fn is_attachment_record(record: &PasteRecord) -> bool {
    record.primary_type.is_media_or_file()
        || record
            .representations
            .iter()
            .any(|rep| rep.rep_type.is_media_or_file())
}

/// Computes the total attachment bytes for a copied clipboard record, or `None` for ordinary
/// text/link/rich-text/color items with no binary media/file attachments.
pub fn record_attachment_bytes(record: &PasteRecord) -> Option<u64> {
    if !is_attachment_record(record) {
        return None;
    }

    let mut total = 0u64;
    for rep in &record.representations {
        if rep.rep_type.is_media_or_file() {
            let rep_bytes = if let Some(bref) = &rep.blob_ref {
                let manifest_sum = bref
                    .file_manifest
                    .iter()
                    .filter(|entry| !entry.is_dir)
                    .fold(0u64, |acc, entry| acc.saturating_add(entry.size_bytes));
                bref.total_size_bytes.max(manifest_sum)
            } else {
                rep.inline_data
                    .as_ref()
                    .map(|bytes| bytes.len() as u64)
                    .unwrap_or(0)
                    .max(rep.size_bytes)
            };
            total = total.saturating_add(rep_bytes);
        }
    }

    Some(total.max(record.total_size_bytes))
}

/// Evaluates whether `record` may be automatically downloaded and applied to `NSPasteboard`
/// under `policy` on this receiving device.
pub fn evaluate_remote_clipboard_policy(
    policy: ClipboardDownloadPolicy,
    record: &PasteRecord,
) -> RemotePastePolicyDecision {
    if !policy.is_valid() {
        return RemotePastePolicyDecision::HistoryOnly {
            reason: "policy_invalid",
        };
    }
    match record_attachment_bytes(record) {
        None => {
            if policy.allows_text() {
                RemotePastePolicyDecision::ApplyToClipboard
            } else {
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "policy_off",
                }
            }
        }
        Some(attachment_bytes) => {
            if policy.allows_attachment(attachment_bytes) {
                RemotePastePolicyDecision::ApplyToClipboard
            } else if policy.mode == ClipboardDownloadMode::Off {
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "policy_off",
                }
            } else if policy.mode == ClipboardDownloadMode::TextOnly {
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "policy_text_only_forbids_attachments",
                }
            } else {
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "policy_attachment_exceeds_size_limit",
                }
            }
        }
    }
}

/// Supported clipboard image formats exchanged on macOS (`NSPasteboard`) and cross-platform peers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacImageFormat {
    Png,
    Jpeg,
    Tiff,
    Bmp,
}

impl MacImageFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Tiff => "image/tiff",
            Self::Bmp => "image/bmp",
        }
    }

    pub fn uti(self) -> &'static str {
        match self {
            Self::Png => "public.png",
            Self::Jpeg => "public.jpeg",
            Self::Tiff => "public.tiff",
            Self::Bmp => "com.microsoft.bmp",
        }
    }

    pub fn from_mime_or_uti(s: &str) -> Option<Self> {
        let lower = s.trim().to_ascii_lowercase();
        match lower.as_str() {
            "image/png" | "public.png" => Some(Self::Png),
            "image/jpeg" | "image/jpg" | "public.jpeg" => Some(Self::Jpeg),
            "image/tiff" | "image/tif" | "public.tiff" => Some(Self::Tiff),
            "image/bmp" | "image/x-ms-bmp" | "image/x-bmp" | "com.microsoft.bmp" | "public.bmp" => {
                Some(Self::Bmp)
            }
            _ => None,
        }
    }
}

/// Sniffs the true image format strictly from magic bytes.
pub fn sniff_image_format(bytes: &[u8]) -> Option<MacImageFormat> {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(MacImageFormat::Png)
    } else if bytes.len() >= 54 && bytes.starts_with(b"BM") {
        Some(MacImageFormat::Bmp)
    } else if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some(MacImageFormat::Jpeg)
    } else if bytes.len() >= 8 && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")) {
        Some(MacImageFormat::Tiff)
    } else {
        None
    }
}

/// Validates structural image headers and resolves the MIME-correct UTI for `NSPasteboard` writes.
///
/// Rejects empty, unrecognized, or structurally corrupt payloads BEFORE crossing FFI or
/// calling `NSPasteboard.clearContents()`.
pub fn validate_and_resolve_image_write(
    bytes: &[u8],
    _declared_mime_or_uti: &str,
) -> Result<MacImageFormat, &'static str> {
    if bytes.is_empty() {
        return Err("image bytes must not be empty");
    }
    let fmt = sniff_image_format(bytes).ok_or("unsupported or unrecognized image signature")?;
    match fmt {
        MacImageFormat::Png => {
            // Must contain a full 13-byte IHDR chunk right after the 8-byte PNG signature
            if bytes.len() < 33 || &bytes[12..16] != b"IHDR" {
                return Err("truncated or invalid PNG header");
            }
            let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
            let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
            let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
            if ihdr_len != 13 || width == 0 || height == 0 {
                return Err("corrupt PNG IHDR dimensions");
            }
        }
        MacImageFormat::Bmp => {
            let bf_off_bits =
                u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
            let dib_size =
                u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) as usize;
            let width = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
            let height = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
            if dib_size < 40
                || 14 + dib_size > bytes.len()
                || bf_off_bits > bytes.len()
                || width <= 0
                || height == 0
            {
                return Err("corrupt or truncated BMP header");
            }
        }
        MacImageFormat::Tiff => {
            let little_endian = bytes.starts_with(b"II*\0");
            let ifd_offset = if little_endian {
                u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize
            } else {
                u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize
            };
            if ifd_offset < 8 || ifd_offset + 2 > bytes.len() {
                return Err("corrupt or truncated TIFF IFD offset");
            }
        }
        MacImageFormat::Jpeg => {
            // Minimal valid JPEG needs SOI + markers + EOI (at least > 16 bytes and ends with/contains EOI)
            if bytes.len() < 16 || !bytes.windows(2).any(|w| w == [0xFF, 0xD9]) {
                return Err("corrupt or truncated JPEG payload");
            }
        }
    }
    Ok(fmt)
}

/// Normalizes a captured image's MIME type strictly from the actual bytes so mismatched
/// UTIs never corrupt synced MIME metadata.
pub fn normalize_captured_image_mime(bytes: &[u8], _swift_mime: &str) -> Option<&'static str> {
    validate_and_resolve_image_write(bytes, _swift_mime)
        .ok()
        .map(MacImageFormat::mime_type)
}

/// Decodes HTML bytes from `NSPasteboard`, supporting UTF-8 (with optional BOM),
/// UTF-16 LE BOM, and UTF-16 BE BOM (commonly emitted by Safari/WebKit/Pages).
pub fn decode_html_bytes(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let decoded = if raw.len() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
        let units: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16(&units).ok()?
    } else if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let units: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16(&units).ok()?
    } else {
        let trimmed = match raw.iter().position(|&b| b == 0) {
            Some(pos) => &raw[..pos],
            None => raw,
        };
        let s = std::str::from_utf8(trimmed).ok()?;
        s.strip_prefix('\u{FEFF}').unwrap_or(s).to_string()
    };

    if decoded.trim().is_empty() {
        None
    } else {
        Some(decoded)
    }
}

/// Returns true when an HTML fragment is purely an `<img>` wrapper (e.g., browser "Copy Image").
pub fn is_image_wrapper_html(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("<img") {
        return false;
    }
    let mut stripped = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }
    stripped
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .trim()
        .is_empty()
}

/// Selected capture dispatch kind for a macOS pasteboard snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacosCaptureSelection {
    Files,
    Image,
    RichText,
    Empty,
}

/// Chooses the highest-fidelity representation for a macOS pasteboard snapshot.
pub fn select_macos_capture_kind(
    has_existing_files: bool,
    image_mime: Option<&str>,
    plain_text: Option<&str>,
    html: Option<&str>,
    has_rtf: bool,
) -> MacosCaptureSelection {
    if has_existing_files {
        return MacosCaptureSelection::Files;
    }

    let has_plain = plain_text.is_some_and(|s| !s.is_empty());
    let has_html = html.is_some_and(|s| !s.trim().is_empty());
    let has_rich = has_html || has_rtf;
    let has_text_like = has_plain || has_rich;

    if let Some(mime) = image_mime {
        if !has_text_like {
            return MacosCaptureSelection::Image;
        }
        if !has_plain && !has_rtf && html.is_some_and(is_image_wrapper_html) {
            return MacosCaptureSelection::Image;
        }
        if has_rich {
            return MacosCaptureSelection::RichText;
        }
        if matches!(mime, "image/png" | "image/jpeg") {
            return MacosCaptureSelection::Image;
        }
        return MacosCaptureSelection::RichText;
    }

    if has_text_like {
        MacosCaptureSelection::RichText
    } else {
        MacosCaptureSelection::Empty
    }
}

/// Returns true if advertised macOS UTIs indicate a file URL / Finder filename list.
pub fn advertised_has_file_format(advertised_formats: &[String]) -> bool {
    advertised_formats.iter().any(|fmt| {
        matches!(
            fmt.as_str(),
            "public.file-url" | "NSFilenamesPboardType"
        )
    })
}

/// Resolution for a macOS pasteboard snapshot after checking advertised UTIs and materialized payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacosSnapshotDisposition {
    /// Capture the selected highest-fidelity representation.
    Capture(MacosCaptureSelection),
    /// A promised/delayed payload (such as Finder `public.file-url`) was advertised but not yet
    /// readable; retry the same `changeCount` rather than falling back to companion text/icon.
    RetryPromisedPayload,
    /// Nothing capturable remains (e.g., stale/deleted file paths); commit revision without fallback.
    IgnoreEmpty,
}

/// Resolves a macOS pasteboard snapshot while preventing Finder/promised-file copies from
/// degrading into companion `"README.md"` plain text or TIFF icon captures.
pub fn resolve_macos_snapshot_disposition(
    advertised_formats: &[String],
    has_raw_file_paths: bool,
    has_existing_files: bool,
    image_mime: Option<&str>,
    plain_text: Option<&str>,
    html: Option<&str>,
    has_rtf: bool,
) -> MacosSnapshotDisposition {
    if advertised_has_file_format(advertised_formats) {
        if has_existing_files {
            return MacosSnapshotDisposition::Capture(MacosCaptureSelection::Files);
        }
        if !has_raw_file_paths {
            return MacosSnapshotDisposition::RetryPromisedPayload;
        }
        return MacosSnapshotDisposition::IgnoreEmpty;
    }

    match select_macos_capture_kind(has_existing_files, image_mime, plain_text, html, has_rtf) {
        MacosCaptureSelection::Empty => {
            if advertised_has_capturable_payload(advertised_formats) {
                MacosSnapshotDisposition::RetryPromisedPayload
            } else {
                MacosSnapshotDisposition::IgnoreEmpty
            }
        }
        selection => MacosSnapshotDisposition::Capture(selection),
    }
}

/// Deduplicates macOS file paths in order while preserving only existing entries.
pub fn normalize_existing_macos_paths(paths: Vec<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if !path.exists() {
            continue;
        }
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            out.push(path);
        }
    }
    out
}

/// Returns true if advertised macOS UTIs indicate a capturable payload (text, HTML, RTF, image, or file).
pub fn advertised_has_capturable_payload(advertised_formats: &[String]) -> bool {
    advertised_formats.iter().any(|fmt| {
        matches!(
            fmt.as_str(),
            "public.utf8-plain-text"
                | "public.plain-text"
                | "public.utf16-plain-text"
                | "public.utf16-external-plain-text"
                | "NSStringPboardType"
                | "public.url"
                | "public.html"
                | "Apple HTML pasteboard type"
                | "public.rtf"
                | "NeXT Rich Text Format v1.0 pasteboard type"
                | "public.png"
                | "public.jpeg"
                | "public.tiff"
                | "NeXT TIFF v4.0 pasteboard type"
                | "com.microsoft.bmp"
                | "public.bmp"
                | "public.heic"
                | "public.heif"
                | "org.webmproject.webp"
                | "com.compuserve.gif"
                | "public.file-url"
                | "NSFilenamesPboardType"
        )
    })
}

/// Groups a `file_manifest` into ordered top-level roots (`(root_name, entries)`) while
/// preserving directory entries (including empty directories) and validating every relative path.
pub fn group_manifest_by_top_level_roots(
    entries: &[FileEntry],
) -> Result<Vec<(String, Vec<FileEntry>)>, String> {
    let mut order: Vec<String> = Vec::new();
    let mut grouped: std::collections::HashMap<String, Vec<FileEntry>> =
        std::collections::HashMap::new();

    for entry in entries {
        validate_relative_path(&entry.relative_path)?;
        let root = entry
            .relative_path
            .split('/')
            .next()
            .ok_or_else(|| "empty manifest relative path".to_string())?
            .to_string();
        if !grouped.contains_key(&root) {
            order.push(root.clone());
        }
        grouped.entry(root).or_default().push(entry.clone());
    }

    Ok(order
        .into_iter()
        .filter_map(|root| grouped.remove(&root).map(|items| (root, items)))
        .collect())
}

/// Default bounded same-revision retry limit on transient pasteboard contention.
pub const DEFAULT_MAX_SAME_REV_RETRIES: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacosRetryDisposition {
    /// Keep `committed_change_count` unchanged so the next poll tick retries the SAME revision.
    RetrySameRevision { change_count: i64, attempt: u32 },
    /// Exhausted retry budget for this revision; mark committed so we do not spin indefinitely.
    GiveUpRevision { change_count: i64 },
}

/// Pure-Rust state machine for the macOS `NSPasteboard.changeCount` poller.
///
/// Crucially, `committed_change_count` is ONLY advanced after a revision is definitively
/// ignored by policy, captured, or exhausts its bounded transient-retry budget — NEVER right
/// after `probe_pasteboard` before `read_pasteboard_snapshot` completes.
#[derive(Debug, Clone)]
pub struct MacosPollerState {
    committed_change_count: i64,
    last_self_write_change_count: Option<i64>,
    pending_retry: Option<(i64, u32)>,
    max_retries: u32,
    latest_local_hlc: Option<HlcTimestamp>,
    last_applied_remote_hlc: Option<HlcTimestamp>,
    last_ignored_local_change_ms: Option<u64>,
}

impl MacosPollerState {
    pub fn new(initial_change_count: i64, max_retries: u32) -> Self {
        Self {
            committed_change_count: initial_change_count,
            last_self_write_change_count: None,
            pending_retry: None,
            max_retries,
            latest_local_hlc: None,
            last_applied_remote_hlc: None,
            last_ignored_local_change_ms: None,
        }
    }

    pub fn committed_change_count(&self) -> i64 {
        self.committed_change_count
    }

    pub fn last_self_write_change_count(&self) -> Option<i64> {
        self.last_self_write_change_count
    }

    pub fn has_pending_retry(&self) -> bool {
        self.pending_retry.is_some()
    }

    pub fn should_poll(&self, current_change_count: i64) -> bool {
        current_change_count != self.committed_change_count
    }

    pub fn record_ignored(&mut self, change_count: i64) {
        self.committed_change_count = change_count;
        self.pending_retry = None;
    }

    /// Re-baselines the poller's `committed_change_count` when automatic clipboard sync is
    /// enabled or resumed, without stamping a wall-clock `last_ignored_local_change_ms` watermark
    /// that would falsely reject remote pastes from peers with slightly skewed clocks.
    pub fn record_baseline(&mut self, change_count: i64) {
        self.committed_change_count = change_count;
        if self.last_self_write_change_count != Some(change_count) {
            self.last_self_write_change_count = None;
        }
        self.pending_retry = None;
    }

    /// Records a local pasteboard revision that was ignored for privacy (e.g. concealed password),
    /// clearing `last_self_write_change_count` and tracking its timestamp so stale remote pastes
    /// cannot clobber it.
    pub fn record_ignored_local(&mut self, change_count: i64, observed_at_ms: u64) {
        self.committed_change_count = change_count;
        if self.last_self_write_change_count != Some(change_count) {
            self.last_self_write_change_count = None;
        }
        self.pending_retry = None;
        if self
            .last_ignored_local_change_ms
            .is_none_or(|prev| observed_at_ms > prev)
        {
            self.last_ignored_local_change_ms = Some(observed_at_ms);
        }
    }

    pub fn record_captured(&mut self, change_count: i64) {
        self.committed_change_count = change_count;
        if self.last_self_write_change_count != Some(change_count) {
            self.last_self_write_change_count = None;
        }
        self.pending_retry = None;
    }

    pub fn record_local_hlc(&mut self, hlc: HlcTimestamp) {
        if self.latest_local_hlc.is_none_or(|prev| hlc > prev) {
            self.latest_local_hlc = Some(hlc);
        }
    }

    pub fn record_local_capture(&mut self, change_count: i64, hlc: HlcTimestamp) {
        self.record_captured(change_count);
        self.record_local_hlc(hlc);
    }

    /// Records the `changeCount` produced by UniSync's own pasteboard write so the poller
    /// never probes or recaptures our materialized remote/history clipboard write.
    pub fn record_self_write(&mut self, change_count: i64) {
        self.committed_change_count = change_count;
        self.last_self_write_change_count = Some(change_count);
        self.pending_retry = None;
    }

    pub fn record_remote_applied(&mut self, change_count: i64, hlc: HlcTimestamp) {
        self.record_self_write(change_count);
        if self.last_applied_remote_hlc.is_none_or(|prev| hlc > prev) {
            self.last_applied_remote_hlc = Some(hlc);
        }
    }

    /// Pre-prepare check executed BEFORE collecting remote text or pulling remote blobs.
    pub fn can_accept_remote_paste(
        &self,
        current_change_count: i64,
        record_hlc: HlcTimestamp,
    ) -> Result<(), &'static str> {
        if self.pending_retry.is_some() {
            return Err("local_pasteboard_capture_pending");
        }
        if current_change_count != self.committed_change_count {
            return Err("newer_unprocessed_local_pasteboard_change");
        }
        if self.latest_local_hlc.is_some_and(|local| local > record_hlc) {
            return Err("newer_local_paste_exists");
        }
        if self
            .last_ignored_local_change_ms
            .is_some_and(|ignored_ms| record_hlc.physical_ms < ignored_ms)
        {
            return Err("newer_ignored_local_pasteboard_change");
        }
        if self
            .last_applied_remote_hlc
            .is_some_and(|applied| applied > record_hlc)
        {
            return Err("newer_remote_paste_already_applied");
        }
        Ok(())
    }

    /// Final guard executed right BEFORE destructive `NSPasteboard.clearContents()` writes.
    pub fn can_commit_remote_paste(
        &self,
        baseline_change_count: i64,
        current_change_count: i64,
        record_hlc: HlcTimestamp,
    ) -> Result<(), &'static str> {
        if self.pending_retry.is_some() {
            return Err("local_pasteboard_capture_pending");
        }
        if current_change_count != baseline_change_count
            && self.last_self_write_change_count != Some(current_change_count)
        {
            return Err("local_pasteboard_changed_before_write");
        }
        if self.latest_local_hlc.is_some_and(|local| local > record_hlc) {
            return Err("newer_local_paste_exists");
        }
        if self
            .last_ignored_local_change_ms
            .is_some_and(|ignored_ms| record_hlc.physical_ms < ignored_ms)
        {
            return Err("newer_ignored_local_pasteboard_change");
        }
        if self
            .last_applied_remote_hlc
            .is_some_and(|applied| applied > record_hlc)
        {
            return Err("newer_remote_paste_already_applied");
        }
        Ok(())
    }

    pub fn record_transient_failure(&mut self, change_count: i64) -> MacosRetryDisposition {
        let attempts = match self.pending_retry {
            Some((prev_cc, prev_attempts)) if prev_cc == change_count => prev_attempts + 1,
            _ => 1,
        };
        if attempts <= self.max_retries {
            self.pending_retry = Some((change_count, attempts));
            MacosRetryDisposition::RetrySameRevision {
                change_count,
                attempt: attempts,
            }
        } else {
            self.committed_change_count = change_count;
            self.pending_retry = None;
            MacosRetryDisposition::GiveUpRevision { change_count }
        }
    }
}

/// Decoded fields from the binary frame emitted by `unisync_macos_pb_read_snapshot` in Swift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSnapshotFrame {
    pub before_change_count: i64,
    pub after_change_count: i64,
    pub torn_read: bool,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub types_json: Option<Vec<u8>>,
    pub source_app_id: Option<String>,
    pub source_app_name: Option<String>,
    pub plain_text: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<Vec<u8>>,
    pub image_bytes: Option<Vec<u8>>,
    pub image_mime: Option<String>,
    pub files_json: Option<Vec<u8>>,
}

/// Parses the little-endian binary frame returned by `unisync_macos_pb_read_snapshot`.
pub fn parse_raw_snapshot_frame(data: &[u8]) -> Result<RawSnapshotFrame, &'static str> {
    let mut cursor = 0usize;

    let read_exact = |cur: &mut usize, n: usize| -> Result<&[u8], &'static str> {
        let end = cur.checked_add(n).ok_or("snapshot frame length overflow")?;
        if end > data.len() {
            return Err("truncated pasteboard snapshot frame");
        }
        let slice = &data[*cur..end];
        *cur = end;
        Ok(slice)
    };

    let before_change_count = i64::from_le_bytes(read_exact(&mut cursor, 8)?.try_into().unwrap());
    let after_change_count = i64::from_le_bytes(read_exact(&mut cursor, 8)?.try_into().unwrap());
    let torn_read = read_exact(&mut cursor, 1)?[0] != 0;
    let _flags = read_exact(&mut cursor, 1)?[0];
    let image_width = u32::from_le_bytes(read_exact(&mut cursor, 4)?.try_into().unwrap());
    let image_height = u32::from_le_bytes(read_exact(&mut cursor, 4)?.try_into().unwrap());

    let read_opt_field = |cur: &mut usize| -> Result<Option<Vec<u8>>, &'static str> {
        let len = u32::from_le_bytes(read_exact(cur, 4)?.try_into().unwrap());
        if len == u32::MAX {
            Ok(None)
        } else {
            Ok(Some(read_exact(cur, len as usize)?.to_vec()))
        }
    };

    let types_json = read_opt_field(&mut cursor)?;
    let source_app_id = read_opt_field(&mut cursor)?
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|s| !s.is_empty());
    let source_app_name = read_opt_field(&mut cursor)?
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|s| !s.is_empty());
    let plain_text = read_opt_field(&mut cursor)?.and_then(|b| String::from_utf8(b).ok());
    let html = read_opt_field(&mut cursor)?.and_then(|b| decode_html_bytes(&b));
    let rtf = read_opt_field(&mut cursor)?.filter(|b| !b.is_empty());
    let raw_image_bytes = read_opt_field(&mut cursor)?;
    let raw_image_mime = read_opt_field(&mut cursor)?.and_then(|b| String::from_utf8(b).ok());
    let files_json = read_opt_field(&mut cursor)?;

    // Enforce MIME correctness strictly from image bytes (rejecting corrupt/unrecognized bytes)
    let (image_bytes, image_mime) = match (raw_image_bytes, raw_image_mime) {
        (Some(bytes), Some(swift_mime)) if !bytes.is_empty() => {
            match normalize_captured_image_mime(&bytes, &swift_mime) {
                Some(canonical_mime) => (Some(bytes), Some(canonical_mime.to_string())),
                None => (None, None),
            }
        }
        _ => (None, None),
    };

    Ok(RawSnapshotFrame {
        before_change_count,
        after_change_count,
        torn_read,
        image_width: (image_width > 0).then_some(image_width),
        image_height: (image_height > 0).then_some(image_height),
        types_json,
        source_app_id,
        source_app_name,
        plain_text,
        html,
        rtf,
        image_bytes,
        image_mime,
        files_json,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb};
    use std::io::Cursor;

    fn encode_fixture(fmt: ImageFormat) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(4, 3, |x, y| Rgb([(x * 50) as u8, (y * 70) as u8, 120]));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut out, fmt)
            .expect("encode fixture");
        out.into_inner()
    }

    fn build_snapshot_frame(
        before_cc: i64,
        after_cc: i64,
        width: u32,
        height: u32,
        html: Option<&[u8]>,
        image: Option<(&[u8], &str)>,
    ) -> Vec<u8> {
        fn push_opt(buf: &mut Vec<u8>, data: Option<&[u8]>) {
            match data {
                Some(d) => {
                    buf.extend_from_slice(&(d.len() as u32).to_le_bytes());
                    buf.extend_from_slice(d);
                }
                None => buf.extend_from_slice(&u32::MAX.to_le_bytes()),
            }
        }
        let mut buf = Vec::new();
        buf.extend_from_slice(&before_cc.to_le_bytes());
        buf.extend_from_slice(&after_cc.to_le_bytes());
        buf.push(u8::from(before_cc != after_cc));
        buf.push(0);
        buf.extend_from_slice(&width.to_le_bytes());
        buf.extend_from_slice(&height.to_le_bytes());
        push_opt(&mut buf, Some(br#"["com.microsoft.bmp"]"#));
        push_opt(&mut buf, Some(b"com.apple.Preview"));
        push_opt(&mut buf, Some(b"Preview"));
        push_opt(&mut buf, None); // plain_text
        push_opt(&mut buf, html);
        push_opt(&mut buf, None); // rtf
        match image {
            Some((b, m)) => {
                push_opt(&mut buf, Some(b));
                push_opt(&mut buf, Some(m.as_bytes()));
            }
            None => {
                push_opt(&mut buf, None);
                push_opt(&mut buf, None);
            }
        }
        push_opt(&mut buf, Some(b"[]"));
        buf
    }

    #[test]
    fn resolves_mime_correct_uti_for_bmp_png_tiff_jpeg_and_rejects_corrupt_bytes() {
        let cases = [
            (ImageFormat::Png, MacImageFormat::Png, "public.png", "image/png"),
            (ImageFormat::Bmp, MacImageFormat::Bmp, "com.microsoft.bmp", "image/bmp"),
            (ImageFormat::Tiff, MacImageFormat::Tiff, "public.tiff", "image/tiff"),
            (ImageFormat::Jpeg, MacImageFormat::Jpeg, "public.jpeg", "image/jpeg"),
        ];

        for (img_fmt, expected, expected_uti, expected_mime) in cases {
            let bytes = encode_fixture(img_fmt);
            // Even when declared MIME is intentionally wrong, resolution uses true format
            let resolved =
                validate_and_resolve_image_write(&bytes, "image/png").expect("valid image");
            assert_eq!(resolved, expected);
            assert_eq!(resolved.uti(), expected_uti);
            assert_eq!(resolved.mime_type(), expected_mime);

            // Snapshot binary frame parsing preserves exact bytes and MIME
            let frame_bytes = build_snapshot_frame(10, 10, 4, 3, None, Some((&bytes, "image/png")));
            let parsed = parse_raw_snapshot_frame(&frame_bytes).expect("parse frame");
            assert_eq!(parsed.image_mime.as_deref(), Some(expected_mime));
            assert_eq!(parsed.image_bytes.as_deref(), Some(bytes.as_slice()));
            assert_eq!(parsed.image_width, Some(4));
            assert_eq!(parsed.image_height, Some(3));
        }

        // Empty, garbage, or truncated payloads must be rejected BEFORE touching pasteboard
        assert!(validate_and_resolve_image_write(b"", "image/png").is_err());
        assert!(validate_and_resolve_image_write(b"not an image", "image/png").is_err());
        assert!(validate_and_resolve_image_write(b"\x89PNG\r\n\x1a\ntruncated", "image/png").is_err());
        assert!(validate_and_resolve_image_write(b"BMshort", "image/bmp").is_err());
        assert!(validate_and_resolve_image_write(b"II*\0\xFF\xFF\xFF\xFF", "image/tiff").is_err());
        assert!(validate_and_resolve_image_write(b"\xFF\xD8\xFF\xE0tiny", "image/jpeg").is_err());
    }

    #[test]
    fn decodes_utf16_and_bom_html_from_webkit_and_safari() {
        // UTF-16 LE BOM HTML
        let html_src = "<b>Safari HTML — 日本語</b>";
        let mut utf16_le = vec![0xFF, 0xFE];
        for u in html_src.encode_utf16() {
            utf16_le.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_html_bytes(&utf16_le).as_deref(), Some(html_src));

        // UTF-16 BE BOM HTML
        let mut utf16_be = vec![0xFE, 0xFF];
        for u in html_src.encode_utf16() {
            utf16_be.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(decode_html_bytes(&utf16_be).as_deref(), Some(html_src));

        // UTF-8 BOM HTML inside binary snapshot frame
        let mut utf8_bom = b"\xEF\xBB\xBF".to_vec();
        utf8_bom.extend_from_slice(html_src.as_bytes());
        let frame = build_snapshot_frame(5, 5, 0, 0, Some(&utf8_bom), None);
        let parsed = parse_raw_snapshot_frame(&frame).expect("parse html frame");
        assert_eq!(parsed.html.as_deref(), Some(html_src));
    }

    #[test]
    fn poller_retries_same_revision_on_transient_contention_without_skipping() {
        let mut state = MacosPollerState::new(100, 3);
        assert!(!state.should_poll(100));
        assert!(state.should_poll(101));

        // Transient failure on rev 101 (e.g. snapshot read failed after probe) -> MUST retry rev 101
        assert_eq!(
            state.record_transient_failure(101),
            MacosRetryDisposition::RetrySameRevision {
                change_count: 101,
                attempt: 1
            }
        );
        assert!(state.should_poll(101), "same revision 101 must be retried on next tick");
        assert_eq!(state.committed_change_count(), 100);

        assert_eq!(
            state.record_transient_failure(101),
            MacosRetryDisposition::RetrySameRevision {
                change_count: 101,
                attempt: 2
            }
        );
        assert!(state.should_poll(101));

        // Succeeds on next tick -> committed advances to 101
        state.record_captured(101);
        assert_eq!(state.committed_change_count(), 101);
        assert!(!state.should_poll(101));

        // Exhausting retries on a broken revision 102 eventually gives up to avoid infinite loop
        for expected_attempt in 1..=3 {
            assert_eq!(
                state.record_transient_failure(102),
                MacosRetryDisposition::RetrySameRevision {
                    change_count: 102,
                    attempt: expected_attempt
                }
            );
            assert!(state.should_poll(102));
        }
        assert_eq!(
            state.record_transient_failure(102),
            MacosRetryDisposition::GiveUpRevision { change_count: 102 }
        );
        assert!(!state.should_poll(102));
    }

    #[test]
    fn macos_capture_selection_handles_rich_text_and_browser_copy_image() {
        // Safari/Chrome Copy Image: PNG + `<img ...>` HTML wrapper without plain text -> Image
        assert_eq!(
            select_macos_capture_kind(
                false,
                Some("image/png"),
                None,
                Some("<img src=\"https://example.com/a.png\">"),
                false,
            ),
            MacosCaptureSelection::Image
        );

        // Pages/Word rich selection with fallback TIFF -> RichText
        assert_eq!(
            select_macos_capture_kind(
                false,
                Some("image/tiff"),
                Some("Formatted Heading"),
                Some("<h1>Formatted Heading</h1>"),
                true,
            ),
            MacosCaptureSelection::RichText
        );

        // BMP copied alone -> Image
        assert_eq!(
            select_macos_capture_kind(false, Some("image/bmp"), None, None, false),
            MacosCaptureSelection::Image
        );
    }

    #[test]
    fn finder_advertised_file_url_never_degrades_to_companion_text_or_icon() {
        let finder_formats = vec![
            "public.file-url".to_string(),
            "public.utf8-plain-text".to_string(),
            "public.tiff".to_string(),
        ];

        // Promised/unready file URL -> RetryPromisedPayload, NEVER fallback to "README.md" text or TIFF icon
        assert_eq!(
            resolve_macos_snapshot_disposition(
                &finder_formats,
                false,
                false,
                Some("image/tiff"),
                Some("README.md"),
                None,
                false,
            ),
            MacosSnapshotDisposition::RetryPromisedPayload
        );

        // Stale/deleted file path -> IgnoreEmpty, NEVER leak filename as plain text
        assert_eq!(
            resolve_macos_snapshot_disposition(
                &finder_formats,
                true,
                false,
                Some("image/tiff"),
                Some("README.md"),
                None,
                false,
            ),
            MacosSnapshotDisposition::IgnoreEmpty
        );

        // Existing file path -> Capture(Files)
        assert_eq!(
            resolve_macos_snapshot_disposition(
                &finder_formats,
                true,
                true,
                Some("image/tiff"),
                Some("README.md"),
                None,
                false,
            ),
            MacosSnapshotDisposition::Capture(MacosCaptureSelection::Files)
        );
    }

    #[test]
    fn poller_self_write_advances_change_count_and_deduplicates_existing_paths() {
        let mut poller = MacosPollerState::new(10, 3);
        poller.record_self_write(11);
        assert_eq!(poller.committed_change_count(), 11);
        assert!(!poller.should_poll(11));
        assert!(poller.should_poll(12));

        let temp_base = std::env::temp_dir().join(format!(
            "unisync-macos-path-dedupe-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&temp_base);
        let readme = temp_base.join("README.md");
        std::fs::write(&readme, b"# synthetic").unwrap();
        let missing = temp_base.join("does-not-exist.md");

        let normalized = normalize_existing_macos_paths(vec![
            readme.clone(),
            missing,
            readme.clone(),
        ]);
        assert_eq!(normalized, vec![readme.clone()]);

        let _ = std::fs::remove_dir_all(&temp_base);
    }

    #[test]
    fn macos_remote_policy_and_poller_revision_guards_prevent_clobber_and_oversized_downloads() {
        use unisync_protocol::{
            BlobRef, DeviceId, FileEntry, PasteRepresentation, PasteType, PlatformKind,
        };
        use uuid::Uuid;

        const MIB: u64 = 1024 * 1024;
        let off = ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::Off,
            limit_bytes: 0,
        };
        let text_only = ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::TextOnly,
            limit_bytes: 0,
        };
        let mac_default = ClipboardDownloadPolicy::for_platform(PlatformKind::MacOs);
        assert_eq!(
            mac_default,
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::SizeLimit,
                limit_bytes: 50 * MIB,
            }
        );

        let dev_remote = DeviceId::from_ed25519_pub(&[2u8; 32]);
        let dev_local = DeviceId::from_ed25519_pub(&[1u8; 32]);
        let make_rec = |ms: u64, pt: PasteType, bytes: u64| PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev_remote,
            created_hlc: HlcTimestamp::new(ms, 0, dev_remote),
            updated_hlc: HlcTimestamp::new(ms, 0, dev_remote),
            primary_type: pt,
            content_hash: [7; 32],
            representations: vec![PasteRepresentation {
                rep_type: pt,
                mime_type: if pt == PasteType::Image {
                    "image/png".into()
                } else {
                    "text/plain".into()
                },
                inline_data: (!pt.is_media_or_file()).then(|| b"hello".to_vec()),
                blob_ref: pt.is_media_or_file().then(|| BlobRef {
                    blob_hash: [7; 32],
                    total_size_bytes: bytes,
                    file_name: Some("item.bin".into()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: if pt == PasteType::File {
                        vec![FileEntry {
                            relative_path: "item.bin".into(),
                            size_bytes: bytes,
                            blake3: [7; 32],
                            is_dir: false,
                            unix_mode: None,
                        }]
                    } else {
                        Vec::new()
                    },
                }),
                size_bytes: bytes,
            }],
            source_app_id: None,
            source_app_name: None,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: bytes,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };

        let text = make_rec(3000, PasteType::Text, 5);
        let img_50m = make_rec(3001, PasteType::Image, 50 * MIB);
        let img_over = make_rec(3002, PasteType::Image, 50 * MIB + 1);
        let file_small = make_rec(3003, PasteType::File, 1024);

        assert!(!evaluate_remote_clipboard_policy(off, &text).should_apply());
        assert!(evaluate_remote_clipboard_policy(text_only, &text).should_apply());
        assert!(!evaluate_remote_clipboard_policy(text_only, &img_50m).should_apply());
        assert!(!evaluate_remote_clipboard_policy(text_only, &file_small).should_apply());
        assert!(evaluate_remote_clipboard_policy(mac_default, &img_50m).should_apply());
        assert!(!evaluate_remote_clipboard_policy(mac_default, &img_over).should_apply());

        // >64 KiB spilled Text/HTML/RTF carries a BlobRef + 8 KiB inline preview but is NOT a
        // binary attachment — it must auto-sync under both TextOnly and tight SizeLimit policies.
        let spilled_len = 80 * 1024u64;
        let spilled_text = PasteRecord {
            representations: vec![
                PasteRepresentation {
                    rep_type: PasteType::Text,
                    mime_type: "text/plain; charset=utf-8".into(),
                    inline_data: Some(vec![b'a'; 8192]),
                    blob_ref: Some(BlobRef {
                        blob_hash: [9; 32],
                        total_size_bytes: spilled_len,
                        file_name: None,
                        image_width: None,
                        image_height: None,
                        thumbnail_bytes: None,
                        file_manifest: Vec::new(),
                    }),
                    size_bytes: spilled_len,
                },
                PasteRepresentation {
                    rep_type: PasteType::Html,
                    mime_type: "text/html; charset=utf-8".into(),
                    inline_data: Some(vec![b'b'; 8192]),
                    blob_ref: Some(BlobRef {
                        blob_hash: [10; 32],
                        total_size_bytes: spilled_len,
                        file_name: None,
                        image_width: None,
                        image_height: None,
                        thumbnail_bytes: None,
                        file_manifest: Vec::new(),
                    }),
                    size_bytes: spilled_len,
                },
            ],
            total_size_bytes: spilled_len * 2,
            ..make_rec(3004, PasteType::Text, spilled_len)
        };
        assert!(
            !is_attachment_record(&spilled_text),
            "spilled >64 KiB text/HTML must not be classified as a binary attachment"
        );
        assert_eq!(record_attachment_bytes(&spilled_text), None);
        assert!(evaluate_remote_clipboard_policy(text_only, &spilled_text).should_apply());
        let tiny_limit = ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::SizeLimit,
            limit_bytes: 1024,
        };
        assert!(evaluate_remote_clipboard_policy(tiny_limit, &spilled_text).should_apply());
        assert!(!evaluate_remote_clipboard_policy(off, &spilled_text).should_apply());

        // Revision guard checks
        let mut poller = MacosPollerState::new(10, 3);
        // Unpolled changeCount jump (11 != 10) blocks before preparing remote text/blobs
        assert!(poller
            .can_accept_remote_paste(11, HlcTimestamp::new(3000, 0, dev_remote))
            .is_err());
        // Local capture at HLC 4000 blocks older remote paste (3000)
        poller.record_local_capture(11, HlcTimestamp::new(4000, 0, dev_local));
        assert!(poller
            .can_accept_remote_paste(11, HlcTimestamp::new(3000, 0, dev_remote))
            .is_err());
        // Newer remote paste (5000) accepted at baseline 11
        assert!(poller
            .can_accept_remote_paste(11, HlcTimestamp::new(5000, 0, dev_remote))
            .is_ok());
        // Local changeCount moved to 12 mid-flight -> commit blocked before clearContents()
        assert!(poller
            .can_commit_remote_paste(11, 12, HlcTimestamp::new(5000, 0, dev_remote))
            .is_err());
        // Self-write changeCount 12 allows newer remote paste (6000)
        poller.record_remote_applied(12, HlcTimestamp::new(5000, 0, dev_remote));
        assert!(poller
            .can_commit_remote_paste(11, 12, HlcTimestamp::new(6000, 0, dev_remote))
            .is_ok());
    }

    #[test]
    fn poller_baseline_does_not_block_behind_skewed_remote_peer() {
        use unisync_protocol::DeviceId;

        let dev_remote = DeviceId::from_ed25519_pub(&[9u8; 32]);
        let mut poller = MacosPollerState::new(-1, 3);
        // Re-enabling automatic sync baselines changeCount=42 without wall-clock watermark
        poller.record_baseline(42);
        assert!(!poller.should_poll(42));
        // A remote peer whose clock is 10 seconds behind local time is still accepted
        assert!(poller
            .can_accept_remote_paste(42, HlcTimestamp::new(1_000, 0, dev_remote))
            .is_ok());
        assert!(poller
            .can_commit_remote_paste(42, 42, HlcTimestamp::new(1_000, 0, dev_remote))
            .is_ok());
    }

    #[test]
    fn groups_manifest_preserving_directory_hierarchy_and_empty_dirs() {
        let manifest = vec![
            FileEntry {
                relative_path: "project".into(),
                size_bytes: 0,
                blake3: [0; 32],
                is_dir: true,
                unix_mode: None,
            },
            FileEntry {
                relative_path: "project/src/lib.rs".into(),
                size_bytes: 120,
                blake3: [1; 32],
                is_dir: false,
                unix_mode: Some(0o644),
            },
            FileEntry {
                relative_path: "project/empty_subdir".into(),
                size_bytes: 0,
                blake3: [0; 32],
                is_dir: true,
                unix_mode: None,
            },
            FileEntry {
                relative_path: "README.md".into(),
                size_bytes: 42,
                blake3: [2; 32],
                is_dir: false,
                unix_mode: None,
            },
        ];

        let roots = group_manifest_by_top_level_roots(&manifest).expect("group roots");
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0].0, "project");
        assert_eq!(roots[0].1.len(), 3);
        assert!(roots[0]
            .1
            .iter()
            .any(|e| e.relative_path == "project/empty_subdir" && e.is_dir));
        assert_eq!(roots[1].0, "README.md");
        assert_eq!(roots[1].1.len(), 1);

        // Single empty directory bundle is preserved cleanly
        let empty_only = vec![FileEntry {
            relative_path: "empty-folder".into(),
            size_bytes: 0,
            blake3: [0; 32],
            is_dir: true,
            unix_mode: None,
        }];
        let empty_roots = group_manifest_by_top_level_roots(&empty_only).expect("empty dir root");
        assert_eq!(empty_roots.len(), 1);
        assert_eq!(empty_roots[0].0, "empty-folder");

        // HEIC/WebP/GIF advertised UTIs are recognized as capturable payloads
        for uti in [
            "public.heic",
            "public.heif",
            "org.webmproject.webp",
            "com.compuserve.gif",
        ] {
            assert!(advertised_has_capturable_payload(&[uti.to_string()]));
        }
    }
}
