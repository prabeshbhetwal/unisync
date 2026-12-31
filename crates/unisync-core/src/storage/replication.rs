mod browser;
mod legacy_blobs;
mod live;

pub(super) use live::replace_live_offers;

use super::{update_cursor, write_paste_row, Storage, StorageError};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::Serialize;
use unisync_protocol::{
    CircleId, DeviceId, HlcTimestamp, PasteMutation, PasteRecord, PasteRepresentation, PasteType,
    PlatformKind, ReplicaDeleteNotice, ReplicaState, SharingScope, SpaceId,
};
use uuid::Uuid;

#[derive(Clone, Copy)]
enum MutationGuard {
    Delete { unconfirmed: bool, space: Option<SpaceId>, at_ms: i64 },
    Undo { revision: HlcTimestamp, space: Option<SpaceId> },
}

/// Restrict the candidate set before LIMIT. Grants are a snapshot for
/// pagination only. Every send still rechecks the live grant and role.
pub(crate) struct ReplicaAudience {
    pub mask: u8,
    pub grants: Vec<Uuid>,
}

impl ReplicaAudience {
    #[cfg(test)]
    pub(crate) fn all() -> Self {
        Self {
            mask: unisync_protocol::SPACE_MASK_DUAL,
            grants: vec![],
        }
    }

    fn grant_ids(&self) -> String {
        serde_json::to_string(&self.grants).expect("UUID list")
    }
}

// 0.8.0 stamps the Personal projection at the base clock and adds an expiry.
// Re-copying advances only the base, possibly on both sides of the bridge.
// An intermediate timestamp on an expiring OTP can also be an ordinary move.
fn legacy_work_bridge(state: &ReplicaState) -> bool {
    state.base.expires_at_ms.is_some()
        && state.mutations.iter().any(|m| {
            matches!(m,
                PasteMutation::SetSpace { space_id: SpaceId::Personal, hlc, .. }
                    if *hlc == state.base.created_hlc
                        || *hlc == state.base.updated_hlc
                        || (state.base.otp_info.is_none() && *hlc < state.base.updated_hlc)
            )
        })
}

pub(super) fn backfill_received_bridges(tx: &Transaction<'_>) -> Result<(), StorageError> {
    let mut stmt = tx.prepare(
        "SELECT p.id, s.state_cbor FROM paste_items p JOIN replica_state s ON s.item_id = p.id
         WHERE p.space_id = 0 AND p.received_bridge = 0 AND p.expires_at_ms IS NOT NULL",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let Ok(state) = decode::<ReplicaState>(&row.get::<_, Vec<u8>>(1)?) else {
            tracing::warn!("could not migrate one clipboard bridge record");
            continue;
        };
        if legacy_work_bridge(&state) {
            tx.execute(
                "UPDATE paste_items SET received_bridge = 1, is_bridged = 1 WHERE id = ?1",
                [row.get::<_, String>(0)?],
            )?;
            live::clear_live_offers(tx, state.base.id)?;
        }
    }
    Ok(())
}

/// Also bounds the JSON encoding of an encrypted mailbox envelope.
pub(crate) const MAX_REPLICA_BYTES: usize = 256 * 1024;
const MAX_BASE_BYTES: usize = 128 * 1024;
/// Wait 12 hours before re-uploading an identical un-ACKed replica digest to the offline relay.
const MAILBOX_REUPLOAD_INTERVAL_MS: u64 = 12 * 60 * 60 * 1_000;

pub(crate) type AcceptedReplica = (Option<(PasteRecord, bool)>, [u8; 32]);

