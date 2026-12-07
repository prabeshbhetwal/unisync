use crate::backup::{export_encrypted_backup, import_encrypted_backup, BackupArchive, BackupBlob, BackupError};
use crate::blob_store::{BlobError, BlobStore, ChunkAssembler};
use crate::circle::{CircleError, CircleManager};
use crate::clock::{now_unix_ms, HlcClock};
use crate::crypto::{CryptoError, DeviceIdentity, PlatformSecretVault};
#[cfg(feature = "iroh-transport")]
use crate::iroh_transport::{read_iroh_message, write_iroh_message, IrohTransport};
use crate::network::{
    enumerate_ranked_endpoints, read_wire_message, write_wire_message, DiscoveredPeer,
    MdnsDiscovery, NetworkError, QuicTransport, DEFAULT_QUIC_PORT, UNISYNC_PAIR_ALPN,
};
use crate::pairing::{
    generate_pin6, generate_qr_secret, PairingAcceptor, PairingError, PairingGuard,
    PairingInitiator,
};
use crate::policy::{
    classify_text, evaluate_capture_policy, CaptureDecision, ClipboardProbe, PrivacyPolicyConfig,
};
use crate::relay_client::RelayClient;
use crate::storage::{InsertOutcome, SearchFilter, Storage, StorageError, TaskKind};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use thiserror::Error;
use tokio::sync::{broadcast, RwLock as AsyncRwLock};
use tracing::{debug, info, warn};
use unisync_protocol::{
    BlobRef, CircleId, DeviceId, DeviceProfile, EndpointAddr, FileEntry, PairingCancel,
    PairingMessage, PairingMode, PasteMutation, PasteRecord, PasteRepresentation, PasteType,
    PlatformKind, QrPairingPayload, TransportTier, WireMessage, DEFAULT_LOCAL_REF_THRESHOLD_BYTES,
    DEFAULT_WAN_MAX_FILE_BYTES, FILE_CHUNK_SIZE, PROTOCOL_VERSION, UNISYNC_ALPN,
};
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("blob error: {0}")]
    Blob(#[from] BlobError),
    #[error("circle error: {0}")]
    Circle(#[from] CircleError),
    #[error("pairing error: {0}")]
    Pairing(#[from] PairingError),
    #[error("network error: {0}")]
    Network(#[from] NetworkError),
    #[error("backup error: {0}")]
    Backup(#[from] BackupError),
    #[error("protocol error: {0}")]
    Protocol(#[from] unisync_protocol::ProtocolError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("engine state error: {0}")]
    State(String),
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub data_dir: PathBuf,
    pub device_name: String,
    pub platform: PlatformKind,
    pub os_version: String,
    pub app_version: String,
    pub bind_addr: SocketAddr,
    pub enable_mdns: bool,
    pub enable_iroh: bool,
    pub relay_url: Option<String>,
    pub relay_token: Option<String>,
    pub privacy: PrivacyPolicyConfig,
    pub media_ttl_ms: u64,
    pub max_storage_bytes: u64,
    pub local_ref_threshold_bytes: u64,
    pub wan_max_file_bytes: u64,
}

impl EngineConfig {
    pub fn default_for(data_dir: PathBuf, device_name: String, platform: PlatformKind) -> Self {
        Self {
            data_dir,
            device_name,
            platform,
            os_version: std::env::consts::OS.to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_QUIC_PORT),
            enable_mdns: true,
            enable_iroh: true,
            relay_url: None,
            relay_token: None,
            privacy: PrivacyPolicyConfig::default_enabled(),
            media_ttl_ms: 7 * 24 * 60 * 60 * 1000, // 7 days
            max_storage_bytes: 2 * 1024 * 1024 * 1024, // 2 GiB
            local_ref_threshold_bytes: DEFAULT_LOCAL_REF_THRESHOLD_BYTES,
            wan_max_file_bytes: DEFAULT_WAN_MAX_FILE_BYTES,
        }
    }
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    LocalPasteCaptured(PasteRecord),
    RemotePasteReceived(PasteRecord),
    ItemMutated(PasteMutation),
    PeerConnected {
        device_id: DeviceId,
        device_name: String,
        tier: TransportTier,
    },
    PeerDisconnected {
        device_id: DeviceId,
    },
    CircleUpdated {
        circle_id: CircleId,
        epoch: u64,
        member_count: usize,
    },
    PeerDiscovered(DiscoveredPeer),
    PairingCompleted {
        peer: DeviceProfile,
        circle_id: CircleId,
        epoch: u64,
    },
}

/// Active pairing offer displayed on screen while waiting for a new device to join.
#[derive(Debug, Clone)]
pub struct ActivePairingOffer {
    pub mode: PairingMode,
    pub pin6: Option<String>,
    pub qr_uri: Option<String>,
    pub expires_at_ms: u64,
}

struct PendingAcceptorSecret {
    mode: PairingMode,
    secret_bytes: Vec<u8>,
    expires_at_ms: u64,
}

#[derive(Clone)]
struct ActivePeerLink {
    device_id: DeviceId,
    tier: TransportTier,
    quic: Option<quinn::Connection>,
    #[cfg(feature = "iroh-transport")]
    iroh: Option<iroh::endpoint::Connection>,
}

/// Unified UniSync engine shared across macOS, Windows, Linux, Android (UniFFI), CLI, and MCP.
pub struct UniSyncEngine {
    config: RwLock<EngineConfig>,
    identity: DeviceIdentity,
    clock: HlcClock,
    storage: Storage,
    blob_store: BlobStore,
    circle: Arc<RwLock<Option<CircleManager>>>,
    quic: Arc<QuicTransport>,
    #[cfg(feature = "iroh-transport")]
    iroh: Option<Arc<IrohTransport>>,
    mdns: Mutex<Option<MdnsDiscovery>>,
    relay: RwLock<Option<RelayClient>>,
    pairing_guard: Mutex<PairingGuard>,
    pending_pairing: Mutex<Option<PendingAcceptorSecret>>,
    peer_links: AsyncRwLock<HashMap<DeviceId, ActivePeerLink>>,
    peer_endpoints: RwLock<HashMap<DeviceId, Vec<EndpointAddr>>>,
    events: broadcast::Sender<EngineEvent>,
    shutdown_tx: broadcast::Sender<()>,
}

impl UniSyncEngine {
    /// Boots the complete UniSync engine: loads/creates identity via OS vault, opens SQLCipher DB
    /// & encrypted blob store, binds QUIC mTLS + optional mDNS/iroh, and launches background tasks.
    pub async fn start(config: EngineConfig) -> Result<Arc<Self>, EngineError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let vault = PlatformSecretVault::new(config.data_dir.join("identity.vault"));
        let identity = vault.load_or_create_identity()?;
        let device_id = identity.device_id();

        let storage = Storage::open(config.data_dir.join("unisync.db"), identity.db_master_key())?;
        let blob_store = BlobStore::new(config.data_dir.join("blobs"), *identity.blob_master_key())?
            .with_ref_threshold(config.local_ref_threshold_bytes);

        let clock = HlcClock::new(device_id);
        let circle_slot: Arc<RwLock<Option<CircleManager>>> = Arc::new(RwLock::new(None));

        // Bind Tier 1 & Tier 2 direct QUIC TLS 1.3 mTLS transport (with ephemeral port fallback)
        let quic = match QuicTransport::bind(config.bind_addr, identity.clone(), circle_slot.clone()) {
            Ok(q) => Arc::new(q),
            Err(_) if config.bind_addr.port() != 0 => {
                let fallback = SocketAddr::new(config.bind_addr.ip(), 0);
                Arc::new(QuicTransport::bind(fallback, identity.clone(), circle_slot.clone())?)
            }
            Err(e) => return Err(e.into()),
        };

        // Optional Tier 3 iroh P2P QUIC transport
        #[cfg(feature = "iroh-transport")]
        let iroh = if config.enable_iroh {
            match IrohTransport::bind(&identity).await {
                Ok(ep) => Some(Arc::new(ep)),
                Err(err) => {
                    warn!("iroh P2P bind failed (continuing with LAN/VPN QUIC): {err}");
                    None
                }
            }
        } else {
            None
        };

        let iroh_node_id = {
            #[cfg(feature = "iroh-transport")]
            {
                iroh.as_ref().map(|i| i.node_id_string())
            }
            #[cfg(not(feature = "iroh-transport"))]
            {
                None::<String>
            }
        };

        // Load existing circle from SQLCipher or found a fresh circle (epoch 0)
        let circle_mgr = match storage.load_circle_snapshot()? {
            Some(snap) => CircleManager::from_verified_snapshot(snap)?,
            None => {
                let prof = build_local_profile(
                    &identity,
                    &config,
                    quic.local_addr().port(),
                    iroh_node_id.clone(),
                );
                let created = CircleManager::create(&identity, prof)?;
                storage.save_circle_snapshot(created.snapshot())?;
                created
            }
        };
        *circle_slot.write().expect("circle lock") = Some(circle_mgr);

        let relay = config
            .relay_url
            .as_ref()
            .map(|u| RelayClient::new(u.clone(), config.relay_token.clone()));

        let (events, _) = broadcast::channel(512);
        let (shutdown_tx, _) = broadcast::channel(8);

        let engine = Arc::new(Self {
            config: RwLock::new(config.clone()),
            identity,
            clock,
            storage,
            blob_store,
            circle: circle_slot,
            quic,
            #[cfg(feature = "iroh-transport")]
            iroh,
            mdns: Mutex::new(None),
            relay: RwLock::new(relay),
            pairing_guard: Mutex::new(PairingGuard::new()),
            pending_pairing: Mutex::new(None),
            peer_links: AsyncRwLock::new(HashMap::new()),
            peer_endpoints: RwLock::new(HashMap::new()),
            events,
            shutdown_tx,
        });

        // Start Tier 1 mDNS advertiser/browser if enabled
        if config.enable_mdns {
            match MdnsDiscovery::start(
                engine.device_id(),
                &config.device_name,
                config.platform,
                engine.quic.local_addr().port(),
                iroh_node_id.as_deref(),
            ) {
                Ok((mdns, mut rx)) => {
                    *engine.mdns.lock().expect("mdns lock") = Some(mdns);
                    let eng = engine.clone();
                    let mut stop = eng.shutdown_tx.subscribe();
                    tokio::spawn(async move {
                        loop {
                            tokio::select! {
                                _ = stop.recv() => break,
                                Some(peer) = rx.recv() => {
                                    eng.handle_discovered_peer(peer).await;
                                }
                                else => break,
                            }
                        }
                    });
                }
                Err(err) => {
                    warn!("mDNS discovery unavailable: {err}");
                }
            }
        }

        // Spawn direct QUIC incoming accept loop
        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        incoming = eng.quic.endpoint().accept() => {
                            let Some(incoming) = incoming else { break; };
                            let eng2 = eng.clone();
                            tokio::spawn(async move {
                                match incoming.await {
                                    Ok(conn) => eng2.handle_incoming_quic_connection(conn).await,
                                    Err(e) => warn!("incoming QUIC handshake rejected: {e}"),
                                }
                            });
                        }
                    }
                }
            });
        }

        // Spawn Tier 3 iroh incoming accept loop
        #[cfg(feature = "iroh-transport")]
        if let Some(iroh_ep) = engine.iroh.clone() {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        incoming = iroh_ep.endpoint().accept() => {
                            let Some(incoming) = incoming else { break; };
                            let eng2 = eng.clone();
                            tokio::spawn(async move {
                                match incoming.await {
                                    Ok(conn) => eng2.handle_incoming_iroh_connection(conn).await,
                                    Err(e) => debug!("incoming iroh handshake rejected: {e}"),
                                }
                            });
                        }
                    }
                }
            });
        }

        // Spawn durable background task & GC worker
        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut task_tick = tokio::time::interval(std::time::Duration::from_secs(2));
                let mut gc_tick = tokio::time::interval(std::time::Duration::from_secs(300));
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = task_tick.tick() => {
                            let _ = eng.process_due_tasks().await;
                        }
                        _ = gc_tick.tick() => {
                            let _ = eng.run_gc();
                        }
                    }
                }
            });
        }

        // Auto-reconnect to already-paired circle members (LAN/VPN first, then Tier 3 iroh)
        {
            let eng = engine.clone();
            tokio::spawn(async move {
                let local_id = eng.device_id();
                for member in eng.active_members() {
                    if member.device_id == local_id {
                        continue;
                    }
                    let mut connected = false;
                    for ep in &member.endpoints {
                        if let Ok(ip) = ep.ip.parse::<IpAddr>() {
                            let addr = SocketAddr::new(ip, ep.port);
                            if let Ok(Ok(())) = tokio::time::timeout(
                                std::time::Duration::from_secs(3),
                                eng.connect_peer_quic(member.device_id, addr),
                            )
                            .await
                            {
                                connected = true;
                                break;
                            }
                        }
                    }
                    #[cfg(feature = "iroh-transport")]
                    if !connected {
                        if let Some(node_id) = member.iroh_node_id.as_deref() {
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_secs(10),
                                eng.connect_peer_iroh(member.device_id, node_id),
                            )
                            .await;
                        }
                    }
                    let _ = connected;
                }
            });
        }

        info!(
            "UniSyncEngine started: device_id={}, quic={}",
            engine.device_id(),
            engine.quic.local_addr()
        );
        Ok(engine)
    }

    pub fn device_id(&self) -> DeviceId {
        self.identity.device_id()
    }

    pub fn local_quic_addr(&self) -> SocketAddr {
        self.quic.local_addr()
    }

    pub fn iroh_node_id(&self) -> Option<String> {
        #[cfg(feature = "iroh-transport")]
        {
            self.iroh.as_ref().map(|i| i.node_id_string())
        }
        #[cfg(not(feature = "iroh-transport"))]
        {
            None
        }
    }

    pub fn local_profile(&self) -> DeviceProfile {
        let cfg = self.config.read().expect("cfg lock");
        build_local_profile(
            &self.identity,
            &cfg,
            self.quic.local_addr().port(),
            self.iroh_node_id(),
        )
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    pub fn blob_store(&self) -> &BlobStore {
        &self.blob_store
    }

    pub fn circle_snapshot(&self) -> Option<unisync_protocol::CircleSnapshot> {
        self.circle
            .read()
            .expect("circle lock")
            .as_ref()
            .map(|c| c.snapshot().clone())
    }

    pub fn active_members(&self) -> Vec<DeviceProfile> {
        self.circle
            .read()
            .expect("circle lock")
            .as_ref()
            .map(|c| c.active_members().to_vec())
            .unwrap_or_default()
    }

    pub async fn connected_peers(&self) -> Vec<(DeviceId, TransportTier)> {
        self.peer_links
            .read()
            .await
            .values()
            .map(|l| (l.device_id, l.tier))
            .collect()
    }

    pub fn update_privacy_config(&self, privacy: PrivacyPolicyConfig) {
        self.config.write().expect("cfg lock").privacy = privacy;
    }

    pub fn update_device_name(&self, device_name: String) {
        let trimmed = device_name.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.config.write().expect("cfg lock").device_name = trimmed;
        // If this device is still alone in its initial epoch-0 circle, refresh the stored solo profile name
        let is_solo_epoch0 = self
            .circle
            .read()
            .expect("circle lock")
            .as_ref()
            .map(|c| c.current_epoch() == 0 && c.active_members().len() == 1)
            .unwrap_or(false);
        if is_solo_epoch0 {
            let prof = self.local_profile();
            if let Ok(fresh) = CircleManager::create(&self.identity, prof) {
                let _ = self.storage.save_circle_snapshot(fresh.snapshot());
                *self.circle.write().expect("circle lock") = Some(fresh);
            }
        }
    }

    pub fn configure_relay(&self, url: Option<String>, token: Option<String>) {
        let mut cfg = self.config.write().expect("cfg lock");
        cfg.relay_url = url.clone();
        cfg.relay_token = token.clone();
        *self.relay.write().expect("relay lock") = url.map(|u| RelayClient::new(u, token));
    }

    /// Shuts down mDNS, QUIC, and background workers gracefully.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(());
        if let Some(mdns) = self.mdns.lock().expect("mdns lock").take() {
            mdns.shutdown();
        }
        self.quic.endpoint().close(0u32.into(), b"shutdown");
    }

    // -------------------------------------------------------------------------
    // Pairing (RFC 9382 SPAKE2 with encrypted handshake & Signed Device Circle)
    // -------------------------------------------------------------------------

    /// Arms this device as a SPAKE2 pairing acceptor and returns a 6-digit PIN or QR URI.
    pub fn start_pairing_acceptor(
        &self,
        mode: PairingMode,
        ttl_secs: u64,
    ) -> Result<ActivePairingOffer, EngineError> {
        self.pairing_guard
            .lock()
            .expect("guard lock")
            .issue_new_credential()?;

        let expires_at_ms = now_unix_ms() + ttl_secs * 1000;
        let (secret_bytes, pin6, qr_uri) = match mode {
            PairingMode::Pin6 => {
                let pin = generate_pin6();
                (pin.as_bytes().to_vec(), Some(pin), None)
            }
            PairingMode::QrSecret => {
                let secret = generate_qr_secret();
                let prof = self.local_profile();
                let payload = QrPairingPayload {
                    protocol_version: PROTOCOL_VERSION,
                    device_id: prof.device_id,
                    device_name: prof.device_name,
                    iroh_node_id: prof.iroh_node_id,
                    endpoints: prof.endpoints,
                    pake_secret: secret,
                    expires_at_ms,
                };
                let uri = payload.to_uri()?;
                (secret.to_vec(), None, Some(uri))
            }
        };

        *self.pending_pairing.lock().expect("pairing lock") = Some(PendingAcceptorSecret {
            mode,
            secret_bytes,
            expires_at_ms,
        });

        Ok(ActivePairingOffer {
            mode,
            pin6,
            qr_uri,
            expires_at_ms,
        })
    }

    pub fn reset_pairing_lockout(&self) {
        self.pairing_guard
            .lock()
            .expect("guard lock")
            .reset_lockout_locally();
    }

    /// Connects to a peer over QUIC `/unisync/pair/1` using a 6-digit PIN and joins its Signed Device Circle.
    pub async fn pair_with_pin(
        self: &Arc<Self>,
        addr: SocketAddr,
        pin: &str,
    ) -> Result<DeviceProfile, EngineError> {
        self.run_initiator_pairing_quic(addr, PairingMode::Pin6, pin.as_bytes())
            .await
    }

    /// Pairs using either a direct `host:port` (with crisp 3 s timeout and automatic fallback to
    /// `fallback_iroh_node_id` if firewalled) OR a direct `iroh` NodeId.
    pub async fn pair_with_pin_auto(
        self: &Arc<Self>,
        target: &str,
        pin: &str,
        fallback_iroh_node_id: Option<&str>,
    ) -> Result<DeviceProfile, EngineError> {
        let trimmed = target.trim();
        if let Ok(sock) = trimmed.parse::<SocketAddr>() {
            match tokio::time::timeout(
                std::time::Duration::from_secs(3),
                self.pair_with_pin(sock, pin),
            )
            .await
            {
                Ok(Ok(peer)) => return Ok(peer),
                Ok(Err(e)) => {
                    if let Some(node_id) = fallback_iroh_node_id {
                        if let Ok(peer) = self.pair_with_iroh_pin(node_id, pin).await {
                            return Ok(peer);
                        }
                    }
                    return Err(e);
                }
                Err(_) => {
                    if let Some(node_id) = fallback_iroh_node_id {
                        return self.pair_with_iroh_pin(node_id, pin).await;
                    }
                    return Err(NetworkError::Quic(format!(
                        "direct connect to {sock} timed out (tip: use QR or iroh NodeId if blocked by firewall)"
                    ))
                    .into());
                }
            }
        }
        self.pair_with_iroh_pin(trimmed, pin).await
    }

    /// Connects to a peer over Tier 3 `iroh` P2P QUIC `/unisync/pair/1` using its `EndpointId`
    /// and a 6-digit SPAKE2 PIN, punching through NATs and OS firewalls with zero firewall rules.
    pub async fn pair_with_iroh_pin(
        self: &Arc<Self>,
        node_id: &str,
        pin: &str,
    ) -> Result<DeviceProfile, EngineError> {
        #[cfg(feature = "iroh-transport")]
        {
            self.run_initiator_pairing_iroh(node_id, PairingMode::Pin6, pin.as_bytes())
                .await
        }
        #[cfg(not(feature = "iroh-transport"))]
        {
            let _ = (node_id, pin);
            Err(EngineError::State("iroh transport feature is disabled".into()))
        }
    }

    /// Parses a `unisync://pair/v1/...` QR URI, dials the best endpoint (LAN/Tailscale first,
    /// falling back automatically to Tier 3 `iroh` P2P QUIC), runs the full encrypted SPAKE2
    /// handshake, and joins the Signed Device Circle.
    pub async fn pair_with_qr_uri(
        self: &Arc<Self>,
        uri: &str,
    ) -> Result<DeviceProfile, EngineError> {
        let payload = QrPairingPayload::from_uri(uri)?;
        if now_unix_ms() > payload.expires_at_ms {
            return Err(PairingError::CredentialConsumed.into());
        }
        // Try ranked LAN/VPN endpoints first with a crisp 3s timeout so firewalled NICs fall back quickly.
        let mut last_err = None;
        for ep in &payload.endpoints {
            if let Ok(ip) = ep.ip.parse::<IpAddr>() {
                let addr = SocketAddr::new(ip, ep.port);
                match tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    self.run_initiator_pairing_quic(addr, PairingMode::QrSecret, &payload.pake_secret),
                )
                .await
                {
                    Ok(Ok(peer)) => return Ok(peer),
                    Ok(Err(e)) => last_err = Some(e),
                    Err(_) => {
                        last_err = Some(NetworkError::Quic(format!("direct connect to {addr} timed out")).into());
                    }
                }
            }
        }
        // Fallback to Tier 3 iroh P2P QUIC (traverses NATs, 5G, and OS firewalls with zero port forwarding)
        #[cfg(feature = "iroh-transport")]
        if let Some(node_id) = payload.iroh_node_id.as_deref() {
            match self
                .run_initiator_pairing_iroh(node_id, PairingMode::QrSecret, &payload.pake_secret)
                .await
            {
                Ok(peer) => return Ok(peer),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| EngineError::State("no reachable endpoint in QR code".into())))
    }

    #[cfg(feature = "iroh-transport")]
    async fn run_initiator_pairing_iroh(
        self: &Arc<Self>,
        node_id: &str,
        mode: PairingMode,
        secret: &[u8],
    ) -> Result<DeviceProfile, EngineError> {
        let iroh = self
            .iroh
            .as_ref()
            .ok_or_else(|| EngineError::State("iroh P2P transport is not enabled".into()))?;
        let conn = iroh.connect_for_pairing(node_id).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))?;

        let (mut initiator, intent) =
            PairingInitiator::start(self.identity.clone(), self.local_profile(), mode, secret);

        write_iroh_message(&mut send, &WireMessage::Pairing(PairingMessage::Intent(intent))).await?;

        let offer = match read_iroh_message(&mut recv).await? {
            Some(WireMessage::Pairing(PairingMessage::Offer(o))) => o,
            Some(WireMessage::Pairing(PairingMessage::Cancel(c))) => {
                return Err(PairingError::Spake2(c.reason).into());
            }
            _ => return Err(PairingError::Spake2("unexpected response to Intent".into()).into()),
        };

        let proof = initiator.process_offer(&offer)?;
        write_iroh_message(&mut send, &WireMessage::Pairing(PairingMessage::Proof(proof))).await?;

        let commit = match read_iroh_message(&mut recv).await? {
            Some(WireMessage::Pairing(PairingMessage::Commit(c))) => c,
            Some(WireMessage::Pairing(PairingMessage::Cancel(c))) => {
                return Err(PairingError::Spake2(c.reason).into());
            }
            _ => return Err(PairingError::Spake2("unexpected response to Proof".into()).into()),
        };
        let _ = send.finish();

        let (joined_circle, peer_profile) = initiator.finish_commit(&commit)?;
        let circle_id = joined_circle.circle_id();
        let epoch = joined_circle.current_epoch();
        let member_count = joined_circle.active_members().len();

        self.storage.save_circle_snapshot(joined_circle.snapshot())?;
        *self.circle.write().expect("circle lock") = Some(joined_circle);

        let _ = self.events.send(EngineEvent::CircleUpdated {
            circle_id,
            epoch,
            member_count,
        });
        let _ = self.events.send(EngineEvent::PairingCompleted {
            peer: peer_profile.clone(),
            circle_id,
            epoch,
        });

        let target_node = peer_profile
            .iroh_node_id
            .as_deref()
            .unwrap_or(node_id);
        let _ = self.connect_peer_iroh(peer_profile.device_id, target_node).await;
        Ok(peer_profile)
    }

    async fn run_initiator_pairing_quic(
        self: &Arc<Self>,
        addr: SocketAddr,
        mode: PairingMode,
        secret: &[u8],
    ) -> Result<DeviceProfile, EngineError> {
        let conn = self.quic.connect_for_pairing(addr).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))?;

        let (mut initiator, intent) =
            PairingInitiator::start(self.identity.clone(), self.local_profile(), mode, secret);

        write_wire_message(&mut send, &WireMessage::Pairing(PairingMessage::Intent(intent))).await?;

        let offer = match read_wire_message(&mut recv).await? {
            Some(WireMessage::Pairing(PairingMessage::Offer(o))) => o,
            Some(WireMessage::Pairing(PairingMessage::Cancel(c))) => {
                return Err(PairingError::Spake2(c.reason).into());
            }
            _ => return Err(PairingError::Spake2("unexpected response to Intent".into()).into()),
        };

        let proof = initiator.process_offer(&offer)?;
        write_wire_message(&mut send, &WireMessage::Pairing(PairingMessage::Proof(proof))).await?;

        let commit = match read_wire_message(&mut recv).await? {
            Some(WireMessage::Pairing(PairingMessage::Commit(c))) => c,
            Some(WireMessage::Pairing(PairingMessage::Cancel(c))) => {
                return Err(PairingError::Spake2(c.reason).into());
            }
            _ => return Err(PairingError::Spake2("unexpected response to Proof".into()).into()),
        };
        let _ = send.finish();

        let (joined_circle, peer_profile) = initiator.finish_commit(&commit)?;
        let circle_id = joined_circle.circle_id();
        let epoch = joined_circle.current_epoch();
        let member_count = joined_circle.active_members().len();

        self.storage.save_circle_snapshot(joined_circle.snapshot())?;
        *self.circle.write().expect("circle lock") = Some(joined_circle);

        // Remember the endpoint we just paired over and immediately open a trusted mTLS sync session!
        self.record_peer_endpoint(
            peer_profile.device_id,
            EndpointAddr {
                ip: addr.ip().to_string(),
                port: addr.port(),
                prefix_len: if addr.is_ipv4() { 24 } else { 64 },
                tier: TransportTier::Lan,
                interface_name: None,
                last_seen_ms: now_unix_ms(),
            },
        );

        let _ = self.events.send(EngineEvent::CircleUpdated {
            circle_id,
            epoch,
            member_count,
        });
        let _ = self.events.send(EngineEvent::PairingCompleted {
            peer: peer_profile.clone(),
            circle_id,
            epoch,
        });

        let _ = self.connect_peer_quic(peer_profile.device_id, addr).await;
        Ok(peer_profile)
    }

    // -------------------------------------------------------------------------
    // Local Clipboard Capture & Outbound Broadcast
    // -------------------------------------------------------------------------

    /// Captures a local multi-representation text/URL/HTML/RTF/Color clipboard event,
    /// enforces privacy & loop policies, persists to SQLCipher + FTS5, and syncs live.
    pub async fn capture_local_text(
        self: &Arc<Self>,
        plain_text: String,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let decision = {
            let cfg = self.config.read().expect("cfg lock");
            evaluate_capture_policy(probe, &cfg.privacy)
        };
        if matches!(decision, CaptureDecision::Ignore { .. }) {
            return Ok(None);
        }

        let (mut primary_type, is_code, code_lang, color_info) = classify_text(&plain_text);
        let mut reps = Vec::new();
        let mut total_size = 0u64;

        if let Some(html_str) = html {
            let bytes = html_str.into_bytes();
            total_size += bytes.len() as u64;
            if primary_type == PasteType::Text && !is_code {
                primary_type = PasteType::Html;
            }
            reps.push(PasteRepresentation {
                rep_type: PasteType::Html,
                mime_type: "text/html".into(),
                size_bytes: bytes.len() as u64,
                inline_data: Some(bytes),
                blob_ref: None,
            });
        }
        if let Some(rtf_bytes) = rtf {
            total_size += rtf_bytes.len() as u64;
            if primary_type == PasteType::Text && !is_code {
                primary_type = PasteType::Rtf;
            }
            reps.push(PasteRepresentation {
                rep_type: PasteType::Rtf,
                mime_type: "text/rtf".into(),
                size_bytes: rtf_bytes.len() as u64,
                inline_data: Some(rtf_bytes),
                blob_ref: None,
            });
        }

        let text_bytes = plain_text.into_bytes();
        let content_hash = *blake3::hash(&text_bytes).as_bytes();
        total_size += text_bytes.len() as u64;
        let text_rep_type = match primary_type {
            PasteType::Url => PasteType::Url,
            PasteType::Color => PasteType::Color,
            _ => PasteType::Text,
        };
        reps.push(PasteRepresentation {
            rep_type: text_rep_type,
            mime_type: "text/plain; charset=utf-8".into(),
            size_bytes: text_bytes.len() as u64,
            inline_data: Some(text_bytes),
            blob_ref: None,
        });

        let hlc = self.clock.tick();
        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: self.device_id(),
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type,
            content_hash,
            representations: reps,
            source_app_id: probe.source_app_id.clone(),
            source_app_name: probe.source_app_name.clone(),
            is_code_snippet: is_code,
            code_language: code_lang,
            color_info,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: total_size,
            expires_at_ms: None,
            relay_seen: vec![self.device_id()],
        };

        self.commit_and_broadcast_local(rec, &[], decision).await
    }

    /// Captures a local image, seals it in `BlobStore`, persists metadata, and syncs live.
    pub async fn capture_local_image(
        self: &Arc<Self>,
        raw_bytes: Vec<u8>,
        mime_type: String,
        width: Option<u32>,
        height: Option<u32>,
        thumbnail_bytes: Option<Vec<u8>>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let decision = {
            let cfg = self.config.read().expect("cfg lock");
            evaluate_capture_policy(probe, &cfg.privacy)
        };
        if matches!(decision, CaptureDecision::Ignore { .. }) {
            return Ok(None);
        }

        let blob_hash = self.blob_store.put_bytes(&raw_bytes)?;
        let size = raw_bytes.len() as u64;
        let hlc = self.clock.tick();

        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: self.device_id(),
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Image,
            content_hash: blob_hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Image,
                mime_type,
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash,
                    total_size_bytes: size,
                    file_name: Some(format!("image-{}.png", hlc.physical_ms)),
                    image_width: width,
                    image_height: height,
                    thumbnail_bytes,
                    file_manifest: Vec::new(),
                }),
                size_bytes: size,
            }],
            source_app_id: probe.source_app_id.clone(),
            source_app_name: probe.source_app_name.clone(),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: size,
            expires_at_ms: None,
            relay_seen: vec![self.device_id()],
        };

        self.commit_and_broadcast_local(rec, &[], decision).await
    }

    /// Captures local files (referencing files > 32 MiB in place without duplicating bytes on disk!),
    /// broadcasting only the lightweight metadata + BLAKE3 manifest so remote peers pull bytes lazily on paste.
    pub async fn capture_local_files(
        self: &Arc<Self>,
        paths: Vec<PathBuf>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let decision = {
            let cfg = self.config.read().expect("cfg lock");
            evaluate_capture_policy(probe, &cfg.privacy)
        };
        if matches!(decision, CaptureDecision::Ignore { .. }) || paths.is_empty() {
            return Ok(None);
        }

        let mut manifest = Vec::new();
        let mut local_refs = Vec::new();
        let mut total_size = 0u64;
        let mut primary_hash = [0u8; 32];
        let mut single_name = None;

        for (idx, path) in paths.iter().enumerate() {
            if !path.is_file() {
                continue;
            }
            let file_name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("file-{idx}"));
            let (hash, size, ref_path) = self.blob_store.ingest_local_file(path)?;
            if idx == 0 {
                primary_hash = hash;
                single_name = Some(file_name.clone());
            }
            if let Some(rp) = ref_path {
                local_refs.push((0usize, rp));
            }
            total_size += size;
            manifest.push(FileEntry {
                relative_path: file_name,
                size_bytes: size,
                blake3: hash,
                is_dir: false,
                unix_mode: None,
            });
        }

        if manifest.is_empty() {
            return Ok(None);
        }

        // For multi-file bundles, compute deterministic manifest hash
        let bundle_hash = if manifest.len() == 1 {
            primary_hash
        } else {
            let mut h = blake3::Hasher::new();
            for e in &manifest {
                h.update(e.relative_path.as_bytes());
                h.update(&e.blake3);
            }
            *h.finalize().as_bytes()
        };

        let hlc = self.clock.tick();
        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: self.device_id(),
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::File,
            content_hash: bundle_hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::File,
                mime_type: "application/octet-stream".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: bundle_hash,
                    total_size_bytes: total_size,
                    file_name: if manifest.len() == 1 {
                        single_name
                    } else {
                        Some(format!("{} files", manifest.len()))
                    },
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: manifest,
                }),
                size_bytes: total_size,
            }],
            source_app_id: probe.source_app_id.clone(),
            source_app_name: probe.source_app_name.clone(),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: total_size,
            expires_at_ms: None,
            relay_seen: vec![self.device_id()],
        };

        self.commit_and_broadcast_local(rec, &local_refs, decision).await
    }

    async fn commit_and_broadcast_local(
        self: &Arc<Self>,
        rec: PasteRecord,
        local_refs: &[(usize, PathBuf)],
        decision: CaptureDecision,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let outcome = self.storage.insert_or_merge_paste(&rec, local_refs, true)?;
        let saved = match outcome {
            InsertOutcome::Inserted(r) | InsertOutcome::PromotedExisting(r) => r,
            InsertOutcome::SuppressedDuplicateImage | InsertOutcome::IgnoredOlderThanExisting => {
                return Ok(None);
            }
        };

        let _ = self.events.send(EngineEvent::LocalPasteCaptured(saved.clone()));

        match decision {
            CaptureDecision::CaptureLocalOnly => {}
            CaptureDecision::CaptureAll => {
                self.broadcast_wire_message(&WireMessage::PushPaste(saved.clone()), false)
                    .await;
            }
            CaptureDecision::CaptureSkippingApplePeers => {
                self.broadcast_wire_message(&WireMessage::PushPaste(saved.clone()), true)
                    .await;
            }
            CaptureDecision::Ignore { .. } => {}
        }

        Ok(Some(saved))
    }

    // -------------------------------------------------------------------------
    // Cross-Device Mutations (Delete, Pin, Tag, Edit, OCR)
    // -------------------------------------------------------------------------

    pub async fn delete_item(
        self: &Arc<Self>,
        item_id: Uuid,
        local_only: bool,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::Delete {
            item_id,
            hlc: self.clock.tick(),
        };
        let changed = self.storage.apply_mutation(&mutation, local_only)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation.clone()));
            if !local_only {
                self.broadcast_wire_message(&WireMessage::StateMutation(mutation), false)
                    .await;
            }
        }
        Ok(changed)
    }

    pub async fn set_pinned(self: &Arc<Self>, item_id: Uuid, pinned: bool) -> Result<bool, EngineError> {
        let mutation = PasteMutation::SetPinned {
            item_id,
            pinned,
            hlc: self.clock.tick(),
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation.clone()));
            self.broadcast_wire_message(&WireMessage::StateMutation(mutation), false)
                .await;
        }
        Ok(changed)
    }

    pub async fn set_tags(
        self: &Arc<Self>,
        item_id: Uuid,
        tags: Vec<String>,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::SetTags {
            item_id,
            tags,
            hlc: self.clock.tick(),
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation.clone()));
            self.broadcast_wire_message(&WireMessage::StateMutation(mutation), false)
                .await;
        }
        Ok(changed)
    }

    pub async fn edit_text(
        self: &Arc<Self>,
        item_id: Uuid,
        new_text: String,
        new_html: Option<String>,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::EditText {
            item_id,
            new_text,
            new_html,
            hlc: self.clock.tick(),
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation.clone()));
            self.broadcast_wire_message(&WireMessage::StateMutation(mutation), false)
                .await;
        }
        Ok(changed)
    }

    pub async fn set_ocr_text(
        self: &Arc<Self>,
        item_id: Uuid,
        ocr_text: String,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::SetOcrText {
            item_id,
            ocr_text,
            hlc: self.clock.tick(),
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation.clone()));
            self.broadcast_wire_message(&WireMessage::StateMutation(mutation), false)
                .await;
        }
        Ok(changed)
    }

    /// Revokes a device from the Signed Device Circle, rotates the epoch secret key,
    /// drops its live connection immediately, and notifies all remaining circle members.
    pub async fn revoke_device(
        self: &Arc<Self>,
        target: DeviceId,
        reason: impl Into<String>,
    ) -> Result<(), EngineError> {
        let (signed_epoch, new_secret, circle_id, member_count) = {
            let mut guard = self.circle.write().expect("circle lock");
            let circle = guard
                .as_mut()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            let (ep, secret) = circle.revoke_member(&self.identity, target, reason)?;
            self.storage.save_circle_snapshot(circle.snapshot())?;
            (ep, secret, circle.circle_id(), circle.active_members().len())
        };

        // Notify the revoked peer of the signed revocation epoch (WITHOUT the new epoch secret!)
        // so it cleanly resets its UI to solo mode, then immediately sever its connection.
        if let Some(link) = self.peer_links.write().await.remove(&target) {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                self.send_via_link(&link, &WireMessage::CircleUpdate(signed_epoch.clone())),
            )
            .await;
            if let Some(q) = link.quic {
                q.close(1u32.into(), b"revoked");
            }
            #[cfg(feature = "iroh-transport")]
            if let Some(i) = link.iroh {
                i.close(1u32.into(), b"revoked");
            }
        }

        let epoch_num = signed_epoch.body.epoch;
        self.broadcast_wire_message(&WireMessage::CircleUpdate(signed_epoch), false)
            .await;
        self.broadcast_wire_message(
            &WireMessage::CircleKeyRotation {
                circle_id,
                epoch: epoch_num,
                circle_secret_epoch_key: new_secret,
            },
            false,
        )
        .await;

        let _ = self.events.send(EngineEvent::CircleUpdated {
            circle_id,
            epoch: epoch_num,
            member_count,
        });
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Lazy On-Demand Remote File Pull (1 MiB chunks + BLAKE3 verification)
    // -------------------------------------------------------------------------

    /// Fetches a remote blob lazily in 1 MiB chunks from the fastest connected peer,
    /// verifies its BLAKE3 digest, caches it encrypted locally, and returns the verified bytes.
    pub async fn pull_remote_blob(
        self: &Arc<Self>,
        item_id: Uuid,
        blob_hash: [u8; 32],
        expected_size: u64,
        preferred_peer: Option<DeviceId>,
    ) -> Result<Vec<u8>, EngineError> {
        // Fast path: already cached or referenced locally
        if self.blob_store.has_blob(&blob_hash) {
            return Ok(self.blob_store.get_bytes(&blob_hash)?);
        }
        if let Some(ref_path) = self.storage.find_local_ref_path(&blob_hash)? {
            if ref_path.exists() {
                let bytes = std::fs::read(&ref_path)?;
                let actual = *blake3::hash(&bytes).as_bytes();
                if actual == blob_hash {
                    return Ok(bytes);
                }
            }
        }

        // Choose candidate peers ordered by preference & transport tier (LAN -> MeshVPN -> iroh)
        let mut candidates: Vec<ActivePeerLink> = {
            let links = self.peer_links.read().await;
            links.values().cloned().collect()
        };
        candidates.sort_by_key(|l| {
            let not_pref = Some(l.device_id) != preferred_peer;
            (not_pref, l.tier)
        });

        let mut last_err = None;
        for link in candidates {
            match self
                .pull_blob_from_link(&link, item_id, blob_hash, expected_size)
                .await
            {
                Ok(bytes) => {
                    // Cache encrypted locally if under ref_threshold
                    if (bytes.len() as u64) <= self.blob_store.ref_threshold() {
                        let _ = self.blob_store.put_bytes(&bytes);
                    }
                    return Ok(bytes);
                }
                Err(e) => last_err = Some(e),
            }
        }

        Err(last_err.unwrap_or_else(|| BlobError::NotFound(hex::encode(blob_hash)).into()))
    }

    async fn pull_blob_from_link(
        &self,
        link: &ActivePeerLink,
        item_id: Uuid,
        blob_hash: [u8; 32],
        expected_size: u64,
    ) -> Result<Vec<u8>, EngineError> {
        let mut assembler = ChunkAssembler::new(blob_hash, expected_size);
        let mut offset = 0u64;

        if let Some(conn) = &link.quic {
            loop {
                let (mut send, mut recv) = conn
                    .open_bi()
                    .await
                    .map_err(|e| NetworkError::Quic(e.to_string()))?;
                write_wire_message(
                    &mut send,
                    &WireMessage::PullBlobRequest {
                        item_id,
                        blob_hash,
                        relative_path: None,
                        offset,
                        length: FILE_CHUNK_SIZE as u32,
                    },
                )
                .await?;
                let _ = send.finish();

                match read_wire_message(&mut recv).await? {
                    Some(WireMessage::PullBlobChunk {
                        offset: chunk_off,
                        data,
                        eof,
                        ..
                    }) => {
                        assembler.push_chunk(chunk_off, &data)?;
                        offset += data.len() as u64;
                        if eof {
                            break;
                        }
                    }
                    Some(WireMessage::BlobNotFound { .. }) => {
                        return Err(BlobError::NotFound(hex::encode(blob_hash)).into());
                    }
                    _ => {
                        return Err(NetworkError::Quic("unexpected blob pull response".into()).into());
                    }
                }
            }
            return Ok(assembler.finalize_and_verify()?);
        }

        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &link.iroh {
            loop {
                let (mut send, mut recv) = conn
                    .open_bi()
                    .await
                    .map_err(|e| NetworkError::Quic(e.to_string()))?;
                write_iroh_message(
                    &mut send,
                    &WireMessage::PullBlobRequest {
                        item_id,
                        blob_hash,
                        relative_path: None,
                        offset,
                        length: FILE_CHUNK_SIZE as u32,
                    },
                )
                .await?;
                let _ = send.finish();

                match read_iroh_message(&mut recv).await? {
                    Some(WireMessage::PullBlobChunk {
                        offset: chunk_off,
                        data,
                        eof,
                        ..
                    }) => {
                        assembler.push_chunk(chunk_off, &data)?;
                        offset += data.len() as u64;
                        if eof {
                            break;
                        }
                    }
                    Some(WireMessage::BlobNotFound { .. }) => {
                        return Err(BlobError::NotFound(hex::encode(blob_hash)).into());
                    }
                    _ => {
                        return Err(NetworkError::Quic("unexpected iroh blob response".into()).into());
                    }
                }
            }
            return Ok(assembler.finalize_and_verify()?);
        }

        Err(BlobError::NotFound(hex::encode(blob_hash)).into())
    }

    // -------------------------------------------------------------------------
    // Search, GC, Encrypted Export/Import Backups
    // -------------------------------------------------------------------------

    pub fn search(&self, filter: &SearchFilter) -> Result<Vec<PasteRecord>, EngineError> {
        Ok(self.storage.search_items(filter)?)
    }

    pub fn run_gc(&self) -> Result<usize, EngineError> {
        let (ttl, max_bytes) = {
            let cfg = self.config.read().expect("cfg lock");
            (cfg.media_ttl_ms, cfg.max_storage_bytes)
        };
        let orphaned = self.storage.run_gc(now_unix_ms(), ttl, max_bytes)?;
        let count = orphaned.len();
        for hash in orphaned {
            let _ = self.blob_store.delete_blob(&hash);
        }
        Ok(count)
    }

    pub fn export_backup(&self, passphrase: &str) -> Result<Vec<u8>, EngineError> {
        let items = self.storage.all_visible_items()?;
        let mut blobs = Vec::new();
        for item in &items {
            for rep in &item.representations {
                if let Some(bref) = &rep.blob_ref {
                    if self.blob_store.has_blob(&bref.blob_hash) {
                        if let Ok(bytes) = self.blob_store.get_bytes(&bref.blob_hash) {
                            blobs.push(BackupBlob {
                                blake3: bref.blob_hash,
                                bytes,
                            });
                        }
                    }
                }
            }
        }
        let archive = BackupArchive {
            schema_version: 1,
            exported_at_ms: now_unix_ms(),
            items,
            blobs,
        };
        Ok(export_encrypted_backup(&archive, passphrase)?)
    }

    pub fn import_backup(&self, sealed: &[u8], passphrase: &str) -> Result<usize, EngineError> {
        let archive = import_encrypted_backup(sealed, passphrase)?;
        for blob in &archive.blobs {
            self.blob_store.put_bytes(&blob.bytes)?;
        }
        let mut imported = 0;
        for item in &archive.items {
            if matches!(
                self.storage.insert_or_merge_paste(item, &[], false)?,
                InsertOutcome::Inserted(_) | InsertOutcome::PromotedExisting(_)
            ) {
                imported += 1;
            }
        }
        Ok(imported)
    }

    // -------------------------------------------------------------------------
    // Direct Peer Connection & Stream Handlers
    // -------------------------------------------------------------------------

    /// Explicitly connects to a trusted circle peer over direct QUIC TLS 1.3 mTLS (LAN or Tailscale)
    /// and immediately triggers causal catch-up (`SyncSummary`).
    pub async fn connect_peer_quic(
        self: &Arc<Self>,
        peer_id: DeviceId,
        addr: SocketAddr,
    ) -> Result<(), EngineError> {
        let (peer_pub, peer_name) = {
            let guard = self.circle.read().expect("circle lock");
            let circle = guard
                .as_ref()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            let member = circle
                .find_member(&peer_id)
                .ok_or(NetworkError::UntrustedPeer(peer_id))?;
            (member.ed25519_pub, member.device_name.clone())
        };

        let conn = self.quic.connect_trusted_peer(addr, peer_pub).await?;
        let tier = match addr.ip() {
            IpAddr::V4(v4) if v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64 => {
                TransportTier::MeshVpn
            }
            _ => TransportTier::Lan,
        };

        self.register_quic_peer_link(peer_id, peer_name, tier, conn.clone())
            .await;

        // Send Hello + SyncSummary for immediate causal catch-up
        let (circle_id, circle_epoch) = self.circle_id_and_epoch()?;
        let _ = self
            .send_quic_message(
                &conn,
                &WireMessage::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    device: self.local_profile(),
                    circle_id,
                    circle_epoch,
                },
            )
            .await;
        let cursors = self.storage.get_sync_cursors()?;
        let _ = self
            .send_quic_message(
                &conn,
                &WireMessage::SyncSummary {
                    cursors,
                    circle_epoch,
                },
            )
            .await;

        Ok(())
    }

    async fn register_quic_peer_link(
        self: &Arc<Self>,
        peer_id: DeviceId,
        peer_name: String,
        tier: TransportTier,
        conn: quinn::Connection,
    ) {
        self.peer_links.write().await.insert(
            peer_id,
            ActivePeerLink {
                device_id: peer_id,
                tier,
                quic: Some(conn.clone()),
                #[cfg(feature = "iroh-transport")]
                iroh: None,
            },
        );
        let _ = self.events.send(EngineEvent::PeerConnected {
            device_id: peer_id,
            device_name: peer_name,
            tier,
        });

        let eng = self.clone();
        tokio::spawn(async move {
            loop {
                match conn.accept_bi().await {
                    Ok((mut send, mut recv)) => {
                        let eng2 = eng.clone();
                        tokio::spawn(async move {
                            if let Ok(Some(msg)) = read_wire_message(&mut recv).await {
                                if let Some(reply) = eng2.handle_trusted_message(peer_id, msg).await {
                                    let _ = write_wire_message(&mut send, &reply).await;
                                }
                                let _ = send.finish();
                            }
                        });
                    }
                    Err(_) => break,
                }
            }
            eng.peer_links.write().await.remove(&peer_id);
            let _ = eng.events.send(EngineEvent::PeerDisconnected { device_id: peer_id });
        });
    }

    async fn handle_incoming_quic_connection(self: &Arc<Self>, conn: quinn::Connection) {
        let alpn = conn
            .handshake_data()
            .and_then(|d| d.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
            .and_then(|h| h.protocol);

        if alpn.as_deref() == Some(UNISYNC_PAIR_ALPN) {
            self.handle_incoming_pairing_quic(conn).await;
            return;
        }

        if alpn.as_deref() != Some(UNISYNC_ALPN) {
            conn.close(2u32.into(), b"unknown alpn");
            return;
        }

        // Verify peer Ed25519 key against active Signed Device Circle
        let Some((peer_pub, peer_id)) = QuicTransport::peer_identity_from_connection(&conn) else {
            conn.close(3u32.into(), b"missing peer cert");
            return;
        };
        let peer_name = {
            let guard = self.circle.read().expect("circle lock");
            match guard.as_ref().and_then(|c| c.find_member_by_ed25519(&peer_pub)) {
                Some(m) => m.device_name.clone(),
                None => {
                    conn.close(4u32.into(), b"untrusted peer");
                    return;
                }
            }
        };

        let remote = conn.remote_address();
        let tier = match remote.ip() {
            IpAddr::V4(v4) if v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64 => {
                TransportTier::MeshVpn
            }
            _ => TransportTier::Lan,
        };
        self.register_quic_peer_link(peer_id, peer_name, tier, conn)
            .await;
    }

    async fn handle_incoming_pairing_quic(self: &Arc<Self>, conn: quinn::Connection) {
        let Ok((mut send, mut recv)) = conn.accept_bi().await else {
            return;
        };
        let Ok(Some(WireMessage::Pairing(PairingMessage::Intent(intent)))) =
            read_wire_message(&mut recv).await
        else {
            return;
        };

        let pending = {
            let guard = self.pending_pairing.lock().expect("pairing lock");
            guard.as_ref().map(|p| (p.mode, p.secret_bytes.clone(), p.expires_at_ms))
        };
        let Some((expected_mode, secret_bytes, expires_at_ms)) = pending else {
            let _ = write_wire_message(
                &mut send,
                &WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
                    session_id: intent.session_id,
                    reason: "pairing not active on acceptor".into(),
                })),
            )
            .await;
            return;
        };
        if now_unix_ms() > expires_at_ms {
            let _ = write_wire_message(
                &mut send,
                &WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
                    session_id: intent.session_id,
                    reason: "pairing code expired".into(),
                })),
            )
            .await;
            return;
        }

        let accept_res = {
            let mut guard = self.pairing_guard.lock().expect("guard lock");
            PairingAcceptor::accept_intent(
                self.identity.clone(),
                self.local_profile(),
                expected_mode,
                &secret_bytes,
                &mut guard,
                &intent,
            )
        };
        let (acceptor, offer) = match accept_res {
            Ok(pair) => pair,
            Err(e) => {
                let _ = write_wire_message(
                    &mut send,
                    &WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
                        session_id: intent.session_id,
                        reason: e.to_string(),
                    })),
                )
                .await;
                return;
            }
        };

        if write_wire_message(&mut send, &WireMessage::Pairing(PairingMessage::Offer(offer)))
            .await
            .is_err()
        {
            return;
        }

        let Ok(Some(WireMessage::Pairing(PairingMessage::Proof(proof)))) =
            read_wire_message(&mut recv).await
        else {
            return;
        };

        let commit_res = {
            let mut circle_guard = self.circle.write().expect("circle lock");
            let mut pguard = self.pairing_guard.lock().expect("guard lock");
            match circle_guard.as_mut() {
                Some(circle) => {
                    let res = acceptor.verify_and_commit(&proof, circle, &mut pguard);
                    if res.is_ok() {
                        let _ = self.storage.save_circle_snapshot(circle.snapshot());
                    }
                    res.map(|(c, p)| {
                        (
                            c,
                            p,
                            circle.snapshot().latest_epoch.clone(),
                            circle.circle_id(),
                            circle.current_epoch(),
                            circle.active_members().len(),
                        )
                    })
                }
                None => Err(PairingError::Spake2("missing local circle".into())),
            }
        };

        match commit_res {
            Ok((commit, joined_profile, new_epoch, circle_id, epoch_num, member_count)) => {
                *self.pending_pairing.lock().expect("pairing lock") = None;
                let _ = write_wire_message(
                    &mut send,
                    &WireMessage::Pairing(PairingMessage::Commit(commit)),
                )
                .await;
                let _ = send.finish();
                // Wait briefly for the initiator to drain `Commit` before dropping this stream/connection
                let _ = tokio::time::timeout(std::time::Duration::from_secs(3), send.stopped()).await;

                // Propagate the newly signed epoch to all OTHER already-connected circle devices!
                self.broadcast_wire_message(&WireMessage::CircleUpdate(new_epoch), false)
                    .await;

                let _ = self.events.send(EngineEvent::CircleUpdated {
                    circle_id,
                    epoch: epoch_num,
                    member_count,
                });
                let _ = self.events.send(EngineEvent::PairingCompleted {
                    peer: joined_profile,
                    circle_id,
                    epoch: epoch_num,
                });
            }
            Err(e) => {
                let _ = write_wire_message(
                    &mut send,
                    &WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
                        session_id: intent.session_id,
                        reason: e.to_string(),
                    })),
                )
                .await;
            }
        }
    }

    #[cfg(feature = "iroh-transport")]
    /// Connects to a trusted circle peer over Tier 3 `iroh` P2P QUIC and triggers bidirectional causal catch-up.
    pub async fn connect_peer_iroh(
        self: &Arc<Self>,
        peer_id: DeviceId,
        node_id: &str,
    ) -> Result<(), EngineError> {
        let iroh = self
            .iroh
            .as_ref()
            .ok_or_else(|| EngineError::State("iroh P2P transport is not enabled".into()))?;
        let (peer_pub, peer_name) = {
            let guard = self.circle.read().expect("circle lock");
            let circle = guard
                .as_ref()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            let member = circle
                .find_member(&peer_id)
                .ok_or(NetworkError::UntrustedPeer(peer_id))?;
            (member.ed25519_pub, member.device_name.clone())
        };

        let conn = iroh.connect_trusted_peer(node_id).await?;
        if *conn.remote_id().as_bytes() != peer_pub {
            conn.close(4u32.into(), b"peer key mismatch");
            return Err(NetworkError::UntrustedPeer(peer_id).into());
        }

        self.register_iroh_peer_link(peer_id, peer_name, conn.clone())
            .await;

        let (circle_id, circle_epoch) = self.circle_id_and_epoch()?;
        let _ = self
            .send_iroh_message(
                &conn,
                &WireMessage::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    device: self.local_profile(),
                    circle_id,
                    circle_epoch,
                },
            )
            .await;
        let cursors = self.storage.get_sync_cursors()?;
        let _ = self
            .send_iroh_message(
                &conn,
                &WireMessage::SyncSummary {
                    cursors,
                    circle_epoch,
                },
            )
            .await;
        Ok(())
    }

    #[cfg(feature = "iroh-transport")]
    async fn register_iroh_peer_link(
        self: &Arc<Self>,
        peer_id: DeviceId,
        peer_name: String,
        conn: iroh::endpoint::Connection,
    ) {
        self.peer_links.write().await.insert(
            peer_id,
            ActivePeerLink {
                device_id: peer_id,
                tier: TransportTier::P2pIroh,
                quic: None,
                iroh: Some(conn.clone()),
            },
        );
        let _ = self.events.send(EngineEvent::PeerConnected {
            device_id: peer_id,
            device_name: peer_name,
            tier: TransportTier::P2pIroh,
        });

        let eng = self.clone();
        tokio::spawn(async move {
            loop {
                match conn.accept_bi().await {
                    Ok((mut send, mut recv)) => {
                        let eng2 = eng.clone();
                        tokio::spawn(async move {
                            if let Ok(Some(msg)) = read_iroh_message(&mut recv).await {
                                if let Some(reply) = eng2.handle_trusted_message(peer_id, msg).await {
                                    let _ = write_iroh_message(&mut send, &reply).await;
                                }
                                let _ = send.finish();
                                let _ = tokio::time::timeout(
                                    std::time::Duration::from_secs(2),
                                    send.stopped(),
                                )
                                .await;
                            }
                        });
                    }
                    Err(_) => break,
                }
            }
            eng.peer_links.write().await.remove(&peer_id);
            let _ = eng.events.send(EngineEvent::PeerDisconnected { device_id: peer_id });
        });
    }

    #[cfg(feature = "iroh-transport")]
    async fn handle_incoming_iroh_connection(self: &Arc<Self>, conn: iroh::endpoint::Connection) {
        let alpn = conn.alpn();
        if alpn == UNISYNC_PAIR_ALPN {
            self.handle_incoming_pairing_iroh(conn).await;
            return;
        }
        if alpn != UNISYNC_ALPN {
            conn.close(2u32.into(), b"unknown alpn");
            return;
        }

        let remote_pub = *conn.remote_id().as_bytes();
        let peer_id = DeviceId::from_ed25519_pub(&remote_pub);

        let peer_name = {
            let guard = self.circle.read().expect("circle lock");
            match guard.as_ref().and_then(|c| c.find_member_by_ed25519(&remote_pub)) {
                Some(m) => m.device_name.clone(),
                None => {
                    conn.close(4u32.into(), b"untrusted iroh peer");
                    return;
                }
            }
        };

        self.register_iroh_peer_link(peer_id, peer_name, conn).await;
    }

    #[cfg(feature = "iroh-transport")]
    async fn handle_incoming_pairing_iroh(self: &Arc<Self>, conn: iroh::endpoint::Connection) {
        let Ok((mut send, mut recv)) = conn.accept_bi().await else {
            return;
        };
        let Ok(Some(WireMessage::Pairing(PairingMessage::Intent(intent)))) =
            read_iroh_message(&mut recv).await
        else {
            return;
        };

        let pending = {
            let guard = self.pending_pairing.lock().expect("pairing lock");
            guard.as_ref().map(|p| (p.mode, p.secret_bytes.clone(), p.expires_at_ms))
        };
        let Some((expected_mode, secret_bytes, expires_at_ms)) = pending else {
            let _ = write_iroh_message(
                &mut send,
                &WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
                    session_id: intent.session_id,
                    reason: "pairing not active on acceptor".into(),
                })),
            )
            .await;
            let _ = send.finish();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), send.stopped()).await;
            return;
        };
        if now_unix_ms() > expires_at_ms {
            let _ = write_iroh_message(
                &mut send,
                &WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
                    session_id: intent.session_id,
                    reason: "pairing code expired".into(),
                })),
            )
            .await;
            let _ = send.finish();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), send.stopped()).await;
            return;
        }

        let accept_res = {
            let mut guard = self.pairing_guard.lock().expect("guard lock");
            PairingAcceptor::accept_intent(
                self.identity.clone(),
                self.local_profile(),
                expected_mode,
                &secret_bytes,
                &mut guard,
                &intent,
            )
        };
        let (acceptor, offer) = match accept_res {
            Ok(pair) => pair,
            Err(e) => {
                let _ = write_iroh_message(
                    &mut send,
                    &WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
                        session_id: intent.session_id,
                        reason: e.to_string(),
                    })),
                )
                .await;
                let _ = send.finish();
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), send.stopped()).await;
                return;
            }
        };

        if write_iroh_message(&mut send, &WireMessage::Pairing(PairingMessage::Offer(offer)))
            .await
            .is_err()
        {
            return;
        }

        let Ok(Some(WireMessage::Pairing(PairingMessage::Proof(proof)))) =
            read_iroh_message(&mut recv).await
        else {
            return;
        };

        let commit_res = {
            let mut circle_guard = self.circle.write().expect("circle lock");
            let mut pguard = self.pairing_guard.lock().expect("guard lock");
            match circle_guard.as_mut() {
                Some(circle) => {
                    let res = acceptor.verify_and_commit(&proof, circle, &mut pguard);
                    if res.is_ok() {
                        let _ = self.storage.save_circle_snapshot(circle.snapshot());
                    }
                    res.map(|(c, p)| {
                        (
                            c,
                            p,
                            circle.snapshot().latest_epoch.clone(),
                            circle.circle_id(),
                            circle.current_epoch(),
                            circle.active_members().len(),
                        )
                    })
                }
                None => Err(PairingError::Spake2("missing local circle".into())),
            }
        };

        match commit_res {
            Ok((commit, joined_profile, new_epoch, circle_id, epoch_num, member_count)) => {
                *self.pending_pairing.lock().expect("pairing lock") = None;
                let _ = write_iroh_message(
                    &mut send,
                    &WireMessage::Pairing(PairingMessage::Commit(commit)),
                )
                .await;
                let _ = send.finish();
                let _ = tokio::time::timeout(std::time::Duration::from_secs(3), send.stopped()).await;

                self.broadcast_wire_message(&WireMessage::CircleUpdate(new_epoch), false)
                    .await;

                let _ = self.events.send(EngineEvent::CircleUpdated {
                    circle_id,
                    epoch: epoch_num,
                    member_count,
                });
                let _ = self.events.send(EngineEvent::PairingCompleted {
                    peer: joined_profile,
                    circle_id,
                    epoch: epoch_num,
                });
            }
            Err(e) => {
                let _ = write_iroh_message(
                    &mut send,
                    &WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
                        session_id: intent.session_id,
                        reason: e.to_string(),
                    })),
                )
                .await;
                let _ = send.finish();
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), send.stopped()).await;
            }
        }
    }

    async fn handle_trusted_message(
        self: &Arc<Self>,
        from_peer: DeviceId,
        msg: WireMessage,
    ) -> Option<WireMessage> {
        match msg {
            WireMessage::Hello { .. } => {
                // Send back our SyncSummary so catch-up is 100% bidirectional on connect!
                if let (Ok((_, circle_epoch)), Ok(cursors)) =
                    (self.circle_id_and_epoch(), self.storage.get_sync_cursors())
                {
                    let eng = self.clone();
                    tokio::spawn(async move {
                        eng.send_to_peer(
                            from_peer,
                            &WireMessage::SyncSummary {
                                cursors,
                                circle_epoch,
                            },
                        )
                        .await;
                    });
                }
                None
            }
            WireMessage::Heartbeat { .. } => None,
            WireMessage::PushPaste(mut rec) => {
                self.clock.observe(rec.updated_hlc);
                match self.storage.insert_or_merge_paste(&rec, &[], false) {
                    Ok(InsertOutcome::Inserted(saved)) | Ok(InsertOutcome::PromotedExisting(saved)) => {
                        let _ = self.events.send(EngineEvent::RemotePasteReceived(saved.clone()));

                        // Cross-subnet relay hop (guarded by `relay_seen` so no frame ever loops)
                        if !rec.relay_seen.contains(&self.device_id()) {
                            rec.relay_seen.push(self.device_id());
                            let eng = self.clone();
                            let relay_rec = rec;
                            tokio::spawn(async move {
                                eng.relay_paste_to_unseen_peers(&relay_rec, from_peer).await;
                            });
                        }
                    }
                    Ok(_) => {}
                    Err(e) => warn!("rejected incoming paste from {from_peer}: {e}"),
                }
                None
            }
            WireMessage::StateMutation(mutation) => {
                self.clock.observe(mutation.hlc());
                if let Ok(true) = self.storage.apply_mutation(&mutation, false) {
                    let _ = self.events.send(EngineEvent::ItemMutated(mutation));
                }
                None
            }
            WireMessage::CircleUpdate(epoch) => {
                let mut self_was_revoked = false;
                let updated = {
                    let mut guard = self.circle.write().expect("circle lock");
                    if let Some(circle) = guard.as_mut() {
                        if circle.apply_remote_epoch(epoch).is_ok() {
                            if !circle.is_active_member(&self.device_id()) {
                                self_was_revoked = true;
                                let prof = self.local_profile();
                                if let Ok(fresh) = CircleManager::create(&self.identity, prof) {
                                    let _ = self.storage.save_circle_snapshot(fresh.snapshot());
                                    let info = (
                                        fresh.circle_id(),
                                        fresh.current_epoch(),
                                        fresh.active_members().len(),
                                    );
                                    *guard = Some(fresh);
                                    Some(info)
                                } else {
                                    None
                                }
                            } else {
                                let _ = self.storage.save_circle_snapshot(circle.snapshot());
                                Some((
                                    circle.circle_id(),
                                    circle.current_epoch(),
                                    circle.active_members().len(),
                                ))
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if self_was_revoked {
                    let drained: Vec<ActivePeerLink> = self
                        .peer_links
                        .write()
                        .await
                        .drain()
                        .map(|(_, l)| l)
                        .collect();
                    for link in drained {
                        if let Some(q) = link.quic {
                            q.close(1u32.into(), b"revoked");
                        }
                        #[cfg(feature = "iroh-transport")]
                        if let Some(i) = link.iroh {
                            i.close(1u32.into(), b"revoked");
                        }
                        let _ = self.events.send(EngineEvent::PeerDisconnected {
                            device_id: link.device_id,
                        });
                    }
                }
                if let Some((circle_id, epoch, member_count)) = updated {
                    let _ = self.events.send(EngineEvent::CircleUpdated {
                        circle_id,
                        epoch,
                        member_count,
                    });
                }
                None
            }
            WireMessage::CircleKeyRotation {
                circle_id,
                epoch,
                circle_secret_epoch_key,
            } => {
                let mut guard = self.circle.write().expect("circle lock");
                if let Some(circle) = guard.as_mut() {
                    if circle.circle_id() == circle_id {
                        if circle
                            .apply_rotated_secret(epoch, circle_secret_epoch_key)
                            .is_ok()
                        {
                            let _ = self.storage.save_circle_snapshot(circle.snapshot());
                        }
                    }
                }
                None
            }
            WireMessage::SyncSummary { cursors, .. } => {
                // Push all missing items (including tombstones) asynchronously to `from_peer`
                if let Ok(missing) = self.storage.items_newer_than(&cursors, 500) {
                    let eng = self.clone();
                    tokio::spawn(async move {
                        for item in missing {
                            eng.send_to_peer(from_peer, &WireMessage::PushPaste(item)).await;
                        }
                    });
                }
                None
            }
            WireMessage::PullBlobRequest {
                item_id,
                blob_hash,
                offset,
                length,
                ..
            } => {
                let ref_path = self.storage.find_local_ref_path(&blob_hash).ok().flatten();
                match self
                    .blob_store
                    .read_chunk(&blob_hash, ref_path.as_deref(), offset, length)
                {
                    Ok((data, total_size, eof)) => Some(WireMessage::PullBlobChunk {
                        item_id,
                        blob_hash,
                        offset,
                        total_size,
                        data,
                        eof,
                    }),
                    Err(_) => Some(WireMessage::BlobNotFound { item_id, blob_hash }),
                }
            }
            _ => None,
        }
    }

    async fn handle_discovered_peer(self: &Arc<Self>, peer: DiscoveredPeer) {
        let _ = self.events.send(EngineEvent::PeerDiscovered(peer.clone()));
        for ep in &peer.endpoints {
            self.record_peer_endpoint(peer.device_id, ep.clone());
        }

        // Automatically establish mTLS QUIC connection to trusted circle peers on discovery
        let is_member = self
            .circle
            .read()
            .expect("circle lock")
            .as_ref()
            .map(|c| c.is_active_member(&peer.device_id))
            .unwrap_or(false);
        if !is_member {
            return;
        }
        if self.peer_links.read().await.contains_key(&peer.device_id) {
            return;
        }
        let mut connected = false;
        for ep in &peer.endpoints {
            if let Ok(ip) = ep.ip.parse::<IpAddr>() {
                let addr = SocketAddr::new(ip, ep.port);
                if let Ok(Ok(())) = tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    self.connect_peer_quic(peer.device_id, addr),
                )
                .await
                {
                    connected = true;
                    break;
                }
            }
        }
        #[cfg(feature = "iroh-transport")]
        if !connected {
            if let Some(node_id) = peer.iroh_node_id.as_deref() {
                let _ = self.connect_peer_iroh(peer.device_id, node_id).await;
            }
        }
        let _ = connected;
    }

    fn record_peer_endpoint(&self, peer_id: DeviceId, ep: EndpointAddr) {
        let mut map = self.peer_endpoints.write().expect("endpoints lock");
        let list = map.entry(peer_id).or_default();
        list.retain(|e| !(e.ip == ep.ip && e.port == ep.port));
        list.insert(0, ep);
        list.truncate(8); // LRU-8
    }

    async fn broadcast_wire_message(&self, msg: &WireMessage, skip_apple_peers: bool) {
        let apple_ids: Vec<DeviceId> = if skip_apple_peers {
            self.active_members()
                .into_iter()
                .filter(|m| m.platform.is_apple())
                .map(|m| m.device_id)
                .collect()
        } else {
            Vec::new()
        };

        let links: Vec<ActivePeerLink> = self.peer_links.read().await.values().cloned().collect();
        let mut delivered = 0usize;
        for link in links {
            if apple_ids.contains(&link.device_id) {
                continue;
            }
            if self.send_via_link(&link, msg).await.is_ok() {
                delivered += 1;
            }
        }

        // If no peers were directly reachable and a Tier 4 offline relay is configured, upload encrypted envelope
        if delivered == 0 {
            if let Some(relay) = self.relay.read().expect("relay lock").clone() {
                if let Some(snap) = self.circle_snapshot() {
                    let cid = snap.latest_epoch.body.circle_id;
                    let ep = snap.latest_epoch.body.epoch;
                    let key = snap.circle_secret_epoch_key;
                    let msg_clone = msg.clone();
                    tokio::spawn(async move {
                        let _ = relay
                            .upload_message(cid, ep, &key, &msg_clone, 86_400)
                            .await;
                    });
                }
            }
        }
    }

    async fn relay_paste_to_unseen_peers(&self, rec: &PasteRecord, from_peer: DeviceId) {
        let links: Vec<ActivePeerLink> = self.peer_links.read().await.values().cloned().collect();
        let msg = WireMessage::PushPaste(rec.clone());
        for link in links {
            if link.device_id == from_peer || rec.relay_seen.contains(&link.device_id) {
                continue;
            }
            let _ = self.send_via_link(&link, &msg).await;
        }
    }

    async fn send_to_peer(&self, peer_id: DeviceId, msg: &WireMessage) {
        let link = self.peer_links.read().await.get(&peer_id).cloned();
        if let Some(link) = link {
            let _ = self.send_via_link(&link, msg).await;
        }
    }

    async fn send_via_link(
        &self,
        link: &ActivePeerLink,
        msg: &WireMessage,
    ) -> Result<(), NetworkError> {
        if let Some(conn) = &link.quic {
            return self.send_quic_message(conn, msg).await;
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &link.iroh {
            return self.send_iroh_message(conn, msg).await;
        }
        Err(NetworkError::Quic("no active transport on link".into()))
    }

    #[cfg(feature = "iroh-transport")]
    async fn send_iroh_message(
        &self,
        conn: &iroh::endpoint::Connection,
        msg: &WireMessage,
    ) -> Result<(), NetworkError> {
        let (mut send, _recv) = conn
            .open_bi()
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        write_iroh_message(&mut send, msg).await?;
        let _ = send.finish();
        Ok(())
    }

    async fn send_quic_message(
        &self,
        conn: &quinn::Connection,
        msg: &WireMessage,
    ) -> Result<(), NetworkError> {
        let (mut send, _recv) = conn
            .open_bi()
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        write_wire_message(&mut send, msg).await?;
        let _ = send.finish();
        Ok(())
    }

    fn circle_id_and_epoch(&self) -> Result<(CircleId, u64), EngineError> {
        let guard = self.circle.read().expect("circle lock");
        let c = guard
            .as_ref()
            .ok_or_else(|| EngineError::State("no active circle".into()))?;
        Ok((c.circle_id(), c.current_epoch()))
    }

    async fn process_due_tasks(self: &Arc<Self>) -> Result<(), EngineError> {
        let tasks = self.storage.claim_due_tasks(now_unix_ms(), 10)?;
        for task in tasks {
            let res: Result<(), EngineError> = match task.kind {
                TaskKind::DeferredDelete {
                    item_id,
                    local_only,
                } => {
                    self.delete_item(item_id, local_only).await.map(|_| ())
                }
                TaskKind::SyncPushPaste { item_id } => {
                    if let Some(item) = self.storage.get_item(item_id)? {
                        self.broadcast_wire_message(&WireMessage::PushPaste(item), false)
                            .await;
                    }
                    Ok(())
                }
                TaskKind::SyncPushMutation { mutation, .. } => {
                    self.broadcast_wire_message(&WireMessage::StateMutation(mutation), false)
                        .await;
                    Ok(())
                }
                TaskKind::BlobGc => self.run_gc().map(|_| ()),
                TaskKind::RelayUploadEnvelope { item_id } => {
                    let relay = self.relay.read().expect("relay lock").clone();
                    let snap = self.circle_snapshot();
                    let item = self.storage.get_item(item_id)?;
                    if let (Some(item), Some(relay), Some(snap)) = (item, relay, snap) {
                        let _ = relay
                            .upload_message(
                                snap.latest_epoch.body.circle_id,
                                snap.latest_epoch.body.epoch,
                                &snap.circle_secret_epoch_key,
                                &WireMessage::PushPaste(item),
                                86_400,
                            )
                            .await;
                    }
                    Ok(())
                }
            };
            match res {
                Ok(()) => self.storage.complete_task(task.id)?,
                Err(_) if task.attempts < 5 => {
                    let backoff = 2_000u64 * (1u64 << task.attempts.min(5));
                    self.storage.retry_task(task.id, backoff)?;
                }
                Err(_) => self.storage.complete_task(task.id)?,
            }
        }
        Ok(())
    }
}

fn build_local_profile(
    identity: &DeviceIdentity,
    config: &EngineConfig,
    quic_port: u16,
    iroh_node_id: Option<String>,
) -> DeviceProfile {
    DeviceProfile {
        device_id: identity.device_id(),
        device_name: config.device_name.clone(),
        platform: config.platform,
        os_version: config.os_version.clone(),
        app_version: config.app_version.clone(),
        ed25519_pub: identity.ed25519_public_bytes(),
        x25519_pub: identity.x25519_public_bytes(),
        iroh_node_id,
        endpoints: enumerate_ranked_endpoints(quic_port),
    }
}
