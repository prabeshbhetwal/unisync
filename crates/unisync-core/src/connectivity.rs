use super::*;
use crate::network::DiscoveryUpdate;
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

const HELLO_TIMEOUT: Duration = Duration::from_secs(8);
const CONTACT_AGE_MS: u64 = 30 * 24 * 60 * 60 * 1000;

impl UniSyncEngine {
    pub(super) fn remember_pairing_address(
        &self,
        circle: CircleId,
        peer: DeviceId,
        address: SocketAddr,
    ) {
        let mut contact = self.saved_contact(peer);
        contact.observed = now_unix_ms();
        contact.addresses.retain(|addr| addr != &address);
        contact.addresses.insert(0, address);
        if let Ok(json) = serde_json::to_string(&contact) {
            if let Err(e) = self.storage.save_peer_contact(circle, peer, &json) {
                warn!("could not persist pairing route: {e}");
            }
        }
    }
    /// Refresh discovery and retry offline members when a client returns to the foreground.
    pub fn refresh_connectivity(&self) {
        self.connectivity.refresh.store(true, Ordering::Release);
        self.connectivity.wake.notify_one();
    }

    /// Coalesce a selection of pending clips into a single reconnect attempt.
    pub(super) fn retry_peer(&self, id: DeviceId) {
        let mut peers = self.connectivity.peers.lock().expect("peer lock");
        peers.entry(id).or_default().diagnostics.next_retry_ms = None;
        drop(peers);
        self.connectivity.wake.notify_one();
    }

    /// Re-advertises mDNS TXT metadata (e.g. updated local device name) without disrupting
    /// live peer connections or iroh transports.
    pub(super) fn refresh_mdns_advertisement(&self) {
        self.connectivity.mdns_refresh.store(true, Ordering::Release);
        self.connectivity.wake.notify_one();
    }

    /// Keeps cached LAN discovery rows aligned with verified signed circle member names.
    pub(super) fn update_discovered_member_names(&self, members: &[DeviceProfile]) {
        let mut nearby = self.connectivity.nearby.write().expect("discovery lock");
        let mut updated = false;
        for member in members {
            if let Some(peer) = nearby.get_mut(&member.device_id) {
                if peer.device_name != member.device_name {
                    peer.device_name = member.device_name.clone();
                    updated = true;
                }
            }
        }
        drop(nearby);
        if updated {
            let _ = self.events.send(EngineEvent::PeerDiscoveryChanged);
        }
    }

    /// Returns whether LAN mDNS discovery is enabled in this engine's configuration.
    pub fn mdns_enabled(&self) -> bool {
        self.config.read().expect("config lock").enable_mdns
    }

    /// Proactively asks mDNS to re-verify a discovered peer (RFC 6762 §10.4) after a direct dial
    /// failure so dead or ungracefully shut-down peers are evicted promptly instead of waiting
    /// for their full SRV record TTL to expire.
    pub(super) fn verify_discovered_peer(&self, id: DeviceId) {
        if let Some(mdns) = self.mdns.lock().expect("mdns lock").as_ref() {
            mdns.verify_peer(id, Duration::from_secs(3));
        }
    }

    fn dial_lock(&self, id: DeviceId) -> Arc<AsyncMutex<()>> {
        self.connectivity
            .peers
            .lock()
            .expect("peer lock")
            .entry(id)
            .or_default()
            .dial
            .clone()
    }

    pub(super) async fn online(&self, id: DeviceId) -> bool {
        self.peer_links
            .read()
            .await
            .get(&id)
            .is_some_and(|link| !link.is_closed())
    }

    async fn current_peer_tier(&self, id: DeviceId) -> Option<TransportTier> {
        self.peer_links
            .read()
            .await
            .get(&id)
            .filter(|link| !link.is_closed())
            .map(|link| link.tier)
    }

    /// Attempts a non-destructive upgrade to a strictly faster transport tier (e.g. Iroh/VPN -> LAN)
    /// while leaving the existing live session intact if the direct dial fails.
    async fn try_upgrade_peer_tier(self: &Arc<Self>, id: DeviceId) {
        let Some(current_tier) = self.current_peer_tier(id).await else {
            return;
        };
        if current_tier == TransportTier::Lan {
            return;
        }
        let Ok(member) = self.member_profile(id) else {
            return;
        };
        let discovered = self
            .connectivity
            .nearby
            .read()
            .expect("discovery lock")
            .get(&id)
            .cloned();
        let saved = self.saved_contact(id);
        let mut candidates = Vec::new();
        let fresh = discovered
            .iter()
            .flat_map(|peer| peer.endpoints.iter())
            .filter_map(socket_for);
        for addr in fresh
            .chain(saved.addresses.iter().copied())
            .chain(member.endpoints.iter().filter_map(socket_for))
        {
            if route_tier(addr.ip()) < current_tier
                && (addr.is_ipv4() || self.quic.local_addr().is_ipv6())
                && !candidates.contains(&addr)
            {
                candidates.push(addr);
            }
        }
        if candidates.is_empty() {
            return;
        }
        {
            let mut peers = self.connectivity.peers.lock().expect("peer lock");
            peers.entry(id).or_default().last_upgrade_attempt_ms = Some(now_unix_ms());
        }
        let mut attempts = JoinSet::new();
        for (index, addr) in candidates.into_iter().take(8).enumerate() {
            let engine = self.clone();
            attempts.spawn(async move {
                sleep(Duration::from_millis(120 * index as u64)).await;
                timeout(Duration::from_secs(4), engine.connect_peer_quic(id, addr)).await
            });
        }
        while let Some(res) = attempts.join_next().await {
            if matches!(res, Ok(Ok(Ok(())))) {
                break;
            }
        }
    }

    pub async fn ensure_connected(self: &Arc<Self>, id: DeviceId) -> Result<(), EngineError> {
        self.member_profile(id)?;
        let _guard = self.dial_lock(id).lock_owned().await;
        self.recover_peer(id).await
    }

