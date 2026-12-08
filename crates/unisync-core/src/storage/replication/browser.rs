use super::live::{LIVE_OFFER_TTL_MS, LIVE_RETRY_MS};
use super::{decode, record_ack, Storage, StorageError};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use unisync_protocol::{CircleId, DeviceId, PasteRecord};
use uuid::Uuid;

const BROWSER_OFFER_TTL_MS: i64 = 45_000;
const BROWSER_RETRY_MS: i64 = 5_000;

pub(super) fn enqueue_browser_offer(
    tx: &Transaction<'_>,
    item: Uuid,
    capture: Uuid,
    relay_key: Option<&str>,
    has_live_peers: bool,
    now: i64,
) -> Result<(), StorageError> {
    let Some(relay_key) = relay_key else {
        return Ok(());
    };
    let delay = if has_live_peers {
        LIVE_OFFER_TTL_MS + LIVE_RETRY_MS
    } else {
        0
    };
    tx.execute(
        "INSERT INTO browser_relay_offer VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            item.to_string(),
            capture.to_string(),
            relay_key,
            now + delay,
            now + BROWSER_OFFER_TTL_MS
        ],
    )?;
    Ok(())
}

pub(super) fn complete_browser_offer(
    conn: &Connection,
    item: Uuid,
    capture: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM browser_relay_offer WHERE item_id = ?1 AND capture_id = ?2",
        params![item.to_string(), capture],
    )?;
    Ok(())
}

impl Storage {
    pub(crate) fn acknowledge_direct_replica(
        &self,
        peer: DeviceId,
        item: Uuid,
        digest: [u8; 32],
    ) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM browser_relay_offer WHERE item_id = ?1
             AND EXISTS (SELECT 1 FROM replica_state WHERE item_id = ?1 AND digest = ?2)",
            params![item.to_string(), digest.as_slice()],
        )?;
        record_ack(&tx, peer, item, digest)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn claim_browser_offers(
        &self,
        circle: CircleId,
        relay_key: &str,
        owner: DeviceId,
        now: i64,
        limit: u32,
    ) -> Result<Vec<(Uuid, PasteRecord)>, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM browser_relay_offer WHERE expires_ms <= ?1",
            [now],
        )?;
        let offers = {
            let mut stmt = tx.prepare(
                "SELECT o.capture_id, p.record_cbor
                 FROM browser_relay_offer o JOIN replica_state s ON s.item_id = o.item_id
                 JOIN paste_items p ON p.id = o.item_id
                 WHERE s.circle_id = ?1 AND o.relay_key = ?2 AND p.origin_device_id = ?3
                   AND s.scope = 2 AND p.is_deleted = 0 AND p.local_only_deleted = 0
                   AND o.next_attempt_ms <= ?4
                 ORDER BY o.capture_id LIMIT ?5",
            )?;
            let rows = stmt.query_map(
                params![circle.to_hex(), relay_key, owner.to_hex(), now, limit],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )?;
            rows.map(|row| {
                let (capture, raw) = row?;
                let capture = Uuid::parse_str(&capture)
                    .map_err(|error| StorageError::Corrupt(error.to_string()))?;
                Ok((capture, decode::<PasteRecord>(&raw)?))
            })
            .collect::<Result<Vec<_>, StorageError>>()?
        };
        for (_, record) in &offers {
            tx.execute(
                "UPDATE browser_relay_offer SET next_attempt_ms = ?2 WHERE item_id = ?1",
                params![record.id.to_string(), now + BROWSER_RETRY_MS],
            )?;
        }
        tx.commit()?;
        Ok(offers)
    }

    pub(crate) fn finish_browser_offer(
        &self,
        item: Uuid,
        capture: &str,
    ) -> Result<(), StorageError> {
        complete_browser_offer(&self.conn.lock().expect("db lock"), item, capture)
    }
}
