use super::*;
use crate::crypto::{
    compute_relay_routing_tag, hkdf_sha256_32, open_relay_envelope, seal_relay_envelope_with_id,
};
use tokio::task::JoinSet;
use unisync_protocol::{
    BridgedItemEnvelope, PasteMutation, ReplicaDeclineReason, ReplicaDeleteNotice, ReplicaState,
    SharingScope, SpaceId,
};
use zeroize::Zeroizing;

fn replica_state_digest(state: &ReplicaState) -> Option<[u8; 32]> {
    let mut bytes = Vec::new();
    ciborium::into_writer(state, &mut bytes).ok()?;
    Some(*blake3::hash(&bytes).as_bytes())
}

// Peers that predate revision digests re-encode what their decoder understands.
fn legacy_copy_time_digest(state: &ReplicaState) -> Option<[u8; 32]> {
    state.base.copied_hlc.as_ref()?;
    let mut projected = state.clone();
    projected.base.copied_hlc = None;
    replica_state_digest(&projected)
}

fn replica_state_space(state: &ReplicaState) -> SpaceId {
    state
        .mutations
        .iter()
        .find_map(|m| match m {
            PasteMutation::SetSpace { space_id, .. } => Some(*space_id),
            _ => None,
        })
        .unwrap_or(SpaceId::Personal)
}

fn legacy_base_only(state: &ReplicaState) -> bool {
    state.mutations.iter().all(|mutation| {
        matches!(mutation, PasteMutation::Restore { hlc, .. } if *hlc == state.base.updated_hlc)
    })
}

fn project_legacy_replica(state: &mut ReplicaState) {
    if let Some(otp) = state.base.otp_info.as_mut() {
        // Old receivers re-encode the revision for their ACK. Omitting fields
        // they cannot decode keeps that ACK's digest stable.
        otp.badge_expires_at_ms = None;
    }
    if state.base.is_deleted && state.base.representations.is_empty()
        && state.base.content_hash == [0; 32]
    {
        state.base.updated_hlc = state.base.created_hlc;
        state.base.copied_hlc = None;
    }
}

/// Applies a single-item cross-Space bridge grant (`CD-19`) onto an outbound copy of
/// `ReplicaState` so a `WorkOnly` / `PersonalOnly` peer accepts the item into `target_space`
/// with the bridge's ephemeral auto-burn TTL without modifying the sender's local item.
fn apply_bridge_to_replica_state(state: &mut ReplicaState, grant: &BridgedItemEnvelope) {
    state.base.expires_at_ms = grant.expires_at_ms;
    state
        .mutations
        .retain(|m| !matches!(m, PasteMutation::SetSpace { .. }));
    let hlc = state.base.updated_hlc.max(state.base.created_hlc);
    state.mutations.push(PasteMutation::SetSpace {
        item_id: state.base.id,
        space_id: grant.target_space,
        hlc,
    });
}

const DIRECT_PAGE: u32 = 32;
const MAILBOX_PAGE: u32 = 8;

impl UniSyncEngine {
    /// Active peers that acknowledged the current local clipboard revision.
    pub fn clipboard_delivery_acks(&self, item: Uuid) -> Result<Vec<DeviceId>, EngineError> {
        let (circle, _) = self.circle_id_and_epoch()?;
        Ok(self.storage.clipboard_delivery_acks(circle, item)?
            .into_iter().filter(|peer| self.replica_peer(*peer).is_some()).collect())
    }

    pub fn clipboard_delivery_declines(&self, item: Uuid) -> Result<Vec<(DeviceId, ReplicaDeclineReason)>, EngineError> {
        let (circle, _) = self.circle_id_and_epoch()?;
        Ok(self.storage.clipboard_delivery_declines(circle, item)?
            .into_iter().filter(|(peer, _)| self.replica_peer(*peer).is_some()).collect())
    }

    /// Delivery eligibility is independent of presence. Peers with an older
    /// build, incompatible role or excluded platform do not owe this revision an ACK.
    pub fn clipboard_delivery_audience(
        &self,
        item: Uuid,
    ) -> Result<(Vec<DeviceId>, Vec<DeviceId>), EngineError> {
        let (circle, _) = self.circle_id_and_epoch()?;
        let scope = self.storage.item_replication_scope(item)?;
        let space = self.storage.outbound_space(item)?;
        let mut eligible = Vec::new();
        let mut gated = Vec::new();
        for peer in self
            .active_members()
            .into_iter()
            .filter(|p| p.device_id != self.device_id())
        {
            let allowed = scope.is_some_and(|scope| scope.allows(peer.platform))
                && space.is_some_and(|space| {
                    self.replication_permission(
                        item,
                        space,
                        &peer,
                        self.connectivity
                            .supports_spaces_in(&self.storage, circle, &peer),
                    )
                    .0
                });
            if allowed {
                eligible.push(peer.device_id);
            } else {
                gated.push(peer.device_id);
            }
        }
        Ok((eligible, gated))
    }

    /// A stored ACK is historical evidence, even after a peer loses access.
    /// Limit the displayed confirmations to this revision's current audience.
    pub fn clipboard_delivery_receipts(
        &self,
        item: Uuid,
    ) -> Result<(Vec<DeviceId>, Vec<DeviceId>), EngineError> {
        let (eligible, gated) = self.clipboard_delivery_audience(item)?;
        let mut confirmed = self.clipboard_delivery_acks(item)?;
        confirmed.retain(|peer| eligible.contains(peer));
        Ok((confirmed, gated))
    }

