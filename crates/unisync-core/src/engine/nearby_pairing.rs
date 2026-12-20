//! User-approved pairing over a direct LAN-only, mutually authenticated QUIC connection.

use super::{
    enumerate_ranked_endpoints, now_unix_ms, CircleManager, DeviceId, DeviceProfile, EngineError,
    EngineEvent, KeyStatus, PeerSendStream, QuicTransport, TransportTier, UniSyncEngine,
    WireMessage,
};
use crate::network::read_wire_message;
use serde::Serialize;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use unisync_protocol::{NearbyPairingDevice, NearbyPairingMessage};
use uuid::Uuid;

const APPROVAL_WINDOW: Duration = Duration::from_secs(60);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(8);
const LAN_DIAL_TIMEOUT: Duration = Duration::from_secs(3);
const LAN_DIAL_STAGGER: Duration = Duration::from_millis(150);
const PEER_RATE_WINDOW: Duration = Duration::from_secs(60);
const PEER_MAX_ATTEMPTS_PER_WINDOW: u32 = 3;
const PEER_COOLDOWN_DURATION: Duration = Duration::from_secs(30);
const MAX_TRACKED_RATE_PEERS: usize = 128;

#[derive(Clone, Debug, Serialize)]
pub struct NearbyPairingPrompt {
    pub request_id: Uuid,
    pub device_name: String,
    pub platform: String,
    pub verification_code: String,
    pub expires_at_ms: u64,
    pub incoming: bool,
}

struct PendingPrompt {
    details: NearbyPairingPrompt,
    response: Option<oneshot::Sender<bool>>,
}

struct PeerRateLimit {
    window_start: Instant,
    attempts: u32,
    blocked_until: Option<Instant>,
}

#[derive(Default)]
pub(super) struct NearbyPairing {
    // Only one pairing request at a time, including between simultaneous initiators.
    gate: tokio::sync::Mutex<()>,
    prompt: Mutex<Option<PendingPrompt>>,
    rate_limits: Mutex<HashMap<DeviceId, PeerRateLimit>>,
}

impl NearbyPairing {
    fn check_and_record_attempt(&self, peer_id: DeviceId) -> Result<(), EngineError> {
        let now = Instant::now();
        let mut limits = self.rate_limits.lock().expect("nearby rate limit");
        limits.retain(|_, entry| {
            entry.blocked_until.is_some_and(|until| until > now)
                || now.saturating_duration_since(entry.window_start) < PEER_RATE_WINDOW
        });
        if !limits.contains_key(&peer_id) && limits.len() >= MAX_TRACKED_RATE_PEERS {
            return Err(pairing_error(
                "Too many nearby pairing requests; please wait a moment and try again",
            ));
        }
        let entry = limits.entry(peer_id).or_insert(PeerRateLimit {
            window_start: now,
            attempts: 0,
            blocked_until: None,
        });
        if entry.blocked_until.is_some_and(|until| until > now) {
            return Err(pairing_error(
                "Too many pairing requests from this device; please wait before retrying",
            ));
        }
        if now.saturating_duration_since(entry.window_start) >= PEER_RATE_WINDOW {
            entry.window_start = now;
            entry.attempts = 0;
            entry.blocked_until = None;
        }
        entry.attempts += 1;
        if entry.attempts > PEER_MAX_ATTEMPTS_PER_WINDOW {
            entry.blocked_until = Some(now + PEER_COOLDOWN_DURATION);
            return Err(pairing_error(
                "Too many pairing requests from this device; please wait before retrying",
            ));
        }
        Ok(())
    }

    fn clear_rate_limit(&self, peer_id: DeviceId) {
        self.rate_limits
            .lock()
            .expect("nearby rate limit")
            .remove(&peer_id);
    }
}

struct VisiblePrompt<'a>(&'a UniSyncEngine);

impl Drop for VisiblePrompt<'_> {
    fn drop(&mut self) {
        self.0
            .nearby_pairing
            .prompt
            .lock()
            .expect("pairing prompt")
            .take();
        let _ = self.0.events.send(EngineEvent::NearbyPairingChanged);
    }
}

impl UniSyncEngine {
    pub fn nearby_pairing_prompt(&self) -> Option<NearbyPairingPrompt> {
        self.nearby_pairing
            .prompt
            .lock()
            .expect("pairing prompt")
            .as_ref()
            .map(|prompt| prompt.details.clone())
    }

