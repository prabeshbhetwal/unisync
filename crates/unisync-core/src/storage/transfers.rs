//! Local-only receipts. The extra AEAD layer also protects names, notes and
//! absolute paths in builds using ordinary SQLite. No receipt goes into exports.
use super::{Storage, StorageError};
use crate::circle::CircleManager;
use crate::crypto::{hkdf_sha256_32, xchacha_open, xchacha_seal, DeviceIdentity};
use crate::transfer::TransferRecord;
use rusqlite::params;
use std::sync::{Arc, RwLock};
use unisync_protocol::{CircleId, DeviceId};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) struct TransferJournal {
    db: Arc<Storage>,
    key: Zeroizing<[u8; 32]>,
    local: DeviceId,
    circle: Arc<RwLock<Option<CircleManager>>>,
}

impl TransferJournal {
    pub(crate) fn new(
        db: Arc<Storage>,
        identity: &DeviceIdentity,
        circle: Arc<RwLock<Option<CircleManager>>>,
    ) -> Result<Self, StorageError> {
        let local = identity.device_id();
        let key = hkdf_sha256_32(
            &local.0,
            identity.db_master_key(),
            b"unisync-transfer-journal-v1",
        )
        .map_err(|e| StorageError::Corrupt(e.to_string()))?;
        db.conn.lock().expect("db").execute_batch(
            "CREATE TABLE IF NOT EXISTS transfer_receipts (id BLOB PRIMARY KEY, sealed BLOB NOT NULL)"
        )?;
        Ok(Self {
            db,
            key: Zeroizing::new(key),
            local,
            circle,
        })
    }

    pub(crate) fn scope(&self, peer: DeviceId) -> Option<CircleId> {
        let guard = self.circle.read().expect("circle");
        let circle = guard.as_ref()?;
        (peer != self.local
            && circle.is_active_member(&self.local)
            && circle.is_active_member(&peer))
        .then(|| circle.circle_id())
    }

    fn seal_receipt(&self, record: &TransferRecord) -> Result<Vec<u8>, StorageError> {
        let id = record.snapshot.transfer_id;
        let mut plain = Zeroizing::new(Vec::new());
        ciborium::into_writer(record, &mut *plain)
            .map_err(|e| StorageError::Cbor(e.to_string()))?;
        let (nonce, data) = xchacha_seal(&self.key, id.as_bytes(), &plain)
            .map_err(|e| StorageError::Corrupt(e.to_string()))?;
        Ok([nonce.as_slice(), &data].concat())
    }

    pub(crate) fn save(&self, record: &TransferRecord) -> Result<(), StorageError> {
        let sealed = self.seal_receipt(record)?;
        self.db.conn.lock().expect("db").execute(
            "INSERT OR REPLACE INTO transfer_receipts VALUES (?1, ?2)",
            params![record.snapshot.transfer_id.as_bytes(), sealed],
        )?;
        Ok(())
    }

    /// Retiring an expired offer and starting its replacement must be atomic.
    /// A crash or full disk must leave the old retry available or the new one recoverable.
    pub(crate) fn save_retry(
        &self,
        expired: &TransferRecord,
        replacement: &TransferRecord,
    ) -> Result<(), StorageError> {
        let old = self.seal_receipt(expired)?;
        let new = self.seal_receipt(replacement)?;
        self.db.conn.lock().expect("db").execute(
            "INSERT OR REPLACE INTO transfer_receipts VALUES (?1, ?2), (?3, ?4)",
            params![
                expired.snapshot.transfer_id.as_bytes(),
                old,
                replacement.snapshot.transfer_id.as_bytes(),
                new,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn load(&self) -> Result<Vec<TransferRecord>, StorageError> {
        let db = self.db.conn.lock().expect("db");
        let mut stmt = db.prepare("SELECT id, sealed FROM transfer_receipts")?;
        let mut rows = stmt.query([])?;
        let mut records = Vec::new();
        while let Some(row) = rows.next()? {
            let id: [u8; 16] = row.get(0)?;
            let sealed: Vec<u8> = row.get(1)?;
            let decode = || -> Result<TransferRecord, StorageError> {
                let (nonce, ct) = sealed
                    .split_at_checked(24)
                    .ok_or_else(|| StorageError::Corrupt("truncated transfer receipt".into()))?;
                let bytes = Zeroizing::new(
                    xchacha_open(&self.key, &nonce.try_into().unwrap(), &id, ct)
                        .map_err(|e| StorageError::Corrupt(e.to_string()))?,
                );
                let record: TransferRecord = ciborium::from_reader(bytes.as_slice())
                    .map_err(|e| StorageError::Cbor(e.to_string()))?;
                if record.snapshot.transfer_id.as_bytes() != &id {
                    return Err(StorageError::Corrupt("transfer receipt ID mismatch".into()));
                }
                Ok(record)
            };
            let record = match decode() {
                Ok(record) => record,
                Err(e) => {
                    tracing::warn!("skipping unreadable transfer receipt: {e}");
                    continue;
                }
            };
            records.push(record);
        }
        Ok(records)
    }

    pub(crate) fn forget(&self, id: Uuid) -> Result<(), StorageError> {
        self.db.conn.lock().expect("db").execute(
            "DELETE FROM transfer_receipts WHERE id = ?1",
            [id.as_bytes()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
impl Storage {
    pub(crate) fn set_receipt_writes_blocked(&self, blocked: bool) {
        let sql = if blocked {
            "CREATE TEMP TRIGGER block_receipts BEFORE INSERT ON transfer_receipts
             BEGIN SELECT RAISE(ABORT, 'write failure'); END;"
        } else {
            "DROP TRIGGER block_receipts;"
        };
        self.conn.lock().unwrap().execute_batch(sql).unwrap();
    }

    /// Fail the receipt write immediately following the install intent, leaving the
    /// exact on-disk state of a process death after publishing the verified file.
    pub(crate) fn interrupt_after_install_intent(&self) {
        self.conn.lock().unwrap().execute_batch("
            CREATE TEMP TABLE receipt_barrier(n INTEGER);
            CREATE TEMP TRIGGER arm_receipt_barrier AFTER INSERT ON transfer_receipts
                BEGIN INSERT INTO receipt_barrier VALUES (1); END;
            CREATE TEMP TRIGGER fail_receipt_commit BEFORE INSERT ON transfer_receipts
                WHEN EXISTS(SELECT 1 FROM receipt_barrier) BEGIN SELECT RAISE(ABORT,'interrupted'); END;
        ").unwrap();
    }
}