fn validate_mutation_size(mutation: &PasteMutation, encoded_size: usize) -> Result<(), StorageError> {
    let (field, limit) = match mutation {
        PasteMutation::EditText { .. } => ("clipboard text edit", 64 * 1024),
        PasteMutation::SetTags { .. } => ("clipboard tags", 16 * 1024),
        PasteMutation::SetOcrText { .. } => ("clipboard OCR text", 16 * 1024),
        _ => ("clipboard mutation", 4 * 1024),
    };
    if encoded_size > limit {
        return Err(StorageError::MutationTooLarge { field, limit });
    }
    Ok(())
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, StorageError> {
    let mut bytes = Vec::new();
    ciborium::into_writer(value, &mut bytes).map_err(|e| StorageError::Cbor(e.to_string()))?;
    Ok(bytes)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, StorageError> {
    ciborium::from_reader(bytes).map_err(|e| StorageError::Cbor(e.to_string()))
}

pub(super) fn wins<T: Serialize>(
    incoming_hlc: HlcTimestamp,
    incoming: &T,
    existing_hlc: HlcTimestamp,
    existing: &T,
) -> Result<bool, StorageError> {
    if incoming_hlc == existing_hlc {
        return Ok(blake3::hash(&encode(incoming)?).as_bytes()
            > blake3::hash(&encode(existing)?).as_bytes());
    }
    Ok(incoming_hlc > existing_hlc)
}

/// Copy time merges independently of metadata. Omit it from the tie-break
/// shared with peers that predate the field.
pub(super) fn base_wins(
    incoming: &PasteRecord,
    existing: &PasteRecord,
) -> Result<bool, StorageError> {
    if incoming.updated_hlc != existing.updated_hlc {
        return Ok(incoming.updated_hlc > existing.updated_hlc);
    }
    let mut incoming = incoming.clone();
    let mut existing = existing.clone();
    incoming.copied_hlc = None;
    existing.copied_hlc = None;
    wins(incoming.updated_hlc, &incoming, existing.updated_hlc, &existing)
}

pub(super) fn scope_value(scope: SharingScope) -> i64 {
    match scope {
        SharingScope::Local => 0,
        SharingScope::NonApple => 1,
        SharingScope::Circle => 2,
    }
}

fn field(mutation: &PasteMutation) -> i64 {
    match mutation {
        PasteMutation::Delete { .. } | PasteMutation::Restore { .. } => 0,
        PasteMutation::SetPinned { .. } => 1,
        PasteMutation::SetTags { .. } => 2,
        PasteMutation::EditText { .. } => 3,
        PasteMutation::SetOcrText { .. } => 4,
        PasteMutation::SetUrlTitle { .. } => 5,
        PasteMutation::ConsumeOtp { .. } => 6,
        PasteMutation::DismissOtp { .. } => 7,
        PasteMutation::SetSpace { .. } => 8,
    }
}

fn merge_mutation(
    mutations: &mut Vec<PasteMutation>,
    mutation: &PasteMutation,
) -> Result<bool, StorageError> {
    match mutations.binary_search_by_key(&field(mutation), field) {
        Ok(index) => {
            let existing = &mut mutations[index];
            if !wins(mutation.hlc(), mutation, existing.hlc(), existing)? {
                return Ok(false);
            }
            *existing = mutation.clone();
        }
        Err(index) => mutations.insert(index, mutation.clone()),
    }
    Ok(true)
}

fn set_text_representation(rec: &mut PasteRecord, kind: PasteType, mime_type: &str, data: &[u8]) {
    let representation = PasteRepresentation {
        rep_type: kind,
        mime_type: mime_type.into(),
        inline_data: Some(data.to_vec()),
        blob_ref: None,
        size_bytes: data.len() as u64,
    };
    if let Some(existing) = rec.representations.iter_mut().find(|rep| {
        rep.rep_type == kind
            || (kind == PasteType::Text
                && matches!(rep.rep_type, PasteType::Url | PasteType::Color))
    }) {
        *existing = representation;
    } else {
        rec.representations.push(representation);
    }
}

fn apply(rec: &mut PasteRecord, mutation: &PasteMutation) {
    match mutation {
        PasteMutation::Delete { .. } => rec.is_deleted = true,
        PasteMutation::Restore { .. } => rec.is_deleted = false,
        PasteMutation::SetPinned { pinned, .. } => rec.is_pinned = *pinned,
        PasteMutation::SetTags { tags, .. } => rec.tags = tags.clone(),
        PasteMutation::EditText {
            new_text, new_html, ..
        } => {
            if rec.otp_info.as_ref().is_some_and(|otp| {
                new_html.is_some() || new_text.trim() != otp.code
            }) {
                rec.otp_info = None;
                rec.expires_at_ms = None;
            }
            rec.representations
                .retain(|rep| !matches!(rep.rep_type, PasteType::Html | PasteType::Rtf));
            set_text_representation(
                rec,
                PasteType::Text,
                "text/plain; charset=utf-8",
                new_text.as_bytes(),
            );
            if let Some(html) = new_html {
                set_text_representation(rec, PasteType::Html, "text/html", html.as_bytes());
            }
            let (classified_type, is_code, code_lang, color_info) =
                crate::policy::classify_text(new_text);
            rec.primary_type = if new_html.is_some() && classified_type == PasteType::Text {
                PasteType::Html
            } else {
                classified_type
            };
            rec.is_code_snippet = is_code;
            rec.code_language = code_lang;
            rec.color_info = color_info;
            if rec.primary_type != PasteType::Url {
                rec.url_title = None;
            }
            rec.content_hash = super::text_content_hash(
                new_text.as_bytes(),
                new_html
                    .iter()
                    .map(|html| (PasteType::Html, html.as_bytes())),
            );
            rec.total_size_bytes = rec.representations.iter().map(|rep| rep.size_bytes).sum();
        }
        PasteMutation::SetOcrText { ocr_text, .. } => rec.ocr_text = Some(ocr_text.clone()),
        PasteMutation::SetUrlTitle { url_title, .. } => {
            if rec.primary_type == PasteType::Url {
                rec.url_title = Some(url_title.clone());
            }
        }
        PasteMutation::ConsumeOtp { consumed_at_ms, .. } => {
            if let Some(otp) = rec.otp_info.as_mut() {
                otp.consumed_at_ms = Some(
                    otp.consumed_at_ms
                        .map_or(*consumed_at_ms, |prev| prev.max(*consumed_at_ms)),
                );
            }
        }
        PasteMutation::DismissOtp { .. } => {
            rec.otp_info = None;
            rec.expires_at_ms = None;
        }
        PasteMutation::SetSpace { .. } => {}
    }
    rec.updated_hlc = rec.updated_hlc.max(mutation.hlc());
}

fn materialize(state: &ReplicaState) -> PasteRecord {
    let mut record = state.base.clone();
    for mutation in &state.mutations {
        apply(&mut record, mutation);
    }
    crate::otp::protect_clipboard_otp(&mut record);
    record
}

fn write_mutated_record(
    tx: &Transaction<'_>, record: &PasteRecord, mutation: &PasteMutation,
) -> Result<(), StorageError> {
    if let PasteMutation::SetSpace { space_id, .. } = mutation {
        super::write_paste_row_with_space(tx, record, &[], Some((*space_id, false)))?;
        tx.execute("UPDATE paste_items SET is_bridged = received_bridge WHERE id = ?1", [record.id.to_string()])?;
        Ok(())
    } else {
        write_paste_row(tx, record, &[])
    }
}

fn record_ack(
    conn: &rusqlite::Connection,
    peer: DeviceId,
    item: Uuid,
    digest: [u8; 32],
) -> Result<(), StorageError> {
    // An ACK for an older revision cannot replace an ACK for the current one.
    conn.execute(
        "INSERT OR REPLACE INTO replica_ack (peer_id, item_id, digest)
         SELECT ?1, item_id, digest FROM replica_state WHERE item_id = ?2 AND digest = ?3",
        params![peer.to_hex(), item.to_string(), digest.as_slice()],
    )?;
    Ok(())
}

fn record_direct_ack(
    tx: &Transaction<'_>, peer: DeviceId, item: Uuid, digest: [u8; 32],
) -> Result<(), StorageError> {
    record_ack(tx, peer, item, digest)?;
    if tx.changes() == 0 {
        // Only a reply matched to our in-flight send proves prior delivery after a racing delete.
        // Save it for tombstone routing without overwriting a newer receipt.
        tx.execute(
            "INSERT OR IGNORE INTO replica_ack (peer_id, item_id, digest)
             SELECT ?1, item_id, ?3 FROM replica_state WHERE item_id = ?2 AND scope > 0
               AND circle_id = (SELECT circle_id FROM circle_state WHERE id = 1)",
            params![peer.to_hex(), item.to_string(), digest.as_slice()],
        )?;
    }
    Ok(())
}

pub(super) fn replica_state(
    tx: &Transaction<'_>,
    id: Uuid,
) -> Result<Option<ReplicaState>, StorageError> {
    let raw: Option<Vec<u8>> = tx
        .query_row(
            "SELECT s.state_cbor FROM replica_state s
             JOIN paste_items p ON p.id = s.item_id WHERE s.item_id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    raw.as_deref().map(decode).transpose()
}

/// Retire only an untouched frame from this device. Keep a different clip ID
/// for the next image because receivers cache immutable blobs by clip ID.
pub(super) fn retire_screenshot(
    tx: &Transaction<'_>,
    previous: Uuid,
    next: &PasteRecord,
    scope: SharingScope,
    space: i64,
) -> Result<Option<PasteMutation>, StorageError> {
    let Some(mut state) = replica_state(tx, previous)? else {
        return Ok(None);
    };
    let old = &state.base;
    if old.id == next.id
        || old.origin_device_id != next.origin_device_id
        || old.primary_type != PasteType::Image
        || next.primary_type != PasteType::Image
        || old.source_app_name.as_deref() != Some("Screenshot")
        || old.source_app_name != next.source_app_name
        || old.updated_hlc >= next.updated_hlc
        || old.copied_hlc.is_some()
        || state.scope != scope
        || state.mutations.iter().any(|m| {
            !matches!(m, PasteMutation::SetSpace { space_id: SpaceId::Work, hlc, .. }
                if *hlc == old.updated_hlc)
        })
    {
        return Ok(None);
    }
    let untouched: bool = tx.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM paste_items p JOIN replica_state s ON s.item_id = p.id
            WHERE p.id = ?1 AND p.space_id = ?2 AND p.is_bridged = 0 AND p.received_bridge = 0
              AND p.is_pinned = 0 AND p.is_deleted = 0 AND p.local_only_deleted = 0
              AND (s.scope = 0 OR s.circle_id = COALESCE((SELECT circle_id FROM circle_state WHERE id = 1), ''))
              AND NOT EXISTS (SELECT 1 FROM item_tags WHERE item_id = p.id)
              AND NOT EXISTS (SELECT 1 FROM clipboard_descriptions WHERE item_id = p.id)
              AND NOT EXISTS (SELECT 1 FROM clipboard_downloads WHERE item_id = p.id AND kept_offline = 1)
              AND NOT EXISTS (SELECT 1 FROM team_staged_clips WHERE item_id = p.id)
        )",
        params![previous.to_string(), space],
        |row| row.get(0),
    )?;
    if !untouched {
        return Ok(None);
    }
    let deletion = PasteMutation::Delete {
        item_id: previous,
        hlc: next.updated_hlc,
    };
    merge_mutation(&mut state.mutations, &deletion)?;
    save_state(tx, &state)?;
    live::clear_live_offers(tx, previous)?;
    write_mutated_record(tx, &materialize(&state), &deletion)?;
    Ok(Some(deletion))
}

pub(super) fn prune_evicted_replicas(tx: &Transaction<'_>) -> Result<(), StorageError> {
    // Backfill may replace an evicted clip only with a later revision.
    {
        let mut query = tx.prepare(
            "SELECT item_id, state_cbor FROM replica_state s WHERE s.scope > 0
             AND NOT EXISTS (SELECT 1 FROM paste_items p WHERE p.id = s.item_id)",
        )?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let bytes: Vec<u8> = row.get(1)?;
            tx.execute("INSERT OR IGNORE INTO replica_evictions VALUES (?1)", [&id])?;
            if let Ok(state) = decode::<ReplicaState>(&bytes) {
                let revision = replica_revision(&state);
                tx.execute("INSERT OR REPLACE INTO replica_eviction_revisions VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, revision.physical_ms as i64, revision.logical, revision.node_id.to_hex(),
                        state.base.origin_device_id.to_hex(), encode(&state.base.created_hlc)?])?;
            }
        }
    }
    tx.execute_batch(
        "DELETE FROM replica_state WHERE NOT EXISTS (
             SELECT 1 FROM paste_items p WHERE p.id = replica_state.item_id
         );
         DELETE FROM replica_ack WHERE item_id IN (SELECT item_id FROM replica_evictions);
         DELETE FROM mailbox_upload WHERE item_id IN (SELECT item_id FROM replica_evictions);
         DELETE FROM replica_live_offer WHERE item_id IN (SELECT item_id FROM replica_evictions);
         DELETE FROM browser_relay_offer WHERE item_id IN (SELECT item_id FROM replica_evictions);
         DELETE FROM replica_pending WHERE item_id IN (SELECT item_id FROM replica_evictions);
         DELETE FROM replica_decline WHERE NOT EXISTS (
             SELECT 1 FROM replica_state s WHERE s.item_id = replica_decline.item_id AND s.digest = replica_decline.digest
         );",
    )?;
    Ok(())
}

fn replica_revision(state: &ReplicaState) -> HlcTimestamp {
    state.mutations.iter().map(PasteMutation::hlc).fold(state.base.updated_hlc, HlcTimestamp::max)
}

