//! Receiving-device clipboard auto-paste & attachment download policy and local revision guards
//! for Windows (`WindowsClipboardService`).
//!
//! Pure-Rust and cross-platform so every policy mode, size boundary, and local-sequence race
//! regression runs deterministically without touching the host Win32 clipboard.

use unisync_core::UniSyncEngine;
pub use unisync_protocol::{ClipboardDownloadMode, ClipboardDownloadPolicy};
use unisync_protocol::{HlcTimestamp, PasteRecord};

/// Outcome of evaluating the receiving-device policy against an incoming remote clipboard item.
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
/// text, link, rich text, or color).
pub fn is_attachment_record(record: &PasteRecord) -> bool {
    record.primary_type.is_media_or_file()
        || record
            .representations
            .iter()
            .any(|rep| rep.rep_type.is_media_or_file())
}

/// Computes the total attachment bytes for a copied clipboard record, or `None` for ordinary
/// text/link/rich-text/color items with no binary media/file attachments (even when large
/// text/HTML/RTF representations are spilled to `blob_ref`).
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

/// Pure policy evaluation helper against a `ClipboardDownloadPolicy`.
pub fn evaluate_remote_clipboard_policy(
    policy: ClipboardDownloadPolicy,
    record: &PasteRecord,
) -> RemotePastePolicyDecision {
    if record.otp_info.is_some() {
        return RemotePastePolicyDecision::HistoryOnly {
            reason: "otp_handled_by_dedicated_worker",
        };
    }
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

/// Evaluates whether `record` may be automatically downloaded and applied to the Windows OS
/// clipboard using the live `UniSyncEngine` policy (`engine.clipboard_download_policy()` and
/// `engine.can_auto_download_clipboard(record)`).
pub fn evaluate_engine_remote_clipboard_policy(
    engine: &UniSyncEngine,
    record: &PasteRecord,
) -> RemotePastePolicyDecision {
    if record.otp_info.is_some() {
        return RemotePastePolicyDecision::HistoryOnly {
            reason: "otp_handled_by_dedicated_worker",
        };
    }
    if is_attachment_record(record) {
        if engine.can_auto_download_clipboard(record) {
            RemotePastePolicyDecision::ApplyToClipboard
        } else {
            let mode = engine.clipboard_download_policy().effective.mode;
            let reason = match mode {
                ClipboardDownloadMode::Off => "policy_off",
                ClipboardDownloadMode::TextOnly => "policy_text_only_forbids_attachments",
                ClipboardDownloadMode::SizeLimit => "policy_attachment_exceeds_size_limit",
            };
            RemotePastePolicyDecision::HistoryOnly { reason }
        }
    } else if engine.clipboard_download_policy().effective.allows_text() {
        RemotePastePolicyDecision::ApplyToClipboard
    } else {
        RemotePastePolicyDecision::HistoryOnly {
            reason: "policy_off",
        }
    }
}

/// Tracks local clipboard revisions & applied remote HLCs so passive remote pastes never
/// overwrite a newer local copy or an unprocessed Win32 clipboard sequence change.
#[derive(Debug, Default, Clone)]
pub struct WindowsRemoteRevisionState {
    latest_local_hlc: Option<HlcTimestamp>,
    last_applied_remote_hlc: Option<HlcTimestamp>,
    last_passive_remote_seq: Option<u32>,
    last_ignored_local_change_ms: Option<u64>,
}

impl WindowsRemoteRevisionState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the HLC of a newly captured local clipboard item.
    pub fn note_local_capture(&mut self, hlc: HlcTimestamp) {
        if self.latest_local_hlc.is_none_or(|prev| hlc > prev) {
            self.latest_local_hlc = Some(hlc);
        }
    }

    /// Records a local clipboard change that was intentionally not captured (e.g. password
    /// manager concealed copy) so older/stale remote items cannot clobber it.
    pub fn note_ignored_local_change(&mut self, observed_at_ms: u64) {
        if self
            .last_ignored_local_change_ms
            .is_none_or(|prev| observed_at_ms > prev)
        {
            self.last_ignored_local_change_ms = Some(observed_at_ms);
        }
    }

    /// Records the HLC of a remote item that was successfully written to the OS clipboard.
    pub fn note_remote_applied(&mut self, hlc: HlcTimestamp, seq: Option<u32>) {
        self.last_passive_remote_seq = seq;
        if self.last_applied_remote_hlc.is_none_or(|prev| hlc > prev) {
            self.last_applied_remote_hlc = Some(hlc);
        }
    }

    pub fn note_explicit_write(&mut self, observed_at_ms: u64) {
        self.last_passive_remote_seq = None;
        self.note_ignored_local_change(observed_at_ms);
    }

    pub fn latest_local_hlc(&self) -> Option<HlcTimestamp> {
        self.latest_local_hlc
    }

    /// Pre-prepare check executed BEFORE collecting/preparing remote text or pulling blobs.
    pub fn can_accept_remote_paste(
        &self,
        current_seq: u32,
        committed_seq: Option<u32>,
        has_pending_or_in_flight: bool,
        has_origin_marker: bool,
        record_hlc: HlcTimestamp,
    ) -> Result<(), &'static str> {
        if has_pending_or_in_flight {
            return Err("local_clipboard_capture_in_flight");
        }
        if committed_seq.is_some_and(|committed| committed != current_seq) && !has_origin_marker {
            return Err("newer_unprocessed_local_clipboard_sequence");
        }
        if self.latest_local_hlc.is_some_and(|local| local > record_hlc) {
            return Err("newer_local_paste_exists");
        }
        if self
            .last_ignored_local_change_ms
            .is_some_and(|ignored_ms| record_hlc.physical_ms < ignored_ms)
        {
            return Err("newer_ignored_local_clipboard_change");
        }
        if self
            .last_applied_remote_hlc
            .is_some_and(|applied| applied > record_hlc)
        {
            return Err("newer_remote_paste_already_applied");
        }
        Ok(())
    }

    /// Final atomic guard executed right BEFORE `EmptyClipboard()` on the Win32 HWND thread.
    pub fn can_commit_remote_paste(
        &self,
        baseline_seq: u32,
        current_seq: u32,
        has_pending_or_in_flight: bool,
        record_hlc: HlcTimestamp,
    ) -> Result<(), &'static str> {
        if has_pending_or_in_flight {
            return Err("local_clipboard_capture_in_flight");
        }
        if current_seq != baseline_seq && self.last_passive_remote_seq != Some(current_seq) {
            return Err("local_clipboard_sequence_changed_before_write");
        }
        if self.latest_local_hlc.is_some_and(|local| local > record_hlc) {
            return Err("newer_local_paste_exists");
        }
        if self
            .last_ignored_local_change_ms
            .is_some_and(|ignored_ms| record_hlc.physical_ms < ignored_ms)
        {
            return Err("newer_ignored_local_clipboard_change");
        }
        if self
            .last_applied_remote_hlc
            .is_some_and(|applied| applied > record_hlc)
        {
            return Err("newer_remote_paste_already_applied");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_protocol::{
        BlobRef, DeviceId, FileEntry, PasteRepresentation, PasteType, PlatformKind,
    };
    use uuid::Uuid;

    const MIB: u64 = 1024 * 1024;
    const OFF: ClipboardDownloadPolicy = ClipboardDownloadPolicy {
        mode: ClipboardDownloadMode::Off,
        limit_bytes: 0,
    };
    const TEXT_ONLY: ClipboardDownloadPolicy = ClipboardDownloadPolicy {
        mode: ClipboardDownloadMode::TextOnly,
        limit_bytes: 0,
    };

    fn size_limit(limit_bytes: u64) -> ClipboardDownloadPolicy {
        ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::SizeLimit,
            limit_bytes,
        }
    }

    fn dev(seed: u8) -> DeviceId {
        DeviceId::from_ed25519_pub(&[seed; 32])
    }

    fn make_text_record(ms: u64, primary_type: PasteType) -> PasteRecord {
        let d = dev(1);
        let hlc = HlcTimestamp::new(ms, 0, d);
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: d,
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type,
            content_hash: [1; 32],
            representations: vec![PasteRepresentation {
                rep_type: primary_type,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(b"hello world".to_vec()),
                blob_ref: None,
                size_bytes: 11,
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
            total_size_bytes: 11,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        }
    }

    fn make_image_record(ms: u64, size_bytes: u64) -> PasteRecord {
        let d = dev(2);
        let hlc = HlcTimestamp::new(ms, 0, d);
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: d,
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: PasteType::Image,
            content_hash: [2; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Image,
                mime_type: "image/png".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: [2; 32],
                    total_size_bytes: size_bytes,
                    file_name: Some("photo.png".into()),
                    image_width: Some(100),
                    image_height: Some(100),
                    thumbnail_bytes: None,
                    file_manifest: Vec::new(),
                }),
                size_bytes,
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
            total_size_bytes: size_bytes,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        }
    }

    fn make_file_bundle_record(ms: u64, sizes: &[u64]) -> PasteRecord {
        let d = dev(3);
        let hlc = HlcTimestamp::new(ms, 0, d);
        let total: u64 = sizes.iter().sum();
        let manifest = sizes
            .iter()
            .enumerate()
            .map(|(idx, &size)| FileEntry {
                relative_path: format!("file-{idx}.bin"),
                size_bytes: size,
                blake3: [idx as u8; 32],
                is_dir: false,
                unix_mode: None,
            })
            .collect();
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: d,
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: PasteType::File,
            content_hash: [3; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::File,
                mime_type: "application/octet-stream".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: [3; 32],
                    total_size_bytes: total,
                    file_name: Some("bundle".into()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: manifest,
                }),
                size_bytes: total,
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
            total_size_bytes: total,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        }
    }

    #[test]
    fn policy_modes_enforce_off_text_only_and_exact_total_attachment_boundaries() {
        assert_eq!(
            ClipboardDownloadPolicy::for_platform(PlatformKind::Windows),
            size_limit(100 * MIB)
        );
        let text = make_text_record(1000, PasteType::Text);
        let url = make_text_record(1001, PasteType::Url);
        let html = make_text_record(1002, PasteType::Html);
        let img_exact = make_image_record(1003, 10 * MIB);
        let img_over = make_image_record(1004, 10 * MIB + 1);
        let bundle_ok = make_file_bundle_record(1005, &[4 * MIB, 6 * MIB]);
        let bundle_over = make_file_bundle_record(1006, &[4 * MIB, 6 * MIB + 1]);

        assert!(!evaluate_remote_clipboard_policy(OFF, &text).should_apply());
        assert!(!evaluate_remote_clipboard_policy(OFF, &url).should_apply());
        assert!(!evaluate_remote_clipboard_policy(OFF, &img_exact).should_apply());
        assert!(!evaluate_remote_clipboard_policy(OFF, &bundle_ok).should_apply());

        assert!(evaluate_remote_clipboard_policy(TEXT_ONLY, &text).should_apply());
        assert!(evaluate_remote_clipboard_policy(TEXT_ONLY, &url).should_apply());
        assert!(evaluate_remote_clipboard_policy(TEXT_ONLY, &html).should_apply());
        assert!(!evaluate_remote_clipboard_policy(TEXT_ONLY, &img_exact).should_apply());
        assert!(!evaluate_remote_clipboard_policy(TEXT_ONLY, &bundle_ok).should_apply());

        let cap = size_limit(10 * MIB);
        assert!(evaluate_remote_clipboard_policy(cap, &text).should_apply());
        assert!(evaluate_remote_clipboard_policy(cap, &img_exact).should_apply());
        assert!(!evaluate_remote_clipboard_policy(cap, &img_over).should_apply());
        assert!(evaluate_remote_clipboard_policy(cap, &bundle_ok).should_apply());
        assert!(!evaluate_remote_clipboard_policy(cap, &bundle_over).should_apply());

        // Invalid SizeLimit(0) fails closed
        let zero_cap = size_limit(0);
        assert!(!evaluate_remote_clipboard_policy(zero_cap, &text).should_apply());
        assert!(!evaluate_remote_clipboard_policy(zero_cap, &make_image_record(1007, 0)).should_apply());
    }

    #[test]
    fn revision_guard_blocks_stale_remote_and_mid_flight_local_sequence_races() {
        let mut rev = WindowsRemoteRevisionState::new();
        let remote_t1 = HlcTimestamp::new(1_000, 0, dev(2));
        let local_t2 = HlcTimestamp::new(2_000, 0, dev(1));
        let remote_t3 = HlcTimestamp::new(3_000, 0, dev(2));

        assert!(rev
            .can_accept_remote_paste(50, Some(50), true, false, remote_t3)
            .is_err());
        assert!(rev
            .can_accept_remote_paste(51, Some(50), false, false, remote_t3)
            .is_err());

        rev.note_local_capture(local_t2);
        assert!(rev
            .can_accept_remote_paste(51, Some(51), false, false, remote_t1)
            .is_err());

        assert!(rev
            .can_accept_remote_paste(51, Some(51), false, false, remote_t3)
            .is_ok());

        assert!(rev
            .can_commit_remote_paste(51, 52, false, remote_t3)
            .is_err());

        rev.note_remote_applied(HlcTimestamp::new(2_500, 0, dev(2)), Some(52));
        assert!(rev
            .can_commit_remote_paste(51, 52, false, remote_t3)
            .is_ok());
        rev.note_remote_applied(remote_t3, None);

        let remote_t2_5 = HlcTimestamp::new(2_500, 0, dev(2));
        assert!(rev
            .can_accept_remote_paste(52, Some(52), false, true, remote_t2_5)
            .is_err());

        rev.note_ignored_local_change(4_000);
        assert!(rev
            .can_accept_remote_paste(53, Some(53), false, false, remote_t3)
            .is_err());
        let remote_t5 = HlcTimestamp::new(5_000, 0, dev(2));
        assert!(rev
            .can_accept_remote_paste(53, Some(53), false, false, remote_t5)
            .is_ok());
    }

    #[test]
    fn passive_remote_burst_applies_the_latest_clip_but_an_explicit_copy_wins() {
        let mut revision = WindowsRemoteRevisionState::new();
        let a = HlcTimestamp::new(2000, 0, dev(2));
        let b = HlcTimestamp::new(2001, 0, dev(2));

        assert_eq!(revision.can_accept_remote_paste(51, Some(51), false, false, a), Ok(()));
        assert_eq!(revision.can_accept_remote_paste(51, Some(51), false, false, b), Ok(()));
        assert_eq!(revision.can_commit_remote_paste(51, 51, false, a), Ok(()));
        revision.note_remote_applied(a, Some(52));
        assert_eq!(revision.can_commit_remote_paste(51, 52, false, b), Ok(()));
        assert!(revision.can_commit_remote_paste(51, 53, false, b).is_err());
        revision.note_explicit_write(2_002);
        assert!(revision.can_commit_remote_paste(51, 52, false, b).is_err());
        assert!(revision.can_accept_remote_paste(53, Some(53), false, true, b).is_err());
        assert!(revision.can_accept_remote_paste(53, Some(53), false, true, HlcTimestamp::new(2_003, 0, dev(2))).is_ok());
    }

    #[test]
    fn exhausted_contention_settled_seq_prevents_permanent_remote_sync_wedge() {
        use crate::retry::{AttemptOutcome, NextRetryStep, WindowsRevisionTracker};

        let mut tracker = WindowsRevisionTracker::new(10, 1);
        let mut rev = WindowsRemoteRevisionState::new();

        assert!(tracker.begin_update(11));
        assert!(matches!(
            tracker.finish_attempt(11, 0, AttemptOutcome::TransientContention),
            NextRetryStep::RetrySameRevision { seq: 11, next_attempt: 1, .. }
        ));
        assert_eq!(
            tracker.finish_attempt(11, 1, AttemptOutcome::TransientContention),
            NextRetryStep::Exhausted
        );
        rev.note_ignored_local_change(4_000);

        // Older remote paste (< 4_000ms) is still blocked so contended local copy isn't clobbered.
        let older_remote = HlcTimestamp::new(3_000, 0, dev(2));
        assert!(rev
            .can_accept_remote_paste(
                11,
                tracker.settled_seq(),
                tracker.has_pending_or_in_flight(),
                false,
                older_remote,
            )
            .is_err());

        // Newer remote paste (> 4_000ms) MUST succeed instead of wedging forever on seq 11!
        let newer_remote = HlcTimestamp::new(5_000, 0, dev(2));
        assert!(rev
            .can_accept_remote_paste(
                11,
                tracker.settled_seq(),
                tracker.has_pending_or_in_flight(),
                false,
                newer_remote,
            )
            .is_ok());
    }

    #[test]
    fn spilled_large_text_with_blob_ref_is_not_classified_as_attachment() {
        let mut spilled_text = make_text_record(1_000, PasteType::Text);
        spilled_text.total_size_bytes = 96 * 1024;
        spilled_text.representations[0].size_bytes = 96 * 1024;
        spilled_text.representations[0].blob_ref = Some(BlobRef {
            blob_hash: [0xAB; 32],
            total_size_bytes: 96 * 1024,
            file_name: None,
            image_width: None,
            image_height: None,
            thumbnail_bytes: None,
            file_manifest: Vec::new(),
        });

        assert!(!is_attachment_record(&spilled_text));
        assert_eq!(record_attachment_bytes(&spilled_text), None);
        assert_eq!(
            evaluate_remote_clipboard_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::TextOnly,
                    limit_bytes: 0,
                },
                &spilled_text
            ),
            RemotePastePolicyDecision::ApplyToClipboard
        );
        assert_eq!(
            evaluate_remote_clipboard_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::SizeLimit,
                    limit_bytes: 10 * 1024,
                },
                &spilled_text
            ),
            RemotePastePolicyDecision::ApplyToClipboard
        );
        assert_eq!(
            evaluate_remote_clipboard_policy(
                ClipboardDownloadPolicy {
                    mode: ClipboardDownloadMode::Off,
                    limit_bytes: 0,
                },
                &spilled_text
            ),
            RemotePastePolicyDecision::HistoryOnly {
                reason: "policy_off"
            }
        );
    }

    #[test]
    fn replicated_otp_items_are_skipped_by_passive_remote_policy_while_normal_text_passes() {
        use unisync_protocol::{OtpChannel, OtpInfo};

        let normal_text = make_text_record(2_000, PasteType::Text);
        let mut otp_record = make_text_record(2_001, PasteType::Text);
        otp_record.representations[0].inline_data = Some(b"482910".to_vec());
        otp_record.representations[0].size_bytes = 6;
        otp_record.total_size_bytes = 6;
        otp_record.otp_info = Some(OtpInfo {
            code: "482910".into(),
            normalized_code: "482910".into(),
            service_name: Some("GitHub".into()),
            domain_hint: Some("github.com".into()),
            channel: OtpChannel::Notification,
            sender_label: Some("GitHub".into()),
            confidence: 95,
            consumed_at_ms: None,
            badge_expires_at_ms: None,
        });

        let win_default = ClipboardDownloadPolicy::for_platform(PlatformKind::Windows);
        for policy in [OFF, TEXT_ONLY, win_default] {
            assert_eq!(
                evaluate_remote_clipboard_policy(policy, &otp_record),
                RemotePastePolicyDecision::HistoryOnly {
                    reason: "otp_handled_by_dedicated_worker"
                },
                "passive remote policy must always defer replicated OTP items to the Desktop OTP worker"
            );
        }
        assert_eq!(
            evaluate_remote_clipboard_policy(TEXT_ONLY, &normal_text),
            RemotePastePolicyDecision::ApplyToClipboard
        );
        assert_eq!(
            evaluate_remote_clipboard_policy(win_default, &normal_text),
            RemotePastePolicyDecision::ApplyToClipboard
        );
    }
}