    pub fn respond_to_nearby_pairing(
        &self,
        request_id: Uuid,
        approve: bool,
    ) -> Result<(), EngineError> {
        let mut state = self.nearby_pairing.prompt.lock().expect("pairing prompt");
        let sender = state
            .as_mut()
            .filter(|prompt| prompt.details.request_id == request_id)
            .and_then(|prompt| prompt.response.take())
            .ok_or_else(|| pairing_error("This pairing request is no longer pending"))?;
        sender
            .send(approve)
            .map_err(|_| pairing_error("This pairing request has expired"))
    }

    /// Request approval on a currently discovered device. The selected advertisement is a hint;
    /// the connection must prove possession of the corresponding device identity before use.
    pub async fn request_nearby_pairing(
        self: &Arc<Self>,
        peer_id: DeviceId,
    ) -> Result<DeviceProfile, EngineError> {
        let _gate = self
            .nearby_pairing
            .gate
            .try_lock()
            .map_err(|_| pairing_error("Another pairing request is already in progress"))?;
        let discovered = self
            .discovered_peers()
            .into_iter()
            .find(|peer| peer.device_id == peer_id && peer.supports_nearby_pairing)
            .ok_or_else(|| {
                pairing_error("This nearby device is unavailable for approval pairing")
            })?;
        // Only reject as already paired if the peer is actively connected; if a previous
        // commit dropped before the peer received the circle snapshot, allow re-delivery!
        if self.member_profile(peer_id).is_ok() && self.online(peer_id).await {
            return Err(pairing_error("This device is already paired"));
        }

        let (addr, conn) = self.dial_nearby(&discovered).await?;
        let (mut send, mut recv) = open_stream(&conn).await?;
        let local = self.nearby_pairing_device()?;
        write(&mut send, NearbyPairingMessage::Request(local.clone())).await?;
        let NearbyPairingMessage::Waiting(remote) = read(&mut recv, EXCHANGE_TIMEOUT).await? else {
            return Err(pairing_error(
                "The device did not accept the pairing request",
            ));
        };
        verify_device(&conn, &remote, Some(peer_id))?;
        let requester_owns_circle = circle_owner(&local, &remote)?;
        let _prompt = self.show_pairing_prompt(&conn, &remote, None)?;
        let NearbyPairingMessage::Approved = read(&mut recv, APPROVAL_WINDOW).await? else {
            return Err(pairing_error(
                "The device did not approve the pairing request",
            ));
        };

        let profile = remote.profile.clone();
        if requester_owns_circle {
            self.send_nearby_circle(&mut send, &mut recv, &local, &remote, Some(addr))
                .await?;
        } else {
            self.receive_nearby_circle(&mut send, &mut recv, &local, &remote, Some(addr))
                .await?;
        }
        Ok(profile)
    }

    pub(super) async fn serve_nearby_pairing(self: &Arc<Self>, conn: quinn::Connection) {
        if !on_lan(
            conn.remote_address().ip(),
            conn.local_ip(),
            self.local_quic_addr(),
        ) {
            tracing::debug!(remote = %conn.remote_address(), local = ?conn.local_ip(), "Rejected nearby pairing from outside the LAN");
            return;
        }
        let Ok(Ok((send, mut recv))) = timeout(EXCHANGE_TIMEOUT, conn.accept_bi()).await else {
            return;
        };
        let mut send = PeerSendStream::Quic(send);
        if let Err(error) = self.answer_nearby(&conn, &mut send, &mut recv).await {
            let _ = write(&mut send, NearbyPairingMessage::Rejected(error.to_string())).await;
            super::finish_and_drain(&mut send, Duration::from_secs(1)).await;
        }
    }

    async fn answer_nearby(
        self: &Arc<Self>,
        conn: &quinn::Connection,
        send: &mut PeerSendStream,
        recv: &mut quinn::RecvStream,
    ) -> Result<(), EngineError> {
        let NearbyPairingMessage::Request(remote) = read(recv, EXCHANGE_TIMEOUT).await? else {
            return Err(pairing_error("Invalid pairing request"));
        };
        verify_device(conn, &remote, None)?;
        self.nearby_pairing
            .check_and_record_attempt(remote.profile.device_id)?;
        let _gate =
            self.nearby_pairing.gate.try_lock().map_err(|_| {
                pairing_error("The other device is already handling a pairing request")
            })?;
        let local = self.nearby_pairing_device()?;
        let requester_owns_circle = circle_owner(&remote, &local)?;
        write(send, NearbyPairingMessage::Waiting(local.clone())).await?;
        let (approve, answer) = oneshot::channel();
        let prompt = self.show_pairing_prompt(conn, &remote, Some(approve))?;
        let approved = tokio::select! {
            answer = timeout(APPROVAL_WINDOW, answer) =>
                answer.map_err(|_| pairing_error("Pairing request expired"))?
                    .map_err(|_| pairing_error("Pairing request was cancelled"))?,
            _ = conn.closed() => return Err(pairing_error("The requesting device disconnected")),
        };
        drop(prompt);
        if !approved {
            return Err(pairing_error("Pairing request was denied"));
        }
        self.nearby_pairing
            .clear_rate_limit(remote.profile.device_id);
        write(send, NearbyPairingMessage::Approved).await?;
        // The connecting source port is not necessarily the trusted service's advertised port.
        // Let the initiator establish live sync; normal discovery can also resolve the peer.
        if requester_owns_circle {
            self.receive_nearby_circle(send, recv, &local, &remote, None)
                .await
        } else {
            self.send_nearby_circle(send, recv, &local, &remote, None)
                .await
        }
    }

