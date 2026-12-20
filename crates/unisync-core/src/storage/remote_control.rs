use super::*;
use unisync_protocol::{CircleId, RemoteControlGrant, RemoteHostSnapshot};

/// Run in the same transaction as every local or reconciled Circle change, including
/// chain replacements, solo reset and self-revocation.
pub(super) fn prune_peers(
    tx: &rusqlite::Transaction<'_>,
    snapshot: &CircleSnapshot,
    circle: &str,
) -> Result<(), StorageError> {
    tx.execute("DELETE FROM remote_peers WHERE circle_id <> ?1", [circle])?;
    let mut stmt = tx.prepare("SELECT local_id, peer_id FROM remote_peers")?;
    let peers = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let active = |id: &str| {
        snapshot
            .latest_epoch
            .body
            .members
            .iter()
            .any(|m| m.device_id.to_hex() == id)
    };
    for (local, peer) in peers {
        if !active(&local) || !active(&peer) {
            tx.execute("DELETE FROM remote_peers WHERE peer_id = ?1", [peer])?;
        }
    }
    Ok(())
}

fn invalid(error: serde_json::Error) -> StorageError {
    StorageError::Corrupt(format!("invalid remote control record: {error}"))
}

impl Storage {
    pub(crate) fn save_remote_grant(
        &self,
        local: DeviceId,
        circle: CircleId,
        grant: &RemoteControlGrant,
    ) -> Result<(), StorageError> {
        self.conn.lock().expect("db lock").execute(
            "INSERT OR REPLACE INTO remote_peers(local_id, peer_id, circle_id, grant_json) VALUES(?1, ?2, ?3, ?4)",
            params![local.to_hex(), grant.controller_device_id.to_hex(), circle.to_hex(), serde_json::to_string(grant).map_err(invalid)?],
        )?;
        Ok(())
    }

    pub(crate) fn remote_grants(
        &self,
        local: DeviceId,
        circle: CircleId,
    ) -> Result<Vec<RemoteControlGrant>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare("SELECT grant_json FROM remote_peers WHERE local_id = ?1 AND circle_id = ?2 AND grant_json IS NOT NULL ORDER BY peer_id")?;
        let rows = stmt.query_map(params![local.to_hex(), circle.to_hex()], |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|row| serde_json::from_str(&row?).map_err(invalid))
            .collect()
    }

    pub(crate) fn remove_remote_peer(&self, peer: DeviceId) -> Result<bool, StorageError> {
        Ok(self.conn.lock().expect("db lock").execute(
            "DELETE FROM remote_peers WHERE peer_id = ?1",
            [peer.to_hex()],
        )? > 0)
    }

    pub(crate) fn cache_remote_host(
        &self,
        local: DeviceId,
        circle: CircleId,
        snapshot: &RemoteHostSnapshot,
    ) -> Result<(), StorageError> {
        self.conn.lock().expect("db lock").execute(
            "INSERT OR REPLACE INTO remote_peers(local_id, peer_id, circle_id, snapshot_json) VALUES(?1, ?2, ?3, ?4)",
            params![local.to_hex(), snapshot.host_device_id.to_hex(), circle.to_hex(), serde_json::to_string(snapshot).map_err(invalid)?],
        )?;
        Ok(())
    }

    pub(crate) fn cached_remote_host(
        &self,
        local: DeviceId,
        circle: CircleId,
        peer: DeviceId,
    ) -> Result<Option<RemoteHostSnapshot>, StorageError> {
        let json: Option<String> = self.conn.lock().expect("db lock").query_row(
            "SELECT snapshot_json FROM remote_peers WHERE local_id = ?1 AND circle_id = ?2 AND peer_id = ?3 AND snapshot_json IS NOT NULL",
            params![local.to_hex(), circle.to_hex(), peer.to_hex()], |r| r.get(0)
        ).optional()?;
        json.map(|s| serde_json::from_str(&s).map_err(invalid))
            .transpose()
    }
}