    async fn recover_peer(self: &Arc<Self>, id: DeviceId) -> Result<(), EngineError> {
        let mut stop = self.shutdown_tx.subscribe();
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return Err(EngineError::State("engine is stopping".into()));
        }
        if self.online(id).await {
            return Ok(());
        }
        let member = self.member_profile(id)?;
        let discovered = self
            .connectivity
            .nearby
            .read()
            .expect("discovery lock")
            .get(&id)
            .cloned();
        let saved = self.saved_contact(id);
        let mut routes = Vec::new();
        let fresh = discovered
            .iter()
            .flat_map(|peer| peer.endpoints.iter())
            .filter_map(socket_for);
        // A confirmed address comes first. New mDNS candidates precede pairing-time hints.
        for addr in saved
            .addresses
            .first()
            .copied()
            .into_iter()
            .chain(fresh)
            .chain(saved.addresses.iter().copied())
            .chain(member.endpoints.iter().filter_map(socket_for))
        {
            if (addr.is_ipv4() || self.quic.local_addr().is_ipv6()) && !routes.contains(&addr) {
                routes.push(addr);
            }
        }
        let mut attempts = JoinSet::new();
        for (index, addr) in routes.into_iter().take(24).enumerate() {
            let engine = self.clone();
            attempts.spawn(async move {
                sleep(Duration::from_millis(160 * index as u64)).await;
                timeout(Duration::from_secs(6), engine.connect_peer_quic_inner(id, addr, index == 0))
                    .await
                    .map_err(|_| {
                        EngineError::State(format!("direct connection timed out at {addr}"))
                    })?
            });
        }
        #[cfg(feature = "iroh-transport")]
        if self.iroh.read().expect("iroh lock").is_some() {
            let node = hex::encode(member.ed25519_pub);
            let engine = self.clone();
            attempts.spawn(async move {
                sleep(Duration::from_millis(850)).await;
                timeout(Duration::from_secs(14), engine.connect_peer_iroh(id, &node))
                    .await
                    .map_err(|_| EngineError::State("iroh connection timed out".into()))?
            });
        }
        let mut failure = EngineError::State("no usable peer addresses".into());
        loop {
            tokio::select! {
                _ = stop.recv() => return Err(EngineError::State("engine is stopping".into())),
                result = attempts.join_next() => match result {
                    Some(Ok(Ok(()))) => return Ok(()),
                    Some(Ok(Err(error))) => failure = error,
                    Some(Err(error)) => failure = EngineError::State(error.to_string()),
                    None => break,
                }
            }
        }
        if self.online(id).await {
            return Ok(());
        }
        let mut peers = self.connectivity.peers.lock().expect("peer lock");
        let state = peers.entry(id).or_default();
        state.failures = (state.failures + 1).min(6);
        let delay = (1000_u64 << state.failures).min(60000);
        state.diagnostics.last_error = Some(failure.to_string());
        state.diagnostics.next_retry_ms =
            Some(now_unix_ms() + delay + u64::from(rand::random::<u16>()) % 800);
        Err(failure)
    }

    pub(super) fn start_connectivity(self: &Arc<Self>) {
        let engine = self.clone();
        let stop = self.shutdown_tx.subscribe();
        tokio::spawn(async move {
            engine.maintain_connections(stop).await;
        });
        #[cfg(feature = "iroh-transport")]
        if self.config.read().expect("config lock").enable_iroh {
            let engine = self.clone();
            let stop = self.shutdown_tx.subscribe();
            tokio::spawn(async move {
                engine.maintain_iroh(stop).await;
            });
        }
    }

    async fn maintain_connections(self: Arc<Self>, mut stop: broadcast::Receiver<()>) {
        let mut timer = tokio::time::interval(Duration::from_secs(3));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_tick = now_unix_ms();
        let mut interfaces = Vec::new();
        let mut discovery: Option<tokio::sync::mpsc::Receiver<DiscoveryUpdate>> = None;
        loop {
            let check_network = tokio::select! {
                _ = stop.recv() => break,
                event = async { discovery.as_mut().expect("active discovery").recv().await }, if discovery.is_some() => {
                    if let Some(update) = event { self.observe(update); }
                    else { discovery = None; self.reset_discovery(); }
                    false
                }
                _ = self.connectivity.wake.notified() => {
                    self.connectivity.refresh.load(Ordering::Acquire)
                        || self.connectivity.mdns_refresh.load(Ordering::Acquire)
                }
                _ = timer.tick() => true,
            };
            if check_network {
                let now = now_unix_ms();
                let routes: Vec<_> = enumerate_ranked_endpoints(self.local_quic_addr().port())
                    .into_iter()
                    .map(|ep| (ep.ip, ep.prefix_len, ep.interface_name))
                    .collect();
                let resumed = now.abs_diff(last_tick) > 12_000;
                let requested = self.connectivity.refresh.swap(false, Ordering::AcqRel);
                let mdns_requested = self.connectivity.mdns_refresh.swap(false, Ordering::AcqRel);
                let changed = requested || interfaces != routes || resumed;
                last_tick = now;
                if changed {
                    let interfaces_changed = !interfaces.is_empty() && interfaces != routes;
                    if resumed || interfaces_changed {
                        for link in self.peer_links.read().await.values() {
                            if resumed
                                || link
                                    .quic
                                    .as_ref()
                                    .is_some_and(|conn| !quic_route_still_valid(conn, &routes))
                            {
                                link.close(b"network interfaces changed");
                            }
                        }
                    }
                    interfaces = routes;
                    discovery = None;
                    self.reset_discovery();
                    for state in self
                        .connectivity
                        .peers
                        .lock()
                        .expect("peer lock")
                        .values_mut()
                    {
                        state.diagnostics.next_retry_ms = None;
                        state.last_upgrade_attempt_ms = None;
                        state.failures = 0;
                    }
                    #[cfg(feature = "iroh-transport")]
                    if let Some(transport) = self.iroh.read().expect("iroh lock").clone() {
                        tokio::spawn(async move {
                            transport.endpoint().network_change().await;
                        });
                    }
                } else if mdns_requested {
                    // Re-register mDNS with updated local profile metadata (e.g. new device_name)
                    // without dropping live links or kicking iroh's network_change path.
                    discovery = None;
                    if let Some(daemon) = self.mdns.lock().expect("mdns lock").take() {
                        daemon.shutdown();
                    }
                }
                let config = self.config.read().expect("config lock").clone();
                if config.enable_mdns && discovery.is_none() {
                    match MdnsDiscovery::start(
                        self.device_id(),
                        &config.device_name,
                        config.platform,
                        self.quic.local_addr(),
                        self.iroh_node_id().as_deref(),
                    ) {
                        Ok((daemon, updates)) => {
                            let mut slot = self.mdns.lock().expect("mdns lock");
                            if self.connectivity.stopped.load(Ordering::Acquire) {
                                daemon.shutdown();
                                break;
                            }
                            *slot = Some(daemon);
                            discovery = Some(updates);
                        }
                        Err(error) => debug!("mDNS unavailable: {error}"),
                    }
                }
            }
            if self.connectivity.stopped.load(Ordering::Acquire) {
                break;
            }
            for peer in self.active_members() {
                let id = peer.device_id;
                if id == self.device_id() {
                    continue;
                }
                if let Some(tier) = self.current_peer_tier(id).await {
                    if tier > TransportTier::Lan {
                        let due_upgrade = self
                            .connectivity
                            .peers
                            .lock()
                            .expect("peer lock")
                            .get(&id)
                            .and_then(|s| s.last_upgrade_attempt_ms)
                            .is_none_or(|at| now_unix_ms().saturating_sub(at) >= 15_000);
                        if due_upgrade {
                            if let Ok(guard) = self.dial_lock(id).try_lock_owned() {
                                let engine = self.clone();
                                tokio::spawn(async move {
                                    let _guard = guard;
                                    engine.try_upgrade_peer_tier(id).await;
                                });
                            }
                        }
                    }
                    continue;
                }
                if self
                    .peer_diagnostics(id)
                    .next_retry_ms
                    .is_some_and(|at| at > now_unix_ms())
                {
                    continue;
                }
                if let Ok(guard) = self.dial_lock(id).try_lock_owned() {
                    let engine = self.clone();
                    tokio::spawn(async move {
                        let _guard = guard;
                        let _ = engine.recover_peer(id).await;
                    });
                }
            }
        }
    }

    fn reset_discovery(&self) {
        if let Some(daemon) = self.mdns.lock().expect("mdns lock").take() {
            daemon.shutdown();
        }
        self.connectivity
            .nearby
            .write()
            .expect("discovery lock")
            .clear();
        let _ = self.events.send(EngineEvent::PeerDiscoveryChanged);
    }

    pub(super) fn observe(&self, update: DiscoveryUpdate) {
        match update {
            DiscoveryUpdate::Resolved(peer) => {
                let id = peer.device_id;
                let mut nearby = self.connectivity.nearby.write().expect("discovery lock");
                if !nearby.contains_key(&id) && nearby.len() >= 256 {
                    return;
                }
                let changed = nearby.get(&id).is_none_or(|old| {
                    !old.endpoints
                        .iter()
                        .map(socket_for)
                        .eq(peer.endpoints.iter().map(socket_for))
                });
                nearby.insert(id, peer.clone());
                drop(nearby);
                if self.member_profile(id).is_ok() {
                    let mut peers = self.connectivity.peers.lock().expect("peer lock");
                    let state = peers.entry(id).or_default();
                    state.diagnostics.last_seen_ms = Some(now_unix_ms());
                    if changed {
                        state.diagnostics.next_retry_ms = None;
                        state.last_upgrade_attempt_ms = None;
                    }
                    drop(peers);
                    // Wake the connectivity loop immediately for reconnect or Tier 1 LAN upgrade.
                    self.connectivity.wake.notify_one();
                }
                let _ = self.events.send(EngineEvent::PeerDiscovered(peer));
            }
            DiscoveryUpdate::Removed(id) => {
                self.connectivity
                    .nearby
                    .write()
                    .expect("discovery lock")
                    .remove(&id);
                let _ = self.events.send(EngineEvent::PeerDiscoveryChanged);
            }
        }
    }

    #[cfg(feature = "iroh-transport")]
    async fn maintain_iroh(self: Arc<Self>, mut stop: broadcast::Receiver<()>) {
        loop {
            let existing = self.iroh.read().expect("iroh lock").clone();
            let endpoint = match existing {
                Some(endpoint) => endpoint,
                None => {
                    match IrohTransport::bind_cancellable(&self.identity, &mut stop).await {
                        Ok(Some(transport)) => {
                            let endpoint = Arc::new(transport);
                            let mut slot = self.iroh.write().expect("iroh lock");
                            if self.connectivity.stopped.load(Ordering::Acquire) {
                                drop(slot);
                                let _ = timeout(
                                    Duration::from_millis(1500),
                                    endpoint.endpoint().close(),
                                )
                                .await;
                                return;
                            }
                            *slot = Some(endpoint.clone());
                            drop(slot);
                            // Refresh mDNS TXT records so LAN peers discover the newly bound iroh node ID.
                            self.connectivity.refresh.store(true, Ordering::Release);
                            self.connectivity.wake.notify_one();
                            endpoint
                        }
                        Ok(None) => return,
                        Err(error) => {
                            debug!("iroh unavailable: {error}");
                            tokio::select! { _ = stop.recv() => return, _ = sleep(Duration::from_secs(15)) => continue }
                        }
                    }
                }
            };
            loop {
                tokio::select! {
                    _ = stop.recv() => {
                        self.iroh.write().expect("iroh lock").take();
                        let _ = timeout(Duration::from_millis(1500), endpoint.endpoint().close()).await;
                        return;
                    }
                    incoming = endpoint.endpoint().accept() => {
                        let Some(incoming) = incoming else { break; };
                        let engine = self.clone();
                        tokio::spawn(async move {
                            if let Ok(Ok(conn)) = timeout(HELLO_TIMEOUT, incoming).await {
                                engine.handle_incoming_iroh_connection(conn).await;
                            }
                        });
                    }
                }
            }
            self.iroh.write().expect("iroh lock").take();
            if self.connectivity.stopped.load(Ordering::Acquire) {
                let _ = timeout(Duration::from_millis(1500), endpoint.endpoint().close()).await;
                return;
            }
        }
    }
}