    async fn dial_nearby(
        self: &Arc<Self>,
        peer: &super::DiscoveredPeer,
    ) -> Result<(SocketAddr, quinn::Connection), EngineError> {
        let bound = self.local_quic_addr();
        let expected = peer.device_id;
        let endpoints = peer.endpoints.iter().filter_map(|endpoint| {
            let addr = SocketAddr::new(endpoint.ip.parse().ok()?, endpoint.port);
            (self.dialable(&addr) && on_lan(addr.ip(), None, bound)).then_some(addr)
        });
        // A stale Wi-Fi or Ethernet route should not delay a usable address on the other interface.
        // Only the winning connection opens the request stream and prompts the receiver.
        let mut attempts = JoinSet::new();
        for (index, address) in endpoints.take(12).enumerate() {
            let engine = self.clone();
            attempts.spawn(async move {
                sleep(LAN_DIAL_STAGGER * index as u32).await;
                match timeout(
                    LAN_DIAL_TIMEOUT,
                    engine.quic.connect_for_nearby_pairing(address),
                )
                .await
                {
                    Ok(Ok(conn)) => {
                        if QuicTransport::peer_identity_from_connection(&conn)
                            .is_some_and(|(_, id)| id == expected)
                        {
                            return Some((address, conn));
                        }
                        conn.close(1u32.into(), b"nearby pairing identity mismatch");
                    }
                    Ok(Err(error)) => {
                        tracing::debug!(%address, %error, "Nearby pairing dial failed")
                    }
                    Err(_) => tracing::debug!(%address, "Nearby pairing dial timed out"),
                }
                None
            });
        }
        while let Some(attempt) = attempts.join_next().await {
            if let Ok(Some(connection)) = attempt {
                return Ok(connection);
            }
        }
        self.verify_discovered_peer(expected);
        Err(pairing_error(
            "Could not reach this device on the local network. Try pairing with a PIN or QR code.",
        ))
    }

    fn nearby_pairing_device(&self) -> Result<NearbyPairingDevice, EngineError> {
        let profile = self.local_profile();
        let circle = self.circle.read().expect("circle lock");
        let circle = circle
            .as_ref()
            .ok_or_else(|| pairing_error("No active Device Circle"))?;
        Ok(NearbyPairingDevice {
            profile,
            circle_id: circle.circle_id(),
            has_other_members: circle.active_members().len() > 1,
        })
    }

