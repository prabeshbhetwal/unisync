use crate::backup::{export_encrypted_backup, import_encrypted_backup, BackupArchive, BackupBlob, BackupError};
use crate::blob_store::{BlobError, BlobStore, ChunkAssembler, FileChunkAssembler};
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
use crate::transfer::{
    collect_transfer_entries, compute_speed_and_eta, stream_recv_file, stream_send_file,
    FileTransferStore, OfferDecision, PeerRecvStream, PeerSendStream, TransferDirection,
    TransferSnapshot, TransferStatus,
};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;
use thiserror::Error;
use tokio::sync::{broadcast, oneshot, RwLock as AsyncRwLock};
use tracing::{debug, info, warn};
use unisync_protocol::{
    validate_relative_path, BlobRef, CircleId, DeviceId, DeviceProfile, EndpointAddr, FileEntry,
    PairingCancel, PairingMessage, PairingMode, PasteMutation, PasteRecord, PasteRepresentation,
    PasteType, PlatformKind, QrPairingPayload, TransportTier, WireMessage,
    DEFAULT_LOCAL_REF_THRESHOLD_BYTES, DEFAULT_WAN_MAX_FILE_BYTES, FILE_CHUNK_SIZE,
    PROTOCOL_VERSION, UNISYNC_ALPN,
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
    pub download_dir: PathBuf,
    pub auto_accept_file_transfers: bool,
    pub url_previews_enabled: bool,
}