fn is_scrubbed(base: &PasteRecord) -> bool {
    base.is_deleted && base.content_hash == [0; 32] && base.representations.is_empty()
}

fn retain_tombstone_mutations(state: &mut ReplicaState) {
    state.mutations.retain(|mutation| {
        matches!(mutation, PasteMutation::Delete { .. } | PasteMutation::SetSpace { .. })
    });
}

pub(super) fn promote_base(state: &mut ReplicaState, hlc: HlcTimestamp) -> Result<(), StorageError> {
    state.base.updated_hlc = hlc;
    state.base.copied_hlc = Some(Box::new(hlc));
    merge_mutation(&mut state.mutations, &PasteMutation::Restore { item_id: state.base.id, hlc })?;
    Ok(())
}

pub(super) fn timestamp_after(candidate: HlcTimestamp, previous: HlcTimestamp) -> HlcTimestamp {
    if candidate > previous {
        candidate
    } else if let Some(logical) = previous.logical.checked_add(1) {
        HlcTimestamp::new(previous.physical_ms, logical, candidate.node_id)
    } else {
        HlcTimestamp::new(previous.physical_ms.saturating_add(1), 0, candidate.node_id)
    }
}

pub(super) fn scrub_tombstone(tx: &Transaction<'_>, record: &mut PasteRecord) -> Result<(), StorageError> {
    fn scrub(record: &mut PasteRecord) {
        record.representations.clear();
        record.total_size_bytes = 0;
        record.content_hash = [0; 32];
        record.otp_info = None;
        record.expires_at_ms = None;
        record.tags.clear();
        record.ocr_text = None;
        record.url_title = None;
        record.source_app_id = None;
        record.source_app_name = None;
        record.color_info = None;
        record.code_language = None;
    }
    scrub(record);
    if let Some(mut state) = replica_state(tx, record.id)? {
        let item = record.id.to_string();
        let previous_digest: Vec<u8> = tx.query_row(
            "SELECT digest FROM replica_state WHERE item_id = ?1",
            [&item],
            |row| row.get(0),
        )?;
        if let Some(delete) = state.mutations.iter().find(|mutation| matches!(mutation, PasteMutation::Delete { .. })) {
            state.base.updated_hlc = state.base.updated_hlc.max(delete.hlc());
        }
        state.base.is_deleted = true;
        retain_tombstone_mutations(&mut state);
        scrub(&mut state.base);
        save_state(tx, &state)?;
        // Scrubbing removes the payload from an existing deletion revision.
        // Peers that already acknowledged the deletion need no further update.
        tx.execute(
            "UPDATE replica_ack SET digest = (SELECT digest FROM replica_state WHERE item_id = ?1)
             WHERE item_id = ?1 AND digest = ?2",
            params![item, previous_digest],
        )?;
    }
    Ok(())
}

pub(super) fn save_state(tx: &Transaction<'_>, state: &ReplicaState) -> Result<(), StorageError> {
    let bytes = encode(state)?;
    if state.scope != SharingScope::Local
        && (bytes.len() > MAX_REPLICA_BYTES || encode(&state.base)?.len() > MAX_BASE_BYTES)
    {
        return Err(StorageError::Replication(
            "clipboard replication payload exceeds limit".into(),
        ));
    }
    tx.execute(
        "INSERT INTO replica_state (item_id, circle_id, scope, digest, state_cbor)
         VALUES (?1, COALESCE((SELECT circle_id FROM circle_state WHERE id = 1), ''), ?2, ?3, ?4)
         ON CONFLICT(item_id) DO UPDATE SET scope = excluded.scope,
             digest = excluded.digest, state_cbor = excluded.state_cbor",
        params![
            state.base.id.to_string(),
            scope_value(state.scope),
            blake3::hash(&bytes).as_bytes().as_slice(),
            bytes
        ],
    )?;
    Ok(())
}

pub(super) fn apply_pending(
    tx: &Transaction<'_>,
    mut rec: PasteRecord,
) -> Result<PasteRecord, StorageError> {
    let mut query =
        tx.prepare("SELECT mutation_cbor FROM replica_pending WHERE item_id = ?1 ORDER BY field")?;
    let rows = query.query_map([rec.id.to_string()], |row| row.get::<_, Vec<u8>>(0))?;
    let baseline = rec.updated_hlc;
    for row in rows {
        let mutation: PasteMutation = decode(&row?)?;
        if mutation.hlc() >= baseline {
            apply(&mut rec, &mutation);
        }
    }
    Ok(rec)
}

fn merge_pending_for_replica(tx: &Transaction<'_>, state: &mut ReplicaState) -> Result<bool, StorageError> {
    let id = state.base.id.to_string();
    let mut changed = false;
    let mut query = tx.prepare(
        "SELECT p.mutation_cbor, s.platform FROM replica_pending p LEFT JOIN replica_pending_senders s
         ON s.item_id = p.item_id AND s.field = p.field WHERE p.item_id = ?1 ORDER BY p.field",
    )?;
    let mut rows = query.query([&id])?;
    while let Some(row) = rows.next()? {
        let mutation: PasteMutation = decode(&row.get::<_, Vec<u8>>(0)?)?;
        let platform = row.get::<_, Option<u8>>(1)?.and_then(super::platform_from_u8);
        let allowed = state.scope == SharingScope::Circle
            || (state.scope == SharingScope::NonApple && platform.is_some_and(|platform| !platform.is_apple()));
        if allowed && mutation.hlc() >= state.base.created_hlc && !matches!(mutation, PasteMutation::SetSpace { .. }) {
            changed |= merge_mutation(&mut state.mutations, &mutation)?;
        }
    }
    tx.execute("DELETE FROM replica_pending WHERE item_id = ?1", [&id])?;
    Ok(changed)
}

// Use the stored Space, never the shelf's temporary cross-Space grants. Incoming
// bridge copies are temporary as well. Apply the clear to the IDs confirmed by the preview.
const LOCAL_CLEAR_FILTER: &str = "space_id = ?1 AND received_bridge = 0
    AND is_deleted = 0 AND local_only_deleted = 0 AND is_pinned = 0
    AND (expires_at_ms IS NULL OR expires_at_ms > ?2)";

fn stale_clear() -> StorageError {
    StorageError::Replication("Space or clipboard history changed. Review again.".into())
}

fn local_clear_snapshot(
    tx: &Transaction<'_>,
    state: &crate::SpacesState,
    now: i64,
) -> Result<(SpaceId, Vec<Uuid>, String), StorageError> {
    let space = Storage::local_clear_space(state).ok_or_else(stale_clear)?;
    // Another process sharing the vault may have changed the persisted scope.
    let persisted: Option<String> = tx
        .query_row(
            "SELECT value FROM kv_config WHERE key = 'spaces_state_v1'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(raw) = persisted {
        let saved: serde_json::Value = serde_json::from_str(&raw).map_err(|_| stale_clear())?;
        if saved["enabled"] != state.enabled
            || saved["work_safe"] != false
            || saved["active_scope"] != state.active_scope.as_str()
        {
            return Err(stale_clear());
        }
    } else if state.enabled || state.active_scope != crate::SpaceScope::Both {
        return Err(stale_clear());
    }

    // Hash one record at a time, including version, edits and metadata. Only the
    // count, scope and opaque digest leave storage during preview.
    let mut digest = blake3::Hasher::new();
    digest.update(b"unisync-local-clear-v1");
    digest.update(&[state.enabled as u8, space.as_u8()]);
    digest.update(state.active_scope.as_str().as_bytes());
    let mut stmt = tx.prepare(&format!(
        "SELECT id, record_cbor, is_otp != 0 OR otp_normalized_code IS NOT NULL
         FROM paste_items WHERE {LOCAL_CLEAR_FILTER} ORDER BY id"
    ))?;
    let mut rows = stmt.query(params![space.as_u8(), now])?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next()? {
        let id = Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|_| stale_clear())?;
        let value = row.get_ref(1)?;
        let record = value.as_blob().map_err(|_| stale_clear())?;
        if row.get::<_, bool>(2)? {
            let item: PasteRecord = decode(record)?;
            if item.expires_at_ms.is_some()
                || !item.otp_info.is_some_and(|otp| {
                    otp.channel == unisync_protocol::OtpChannel::Clipboard
                        && otp.badge_expires_at_ms.is_some()
                })
            {
                continue;
            }
        }
        digest.update(id.as_bytes());
        digest.update(&(record.len() as u64).to_le_bytes());
        digest.update(record);
        ids.push(id);
    }
    Ok((space, ids, digest.finalize().to_hex().to_string()))
}

