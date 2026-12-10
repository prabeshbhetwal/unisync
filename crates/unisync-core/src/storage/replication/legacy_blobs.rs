use super::{decode, Storage, StorageError};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use unisync_protocol::{CircleId, CircleSnapshot, DeviceId, PasteRecord, PlatformKind};
use uuid::Uuid;

impl Storage {
    pub(in crate::storage) fn migrate_legacy_blob_access(&self) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let initialize = tx.execute(
            "INSERT OR IGNORE INTO kv_config (key, value) VALUES ('legacy_blob_access_migrated', '1')",
            [],
        )? > 0;
        if initialize {
            let raw: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT snapshot_cbor FROM circle_state WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(raw) = raw {
                let snapshot: CircleSnapshot = decode(&raw)?;
                let body = snapshot.latest_epoch.body;
                let circle = body.circle_id.to_hex();
                tx.execute(
                    "INSERT INTO legacy_blob_item
                     SELECT p.id, ?1 FROM paste_items p
                     WHERE p.is_deleted = 0 AND p.local_only_deleted = 0
                       AND NOT EXISTS (SELECT 1 FROM replica_state s WHERE s.item_id = p.id)
                       AND EXISTS (SELECT 1 FROM paste_representations r WHERE r.item_id = p.id AND r.blob_hash IS NOT NULL)",
                    [&circle],
                )?;
                for member in body.members {
                    tx.execute(
                        "INSERT INTO legacy_blob_peer VALUES (?1, ?2)",
                        params![&circle, member.device_id.to_hex()],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn may_serve_replica_blob(
        &self,
        circle: CircleId,
        peer: DeviceId,
        platform: PlatformKind,
        item: Uuid,
        hash: &[u8; 32],
    ) -> Result<bool, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let legacy_id = matches!(item.get_version_num(), 4 | 7);
        let raw: Option<Vec<u8>> = conn.query_row(
            "SELECT p.record_cbor
             FROM paste_items p LEFT JOIN replica_state s ON s.item_id = p.id
             WHERE p.id = ?1 AND p.is_deleted = 0 AND p.local_only_deleted = 0
             AND ((s.circle_id = ?2 AND s.scope >= ?3)
               OR (s.item_id IS NULL AND ?4
                   AND EXISTS (SELECT 1 FROM legacy_blob_item l WHERE l.item_id = p.id AND l.circle_id = ?2)
                   AND EXISTS (SELECT 1 FROM legacy_blob_peer m WHERE m.circle_id = ?2 AND m.peer_id = ?5)))",
            params![item.to_string(), circle.to_hex(), if platform.is_apple() { 2 } else { 1 }, legacy_id, peer.to_hex()],
            |row| row.get(0),
        ).optional()?;
        let Some(raw) = raw else { return Ok(false) };
        let record: PasteRecord = decode(&raw)?;
        // v0.2.0 stored no audience. Only already-paired peers that know the exact
        // random item ID and blob hash may fetch. This path never advertises metadata.
        let inline_match = record.representations.iter().any(|rep| {
            rep.blob_ref.as_ref().is_some_and(|blob| {
                &blob.blob_hash == hash
                    || blob
                        .file_manifest
                        .iter()
                        .any(|file| !file.is_dir && &file.blake3 == hash)
            })
        });
        if inline_match {
            return Ok(true);
        }
        // Also authorize child blobs belonging to a spilled multi-file manifest for this item.
        let in_manifest_table: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM manifest_hashes WHERE item_id = ?1 AND blob_hash = ?2)",
            params![item.to_string(), hash.as_slice()],
            |r| r.get(0),
        )?;
        Ok(in_manifest_table)
    }
}
