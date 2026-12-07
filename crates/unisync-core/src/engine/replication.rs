use super::*;
use crate::crypto::{compute_relay_routing_tag, hkdf_sha256_32, open_relay_envelope};
use unisync_protocol::{ReplicaState, SharingScope};

const DIRECT_PAGE: u32 = 32;
const MAILBOX_PAGE: u32 = 8;

impl UniSyncEngine {
    /// Transport calls this on both sides after authenticating and registering the link.
    pub(super) async fn on_peer_ready(self: &Arc<Self>, peer_id: DeviceId) {
        self.resume_peer_transfers(peer_id);
        self.legacy_replica_peers
            .lock()
            .expect("legacy replicas")
            .remove(&peer_id);
        self.replica_pages
            .lock()
            .expect("replication pages")
            .remove(&peer_id);
        self.replica_wake.notify_one();
    }

    pub(super) fn replica_peer(&self, id: DeviceId) -> Option<(CircleId, DeviceProfile)> {
        let circle = self.circle.read().expect("circle lock");
        let circle = circle.as_ref()?;
        Some((circle.circle_id(), circle.find_member(&id)?.clone()))
    }

    async fn replica_exchange(
        link: &ActivePeerLink,
        engine: &Self,
        msg: &WireMessage,
    ) -> Option<WireMessage> {
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let (mut send, mut recv) = engine.open_bi_on_link(link).await.ok()?;
            send.write_wire(msg).await.ok()?;
            let response = recv.read_wire().await.ok().flatten();
            send.finish().await;
            response
        })
        .await
        .ok()
        .flatten()
    }

    async fn send_replica(&self, link: &ActivePeerLink, circle: CircleId, id: Uuid, live: bool) {
        let Some((current_circle, peer)) = self.replica_peer(link.device_id) else {
            return;
        };
        let Ok(Some(state)) = self.storage.replica_for_delivery(circle, id) else {
            return;
        };
        if current_circle != circle || !state.scope.allows(peer.platform) {
            return;
        }
        let message = WireMessage::ReplicaPush {
            state: Box::new(state),
            live,
        };
        if let Some(WireMessage::ReplicaAck { item_id, digest }) =
            Self::replica_exchange(link, self, &message).await
        {
            if item_id == id {
                let _ = self.storage.acknowledge_replica(link.device_id, id, digest);
            }
        }
    }

    pub(super) async fn publish_live_replica(&self, id: Uuid) {
        let Ok((circle, _)) = self.circle_id_and_epoch() else {
            return;
        };
        let Ok(Some(state)) = self.storage.replica_for_delivery(circle, id) else {
            return;
        };
        let links: Vec<_> = self.peer_links.read().await.values().cloned().collect();
        for link in links {
            if !self
                .replica_peer(link.device_id)
                .is_some_and(|(_, peer)| state.scope.allows(peer.platform))
            {
                continue;
            }
            if matches!(
                Self::replica_exchange(&link, self, &WireMessage::ReplicaHello).await,
                Some(WireMessage::ReplicaHello)
            ) {
                self.send_replica(&link, circle, state.base.id, true).await;
            } else if state.scope == SharingScope::Circle
                && state.base.origin_device_id == self.device_id()
                && state.mutations.is_empty()
                && self
                    .legacy_replica_peers
                    .lock()
                    .expect("legacy replicas")
                    .contains(&link.device_id)
                && self
                    .replica_peer(link.device_id)
                    .is_some_and(|(current, _)| current == circle)
                && self
                    .storage
                    .replica_for_delivery(circle, id)
                    .ok()
                    .flatten()
                    .as_ref()
                    == Some(&state)
            {
                // Legacy peers may relay a PushPaste without its original audience.
                // Only a new circle-wide capture can use this compatibility path.
                let _ = self
                    .send_via_link(&link, &WireMessage::PushPaste(state.base.clone()))
                    .await;
            }
        }
    }

    pub(super) async fn deliver_replica_pages(&self) {
        let peers: Vec<_> = self.peer_links.read().await.keys().copied().collect();
        for peer in peers {
            self.deliver_replica_page(peer).await;
        }
    }

    async fn deliver_replica_page(&self, peer_id: DeviceId) {
        let Some((circle, peer)) = self.replica_peer(peer_id) else {
            return;
        };
        let Some(link) = self.peer_links.read().await.get(&peer_id).cloned() else {
            return;
        };
        let mut after = self
            .replica_pages
            .lock()
            .expect("replication pages")
            .get(&peer_id)
            .cloned()
            .unwrap_or_default();
        let mut negotiated = false;
        let started = Instant::now();
        loop {
            let Ok(page) =
                self.storage
                    .pending_replicas(circle, peer_id, peer.platform, &after, DIRECT_PAGE)
            else {
                return;
            };
            if page.is_empty() {
                after.clear();
                break;
            }
            if !negotiated {
                if !matches!(
                    Self::replica_exchange(&link, self, &WireMessage::ReplicaHello).await,
                    Some(WireMessage::ReplicaHello)
                ) {
                    return;
                }
                negotiated = true;
            }
            let has_more = page.len() == DIRECT_PAGE as usize;
            for (_, state) in page {
                after = state.base.id.to_string();
                self.send_replica(&link, circle, state.base.id, false).await;
                if started.elapsed() >= std::time::Duration::from_secs(2) {
                    break;
                }
            }
            if started.elapsed() >= std::time::Duration::from_secs(2) {
                break;
            }
            if !has_more {
                after.clear();
                break;
            }
        }
        self.replica_pages
            .lock()
            .expect("replication pages")
            .insert(peer_id, after);
    }

    pub(super) fn receive_replica(
        &self,
        from_peer: DeviceId,
        state: ReplicaState,
        live: bool,
    ) -> Result<Option<WireMessage>, StorageError> {
        if self.replica_peer(from_peer).is_none()
            || !state.scope.allows(self.local_profile().platform)
        {
            return Ok(None);
        }
        let id = state.base.id;
        let (changed, digest) = self.storage.accept_replica(&state)?;
        if let Some((record, first)) = changed {
            self.clock.observe(record.updated_hlc);
            let event =
                if live && first && from_peer == record.origin_device_id && !record.is_deleted {
                    EngineEvent::RemotePasteReceived(record)
                } else {
                    EngineEvent::RemoteHistoryUpdated(record)
                };
            let _ = self.events.send(event);
        }
        // The sender already has this revision. This also avoids echo on relays.
        self.storage.acknowledge_replica(from_peer, id, digest)?;
        Ok(Some(WireMessage::ReplicaAck {
            item_id: id,
            digest,
        }))
    }

    pub(super) async fn exchange_mailboxes(&self) {
        let Some(relay) = self.relay.read().expect("relay lock").clone() else {
            return;
        };
        let Some(snapshot) = self.circle_snapshot() else {
            return;
        };
        let circle = snapshot.latest_epoch.body.circle_id;
        let epoch = snapshot.latest_epoch.body.epoch;
        let epoch_key = &snapshot.circle_secret_epoch_key;
        for peer in self.active_members() {
            let id = peer.device_id;
            if id == self.device_id() || self.replica_peer(id).is_none() {
                continue;
            }
            let Some((incoming, incoming_key)) =
                mailbox_key(&self.identity, circle, epoch_key, &peer, id)
            else {
                continue;
            };
            let Some((outgoing, outgoing_key)) =
                mailbox_key(&self.identity, circle, epoch_key, &peer, self.device_id())
            else {
                continue;
            };
            let tag = hex::encode(compute_relay_routing_tag(incoming, epoch));
            let checkpoint = relay.checkpoint_key(&tag);
            if let Ok(after) = self.storage.mailbox_checkpoint(&checkpoint) {
                if let Ok(entries) = relay.poll_mailbox(&tag, after).await {
                    for entry in entries {
                        if self.circle_id_and_epoch().ok() != Some((circle, epoch)) {
                            return;
                        }
                        let envelope = entry.envelope;
                        if envelope.epoch == epoch && envelope.ciphertext.len() <= 256 * 1024 + 1024
                        {
                            match open_relay_envelope(incoming, &incoming_key, &envelope) {
                                Ok(WireMessage::ReplicaPush { state, .. }) => {
                                    match self.receive_replica(id, *state, false) {
                                        Ok(Some(ack)) => {
                                            if relay
                                                .upload_message(
                                                    outgoing,
                                                    epoch,
                                                    &outgoing_key,
                                                    &ack,
                                                    86_400,
                                                )
                                                .await
                                                .is_err()
                                            {
                                                break;
                                            }
                                        }
                                        Err(StorageError::Sqlite(_)) => break,
                                        _ => {}
                                    }
                                }
                                Ok(WireMessage::ReplicaAck { item_id, digest }) => {
                                    if self
                                        .storage
                                        .acknowledge_replica(id, item_id, digest)
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                        if self
                            .storage
                            .advance_mailbox(&checkpoint, entry.sequence)
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }

            if self.peer_links.read().await.contains_key(&id) {
                continue;
            }
            let route =
                relay.checkpoint_key(&hex::encode(compute_relay_routing_tag(outgoing, epoch)));
            let Ok(page) = self.storage.pending_mailbox_replicas(
                circle,
                id,
                peer.platform,
                &route,
                MAILBOX_PAGE,
            ) else {
                continue;
            };
            for state in page {
                if self.circle_id_and_epoch().ok() != Some((circle, epoch)) {
                    return;
                }
                let Ok(Some(state)) = self.storage.replica_for_delivery(circle, state.base.id)
                else {
                    continue;
                };
                if !state.scope.allows(peer.platform) {
                    continue;
                }
                let msg = WireMessage::ReplicaPush {
                    state: Box::new(state),
                    live: false,
                };
                if relay
                    .upload_message(outgoing, epoch, &outgoing_key, &msg, 86_400)
                    .await
                    .is_err()
                {
                    break;
                }
                if let WireMessage::ReplicaPush { state, .. } = msg {
                    let _ = self.storage.mark_mailbox_uploaded(&route, &state);
                }
            }
        }
    }
}

fn mailbox_key(
    identity: &DeviceIdentity,
    circle: CircleId,
    epoch_key: &[u8; 32],
    peer: &DeviceProfile,
    sender: DeviceId,
) -> Option<(CircleId, [u8; 32])> {
    let shared = identity.x25519_dh(&peer.x25519_pub);
    if shared == [0; 32] {
        return None;
    }
    let mut context = b"unisync-pair-mailbox-v1".to_vec();
    context.extend_from_slice(&circle.0);
    context.extend_from_slice(&sender.0);
    let recipient = if sender == identity.device_id() {
        peer.device_id
    } else {
        identity.device_id()
    };
    context.extend_from_slice(&recipient.0);
    let key = hkdf_sha256_32(epoch_key, &shared, &context).ok()?;
    let route = hkdf_sha256_32(&key, &shared, b"unisync-pair-mailbox-route-v1").ok()?;
    Some((CircleId(route[..16].try_into().ok()?), key))
}

#[cfg(test)]
mod offline_test;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::seal_relay_envelope;

    #[test]
    fn replication_mailbox_is_directional_and_private_to_recipient() {
        let sender = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let other = DeviceIdentity::generate();
        let profile = |identity: &DeviceIdentity| DeviceProfile {
            device_id: identity.device_id(),
            device_name: "Test device".into(),
            platform: PlatformKind::Linux,
            os_version: String::new(),
            app_version: String::new(),
            ed25519_pub: identity.ed25519_public_bytes(),
            x25519_pub: identity.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: Vec::new(),
        };
        let circle = CircleId([3; 16]);
        let epoch_key = [4; 32];
        let (route, key) = mailbox_key(
            &sender,
            circle,
            &epoch_key,
            &profile(&recipient),
            sender.device_id(),
        )
        .unwrap();
        let receive = mailbox_key(
            &recipient,
            circle,
            &epoch_key,
            &profile(&sender),
            sender.device_id(),
        )
        .unwrap();
        assert_eq!((route, key), receive);
        assert_ne!(
            (route, key),
            mailbox_key(
                &sender,
                circle,
                &epoch_key,
                &profile(&recipient),
                recipient.device_id()
            )
            .unwrap()
        );
        let (other_route, other_key) = mailbox_key(
            &other,
            circle,
            &epoch_key,
            &profile(&sender),
            sender.device_id(),
        )
        .unwrap();
        assert_ne!(route, other_route);
        let message = WireMessage::ReplicaAck {
            item_id: Uuid::now_v7(),
            digest: [7; 32],
        };
        let envelope = seal_relay_envelope(route, 1, &key, &message, 1, 10).unwrap();
        assert_eq!(
            open_relay_envelope(route, &receive.1, &envelope).unwrap(),
            message
        );
        assert!(open_relay_envelope(route, &other_key, &envelope).is_err());
        assert!(open_relay_envelope(route, &epoch_key, &envelope).is_err());
    }
}