#[derive(Default, Clone, Debug, Serialize)]
pub struct PeerDiagnostics {
    pub last_seen_ms: Option<u64>,
    pub last_connected_ms: Option<u64>,
    pub last_error: Option<String>,
    pub next_retry_ms: Option<u64>,
}

#[derive(Default)]
struct PeerState {
    diagnostics: PeerDiagnostics,
    spaces_support: Option<(CircleId, u64, bool)>,
    failures: u8,
    last_upgrade_attempt_ms: Option<u64>,
    dial: Arc<AsyncMutex<()>>,
}

#[derive(Default)]
pub(super) struct Connectivity {
    peers: Mutex<HashMap<DeviceId, PeerState>>,
    nearby: RwLock<HashMap<DeviceId, DiscoveredPeer>>,
    wake: Notify,
    refresh: AtomicBool,
    mdns_refresh: AtomicBool,
    pub(super) stopped: AtomicBool,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Contact {
    observed: u64,
    addresses: Vec<SocketAddr>,
    pub(super) iroh: Option<String>,
    #[serde(default)]
    supports_spaces: Option<bool>,
}

// Both releases use protocol 1. Only use the authenticated session's current
// build for optional 0.8 features. The signed pairing profile can be years old.
fn supports_spaces(version: &str) -> bool {
    let version = version.strip_prefix('v').unwrap_or(version);
    let mut parts = version.split('.');
    let valid = parts
        .by_ref()
        .take(3)
        .filter(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_digit())
                && part.parse::<u32>().is_ok()
        })
        .count()
        == 3
        && parts.next().is_none();
    valid && !crate::updater::is_newer_version("0.8.0", version)
}

