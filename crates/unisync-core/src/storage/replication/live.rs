use super::{decode, encode, Storage, StorageError};
use crate::clock::now_unix_ms;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use unisync_protocol::{CircleId, DeviceId, HlcTimestamp, PasteRecord, PlatformKind, ReplicaState};
use uuid::Uuid;

pub(crate) const LIVE_OFFER_TTL_MS: i64 = 12_000;
pub(crate) const LIVE_RETRY_MS: i64 = 2_200;
pub(crate) const MAX_LIVE_ATTEMPTS: u32 = 3;

pub(crate) struct ClaimedLiveOffer {
    pub capture_id: String,
    pub state: ReplicaState,
    pub digest: [u8; 32],
}

pub(in crate::storage) fn replace_live_offers(
    tx: &Transaction<'_>,
    item: Uuid,
    capture: Uuid,
    peers: &[DeviceId],
    browser_relay_key: Option<&str>,
) -> Result<(), StorageError> {
    clear_live_offers(tx, item)?;
    let now = now_unix_ms() as i64;
    super::browser::enqueue_browser_offer(
        tx,
        item,
        capture,
        browser_relay_key,
        !peers.is_empty(),
        now,
    )?;
    tx.execute(
        "DELETE FROM replica_live_offer WHERE expires_ms <= ?1",
        [now],
    )?;
    let mut insert = tx.prepare(
        "INSERT OR IGNORE INTO replica_live_offer (peer_id, item_id, capture_id, expires_ms, next_attempt_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for peer in peers {
        insert.execute(params![
            peer.to_hex(),
            item.to_string(),
            capture.to_string(),
            now + LIVE_OFFER_TTL_MS,
            now
        ])?;
    }
    Ok(())
}

pub(super) fn clear_live_offers(tx: &Transaction<'_>, item: Uuid) -> Result<(), StorageError> {
    tx.execute(
        "DELETE FROM replica_live_offer WHERE item_id = ?1",
        [item.to_string()],
    )?;
    tx.execute(
        "DELETE FROM browser_relay_offer WHERE item_id = ?1",
        [item.to_string()],
    )?;
    Ok(())
}