    fn show_pairing_prompt(
        &self,
        conn: &quinn::Connection,
        remote: &NearbyPairingDevice,
        response: Option<oneshot::Sender<bool>>,
    ) -> Result<VisiblePrompt<'_>, EngineError> {
        let mut bytes = [0u8; 4];
        conn.export_keying_material(&mut bytes, b"unisync-nearby-pairing-verification-v1", b"")
            .map_err(|_| pairing_error("Could not verify the pairing connection"))?;
        let details = NearbyPairingPrompt {
            request_id: Uuid::new_v4(),
            device_name: remote.profile.device_name.clone(),
            platform: remote.profile.platform.display_name().to_string(),
            verification_code: format!("{:06}", u32::from_be_bytes(bytes) % 1_000_000),
            expires_at_ms: now_unix_ms() + APPROVAL_WINDOW.as_millis() as u64,
            incoming: response.is_some(),
        };
        *self.nearby_pairing.prompt.lock().expect("pairing prompt") =
            Some(PendingPrompt { details, response });
        let _ = self.events.send(EngineEvent::NearbyPairingChanged);
        Ok(VisiblePrompt(self))
    }

    async fn send_nearby_circle(
        self: &Arc<Self>,
        send: &mut PeerSendStream,
        recv: &mut quinn::RecvStream,
        local: &NearbyPairingDevice,
        remote: &NearbyPairingDevice,
        address: Option<SocketAddr>,
    ) -> Result<(), EngineError> {
        let (snapshot, minted_epoch) = {
            let mut circle = self.circle.write().expect("circle lock");
            let current = current_circle(&mut circle, local)?;
            if current.key_status() == KeyStatus::Stale {
                return Err(pairing_error(
                    "Sync the current Device Circle before adding another device",
                ));
            }
            let mut minted = false;
            if !current.is_active_member(&remote.profile.device_id) {
                if !local.has_other_members && current.active_members().len() != 1 {
                    return Err(pairing_error(
                        "The Device Circle changed during pairing. Try again.",
                    ));
                }
                let mut next = current.clone();
                self.connectivity
                    .validate_profile(&self.storage, current, self.device_id(), &remote.profile)
                    .map_err(pairing_error)?;
                self.reconcile_team_identity(current)?;
                next.add_member(&self.identity, remote.profile.clone())?;
                self.storage.save_circle_snapshot(next.snapshot())?;
                *current = next;
                minted = true;
            }
            (current.snapshot().clone(), minted)
        };
        let epoch = snapshot.latest_epoch.clone();
        let sent = async {
            write(send, NearbyPairingMessage::Circle(Box::new(snapshot))).await?;
            match read(recv, EXCHANGE_TIMEOUT).await? {
                NearbyPairingMessage::Joined => Ok(()),
                _ => Err(pairing_error("The other device did not confirm pairing")),
            }
        }
        .await;
        if minted_epoch {
            let _ = timeout(
                EXCHANGE_TIMEOUT,
                self.broadcast_wire_message(&WireMessage::CircleUpdate(epoch.clone()), false),
            )
            .await;
            let _ = self.events.send(EngineEvent::CircleUpdated {
                circle_id: epoch.body.circle_id,
                epoch: epoch.body.epoch,
                member_count: epoch.body.members.len(),
            });
        }
        sent?;
        if let Some(address) = address {
            self.remember_pairing_address(epoch.body.circle_id, remote.profile.device_id, address);
            let _ = timeout(
                Duration::from_secs(2),
                self.ensure_connected(remote.profile.device_id),
            )
            .await;
        }
        let _ = self.events.send(EngineEvent::PairingCompleted {
            peer: remote.profile.clone(),
            circle_id: epoch.body.circle_id,
            epoch: epoch.body.epoch,
        });
        Ok(())
    }

    async fn receive_nearby_circle(
        self: &Arc<Self>,
        send: &mut PeerSendStream,
        recv: &mut quinn::RecvStream,
        local: &NearbyPairingDevice,
        remote: &NearbyPairingDevice,
        address: Option<SocketAddr>,
    ) -> Result<(), EngineError> {
        let NearbyPairingMessage::Circle(snapshot) = read(recv, EXCHANGE_TIMEOUT).await? else {
            return Err(pairing_error(
                "The other device did not provide its Device Circle",
            ));
        };
        let joined = CircleManager::from_verified_snapshot(*snapshot)?;
        if joined.circle_id() != remote.circle_id
            || joined.key_status() == KeyStatus::Stale
            || !matches_member(&joined, &remote.profile)
            || !matches_member(&joined, &local.profile)
            || (!remote.has_other_members && joined.active_members().len() != 2)
        {
            return Err(pairing_error(
                "The approved device does not match the signed Device Circle",
            ));
        }
        let circle_id = joined.circle_id();
        let epoch = joined.current_epoch();
        let member_count = joined.active_members().len();
        {
            let mut circle = self.circle.write().expect("circle lock");
            let current = current_circle(&mut circle, local)?;
            if current.active_members().len() != 1 {
                return Err(pairing_error(
                    "This device already belongs to another Device Circle",
                ));
            }
            self.reconcile_team_identity(current)?;
            self.storage.save_circle_snapshot(joined.snapshot())?;
            *current = joined;
        }
        *self.pending_pairing.lock().expect("pairing lock") = None;
        self.enforce_live_membership().await;
        let _ = self.events.send(EngineEvent::CircleUpdated {
            circle_id,
            epoch,
            member_count,
        });
        let _ = self.events.send(EngineEvent::PairingCompleted {
            peer: remote.profile.clone(),
            circle_id,
            epoch,
        });
        write(send, NearbyPairingMessage::Joined).await?;
        super::finish_and_drain(send, Duration::from_secs(1)).await;
        if let Some(address) = address {
            self.remember_pairing_address(circle_id, remote.profile.device_id, address);
            let _ = timeout(
                Duration::from_secs(2),
                self.ensure_connected(remote.profile.device_id),
            )
            .await;
        }
        Ok(())
    }
}