impl Connectivity {
    // Called under the Circle write lock too. Never acquire the Circle or async
    // links lock here. A pairing profile can predate the last authenticated Hello.
    pub(super) fn supports_spaces_in(
        &self,
        storage: &Storage,
        circle: CircleId,
        peer: &DeviceProfile,
    ) -> bool {
        let mut peers = self.peers.lock().expect("peer lock");
        let entry = peers.entry(peer.device_id).or_default();
        let revision = storage.membership_revision();
        if let Some((id, cached_revision, supported)) = entry.spaces_support {
            if id == circle && revision == cached_revision {
                return supported;
            }
        }
        let supported = match storage.peer_contact(circle, peer.device_id) {
            Ok(raw) => raw
                .and_then(|s| serde_json::from_str::<Contact>(&s).ok())
                .and_then(|c| c.supports_spaces)
                .unwrap_or_else(|| supports_spaces(&peer.app_version)),
            Err(_) => return false,
        };
        entry.spaces_support = Some((circle, revision, supported));
        supported
    }

    // Check before signing, including replayed admissions and renames. Once a
    // restricted profile has been signed, even reverting to Dual leaves that
    // epoch in the chain that an older joining decoder must verify.
    pub(super) fn validate_profile(
        &self,
        storage: &Storage,
        circle: &CircleManager,
        local: DeviceId,
        proposed: &DeviceProfile,
    ) -> Result<(), String> {
        let restricted = proposed.allowed_spaces != unisync_protocol::SPACE_MASK_DUAL;
        if proposed.device_id != local
            && !supports_spaces(&proposed.app_version)
            && (restricted || has_restricted_history(circle))
        {
            return Err(format!(
                "Update {} to UniSync 0.8.0 or later before pairing with this Circle",
                proposed.device_name
            ));
        }
        if restricted {
            for peer in circle
                .active_members()
                .iter()
                .filter(|p| p.device_id != local && p.device_id != proposed.device_id)
            {
                if !self.supports_spaces_in(storage, circle.circle_id(), peer) {
                    return Err(format!("Update {} to UniSync 0.8.0 or later and reconnect before changing Space roles", peer.device_name));
                }
            }
        }
        Ok(())
    }
}

fn has_restricted_history(circle: &CircleManager) -> bool {
    circle.snapshot().epoch_chain.iter().any(|epoch| {
        epoch
            .body
            .members
            .iter()
            .any(|member| member.allowed_spaces != unisync_protocol::SPACE_MASK_DUAL)
    })
}

pub(super) fn route_tier(ip: IpAddr) -> TransportTier {
    match ip.to_canonical() {
        IpAddr::V4(v4) if v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64 => {
            TransportTier::MeshVpn
        }
        IpAddr::V6(v6) if v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] => TransportTier::MeshVpn,
        _ => TransportTier::Lan,
    }
}

fn socket_for(endpoint: &EndpointAddr) -> Option<SocketAddr> {
    let ip = endpoint.ip.parse::<IpAddr>().ok()?.to_canonical();
    if ip.is_unspecified() || ip.is_multicast() || endpoint.port == 0 {
        return None;
    }
    Some(SocketAddr::new(ip, endpoint.port))
}

fn quic_route_still_valid(
    conn: &quinn::Connection,
    routes: &[(String, u8, Option<String>)],
) -> bool {
    let remote_ip = conn.remote_address().ip().to_canonical();
    if remote_ip.is_loopback() {
        return true;
    }
    if let Some(local_ip) = conn.local_ip().map(|ip| ip.to_canonical()) {
        if routes.iter().any(|(ip, _, _)| {
            ip.parse::<IpAddr>().ok().map(|a| a.to_canonical()) == Some(local_ip)
        }) {
            return true;
        }
        return false;
    }
    let target_tier = route_tier(remote_ip);
    routes.iter().any(|(ip, _, _)| {
        ip.parse::<IpAddr>()
            .ok()
            .map(|a| a.to_canonical())
            .is_some_and(|local| {
                local.is_ipv4() == remote_ip.is_ipv4() && route_tier(local) == target_tier
            })
    })
}

const PARALLEL_DIAL_GRACE: Duration = Duration::from_secs(3);

fn session_abandoned(
    incumbent_session: Uuid,
    incumbent_remote_boot_id: Option<Uuid>,
    incumbent_age: Duration,
    selection_local: Option<Uuid>,
    selection_remote: Option<Uuid>,
    selection_remote_boot_id: Option<Uuid>,
) -> bool {
    match (incumbent_remote_boot_id, selection_remote_boot_id) {
        // Different boot_id proves the remote process restarted; replace immediately.
        (Some(old_boot), Some(new_boot)) if old_boot != new_boot => true,
        // Same process: ignore nil-incumbent parallel dials raced during the initial burst,
        // while still replacing older half-open links or links superseded by another session.
        (Some(_), Some(_)) => {
            if selection_local != Some(incumbent_session) {
                return false;
            }
            match selection_remote {
                Some(id) if id == incumbent_session => false,
                Some(id) if id.is_nil() => incumbent_age >= PARALLEL_DIAL_GRACE,
                Some(_) => true,
                None => false,
            }
        }
        _ => {
            selection_local == Some(incumbent_session)
                && selection_remote.is_some_and(|id| id != incumbent_session)
        }
    }
}

#[derive(Default)]
struct SessionSelection {
    local: Option<Uuid>,
    remote: Option<Uuid>,
    remote_boot_id: Option<Uuid>,
}

impl SessionSelection {
    fn retain(&self, incumbent: &ActivePeerLink, candidate: &ActivePeerLink) -> bool {
        let abandoned = session_abandoned(
            incumbent.session,
            incumbent.remote_boot_id,
            incumbent.established_at.elapsed(),
            self.local,
            self.remote,
            self.remote_boot_id,
        );
        let agreed = self.local == Some(incumbent.session) && self.local == self.remote;
        !abandoned
            && !incumbent.is_closed()
            && (incumbent.rank() <= candidate.rank()
                || (agreed && incumbent.tier <= candidate.tier))
    }
}

impl ActivePeerLink {
    // Rank on information identical at both endpoints, even on asymmetric VPN routes.
    fn rank(&self) -> (TransportTier, DeviceId, Uuid) {
        (self.tier, self.initiator, self.session)
    }