pub(super) fn record_live_receipt(
    tx: &Transaction<'_>,
    base: &PasteRecord,
) -> Result<bool, StorageError> {
    let target: Option<(String, bool)> = tx
        .query_row(
            "SELECT s.circle_id, p.local_only_deleted = 0
         FROM replica_state s JOIN paste_items p ON p.id = s.item_id WHERE s.item_id = ?1",
            [base.id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((circle, true)) = target else {
        return Ok(false);
    };
    // Key live receipts by the acting device (`updated_hlc.node_id`), which equals
    // `origin_device_id` on initial capture and identifies the re-copying peer on
    // cross-device promotions.
    let origin = base.updated_hlc.node_id.to_hex();
    let previous: Option<Vec<u8>> = tx
        .query_row(
            "SELECT capture_cbor FROM replica_live_receipt WHERE circle_id = ?1 AND origin_id = ?2",
            params![&circle, &origin],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(previous) = previous {
        if decode::<HlcTimestamp>(&previous)? >= base.updated_hlc {
            return Ok(false);
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO replica_live_receipt VALUES (?1, ?2, ?3)",
        params![circle, origin, encode(&base.updated_hlc)?],
    )?;
    Ok(true)
}

impl Storage {
    pub(crate) fn due_live_offers(
        &self,
        circle: CircleId,
        peer: DeviceId,
        now: i64,
        limit: u32,
    ) -> Result<Vec<(Uuid, i64)>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT o.item_id, o.expires_ms FROM replica_live_offer o
             JOIN replica_state s ON s.item_id = o.item_id
             WHERE o.peer_id = ?1 AND s.circle_id = ?2 AND o.expires_ms > ?3
               AND o.next_attempt_ms <= ?3 AND o.attempts < ?4
             ORDER BY o.capture_id LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![
                peer.to_hex(),
                circle.to_hex(),
                now,
                MAX_LIVE_ATTEMPTS,
                limit
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get(1)?)),
        )?;
        rows.map(|row| {
            let (id, expires) = row?;
            Ok((Uuid::parse_str(&id).map_err(|error| StorageError::Corrupt(error.to_string()))?, expires))
        })
        .collect()
    }

    /// Leave room for one in-flight exchange and one last attempt at the newest copy.
    /// Only this peer's live notifications change. History, other peers and browser offers stay intact.
    pub(crate) fn coalesce_late_live_offers(
        &self, circle: CircleId, peer: DeviceId, deadline: i64, now: i64,
    ) -> Result<bool, StorageError> {
        if deadline.saturating_sub(now) > 2 * LIVE_RETRY_MS {
            return Ok(false);
        }
        let conn = self.conn.lock().expect("db lock");
        let changed = conn.execute(
            "DELETE FROM replica_live_offer
             WHERE peer_id = ?1 AND expires_ms > ?3
               AND EXISTS (SELECT 1 FROM replica_state s
                           WHERE s.item_id = replica_live_offer.item_id AND s.circle_id = ?2)
               AND capture_id < (
                   SELECT MAX(o.capture_id) FROM replica_live_offer o
                   JOIN replica_state s ON s.item_id = o.item_id
                   JOIN paste_items p ON p.id = o.item_id
                   WHERE o.peer_id = ?1 AND s.circle_id = ?2 AND o.expires_ms > ?3
                     AND o.next_attempt_ms <= ?3 AND o.attempts < ?4
                     AND p.is_deleted = 0 AND p.local_only_deleted = 0
                     AND NOT EXISTS (SELECT 1 FROM replica_decline d WHERE d.item_id = s.item_id
                         AND d.peer_id = o.peer_id AND d.digest = s.digest AND d.retry_ms > ?3)
               )",
            params![peer.to_hex(), circle.to_hex(), now, MAX_LIVE_ATTEMPTS],
        )?;
        Ok(changed > 0)
    }

    /// An explicit send may retry a claimed offer immediately, but may never
    /// extend its original live clipboard deadline or fabricate a new capture.
    pub(crate) fn expedite_live_offer(
        &self,
        peer: DeviceId,
        item: Uuid,
        now: i64,
    ) -> Result<(), StorageError> {
        self.conn.lock().expect("db lock").execute(
            "UPDATE replica_live_offer SET next_attempt_ms = ?3, attempts = MIN(attempts, ?4)
             WHERE peer_id = ?1 AND item_id = ?2 AND expires_ms > ?3",
            params![peer.to_hex(), item.to_string(), now, MAX_LIVE_ATTEMPTS - 1],
        )?;
        Ok(())
    }

    pub(crate) fn claim_live_offer(
        &self,
        circle: CircleId,
        peer: DeviceId,
        platform: PlatformKind,
        item: Uuid,
        now: i64,
    ) -> Result<Option<ClaimedLiveOffer>, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let peer = peer.to_hex();
        let item = item.to_string();
        let offer: Option<(String, Vec<u8>, [u8; 32])> = tx
            .query_row(
                "SELECT o.capture_id, s.state_cbor, s.digest
             FROM replica_live_offer o
             JOIN replica_state s ON s.item_id = o.item_id
             JOIN paste_items p ON p.id = o.item_id
             WHERE o.peer_id = ?1 AND o.item_id = ?2 AND o.expires_ms > ?3
               AND o.next_attempt_ms <= ?3 AND o.attempts < ?4
               AND s.circle_id = ?5 AND s.scope >= ?6
               AND p.is_deleted = 0 AND p.local_only_deleted = 0
               AND NOT EXISTS (SELECT 1 FROM replica_decline d WHERE d.item_id = s.item_id
                   AND d.peer_id = o.peer_id AND d.digest = s.digest AND d.retry_ms > ?3)",
                params![
                    &peer,
                    &item,
                    now,
                    MAX_LIVE_ATTEMPTS,
                    circle.to_hex(),
                    if platform.is_apple() { 2 } else { 1 }
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((capture_id, raw, digest)) = offer else {
            return Ok(None);
        };
        let state = decode(&raw)?;
        tx.execute(
            "UPDATE replica_live_offer SET attempts = attempts + 1, next_attempt_ms = ?3
             WHERE peer_id = ?1 AND item_id = ?2",
            params![peer, item, now.saturating_add(LIVE_RETRY_MS)],
        )?;
        tx.commit()?;
        Ok(Some(ClaimedLiveOffer {
            capture_id,
            state,
            digest,
        }))
    }

    pub(crate) fn finish_live_offer(
        &self,
        peer: DeviceId,
        item: Uuid,
        capture: &str,
        digest: [u8; 32],
    ) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM replica_live_offer WHERE peer_id = ?1 AND item_id = ?2 AND capture_id = ?3",
            params![peer.to_hex(), item.to_string(), capture],
        )?;
        super::record_direct_ack(&tx, peer, item, digest)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn direct_history_replica(
        &self,
        circle: CircleId,
        peer: DeviceId,
        item: Uuid,
        now: i64,
    ) -> Result<Option<ReplicaState>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let raw: Option<Vec<u8>> = conn.query_row(
            "SELECT s.state_cbor FROM replica_state s JOIN paste_items p ON p.id = s.item_id
             WHERE s.item_id = ?1 AND s.circle_id = ?2 AND s.scope > 0 AND p.local_only_deleted = 0
             AND (p.is_deleted = 0 OR p.content_hash = zeroblob(32) OR p.origin_device_id = ?3
                  OR EXISTS (SELECT 1 FROM replica_ack a WHERE a.item_id = s.item_id AND a.peer_id = ?3))
             AND NOT EXISTS (
                 SELECT 1 FROM replica_live_offer o WHERE o.peer_id = ?3 AND o.item_id = s.item_id
                    AND o.expires_ms > ?4 AND (o.attempts < ?5 OR o.next_attempt_ms > ?4)
                    AND p.is_deleted = 0
             )",
            params![item.to_string(), circle.to_hex(), peer.to_hex(), now, MAX_LIVE_ATTEMPTS],
            |row| row.get(0),
        ).optional()?;
        raw.as_deref().map(decode).transpose()
    }
}