async fn open_stream(
    conn: &quinn::Connection,
) -> Result<(PeerSendStream, quinn::RecvStream), EngineError> {
    let (send, recv) = timeout(EXCHANGE_TIMEOUT, conn.open_bi())
        .await
        .map_err(|_| pairing_error("Opening the pairing connection timed out"))?
        .map_err(|error| pairing_error(error.to_string()))?;
    Ok((PeerSendStream::Quic(send), recv))
}

async fn write(send: &mut PeerSendStream, msg: NearbyPairingMessage) -> Result<(), EngineError> {
    timeout(
        EXCHANGE_TIMEOUT,
        send.write_wire(&WireMessage::NearbyPairing(Box::new(msg))),
    )
    .await
    .map_err(|_| pairing_error("Sending the pairing request timed out"))??;
    Ok(())
}

async fn read(
    recv: &mut quinn::RecvStream,
    wait: Duration,
) -> Result<NearbyPairingMessage, EngineError> {
    let Some(WireMessage::NearbyPairing(message)) =
        timeout(wait, read_wire_message(recv))
            .await
            .map_err(|_| pairing_error("Pairing request timed out"))??
    else {
        return Err(pairing_error(
            "The pairing connection closed or returned an invalid response",
        ));
    };
    match *message {
        NearbyPairingMessage::Rejected(reason) => Err(pairing_error(reason)),
        message => Ok(message),
    }
}

fn pairing_error(message: impl Into<String>) -> EngineError {
    EngineError::State(message.into())
}

fn verify_device(
    conn: &quinn::Connection,
    device: &NearbyPairingDevice,
    expected: Option<DeviceId>,
) -> Result<(), EngineError> {
    let profile = &device.profile;
    if QuicTransport::peer_identity_from_connection(conn)
        != Some((profile.ed25519_pub, profile.device_id))
        || expected.is_some_and(|id| id != profile.device_id)
        || profile.device_name.is_empty()
        || profile.device_name.len() > 256
        || profile.device_name.chars().any(char::is_control)
    {
        return Err(pairing_error(
            "The pairing request does not match the authenticated device",
        ));
    }
    Ok(())
}

fn matches_member(circle: &CircleManager, profile: &DeviceProfile) -> bool {
    circle
        .find_member(&profile.device_id)
        .is_some_and(|member| {
            member.ed25519_pub == profile.ed25519_pub && member.x25519_pub == profile.x25519_pub
        })
}

/// Preserve whichever device already has a circle with other members. When both are solo,
/// the approving device owns the new shared circle.
fn circle_owner(
    requester: &NearbyPairingDevice,
    approver: &NearbyPairingDevice,
) -> Result<bool, EngineError> {
    if requester.profile.device_id == approver.profile.device_id
        || requester.circle_id == approver.circle_id
    {
        return Err(pairing_error("These devices already share a Device Circle"));
    }
    if requester.has_other_members && approver.has_other_members {
        return Err(pairing_error(
            "Both devices already belong to different shared Device Circles",
        ));
    }
    Ok(requester.has_other_members)
}

fn current_circle<'a>(
    current: &'a mut Option<CircleManager>,
    expected: &NearbyPairingDevice,
) -> Result<&'a mut CircleManager, EngineError> {
    current
        .as_mut()
        .filter(|circle| {
            circle.circle_id() == expected.circle_id && matches_member(circle, &expected.profile)
        })
        .ok_or_else(|| pairing_error("The Device Circle changed during pairing. Try again."))
}

fn on_lan(remote: IpAddr, local: Option<IpAddr>, bound: SocketAddr) -> bool {
    let remote = remote.to_canonical();
    if remote.is_loopback() {
        return bound.ip().is_loopback();
    }
    if remote.is_unspecified() || remote.is_multicast() {
        return false;
    }
    if super::connectivity::route_tier(remote) != TransportTier::Lan {
        return false;
    }
    enumerate_ranked_endpoints(bound.port())
        .into_iter()
        .any(|endpoint| {
            let Ok(ip) = endpoint.ip.parse::<IpAddr>() else {
                return false;
            };
            endpoint.tier == TransportTier::Lan
                && local.is_none_or(|received| received.to_canonical() == ip)
                && same_prefix(remote, ip, endpoint.prefix_len)
        })
}