    /// Expedite an existing Circle revision without rewriting the OS clipboard, promoting
    /// the item for every peer, or granting access. Unacknowledged revisions are already
    /// durable in replica_state and will be retried on reconnect.
    pub async fn sync_clip_to_peer(
        self: &Arc<Self>,
        item: Uuid,
        id: DeviceId,
    ) -> Result<bool, EngineError> {
        let peer = self.member_profile(id)?;
        let (circle, _) = self.circle_id_and_epoch()?;
        let mut state = self
            .storage
            .replica_for_delivery(circle, item)?
            .ok_or_else(|| EngineError::State("Clip unavailable for Circle sync".into()))?;
        let link = self
            .peer_links
            .read()
            .await
            .get(&id)
            .filter(|l| !l.is_closed())
            .cloned();
        let supports_spaces = link
            .as_ref()
            .map(|l| l.supports_spaces)
            .unwrap_or_else(|| self.last_known_spaces_support(&peer));
        if !self.storage.is_clipboard_item_visible(item)?
            || self
                .prepare_replica(&mut state, &peer, supports_spaces)
                .is_err()
        {
            return Err(EngineError::State(
                "Clip unavailable for this device. Check Space permissions and the peer version."
                    .into(),
            ));
        }
        if self.clipboard_delivery_acks(item)?.contains(&id) {
            return Ok(true);
        }
        if let Some(link) = link {
            if self.negotiate_replica_hello(&link).await {
                self.storage
                    .expedite_live_offer(id, item, now_unix_ms() as i64)?;
                self.send_live_offer(&link, circle, item, false).await;
                if !self.clipboard_delivery_acks(item)?.contains(&id) {
                    self.send_history_replica(&link, circle, item).await;
                }
            } else if self
                .legacy_replica_peers
                .lock()
                .expect("legacy replicas")
                .contains(&id)
            {
                // A legacy PushPaste is a live, Circle-wide operation with no ACK.
                // Re-read the original revision before making a legacy projection.
                let Some(mut original) = self.storage.replica_for_delivery(circle, item)? else {
                    return Ok(false);
                };
                if self.prepare_replica(&mut original, &peer, false).is_err()
                    || original.scope != SharingScope::Circle
                    || !legacy_base_only(&original)
                    || original.base.is_deleted
                    || original
                        .base
                        .expires_at_ms
                        .is_some_and(|t| t <= now_unix_ms())
                {
                    return Err(EngineError::State(
                        "This revision requires an updated peer".into(),
                    ));
                }
                tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    self.send_via_link(&link, &WireMessage::PushPaste(original.base)),
                )
                .await
                .map_err(|_| EngineError::State("Legacy send timed out".into()))??;
            }
        } else {
            self.retry_peer(id);
            self.mailbox_wake.notify_one();
        }
        self.replica_wake.notify_one();
        Ok(self.clipboard_delivery_acks(item)?.contains(&id))
    }

    /// Project only the default Personal classification for pre-Spaces clients.
    /// Never downgrade Work or a temporary bridge to an unrestricted legacy paste.
    fn prepare_replica(
        &self,
        state: &mut ReplicaState,
        peer: &DeviceProfile,
        supports_spaces: bool,
    ) -> Result<Option<SpaceId>, ()> {
        let id = state.base.id;
        let (allowed, grant) = self.can_replicate_item_to_peer(id, peer, supports_spaces);
        if !allowed || !state.scope.allows(peer.platform) {
            return Err(());
        }
        if !self.revision_capable_peers.lock().expect("revision peers lock").contains(&peer.device_id) {
            project_legacy_replica(state);
        }
        if !supports_spaces {
            if replica_state_space(state) != SpaceId::Personal {
                return Err(());
            }
            state
                .mutations
                .retain(|m| !matches!(m, PasteMutation::SetSpace { .. }));
        } else if let Some(grant) = grant {
            apply_bridge_to_replica_state(state, &grant);
            return Ok(Some(grant.source_space));
        }
        Ok(None)
    }

    /// Transport calls this on both sides after authenticating and registering the link.
    pub(super) async fn on_peer_ready(self: &Arc<Self>, peer_id: DeviceId) {
        self.revision_capable_peers.lock().expect("revision peers lock").remove(&peer_id);
        self.resume_peer_transfers(peer_id);
        if let Err(error) = self.storage.wake_clipboard_downloads() {
            warn!("could not wake clipboard downloads: {error}");
        }
        self.reset_clipboard_policy_exchange(peer_id);
        self.replica_hello_cache
            .lock()
            .expect("replica hello cache")
            .remove(&peer_id);
        self.replica_pages
            .lock()
            .expect("replication pages")
            .remove(&peer_id);
        self.delete_notice_scans.lock().expect("delete scans").remove(&peer_id);
        self.replica_wake.notify_one();
        // Propagate our Personal Circle UserIdentityKeys so all our own devices share one Team UserId.
        let eng = Arc::clone(self);
        tokio::spawn(async move {
            eng.sync_user_identity_to_personal_peer(peer_id).await;
        });
    }

    // A peer can save a clip and lose its receipt. Repair on connection and on
    // new deletions, including those relayed through an already connected peer.
    pub(super) fn request_delete_repair(&self) {
        self.delete_notice_scans.lock().expect("delete scans").clear();
        self.replica_wake.notify_one();
    }

    async fn send_delete_notices(&self, link: &ActivePeerLink) {
        let id = link.device_id;
        let Some((circle, peer)) = self.replica_peer(id) else { return };
        let mask = self.replica_space_mask(&peer, link.supports_spaces) & self.local_allowed_spaces();
        {
            // A bounded rescan covers one-way delivery during reconciliation.
            // Coalesce repeated wakeups and keep the normal history queue independent.
            let mut scans = self.delete_notice_scans.lock().expect("delete scans");
            scans.retain(|_, (when, _)| when.elapsed() < std::time::Duration::from_secs(30));
            if scans.get(&id).is_some_and(|(_, prior)| *prior == mask) { return }
            scans.insert(id, (Instant::now(), mask));
        }
        let mut after = String::new();
        while !link.is_closed() {
            let storage = self.storage.clone();
            let Ok(Ok((last, mut notices))) = tokio::task::spawn_blocking(move || {
                storage.pending_delete_notices(circle, id, peer.platform, mask, &after, DIRECT_PAGE)
            }).await else {
                self.delete_notice_scans.lock().expect("delete scans").remove(&id);
                return;
            };
            if last.is_empty() { return }
            after = last;
            if notices.is_empty() { continue }
            let Some((current, peer)) = self.replica_peer(id) else { return };
            if current != circle { return }
            let allowed = self.replica_space_mask(&peer, link.supports_spaces) & self.local_allowed_spaces();
            notices.retain(|n| n.scope.allows(peer.platform)
                && crate::spaces::can_sync_space_to_peer(n.space, allowed));
            if notices.is_empty() { continue }
            let msg = WireMessage::ReplicaDeleteNotices(notices);
            if !matches!(tokio::time::timeout(
                std::time::Duration::from_secs(2), self.send_via_link(link, &msg),
            ).await, Ok(Ok(()))) {
                // Retry on the next normal replication tick after a transient failure.
                self.delete_notice_scans.lock().expect("delete scans").remove(&id);
                return;
            }
        }
    }

    pub(super) fn receive_delete_notices(
        &self, from_peer: DeviceId, supports_spaces: bool, notices: Vec<ReplicaDeleteNotice>,
    ) {
        if notices.len() > DIRECT_PAGE as usize { return }
        for notice in notices {
            let Some((circle, peer)) = self.replica_peer(from_peer) else { return };
            let mask = self.local_allowed_spaces() & self.replica_space_mask(&peer, supports_spaces);
            if !notice.scope.allows(peer.platform) || !notice.scope.allows(self.local_profile().platform)
            {
                continue;
            }
            if let Ok(true) = self.storage.apply_delete_notice(circle, &notice, mask) {
                self.clock.observe(notice.deleted);
                self.remove_clipboard_bridge(notice.item_id);
                let _ = self.events.send(EngineEvent::ItemMutated(PasteMutation::Delete {
                    item_id: notice.item_id, hlc: notice.deleted,
                }));
                self.request_delete_repair();
            }
        }
    }

    async fn negotiate_replica_hello(&self, link: &ActivePeerLink) -> bool {
        let gen = link.generation();
        if let Some((cached_gen, ok)) = self
            .replica_hello_cache
            .lock()
            .expect("replica hello cache")
            .get(&link.device_id)
            .copied()
        {
            if cached_gen == gen && ok {
                return true;
            }
        }
        let revisions = matches!(
            Self::replica_exchange(link, self, &WireMessage::ReplicaRevisionHello).await,
            Some(WireMessage::ReplicaRevisionHello)
        );
        if revisions {
            self.revision_capable_peers.lock().expect("revision peers lock").insert(link.device_id);
        }
        let negotiated = revisions || matches!(
            Self::replica_exchange(link, self, &WireMessage::ReplicaHello).await,
            Some(WireMessage::ReplicaHello)
        );
        if negotiated {
            self.replica_hello_cache
                .lock()
                .expect("replica hello cache")
                .insert(link.device_id, (gen, true));
        }
        negotiated
    }

    fn relay_circle_context(&self) -> Option<(CircleId, u64, Zeroizing<[u8; 32]>)> {
        let guard = self.circle.read().expect("circle lock");
        let circle = guard.as_ref()?;
        if circle.key_status() == KeyStatus::Stale {
            return None;
        }
        Some((
            circle.circle_id(),
            circle.rotation_epoch().body.epoch,
            Zeroizing::new(*circle.epoch_secret_key()),
        ))
    }

    pub(super) fn replica_peer(&self, id: DeviceId) -> Option<(CircleId, DeviceProfile)> {
        let circle = self.circle.read().expect("circle lock");
        let circle = circle.as_ref()?;
        Some((circle.circle_id(), circle.find_member(&id)?.clone()))
    }

    pub(super) async fn replica_exchange(
        link: &ActivePeerLink,
        engine: &Self,
        msg: &WireMessage,
    ) -> Option<WireMessage> {
        engine.exchange_with_timeout(link, msg, std::time::Duration::from_secs(2)).await
    }

    pub(super) async fn exchange_with_timeout(
        &self,
        link: &ActivePeerLink,
        msg: &WireMessage,
        timeout: std::time::Duration,
    ) -> Option<WireMessage> {
        tokio::time::timeout(timeout, async {
            let (mut send, mut recv) = self.open_bi_on_link(link).await.ok()?;
            send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
            send.write_wire(msg).await.ok()?;
            let response = recv.read_wire().await.ok().flatten();
            send.finish().await;
            response
        })
        .await
        .ok()
        .flatten()
    }

    async fn send_history_replica(&self, link: &ActivePeerLink, circle: CircleId, id: Uuid) -> bool {
        if link.is_closed() {
            return false;
        }
        let Some((current_circle, peer)) = self.replica_peer(link.device_id) else {
            return false;
        };
        let Ok(Some(mut state)) =
            self.storage
                .direct_history_replica(circle, peer.device_id, id, now_unix_ms() as i64)
        else {
            return false;
        };
        if current_circle != circle {
            return false;
        }
        let original = state.clone();
        let Ok(bridge_source) = self.prepare_replica(&mut state, &peer, link.supports_spaces)
        else {
            return false;
        };
        let Some(wire_digest) = replica_state_digest(&state) else {
            return false;
        };
        let legacy_digest = legacy_copy_time_digest(&state);
        let local_digest = if original == state {
            wire_digest
        } else {
            let Some(digest) = replica_state_digest(&original) else {
                return false;
            };
            digest
        };
        let message = WireMessage::ReplicaPush {
            bridge_source,
            state: Box::new(state),
            revision_digest: Some(wire_digest),
            live: false,
        };
        let reply = Self::replica_exchange(link, self, &message).await;
        if let Some(WireMessage::ReplicaDeclined { item_id, digest, reason }) = reply {
            if item_id == id && (digest == wire_digest || Some(digest) == legacy_digest) {
                self.record_replica_decline(peer.device_id, id, local_digest, reason);
            }
            return false;
        }
        if let Some(WireMessage::ReplicaAck { item_id, digest }) = reply {
            if item_id == id
                && (digest == wire_digest || Some(digest) == legacy_digest)
                && self
                    .storage
                    .acknowledge_direct_replica(link.device_id, id, local_digest)
                    .is_ok()
            {
                let _ = self.events.send(EngineEvent::ClipboardDeliveryChanged(id));
                return true;
            }
        }
        false
    }

    async fn send_live_offer(
        &self,
        link: &ActivePeerLink,
        circle: CircleId,
        id: Uuid,
        legacy: bool,
    ) -> bool {
        if link.is_closed() {
            return false;
        }
        let Some((current_circle, peer)) = self.replica_peer(link.device_id) else {
            return false;
        };
        if current_circle != circle {
            return false;
        }
        let Ok(Some(mut offer)) = self.storage.claim_live_offer(
            circle,
            peer.device_id,
            peer.platform,
            id,
            now_unix_ms() as i64,
        ) else {
            return false;
        };
        let Ok(bridge_source) =
            self.prepare_replica(&mut offer.state, &peer, link.supports_spaces && !legacy)
        else {
            return false;
        };
        if legacy {
            // Legacy peers may relay a PushPaste without an audience or a live ACK.
            // Do NOT clear `browser_relay_offer` here so Web Companion stays reachable.
            if offer.state.scope == SharingScope::Circle && legacy_base_only(&offer.state) {
                let msg = WireMessage::PushPaste(offer.state.base);
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    self.send_via_link(link, &msg),
                )
                .await;
            }
            return true;
        }
        let Some(expected_ack_digest) = replica_state_digest(&offer.state) else {
            return false;
        };
        let legacy_digest = legacy_copy_time_digest(&offer.state);
        let msg = WireMessage::ReplicaPush {
            bridge_source,
            state: Box::new(offer.state),
            revision_digest: Some(expected_ack_digest),
            live: true,
        };
        let reply = Self::replica_exchange(link, self, &msg).await;
        if let Some(WireMessage::ReplicaDeclined { item_id, digest, reason }) = reply {
            if item_id == id && (digest == expected_ack_digest || Some(digest) == legacy_digest) {
                self.record_replica_decline(peer.device_id, id, offer.digest, reason);
            }
            return false;
        }
        if let Some(WireMessage::ReplicaAck { item_id, digest }) = reply {
            if item_id == id
                && (digest == expected_ack_digest || Some(digest) == legacy_digest)
                && self
                    .storage
                    .finish_live_offer(peer.device_id, id, &offer.capture_id, offer.digest)
                    .is_ok()
            {
                let _ = self.events.send(EngineEvent::ClipboardDeliveryChanged(id));
                return true;
            }
        }
        false
    }

    fn record_replica_decline(&self, peer: DeviceId, item: Uuid, digest: [u8; 32], reason: ReplicaDeclineReason) {
        if let Err(error) = self.storage.decline_replica(peer, item, digest, reason) {
            tracing::warn!(%error, "could not record clipboard delivery decline");
        } else {
            debug!(?reason, "peer declined clipboard revision");
            let _ = self.events.send(EngineEvent::ClipboardDeliveryChanged(item));
        }
    }

    pub(super) async fn live_replica_recipients_for_space(
        &self,
        scope: SharingScope,
        item_space: SpaceId,
        bridge_grant: Option<&BridgedItemEnvelope>,
    ) -> Vec<DeviceId> {
        if scope == SharingScope::Local {
            return Vec::new();
        }
        let now = now_unix_ms();
        let ids: Vec<_> = self
            .peer_links
            .read()
            .await
            .values()
            .filter(|link| {
                !link.is_closed()
                    && (link.supports_spaces || item_space == SpaceId::Personal)
            })
            .map(|link| (link.device_id, link.supports_spaces))
            .collect();
        ids.into_iter()
            .filter_map(|(id, supports_spaces)| {
                let (_, peer) = self.replica_peer(id)?;
                let grant = if supports_spaces { bridge_grant } else { None };
                (scope.allows(peer.platform)
                    && crate::spaces::should_sync_record_to_peer(
                        item_space,
                        self.effective_peer_allowed_spaces(&peer),
                        grant,
                        now,
                    ))
                .then_some(id)
            })
            .collect()
    }

    // The receiver ignores older live clocks. Drain the durable outbox in capture
    // order, with one worker per peer and one coalesced wakeup while it is busy.
    pub(super) fn queue_live_replica(self: &Arc<Self>, peers: Vec<DeviceId>) {
        for peer in peers {
            if self.live_sends.lock().expect("live sends").insert(peer, true).is_some() {
                continue;
            }
            let engine = self.clone();
            self.runtime.spawn(async move {
                loop {
                    {
                        let mut workers = engine.live_sends.lock().expect("live sends");
                        if workers.get(&peer) != Some(&true) {
                            workers.remove(&peer);
                            return;
                        }
                        workers.insert(peer, false);
                    }
                    engine.drain_live_offers(peer).await;
                }
            });
        }
    }

    async fn drain_live_offers(&self, peer: DeviceId) {
        let Some((circle, _)) = self.replica_peer(peer) else { return };
        let Some(link) = self.peer_links.read().await.get(&peer).cloned() else { return };
        if link.is_closed() {
            return;
        }
        let negotiated = self.negotiate_replica_hello(&link).await;
        if !negotiated && !self.legacy_replica_peers.lock().expect("legacy replicas").contains(&peer) {
            return;
        }
        'pages: while let Ok(due) = self.storage.due_live_offers(circle, peer, now_unix_ms() as i64, DIRECT_PAGE) {
            let full = due.len() == DIRECT_PAGE as usize;
            let mut progressed = false;
            for (item, deadline) in due {
                if link.is_closed() {
                    return;
                }
                // Only negotiated peers can receive superseded copies via history.
                if negotiated && self.storage.coalesce_late_live_offers(
                    circle, peer, deadline, now_unix_ms() as i64,
                ).unwrap_or(false) {
                    self.replica_wake.notify_one();
                    continue 'pages;
                }
                progressed |= self.send_live_offer(&link, circle, item, !negotiated).await;
            }
            if !full || !progressed {
                return;
            }
        }
    }

    pub(super) async fn deliver_replica_pages(self: &Arc<Self>) {
        let links: Vec<(DeviceId, ActivePeerLink)> = self
            .peer_links
            .read()
            .await
            .iter()
            .filter(|(_, link)| !link.is_closed())
            .map(|(peer, link)| (*peer, link.clone()))
            .collect();
        if links.is_empty() {
            return;
        }
        // Fan out replication concurrently per peer so a single slow or half-open peer
        // never head-of-line blocks clip/OTP delivery to healthy peers.
        let mut fanout = JoinSet::new();
        for (peer, link) in links {
            if link.supports_delete_notices {
                let engine = self.clone();
                let repair_link = link.clone();
                fanout.spawn(async move { engine.send_delete_notices(&repair_link).await });
            }
            let engine = self.clone();
            fanout.spawn(async move {
                if let Some((circle, _)) = engine.replica_peer(peer) {
                    engine.exchange_clipboard_rule(&link, circle).await;
                }
                engine.deliver_replica_page(peer).await;
            });
        }
        while fanout.join_next().await.is_some() {}
    }

    async fn deliver_replica_page(self: &Arc<Self>, peer_id: DeviceId) {
        let Some((circle, peer)) = self.replica_peer(peer_id) else {
            return;
        };
        let Some(link) = self
            .peer_links
            .read()
            .await
            .get(&peer_id)
            .filter(|link| !link.is_closed())
            .cloned()
        else {
            return;
        };
        let audience = self.replica_audience(&peer, link.supports_spaces);
        let mut after = self
            .replica_pages
            .lock()
            .expect("replication pages")
            .get(&peer_id)
            .cloned()
            .unwrap_or_default();
        let mut negotiated = false;
        let mut made_progress = false;
        let started = Instant::now();
        if self.storage.due_live_offers(circle, peer_id, now_unix_ms() as i64, 1)
            .is_ok_and(|due| !due.is_empty())
        {
            self.queue_live_replica(vec![peer_id]);
        }
        let scan_revision = self.storage.replica_scan_revision().ok();
        if after.is_empty() && scan_revision.is_some_and(|revision| {
            self.idle_replica_scans.lock().expect("clipboard replica scans").get(&peer_id)
                .is_some_and(|scan| revision == scan.revision
                    && scan.checked_at.elapsed() < std::time::Duration::from_secs(10))
        }) {
            return;
        }
        let mut slice_capped = false;
        loop {
            let Ok(page) =
                self.storage
                    .pending_replicas(circle, peer_id, peer.platform, &audience, &after, DIRECT_PAGE)
            else {
                return;
            };
            if page.is_empty() {
                if after.is_empty() {
                    if let Some(revision) = scan_revision {
                        let mut idle = self.idle_replica_scans.lock().expect("clipboard replica scans");
                        idle.retain(|_, scan| scan.checked_at.elapsed() < std::time::Duration::from_secs(10));
                        idle.insert(peer_id, super::IdleReplicaScan { revision, checked_at: Instant::now() });
                    }
                }
                after.clear();
                break;
            }
            if !negotiated {
                if !self.negotiate_replica_hello(&link).await {
                    return;
                }
                negotiated = true;
            }
            let has_more = page.len() == DIRECT_PAGE as usize;
            for (_, state) in page {
                after = state.base.id.to_string();
                if self.send_history_replica(&link, circle, state.base.id).await {
                    made_progress = true;
                }
                if link.is_closed() {
                    break;
                }
                if started.elapsed() >= std::time::Duration::from_secs(2) {
                    slice_capped = true;
                    break;
                }
            }
            if link.is_closed() || slice_capped {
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
        if slice_capped && made_progress && !link.is_closed() {
            self.replica_wake.notify_one();
        }
    }

    pub(super) fn receive_replica_revision(
        &self, from_peer: DeviceId, state: ReplicaState, live: bool,
        bridge_source: Option<SpaceId>, revision_digest: Option<[u8; 32]>,
    ) -> Result<Option<WireMessage>, StorageError> {
        if self.replica_peer(from_peer).is_none() {
            return Ok(None);
        }
        let id = state.base.id;
        let digest = revision_digest.or_else(|| replica_state_digest(&state))
            .ok_or_else(|| StorageError::Replication("could not identify clipboard revision".into()))?;
        let decline = |reason| Ok(Some(WireMessage::ReplicaDeclined {
            item_id: id, digest, reason,
        }));
        let incoming_space = replica_state_space(&state);
        if !state.scope.allows(self.local_profile().platform)
            || !crate::spaces::can_sync_space_to_peer(incoming_space, self.local_allowed_spaces())
        {
            return decline(ReplicaDeclineReason::Scope);
        }
        if bridge_source.is_some_and(|source| {
            source == incoming_space || state.base.expires_at_ms.is_none_or(|t| t <= now_unix_ms())
        }) {
            return decline(ReplicaDeclineReason::Invalid);
        }
        if revision_digest.is_some() {
            self.revision_capable_peers.lock().expect("revision peers lock").insert(from_peer);
        }
        let (changed, local_digest) = match self.storage.accept_replica_with_bridge(
            &state, live.then_some(from_peer), bridge_source.is_some(), Some(self.device_id()),
        ) {
            Ok(result) => result,
            Err(StorageError::ReplicaEvicted) if revision_digest.is_none() => {
                return Ok(Some(WireMessage::ReplicaAck { item_id: id, digest }));
            }
            Err(StorageError::ReplicaEvicted) => return decline(ReplicaDeclineReason::Evicted),
            Err(
                StorageError::Replication(_)
                | StorageError::MutationTooLarge { .. }
                | StorageError::UnsafePath(_),
            ) => {
                return decline(ReplicaDeclineReason::Invalid);
            }
            Err(error) => return Err(error),
        };
        if let Some((record, applied_live)) = changed {
            self.clock.observe(record.updated_hlc);
            if record.is_deleted {
                self.remove_clipboard_bridge(record.id);
                self.request_delete_repair();
            }
            self.maybe_emit_remote_otp_event(&record);
            if applied_live {
                self.events.send_live_paste(record, state.base.updated_hlc);
            } else {
                let _ = self.events.send(EngineEvent::RemoteHistoryUpdated(record));
            }
        }
        // The sender already has this revision. This also avoids echo on relays.
        self.storage.acknowledge_replica(from_peer, id, local_digest)?;
        Ok(Some(WireMessage::ReplicaAck {
            item_id: id,
            digest,
        }))
    }

    pub(super) async fn exchange_mailboxes(self: &Arc<Self>) {
        let Some(relay) = self.relay.read().expect("relay lock").clone() else {
            return;
        };
        // Refuse ALL offline relay traffic while the local circle key is stale (post-revocation)
        // so plaintext is never encrypted under a revoked member's key. Key mailbox routes on
        // `rotation_epoch` so benign member additions/renames never strand pending offline items.
        let Some((circle, epoch, epoch_key)) = self.relay_circle_context() else {
            return;
        };
        let same_relay_context = || {
            self.relay_circle_context()
                .is_some_and(|(c, e, _)| c == circle && e == epoch)
        };
        self.publish_browser_offers(&relay, circle, epoch, &epoch_key)
            .await;
        for peer in self.active_members() {
            let id = peer.device_id;
            if id == self.device_id() || self.replica_peer(id).is_none() {
                continue;
            }
            let Some((incoming, incoming_key)) =
                mailbox_key(&self.identity, circle, &epoch_key, &peer, id)
            else {
                continue;
            };
            let Some((outgoing, outgoing_key)) =
                mailbox_key(&self.identity, circle, &epoch_key, &peer, self.device_id())
            else {
                continue;
            };
            let tag = hex::encode(compute_relay_routing_tag(incoming, epoch));
            let checkpoint = relay.checkpoint_key(&tag);
            if let Ok(after) = self.storage.mailbox_checkpoint(&checkpoint) {
                if let Ok(entries) = relay.poll_mailbox(&tag, after).await {
                    for entry in entries {
                        if !same_relay_context() {
                            return;
                        }
                        let envelope = entry.envelope;
                        if envelope.epoch == epoch && envelope.ciphertext.len() <= 256 * 1024 + 1024
                        {
                            match open_relay_envelope(incoming, &incoming_key, &envelope) {
                                Ok(WireMessage::ReplicaPush {
                                    state,
                                    bridge_source,
                                    revision_digest,
                                    ..
                                }) => {
                                    match self.receive_replica_revision(id, *state, false, bridge_source, revision_digest) {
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
                                                .is_err() {
                                                tracing::warn!("could not publish a clipboard mailbox response");
                                                break;
                                            }
                                        }
                                        Err(StorageError::Sqlite(_)) => break,
                                        Err(error) => tracing::warn!(%error, "could not apply a clipboard mailbox revision"),
                                        Ok(None) => {}
                                    }
                                }
                                Ok(WireMessage::ReplicaAck { item_id, digest }) => {
                                    // An old peer ACKs the projected Personal state, which
                                    // may have a different digest from our local revision.
                                    let mut local_digest = digest;
                                    if let Ok(Some(mut current)) =
                                        self.storage.replica_for_delivery(circle, item_id)
                                    {
                                        let original = replica_state_digest(&current);
                                        if self.prepare_replica(
                                            &mut current,
                                            &peer,
                                            self.last_known_spaces_support(&peer),
                                        ).is_ok() && (replica_state_digest(&current) == Some(digest)
                                            || legacy_copy_time_digest(&current) == Some(digest))
                                        {
                                            local_digest = original.unwrap_or(digest);
                                        }
                                    }
                                    if self
                                        .storage
                                        .acknowledge_replica(id, item_id, local_digest)
                                        .is_err()
                                    {
                                        break;
                                    }
                                    let _ = self
                                        .events
                                        .send(EngineEvent::ClipboardDeliveryChanged(item_id));
                                }
                                Ok(WireMessage::ReplicaDeclined { item_id, digest, reason }) => {
                                    if let Ok(Some(mut current)) = self.storage.replica_for_delivery(circle, item_id) {
                                        let local = replica_state_digest(&current);
                                        if self.prepare_replica(&mut current, &peer, self.last_known_spaces_support(&peer)).is_ok()
                                            && (replica_state_digest(&current) == Some(digest)
                                                || legacy_copy_time_digest(&current) == Some(digest))
                                        {
                                            if let Some(local) = local {
                                                self.record_replica_decline(id, item_id, local, reason);
                                            }
                                        }
                                    }
                                }
                                Ok(WireMessage::ClipboardDownloadPolicyExchange {
                                    circle_id,
                                    update: Some(rule),
                                }) if circle_id == circle => {
                                    if let Err(error) = self.accept_clipboard_rule(circle, rule) {
                                        if matches!(error, EngineError::Storage(_)) {
                                            break;
                                        }
                                        debug!("mailbox clipboard download rule rejected: {error}");
                                    }
                                }
                                Ok(WireMessage::CircleUpdate(ep))
                                    if ep.body.circle_id == circle =>
                                {
                                    if let Err(error) = self
                                        .apply_circle_sync(
                                            id,
                                            circle,
                                            false,
                                            vec![ep],
                                            None,
                                            CircleSyncMode::Push,
                                        )
                                        .await
                                    {
                                        if matches!(error, EngineError::Storage(_)) {
                                            break;
                                        }
                                        debug!("mailbox circle update rejected: {error}");
                                    }
                                }
                                Ok(WireMessage::CircleSyncResponse {
                                    circle_id,
                                    full_chain,
                                    epochs,
                                    ..
                                }) if circle_id == circle => {
                                    // Never install circle secret key grants from an offline relay.
                                    if let Err(error) = self
                                        .apply_circle_sync(
                                            id,
                                            circle,
                                            full_chain,
                                            epochs,
                                            None,
                                            CircleSyncMode::Push,
                                        )
                                        .await
                                    {
                                        if matches!(error, EngineError::Storage(_)) {
                                            break;
                                        }
                                        debug!("mailbox circle sync rejected: {error}");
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

            if self.online(id).await {
                continue;
            }
            let route =
                relay.checkpoint_key(&hex::encode(compute_relay_routing_tag(outgoing, epoch)));
            let circle_head_snapshot = {
                let guard = self.circle.read().expect("circle lock");
                guard
                    .as_ref()
                    .filter(|c| c.circle_id() == circle)
                    .and_then(|c| {
                        let hash = c.head_hash().ok()?;
                        Some((
                            c.current_epoch(),
                            hex::encode(hash),
                            c.snapshot().epoch_chain.clone(),
                        ))
                    })
            };
            if let Some((head_epoch, head_hash_hex, chain)) = circle_head_snapshot {
                let key = format!("circle-head/mailbox/{route}");
                let now = now_unix_ms();
                let last = self
                    .storage
                    .read_config(&key)
                    .ok()
                    .flatten()
                    .and_then(|value| {
                        serde_json::from_str::<(u64, String, u64)>(&value).ok()
                    });
                if !last.is_some_and(|(ep_num, hash_hex, posted)| {
                    ep_num == head_epoch
                        && hash_hex == head_hash_hex
                        && now.saturating_sub(posted) < 12 * 60 * 60 * 1_000
                }) {
                    let message = WireMessage::CircleSyncResponse {
                        circle_id: circle,
                        full_chain: true,
                        epochs: chain.clone(),
                        key_grant: None,
                    };
                    let fits_relay = unisync_protocol::encode_frame(&message)
                        .map(|f| f.len() <= 200 * 1024)
                        .unwrap_or(false);
                    let outbound = if fits_relay {
                        Some(message)
                    } else {
                        chain.last().cloned().map(WireMessage::CircleUpdate)
                    };
                    if let Some(outbound) = outbound {
                        if relay
                            .upload_message(outgoing, epoch, &outgoing_key, &outbound, 86_400)
                            .await
                            .is_ok()
                        {
                            if let Ok(value) = serde_json::to_string(&(head_epoch, head_hash_hex, now))
                            {
                                let _ = self.storage.write_config(&key, &value);
                            }
                        }
                    }
                }
            }
            if let Ok(Some(rule)) = self.shared_clipboard_rule(circle) {
                let key = format!("clipboard-download/mailbox/{route}");
                let now = now_unix_ms();
                let last = self
                    .storage
                    .read_config(&key)
                    .ok()
                    .flatten()
                    .and_then(|value| {
                        serde_json::from_str::<(unisync_protocol::HlcTimestamp, u64)>(&value).ok()
                    });
                if !last.is_some_and(|(revision, posted)| {
                    revision == rule.revision && now.saturating_sub(posted) < 12 * 60 * 60 * 1_000
                }) {
                    let revision = rule.revision;
                    let message = WireMessage::ClipboardDownloadPolicyExchange {
                        circle_id: circle,
                        update: Some(rule),
                    };
                    if relay
                        .upload_message(outgoing, epoch, &outgoing_key, &message, 86_400)
                        .await
                        .is_ok()
                    {
                        if let Ok(value) = serde_json::to_string(&(revision, now)) {
                            let _ = self.storage.write_config(&key, &value);
                        }
                    }
                }
            }
            let supports_spaces = self.last_known_spaces_support(&peer);
            let Ok(page) = self.storage.pending_mailbox_replicas(
                circle,
                id,
                peer.platform,
                &route,
                &self.replica_audience(&peer, supports_spaces),
                MAILBOX_PAGE,
            ) else {
                continue;
            };
            for state in page {
                if !same_relay_context() {
                    return;
                }
                let Ok(Some(state)) = self.storage.replica_for_recipient(circle, state.base.id, Some(peer.device_id))
                else {
                    continue;
                };
                let original_state = state.clone();
                let mut outbound_state = state;
                let Ok(bridge_source) =
                    self.prepare_replica(&mut outbound_state, &peer, supports_spaces)
                else {
                    continue;
                };
                let msg = WireMessage::ReplicaPush {
                    bridge_source,
                    revision_digest: replica_state_digest(&outbound_state),
                    state: Box::new(outbound_state),
                    live: false,
                };
                if relay
                    .upload_message(outgoing, epoch, &outgoing_key, &msg, 86_400)
                    .await
                    .is_err()
                {
                    break;
                }
                if let Err(error) = self.storage.mark_mailbox_uploaded(&route, &original_state) {
                    tracing::warn!(%error, "could not save clipboard mailbox upload status");
                    break;
                }
            }
        }
    }

    pub(super) fn browser_relay_key(
        &self,
        scope: SharingScope,
        record: &PasteRecord,
    ) -> Option<String> {
        if self.circle_key_freshness() == Some(KeyStatus::Stale) {
            return None;
        }
        // The current web reader consumes the inline primary representation.
        if scope != SharingScope::Circle
            || !record
                .representations
                .iter()
                .any(|rep| rep.rep_type == record.primary_type && rep.inline_data.is_some())
        {
            return None;
        }
        self.relay
            .read()
            .expect("relay lock")
            .as_ref()
            .map(|relay| relay.checkpoint_key("browser"))
    }

    async fn publish_browser_offers(
        &self,
        relay: &RelayClient,
        circle: CircleId,
        epoch: u64,
        epoch_key: &[u8; 32],
    ) {
        let key = relay.checkpoint_key("browser");
        for _ in 0..MAILBOX_PAGE {
            if !self
                .relay_circle_context()
                .is_some_and(|(c, e, _)| c == circle && e == epoch)
            {
                return;
            }
            let Ok(mut offers) = self.storage.claim_browser_offers(
                circle,
                &key,
                self.device_id(),
                now_unix_ms() as i64,
                1,
            ) else {
                return;
            };
            let Some((capture, record)) = offers.pop() else {
                return;
            };
            if self
                .browser_relay_key(SharingScope::Circle, &record)
                .as_deref()
                != Some(&key)
            {
                continue;
            }
            let id = record.id;
            let Ok(envelope) = seal_relay_envelope_with_id(
                circle,
                epoch,
                epoch_key,
                &WireMessage::PushPaste(record),
                now_unix_ms(),
                86_400,
                capture,
            ) else {
                continue;
            };
            if relay.upload_envelope(&envelope).await.is_ok() {
                let _ = self.storage.finish_browser_offer(id, &capture.to_string());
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
) -> Option<(CircleId, Zeroizing<[u8; 32]>)> {
    let shared = Zeroizing::new(identity.x25519_dh(&peer.x25519_pub));
    if *shared == [0; 32] {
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
    let key = Zeroizing::new(hkdf_sha256_32(epoch_key, &*shared, &context).ok()?);
    let route = Zeroizing::new(
        hkdf_sha256_32(&*key, &*shared, b"unisync-pair-mailbox-route-v1").ok()?,
    );
    Some((CircleId(route[..16].try_into().ok()?), key))
}

#[cfg(test)]
mod offline_test;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::seal_relay_envelope;

    #[tokio::test]
    async fn reconnect_after_a_lost_clip_receipt_repairs_the_delete_before_undo_expires() {
        use super::super::transfer_recovery_tests::{config, pair};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let send_cfg = config(&dir.path().join("send"), "Sender");
        let mut recv_cfg = config(&dir.path().join("receive"), "Receiver");
        recv_cfg.platform = PlatformKind::Android;
        let sender = UniSyncEngine::start(send_cfg).await.unwrap();
        let receiver = UniSyncEngine::start(recv_cfg.clone()).await.unwrap();
        pair(&sender, &receiver).await;
        let peer = receiver.device_id();
        let clip = sender.capture_local_text(
            "Keep my original date".into(), None, None, &ClipboardProbe::default(),
        ).await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !sender.clipboard_delivery_acks(clip.id).unwrap().contains(&peer) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        assert!(receiver.storage.visible_item(clip.id).unwrap().is_some());
        receiver.shutdown();
        drop(receiver);
        tokio::time::timeout(Duration::from_secs(10), async {
            while sender.connected_peers().await.iter().any(|(id, _)| *id == peer) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        // Reproduce the precise durable state left by a disconnect between
        // the receiver's commit and the sender's receipt, independently of timing.
        sender.storage.with_conn(|conn| {
            assert_eq!(conn.execute(
                "DELETE FROM replica_ack WHERE peer_id = ?1 AND item_id = ?2",
                rusqlite::params![peer.to_hex(), clip.id.to_string()],
            )?, 1);
            Ok(())
        }).unwrap();
        assert!(sender.delete_item(clip.id, false).await.unwrap());
        let receiver = UniSyncEngine::start(recv_cfg).await.unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            while !receiver.storage.get_item(clip.id).unwrap().unwrap().is_deleted {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("unacknowledged clip remained visible after reconnect");
        assert!(receiver.restore_item(clip.id).await.unwrap());
        let (restored, _) = receiver.storage.visible_item(clip.id).unwrap().unwrap();
        assert_eq!(restored.plain_text_preview(), clip.plain_text_preview());
        assert_eq!(restored.last_copied_hlc(), clip.created_hlc);
        sender.shutdown();
        receiver.shutdown();
    }

    #[tokio::test]
    async fn a_live_peer_with_a_lost_receipt_gets_later_deletes_without_reconnecting() {
        use super::super::transfer_recovery_tests::{config, pair};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let origin = UniSyncEngine::start(config(&dir.path().join("origin"), "Origin")).await.unwrap();
        let other = UniSyncEngine::start(config(&dir.path().join("other"), "Other")).await.unwrap();
        let phone = UniSyncEngine::start(config(&dir.path().join("phone"), "Phone")).await.unwrap();
        pair(&origin, &other).await;
        pair(&origin, &phone).await;
        let clip = origin.capture_local_text(
            "Three-device history".into(), None, None, &ClipboardProbe::default(),
        ).await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            while ![phone.device_id(), other.device_id()].iter().all(|id| {
                origin.clipboard_delivery_acks(clip.id).unwrap().contains(id)
            }) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        // Isolate the already-connected route through the origin. The third
        // peer's Delete must be forwarded even though the phone's receipt is lost.
        let (circle, _) = other.replica_peer(origin.device_id()).unwrap();
        let author = other.device_id();
        let mut offline_delete = other.storage.replica_for_recipient(
            circle, clip.id, Some(origin.device_id()),
        ).unwrap().unwrap();
        offline_delete.mutations.insert(0, PasteMutation::Delete {
            item_id: clip.id, hlc: other.item_mutation_timestamp(clip.id).unwrap(),
        });
        other.shutdown();
        drop(other);
        origin.storage.with_conn(|conn| {
            assert_eq!(conn.execute(
                "DELETE FROM replica_ack WHERE peer_id = ?1 AND item_id = ?2",
                rusqlite::params![phone.device_id().to_hex(), clip.id.to_string()],
            )?, 1);
            Ok(())
        }).unwrap();
        let link = origin.peer_links.read().await.get(&phone.device_id()).unwrap().clone();
        origin.send_delete_notices(&link).await;
        assert!(matches!(origin.receive_replica_revision(author, offline_delete, false, None, None),
            Ok(Some(WireMessage::ReplicaAck { .. }))));
        assert!(origin.storage.get_item(clip.id).unwrap().unwrap().is_deleted);
        tokio::time::timeout(Duration::from_secs(10), async {
            while !phone.storage.get_item(clip.id).unwrap().unwrap().is_deleted {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("connected peer did not see the deletion");
        assert!(!link.is_closed());
        assert!(phone.restore_item(clip.id).await.unwrap());
        assert_eq!(phone.storage.visible_item(clip.id).unwrap().unwrap().0.last_copied_hlc(), clip.created_hlc);
        origin.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn slow_ack_backlog_delivers_newest_live_copy_and_keeps_all_history() {
        use super::super::transfer_recovery_tests::{config, pair};
        let dir = tempfile::tempdir().unwrap();
        let sender = UniSyncEngine::start(config(&dir.path().join("send"), "Sender")).await.unwrap();
        let receiver = UniSyncEngine::start(config(&dir.path().join("receive"), "Receiver")).await.unwrap();
        pair(&sender, &receiver).await;
        let peer = receiver.device_id();
        sender.connect_peer_quic(peer, receiver.local_quic_addr()).await.unwrap();
        let mut live = receiver.subscribe_urgent();
        // Simulate a busy worker so a burst larger than one page accumulates without wall-clock sleeps.
        sender.live_sends.lock().unwrap().insert(peer, false);
        let mut ids = Vec::new();
        for n in 0..DIRECT_PAGE + 8 {
            ids.push(sender.capture_local_text(format!("Backlog {n}"), None, None, &ClipboardProbe::default())
                .await.unwrap().unwrap().id);
        }
        // Earlier ACKs consumed nine seconds of the twelve-second live delivery window.
        let changed = sender.storage.with_conn(|conn| {
            Ok(conn.execute("UPDATE replica_live_offer SET expires_ms = ?1 WHERE peer_id = ?2",
                rusqlite::params![now_unix_ms() as i64 + 3_000, peer.to_hex()])?)
        }).unwrap();
        assert_eq!(changed, ids.len());
        sender.live_sends.lock().unwrap().remove(&peer);
        sender.queue_live_replica(vec![peer]);
        let newest = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if let EngineEvent::RemotePasteReceived(record) = live.recv().await.unwrap() {
                    break record.id;
                }
            }
        }).await.expect("newest copy missed its live deadline");
        assert_eq!(Some(&newest), ids.last());
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while !ids.iter().all(|id| receiver.storage.visible_item(*id).unwrap().is_some()) {
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
        }).await.expect("superseded copies must reach history");
        assert!(!matches!(live.try_recv(), Ok(EngineEvent::RemotePasteReceived(_))));
        sender.shutdown();
        receiver.shutdown();
    }

    #[tokio::test]
    async fn replica_omits_badge_deadline_until_peer_supports_revisions() {
        let dir = tempfile::tempdir().unwrap();
        let config = super::super::transfer_recovery_tests::config(dir.path(), "badge-projection");
        let engine = UniSyncEngine::start(config).await.unwrap();
        let peer = DeviceIdentity::generate();
        let profile = DeviceProfile {
            device_id: peer.device_id(),
            app_version: "0.12.3".into(),
            platform: PlatformKind::Windows,
            ed25519_pub: peer.ed25519_public_bytes(),
            x25519_pub: peer.x25519_public_bytes(),
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
            ..engine.local_profile()
        };
        engine.circle.write().unwrap().as_mut().unwrap()
            .add_member(&engine.identity, profile.clone()).unwrap();
        let record = engine.capture_local_text(
            "Your verification code is 482910.".into(), None, None, &ClipboardProbe::default(),
        ).await.unwrap().unwrap();
        let expiry = record.otp_info.as_ref().unwrap().badge_expires_at_ms.unwrap();
        let circle = engine.circle_id_and_epoch().unwrap().0;
        let mut state = engine.storage.replica_for_delivery(circle, record.id).unwrap().unwrap();
        let copied = unisync_protocol::HlcTimestamp::new(record.created_hlc.physical_ms + 1, 0, engine.device_id());
        state.base.updated_hlc = copied;
        state.base.copied_hlc = Some(Box::new(copied));

        let mut legacy = state.clone();
        engine.prepare_replica(&mut legacy, &profile, false).unwrap();
        assert_eq!(legacy.base.otp_info.as_ref().unwrap().badge_expires_at_ms, None);
        assert_eq!(legacy.base.copied_hlc.as_deref(), Some(&copied));
        assert_eq!(legacy.base.plain_text_preview(), state.base.plain_text_preview());
        assert_eq!(legacy.base.expires_at_ms, state.base.expires_at_ms);
        assert_ne!(replica_state_digest(&legacy), replica_state_digest(&state));
        let legacy_digest = legacy_copy_time_digest(&legacy);
        legacy.base.copied_hlc = None;
        assert_eq!(legacy_digest, replica_state_digest(&legacy));

        engine.revision_capable_peers.lock().unwrap().insert(profile.device_id);
        let mut current = state;
        engine.prepare_replica(&mut current, &profile, true).unwrap();
        assert_eq!(current.base.otp_info.unwrap().badge_expires_at_ms, Some(expiry));
        engine.shutdown();
    }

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
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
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
        assert_eq!((route, key.clone()), receive);
        assert_ne!(
            (route, key.clone()),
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

    #[tokio::test]
    async fn stale_key_refuses_relay_context_and_rotation_epoch_is_stable_across_member_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = crate::EngineConfig::default_for(
            dir.path().to_path_buf(),
            "RelayUnit".into(),
            PlatformKind::Linux,
        );
        cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();

        let peer = DeviceIdentity::generate();
        let peer_prof = DeviceProfile {
            device_id: peer.device_id(),
            device_name: "PeerA".into(),
            platform: PlatformKind::Windows,
            os_version: String::new(),
            app_version: String::new(),
            ed25519_pub: peer.ed25519_public_bytes(),
            x25519_pub: peer.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: Vec::new(),
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
        };
        let other = DeviceIdentity::generate();
        let other_prof = DeviceProfile {
            device_id: other.device_id(),
            device_name: "PeerB".into(),
            platform: PlatformKind::MacOs,
            os_version: String::new(),
            app_version: String::new(),
            ed25519_pub: other.ed25519_public_bytes(),
            x25519_pub: other.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: Vec::new(),
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
        };

        // AddMember & UpdateProfile MUST NOT bump rotation_epoch used for relay mailboxes.
        let initial_rot = engine.relay_circle_context().expect("current key").1;
        {
            let mut guard = engine.circle.write().unwrap();
            let c = guard.as_mut().unwrap();
            c.add_member(&engine.identity, peer_prof.clone()).unwrap();
            let mut renamed = engine.local_profile();
            renamed.device_name = "RelayUnitRenamed".into();
            c.update_profile(&engine.identity, renamed).unwrap();
        }
        assert_eq!(engine.relay_circle_context().expect("still current").1, initial_rot);

        // Apply a remote revocation WITHOUT installing the rotated key -> KeyStatus::Stale.
        let mut peer_circle =
            CircleManager::from_verified_snapshot(engine.circle_snapshot().unwrap()).unwrap();
        peer_circle.add_member(&peer, other_prof).unwrap();
        let (revoke_ep, _) = peer_circle
            .revoke_member(&peer, other.device_id(), "test-stale")
            .unwrap();
        {
            let mut guard = engine.circle.write().unwrap();
            let c = guard.as_mut().unwrap();
            let new_eps: Vec<_> = peer_circle
                .snapshot()
                .epoch_chain
                .iter()
                .filter(|e| e.body.epoch > c.current_epoch())
                .cloned()
                .collect();
            for ep in new_eps {
                c.apply_remote_epoch(ep).unwrap();
            }
            assert_eq!(c.key_status(), KeyStatus::Stale);
        }
        let _ = revoke_ep;

        // While Stale, BOTH native relay context AND browser relay key MUST be refused!
        assert!(engine.relay_circle_context().is_none());
        let sample = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: engine.device_id(),
            created_hlc: unisync_protocol::HlcTimestamp::new(1, 1, engine.device_id()),
            updated_hlc: unisync_protocol::HlcTimestamp::new(1, 1, engine.device_id()),
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash: [1u8; 32],
            representations: Vec::new(),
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
            total_size_bytes: 0,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };
        assert!(engine.browser_relay_key(SharingScope::Circle, &sample).is_none());

        engine.shutdown();
    }
}