impl EngineConfig {
    pub fn default_for(data_dir: PathBuf, device_name: String, platform: PlatformKind) -> Self {
        let download_dir = data_dir.join("received-files");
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
            download_dir,
            auto_accept_file_transfers: true,
            url_previews_enabled: true,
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
    FileTransferUpdated(TransferSnapshot),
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
    transfers: Arc<FileTransferStore>,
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

        let transfers = Arc::new(FileTransferStore::new(
            config.download_dir.clone(),
            config.auto_accept_file_transfers,
        ));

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
            transfers,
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

    pub fn set_transfer_config(&self, auto_accept_from_circle: bool, download_dir: Option<PathBuf>) {
        {
            let mut cfg = self.config.write().expect("cfg lock");
            cfg.auto_accept_file_transfers = auto_accept_from_circle;
            if let Some(ref dir) = download_dir {
                cfg.download_dir = dir.clone();
            }
        }
        self.transfers
            .configure(auto_accept_from_circle, download_dir);
    }

    pub fn set_url_previews_enabled(&self, enabled: bool) {
        self.config.write().expect("cfg lock").url_previews_enabled = enabled;
    }

    pub fn set_retention_policy(&self, media_ttl_ms: u64, max_storage_bytes: u64) {
        let mut cfg = self.config.write().expect("cfg lock");
        cfg.media_ttl_ms = media_ttl_ms;
        cfg.max_storage_bytes = max_storage_bytes;
    }

    pub fn list_transfers(&self) -> Vec<TransferSnapshot> {
        self.transfers.list_snapshots()
    }

    pub fn get_transfer(&self, transfer_id: Uuid) -> Option<TransferSnapshot> {
        self.transfers.get_snapshot(transfer_id)
    }

    pub fn clear_finished_transfers(&self) {
        self.transfers.clear_finished();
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

        let saved_opt = self.commit_and_broadcast_local(rec, &[], decision).await?;
        // Opt-in async URL <title> preview fetch (matches CrossPaste while staying non-blocking)
        if let Some(ref saved) = saved_opt {
            if saved.primary_type == PasteType::Url
                && saved.url_title.is_none()
                && self.config.read().expect("cfg lock").url_previews_enabled
            {
                if let Some(url) = saved.plain_text_preview() {
                    let eng = self.clone();
                    let id = saved.id;
                    tokio::spawn(async move {
                        if let Some(title) = crate::url_preview::fetch_url_title(&url).await {
                            let _ = eng.set_url_title(id, title).await;
                        }
                    });
                }
            }
        }
        Ok(saved_opt)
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

        let mut flat_files: Vec<(String, PathBuf, bool)> = Vec::new();
        for (idx, path) in paths.iter().enumerate() {
            if !path.exists() {
                continue;
            }
            let root_name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .filter(|s| !s.is_empty() && s != "." && s != "..")
                .unwrap_or_else(|| format!("item-{idx}"));
            if path.is_file() {
                flat_files.push((root_name, path.clone(), false));
            } else if path.is_dir() {
                collect_clipboard_dir_entries(path, &root_name, &mut flat_files);
            }
        }

        let mut names = std::collections::HashSet::new();
        for (idx, (rel_path, path, is_dir)) in flat_files.iter().enumerate() {
            if validate_relative_path(rel_path).is_err() {
                continue;
            }
            if !names.insert(rel_path) {
                return Err(EngineError::State(format!(
                    "duplicate clipboard path {rel_path}"
                )));
            }
            if *is_dir {
                if idx == 0 {
                    single_name = Some(rel_path.clone());
                }
                manifest.push(FileEntry {
                    relative_path: rel_path.clone(),
                    size_bytes: 0,
                    blake3: [0u8; 32],
                    is_dir: true,
                    unix_mode: None,
                });
                continue;
            }
            let (hash, size, ref_path) = self.blob_store.ingest_local_file(path)?;
            if single_name.is_none() || (idx == 0) {
                primary_hash = hash;
                single_name = Some(rel_path.clone());
            }
            if let Some(rp) = ref_path {
                local_refs.push((manifest.len(), rp));
            }
            total_size += size;
            manifest.push(FileEntry {
                relative_path: rel_path.clone(),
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

        unisync_protocol::encode_frame(&WireMessage::PushPaste(rec.clone()))
            .map_err(NetworkError::from)?;
        self.commit_and_broadcast_local(rec, &local_refs, decision)
            .await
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

    pub async fn set_url_title(
        self: &Arc<Self>,
        item_id: Uuid,
        url_title: String,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::SetUrlTitle {
            item_id,
            url_title,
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

    /// Restores a deleted item (supports 60-second Undo window for both local-only and synced deletes).
    pub async fn restore_item(self: &Arc<Self>, item_id: Uuid) -> Result<bool, EngineError> {
        if self.storage.restore_local_only_deleted(item_id)? {
            let mutation = PasteMutation::Restore {
                item_id,
                hlc: self.clock.tick(),
            };
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            return Ok(true);
        }
        let mutation = PasteMutation::Restore {
            item_id,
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
        if expected_size > crate::blob_store::MAX_MEMORY_BLOB_BYTES {
            return Err(EngineError::State(
                "blob exceeds in-memory limit; fetch to a file".into(),
            ));
        }
        if let Ok(bytes) = self.blob_store.get_bytes_bounded(&blob_hash, expected_size) {
            if bytes.len() as u64 == expected_size {
                return Ok(bytes);
            }
        }
        for path in self.storage.local_ref_paths(&blob_hash)? {
            use std::io::Read;
            if let Ok(file) = std::fs::File::open(path) {
                let mut bytes = Vec::new();
                if file.take(expected_size + 1).read_to_end(&mut bytes).is_ok()
                    && bytes.len() as u64 == expected_size
                    && blake3::hash(&bytes).as_bytes() == &blob_hash
                {
                    return Ok(bytes);
                }
            }
        }

        // Choose candidate peers ordered by preference & transport tier (LAN -> MeshVPN -> iroh)
        let candidates = self.blob_candidates(preferred_peer).await;
        let mut last_err = None;
        for peer in candidates {
            let link = match self.transfer_link(peer).await {
                Ok(link) => link,
                Err(reason) => {
                    last_err = Some(EngineError::State(reason));
                    continue;
                }
            };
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

    /// Materialize a complete clipboard selection. Only return its top-level paths once
    /// every component has been verified. Each invocation owns its staging directory.
    pub async fn stage_file_bundle(
        self: &Arc<Self>,
        record: &PasteRecord,
        root: &Path,
    ) -> Result<Vec<PathBuf>, EngineError> {
        let blob = record
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::File)
            .and_then(|r| r.blob_ref.as_ref())
            .ok_or_else(|| EngineError::State("missing file representation".into()))?;
        std::fs::create_dir_all(root)?;
        let stage = root.join(Uuid::new_v4().to_string());
        std::fs::create_dir(&stage)?;
        let result = async {
            let mut roots = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let mut files = Vec::new();
            if blob.file_manifest.is_empty() {
                let name = blob.file_name.as_deref().unwrap_or("file.bin");
                validate_relative_path(name).map_err(EngineError::State)?;
                let path = stage.join(name);
                self.pull_remote_blob_to_path(
                    record.id,
                    blob.blob_hash,
                    blob.total_size_bytes,
                    Some(record.origin_device_id),
                    &path,
                )
                .await?;
                files.push((blob.blob_hash, path.clone()));
                roots.push(path);
            }
            for entry in &blob.file_manifest {
                validate_relative_path(&entry.relative_path).map_err(EngineError::State)?;
                let path = stage.join(&entry.relative_path);
                if entry.is_dir {
                    std::fs::create_dir_all(&path)?;
                } else {
                    if path.exists() {
                        return Err(EngineError::State("duplicate manifest path".into()));
                    }
                    self.pull_remote_blob_to_path(
                        record.id,
                        entry.blake3,
                        entry.size_bytes,
                        Some(record.origin_device_id),
                        &path,
                    )
                    .await?;
                    files.push((entry.blake3, path));
                }
                let top = stage.join(entry.relative_path.split('/').next().unwrap());
                if seen.insert(top.clone()) {
                    roots.push(top);
                }
            }
            self.storage.remember_components(record.id, &files)?;
            Ok(roots)
        }
        .await;
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&stage);
        }
        result
    }

    pub fn bundle_available(&self, blob: &BlobRef) -> bool {
        let available = |hash| {
            self.blob_store.has_blob(hash)
                || self
                    .storage
                    .find_local_ref_path(hash)
                    .ok()
                    .flatten()
                    .is_some_and(|p| p.is_file())
        };
        if blob.file_manifest.is_empty() {
            return available(&blob.blob_hash);
        }
        blob.file_manifest
            .iter()
            .all(|entry| entry.is_dir || available(&entry.blake3))
    }

    /// Streams a remote blob of ANY size directly to `dest_path` in constant RAM (< 2 MiB),
    /// verifying its BLAKE3-256 digest before atomically committing the destination file.
    pub async fn pull_remote_blob_to_path(
        self: &Arc<Self>,
        item_id: Uuid,
        blob_hash: [u8; 32],
        expected_size: u64,
        preferred_peer: Option<DeviceId>,
        dest_path: impl AsRef<Path>,
    ) -> Result<PathBuf, EngineError> {
        let dest = dest_path.as_ref().to_path_buf();
        if self.blob_store.has_blob(&blob_hash) {
            if let Ok(path) = self
                .blob_store
                .materialize_sized(&blob_hash, expected_size, &dest)
            {
                return Ok(path);
            }
        }
        for path in self.storage.local_ref_paths(&blob_hash)? {
            let verified_copy = || -> Result<PathBuf, BlobError> {
                use std::io::Read;
                let mut file = std::fs::File::open(path)?;
                let mut output = FileChunkAssembler::new(blob_hash, expected_size, &dest)?;
                let mut buf = vec![0; FILE_CHUNK_SIZE];
                let mut offset = 0;
                loop {
                    let n = file.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    output.push_chunk(offset, &buf[..n])?;
                    offset += n as u64;
                }
                output.finalize_and_verify()
            };
            if let Ok(path) = verified_copy() {
                return Ok(path);
            }
        }

        let candidates = self.blob_candidates(preferred_peer).await;
        let mut last_err = None;
        for peer in candidates {
            let link = match self.transfer_link(peer).await {
                Ok(link) => link,
                Err(reason) => {
                    last_err = Some(EngineError::State(reason));
                    continue;
                }
            };
            match self
                .pull_blob_from_link_to_path(&link, item_id, blob_hash, expected_size, &dest)
                .await
            {
                Ok(path) => return Ok(path),
                Err(e) => last_err = Some(e),
            }
        }

        Err(last_err.unwrap_or_else(|| BlobError::NotFound(hex::encode(blob_hash)).into()))
    }

    async fn pull_blob_from_link_to_path(
        &self,
        link: &ActivePeerLink,
        item_id: Uuid,
        blob_hash: [u8; 32],
        expected_size: u64,
        dest: &Path,
    ) -> Result<PathBuf, EngineError> {
        let mut assembler = FileChunkAssembler::new(blob_hash, expected_size, dest)?;
        let mut offset = 0u64;

        loop {
            let (data, eof) = self
                .read_blob_chunk(link, item_id, blob_hash, offset, expected_size)
                .await?;
            assembler.push_chunk(offset, &data)?;
            offset += data.len() as u64;
            if eof {
                break;
            }
        }
        Ok(assembler.finalize_and_verify()?)
    }

    // -------------------------------------------------------------------------
    // Direct Unlimited-Size File & Folder Transfer (SendAnywhere / LocalSend)
    // -------------------------------------------------------------------------

    /// Initiates a direct E2EE streaming file/folder transfer of ANY size to a connected Circle peer.
    /// Returns immediately with the `Offered` [`TransferSnapshot`]; streaming runs asynchronously
    /// with live throttled [`EngineEvent::FileTransferUpdated`] progress events.
    pub async fn send_files_to_peer(
        self: &Arc<Self>,
        peer_id: DeviceId,
        paths: Vec<PathBuf>,
        note: Option<String>,
    ) -> Result<TransferSnapshot, EngineError> {
        if paths.is_empty() {
            return Err(EngineError::State("no files or folders selected to send".into()));
        }
        let peer_name = self
            .active_members()
            .into_iter()
            .find(|m| m.device_id == peer_id)
            .map(|m| m.device_name)
            .ok_or(NetworkError::UntrustedPeer(peer_id))?;

        self.ensure_connected(peer_id).await?;

        let (entries, source_map, total_bytes) =
            tokio::task::spawn_blocking(move || collect_transfer_entries(&paths))
                .await
                .map_err(|e| EngineError::State(e.to_string()))??;

        if entries.is_empty() {
            return Err(EngineError::State("no readable files or folders found".into()));
        }

        let transfer_id = Uuid::now_v7();
        let now = now_unix_ms();
        let total_files = entries.iter().filter(|e| !e.is_dir).count() as u32;
        let snapshot = TransferSnapshot {
            transfer_id,
            direction: TransferDirection::Outgoing,
            peer_device_id: peer_id,
            peer_device_name: peer_name,
            entries: entries.clone(),
            total_files,
            completed_files: 0,
            total_bytes,
            transferred_bytes: 0,
            bytes_per_sec: 0,
            eta_secs: None,
            current_file: None,
            status: TransferStatus::Offered,
            note: note.clone(),
            save_dir: None,
            saved_paths: Vec::new(),
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
        };

        let (resp_tx, resp_rx) = oneshot::channel();
        let cancel_flag = self
            .transfers
            .insert_outgoing(snapshot.clone(), source_map, resp_tx);
        let _ = self
            .events
            .send(EngineEvent::FileTransferUpdated(snapshot.clone()));

        let sender_name = self.local_profile().device_name;
        let offer = WireMessage::FileTransferOffer {
            transfer_id,
            sender_device_id: self.device_id(),
            sender_device_name: sender_name,
            entries: entries.clone(),
            total_bytes,
            note,
            created_at_ms: now,
        };

        let mut last_error = None;
        for attempt in 0..3 {
            let delivered = async {
                let link = self.transfer_link(peer_id).await?;
                let (mut send, mut recv) = self
                    .open_bi_on_link(&link)
                    .await
                    .map_err(|e| e.to_string())?;
                send.write_wire(&offer).await.map_err(|e| e.to_string())?;
                send.finish().await;
                if let Some(WireMessage::FileTransferResponse {
                    transfer_id: id,
                    accepted,
                    reason,
                    resume_offsets,
                }) = recv.read_wire().await.map_err(|e| e.to_string())?
                {
                    if id == transfer_id {
                        self.transfers.deliver_offer_response(
                            id,
                            OfferDecision {
                                accepted,
                                reason,
                                resume_offsets,
                            },
                        );
                    }
                }
                Ok::<(), String>(())
            }
            .await;
            match delivered {
                Ok(()) => {
                    last_error = None;
                    break;
                }
                Err(reason) => last_error = Some(reason),
            }
            if attempt < 2 {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        }
        if let Some(reason) = last_error {
            if let Some(failed) = self.transfers.update_state(transfer_id, |st| {
                st.snapshot.status = TransferStatus::Failed;
                st.snapshot.error = Some(reason.clone());
            }) {
                let _ = self.events.send(EngineEvent::FileTransferUpdated(failed));
            }
            return Err(EngineError::State(reason));
        }

        // Spawn async sender worker
        let eng = self.clone();
        tokio::spawn(async move {
            eng.run_outgoing_transfer_worker(transfer_id, peer_id, entries, cancel_flag, resp_rx)
                .await;
        });

        Ok(snapshot)
    }

    /// Sends files/folders to multiple connected Circle devices simultaneously.
    pub async fn send_files_to_peers(
        self: &Arc<Self>,
        peer_ids: Vec<DeviceId>,
        paths: Vec<PathBuf>,
        note: Option<String>,
    ) -> Result<Vec<TransferSnapshot>, EngineError> {
        let mut snapshots = Vec::new();
        let mut error = EngineError::State("no recipients provided".into());
        for (_, result) in self.send_files_with_results(peer_ids, paths, note).await {
            match result {
                Ok(snapshot) => snapshots.push(snapshot),
                Err(e) => error = e,
            }
        }
        if snapshots.is_empty() {
            Err(error)
        } else {
            Ok(snapshots)
        }
    }

    pub async fn send_files_with_results(
        self: &Arc<Self>,
        peer_ids: Vec<DeviceId>,
        paths: Vec<PathBuf>,
        note: Option<String>,
    ) -> Vec<(DeviceId, Result<TransferSnapshot, EngineError>)> {
        let mut results = Vec::with_capacity(peer_ids.len());
        for peer in peer_ids {
            let outcome = self
                .send_files_to_peer(peer, paths.clone(), note.clone())
                .await;
            results.push((peer, outcome));
        }
        results
    }

    async fn blob_candidates(&self, preferred: Option<DeviceId>) -> Vec<DeviceId> {
        let mut links: Vec<_> = self
            .peer_links
            .read()
            .await
            .values()
            .map(|link| (link.tier, link.device_id))
            .collect();
        links.sort_by_key(|(tier, id)| (Some(*id) != preferred, *tier));
        let mut peers: Vec<_> = links.into_iter().map(|(_, id)| id).collect();
        // Retry the origin after surviving replicas. Resolve its link afresh for each
        // attempt so a connection replaced during a chunk request can be used.
        if let Some(origin) = preferred.filter(|id| *id != self.device_id()) {
            peers.push(origin);
        }
        peers
    }

    async fn transfer_link(self: &Arc<Self>, peer: DeviceId) -> Result<ActivePeerLink, String> {
        self.ensure_connected(peer).await.map_err(|e| e.to_string())?;
        self.peer_links
            .read()
            .await
            .get(&peer)
            .cloned()
            .ok_or_else(|| "peer disconnected".into())
    }

    async fn query_transfer(
        self: &Arc<Self>,
        peer: DeviceId,
        transfer_id: Uuid,
        file_index: Option<u32>,
    ) -> Result<WireMessage, String> {
        let link = self.transfer_link(peer).await?;
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let (mut send, mut recv) = self.open_bi_on_link(&link).await?;
            send.write_wire(&WireMessage::FileTransferQuery {
                transfer_id,
                file_index,
            })
            .await?;
            send.finish().await;
            recv.read_wire()
                .await?
                .ok_or_else(|| NetworkError::Quic("missing transfer checkpoint".into()))
        })
        .await
        .map_err(|_| "transfer checkpoint timed out".to_string())?
        .map_err(|e| e.to_string())
    }

    async fn run_outgoing_transfer_worker(
        self: &Arc<Self>,
        transfer_id: Uuid,
        peer_id: DeviceId,
        entries: Vec<unisync_protocol::TransferFileEntry>,
        cancel_flag: Arc<std::sync::atomic::AtomicBool>,
        resp_rx: oneshot::Receiver<OfferDecision>,
    ) {
        let mut resp_rx = resp_rx;
        let decision = match tokio::time::timeout(std::time::Duration::from_secs(600), async {
            loop {
                tokio::select! {
                    decision = &mut resp_rx => return decision,
                    _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {
                        if let Ok(WireMessage::FileTransferResponse { transfer_id: id, accepted, reason, resume_offsets }) =
                            self.query_transfer(peer_id, transfer_id, None).await {
                            if id == transfer_id { return Ok(OfferDecision { accepted, reason, resume_offsets }); }
                        }
                    }
                }
            }
        }).await {
            Ok(Ok(d)) => d,
            Ok(Err(_)) => {
                if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                    if !st.snapshot.is_terminal() {
                        st.snapshot.status = TransferStatus::Cancelled;
                        st.snapshot.error = Some("transfer cancelled".into());
                    }
                }) {
                    let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
                }
                return;
            }
            Err(_) => {
                if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                    st.snapshot.status = TransferStatus::Failed;
                    st.snapshot.error = Some("timed out waiting for recipient to accept".into());
                }) {
                    let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
                }
                self.send_to_peer(
                    peer_id,
                    &WireMessage::FileTransferCancel {
                        transfer_id,
                        reason: Some("offer timed out".into()),
                    },
                )
                .await;
                return;
            }
        };

        if !decision.accepted {
            let status = if cancel_flag.load(Ordering::Relaxed) {
                TransferStatus::Cancelled
            } else {
                TransferStatus::Declined
            };
            if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                if !st.snapshot.is_terminal() {
                    st.snapshot.status = status;
                    st.snapshot.error = decision.reason.clone();
                }
            }) {
                let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
            }
            return;
        }

        let started_at = Instant::now();
        if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
            st.started_at = started_at;
            st.snapshot.status = TransferStatus::Transferring;
        }) {
            let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
        }

        let resume_map: HashMap<u32, u64> = decision
            .resume_offsets
            .into_iter()
            .map(|r| (r.file_index, r.byte_offset))
            .collect();

        for entry in entries.iter().filter(|e| !e.is_dir) {
            if cancel_flag.load(Ordering::Relaxed) {
                return;
            }
            let local_path = {
                let mut found = None;
                let _ = self.transfers.update_state(transfer_id, |st| {
                    found = st.local_sources.get(&entry.file_index).cloned();
                    st.snapshot.current_file = Some(entry.relative_path.clone());
                    st.active_file_bytes = 0;
                });
                match found {
                    Some(p) => p,
                    None => continue,
                }
            };

            let mut start_offset = resume_map.get(&entry.file_index).copied().unwrap_or(0);
            let mut attempt = 0;
            let res = loop {
                if cancel_flag.load(Ordering::Relaxed) {
                    return;
                }
                let result: Result<(), String> = async {
                    if attempt > 0 {
                        match self
                            .query_transfer(peer_id, transfer_id, Some(entry.file_index))
                            .await?
                        {
                            WireMessage::FileTransferCheckpoint {
                                transfer_id: id,
                                file_index,
                                offset,
                                completed,
                            } if id == transfer_id
                                && file_index == entry.file_index
                                && offset <= entry.size_bytes =>
                            {
                                if completed {
                                    return Ok(());
                                }
                                start_offset = offset;
                            }
                            _ => return Err("receiver has no checkpoint".into()),
                        }
                    }
                    let link = self.transfer_link(peer_id).await?;
                    let (mut send, mut recv) = self
                        .open_bi_on_link(&link)
                        .await
                        .map_err(|e| e.to_string())?;
                    let mut last_emit = Instant::now();
                    stream_send_file(
                        &mut send,
                        &mut recv,
                        transfer_id,
                        entry.file_index,
                        &local_path,
                        start_offset,
                        &cancel_flag,
                        |file_bytes_sent| {
                            let should_emit =
                                last_emit.elapsed() >= std::time::Duration::from_millis(120);
                            if !should_emit {
                                return;
                            }
                            if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                                st.active_file_bytes = file_bytes_sent;
                                let total_done =
                                    st.completed_file_bytes.saturating_add(file_bytes_sent);
                                st.snapshot.transferred_bytes =
                                    total_done.min(st.snapshot.total_bytes);
                                let (bps, eta) = compute_speed_and_eta(
                                    st.snapshot.transferred_bytes,
                                    st.snapshot.total_bytes,
                                    st.started_at,
                                );
                                st.snapshot.bytes_per_sec = bps;
                                st.snapshot.eta_secs = eta;
                            }) {
                                last_emit = Instant::now();
                                let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
                            }
                        },
                    )
                    .await
                }
                .await;
                if result.is_ok() || attempt == 4 {
                    break result;
                }
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(250 * attempt)).await;
            };

            match res {
                Ok(()) => {
                    if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                        st.completed_file_bytes =
                            st.completed_file_bytes.saturating_add(entry.size_bytes);
                        st.active_file_bytes = 0;
                        st.snapshot.completed_files = st.snapshot.completed_files.saturating_add(1);
                        st.snapshot.transferred_bytes =
                            st.completed_file_bytes.min(st.snapshot.total_bytes);
                        let (bps, eta) = compute_speed_and_eta(
                            st.snapshot.transferred_bytes,
                            st.snapshot.total_bytes,
                            st.started_at,
                        );
                        st.snapshot.bytes_per_sec = bps;
                        st.snapshot.eta_secs = eta;
                    }) {
                        let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
                    }
                }
                Err(err) => {
                    let is_cancel = cancel_flag.load(Ordering::Relaxed);
                    if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                        if !st.snapshot.is_terminal() {
                            st.snapshot.status = if is_cancel {
                                TransferStatus::Cancelled
                            } else {
                                TransferStatus::Failed
                            };
                            st.snapshot.error = Some(err.clone());
                            st.snapshot.bytes_per_sec = 0;
                            st.snapshot.eta_secs = None;
                        }
                    }) {
                        let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
                    }
                    return;
                }
            }
        }

        if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
            if !st.snapshot.is_terminal() {
                st.snapshot.status = TransferStatus::Completed;
                st.snapshot.transferred_bytes = st.snapshot.total_bytes;
                st.snapshot.current_file = None;
                st.snapshot.eta_secs = Some(0);
            }
        }) {
            let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
        }
    }

    /// Accepts an incoming direct file transfer offer and saves received files into `save_dir`
    /// (or the configured default download directory if `None`).
    pub async fn accept_transfer(
        self: &Arc<Self>,
        transfer_id: Uuid,
        save_dir_override: Option<PathBuf>,
    ) -> Result<TransferSnapshot, EngineError> {
        let current = self
            .transfers
            .get_snapshot(transfer_id)
            .ok_or_else(|| EngineError::State("transfer not found".into()))?;
        let lock = self
            .transfers
            .receive_lock(transfer_id, current.peer_device_id)
            .ok_or_else(|| EngineError::State("not an incoming offer".into()))?;
        let _guard = lock.lock().await;
        let save_dir = save_dir_override.unwrap_or_else(|| self.transfers.default_download_dir());
        std::fs::create_dir_all(&save_dir)?;

        let (peer_id, entries, total_files) = {
            let snap = self
                .transfers
                .get_snapshot(transfer_id)
                .ok_or_else(|| EngineError::State("transfer not found".into()))?;
            if snap.direction != TransferDirection::Incoming {
                return Err(EngineError::State("cannot accept an outgoing transfer".into()));
            }
            if snap.status != TransferStatus::Offered {
                return Err(EngineError::State("offer already decided".into()));
            }
            (snap.peer_device_id, snap.entries, snap.total_files)
        };

        // Pre-create any directory entries safely under `save_dir`
        for entry in entries.iter().filter(|e| e.is_dir) {
            if validate_relative_path(&entry.relative_path).is_ok() {
                let mut dir = save_dir.clone();
                for seg in entry.relative_path.split('/') {
                    dir.push(seg);
                }
                std::fs::create_dir_all(&dir)?;
            }
        }

        let updated = self
            .transfers
            .update_state(transfer_id, |st| {
                st.started_at = Instant::now();
                st.snapshot.save_dir = Some(save_dir.clone());
                st.snapshot.status = if total_files == 0 {
                    TransferStatus::Completed
                } else {
                    TransferStatus::Transferring
                };
                if total_files == 0 {
                    st.snapshot.eta_secs = Some(0);
                }
            })
            .ok_or_else(|| EngineError::State("transfer disappeared".into()))?;

        let _ = self
            .events
            .send(EngineEvent::FileTransferUpdated(updated.clone()));

        self.send_to_peer(
            peer_id,
            &WireMessage::FileTransferResponse {
                transfer_id,
                accepted: true,
                reason: None,
                resume_offsets: Vec::new(),
            },
        )
        .await;

        Ok(updated)
    }

    /// Declines an incoming direct file transfer offer and notifies the sender immediately.
    pub async fn decline_transfer(
        self: &Arc<Self>,
        transfer_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), EngineError> {
        let current = self
            .transfers
            .get_snapshot(transfer_id)
            .ok_or_else(|| EngineError::State("transfer not found".into()))?;
        let lock = self
            .transfers
            .receive_lock(transfer_id, current.peer_device_id)
            .ok_or_else(|| EngineError::State("not an incoming offer".into()))?;
        let _guard = lock.lock().await;
        if !self
            .transfers
            .get_snapshot(transfer_id)
            .is_some_and(|s| s.status == TransferStatus::Offered)
        {
            return Err(EngineError::State("offer already decided".into()));
        }
        let snap = self
            .transfers
            .update_state(transfer_id, |st| {
                st.cancel_flag.store(true, Ordering::SeqCst);
                st.snapshot.status = TransferStatus::Declined;
                st.snapshot.error = reason.clone();
            })
            .ok_or_else(|| EngineError::State("transfer not found".into()))?;
        let _ = self
            .events
            .send(EngineEvent::FileTransferUpdated(snap.clone()));
        self.send_to_peer(
            snap.peer_device_id,
            &WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                reason,
                resume_offsets: Vec::new(),
            },
        )
        .await;
        Ok(())
    }

    /// Cancels an active or pending file transfer immediately on both sender and receiver.
    pub async fn cancel_transfer(
        self: &Arc<Self>,
        transfer_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), EngineError> {
        let (peer_id, snap) = self
            .transfers
            .mark_cancelled(transfer_id, reason.clone())
            .ok_or_else(|| EngineError::State("transfer not found".into()))?;
        let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
        self.send_to_peer(
            peer_id,
            &WireMessage::FileTransferCancel {
                transfer_id,
                reason,
            },
        )
        .await;
        Ok(())
    }

    async fn handle_incoming_file_stream(
        self: &Arc<Self>,
        from_peer: DeviceId,
        transfer_id: Uuid,
        file_index: u32,
        start_offset: u64,
        expected_remaining_bytes: u64,
        mut send: PeerSendStream,
        mut recv: PeerRecvStream,
    ) {
        let Some(lock) = self.transfers.receive_lock(transfer_id, from_peer) else {
            return;
        };
        let _guard = lock.lock().await;
        let Some(snap) = self.transfers.get_snapshot(transfer_id) else {
            let _ = send
                .write_wire(&WireMessage::FileTransferAck {
                    transfer_id,
                    file_index: Some(file_index),
                    ok: false,
                    error: Some("unknown transfer_id".into()),
                })
                .await;
            send.finish().await;
            return;
        };

        if snap.peer_device_id != from_peer || snap.direction != TransferDirection::Incoming {
            let _ = send
                .write_wire(&WireMessage::FileTransferAck {
                    transfer_id,
                    file_index: Some(file_index),
                    ok: false,
                    error: Some("unauthorized peer for transfer".into()),
                })
                .await;
            send.finish().await;
            return;
        }

        let Some(entry) = snap.entries.iter().find(|e| e.file_index == file_index).cloned() else {
            let _ = send
                .write_wire(&WireMessage::FileTransferAck {
                    transfer_id,
                    file_index: Some(file_index),
                    ok: false,
                    error: Some("unknown file_index".into()),
                })
                .await;
            send.finish().await;
            return;
        };

        if snap.save_dir.is_none()
            || !matches!(
                snap.status,
                TransferStatus::Transferring | TransferStatus::Failed
            )
            || entry.is_dir
            || start_offset.checked_add(expected_remaining_bytes) != Some(entry.size_bytes)
            || self.transfers.file_finished(transfer_id, file_index)
        {
            return;
        }
        let save_dir = snap
            .save_dir
            .clone()
            .unwrap_or_else(|| self.transfers.default_download_dir());
        let cancel_flag = self
            .transfers
            .cancel_flag(transfer_id)
            .unwrap_or_else(|| Arc::new(std::sync::atomic::AtomicBool::new(false)));

        let _ = self.transfers.update_state(transfer_id, |st| {
            st.snapshot.status = TransferStatus::Transferring;
            st.snapshot.current_file = Some(entry.relative_path.clone());
            st.snapshot.error = None;
            st.active_file_bytes = start_offset;
        });

        let mut last_emit = Instant::now();
        let res = stream_recv_file(
            &mut send,
            &mut recv,
            transfer_id,
            file_index,
            &save_dir,
            &entry.relative_path,
            start_offset,
            expected_remaining_bytes,
            entry.unix_mode,
            &cancel_flag,
            |file_bytes_recv| {
                let should_emit = last_emit.elapsed() >= std::time::Duration::from_millis(120);
                if !should_emit {
                    return;
                }
                if let Some(updated) = self.transfers.update_state(transfer_id, |st| {
                    st.active_file_bytes = file_bytes_recv;
                    let total_done = st.completed_file_bytes.saturating_add(file_bytes_recv);
                    st.snapshot.transferred_bytes = total_done.min(st.snapshot.total_bytes);
                    let (bps, eta) = compute_speed_and_eta(
                        st.snapshot.transferred_bytes,
                        st.snapshot.total_bytes,
                        st.started_at,
                    );
                    st.snapshot.bytes_per_sec = bps;
                    st.snapshot.eta_secs = eta;
                }) {
                    last_emit = Instant::now();
                    let _ = self.events.send(EngineEvent::FileTransferUpdated(updated));
                }
            },
        )
        .await;

        match res {
            Ok(saved_path) => {
                if let Some(updated) = self.transfers.update_state(transfer_id, |st| {
                    st.finished_indices.insert(file_index);
                    st.completed_file_bytes =
                        st.completed_file_bytes.saturating_add(entry.size_bytes);
                    st.active_file_bytes = 0;
                    st.snapshot.completed_files = st.snapshot.completed_files.saturating_add(1);
                    st.snapshot.saved_paths.push(saved_path.clone());
                    st.snapshot.transferred_bytes =
                        st.completed_file_bytes.min(st.snapshot.total_bytes);
                    if st.snapshot.completed_files >= st.snapshot.total_files {
                        st.snapshot.status = TransferStatus::Completed;
                        st.snapshot.current_file = None;
                        st.snapshot.transferred_bytes = st.snapshot.total_bytes;
                        st.snapshot.eta_secs = Some(0);
                    }
                }) {
                    let _ = self.events.send(EngineEvent::FileTransferUpdated(updated));
                }
            }
            Err(err) => {
                let is_cancel = cancel_flag.load(Ordering::Relaxed);
                if let Some(updated) = self.transfers.update_state(transfer_id, |st| {
                    if !st.snapshot.is_terminal() {
                        st.snapshot.status = if is_cancel {
                            TransferStatus::Cancelled
                        } else {
                            TransferStatus::Failed
                        };
                        st.snapshot.error = Some(err.clone());
                        st.snapshot.bytes_per_sec = 0;
                        st.snapshot.eta_secs = None;
                    }
                }) {
                    let _ = self.events.send(EngineEvent::FileTransferUpdated(updated));
                }
            }
        }
    }

    async fn try_reconnect_peer(self: &Arc<Self>, peer_id: DeviceId) {
        let member = self
            .active_members()
            .into_iter()
            .find(|m| m.device_id == peer_id);
        let Some(member) = member else {
            return;
        };
        let mut endpoints = self
            .peer_endpoints
            .read()
            .expect("endpoints lock")
            .get(&peer_id)
            .cloned()
            .unwrap_or_default();
        endpoints.extend(member.endpoints);

        for ep in &endpoints {
            if let Ok(ip) = ep.ip.parse::<IpAddr>() {
                let addr = SocketAddr::new(ip, ep.port);
                if let Ok(Ok(())) = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    self.connect_peer_quic(peer_id, addr),
                )
                .await
                {
                    return;
                }
            }
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(node_id) = member.iroh_node_id.as_deref() {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(6),
                self.connect_peer_iroh(peer_id, node_id),
            )
            .await;
        }
    }

    async fn open_bi_on_link(
        &self,
        link: &ActivePeerLink,
    ) -> Result<(PeerSendStream, PeerRecvStream), NetworkError> {
        if let Some(conn) = &link.quic {
            let (s, r) = conn
                .open_bi()
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            return Ok((PeerSendStream::Quic(s), PeerRecvStream::Quic(r)));
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &link.iroh {
            let (s, r) = conn
                .open_bi()
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            return Ok((PeerSendStream::Iroh(s), PeerRecvStream::Iroh(r)));
        }
        Err(NetworkError::Quic("no active transport on link".into()))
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

        loop {
            let (data, eof) = self
                .read_blob_chunk(link, item_id, blob_hash, offset, expected_size)
                .await?;
            assembler.push_chunk(offset, &data)?;
            offset += data.len() as u64;
            if eof {
                break;
            }
        }
        Ok(assembler.finalize_and_verify()?)
    }

    async fn read_blob_chunk(
        &self,
        link: &ActivePeerLink,
        item_id: Uuid,
        blob_hash: [u8; 32],
        offset: u64,
        size: u64,
    ) -> Result<(Vec<u8>, bool), EngineError> {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let (mut send, mut recv) = self.open_bi_on_link(link).await?;
            send.write_wire(&WireMessage::PullBlobRequest {
                item_id,
                blob_hash,
                relative_path: None,
                offset,
                length: FILE_CHUNK_SIZE as u32,
            })
            .await?;
            send.finish().await;
            match recv.read_wire().await? {
                Some(WireMessage::PullBlobChunk {
                    item_id: id,
                    blob_hash: hash,
                    offset: pos,
                    data,
                    eof,
                    total_size,
                }) if id == item_id
                    && hash == blob_hash
                    && pos == offset
                    && total_size == size
                    && data.len() <= FILE_CHUNK_SIZE
                    && (eof || !data.is_empty())
                    && offset
                        .checked_add(data.len() as u64)
                        .is_some_and(|end| end <= size && eof == (end == size)) =>
                {
                    Ok((data, eof))
                }
                _ => Err(BlobError::NotFound(hex::encode(blob_hash)).into()),
            }
        })
        .await
        .map_err(|_| EngineError::State("blob chunk timed out".into()))?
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
                                if let WireMessage::FileTransferStreamOpen {
                                    transfer_id,
                                    file_index,
                                    start_offset,
                                    expected_remaining_bytes,
                                } = msg
                                {
                                    eng2.handle_incoming_file_stream(
                                        peer_id,
                                        transfer_id,
                                        file_index,
                                        start_offset,
                                        expected_remaining_bytes,
                                        PeerSendStream::Quic(send),
                                        PeerRecvStream::Quic(recv),
                                    )
                                    .await;
                                    return;
                                }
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
                                if let WireMessage::FileTransferStreamOpen {
                                    transfer_id,
                                    file_index,
                                    start_offset,
                                    expected_remaining_bytes,
                                } = msg
                                {
                                    eng2.handle_incoming_file_stream(
                                        peer_id,
                                        transfer_id,
                                        file_index,
                                        start_offset,
                                        expected_remaining_bytes,
                                        PeerSendStream::Iroh(send),
                                        PeerRecvStream::Iroh(recv),
                                    )
                                    .await;
                                    return;
                                }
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
                let store = self.blob_store.clone();
                let paths = self.storage.local_ref_paths(&blob_hash).unwrap_or_default();
                let chunk = tokio::task::spawn_blocking(move || {
                    let mut chunk = store.read_chunk(&blob_hash, None, offset, length);
                    for path in paths {
                        if chunk.is_ok() {
                            break;
                        }
                        chunk = store.read_chunk(&blob_hash, Some(&path), offset, length);
                    }
                    chunk
                })
                .await
                .ok()?;
                match chunk {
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
            WireMessage::FileTransferQuery {
                transfer_id,
                file_index,
            } => {
                let lock = self.transfers.receive_lock(transfer_id, from_peer)?;
                let _guard = lock.lock().await;
                let snap = self.transfers.get_snapshot(transfer_id)?;
                if snap.direction != TransferDirection::Incoming
                    || snap.status == TransferStatus::Offered
                {
                    return None;
                }
                let accepted = matches!(
                    snap.status,
                    TransferStatus::Transferring
                        | TransferStatus::Completed
                        | TransferStatus::Failed
                ) && snap.save_dir.is_some();
                if let Some(index) = file_index.filter(|_| accepted) {
                    let entry = snap
                        .entries
                        .iter()
                        .find(|entry| entry.file_index == index && !entry.is_dir)?;
                    let path = snap
                        .save_dir?
                        .join(&entry.relative_path)
                        .with_file_name(format!(".unisync-part-{transfer_id}-{index}.tmp"));
                    let completed = self.transfers.file_finished(transfer_id, index);
                    let offset = if completed {
                        entry.size_bytes
                    } else {
                        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
                    };
                    return Some(WireMessage::FileTransferCheckpoint {
                        transfer_id,
                        file_index: index,
                        offset,
                        completed,
                    });
                }
                Some(WireMessage::FileTransferResponse {
                    transfer_id,
                    accepted,
                    reason: snap.error,
                    resume_offsets: Vec::new(),
                })
            }
            WireMessage::FileTransferOffer {
                transfer_id,
                sender_device_id: _,
                sender_device_name,
                entries,
                total_bytes,
                note,
                created_at_ms,
            } => {
                // Strictly validate every path in the incoming transfer manifest
                for entry in &entries {
                    if let Err(reason) = validate_relative_path(&entry.relative_path) {
                        warn!("rejected unsafe file transfer offer from {from_peer}: {reason}");
                        return Some(WireMessage::FileTransferResponse {
                            transfer_id,
                            accepted: false,
                            reason: Some(format!("unsafe file path rejected: {reason}")),
                            resume_offsets: Vec::new(),
                        });
                    }
                }
                let mut indices = std::collections::HashSet::new();
                let mut names = std::collections::HashSet::new();
                let size = entries.iter().try_fold(0u64, |sum, entry| {
                    if !indices.insert(entry.file_index)
                        || !names.insert(&entry.relative_path)
                        || (entry.is_dir && entry.size_bytes != 0)
                    {
                        return None;
                    }
                    sum.checked_add(entry.size_bytes)
                });
                if size != Some(total_bytes) || entries.is_empty() {
                    return Some(WireMessage::FileTransferResponse {
                        transfer_id,
                        accepted: false,
                        reason: Some("invalid transfer manifest".into()),
                        resume_offsets: Vec::new(),
                    });
                }
                let total_files = entries.iter().filter(|e| !e.is_dir).count() as u32;
                let now = now_unix_ms();
                let snapshot = TransferSnapshot {
                    transfer_id,
                    direction: TransferDirection::Incoming,
                    peer_device_id: from_peer,
                    peer_device_name: if sender_device_name.trim().is_empty() {
                        from_peer.to_hex()[..8].to_string()
                    } else {
                        sender_device_name
                    },
                    entries,
                    total_files,
                    completed_files: 0,
                    total_bytes,
                    transferred_bytes: 0,
                    bytes_per_sec: 0,
                    eta_secs: None,
                    current_file: None,
                    status: TransferStatus::Offered,
                    note,
                    save_dir: None,
                    saved_paths: Vec::new(),
                    error: None,
                    created_at_ms: if created_at_ms > 0 { created_at_ms } else { now },
                    updated_at_ms: now,
                };
                if !self.transfers.insert_incoming(snapshot.clone()) {
                    return None;
                }
                let _ = self.events.send(EngineEvent::FileTransferUpdated(snapshot));

                // Seamless Circle Quick-Save: auto-accept from trusted Circle devices when enabled!
                if self.transfers.auto_accept_from_circle() {
                    let eng = self.clone();
                    tokio::spawn(async move {
                        let _ = eng.accept_transfer(transfer_id, None).await;
                    });
                }
                None
            }
            WireMessage::FileTransferResponse {
                transfer_id,
                accepted,
                reason,
                resume_offsets,
            } => {
                if !self.transfers.get_snapshot(transfer_id).is_some_and(|s| {
                    s.peer_device_id == from_peer && s.direction == TransferDirection::Outgoing
                }) {
                    return None;
                }
                self.transfers.deliver_offer_response(
                    transfer_id,
                    OfferDecision {
                        accepted,
                        reason,
                        resume_offsets,
                    },
                );
                None
            }
            WireMessage::FileTransferCancel {
                transfer_id,
                reason,
            } => {
                if !self
                    .transfers
                    .get_snapshot(transfer_id)
                    .is_some_and(|s| s.peer_device_id == from_peer)
                {
                    return None;
                }
                if let Some((_, snap)) = self.transfers.mark_cancelled(transfer_id, reason) {
                    let _ = self.events.send(EngineEvent::FileTransferUpdated(snap));
                }
                None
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

fn collect_clipboard_dir_entries(
    dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<(String, PathBuf, bool)>,
) {
    out.push((rel_prefix.to_string(), dir.to_path_buf(), true));
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = read_dir.filter_map(|e| e.ok().map(|d| d.path())).collect();
    children.sort();
    for child in children {
        let Some(name_os) = child.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&child) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = format!("{rel_prefix}/{name}");
        if meta.is_dir() {
            collect_clipboard_dir_entries(&child, &rel, out);
        } else if meta.is_file() {
            out.push((rel, child, false));
        }
    }
}

#[cfg(test)]
mod transfer_recovery_tests {
    use super::*;
    use tempfile::tempdir;
    use unisync_protocol::TransferFileEntry;

    fn config(root: &Path, name: &str) -> EngineConfig {
        let mut cfg =
            EngineConfig::default_for(root.to_owned(), name.to_string(), PlatformKind::MacOs);
        cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.local_ref_threshold_bytes = 32;
        cfg.download_dir = root.join("downloads");
        cfg.auto_accept_file_transfers = false;
        cfg
    }

    async fn pair(a: &Arc<UniSyncEngine>, b: &Arc<UniSyncEngine>) {
        let pin = a
            .start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap();
        b.pair_with_pin(a.local_quic_addr(), &pin).await.unwrap();
    }

    #[tokio::test]
    async fn interrupted_prefix_and_lost_decision_and_ack() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let a = UniSyncEngine::start(config(src.path(), "sender"))
            .await
            .unwrap();
        let b = UniSyncEngine::start(config(dst.path(), "receiver"))
            .await
            .unwrap();
        pair(&a, &b).await;
        let peer = b.device_id();
        let id = Uuid::now_v7();
        let entry = TransferFileEntry {
            file_index: 0,
            relative_path: "file".into(),
            size_bytes: 6,
            is_dir: false,
            unix_mode: None,
            mime_type: None,
        };
        let offer = WireMessage::FileTransferOffer {
            transfer_id: id,
            sender_device_id: a.device_id(),
            sender_device_name: "sender".into(),
            entries: vec![entry],
            total_bytes: 6,
            note: None,
            created_at_ms: 1,
        };
        b.handle_trusted_message(a.device_id(), offer).await;
        // No outgoing observer is registered, so the initial decision is lost.
        b.accept_transfer(id, None).await.unwrap();
        assert!(matches!(
            a.query_transfer(peer, id, None).await.unwrap(),
            WireMessage::FileTransferResponse { accepted: true, .. }
        ));
        let link = a.transfer_link(peer).await.unwrap();
        let (mut send, mut recv) = a.open_bi_on_link(&link).await.unwrap();
        send.write_wire(&WireMessage::FileTransferStreamOpen {
            transfer_id: id,
            file_index: 0,
            start_offset: 0,
            expected_remaining_bytes: 6,
        })
        .await
        .unwrap();
        send.write_all(&3u32.to_be_bytes()).await.unwrap();
        send.write_all(b"abc").await.unwrap();
        send.finish().await;
        assert!(matches!(
            recv.read_wire().await.unwrap(),
            Some(WireMessage::FileTransferAck { ok: false, .. })
        ));
        a.connect_peer_quic(peer, b.local_quic_addr())
            .await
            .unwrap();
        assert!(matches!(
            a.query_transfer(peer, id, Some(0)).await.unwrap(),
            WireMessage::FileTransferCheckpoint {
                offset: 3,
                completed: false,
                ..
            }
        ));
        let path = src.path().join("file");
        std::fs::write(&path, b"abcdef").unwrap();
        let send_remaining = |offset| {
            let path = path.clone();
            let a = a.clone();
            async move {
                let link = a.transfer_link(peer).await.unwrap();
                let (mut send, mut recv) = a.open_bi_on_link(&link).await.unwrap();
                stream_send_file(
                    &mut send,
                    &mut recv,
                    id,
                    0,
                    &path,
                    offset,
                    &Default::default(),
                    |_| {},
                )
                .await
            }
        };
        // A valid suffix cannot conceal a damaged local prefix.
        std::fs::write(
            dst.path()
                .join("downloads")
                .join(format!(".unisync-part-{id}-0.tmp")),
            b"xxx",
        )
        .unwrap();
        assert!(send_remaining(3).await.unwrap_err().contains("integrity"));
        assert!(!dst.path().join("downloads/file").exists());
        std::fs::write(
            dst.path()
                .join("downloads")
                .join(format!(".unisync-part-{id}-0.tmp")),
            b"abc",
        )
        .unwrap();
        let mut snapshot = b.get_transfer(id).unwrap();
        snapshot.direction = TransferDirection::Outgoing;
        snapshot.peer_device_id = peer;
        snapshot.status = TransferStatus::Offered;
        let entries = snapshot.entries.clone();
        let (tx, rx) = oneshot::channel();
        let flag = a
            .transfers
            .insert_outgoing(snapshot, HashMap::from([(0, path)]), tx);
        // Trigger the worker's real retry loop with an obsolete offset. The receiver
        // reports the durable prefix, and the worker hashes it before resuming.
        a.transfers.deliver_offer_response(
            id,
            OfferDecision {
                accepted: true,
                reason: None,
                resume_offsets: vec![unisync_protocol::TransferResumeOffset {
                    file_index: 0,
                    byte_offset: 1,
                }],
            },
        );
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            a.run_outgoing_transfer_worker(id, peer, entries, flag, rx),
        )
        .await
        .unwrap();
        assert_eq!(
            a.get_transfer(id).unwrap().status,
            TransferStatus::Completed
        );
        // The sender can recover a lost final ACK without replaying a completed file.
        assert!(matches!(
            a.query_transfer(peer, id, Some(0)).await.unwrap(),
            WireMessage::FileTransferCheckpoint {
                offset: 6,
                completed: true,
                ..
            }
        ));
        assert_eq!(
            std::fs::read(dst.path().join("downloads/file")).unwrap(),
            b"abcdef"
        );
        assert_eq!(b.get_transfer(id).unwrap().completed_files, 1);
        let next = Uuid::now_v7();
        let mut incoming = b.get_transfer(id).unwrap();
        incoming.transfer_id = next;
        incoming.entries[0].relative_path = "second".into();
        incoming.status = TransferStatus::Offered;
        incoming.completed_files = 0;
        incoming.saved_paths.clear();
        b.transfers.insert_incoming(incoming.clone());
        b.accept_transfer(next, None).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        incoming.direction = TransferDirection::Outgoing;
        incoming.peer_device_id = peer;
        let entries = incoming.entries.clone();
        let (tx, rx) = oneshot::channel();
        let flag = a.transfers.insert_outgoing(
            incoming,
            HashMap::from([(0, src.path().join("file"))]),
            tx,
        );
        tokio::time::timeout(
            std::time::Duration::from_secs(12),
            a.run_outgoing_transfer_worker(next, peer, entries, flag, rx),
        )
        .await
        .unwrap();
        assert_eq!(
            a.get_transfer(next).unwrap().status,
            TransferStatus::Completed
        );
        assert_eq!(
            std::fs::read(dst.path().join("downloads/second")).unwrap(),
            b"abcdef"
        );
    }

    #[tokio::test]
    async fn stage_complete_bundle_and_reject_changed_reference() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let a = UniSyncEngine::start(config(src.path(), "origin"))
            .await
            .unwrap();
        let b = UniSyncEngine::start(config(dst.path(), "recipient"))
            .await
            .unwrap();
        pair(&a, &b).await;
        let dir = src.path().join("bundle");
        std::fs::create_dir_all(dir.join("nested/empty")).unwrap();
        let standalone = src.path().join("outside");
        std::fs::write(&standalone, [3; 90]).unwrap();
        std::fs::write(dir.join("first"), [1; 64]).unwrap();
        std::fs::write(dir.join("nested/second"), [2; 80]).unwrap();
        let missing_peer = DeviceId::from_ed25519_pub(&[7; 32]);
        let outcomes = a
            .send_files_with_results(
                vec![missing_peer, b.device_id()],
                vec![standalone.clone()],
                None,
            )
            .await;
        assert_eq!(outcomes[0].0, missing_peer);
        assert!(outcomes[0].1.is_err());
        assert_eq!(outcomes[1].0, b.device_id());
        assert!(outcomes[1].1.is_ok());
        let record = a
            .capture_local_files(vec![dir.clone(), standalone], &Default::default())
            .await
            .unwrap()
            .unwrap();
        b.storage
            .insert_or_merge_paste(&record, &[], false)
            .unwrap();
        let roots = b
            .stage_file_bundle(&record, &dst.path().join("stage"))
            .await
            .unwrap();
        assert_eq!(roots.len(), 2);
        assert!(roots[0].join("nested/empty").is_dir());
        assert_eq!(std::fs::read(roots[0].join("first")).unwrap(), [1; 64]);
        assert_eq!(
            std::fs::read(roots[0].join("nested/second")).unwrap(),
            [2; 80]
        );
        assert_eq!(std::fs::read(&roots[1]).unwrap(), [3; 90]);
        let mut wrong = [1; 64];
        wrong[0] = 9;
        std::fs::write(dir.join("first"), wrong).unwrap();
        let hash = *blake3::hash(&[1; 64]).as_bytes();
        assert!(a
            .blob_store
            .read_chunk(&hash, Some(&dir.join("first")), 0, 64)
            .is_err());
        // A verified recipient now supplies the original bytes.
        let out = src.path().join("recovered");
        a.pull_remote_blob_to_path(record.id, hash, 64, Some(b.device_id()), &out)
            .await
            .unwrap();
        assert_eq!(std::fs::read(out).unwrap(), [1; 64]);
        assert!(a
            .pull_remote_blob(record.id, hash, u64::MAX, None)
            .await
            .is_err());
    }
}