fn same_prefix(remote: IpAddr, local: IpAddr, prefix: u8) -> bool {
    match (remote, local, prefix) {
        (IpAddr::V4(a), IpAddr::V4(b), 1..=32) => {
            u32::from(a) >> (32 - prefix) == u32::from(b) >> (32 - prefix)
        }
        (IpAddr::V6(a), IpAddr::V6(b), 1..=128) => {
            u128::from(a) >> (128 - prefix) == u128::from(b) >> (128 - prefix)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineConfig;
    use crate::network::{DiscoveredPeer, DiscoveryUpdate};
    use std::path::Path;
    use unisync_protocol::{EndpointAddr, PairingMode, PlatformKind, PROTOCOL_VERSION};

    async fn start(path: &Path, name: &str, platform: PlatformKind) -> Arc<UniSyncEngine> {
        let mut config = EngineConfig::default_for(path.to_path_buf(), name.to_string(), platform);
        config.bind_addr = "127.0.0.1:0".parse().unwrap();
        config.enable_mdns = false;
        config.enable_iroh = false;
        UniSyncEngine::start(config).await.unwrap()
    }

    fn observe(source: &UniSyncEngine, target: &UniSyncEngine) {
        let profile = target.local_profile();
        let addr = target.local_quic_addr();
        source.observe(DiscoveryUpdate::Resolved(DiscoveredPeer {
            device_id: target.device_id(),
            device_name: profile.device_name,
            platform: profile.platform,
            iroh_node_id: None,
            endpoints: vec![EndpointAddr {
                ip: addr.ip().to_string(),
                port: addr.port(),
                prefix_len: 8,
                tier: TransportTier::Lan,
                interface_name: None,
                last_seen_ms: now_unix_ms(),
            }],
            protocol_version: PROTOCOL_VERSION,
            supports_nearby_pairing: true,
        }));
    }

    async fn prompt(engine: &UniSyncEngine) -> NearbyPairingPrompt {
        timeout(Duration::from_secs(5), async {
            loop {
                if let Some(prompt) = engine.nearby_pairing_prompt() {
                    return prompt;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    async fn decide(
        source: &Arc<UniSyncEngine>,
        target: &Arc<UniSyncEngine>,
        approve: bool,
        decision_delay: Duration,
    ) -> Result<DeviceProfile, EngineError> {
        observe(source, target);
        let (result, ()) = tokio::join!(source.request_nearby_pairing(target.device_id()), async {
            let (outgoing, incoming) = tokio::join!(prompt(source), prompt(target));
            assert!(!outgoing.incoming);
            assert!(incoming.incoming);
            assert_eq!(outgoing.verification_code, incoming.verification_code);
            assert!(target
                .respond_to_nearby_pairing(Uuid::new_v4(), true)
                .is_err());
            tokio::time::sleep(decision_delay).await;
            target
                .respond_to_nearby_pairing(incoming.request_id, approve)
                .unwrap();
        });
        result
    }

    async fn assert_live_lan(source: &UniSyncEngine, target: &UniSyncEngine) {
        timeout(Duration::from_secs(5), async {
            loop {
                let (source_links, target_links) =
                    tokio::join!(source.connected_peers(), target.connected_peers());
                if source_links.contains(&(target.device_id(), TransportTier::Lan))
                    && target_links.contains(&(source.device_id(), TransportTier::Lan))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both devices established a trusted LAN session");
    }

    #[tokio::test]
    async fn cancelling_team_request_closes_the_host_prompt_without_granting_access() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let host = start(a.path(), "Host", PlatformKind::Windows).await;
        let guest = start(b.path(), "Guest", PlatformKind::MacOs).await;
        observe(&guest, &host);
        let request = guest.ask_to_join_team(host.device_id()).await.unwrap();
        let target = host.create_team_circle(crate::CreateTeamCircleParams {
            name: "Shared".into(), ..Default::default()
        }).unwrap();
        let incoming = host.pending_team_nearby_joins().pop().unwrap();
        assert!(incoming.incoming);
        assert_eq!(incoming.verification_code, request.verification_code);
        assert!(guest.respond_team_nearby_join(request.request_id, true).is_err());
        observe(&guest, &host);
        assert!(guest.ask_to_join_team(host.device_id()).await.is_err());
        assert_eq!(host.pending_team_nearby_joins().len(), 1);
        guest.respond_team_nearby_join(request.request_id, false).unwrap();
        timeout(Duration::from_secs(5), async {
            while !guest.pending_team_nearby_joins().is_empty() || !host.pending_team_nearby_joins().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert!(guest.list_team_circles().unwrap().is_empty());
        assert!(host.respond_team_join_in(incoming.request_id, Some(target.team_circle_id)).is_err());
        assert!(host.create_circle_for_team_join(incoming.request_id, "Too late".into()).await.is_err());
        assert_eq!(host.list_team_circles().unwrap().len(), 1);
        assert_eq!(host.list_team_circles().unwrap()[0].members.len(), 1);
        assert_eq!(host.active_members().len(), 1);
        assert_eq!(guest.active_members().len(), 1);
        guest.shutdown();
        host.shutdown();
    }

    #[tokio::test]
    async fn new_circle_and_first_guest_are_committed_together() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let host = start(a.path(), "Host", PlatformKind::Windows).await;
        let guest = start(b.path(), "Guest", PlatformKind::MacOs).await;
        observe(&guest, &host);
        guest.ask_to_join_team(host.device_id()).await.unwrap();
        let incoming = host.pending_team_nearby_joins().pop().unwrap();
        assert!(host.create_circle_for_team_join(incoming.request_id, " ".into()).await.is_err());
        assert!(host.list_team_circles().unwrap().is_empty());
        let id = host.create_circle_for_team_join(incoming.request_id, "Our circle".into()).await.unwrap();
        assert!(host.create_circle_for_team_join(incoming.request_id, "Duplicate".into()).await.is_err());
        let circles = host.list_team_circles().unwrap();
        assert_eq!(circles.len(), 1);
        assert_eq!(circles[0].members.len(), 2);
        assert_eq!(circles[0].team_circle_id, id);
        assert_eq!(circles[0].ttl_mode, unisync_protocol::TeamTtlMode::Persistent);
        timeout(Duration::from_secs(5), async {
            while guest.list_team_circles().unwrap().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(guest.list_team_circles().unwrap()[0].team_circle_id, id);
        assert_eq!(guest.active_members().len(), 1);
        assert_eq!(host.active_members().len(), 1);
        guest.shutdown();
        host.shutdown();
    }

    #[tokio::test]
    async fn team_request_never_pairs_and_only_joins_the_chosen_circle() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let host = start(a.path(), "Host", PlatformKind::Windows).await;
        let guest = start(b.path(), "Guest", PlatformKind::MacOs).await;
        observe(&guest, &host);
        let request = guest.ask_to_join_team(host.device_id()).await.unwrap();
        let incoming = timeout(Duration::from_secs(3), async {
            loop {
                if let Some(req) = host.pending_team_nearby_joins().pop() { break req; }
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(incoming.verification_code, request.verification_code);
        assert!(host.nearby_pairing_prompt().is_none());
        assert!(host.respond_team_nearby_join(incoming.request_id, true).is_err());
        host.respond_team_nearby_join(incoming.request_id, false).unwrap();
        timeout(Duration::from_secs(3), async {
            while !guest.pending_team_nearby_joins().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert!(guest.list_team_circles().unwrap().is_empty());
        observe(&guest, &host);
        guest.ask_to_join_team(host.device_id()).await.unwrap();
        let host_request = timeout(Duration::from_secs(3), async {
            loop {
                if let Some(req) = host.pending_team_nearby_joins().pop() { break req; }
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let other = host.create_team_circle(crate::CreateTeamCircleParams {
            name: "Other".into(), ..Default::default()
        }).unwrap();
        let team = host.create_team_circle(crate::CreateTeamCircleParams {
            name: "Shared".into(), ..Default::default()
        }).unwrap();
        assert_eq!(host.active_members().len(), 1);
        assert!(guest.list_team_circles().unwrap().is_empty());
        host.respond_team_join_in(host_request.request_id, Some(team.team_circle_id)).unwrap();
        timeout(Duration::from_secs(5), async {
            while guest.list_team_circles().unwrap().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let joined = guest.list_team_circles().unwrap();
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].team_circle_id, team.team_circle_id);
        assert_eq!(host.list_team_circles().unwrap().iter().find(|c| c.team_circle_id == other.team_circle_id)
            .unwrap().members.len(), 1);
        assert_eq!(host.active_members().len(), 1);
        assert_eq!(guest.active_members().len(), 1);
        guest.shutdown();
        host.shutdown();
    }

    #[tokio::test]
    async fn mixed_version_nearby_approval_does_not_create_ghost_members() {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Linux).await;
        let phone = start(&dirs.path().join("phone"), "Phone", PlatformKind::Android).await;
        phone.config.write().unwrap().app_version = "0.7.1".into();
        host.set_device_space_role(host.device_id(), crate::DeviceSpaceRole::Personal)
            .await
            .unwrap();
        let before = host.circle_snapshot().unwrap();
        assert!(decide(&phone, &host, true, Duration::ZERO).await.is_err());
        assert_eq!(host.circle_snapshot().unwrap(), before);
        assert_eq!(
            host.storage.load_circle_snapshot().unwrap().unwrap(),
            before
        );
        assert_eq!(phone.active_members().len(), 1);
        host.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn reachable_address_wins_while_the_first_address_is_silent() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        observe(&win, &mac);

        let silent = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut peer = win.discovered_peers().pop().unwrap();
        peer.endpoints.insert(
            0,
            EndpointAddr {
                port: silent.local_addr().unwrap().port(),
                ..peer.endpoints[0].clone()
            },
        );

        let (address, _) = timeout(Duration::from_secs(2), win.dial_nearby(&peer))
            .await
            .expect("reachable address should not wait for the first dial to time out")
            .unwrap();
        assert_eq!(address, mac.local_quic_addr());
        win.shutdown();
        mac.shutdown();
    }

    #[tokio::test]
    async fn denial_preserves_circles_and_delayed_approval_joins_the_receivers_circle() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let phone = start(&dirs.path().join("phone"), "Samsung", PlatformKind::Android).await;
        let original_win = win.circle_snapshot().unwrap();
        let original_phone = phone.circle_snapshot().unwrap();
        let denied = decide(&win, &phone, false, Duration::ZERO)
            .await
            .unwrap_err();
        assert!(denied.to_string().contains("denied"));
        assert_eq!(win.circle_snapshot().unwrap(), original_win);
        assert_eq!(phone.circle_snapshot().unwrap(), original_phone);
        assert!(win.nearby_pairing_prompt().is_none());
        assert!(phone.nearby_pairing_prompt().is_none());

        // Approve after the transfer stream's 30-second timeout but before the prompt expires.
        let peer = decide(&win, &phone, true, Duration::from_secs(31))
            .await
            .unwrap();
        assert_eq!(peer.device_id, phone.device_id());
        assert_eq!(
            win.circle_id_and_epoch().unwrap(),
            (original_phone.latest_epoch.body.circle_id, 1)
        );
        assert_eq!(win.circle_snapshot(), phone.circle_snapshot());
        assert_live_lan(&win, &phone).await;
        win.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn approving_on_a_solo_phone_preserves_the_requesters_existing_circle() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        let phone = start(&dirs.path().join("phone"), "Samsung", PlatformKind::Android).await;
        let pin = win
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .unwrap()
            .pin6
            .unwrap();
        mac.pair_with_pin(win.local_quic_addr(), &pin)
            .await
            .unwrap();
        let original_circle = win.circle_id_and_epoch().unwrap().0;

        decide(&win, &phone, true, Duration::ZERO).await.unwrap();
        assert_eq!(win.circle_id_and_epoch().unwrap(), (original_circle, 2));
        assert_eq!(phone.circle_snapshot(), win.circle_snapshot());
        assert!(win.member_profile(mac.device_id()).is_ok());
        assert_live_lan(&win, &phone).await;
        win.shutdown();
        mac.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn nearby_pairing_rate_limits_rapid_requests_and_retries_disconnected_member_idempotently()
    {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::MacOs).await;
        let guest = start(&dirs.path().join("guest"), "Guest", PlatformKind::Windows).await;

        // 1. Per-peer rate limit allows 3 attempts per 60s window and blocks the 4th.
        let spammer = DeviceId::from_ed25519_pub(&[0x99u8; 32]);
        for _ in 0..PEER_MAX_ATTEMPTS_PER_WINDOW {
            host.nearby_pairing.check_and_record_attempt(spammer).unwrap();
        }
        assert!(
            host.nearby_pairing.check_and_record_attempt(spammer).is_err(),
            "4th rapid attempt from same peer must hit cooldown"
        );
        host.nearby_pairing.clear_rate_limit(spammer);
        host.nearby_pairing.check_and_record_attempt(spammer).unwrap();

        // 2. If host already admitted guest (e.g. response lost before guest saved snapshot)
        //    and guest is NOT currently online, retrying nearby pairing re-delivers the circle
        //    snapshot cleanly WITHOUT minting a duplicate epoch!
        let guest_profile = guest.local_profile();
        {
            let mut guard = host.circle.write().unwrap();
            guard
                .as_mut()
                .unwrap()
                .add_member(&host.identity, guest_profile)
                .unwrap();
        }
        let epoch_before = host.circle_id_and_epoch().unwrap();
        assert!(!host.online(guest.device_id()).await);

        let joined = decide(&guest, &host, true, Duration::ZERO).await.unwrap();
        assert_eq!(joined.device_id, host.device_id());
        assert_eq!(
            host.circle_id_and_epoch().unwrap(),
            epoch_before,
            "idempotent retry must not mint a duplicate epoch"
        );
        assert_eq!(guest.circle_snapshot(), host.circle_snapshot());
        assert_live_lan(&guest, &host).await;

        guest.shutdown();
        host.shutdown();
    }
}