impl Storage {
    /// Clearing requires one concrete Space. With Spaces off, only Personal is eligible.
    pub fn local_clear_space(state: &crate::SpacesState) -> Option<SpaceId> {
        if state.work_safe {
            None
        } else if state.enabled {
            state.active_scope.to_space_id()
        } else {
            Some(SpaceId::Personal)
        }
    }

    pub fn preview_clear_unpinned_local(
        &self,
        state: &crate::SpacesState,
    ) -> Result<(SpaceId, usize, String), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let (space, ids, token) = local_clear_snapshot(&tx, state, super::now_unix_ms() as i64)?;
        tx.commit()?;
        Ok((space, ids.len(), token))
    }

    /// The engine holds the Spaces read guard through commit. No replica state
    /// or outbox mutation is created, just as with a single local-only delete.
    pub(crate) fn clear_unpinned_local(
        &self,
        state: &crate::SpacesState,
        token: &str,
        hlc: HlcTimestamp,
    ) -> Result<Vec<Uuid>, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = super::now_unix_ms() as i64;
        let (_, ids, current) = local_clear_snapshot(&tx, state, now)?;
        if ids.is_empty() || current != token {
            return Err(stale_clear());
        }
        // FTS item_id is unindexed. Delete only the confirmed IDs in one scan.
        let selected = serde_json::to_string(&ids).map_err(|_| stale_clear())?;
        tx.execute(
            "DELETE FROM paste_fts WHERE item_id IN (SELECT value FROM json_each(?1))",
            [&selected],
        )?;
        let changed = tx.execute(
            "UPDATE paste_items SET local_only_deleted = 1,
                deleted_at_ms = COALESCE(deleted_at_ms, ?2)
             WHERE id IN (SELECT value FROM json_each(?1))",
            params![selected, now],
        )?;
        if changed != ids.len() {
            return Err(stale_clear());
        }
        for &id in &ids {
            live::clear_live_offers(&tx, id)?;
        }
        update_cursor(&tx, hlc.node_id, hlc)?;
        tx.commit()?;
        Ok(ids)
    }

    pub fn restored_clock(&self, node: DeviceId) -> Result<crate::clock::HlcClock, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let cutoff = crate::clock::now_unix_ms().saturating_add(crate::clock::MAX_REMOTE_CLOCK_DRIFT_MS);
        let max: Option<(i64, i64)> = conn
            .query_row(
                "SELECT max_phys_ms, max_logical FROM peer_cursors
             WHERE max_phys_ms BETWEEN 0 AND ?1 AND max_logical BETWEEN 0 AND 4294967294
             ORDER BY max_phys_ms DESC, max_logical DESC LIMIT 1",
                [cutoff as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(match max {
            Some((physical, logical)) => {
                crate::clock::HlcClock::with_initial(node, physical as u64, logical as u32)
            }
            None => crate::clock::HlcClock::new(node),
        })
    }

    pub(crate) fn apply_mutation_inner(
        &self,
        mutation: &PasteMutation,
        local_only: bool,
        legacy_remote: bool,
    ) -> Result<bool, StorageError> {
        self.apply_mutation_with_peer(mutation, local_only, legacy_remote, None, None, None)
    }

    pub(crate) fn apply_legacy_remote_mutation(
        &self,
        mutation: &PasteMutation,
        peer_platform: PlatformKind,
    ) -> Result<bool, StorageError> {
        self.apply_mutation_with_peer(mutation, false, true, Some(peer_platform), None, None)
    }

    pub(crate) fn delete_for_undo(
        &self,
        mutation: &PasteMutation,
        local_only: bool,
        unconfirmed: bool,
        space: Option<SpaceId>,
        at_ms: i64,
    ) -> Result<bool, StorageError> {
        let guard = MutationGuard::Delete { unconfirmed, space, at_ms };
        self.apply_mutation_with_peer(mutation, local_only, false, None, Some(guard), None)
    }

    pub(crate) fn undo_synced_deletion(
        &self,
        mutation: &PasteMutation,
        revision: HlcTimestamp,
        space: Option<SpaceId>,
    ) -> Result<bool, StorageError> {
        let guard = MutationGuard::Undo { revision, space };
        self.apply_mutation_with_peer(mutation, false, false, None, Some(guard), None)
    }

    /// Never create a record or queue a mutation for an item this device did
    /// not receive. Validate provenance and apply the delete in one transaction.
    pub(crate) fn apply_delete_notice(
        &self, circle: CircleId, notice: &ReplicaDeleteNotice, allowed_spaces: u8,
    ) -> Result<bool, StorageError> {
        if notice.deleted.physical_ms > i64::MAX as u64
            || !crate::spaces::can_sync_space_to_peer(notice.space, allowed_spaces)
        {
            return Ok(false);
        }
        let delete = PasteMutation::Delete { item_id: notice.item_id, hlc: notice.deleted };
        self.apply_mutation_with_peer(&delete, false, false, None, None, Some((circle, notice, allowed_spaces)))
    }

    fn apply_mutation_with_peer(
        &self,
        mutation: &PasteMutation,
        local_only: bool,
        legacy_remote: bool,
        legacy_peer_platform: Option<PlatformKind>,
        guard: Option<MutationGuard>,
        notice: Option<(CircleId, &ReplicaDeleteNotice, u8)>,
    ) -> Result<bool, StorageError> {
        if legacy_remote && matches!(mutation, PasteMutation::SetSpace { .. }) {
            return Ok(false);
        }
        let bytes = encode(mutation)?;
        validate_mutation_size(mutation, bytes.len())?;
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let id = mutation.item_id();
        // Check in the write transaction so a newer pin, Space move or peer deletion wins.
        if let Some(guard) = guard {
            let allowed = match guard {
                MutationGuard::Delete { unconfirmed, space, .. } => tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM paste_items WHERE id = ?1
                       AND is_deleted = 0 AND local_only_deleted = 0
                       AND (?2 = 0 OR (is_pinned = 0 AND is_otp = 0))
                       AND (?3 IS NULL OR space_id = ?3)
                       AND (expires_at_ms IS NULL OR expires_at_ms > ?4))",
                    params![id.to_string(), unconfirmed, space.map(|s| s.as_u8()), super::now_unix_ms() as i64],
                    |row| row.get::<_, bool>(0),
                )?,
                MutationGuard::Undo { revision, space } => tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM paste_items WHERE id = ?1
                       AND is_deleted = 1 AND local_only_deleted = 0
                       AND updated_phys_ms = ?2 AND updated_logical = ?3 AND updated_node_id = ?4
                       AND (expires_at_ms IS NULL OR expires_at_ms > ?5)
                       AND (?6 IS NULL OR space_id = ?6))",
                    params![id.to_string(), revision.physical_ms as i64, revision.logical,
                        revision.node_id.to_hex(), super::now_unix_ms() as i64, space.map(|s| s.as_u8())],
                    |row| row.get::<_, bool>(0),
                )?,
            };
            if !allowed {
                return Ok(false);
            }
        }
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM replica_evictions WHERE item_id = ?1)
               AND NOT EXISTS(SELECT 1 FROM paste_items WHERE id = ?1)",
            [id.to_string()],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        let raw: Option<Vec<u8>> = tx
            .query_row(
                "SELECT record_cbor FROM paste_items WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        if local_only {
            if !matches!(mutation, PasteMutation::Delete { .. }) {
                return Ok(false);
            }
            let now = match guard {
                Some(MutationGuard::Delete { at_ms, .. }) => at_ms,
                _ => super::now_unix_ms() as i64,
            };
            let changed = tx.execute(
                "UPDATE paste_items
                 SET local_only_deleted = 1, deleted_at_ms = COALESCE(deleted_at_ms, ?2)
                 WHERE id = ?1 AND local_only_deleted = 0",
                params![id.to_string(), now],
            )? > 0;
            tx.execute("DELETE FROM paste_fts WHERE item_id = ?1", [id.to_string()])?;
            if changed {
                live::clear_live_offers(&tx, id)?;
                update_cursor(&tx, mutation.hlc().node_id, mutation.hlc())?;
            }
            tx.commit()?;
            return Ok(changed);
        }
        if let Some(mut state) = replica_state(&tx, id)? {
            if let Some((circle, expected, allowed_spaces)) = notice {
                // A SetSpace may have raced the disconnect. Both the sender's
                // Space and our stored Space must be in the shared audience.
                if state.base.origin_device_id != expected.origin
                    || state.base.created_hlc != expected.created
                    || state.scope != expected.scope
                    || state.scope == SharingScope::Local
                    || !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM replica_state s JOIN paste_items p ON p.id = s.item_id
                         WHERE s.item_id = ?1 AND s.circle_id = ?2 AND (?3 & (1 << p.space_id)) != 0
                           AND s.circle_id = (SELECT circle_id FROM circle_state WHERE id = 1)
                           AND p.received_bridge = 0 AND p.local_only_deleted = 0)",
                        params![id.to_string(), circle.to_hex(), allowed_spaces],
                        |row| row.get::<_, bool>(0),
                    )?
                {
                    return Ok(false);
                }
            }
            if matches!(mutation, PasteMutation::Restore { .. }) && is_scrubbed(&state.base) {
                return Ok(false);
            }
            if matches!(mutation, PasteMutation::SetPinned { pinned: true, .. } | PasteMutation::SetTags { .. })
                && tx.query_row("SELECT received_bridge FROM paste_items WHERE id = ?1", [id.to_string()], |row| row.get::<_, bool>(0))?
            {
                return Ok(false);
            }
            if matches!(mutation, PasteMutation::SetSpace { .. })
                && !tx.query_row(
                    "SELECT received_bridge = 0 AND local_only_deleted = 0 AND is_deleted = 0
                     AND (is_pinned = 1 OR expires_at_ms IS NULL OR expires_at_ms > ?2)
                     FROM paste_items WHERE id = ?1",
                    params![id.to_string(), super::now_unix_ms() as i64],
                    |row| row.get::<_, bool>(0),
                )?
            {
                return Ok(false);
            }
            let allowed_by_scope = match legacy_peer_platform {
                None => !legacy_remote,
                Some(platform) => match state.scope {
                    SharingScope::Local => false,
                    SharingScope::NonApple => !platform.is_apple(),
                    SharingScope::Circle => true,
                },
            };
            if !allowed_by_scope
                || mutation.hlc() < state.base.created_hlc
                || !merge_mutation(&mut state.mutations, mutation)?
            {
                return Ok(false);
            }
            if matches!(mutation, PasteMutation::Restore { .. }) {
                state.base.updated_hlc = state.base.updated_hlc.max(mutation.hlc());
            }
            if is_scrubbed(&state.base) {
                retain_tombstone_mutations(&mut state);
            }
            let mut rec = materialize(&state);
            if !rec.is_deleted && rec.is_pinned && state.base.expires_at_ms.is_some() {
                state.base.expires_at_ms = None;
                state.base.updated_hlc = state.base.updated_hlc.max(mutation.hlc());
                rec.expires_at_ms = None;
            }
            save_state(&tx, &state)?;
            if rec.is_deleted {
                live::clear_live_offers(&tx, id)?;
            }
            write_mutated_record(&tx, &rec, mutation)?;
            update_cursor(&tx, rec.origin_device_id, rec.updated_hlc)?;
            tx.commit()?;
            return Ok(true);
        }

        if notice.is_some() || (raw.is_none() && !legacy_remote) {
            return Ok(false);
        }

        // Unscoped v1 records remain local. Persist the strongest operation per field
        // even if its base record has not arrived yet.
        let previous: Option<Vec<u8>> = tx
            .query_row(
                "SELECT mutation_cbor FROM replica_pending WHERE item_id = ?1 AND field = ?2",
                params![id.to_string(), field(mutation)],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(previous) = previous {
            let previous: PasteMutation = decode(&previous)?;
            if !wins(mutation.hlc(), mutation, previous.hlc(), &previous)? {
                return Ok(false);
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO replica_pending (item_id, field, mutation_cbor) VALUES (?1, ?2, ?3)",
            params![id.to_string(), field(mutation), bytes],
        )?;
        if let Some(platform) = legacy_peer_platform {
            tx.execute("INSERT OR REPLACE INTO replica_pending_senders VALUES (?1, ?2, ?3)",
                params![id.to_string(), field(mutation), super::platform_as_u8(platform)])?;
        }
        let mut changed = false;
        if let Some(raw) = raw {
            let mut rec: PasteRecord = decode(&raw)?;
            if matches!(mutation, PasteMutation::Restore { .. }) && is_scrubbed(&rec) {
                return Ok(false);
            }
            if mutation.hlc() >= rec.created_hlc {
                apply(&mut rec, mutation);
                write_mutated_record(&tx, &rec, mutation)?;
                changed = true;
            }
        }
        update_cursor(&tx, mutation.hlc().node_id, mutation.hlc())?;
        tx.commit()?;
        Ok(changed)
    }

    pub(crate) fn max_visible_updated_hlc(&self) -> Result<Option<HlcTimestamp>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let row: Option<(i64, i64, String)> = conn
            .query_row(
                "SELECT updated_phys_ms, updated_logical, updated_node_id
                 FROM paste_items
                 WHERE is_deleted = 0 AND local_only_deleted = 0
                 ORDER BY updated_phys_ms DESC, updated_logical DESC
                 LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(phys, logical, node_hex)| {
            let node = DeviceId::from_hex(&node_hex)
                .map_err(|e| StorageError::Corrupt(e.to_string()))?;
            Ok(HlcTimestamp::new(phys as u64, logical as u32, node))
        })
        .transpose()
    }

    /// Saves a capture that stays on this device.
    pub fn insert_private_paste(
        &self,
        record: &PasteRecord,
    ) -> Result<super::InsertOutcome, StorageError> {
        // A window of zero switches the one-time-code merge off, which could otherwise
        // fold this save into an item that other devices can see.
        self.insert_paste_inner(
            record,
            &[],
            &Default::default(),
            true,
            SharingScope::Local,
            &[],
            None,
            0,
            None,
        )
    }

    pub(crate) fn item_replication_scope(
        &self,
        item_id: Uuid,
    ) -> Result<Option<SharingScope>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let scope: Option<i64> = conn
            .query_row(
                "SELECT s.scope
                 FROM replica_state s
                 JOIN paste_items p ON p.id = s.item_id
                 WHERE s.item_id = ?1
                   AND p.is_deleted = 0 AND p.local_only_deleted = 0
                   AND s.scope > 0
                   AND s.circle_id != ''
                   AND s.circle_id = COALESCE((SELECT circle_id FROM circle_state WHERE id = 1), '')",
                [item_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(match scope {
            Some(1) => Some(SharingScope::NonApple),
            Some(2) => Some(SharingScope::Circle),
            _ => None,
        })
    }

    /// Advances an existing visible clipboard item's copy time without creating a
    /// duplicate row, preserving pin, tags, edits, OCR, URL title, and attachment refs.
    pub fn promote_item(
        &self,
        item_id: Uuid,
        promoted_hlc: HlcTimestamp,
    ) -> Result<Option<PasteRecord>, StorageError> {
        self.promote_item_with_offers(item_id, promoted_hlc, Uuid::now_v7(), &[], None)
    }

    pub(crate) fn promote_item_with_offers(
        &self,
        item_id: Uuid,
        promoted_hlc: HlcTimestamp,
        capture_id: Uuid,
        live_peers: &[DeviceId],
        browser_relay_key: Option<&str>,
    ) -> Result<Option<PasteRecord>, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let id_str = item_id.to_string();
        let raw: Option<Vec<u8>> = tx
            .query_row(
                "SELECT record_cbor FROM paste_items
                 WHERE id = ?1 AND is_deleted = 0 AND local_only_deleted = 0",
                [&id_str],
                |row| row.get(0),
            )
            .optional()?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let existing: PasteRecord = decode(&raw)?;
        let effective_hlc = timestamp_after(promoted_hlc, existing.updated_hlc);

        let promoted = if let Some(mut state) = replica_state(&tx, item_id)? {
            promote_base(&mut state, effective_hlc)?;
            save_state(&tx, &state)?;
            let in_current_circle: bool = tx.query_row(
                "SELECT s.circle_id != '' AND s.circle_id = COALESCE((SELECT circle_id FROM circle_state WHERE id = 1), '')
                 FROM replica_state s WHERE s.item_id = ?1",
                [&id_str],
                |row| row.get(0),
            )?;
            if state.scope != SharingScope::Local && in_current_circle {
                live::replace_live_offers(
                    &tx,
                    item_id,
                    capture_id,
                    live_peers,
                    browser_relay_key,
                )?;
            }
            materialize(&state)
        } else {
            let mut rec = existing;
            rec.updated_hlc = effective_hlc;
            rec.copied_hlc = Some(Box::new(effective_hlc));
            rec
        };

        write_paste_row(&tx, &promoted, &[])?;
        update_cursor(&tx, promoted.origin_device_id, promoted.updated_hlc)?;
        if promoted.updated_hlc.node_id != promoted.origin_device_id {
            update_cursor(&tx, promoted.updated_hlc.node_id, promoted.updated_hlc)?;
        }
        tx.commit()?;
        Ok(Some(promoted))
    }

    #[cfg(test)]
    pub(crate) fn accept_replica(
        &self,
        incoming: &ReplicaState,
        live_from: Option<DeviceId>,
    ) -> Result<AcceptedReplica, StorageError> {
        self.accept_replica_with_bridge(incoming, live_from, false, None)
    }

    pub(crate) fn accept_replica_with_bridge(
        &self,
        incoming: &ReplicaState,
        live_from: Option<DeviceId>,
        bridged: bool,
        local_device: Option<DeviceId>,
    ) -> Result<AcceptedReplica, StorageError> {
        let bridged = bridged || legacy_work_bridge(incoming);
        incoming
            .base
            .validate_file_paths()
            .map_err(StorageError::UnsafePath)?;
        let bytes = encode(incoming)?;
        let digest = *blake3::hash(&bytes).as_bytes();
        if incoming.scope == SharingScope::Local
            || bytes.len() > MAX_REPLICA_BYTES
            || encode(&incoming.base)?.len() > MAX_BASE_BYTES
            || replica_revision(incoming).physical_ms > i64::MAX as u64
            || incoming.base.updated_hlc < incoming.base.created_hlc
            || incoming.base.copied_hlc.as_deref().is_some_and(|&copied| {
                copied < incoming.base.created_hlc || copied > incoming.base.updated_hlc
            })
            || incoming.mutations.len() > 9
            || incoming
                .mutations
                .windows(2)
                .any(|pair| field(&pair[0]) >= field(&pair[1]))
            || incoming
                .mutations
                .iter()
                .any(|m| m.item_id() != incoming.base.id || m.hlc() < incoming.base.created_hlc)
        {
            return Err(StorageError::Replication("invalid replica state".into()));
        }
        for mutation in &incoming.mutations {
            validate_mutation_size(mutation, encode(mutation)?.len())?;
        }
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let item = incoming.base.id.to_string();
        let evicted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM replica_evictions WHERE item_id = ?1)
               OR EXISTS(SELECT 1 FROM replica_state WHERE item_id = ?1 AND NOT EXISTS (
                   SELECT 1 FROM paste_items WHERE id = ?1
               ))",
            [&item],
            |row| row.get(0),
        )?;
        if evicted {
            let last: Option<(i64, u32, String, String, Vec<u8>)> = tx.query_row(
                "SELECT physical_ms, logical, node_id, origin_device_id, created_hlc
                 FROM replica_eviction_revisions WHERE item_id = ?1",
                [&item], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            ).optional()?;
            let revision = replica_revision(incoming);
            let new_copy = incoming.mutations.iter().any(|mutation| {
                matches!(mutation, PasteMutation::Restore { hlc, .. } if *hlc == incoming.base.updated_hlc)
            });
            let newer = match last {
                Some((physical, _, _, origin, _)) if origin.is_empty() => {
                    new_copy && revision.physical_ms > physical as u64
                }
                Some((physical, logical, node, origin, created)) => {
                    incoming.base.origin_device_id.to_hex() == origin
                        && incoming.base.created_hlc == decode(&created)?
                        && (revision.physical_ms, revision.logical, revision.node_id.to_hex()) > (physical as u64, logical, node)
                }
                None => new_copy,
            };
            if !newer {
                return Err(StorageError::ReplicaEvicted);
            }
            tx.execute("DELETE FROM replica_evictions WHERE item_id = ?1", [&item])?;
        }
        let mut state = incoming.clone();
        // Legacy replicas used the same Restore mutation for undo and re-copy.
        // A live offer from the copying peer is evidence of a capture. A history
        // revision carrying only Restore cannot establish a copy time.
        if state.base.copied_hlc.is_none()
            && live_from == Some(state.base.updated_hlc.node_id)
            && state.base.updated_hlc > state.base.created_hlc
            && state.mutations.iter().any(|m| {
                matches!(m, PasteMutation::Restore { hlc, .. } if *hlc == state.base.updated_hlc)
            })
        {
            state.base.copied_hlc = Some(Box::new(state.base.updated_hlc));
        }
        let mut changed = true;
        if let Some(previous) = replica_state(&tx, incoming.base.id)? {
            let (current_circle, received_bridge): (bool, bool) = tx.query_row(
                "SELECT s.circle_id = COALESCE((SELECT circle_id FROM circle_state WHERE id = 1), ''),
                        p.received_bridge
                 FROM replica_state s JOIN paste_items p ON p.id = s.item_id WHERE s.item_id = ?1",
                [&item],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if !current_circle
                || previous.scope != incoming.scope
                || previous.base.origin_device_id != incoming.base.origin_device_id
                || previous.base.created_hlc != incoming.base.created_hlc
            {
                return Err(StorageError::Replication(
                    "replica provenance differs".into(),
                ));
            }
            // A temporary projection arriving back at a native holder cannot
            // change its Space, expiry, edits, live clipboard or forwarding rights.
            // Acknowledge only the validated incoming wire revision.
            if bridged && !received_bridge {
                return Ok((None, digest));
            }
            let copied_hlc = state.base.copied_hlc.max(previous.base.copied_hlc.clone());
            state = previous.clone();
            for mutation in &incoming.mutations {
                merge_mutation(&mut state.mutations, mutation)?;
            }
            let restore = state.mutations.iter().find_map(|mutation| match mutation {
                PasteMutation::Restore { hlc, .. } => Some(*hlc),
                _ => None,
            });
            let incoming_scrubbed = is_scrubbed(&incoming.base);
            let previous_scrubbed = is_scrubbed(&state.base);
            let incoming_wins = if incoming_scrubbed != previous_scrubbed
                && restore.is_some_and(|hlc| {
                    hlc > if incoming_scrubbed { incoming.base.updated_hlc } else { state.base.updated_hlc }
                })
            {
                !incoming_scrubbed
            } else {
                base_wins(&incoming.base, &state.base)?
            };
            if incoming_wins {
                state.base = incoming.base.clone();
            }
            state.base.copied_hlc = copied_hlc;
            if let Some(hlc) = restore.filter(|_| !is_scrubbed(&state.base)) {
                state.base.updated_hlc = state.base.updated_hlc.max(hlc);
            }
            changed = state != previous;
        }
        if merge_pending_for_replica(&tx, &mut state)? {
            changed = true;
        }
        if is_scrubbed(&state.base) {
            let previous_len = state.mutations.len();
            retain_tombstone_mutations(&mut state);
            changed |= previous_len != state.mutations.len();
        }
        let mut rec = materialize(&state);
        if bridged {
            rec.is_pinned = false;
            rec.tags.clear();
        }
        let local_only_deleted: bool = tx
            .query_row(
                "SELECT local_only_deleted != 0 FROM paste_items WHERE id = ?1",
                [&item],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false);
        if changed {
            save_state(&tx, &state)?;
            let space = match state
                .mutations
                .iter()
                .find(|m| matches!(m, PasteMutation::SetSpace { .. }))
            {
                Some(PasteMutation::SetSpace { space_id, .. }) => Some((*space_id, bridged)),
                _ if bridged => Some((SpaceId::Personal, true)),
                _ => None,
            };
            super::write_paste_row_with_space(&tx, &rec, &[], space)?;
            if !rec.is_deleted
                && !local_only_deleted
                && local_device != Some(rec.origin_device_id)
                && matches!(rec.primary_type, PasteType::File | PasteType::Image)
            {
                tx.execute(
                    "INSERT OR IGNORE INTO clipboard_downloads (item_id, next_attempt_ms)
                     SELECT id, ?2 FROM paste_items WHERE id = ?1 AND local_only_deleted = 0",
                    params![item, crate::clock::now_unix_ms() as i64],
                )?;
            }
            if rec.is_deleted {
                live::clear_live_offers(&tx, rec.id)?;
            }
            update_cursor(&tx, rec.origin_device_id, rec.updated_hlc)?;
            if rec.updated_hlc.node_id != rec.origin_device_id {
                update_cursor(&tx, rec.updated_hlc.node_id, rec.updated_hlc)?;
            }
        }
        if bridged {
            tx.execute(
                "UPDATE paste_items SET received_bridge = 1, is_bridged = 1 WHERE id = ?1",
                [&item],
            )?;
        }
        let applied_live = !local_only_deleted
            && live_from == Some(state.base.updated_hlc.node_id)
            && !rec.is_deleted
            && incoming.base.updated_hlc == state.base.updated_hlc
            && live::record_live_receipt(&tx, &state.base)?;
        tx.commit()?;
        Ok((
            (!local_only_deleted && (changed || applied_live)).then_some((rec, applied_live)),
            digest,
        ))
    }

    /// Direct repair for the gap between committing a clip and acknowledging
    /// it. The ordinary history path must keep withholding the retained payload.
    /// Temporary cross-Space grants never authorize a deletion notice.
    pub(crate) fn pending_delete_notices(
        &self, circle: CircleId, peer: DeviceId, platform: PlatformKind, mask: u8,
        after: &str, limit: u32,
    ) -> Result<(String, Vec<ReplicaDeleteNotice>), StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT p.id, s.state_cbor, p.space_id FROM paste_items p
             JOIN replica_state s ON s.item_id = p.id
             WHERE p.id > ?1 AND s.circle_id = ?2 AND s.scope >= ?3
               AND p.is_deleted = 1 AND p.local_only_deleted = 0 AND p.received_bridge = 0
               AND p.content_hash != zeroblob(32) AND p.origin_device_id != ?4
               AND (?5 & (1 << p.space_id)) != 0
               AND NOT EXISTS (SELECT 1 FROM replica_ack a WHERE a.item_id = s.item_id AND a.peer_id = ?4)
               AND NOT EXISTS (SELECT 1 FROM replica_decline d WHERE d.item_id = s.item_id
                   AND d.peer_id = ?4 AND d.digest = s.digest AND d.retry_ms > ?7)
             ORDER BY p.id LIMIT ?6",
        )?;
        let min_scope = if platform.is_apple() { 2 } else { 1 };
        let mut rows = stmt.query(params![
            after, circle.to_hex(), min_scope, peer.to_hex(), mask, limit, super::now_unix_ms() as i64,
        ])?;
        let mut last = String::new();
        let mut notices = Vec::new();
        while let Some(row) = rows.next()? {
            last = row.get(0)?;
            let Some(space) = u8::try_from(row.get::<_, i64>(2)?).ok().and_then(SpaceId::from_u8) else {
                continue;
            };
            let state: ReplicaState = decode(&row.get::<_, Vec<u8>>(1)?)?;
            if let Some(PasteMutation::Delete { hlc, .. }) = state.mutations.first() {
                notices.push(ReplicaDeleteNotice {
                    item_id: state.base.id,
                    origin: state.base.origin_device_id,
                    created: state.base.created_hlc,
                    deleted: *hlc,
                    scope: state.scope,
                    space,
                });
            }
        }
        Ok((last, notices))
    }

    pub(crate) fn pending_replicas(
        &self,
        circle: CircleId,
        peer: DeviceId,
        platform: PlatformKind,
        audience: &ReplicaAudience,
        after: &str,
        limit: u32,
    ) -> Result<Vec<(String, ReplicaState)>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT s.item_id, s.state_cbor FROM replica_state s
             LEFT JOIN replica_ack a ON a.item_id = s.item_id AND a.peer_id = ?1
             JOIN paste_items p ON p.id = s.item_id
             WHERE s.item_id > ?2 AND s.scope >= ?3 AND s.circle_id = ?4
               AND p.local_only_deleted = 0
               AND (a.digest IS NULL OR a.digest != s.digest)
               AND (p.is_deleted = 0 OR p.content_hash = zeroblob(32) OR a.digest IS NOT NULL OR p.origin_device_id = ?1)
               AND NOT EXISTS (SELECT 1 FROM replica_decline d WHERE d.item_id = s.item_id
                   AND d.peer_id = ?1 AND d.digest = s.digest AND d.retry_ms > ?8)
               AND p.received_bridge = 0
               AND ((?6 & (1 << p.space_id)) != 0 OR s.item_id IN (SELECT value FROM json_each(?7)))
             ORDER BY s.item_id LIMIT ?5",
        )?;
        let minimum_scope = if platform.is_apple() { 2 } else { 1 };
        let rows = stmt.query_map(
            params![
                peer.to_hex(),
                after,
                minimum_scope,
                circle.to_hex(),
                limit,
                audience.mask,
                audience.grant_ids(),
                super::now_unix_ms() as i64,
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
        )?;
        rows.map(|row| {
            let (id, raw) = row?;
            Ok((id, decode(&raw)?))
        })
        .collect()
    }

    pub(crate) fn replica_scan_revision(&self) -> Result<(u64, i64), StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let external = conn.pragma_query_value(None, "data_version", |row| row.get(0))?;
        Ok((conn.total_changes(), external))
    }

    pub(crate) fn compact_acknowledged_tombstones(
        &self, circle: CircleId, epoch: u64, peers: &[DeviceId],
    ) -> Result<(), StorageError> {
        let peer_ids = serde_json::to_string(&peers.iter().map(|id| id.to_hex()).collect::<Vec<_>>())
            .map_err(|error| StorageError::Cbor(error.to_string()))?;
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let removed = tx.execute(
            "DELETE FROM paste_items WHERE id IN (
                 SELECT s.item_id FROM replica_state s JOIN paste_items p ON p.id = s.item_id
                 WHERE s.circle_id = ?1 AND p.is_deleted = 1 AND p.content_hash = zeroblob(32)
                   AND COALESCE(p.deleted_at_ms, p.updated_phys_ms) < ?4
                   AND EXISTS (SELECT 1 FROM circle_state WHERE id = 1 AND circle_id = ?1 AND epoch = ?2)
                   AND (s.scope = 0 OR NOT EXISTS (
                       SELECT 1 FROM json_each(?3) peer WHERE NOT EXISTS (
                           SELECT 1 FROM replica_ack a WHERE a.item_id = s.item_id AND a.peer_id = peer.value AND a.digest = s.digest
                       )
                   ))
             )",
            params![circle.to_hex(), epoch as i64, peer_ids,
                super::now_unix_ms().saturating_sub(super::UNDO_GRACE_MS) as i64],
        )?;
        if removed > 0 {
            prune_evicted_replicas(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn replica_for_delivery(
        &self,
        circle: CircleId,
        id: Uuid,
    ) -> Result<Option<ReplicaState>, StorageError> {
        self.replica_for_recipient(circle, id, None)
    }

    pub(crate) fn replica_for_recipient(
        &self, circle: CircleId, id: Uuid, peer: Option<DeviceId>,
    ) -> Result<Option<ReplicaState>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let raw: Option<Vec<u8>> = conn.query_row(
            "SELECT s.state_cbor FROM replica_state s JOIN paste_items p ON p.id = s.item_id
             WHERE s.item_id = ?1 AND s.scope > 0 AND s.circle_id = ?2
               AND p.local_only_deleted = 0
               AND (?3 IS NULL OR p.is_deleted = 0 OR p.content_hash = zeroblob(32) OR p.origin_device_id = ?3
                    OR EXISTS (SELECT 1 FROM replica_ack a WHERE a.item_id = s.item_id AND a.peer_id = ?3))",
            params![id.to_string(), circle.to_hex(), peer.map(|id| id.to_hex())], |row| row.get(0),
        ).optional()?;
        raw.as_deref().map(decode).transpose()
    }

    pub(crate) fn acknowledge_replica(
        &self,
        peer: DeviceId,
        item: Uuid,
        digest: [u8; 32],
    ) -> Result<(), StorageError> {
        let conn = self.conn.lock().expect("db lock");
        record_ack(&conn, peer, item, digest)
    }

    pub(crate) fn decline_replica(
        &self, peer: DeviceId, item: Uuid, digest: [u8; 32], reason: unisync_protocol::ReplicaDeclineReason,
    ) -> Result<(), StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let (label, retry) = match reason {
            unisync_protocol::ReplicaDeclineReason::Scope => ("scope", super::now_unix_ms() as i64 + 300_000),
            unisync_protocol::ReplicaDeclineReason::Evicted => ("evicted", i64::MAX),
            unisync_protocol::ReplicaDeclineReason::Invalid => ("invalid", super::now_unix_ms() as i64 + 86_400_000),
        };
        conn.execute(
            "INSERT OR REPLACE INTO replica_decline (peer_id, item_id, digest, reason, retry_ms)
             SELECT ?1, item_id, digest, ?4, ?5 FROM replica_state WHERE item_id = ?2 AND digest = ?3",
            params![peer.to_hex(), item.to_string(), digest.as_slice(), label, retry],
        )?;
        Ok(())
    }

    pub(crate) fn clipboard_delivery_acks(&self, circle: CircleId, item: Uuid) -> Result<Vec<DeviceId>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT a.peer_id FROM replica_ack a JOIN replica_state s ON s.item_id = a.item_id
             WHERE a.item_id = ?1 AND s.circle_id = ?2 AND a.digest = s.digest ORDER BY a.peer_id",
        )?;
        let rows = stmt.query_map(params![item.to_string(), circle.to_hex()], |row| row.get::<_, String>(0))?;
        let peers = rows.collect::<Result<Vec<_>, _>>()?;
        Ok(peers.iter().filter_map(|peer| DeviceId::from_hex(peer).ok()).collect())
    }

    pub(crate) fn clipboard_delivery_declines(
        &self, circle: CircleId, item: Uuid,
    ) -> Result<Vec<(DeviceId, unisync_protocol::ReplicaDeclineReason)>, StorageError> {
        use unisync_protocol::ReplicaDeclineReason;
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT d.peer_id, d.reason FROM replica_decline d JOIN replica_state s ON s.item_id = d.item_id
             WHERE d.item_id = ?1 AND s.circle_id = ?2 AND d.digest = s.digest AND d.retry_ms > ?3
             AND NOT EXISTS (SELECT 1 FROM replica_ack a WHERE a.item_id = d.item_id AND a.peer_id = d.peer_id AND a.digest = d.digest)
             ORDER BY d.peer_id",
        )?;
        let rows = stmt.query_map(params![item.to_string(), circle.to_hex(), super::now_unix_ms() as i64],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        let mut declines = Vec::new();
        for row in rows {
            let (peer, reason) = row?;
            let Ok(peer) = DeviceId::from_hex(&peer) else { continue };
            let reason = match reason.as_str() {
                "scope" => ReplicaDeclineReason::Scope,
                "evicted" => ReplicaDeclineReason::Evicted,
                "invalid" => ReplicaDeclineReason::Invalid,
                _ => continue,
            };
            declines.push((peer, reason));
        }
        Ok(declines)
    }

    pub(crate) fn pending_mailbox_replicas(
        &self,
        circle: CircleId,
        peer: DeviceId,
        platform: PlatformKind,
        route: &str,
        audience: &ReplicaAudience,
        limit: u32,
    ) -> Result<Vec<ReplicaState>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT s.state_cbor FROM replica_state s
             LEFT JOIN replica_ack a ON a.item_id = s.item_id AND a.peer_id = ?1
             JOIN paste_items p ON p.id = s.item_id
             LEFT JOIN mailbox_upload u ON u.item_id = s.item_id AND u.route = ?2
             WHERE s.scope >= ?3 AND s.circle_id = ?4
               AND p.local_only_deleted = 0
               AND (a.digest IS NULL OR a.digest != s.digest)
               AND (p.is_deleted = 0 OR p.content_hash = zeroblob(32) OR a.digest IS NOT NULL OR p.origin_device_id = ?1)
               AND NOT EXISTS (SELECT 1 FROM replica_decline d WHERE d.item_id = s.item_id
                   AND d.peer_id = ?1 AND d.digest = s.digest AND d.retry_ms > ?9)
               AND p.received_bridge = 0
               AND ((?7 & (1 << p.space_id)) != 0 OR s.item_id IN (SELECT value FROM json_each(?8)))
               AND (u.digest IS NULL OR u.digest != s.digest OR u.sent_at <= ?5)
             ORDER BY COALESCE(u.sent_at, 0), s.item_id LIMIT ?6",
        )?;
        let minimum_scope = if platform.is_apple() { 2 } else { 1 };
        let retry_before = super::now_unix_ms().saturating_sub(MAILBOX_REUPLOAD_INTERVAL_MS) as i64;
        let rows = stmt.query_map(
            params![
                peer.to_hex(),
                route,
                minimum_scope,
                circle.to_hex(),
                retry_before,
                limit,
                audience.mask,
                audience.grant_ids(),
                super::now_unix_ms() as i64,
            ],
            |row| row.get::<_, Vec<u8>>(0),
        )?;
        rows.map(|row| decode(&row?)).collect()
    }

    pub(crate) fn mark_mailbox_uploaded(
        &self,
        route: &str,
        state: &ReplicaState,
    ) -> Result<(), StorageError> {
        let digest = blake3::hash(&encode(state)?);
        let conn = self.conn.lock().expect("db lock");
        conn.execute(
            "INSERT OR REPLACE INTO mailbox_upload VALUES (?1, ?2, ?3, ?4)",
            params![
                route,
                state.base.id.to_string(),
                digest.as_bytes().as_slice(),
                super::now_unix_ms() as i64
            ],
        )?;
        Ok(())
    }

    pub(crate) fn mailbox_checkpoint(&self, route: &str) -> Result<u64, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        Ok(conn
            .query_row(
                "SELECT sequence FROM mailbox_checkpoint WHERE route = ?1",
                [route],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0) as u64)
    }

    pub(crate) fn advance_mailbox(&self, route: &str, sequence: u64) -> Result<(), StorageError> {
        let sequence = i64::try_from(sequence).map_err(|_| {
            StorageError::Replication("mailbox sequence exceeds SQLite integer range".into())
        })?;
        let conn = self.conn.lock().expect("db lock");
        conn.execute(
            "INSERT INTO mailbox_checkpoint VALUES (?1, ?2)
             ON CONFLICT(route) DO UPDATE SET sequence = MAX(sequence, excluded.sequence)",
            params![route, sequence],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod local_clear_tests {
    use super::*;
    use crate::SpacesState;

    #[test]
    fn local_clear_rolls_back_indexes_and_offers_and_never_changes_circle_replicas() {
        let db = Storage::open_in_memory(&[7; 32]).unwrap();
        let author = DeviceId([1; 16]);
        let peer = DeviceId([2; 16]);
        let hlc = HlcTimestamp::new(100, 0, author);
        for text in ["synthetic alpha", "synthetic beta"] {
            let record = PasteRecord {
                id: Uuid::new_v4(),
                origin_device_id: author,
                created_hlc: hlc,
                updated_hlc: hlc,
                copied_hlc: None,
                primary_type: PasteType::Text,
                content_hash: *blake3::hash(text.as_bytes()).as_bytes(),
                representations: vec![PasteRepresentation {
                    rep_type: PasteType::Text,
                    mime_type: "text/plain".into(),
                    inline_data: Some(text.as_bytes().to_vec()),
                    blob_ref: None,
                    size_bytes: text.len() as u64,
                }],
                source_app_id: None,
                source_app_name: None,
                is_code_snippet: false,
                code_language: None,
                color_info: None,
                is_pinned: false,
                is_deleted: false,
                tags: vec![],
                ocr_text: None,
                url_title: None,
                total_size_bytes: text.len() as u64,
                expires_at_ms: None,
                relay_seen: vec![],
                otp_info: None,
            };
            db.insert_paste_with_offers(
                &record,
                &[],
                true,
                SharingScope::Circle,
                &[peer],
                Some("synthetic"),
            )
            .unwrap();
        }
        let counts = || -> (i64, i64, i64, i64) {
            db.conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT (SELECT count(*) FROM paste_fts),
                        (SELECT count(*) FROM replica_live_offer),
                        (SELECT count(*) FROM browser_relay_offer),
                        (SELECT count(*) FROM paste_items WHERE local_only_deleted = 1
                            AND is_deleted = 0 AND deleted_at_ms IS NOT NULL)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap()
        };
        let state = SpacesState::default();
        let (_, count, token) = db.preview_clear_unpinned_local(&state).unwrap();
        assert_eq!(count, 2);
        assert_eq!(counts(), (2, 2, 2, 0));
        let next = HlcTimestamp::new(200, 0, author);
        // Simulate another process enabling Work Safe behind a stale engine.
        db.write_config(
            "spaces_state_v1",
            r#"{"enabled":true,"active_scope":"work","work_safe":true}"#,
        )
        .unwrap();
        assert!(db.preview_clear_unpinned_local(&state).is_err());
        assert!(db.clear_unpinned_local(&state, &token, next).is_err());
        db.write_config(
            "spaces_state_v1",
            r#"{"enabled":false,"active_scope":"both","work_safe":false}"#,
        )
        .unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER interrupt_clear BEFORE INSERT ON peer_cursors
             BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;",
            )
            .unwrap();
        assert!(db.clear_unpinned_local(&state, &token, next).is_err());
        assert_eq!(counts(), (2, 2, 2, 0));
        assert_eq!(db.get_sync_cursors().unwrap(), vec![(author, hlc)]);
        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER interrupt_clear")
            .unwrap();
        let cleared = db.clear_unpinned_local(&state, &token, next).unwrap();
        assert_eq!(cleared.len(), 2);
        assert_eq!(counts(), (0, 0, 0, 2));
        assert_eq!(db.get_sync_cursors().unwrap(), vec![(author, next)]);
        assert!(db.clear_unpinned_local(&state, &token, next).is_err());
        let mut conn = db.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        for id in cleared {
            let replica = replica_state(&tx, id).unwrap().unwrap();
            assert!(!replica.base.is_deleted && replica.mutations.is_empty());
        }
    }
}