    pub(super) fn generation(&self) -> (bool, usize) {
        if let Some(conn) = &self.quic {
            return (false, conn.stable_id());
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &self.iroh {
            return (true, conn.stable_id());
        }
        unreachable!("active connection has a transport")
    }

    fn peer_selected_existing_session(&self) -> bool {
        if let Some(quinn::ConnectionError::ApplicationClosed(close)) =
            self.quic.as_ref().and_then(|conn| conn.close_reason())
        {
            return close.reason.as_ref() == b"duplicate connection";
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(iroh::endpoint::ConnectionError::ApplicationClosed(close)) =
            self.iroh.as_ref().and_then(|conn| conn.close_reason())
        {
            return close.reason.as_ref() == b"duplicate connection";
        }
        false
    }

    fn close(&self, reason: &[u8]) {
        if let Some(conn) = &self.quic {
            conn.close(0u32.into(), reason);
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &self.iroh {
            conn.close(0u32.into(), reason);
        }
    }

    pub(super) fn is_closed(&self) -> bool {
        if let Some(conn) = &self.quic {
            return conn.close_reason().is_some();
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &self.iroh {
            return conn.close_reason().is_some();
        }
        true
    }

    async fn accept(&self) -> Result<(PeerSendStream, PeerRecvStream), EngineError> {
        if let Some(conn) = &self.quic {
            let (send, recv) = conn
                .accept_bi()
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            return Ok((PeerSendStream::Quic(send), PeerRecvStream::Quic(recv)));
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &self.iroh {
            let (send, recv) = conn
                .accept_bi()
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            return Ok((PeerSendStream::Iroh(send), PeerRecvStream::Iroh(recv)));
        }
        Err(EngineError::State("peer transport unavailable".into()))
    }
}

impl UniSyncEngine {
    pub fn discovered_peers(&self) -> Vec<DiscoveredPeer> {
        self.connectivity
            .nearby
            .read()
            .expect("discovery lock")
            .values()
            .cloned()
            .collect()
    }

    pub fn peer_diagnostics(&self, id: DeviceId) -> PeerDiagnostics {
        self.connectivity
            .peers
            .lock()
            .expect("peer lock")
            .get(&id)
            .map(|p| p.diagnostics.clone())
            .unwrap_or_default()
    }

    pub(super) fn member_profile(&self, id: DeviceId) -> Result<DeviceProfile, EngineError> {
        self.circle
            .read()
            .expect("circle lock")
            .as_ref()
            .and_then(|circle| {
                circle
                    .active_members()
                    .iter()
                    .find(|peer| peer.device_id == id && id != self.device_id())
                    .cloned()
            })
            .ok_or_else(|| NetworkError::UntrustedPeer(id).into())
    }

    pub(super) fn saved_contact(&self, id: DeviceId) -> Contact {
        self.circle_id_and_epoch()
            .ok()
            .and_then(|(circle, _)| self.storage.peer_contact(circle, id).ok().flatten())
            .and_then(|json| serde_json::from_str::<Contact>(&json).ok())
            .filter(|contact| now_unix_ms().saturating_sub(contact.observed) <= CONTACT_AGE_MS)
            .unwrap_or_default()
    }

    // Prefer the last authenticated Hello for offline delivery. A signed pairing
    // profile is the fallback for contacts saved before capability tracking.
    pub(super) fn last_known_spaces_support(&self, peer: &DeviceProfile) -> bool {
        self.circle_id_and_epoch().is_ok_and(|(id, _)| {
            self.connectivity
                .supports_spaces_in(&self.storage, id, peer)
        })
    }

    pub(super) fn record_connect_error(&self, id: DeviceId, error: &EngineError) {
        let mut peers = self.connectivity.peers.lock().expect("peer lock");
        let state = peers.entry(id).or_default();
        state.diagnostics.last_error = Some(error.to_string());
    }

    fn hello(
        &self,
        session: Option<Uuid>,
        tier: TransportTier,
        incumbent: Option<Uuid>,
    ) -> Result<WireMessage, EngineError> {
        let (circle_id, circle_epoch, hash) = self.circle_head()?;
        #[cfg(feature = "iroh-transport")]
        let iroh_contact = self
            .iroh
            .read()
            .expect("iroh lock")
            .as_ref()
            .and_then(|iroh| serde_json::to_string(&iroh.endpoint().addr()).ok());
        #[cfg(not(feature = "iroh-transport"))]
        let iroh_contact = None;
        Ok(WireMessage::Hello {
            circle_id,
            circle_epoch,
            protocol_version: PROTOCOL_VERSION,
            device: self.local_profile(),
            session,
            incumbent: Some(incumbent.unwrap_or_else(Uuid::nil)),
            route: Some(tier),
            head_hash: Some(hash),
            iroh_contact,
            boot_id: Some(self.boot_id),
            remote_control: true,
            delete_notices: true,
        })
    }

    /// The transport already authenticated this public key. Former members may receive
    /// only their own signed removal on the first stream and never enter peer_links.
    pub(super) async fn accept_authenticated_peer(
        self: &Arc<Self>,
        link: ActivePeerLink,
        public_key: [u8; 32],
    ) -> Result<(), EngineError> {
        let id = link.device_id;
        if self
            .member_profile(id)
            .is_ok_and(|member| member.ed25519_pub == public_key)
        {
            return self.establish_session(link, None).await;
        }
        let notice = {
            let guard = self.circle.read().expect("circle lock");
            let circle = guard.as_ref().ok_or(NetworkError::UntrustedPeer(id))?;
            let (member, epochs) = circle
                .revocation_for(id)
                .ok_or(NetworkError::UntrustedPeer(id))?;
            if member.ed25519_pub != public_key || !circle.is_active_member(&self.device_id()) {
                return Err(NetworkError::UntrustedPeer(id).into());
            }
            (member.x25519_pub, circle.circle_id(), epochs.to_vec())
        };
        let (x25519, circle, epochs) = notice;
        let result = timeout(HELLO_TIMEOUT, async {
            let (mut send, mut recv) = link.accept().await?;
            let Some(WireMessage::Hello {
                circle_id,
                device,
                protocol_version,
                ..
            }) = recv.read_wire().await?
            else {
                return Err(NetworkError::UntrustedPeer(id).into());
            };
            if circle_id != circle
                || protocol_version != PROTOCOL_VERSION
                || device.device_id != id
                || device.ed25519_pub != public_key
                || device.x25519_pub != x25519
            {
                return Err(NetworkError::UntrustedPeer(id).into());
            }
            send.write_wire(&WireMessage::CircleSyncResponse {
                circle_id,
                full_chain: true,
                epochs,
                key_grant: None,
            })
            .await?;
            send.finish().await;
            let _ = recv.read_wire().await;
            Ok::<_, EngineError>(())
        })
        .await;
        link.close(b"revoked");
        result.map_err(|_| EngineError::State("revocation notice timed out".into()))?
    }

    async fn handshake(
        self: &Arc<Self>,
        link: &mut ActivePeerLink,
        selection: &mut SessionSelection,
    ) -> Result<Option<(CircleId, DeviceProfile, Option<String>)>, EngineError> {
        let outbound = link.initiator == self.device_id();
        let (mut send, mut recv) = if outbound {
            self.open_bi_on_link(link).await?
        } else {
            link.accept().await?
        };
        selection.local = self
            .peer_links
            .read()
            .await
            .get(&link.device_id)
            .filter(|current| !current.is_closed())
            .map(|current| current.session);
        let mut sent_hello = self.hello(Some(link.session), link.tier, selection.local)?;
        if outbound {
            send.write_wire(&sent_hello).await?;
        }
        let first = recv.read_wire().await?;
        if let Some(WireMessage::CircleSyncResponse {
            circle_id,
            full_chain: true,
            epochs,
            key_grant: None,
        }) = first
        {
            if outbound && epochs.last().is_some_and(|epoch| {
                matches!(epoch.body.action, unisync_protocol::CircleAction::RevokeMember { revoked_device_id, .. }
                    if revoked_device_id == self.device_id())
            }) {
                self.apply_circle_sync(link.device_id, circle_id, true, epochs, None, CircleSyncMode::RevocationOnly).await?;
                send.finish().await;
            }
            return Err(EngineError::State("peer refused circle membership".into()));
        }
        let Some(WireMessage::Hello {
            circle_id,
            circle_epoch,
            head_hash,
            device,
            protocol_version,
            session,
            route,
            iroh_contact,
            incumbent,
            boot_id,
            remote_control,
            delete_notices,
        }) = first
        else {
            return Err(EngineError::State(
                "expected peer Hello; older peers must initiate the connection".into(),
            ));
        };
        let member = self.member_profile(link.device_id)?;
        if protocol_version != PROTOCOL_VERSION
            || self.circle_id_and_epoch()?.0 != circle_id
            || device.device_id != member.device_id
            || device.ed25519_pub != member.ed25519_pub
            || device.x25519_pub != member.x25519_pub
        {
            return Err(EngineError::State(
                "peer Hello does not match the trusted identity, protocol or circle".into(),
            ));
        }
        if outbound && session != Some(link.session) {
            return Err(EngineError::State(
                "peer did not acknowledge the sync session".into(),
            ));
        }
        if let Some(route) = route {
            match (link.tier, route) {
                (
                    TransportTier::Lan | TransportTier::MeshVpn,
                    TransportTier::Lan | TransportTier::MeshVpn,
                ) => link.tier = link.tier.max(route),
                (TransportTier::P2pIroh, TransportTier::P2pIroh) => {}
                _ => return Err(EngineError::State("inconsistent sync transport".into())),
            }
        }
        if !outbound {
            if session == Some(Uuid::nil()) {
                return Err(EngineError::State("empty peer session ID".into()));
            }
            // A v0.2.0 initiator already authenticates to us and sends its circle in Hello.
            link.session = session.unwrap_or_else(Uuid::new_v4);
            if session.is_some() {
                sent_hello = self.hello(session, link.tier, selection.local)?;
                send.write_wire(&sent_hello).await?;
            }
        }
        let WireMessage::Hello {
            circle_epoch: local_epoch,
            head_hash: Some(local_hash),
            ..
        } = sent_hello
        else {
            unreachable!()
        };
        if let Some(remote_hash) = head_hash {
            if remote_hash != local_hash {
                let result = self
                    .align_circle_heads(
                        link.device_id,
                        circle_id,
                        circle_epoch,
                        remote_hash,
                        &mut send,
                        &mut recv,
                    )
                    .await;
                // Existing signed history cannot be rewritten for an old decoder.
                // Preserve verification and tell the owner how to recover.
                if result.is_err()
                    && !supports_spaces(&device.app_version)
                    && self
                        .circle
                        .read()
                        .expect("circle lock")
                        .as_ref()
                        .is_some_and(has_restricted_history)
                {
                    return Err(EngineError::State(
                        "signed Circle history contains Space roles; update the peer to reconcile"
                            .into(),
                    ));
                }
                result?;
            }
        } else if local_epoch != circle_epoch {
            return Err(EngineError::State(
                "older peer has a different circle epoch; update the peer to reconcile".into(),
            ));
        }
        link.remote_boot_id = boot_id;
        link.supports_delete_notices = delete_notices;
        link.remote_control = remote_control.then(|| Arc::new(AsyncMutex::new(())));
        selection.remote = incumbent;
        selection.remote_boot_id = boot_id;
        if incumbent.is_some() {
            if self
                .peer_links
                .read()
                .await
                .get(&link.device_id)
                .is_some_and(|old| selection.retain(old, link))
            {
                link.close(b"duplicate connection");
                return Ok(None);
            }
            let ready = WireMessage::SessionReady {
                session: link.session,
            };
            let (_, reply) = tokio::try_join!(send.write_wire(&ready), recv.read_wire())?;
            if reply.as_ref() != Some(&ready) {
                return Err(EngineError::State(
                    "peer did not select this sync session".into(),
                ));
            }
        }
        send.finish().await;
        Ok(Some((circle_id, device, iroh_contact)))
    }

    fn circle_head(&self) -> Result<(CircleId, u64, [u8; 32]), EngineError> {
        let guard = self.circle.read().expect("circle lock");
        let circle = guard
            .as_ref()
            .ok_or_else(|| EngineError::State("missing circle".into()))?;
        Ok((
            circle.circle_id(),
            circle.current_epoch(),
            circle.head_hash()?,
        ))
    }

    // Exchange signed membership history before making any data streams available.
    // Replaying a valid admission from the losing branch may create another epoch.
    async fn align_circle_heads(
        self: &Arc<Self>,
        peer: DeviceId,
        circle_id: CircleId,
        mut remote_epoch: u64,
        mut remote_hash: [u8; 32],
        send: &mut PeerSendStream,
        recv: &mut PeerRecvStream,
    ) -> Result<(), EngineError> {
        for _ in 0..4 {
            let response = {
                let guard = self.circle.read().expect("circle lock");
                let c = guard
                    .as_ref()
                    .ok_or_else(|| EngineError::State("missing circle".into()))?;
                if c.circle_id() != circle_id {
                    return Err(CircleError::CircleIdMismatch.into());
                }
                let (full_chain, epochs) = c.sync_payload_for(remote_epoch, &remote_hash);
                WireMessage::CircleSyncResponse {
                    circle_id,
                    full_chain,
                    epochs,
                    key_grant: None,
                }
            };
            let (_, received) = tokio::try_join!(send.write_wire(&response), recv.read_wire())?;
            let Some(WireMessage::CircleSyncResponse {
                circle_id: offered,
                full_chain,
                epochs,
                ..
            }) = received
            else {
                return Err(EngineError::State("expected signed circle history".into()));
            };
            if offered != circle_id {
                return Err(CircleError::CircleIdMismatch.into());
            }
            self.apply_circle_sync(
                peer,
                circle_id,
                full_chain,
                epochs,
                None,
                CircleSyncMode::Exchange,
            )
            .await?;
            self.member_profile(peer)?;
            let (current, epoch, hash) = self.circle_head()?;
            if current != circle_id {
                return Err(CircleError::CircleIdMismatch.into());
            }
            let ack = WireMessage::CircleSyncRequest {
                circle_id,
                head_epoch: epoch,
                head_hash: hash,
                key_epoch_hash: None,
            };
            let (_, confirmed) = tokio::try_join!(send.write_wire(&ack), recv.read_wire())?;
            let Some(WireMessage::CircleSyncRequest {
                circle_id: other,
                head_epoch,
                head_hash,
                ..
            }) = confirmed
            else {
                return Err(EngineError::State(
                    "expected circle head confirmation".into(),
                ));
            };
            if other != circle_id {
                return Err(CircleError::CircleIdMismatch.into());
            }
            if hash == head_hash && epoch == head_epoch {
                return Ok(());
            }
            remote_epoch = head_epoch;
            remote_hash = head_hash;
        }
        Err(EngineError::State(
            "circle head changed during reconciliation".into(),
        ))
    }

    pub(super) async fn establish_session(
        self: &Arc<Self>,
        mut link: ActivePeerLink,
        address: Option<SocketAddr>,
    ) -> Result<(), EngineError> {
        let mut selection = SessionSelection::default();
        let exchange = timeout(HELLO_TIMEOUT, self.handshake(&mut link, &mut selection))
            .await
            .map_err(|_| EngineError::State("peer Hello timed out".into()))
            .and_then(|result| result);
        let (circle, profile, hint) = match exchange {
            Ok(Some(value)) => value,
            Ok(None) => return Ok(()),
            Err(_)
                if link.peer_selected_existing_session() && self.online(link.device_id).await =>
            {
                return Ok(())
            }
            Err(error) => {
                link.close(b"sync handshake rejected");
                return Err(error);
            }
        };
        let id = link.device_id;
        let now = now_unix_ms();
        {
            let mut links = self.peer_links.write().await;
            if self.connectivity.stopped.load(Ordering::Acquire)
                || self.circle_id_and_epoch()?.0 != circle
            {
                link.close(b"circle or engine changed");
                return Err(EngineError::State(
                    "circle or engine changed during handshake".into(),
                ));
            }
            // Publish the capability and membership atomically with respect to signers.
            let membership = self.circle.read().expect("circle lock");
            let verified_member = membership
                .as_ref()
                .filter(|c| c.circle_id() == circle)
                .and_then(|c| c.find_member(&id))
                .ok_or(NetworkError::UntrustedPeer(id))?;
            if let Some(current) = links.get(&id) {
                if selection.retain(current, &link) {
                    link.close(b"duplicate connection");
                    return Ok(());
                }
                current.close(b"superseded connection");
            }
            // Clear the prior generation before serving any streams. A legacy
            // SyncSummary can arrive while Circle reconciliation is still running.
            self.legacy_replica_peers
                .lock()
                .expect("legacy replicas")
                .remove(&id);
            link.supports_spaces = supports_spaces(&profile.app_version);
            link.established_at = Instant::now();
            links.insert(id, link.clone());
            info!(peer = %id, route = ?link.tier, session = %link.session, "sync session ready");
            let mut peers = self.connectivity.peers.lock().expect("peer lock");
            let state = peers.entry(id).or_default();
            state.spaces_support = Some((circle, self.storage.membership_revision(), link.supports_spaces));
            state.failures = 0;
            state.diagnostics.last_connected_ms = Some(now);
            state.diagnostics.last_error = None;
            state.diagnostics.next_retry_ms = None;
            let _ = self.events.send(EngineEvent::PeerConnected {
                device_id: id,
                device_name: verified_member.device_name.clone(),
                tier: link.tier,
            });
        }
        let mut addresses: Vec<_> = address.into_iter().collect();
        for candidate in profile.endpoints.iter().filter_map(socket_for).take(32) {
            if !addresses.contains(&candidate) {
                addresses.push(candidate);
            }
        }
        let contact = Contact {
            observed: now,
            addresses,
            supports_spaces: Some(link.supports_spaces),
            iroh: hint.filter(|s| s.len() <= 8192),
        };
        if let Ok(json) = serde_json::to_string(&contact) {
            if let Err(error) = self.storage.save_peer_contact(circle, id, &json) {
                warn!("failed to persist authenticated contact for {id}: {error}");
            }
        }
        let engine = self.clone();
        let mut stop = self.shutdown_tx.subscribe();
        tokio::spawn(async move {
            // A transfer can reconnect through a separate client socket.
            // Closing the shared listener alone would leave that link alive.
            let session = engine.clone().serve_session(link.clone());
            tokio::pin!(session);
            if !engine.connectivity.stopped.load(Ordering::Acquire) {
                tokio::select! {
                    _ = &mut session => return,
                    _ = stop.recv() => {}
                }
            }
            link.close(b"shutdown");
            session.await;
        });
        let engine = self.clone();
        tokio::spawn(async move {
            if let Err(error) = engine.reconcile_circle_with_peer(id).await {
                debug!(peer = %id, %error, "circle reconciliation deferred");
            }
            if engine.member_profile(id).is_ok() {
                engine.on_peer_ready(id).await;
            }
        });
        Ok(())
    }

    async fn serve_session(self: Arc<Self>, link: ActivePeerLink) {
        let id = link.device_id;
        let generation = link.generation();
        let control_slots = Arc::new(tokio::sync::Semaphore::new(128));
        let blob_slots = Arc::new(tokio::sync::Semaphore::new(16));
        let query_slots = Arc::new(tokio::sync::Semaphore::new(16));
        let transfer_slots = Arc::new(tokio::sync::Semaphore::new(16));
        let reason = loop {
            let permit = control_slots
                .clone()
                .acquire_owned()
                .await
                .expect("live stream limiter");
            let (mut send, mut recv) = match link.accept().await {
                Ok(streams) => streams,
                Err(e) => break e.to_string(),
            };
            let engine = self.clone();
            let blob_slots = blob_slots.clone();
            let query_slots = query_slots.clone();
            let transfer_slots = transfer_slots.clone();
            tokio::spawn(async move {
                let control_permit = permit;
                let Ok(Ok(Some(msg))) = timeout(Duration::from_secs(20), recv.read_wire()).await
                else {
                    return;
                };
                if engine.member_profile(id).is_err()
                    || !engine
                        .peer_links
                        .read()
                        .await
                        .get(&id)
                        .is_some_and(|current| current.generation() == generation)
                {
                    return;
                }
                if let WireMessage::FileTransferStreamOpen {
                    transfer_id,
                    file_index,
                    start_offset,
                    expected_remaining_bytes,
                    wait_for_resume_ready,
                } = msg
                {
                    // Release the control-plane slot immediately so long file transfers never
                    // starve live clipboard replication, OTPs, or heartbeats.
                    drop(control_permit);
                    let Ok(_transfer_permit) = transfer_slots.acquire_owned().await else {
                        return;
                    };
                    engine
                        .handle_incoming_file_stream(IncomingFileStream {
                            peer_id: id,
                            transfer_id,
                            file_index,
                            start_offset,
                            expected_remaining_bytes,
                            wait_for_resume_ready,
                            send,
                            recv,
                        })
                        .await;
                    return;
                }
                if matches!(msg, WireMessage::PullBlobRequest { .. }) {
                    // Release the control-plane slot immediately so concurrent 1 MiB blob pulls
                    // never exhaust control slots or head-of-line block urgent clips/OTPs.
                    drop(control_permit);
                    let Ok(_blob_permit) = blob_slots.acquire_owned().await else {
                        return;
                    };
                    send.set_priority(crate::transfer::STREAM_PRIORITY_BLOB);
                    if let Some(reply) = engine.handle_trusted_message(id, msg).await {
                        let _ = timeout(Duration::from_secs(20), send.write_wire(&reply)).await;
                    }
                    send.finish().await;
                    return;
                }
                if matches!(msg, WireMessage::FileTransferQuery { .. }) {
                    // Isolate transfer checkpoint queries from the urgent control lane so an
                    // in-flight file transfer's receive_lock can never exhaust control slots.
                    drop(control_permit);
                    let Ok(_query_permit) = query_slots.acquire_owned().await else {
                        return;
                    };
                    send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
                    if let Some(reply) = engine.handle_trusted_message(id, msg).await {
                        let _ = timeout(Duration::from_secs(20), send.write_wire(&reply)).await;
                    }
                    send.finish().await;
                    return;
                }
                send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
                if let Some(reply) = engine.handle_trusted_message(id, msg).await {
                    let _ = timeout(Duration::from_secs(20), send.write_wire(&reply)).await;
                }
                send.finish().await;
            });
        };
        let mut links = self.peer_links.write().await;
        if links
            .get(&id)
            .is_some_and(|current| current.generation() == generation)
        {
            links.remove(&id);
            let mut peers = self.connectivity.peers.lock().expect("peer lock");
            let state = peers.entry(id).or_default();
            state.diagnostics.last_error = Some(reason);
            state.diagnostics.next_retry_ms = Some(now_unix_ms());
            let _ = self
                .events
                .send(EngineEvent::PeerDisconnected { device_id: id });
            self.connectivity.wake.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_features_require_a_known_capable_build() {
        for version in ["", "dev", "0.7.1", "0.7.99", "0.8", "0.8.bad", "1.0.0.0"] {
            assert!(!supports_spaces(version), "{version}");
        }
        for version in ["0.8.0", "v0.8.1", "0.10.0", "1.0.0"] {
            assert!(supports_spaces(version), "{version}");
        }
    }

    #[test]
    fn session_abandoned_distinguishes_parallel_dials_from_restarts_and_half_open_drops() {
        let incumbent = Uuid::new_v4();
        let other = Uuid::new_v4();
        let boot_a = Uuid::new_v4();
        let boot_b = Uuid::new_v4();

        // Parallel dial from the same process shortly after install is NOT abandoned.
        assert!(!session_abandoned(
            incumbent,
            Some(boot_a),
            Duration::from_millis(250),
            Some(incumbent),
            Some(Uuid::nil()),
            Some(boot_a),
        ));

        // Real peer restart (different boot_id) IS abandoned immediately even at 0ms age.
        assert!(session_abandoned(
            incumbent,
            Some(boot_a),
            Duration::from_millis(50),
            Some(incumbent),
            Some(Uuid::nil()),
            Some(boot_b),
        ));

        // Same process reconnecting after an older link went half-open IS abandoned past grace.
        assert!(session_abandoned(
            incumbent,
            Some(boot_a),
            Duration::from_secs(5),
            Some(incumbent),
            Some(Uuid::nil()),
            Some(boot_a),
        ));

        // Same process that already moved to another non-nil session IS abandoned immediately.
        assert!(session_abandoned(
            incumbent,
            Some(boot_a),
            Duration::from_millis(100),
            Some(incumbent),
            Some(other),
            Some(boot_a),
        ));

        // Same process agreeing on incumbent (e.g. non-destructive tier upgrade) is NOT abandoned.
        assert!(!session_abandoned(
            incumbent,
            Some(boot_a),
            Duration::from_secs(60),
            Some(incumbent),
            Some(incumbent),
            Some(boot_a),
        ));
    }

    #[tokio::test]
    async fn nearby_discovery_evicts_on_removed_and_refresh_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "Local Mac".into(),
            PlatformKind::MacOs,
        );
        cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        assert!(!engine.mdns_enabled());

        let mut events = engine.subscribe();
        let sim_a = DeviceId::from_ed25519_pub(&[0xA1; 32]);
        let sim_b = DeviceId::from_ed25519_pub(&[0xB2; 32]);
        let mk_peer = |id: DeviceId, name: &str, port: u16| DiscoveredPeer {
            device_id: id,
            device_name: name.into(),
            platform: PlatformKind::Ios,
            iroh_node_id: None,
            endpoints: vec![EndpointAddr {
                ip: "10.0.0.50".into(),
                port,
                prefix_len: 24,
                tier: TransportTier::Lan,
                interface_name: None,
                last_seen_ms: now_unix_ms(),
            }],
            protocol_version: PROTOCOL_VERSION,
            supports_nearby_pairing: true,
        };

        engine.observe(DiscoveryUpdate::Resolved(mk_peer(
            sim_a,
            "UniSync iOS QA",
            14129,
        )));
        engine.observe(DiscoveryUpdate::Resolved(mk_peer(
            sim_b,
            "UniSync CI iPhone",
            53169,
        )));
        assert_eq!(engine.discovered_peers().len(), 2);

        // Explicit ServiceRemoved evicts only the departing device.
        engine.observe(DiscoveryUpdate::Removed(sim_a));
        let remaining = engine.discovered_peers();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].device_id, sim_b);

        // refresh_connectivity() flushes stale cached discovery entries and notifies UI listeners.
        engine.refresh_connectivity();
        timeout(Duration::from_secs(3), async {
            while !engine.discovered_peers().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("refresh_connectivity should evict stale nearby peers");

        let saw_change = timeout(Duration::from_secs(1), async {
            while let Ok(ev) = events.recv().await {
                if matches!(ev, EngineEvent::PeerDiscoveryChanged) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false);
        assert!(saw_change, "expected PeerDiscoveryChanged event on eviction");

        engine.shutdown();
    }
}
