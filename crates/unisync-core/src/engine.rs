mod replication;
use crate::backup::{export_encrypted_backup, import_encrypted_backup, BackupArchive, BackupBlob, BackupError};
use crate::blob_store::{BlobError, BlobStore, ChunkAssembler, FileChunkAssembler};
use crate::circle::{ChainMerge, CircleError, CircleManager, KeyApply, KeyStatus, ReplayOp};
use crate::clock::{now_unix_ms, HlcClock};
use crate::crypto::{
    chacha_open, chacha_seal, hkdf_sha256_32, CryptoError, DeviceIdentity, PlatformSecretVault,
};
#[cfg(feature = "iroh-transport")]
use crate::iroh_transport::{write_iroh_message, IrohTransport};
use crate::network::{
    enumerate_ranked_endpoints, write_wire_message, DiscoveredPeer,
    MdnsDiscovery, NetworkError, QuicTransport, DEFAULT_QUIC_PORT, UNISYNC_PAIR_ALPN,
};
use crate::pairing::{
    generate_pin6, generate_qr_secret, AcceptorSessionEntry, PairingError, PairingGuard,
    PairingInitiatorSession, PAIRING_REPLAY_GRACE_MS,
};
use crate::policy::{
    classify_text, evaluate_capture_policy, CaptureDecision, ClipboardProbe, PrivacyPolicyConfig,
};
use crate::relay_client::RelayClient;
use crate::storage::{
    InsertOutcome, PairingReceipt, SearchFilter, Storage, StorageError, TaskKind,
};
use crate::transfer::{
    collect_transfer_entries, compute_speed_and_eta, stream_recv_file, stream_send_file,
    FileTransferStore, OfferDecision, PeerRecvStream, PeerSendStream, TransferDirection,
    TransferSnapshot, TransferStatus,
};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;
use thiserror::Error;
use tokio::sync::{broadcast, oneshot, Notify, RwLock as AsyncRwLock};
use tracing::{debug, info, warn};
use unisync_protocol::{
    validate_relative_path, BlobRef, CircleEpoch, CircleId, CircleKeyGrant, DeviceId,
    DeviceProfile, EndpointAddr, FileEntry, PairingCancel, PairingIntent, PairingMessage,
    PairingMode, PairingOffer, PairingProof, PasteMutation, PasteRecord, PasteRepresentation,
    PasteType, PlatformKind, QrPairingPayload, SharingScope, TransportTier, WireMessage,
    DEFAULT_LOCAL_REF_THRESHOLD_BYTES, DEFAULT_WAN_MAX_FILE_BYTES, FILE_CHUNK_SIZE,
    PROTOCOL_VERSION, UNISYNC_ALPN,
};
use uuid::Uuid;

#[path = "connectivity.rs"]
mod connectivity;
pub use connectivity::PeerDiagnostics;
use connectivity::Connectivity;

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
    RemoteHistoryUpdated(PasteRecord),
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
    PeerDiscoveryChanged,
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

/// Result of [`UniSyncEngine::reconcile_circle_with_peer`].
#[derive(Debug, Clone)]
pub struct CircleReconcileOutcome {
    /// `None` when a reconcile with this peer was already in flight (skipped).
    pub merge: Option<ChainMerge>,
    pub key_status: KeyStatus,
    pub circle_id: CircleId,
    pub epoch: u64,
    /// Epochs this device re-signed from an orphaned branch (sticky revokes / own re-adds).
    pub replayed_epochs: usize,
    /// The adopted head explicitly revoked this device (it reset to a fresh solo circle).
    pub self_revoked: bool,
    /// Live sessions closed because the new head no longer authorizes them.
    pub sessions_closed: usize,
}

/// One dialable pairing route; every route of an attempt shares one replay-safe session.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PairCandidate {
    Direct(SocketAddr),
    #[cfg_attr(not(feature = "iroh-transport"), allow(dead_code))]
    Iroh(String),
}

struct ReconcileInflight<'a> {
    set: &'a Mutex<HashSet<DeviceId>>,
    peer: DeviceId,
}

impl<'a> ReconcileInflight<'a> {
    fn acquire(set: &'a Mutex<HashSet<DeviceId>>, peer: DeviceId) -> Option<Self> {
        if set.lock().expect("reconcile lock").insert(peer) {
            Some(Self { set, peer })
        } else {
            None
        }
    }
}

impl Drop for ReconcileInflight<'_> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.set.lock() {
            s.remove(&self.peer);
        }
    }
}

struct PairingJoin {
    circle: CircleManager,
    peer: DeviceProfile,
    message: PairingMessage,
    send: PeerSendStream,
    recv: PeerRecvStream,
    _connection: Box<dyn std::any::Any + Send>,
}

#[derive(Clone)]
struct ActivePeerLink {
    session: Uuid,
    initiator: DeviceId,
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
    iroh: RwLock<Option<Arc<IrohTransport>>>,
    mdns: Mutex<Option<MdnsDiscovery>>,
    relay: RwLock<Option<RelayClient>>,
    pairing_guard: Mutex<PairingGuard>,
    pending_pairing: Mutex<Option<PendingAcceptorSecret>>,
    pairing_sessions: Mutex<()>,
    reconcile_inflight: Mutex<HashSet<DeviceId>>,
    peer_links: AsyncRwLock<HashMap<DeviceId, ActivePeerLink>>,
    connectivity: Connectivity,
    replica_pages: Mutex<HashMap<DeviceId, String>>,
    replica_wake: Notify,
    legacy_replica_peers: Mutex<HashSet<DeviceId>>,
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

        let clock = storage.restored_clock(device_id)?;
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
                    quic.local_addr(),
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
            iroh: RwLock::new(iroh),
            mdns: Mutex::new(None),
            relay: RwLock::new(relay),
            pairing_guard: Mutex::new(PairingGuard::new()),
            pending_pairing: Mutex::new(None),
            pairing_sessions: Mutex::new(()),
            reconcile_inflight: Mutex::new(HashSet::new()),
            peer_links: AsyncRwLock::new(HashMap::new()),
            connectivity: Connectivity::default(),
            replica_pages: Mutex::new(HashMap::new()),
            replica_wake: Notify::new(),
            legacy_replica_peers: Mutex::new(HashSet::new()),
            transfers,
            events,
            shutdown_tx,
        });

        engine.expire_pairing_sessions(now_unix_ms()).await?;
        engine.start_connectivity();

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

        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = tick.tick() => {
                            if let Err(e) = eng.expire_pairing_sessions(now_unix_ms()).await {
                                warn!("could not expire pairing sessions: {e}");
                            }
                            eng.retry_pairing_receipts().await;
                            eng.retry_orphaned_admission().await;
                        }
                    }
                }
            });
        }

        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = tick.tick() => eng.deliver_replica_pages().await,
                        _ = eng.replica_wake.notified() => eng.deliver_replica_pages().await,
                    }
                }
            });
        }
        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = tick.tick() => eng.exchange_mailboxes().await,
                    }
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
            self.iroh.read().expect("iroh lock").as_ref().map(|i| i.node_id_string())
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
            self.quic.local_addr(),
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
            .filter(|link| !link.is_closed())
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
        self.connectivity.stopped.store(true, Ordering::Release);
        let _ = self.shutdown_tx.send(());
        #[cfg(feature = "iroh-transport")]
        if let Some(transport) = self.iroh.write().expect("iroh lock").take() {
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move { transport.endpoint().close().await; });
            }
        }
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
        let _sessions = self.pairing_sessions.lock().expect("pairing sessions lock");
        self.pairing_guard
            .lock()
            .expect("guard lock")
            .issue_new_credential()?;

        let expires_at_ms = now_unix_ms()
            .saturating_add(ttl_secs.saturating_mul(1000))
            .min(i64::MAX as u64 - PAIRING_REPLAY_GRACE_MS);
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
        self.run_pairing_candidates(
            PairingMode::Pin6,
            pin.as_bytes(),
            vec![PairCandidate::Direct(addr)],
            std::time::Duration::from_secs(15),
        )
        .await
    }

    /// Pairs using a direct `ip:port`, a `hostname:port` (every resolved address is tried),
    /// or a bare `iroh` NodeId. All dialable alternatives (resolved addresses, mDNS-discovered
    /// endpoints of the same device, then `fallback_iroh_node_id`) share ONE SPAKE2 session, so
    /// falling back after a partial handshake replays the same frames instead of burning the
    /// single-use PIN.
    pub async fn pair_with_pin_auto(
        self: &Arc<Self>,
        target: &str,
        pin: &str,
        fallback_iroh_node_id: Option<&str>,
    ) -> Result<DeviceProfile, EngineError> {
        let trimmed = target.trim();
        let mut seeds: Vec<SocketAddr> = Vec::new();
        let mut iroh_target = fallback_iroh_node_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Ok(sock) = trimmed.parse::<SocketAddr>() {
            seeds.push(sock);
        } else if let Some((host, port)) = split_host_port(trimmed) {
            if let Ok(Ok(addrs)) = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                tokio::net::lookup_host((host, port)),
            )
            .await
            {
                seeds.extend(addrs);
            }
            if seeds.is_empty() && iroh_target.is_none() {
                return Err(NetworkError::Quic(format!("could not resolve {trimmed}")).into());
            }
        } else {
            // Bare iroh NodeId is the primary target.
            iroh_target = Some(trimmed.to_string());
        }
        let candidates = self.build_pair_candidates(&seeds, None, iroh_target);
        if candidates.is_empty() {
            return Err(NetworkError::Quic(format!(
                "no dialable address for {trimmed} (address family not supported by local socket)"
            ))
            .into());
        }
        self.run_pairing_candidates(
            PairingMode::Pin6,
            pin.as_bytes(),
            candidates,
            std::time::Duration::from_secs(3),
        )
        .await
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
            self.run_pairing_candidates(
                PairingMode::Pin6,
                pin.as_bytes(),
                vec![PairCandidate::Iroh(node_id.trim().to_string())],
                std::time::Duration::from_secs(3),
            )
            .await
        }
        #[cfg(not(feature = "iroh-transport"))]
        {
            let _ = (node_id, pin);
            Err(EngineError::State("iroh transport feature is disabled".into()))
        }
    }

    /// Parses a `unisync://pair/v1/...` QR URI, dials every dialable endpoint (filtered to
    /// address families the local socket supports, plus mDNS-discovered alternatives of the
    /// same device), falling back to Tier 3 `iroh`, all within one replay-safe SPAKE2 session.
    pub async fn pair_with_qr_uri(
        self: &Arc<Self>,
        uri: &str,
    ) -> Result<DeviceProfile, EngineError> {
        let payload = QrPairingPayload::from_uri(uri)?;
        if now_unix_ms() > payload.expires_at_ms {
            return Err(PairingError::CredentialConsumed.into());
        }
        let seeds: Vec<SocketAddr> = payload
            .endpoints
            .iter()
            .filter_map(|ep| ep.ip.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, ep.port)))
            .collect();
        let candidates =
            self.build_pair_candidates(&seeds, Some(payload.device_id), payload.iroh_node_id.clone());
        if candidates.is_empty() {
            return Err(EngineError::State("no reachable endpoint in QR code".into()));
        }
        self.run_pairing_candidates(
            PairingMode::QrSecret,
            &payload.pake_secret,
            candidates,
            std::time::Duration::from_secs(3),
        )
        .await
    }

    fn dialable(&self, addr: &SocketAddr) -> bool {
        self.quic.local_addr().is_ipv6() || addr.is_ipv4()
    }

    /// Ordered, de-duplicated, family-filtered candidate list: seeds first, then every other
    /// discovered endpoint of a device that owns a seed (or of `device`), then iroh.
    fn build_pair_candidates(
        &self,
        seeds: &[SocketAddr],
        device: Option<DeviceId>,
        iroh_node_id: Option<String>,
    ) -> Vec<PairCandidate> {
        let mut direct: Vec<SocketAddr> = seeds.to_vec();
        {
            for peer in self.discovered_peers() {
                let eps = &peer.endpoints;
                let owns_seed = eps.iter().any(|e| {
                    seeds
                        .iter()
                        .any(|s| e.port == s.port() && e.ip.parse::<IpAddr>().ok() == Some(s.ip()))
                });
                if device == Some(peer.device_id) || owns_seed {
                    for e in eps {
                        if let Ok(ip) = e.ip.parse::<IpAddr>() {
                            direct.push(SocketAddr::new(ip, e.port));
                        }
                    }
                }
            }
        }
        let mut out: Vec<PairCandidate> = Vec::new();
        for addr in direct {
            let cand = PairCandidate::Direct(addr);
            if self.dialable(&addr) && !out.contains(&cand) {
                out.push(cand);
            }
        }
        #[cfg(feature = "iroh-transport")]
        if self.iroh.read().expect("iroh lock").is_some() {
            if let Some(node) = iroh_node_id.filter(|n| !n.is_empty()) {
                out.push(PairCandidate::Iroh(node));
            }
        }
        #[cfg(not(feature = "iroh-transport"))]
        let _ = iroh_node_id;
        out
    }

    /// Runs one SPAKE2 session across `candidates`. A candidate failing on a network error moves
    /// on to the next one, replaying the identical Intent/Proof (the acceptor serves its cached
    /// Offer/Commit), so a commit lost on direct QUIC is recovered over iroh or another address
    /// without a second credential attempt. If the acceptor already engaged the credential, a
    /// second, more patient pass is made before giving up.
    async fn run_pairing_candidates(
        self: &Arc<Self>,
        mode: PairingMode,
        secret: &[u8],
        candidates: Vec<PairCandidate>,
        direct_timeout: std::time::Duration,
    ) -> Result<DeviceProfile, EngineError> {
        let session = Mutex::new(PairingInitiatorSession::start(
            self.identity.clone(),
            self.local_profile(),
            mode,
            secret,
        ));
        let mut last_err: Option<EngineError> = None;
        for pass in 0..2u32 {
            if pass == 1 && !session.lock().expect("pairing session lock").credential_engaged() {
                break;
            }
            for cand in &candidates {
                let limit = match cand {
                    PairCandidate::Direct(_) if pass == 0 => direct_timeout,
                    PairCandidate::Direct(_) => direct_timeout.max(std::time::Duration::from_secs(10)),
                    PairCandidate::Iroh(_) if pass == 0 => std::time::Duration::from_secs(20),
                    PairCandidate::Iroh(_) => std::time::Duration::from_secs(30),
                };
                match tokio::time::timeout(limit, self.attempt_pairing_candidate(&session, cand)).await
                {
                    Ok(Ok(joined)) => {
                        return self.finalize_pairing_join(joined, cand).await;
                    }
                    Ok(Err(e)) if is_retryable_pairing_error(&e) => {
                        debug!("pairing via {cand:?} failed, trying next route: {e}");
                        last_err = Some(e);
                    }
                    Ok(Err(e)) => return Err(e),
                    Err(_) => {
                        last_err = Some(
                            NetworkError::Quic(format!("pairing via {cand:?} timed out")).into(),
                        );
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| EngineError::State("no pairing route available".into())))
    }

    async fn attempt_pairing_candidate(
        self: &Arc<Self>,
        session: &Mutex<PairingInitiatorSession>,
        cand: &PairCandidate,
    ) -> Result<PairingJoin, EngineError> {
        // Keep the connection alive for the lifetime of the attempt.
        let (mut send, mut recv, connection): (PeerSendStream, PeerRecvStream, Box<dyn std::any::Any + Send>) =
            match cand {
                PairCandidate::Direct(addr) => {
                    let conn = self.quic.connect_for_pairing(*addr).await?;
                    let (s, r) = conn
                        .open_bi()
                        .await
                        .map_err(|e| NetworkError::Quic(e.to_string()))?;
                    (PeerSendStream::Quic(s), PeerRecvStream::Quic(r), Box::new(conn))
                }
                #[cfg(feature = "iroh-transport")]
                PairCandidate::Iroh(node_id) => {
                    let iroh = self
                        .iroh.read().expect("iroh lock").clone()
                        .ok_or_else(|| EngineError::State("iroh P2P transport is not enabled".into()))?;
                    let conn = iroh.connect_for_pairing(node_id).await?;
                    let (s, r) = conn
                        .open_bi()
                        .await
                        .map_err(|e| NetworkError::Quic(e.to_string()))?;
                    (PeerSendStream::Iroh(s), PeerRecvStream::Iroh(r), Box::new(conn))
                }
                #[cfg(not(feature = "iroh-transport"))]
                PairCandidate::Iroh(_) => {
                    return Err(EngineError::State("iroh transport feature is disabled".into()))
                }
            };

        let intent = session.lock().expect("pairing session lock").intent().clone();
        send.write_wire(&WireMessage::Pairing(PairingMessage::Intent(intent)))
            .await?;
        let offer = match recv.read_wire().await? {
            Some(WireMessage::Pairing(PairingMessage::Offer(o))) => o,
            Some(WireMessage::Pairing(PairingMessage::Cancel(c))) => {
                return Err(PairingError::Spake2(c.reason).into());
            }
            Some(_) => return Err(PairingError::Spake2("unexpected response to Intent".into()).into()),
            None => return Err(NetworkError::Quic("pairing stream closed before Offer".into()).into()),
        };
        let proof = session
            .lock()
            .expect("pairing session lock")
            .handle_offer(&offer)?;
        send.write_wire(&WireMessage::Pairing(PairingMessage::Proof(proof)))
            .await?;
        let commit = match recv.read_wire().await? {
            Some(WireMessage::Pairing(PairingMessage::Commit(c))) => c,
            Some(WireMessage::Pairing(PairingMessage::Cancel(c))) => {
                return Err(PairingError::Spake2(c.reason).into());
            }
            Some(_) => return Err(PairingError::Spake2("unexpected response to Proof".into()).into()),
            None => return Err(NetworkError::Quic("pairing stream closed before Commit".into()).into()),
        };
        let (joined, peer, joined_message) = {
            let guard = session.lock().expect("pairing session lock");
            let (joined, peer) = guard.handle_commit(&commit)?;
            (joined, peer, guard.joined_message()?)
        };
        Ok(PairingJoin {
            circle: joined,
            peer,
            message: joined_message,
            send,
            recv,
            _connection: connection,
        })
    }

    /// Installs the joined circle before acknowledging the commit, then reconnects as a member.
    async fn finalize_pairing_join(
        self: &Arc<Self>,
        join: PairingJoin,
        via: &PairCandidate,
    ) -> Result<DeviceProfile, EngineError> {
        let PairingJoin {
            circle: joined,
            peer: peer_profile,
            message: joined_message,
            mut send,
            mut recv,
            _connection,
        } = join;
        let circle_id = joined.circle_id();
        let epoch = joined.current_epoch();
        let member_count = joined.active_members().len();
        let receipt = PairingReceipt {
            peer: peer_profile.device_id,
            circle: circle_id,
            expires_at_ms: now_unix_ms().saturating_add(PAIRING_REPLAY_GRACE_MS),
            message: joined_message,
        };
        {
            let _sessions = self.pairing_sessions.lock().expect("pairing sessions lock");
            let mut guard = self.circle.write().expect("circle lock");
            self.storage
                .save_join_with_receipt(joined.snapshot(), &receipt)?;
            *guard = Some(joined);
            *self.pending_pairing.lock().expect("pairing lock") = None;
        }
        let message = WireMessage::Pairing(receipt.message.clone());
        // Confirmation is retried on trusted links if this pairing stream closes.
        let _ = tokio::time::timeout(std::time::Duration::from_millis(750), async {
            send.write_wire(&message).await?;
            if let Some(WireMessage::Pairing(reply)) = recv.read_wire().await? {
                if reply == receipt.message {
                    let _ = self.storage.delete_join_receipt(&receipt);
                }
            }
            Ok::<_, NetworkError>(())
        })
        .await;
        send.finish().await;
        self.enforce_live_membership().await;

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

        if let PairCandidate::Direct(address) = via {
            self.remember_pairing_address(circle_id, peer_profile.device_id, *address);
        }
        // Pairing is already durable. A slow first sync must not invalidate the credential.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.ensure_connected(peer_profile.device_id)).await;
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

        let inline_bytes = plain_text.len()
            .saturating_add(html.as_ref().map_or(0, String::len))
            .saturating_add(rtf.as_ref().map_or(0, Vec::len));
        if inline_bytes > unisync_protocol::DEFAULT_MAX_INLINE_BYTES {
            return Err(EngineError::State("clipboard text payload exceeds limit".into()));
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
        let content_hash = crate::storage::text_content_hash(
            &text_bytes,
            reps.iter().filter_map(|rep| rep.inline_data.as_deref().map(|bytes| (rep.rep_type, bytes))),
        );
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
        let scope = match decision {
            CaptureDecision::CaptureAll => SharingScope::Circle,
            CaptureDecision::CaptureSkippingApplePeers => SharingScope::NonApple,
            CaptureDecision::CaptureLocalOnly | CaptureDecision::Ignore { .. } => SharingScope::Local,
        };
        let outcome = self.storage.insert_scoped_paste(&rec, local_refs, true, scope)?;
        let saved = match outcome {
            InsertOutcome::Inserted(r) | InsertOutcome::PromotedExisting(r) => r,
            InsertOutcome::SuppressedDuplicateImage | InsertOutcome::IgnoredOlderThanExisting => {
                return Ok(None);
            }
        };

        let _ = self.events.send(EngineEvent::LocalPasteCaptured(saved.clone()));

        self.publish_live_replica(saved.id).await;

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
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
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
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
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
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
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
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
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
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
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
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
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
            self.replica_wake.notify_one();
            return Ok(true);
        }
        let mutation = PasteMutation::Restore {
            item_id,
            hlc: self.clock.tick(),
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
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
        // Sign on a copy; install only after the new epoch + rotated key are durably persisted.
        let (signed_epoch, circle_id, member_count) = {
            let mut guard = self.circle.write().expect("circle lock");
            let current = guard
                .as_ref()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            let mut next = current.clone();
            let (ep, _secret) = next.revoke_member(&self.identity, target, reason)?;
            self.storage.save_circle_snapshot(next.snapshot())?;
            let info = (ep, next.circle_id(), next.active_members().len());
            *guard = Some(next);
            info
        };

        self.notify_revocation(target, signed_epoch, circle_id, member_count)
            .await;
        Ok(())
    }

    async fn notify_revocation(
        self: &Arc<Self>,
        target: DeviceId,
        signed_epoch: CircleEpoch,
        circle_id: CircleId,
        member_count: usize,
    ) {
        // Notify the revoked peer of the signed revocation epoch (WITHOUT the new epoch secret!)
        // so it cleanly resets its UI to solo mode, then immediately sever every session the
        // new head no longer authorizes.
        let target_link = self.peer_links.read().await.get(&target).cloned();
        if let Some(link) = target_link {
            self.send_and_await_delivery(
                &link,
                &WireMessage::CircleUpdate(signed_epoch.clone()),
                std::time::Duration::from_secs(2),
            )
            .await;
        }
        self.enforce_live_membership().await;

        let epoch_num = signed_epoch.body.epoch;
        self.broadcast_wire_message(&WireMessage::CircleUpdate(signed_epoch), false)
            .await;
        self.send_current_key_to_live_members().await;

        let _ = self.events.send(EngineEvent::CircleUpdated {
            circle_id,
            epoch: epoch_num,
            member_count,
        });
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
        if !self.local_circle_membership_is_active() {
            send.finish().await;
            return;
        }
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
    /// and starts acknowledged clipboard catch-up.
    pub async fn connect_peer_quic(
        self: &Arc<Self>,
        peer_id: DeviceId,
        addr: SocketAddr,
    ) -> Result<(), EngineError> {
        let peer = self.member_profile(peer_id)?;
        let conn = self.quic.connect_trusted_peer(addr, peer.ed25519_pub).await?;
        let link = ActivePeerLink {
            device_id: peer_id, initiator: self.device_id(), session: Uuid::new_v4(),
            tier: connectivity::route_tier(addr.ip()), quic: Some(conn),
            #[cfg(feature = "iroh-transport")]
            iroh: None,
        };
        self.establish_session(link, Some(addr)).await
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
        if self.member_profile(peer_id).map(|m| m.ed25519_pub).ok() != Some(peer_pub) {
            conn.close(4u32.into(), b"untrusted peer");
            return;
        }
        let link = ActivePeerLink {
            device_id: peer_id, initiator: peer_id, session: Uuid::nil(),
            tier: connectivity::route_tier(conn.remote_address().ip()), quic: Some(conn),
            #[cfg(feature = "iroh-transport")]
            iroh: None,
        };
        if let Err(error) = self.establish_session(link, None).await {
            self.record_connect_error(peer_id, &error);
        }
    }

    async fn handle_incoming_pairing_quic(self: &Arc<Self>, conn: quinn::Connection) {
        let Ok((send, recv)) = conn.accept_bi().await else {
            return;
        };
        self.serve_pairing_stream(PeerSendStream::Quic(send), PeerRecvStream::Quic(recv))
            .await;
    }

    fn decode_pairing_entry(
        &self,
        id: &[u8; 16],
        bytes: &[u8],
    ) -> Result<AcceptorSessionEntry, EngineError> {
        let key = hkdf_sha256_32(
            id,
            self.identity.db_master_key(),
            b"unisync-pairing-journal-v1",
        )?;
        let plaintext = zeroize::Zeroizing::new(chacha_open(&key, id, bytes)?);
        ciborium::from_reader(plaintext.as_slice())
            .map_err(|e| StorageError::Cbor(e.to_string()).into())
    }

    fn persist_pairing_entry(
        &self,
        id: &[u8; 16],
        entry: &AcceptorSessionEntry,
        next: Option<&CircleManager>,
    ) -> Result<(), EngineError> {
        let sealed = self.seal_pairing_entry(id, entry)?;
        self.storage.save_acceptor_session(
            id,
            &entry.initiator,
            entry.deadline(),
            &sealed,
            next.map(CircleManager::snapshot),
        )?;
        Ok(())
    }

    fn seal_pairing_entry(
        &self,
        id: &[u8; 16],
        entry: &AcceptorSessionEntry,
    ) -> Result<Vec<u8>, EngineError> {
        let key = hkdf_sha256_32(
            id,
            self.identity.db_master_key(),
            b"unisync-pairing-journal-v1",
        )?;
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        ciborium::into_writer(entry, &mut *bytes).map_err(|e| StorageError::Cbor(e.to_string()))?;
        Ok(chacha_seal(&key, id, bytes.as_slice())?)
    }

    fn pairing_offer(&self, intent: &PairingIntent) -> Result<PairingOffer, EngineError> {
        let _sessions = self.pairing_sessions.lock().expect("pairing sessions lock");
        let circle = self.circle.read().expect("circle lock");
        let circle = circle
            .as_ref()
            .ok_or_else(|| EngineError::State("missing local circle".into()))?;
        let now = now_unix_ms();
        if let Some(bytes) = self.storage.acceptor_session(&intent.session_id)? {
            return Ok(self
                .decode_pairing_entry(&intent.session_id, &bytes)?
                .offer(now, circle, intent)?);
        }
        let mut pending = self.pending_pairing.lock().expect("pairing lock");
        let secret = pending
            .as_ref()
            .filter(|p| now < p.expires_at_ms)
            .ok_or(PairingError::CredentialConsumed)?;
        let mut guard = self.pairing_guard.lock().expect("guard lock");
        let entry = AcceptorSessionEntry::create(
            circle.circle_id(),
            secret.expires_at_ms,
            &self.identity,
            self.local_profile(),
            secret.mode,
            &secret.secret_bytes,
            &mut guard,
            intent,
        )?;
        let offer = entry.offer(now, circle, intent)?;
        self.persist_pairing_entry(&intent.session_id, &entry, None)?;
        *pending = None;
        Ok(offer)
    }

    fn pairing_commit(
        &self,
        proof: &PairingProof,
    ) -> Result<
        (
            unisync_protocol::PairingCommit,
            Option<(CircleEpoch, DeviceProfile, usize)>,
        ),
        EngineError,
    > {
        let _sessions = self.pairing_sessions.lock().expect("pairing sessions lock");
        let bytes = self
            .storage
            .acceptor_session(&proof.session_id)?
            .ok_or(PairingError::SessionMismatch)?;
        let mut entry = self.decode_pairing_entry(&proof.session_id, &bytes)?;
        let mut guard = self.circle.write().expect("circle lock");
        let circle = guard
            .as_ref()
            .ok_or_else(|| EngineError::State("missing local circle".into()))?;
        let mut credential = self.pairing_guard.lock().expect("guard lock");
        let (commit, next) = match entry.proof(
            now_unix_ms(),
            &self.identity,
            circle,
            proof,
            &mut credential,
        ) {
            Ok(outcome) => outcome,
            Err(e) => {
                if entry.failed() {
                    self.persist_pairing_entry(&proof.session_id, &entry, None)?;
                }
                return Err(e.into());
            }
        };
        let info = if let Some((next, peer)) = next {
            // A second credential must not replace an admission that still awaits confirmation.
            if self
                .admission_sessions(circle, &peer.device_id)?
                .iter()
                .any(|(_, entry)| entry.awaiting_join())
            {
                return Err(PairingError::CredentialConsumed.into());
            }
            let info = (
                next.snapshot().latest_epoch.clone(),
                peer,
                next.active_members().len(),
            );
            self.persist_pairing_entry(&proof.session_id, &entry, Some(&next))?;
            *guard = Some(next);
            credential.record_success();
            Some(info)
        } else {
            None
        };
        Ok((commit, info))
    }

    fn admission_sessions(
        &self,
        circle: &CircleManager,
        target: &DeviceId,
    ) -> Result<Vec<([u8; 16], AcceptorSessionEntry)>, EngineError> {
        let mut sessions = Vec::new();
        for (id, bytes) in self.storage.acceptor_sessions_for(target)? {
            let entry = self.decode_pairing_entry(&id, &bytes)?;
            if entry.is_committed() && entry.is_current(circle) {
                sessions.push((id, entry));
            }
        }
        Ok(sessions)
    }

    fn confirm_pairing_join(
        &self,
        session_id: &[u8; 16],
        tag: &[u8; 32],
    ) -> Result<bool, EngineError> {
        let _sessions = self.pairing_sessions.lock().expect("pairing sessions lock");
        let Some(bytes) = self.storage.acceptor_session(session_id)? else {
            return Ok(false);
        };
        let mut entry = self.decode_pairing_entry(session_id, &bytes)?;
        let circle = self.circle.read().expect("circle lock");
        let Some(circle) = circle.as_ref() else {
            return Ok(false);
        };
        if !entry.confirm(now_unix_ms(), circle, tag) {
            return Ok(false);
        }
        self.persist_pairing_entry(session_id, &entry, None)?;
        Ok(true)
    }

    async fn expire_pairing_sessions(self: &Arc<Self>, now: u64) -> Result<(), EngineError> {
        for id in self.storage.expired_acceptor_session_ids(now)? {
            let revoked = {
                let _sessions = self.pairing_sessions.lock().expect("pairing sessions lock");
                let Some(bytes) = self.storage.acceptor_session(&id)? else {
                    continue;
                };
                let entry = self.decode_pairing_entry(&id, &bytes)?;
                if entry.deadline() > now {
                    continue;
                }
                let mut guard = self.circle.write().expect("circle lock");
                let circle = guard
                    .as_ref()
                    .ok_or_else(|| EngineError::State("missing local circle".into()))?;
                if entry.awaiting_join()
                    && entry.is_current(circle)
                    && circle.is_active_member(&self.device_id())
                {
                    let mut next = circle.clone();
                    let (epoch, _) = next.revoke_member(
                        &self.identity,
                        entry.initiator,
                        "pairing confirmation expired",
                    )?;
                    self.storage
                        .delete_acceptor_session(&id, Some(next.snapshot()))?;
                    let info = (
                        entry.initiator,
                        epoch,
                        next.circle_id(),
                        next.active_members().len(),
                    );
                    *guard = Some(next);
                    Some(info)
                } else {
                    self.storage.delete_acceptor_session(&id, None)?;
                    None
                }
            };
            if let Some((target, epoch, circle_id, member_count)) = revoked {
                self.notify_revocation(target, epoch, circle_id, member_count)
                    .await;
            }
        }
        Ok(())
    }

    async fn retry_orphaned_admission(self: &Arc<Self>) {
        let Ok((circle_id, _)) = self.circle_id_and_epoch() else {
            return;
        };
        if let Ok(Some(sponsor)) = self.storage.circle_recovery_sponsor(&circle_id) {
            self.retry_circle_peer(sponsor).await;
        }
    }

    fn spawn_circle_peer_retry(self: &Arc<Self>, peer: DeviceId) {
        let engine = self.clone();
        let retry: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move {
            engine.retry_circle_peer(peer).await;
        });
        tokio::spawn(retry);
    }

    async fn retry_circle_peer(self: &Arc<Self>, peer: DeviceId) {
        if !self.peer_links.read().await.contains_key(&peer) {
            let _ = self.ensure_connected(peer).await;
        }
        if self.peer_links.read().await.contains_key(&peer) {
            let _ = self.reconcile_circle_with_peer(peer).await;
        }
    }

    async fn retry_pairing_receipts(&self) {
        let Ok(receipts) = self.storage.join_receipts(now_unix_ms()) else {
            return;
        };
        for receipt in receipts {
            if !self
                .circle_id_and_epoch()
                .is_ok_and(|(id, _)| id == receipt.circle)
            {
                continue;
            }
            let Some(link) = self.peer_links.read().await.get(&receipt.peer).cloned() else {
                continue;
            };
            let message = WireMessage::Pairing(receipt.message.clone());
            let result = tokio::time::timeout(std::time::Duration::from_secs(1), async {
                let (mut send, mut recv) = self.open_bi_on_link(&link).await?;
                send.write_wire(&message).await?;
                send.finish().await;
                recv.read_wire().await
            })
            .await;
            if let Ok(Ok(Some(WireMessage::Pairing(reply)))) = result {
                if reply == receipt.message {
                    let _ = self.storage.delete_join_receipt(&receipt);
                }
            }
        }
    }

    /// Acceptor side of SPAKE2 pairing, shared by direct QUIC and iroh.
    async fn serve_pairing_stream(
        self: &Arc<Self>,
        mut send: PeerSendStream,
        mut recv: PeerRecvStream,
    ) {
        let Ok(Some(WireMessage::Pairing(PairingMessage::Intent(intent)))) = recv.read_wire().await
        else {
            return;
        };
        let session_id = intent.session_id;
        let offer = match self.pairing_offer(&intent) {
            Ok(offer) => offer,
            Err(e) => {
                send_pairing_cancel(&mut send, session_id, e.to_string()).await;
                return;
            }
        };
        if send
            .write_wire(&WireMessage::Pairing(PairingMessage::Offer(offer)))
            .await
            .is_err()
        {
            return;
        }
        let Ok(Some(WireMessage::Pairing(PairingMessage::Proof(proof)))) = recv.read_wire().await
        else {
            return;
        };
        if proof.session_id != session_id {
            return;
        }
        let (commit, info) = match self.pairing_commit(&proof) {
            Ok(outcome) => outcome,
            Err(e) => {
                send_pairing_cancel(&mut send, session_id, e.to_string()).await;
                return;
            }
        };
        if send
            .write_wire(&WireMessage::Pairing(PairingMessage::Commit(commit)))
            .await
            .is_ok()
        {
            let receipt =
                tokio::time::timeout(std::time::Duration::from_secs(2), recv.read_wire()).await;
            if let Ok(Ok(Some(WireMessage::Pairing(
                joined @ PairingMessage::Joined {
                    session_id: receipt_id,
                    tag,
                },
            )))) = receipt
            {
                if receipt_id == session_id
                    && self
                        .confirm_pairing_join(&session_id, &tag)
                        .unwrap_or(false)
                {
                    let _ = send.write_wire(&WireMessage::Pairing(joined)).await;
                }
            }
        }
        finish_and_drain(&mut send, std::time::Duration::from_secs(3)).await;

        if let Some((epoch, peer, member_count)) = info {
            let circle_id = epoch.body.circle_id;
            let epoch_num = epoch.body.epoch;
            self.broadcast_wire_message(&WireMessage::CircleUpdate(epoch), false)
                .await;
            let _ = self.events.send(EngineEvent::CircleUpdated {
                circle_id,
                epoch: epoch_num,
                member_count,
            });
            let _ = self.events.send(EngineEvent::PairingCompleted {
                peer,
                circle_id,
                epoch: epoch_num,
            });
        }
    }

    #[cfg(feature = "iroh-transport")]
    /// Connects to a trusted circle peer over Tier 3 `iroh` P2P QUIC and triggers bidirectional causal catch-up.
    pub async fn connect_peer_iroh(
        self: &Arc<Self>,
        peer_id: DeviceId,
        node_id: &str,
    ) -> Result<(), EngineError> {
        let iroh = self.iroh.read().expect("iroh lock").clone()
            .ok_or_else(|| EngineError::State("iroh P2P transport is unavailable".into()))?;
        let peer = self.member_profile(peer_id)?;
        let hint = self.saved_contact(peer_id).iroh;
        let conn = iroh.connect_trusted_with_hint(node_id, hint.as_deref()).await?;
        if *conn.remote_id().as_bytes() != peer.ed25519_pub {
            conn.close(4u32.into(), b"peer key mismatch");
            return Err(NetworkError::UntrustedPeer(peer_id).into());
        }
        let link = ActivePeerLink {
            device_id: peer_id, initiator: self.device_id(), session: Uuid::new_v4(),
            tier: TransportTier::P2pIroh, quic: None, iroh: Some(conn),
        };
        self.establish_session(link, None).await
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

        if self.member_profile(peer_id).map(|m| m.ed25519_pub).ok() != Some(remote_pub) {
            conn.close(4u32.into(), b"untrusted peer");
            return;
        }
        let link = ActivePeerLink {
            device_id: peer_id, initiator: peer_id, session: Uuid::nil(),
            tier: TransportTier::P2pIroh, quic: None, iroh: Some(conn),
        };
        if let Err(error) = self.establish_session(link, None).await {
            self.record_connect_error(peer_id, &error);
        }
    }

    #[cfg(feature = "iroh-transport")]
    async fn handle_incoming_pairing_iroh(self: &Arc<Self>, conn: iroh::endpoint::Connection) {
        let Ok((send, recv)) = conn.accept_bi().await else {
            return;
        };
        self.serve_pairing_stream(PeerSendStream::Iroh(send), PeerRecvStream::Iroh(recv))
            .await;
    }

    fn local_circle_membership_is_active(&self) -> bool {
        self.circle
            .read()
            .expect("circle lock")
            .as_ref()
            .is_some_and(|circle| circle.is_active_member(&self.device_id()))
    }

    async fn handle_trusted_message(
        self: &Arc<Self>,
        from_peer: DeviceId,
        msg: WireMessage,
    ) -> Option<WireMessage> {
        if self.member_profile(from_peer).is_err() {
            return None;
        }
        // An orphaned device may exchange signed recovery state while its admission is
        // absent. Application traffic resumes only once it is a member of the verified head.
        if !matches!(
            &msg,
            WireMessage::CircleSyncRequest { .. }
                | WireMessage::CircleSyncResponse { .. }
                | WireMessage::CircleUpdate(_)
        ) && !self.local_circle_membership_is_active()
        {
            return None;
        }
        match msg {
            WireMessage::Pairing(joined @ PairingMessage::Joined { session_id, tag }) => self
                .confirm_pairing_join(&session_id, &tag)
                .ok()
                .filter(|confirmed| *confirmed)
                .map(|_| WireMessage::Pairing(joined)),
            WireMessage::Hello { .. } | WireMessage::Heartbeat { .. } => None,
            WireMessage::ReplicaHello => self.replica_peer(from_peer).map(|_| WireMessage::ReplicaHello),
            WireMessage::ReplicaPush { state, live } => {
                match self.receive_replica(from_peer, *state, live) {
                    Ok(reply) => reply,
                    Err(error) => {
                        warn!("rejected replica from {from_peer}: {error}");
                        None
                    }
                }
            }
            WireMessage::PushPaste(rec) => {
                // v1 did not distinguish history, scope, or live delivery.
                match self.storage.insert_or_merge_paste(&rec, &[], false) {
                    Ok(InsertOutcome::Inserted(saved) | InsertOutcome::PromotedExisting(saved)) => {
                        self.clock.observe(saved.updated_hlc);
                        let _ = self.events.send(EngineEvent::RemoteHistoryUpdated(saved));
                    }
                    Ok(_) => {}
                    Err(error) => warn!("rejected legacy paste from {from_peer}: {error}"),
                }
                None
            }
            WireMessage::StateMutation(mutation) => {
                if let Ok(true) = self.storage.apply_mutation_inner(&mutation, false, true) {
                    self.clock.observe(mutation.hlc());
                    let _ = self.events.send(EngineEvent::ItemMutated(mutation));
                }
                None
            }
            WireMessage::CircleUpdate(epoch) => {
                // Next epoch: verified + persisted before install. Anything else (gap, competing
                // head, older epoch) goes through authenticated chain reconciliation.
                let circle_id = epoch.body.circle_id;
                if let Err(e) = self
                    .apply_circle_sync(from_peer, circle_id, false, vec![epoch], None, true)
                    .await
                {
                    debug!("CircleUpdate from {from_peer} needs reconciliation: {e}");
                    if !matches!(e, EngineError::Circle(CircleError::CircleIdMismatch)) {
                        self.spawn_reconcile(from_peer, true);
                    }
                }
                None
            }
            WireMessage::CircleKeyRotation {
                circle_id,
                epoch,
                circle_secret_epoch_key,
            } => {
                // Legacy (v0.2.0) frame: bound by epoch number only.
                self.apply_key_offer(from_peer, |c| {
                    c.apply_legacy_rotation(circle_id, epoch, circle_secret_epoch_key, from_peer)
                });
                None
            }
            WireMessage::CircleKeyGrant(grant) => {
                self.apply_key_offer(from_peer, |c| c.apply_key_grant(&grant, from_peer));
                None
            }
            WireMessage::CircleSyncRequest {
                circle_id,
                head_epoch,
                head_hash,
                key_epoch_hash: _,
            } => {
                let self_id = self.device_id();
                let guard = self.circle.read().expect("circle lock");
                let c = guard.as_ref()?;
                if c.circle_id() != circle_id {
                    return None;
                }
                let (full_chain, epochs) = c.sync_payload_for(head_epoch, &head_hash);
                // Signed epochs are public; the key only goes to an active member of our head.
                let key_grant = if c.is_active_member(&from_peer) && c.is_active_member(&self_id) {
                    c.key_grant()
                } else {
                    None
                };
                Some(WireMessage::CircleSyncResponse {
                    circle_id,
                    full_chain,
                    epochs,
                    key_grant,
                })
            }
            WireMessage::CircleSyncResponse {
                circle_id,
                full_chain,
                epochs,
                key_grant,
            } => {
                // Unsolicited push from a peer whose branch is ahead of / beats ours.
                if let Err(e) = self
                    .apply_circle_sync(from_peer, circle_id, full_chain, epochs, key_grant, true)
                    .await
                {
                    debug!("ignored circle sync push from {from_peer}: {e}");
                }
                None
            }
            // Accept the legacy conversation without exposing history to clients
            // that cannot enforce its audience or distinguish it from live capture.
            WireMessage::SyncSummary { .. } => {
                if self.replica_peer(from_peer).is_some() {
                    self.legacy_replica_peers.lock().expect("legacy replicas").insert(from_peer);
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
                let allowed = self.replica_peer(from_peer).is_some_and(|(circle, peer)| {
                    self.storage.replica_for_delivery(circle, item_id).ok().flatten()
                        .is_some_and(|state| state.scope.allows(peer.platform))
                        && self.storage.get_item(item_id).ok().flatten()
                            .filter(|record| !record.is_deleted)
                            .is_some_and(|record| record.representations.iter().any(|rep| {
                                rep.blob_ref.as_ref().is_some_and(|blob| {
                                    blob.blob_hash == blob_hash || blob.file_manifest.iter()
                                        .any(|file| !file.is_dir && file.blake3 == blob_hash)
                                })
                            }))
                });
                if !allowed {
                    return Some(WireMessage::BlobNotFound { item_id, blob_hash });
                }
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

    // -------------------------------------------------------------------------
    // Circle chain reconciliation (missed epochs, competing heads, key recovery)
    // -------------------------------------------------------------------------

    /// Transport registration hook: authenticated circle catch-up with `peer_id` over its live
    /// session (call after the link is in `peer_links` and the remote can serve streams).
    ///
    /// Sends `CircleSyncRequest` on a fresh bidirectional stream, verifies the returned suffix /
    /// full chain signature-by-signature, resolves competing heads deterministically, re-signs
    /// sticky revocations from an orphaned branch, installs a hash-bound key grant, persists the
    /// result BEFORE installing it, then revokes every live session the new head no longer
    /// authorizes. If the peer is behind or on the losing branch, our chain is pushed to it.
    /// If the current key is still missing afterwards, the other live members are asked.
    pub async fn reconcile_circle_with_peer(
        self: &Arc<Self>,
        peer_id: DeviceId,
    ) -> Result<CircleReconcileOutcome, EngineError> {
        self.reconcile_with_peer_inner(peer_id, true).await
    }

    async fn reconcile_with_peer_inner(
        self: &Arc<Self>,
        peer_id: DeviceId,
        recover_key_from_others: bool,
    ) -> Result<CircleReconcileOutcome, EngineError> {
        let Some(_inflight) = ReconcileInflight::acquire(&self.reconcile_inflight, peer_id) else {
            let (circle_id, epoch) = self.circle_id_and_epoch()?;
            return Ok(CircleReconcileOutcome {
                merge: None,
                key_status: self.circle_key_status().unwrap_or(KeyStatus::Stale),
                circle_id,
                epoch,
                replayed_epochs: 0,
                self_revoked: false,
                sessions_closed: 0,
            });
        };
        let link = self
            .peer_links
            .read()
            .await
            .get(&peer_id)
            .cloned()
            .ok_or_else(|| EngineError::State(format!("peer {peer_id} has no live session")))?;
        let request = {
            let guard = self.circle.read().expect("circle lock");
            let c = guard
                .as_ref()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            WireMessage::CircleSyncRequest {
                circle_id: c.circle_id(),
                head_epoch: c.current_epoch(),
                head_hash: c.head_hash()?,
                key_epoch_hash: c.key_epoch_hash(),
            }
        };
        let response = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let (mut send, mut recv) = self.open_bi_on_link(&link).await?;
            send.write_wire(&request).await?;
            let resp = recv.read_wire().await?;
            send.finish().await;
            Ok::<_, EngineError>(resp)
        })
        .await
        .map_err(|_| EngineError::State("circle reconcile timed out".into()))??;

        match response {
            Some(WireMessage::CircleSyncResponse {
                circle_id,
                full_chain,
                epochs,
                key_grant,
            }) => {
                let outcome = self
                    .apply_circle_sync(peer_id, circle_id, full_chain, epochs, key_grant, false)
                    .await?;
                if recover_key_from_others
                    && outcome.key_status == KeyStatus::Stale
                    && !outcome.self_revoked
                {
                    let others: Vec<DeviceId> = self
                        .peer_links
                        .read()
                        .await
                        .keys()
                        .filter(|id| **id != peer_id)
                        .cloned()
                        .collect();
                    for other in others {
                        self.spawn_reconcile(other, false);
                    }
                }
                Ok(outcome)
            }
            Some(_) => Err(EngineError::State(
                "unexpected reply to CircleSyncRequest".into(),
            )),
            None => Err(EngineError::State(
                "peer closed the circle reconcile stream (peer may predate circle sync)".into(),
            )),
        }
    }

    /// Spawns a reconcile without making the calling future recursive.
    fn spawn_reconcile(self: &Arc<Self>, peer_id: DeviceId, recover_key_from_others: bool) {
        let eng = self.clone();
        let fut: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move {
            if let Err(e) = eng
                .reconcile_with_peer_inner(peer_id, recover_key_from_others)
                .await
            {
                debug!("circle reconcile with {peer_id} failed: {e}");
            }
        });
        tokio::spawn(fut);
    }

    fn circle_key_status(&self) -> Option<KeyStatus> {
        self.circle
            .read()
            .expect("circle lock")
            .as_ref()
            .map(|c| c.key_status())
    }

    /// Freshness of the local circle key (`Stale` = a rotation was missed and not yet recovered).
    pub fn circle_key_freshness(&self) -> Option<KeyStatus> {
        self.circle_key_status()
    }

    /// Verifies + merges a remote chain (and optional key grant) from authenticated `from_peer`.
    async fn apply_circle_sync(
        self: &Arc<Self>,
        from_peer: DeviceId,
        circle_id: CircleId,
        full_chain: bool,
        epochs: Vec<CircleEpoch>,
        key_grant: Option<CircleKeyGrant>,
        request_missing_key: bool,
    ) -> Result<CircleReconcileOutcome, EngineError> {
        let self_id = self.device_id();
        let (merge, replayed, self_revoked, changed, peer_push, info) = {
            let _sessions = self.pairing_sessions.lock().expect("pairing sessions lock");
            let mut guard = self.circle.write().expect("circle lock");
            let current = guard
                .as_ref()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            if current.circle_id() != circle_id {
                return Err(CircleError::CircleIdMismatch.into());
            }
            let mut next = current.clone();
            let merge = next.merge_remote_chain(&epochs, full_chain)?;
            // Key grants are judged against the merged chain (hash-bound to its rotation epoch).
            let key_res = key_grant
                .as_ref()
                .filter(|_| next.is_active_member(&self_id))
                .map(|g| next.apply_key_grant(g, from_peer));

            let mut replayed: Vec<(CircleEpoch, bool)> = Vec::new();
            let mut rebound_sessions = Vec::new();
            if let ChainMerge::SwitchedFork { orphaned, .. } = &merge {
                if next.is_active_member(&self_id) {
                    for op in next.replay_plan(orphaned, self_id) {
                        match op {
                            ReplayOp::Revoke { target, reason } => {
                                if next.is_active_member(&target) {
                                    let (ep, _) = next.revoke_member(&self.identity, target, reason)?;
                                    replayed.push((ep, true));
                                }
                            }
                            ReplayOp::Add(member) => {
                                let sessions =
                                    self.admission_sessions(current, &member.device_id)?;
                                let target = member.device_id;
                                let ep = next.add_member(&self.identity, member)?;
                                let expired = sessions.iter().any(|(_, entry)| {
                                    entry.awaiting_join() && entry.deadline() <= now_unix_ms()
                                });
                                if expired {
                                    // The old admission already exposed the prior key. A signed
                                    // revocation on the winning branch also tells the joiner to reset.
                                    let (revoke, _) = next.revoke_member(
                                        &self.identity,
                                        target,
                                        "pairing confirmation expired",
                                    )?;
                                    replayed.push((ep, false));
                                    replayed.push((revoke, true));
                                } else {
                                    for (id, mut entry) in sessions {
                                        entry.rebind(&self.identity, &next, &ep)?;
                                        rebound_sessions.push((
                                            id,
                                            entry.deadline(),
                                            self.seal_pairing_entry(&id, &entry)?,
                                        ));
                                    }
                                    replayed.push((ep, false));
                                }
                            }
                        }
                    }
                }
            }

            let mut sponsor = if next.is_active_member(&self_id) {
                None
            } else if let Some(admission) = current.latest_admission(&self_id) {
                Some(admission.body.author_device_id)
            } else {
                self.storage.circle_recovery_sponsor(&circle_id)?
            };
            let self_revoked = !next.is_active_member(&self_id)
                && (next.is_revoked(&self_id)
                    || sponsor.is_some_and(|author| next.is_revoked(&author)));
            if self_revoked {
                next = CircleManager::create(&self.identity, self.local_profile())?;
                sponsor = None;
            }
            let changed = merge.changed_local()
                || matches!(key_res, Some(KeyApply::Installed))
                || !replayed.is_empty()
                || self_revoked;
            let peer_push = if merge.peer_needs_ours() && !self_revoked {
                let grant = if next.is_active_member(&from_peer) {
                    next.key_grant()
                } else {
                    None
                };
                Some((next.snapshot().epoch_chain.clone(), grant))
            } else {
                None
            };
            if changed {
                // Atomic persistence: nothing is installed (or acknowledged) unless durable.
                self.storage.save_circle_after_reconciliation(
                    next.snapshot(),
                    &rebound_sessions,
                    sponsor,
                )?;
            }
            let info = (
                next.circle_id(),
                next.current_epoch(),
                next.active_members().len(),
                next.key_status(),
            );
            // Install even when unchanged so buffered out-of-order key grants are retained.
            *guard = Some(next);
            (merge, replayed, self_revoked, changed, peer_push, info)
        };
        let (new_circle_id, epoch, member_count, key_status) = info;

        // 1. Re-signed epochs reach every live session (a soon-to-be-cut device learns its
        //    revocation) BEFORE unauthorized sessions are dropped.
        for (ep, _) in &replayed {
            self.broadcast_wire_message(&WireMessage::CircleUpdate(ep.clone()), false)
                .await;
        }
        // 2. Revoke every live session not authorized by the adopted head.
        let sessions_closed = self.enforce_live_membership().await;
        // 3. A rotated key only goes to the remaining authorized sessions.
        if replayed.iter().any(|(_, rotated)| *rotated) {
            self.send_current_key_to_live_members().await;
        }
        // 4. Peer behind / on the losing branch: push our chain (+ key when entitled).
        if let Some((chain, grant)) = peer_push {
            self.send_to_peer(
                from_peer,
                &WireMessage::CircleSyncResponse {
                    circle_id: new_circle_id,
                    full_chain: true,
                    epochs: chain,
                    key_grant: grant,
                },
            )
            .await;
        }
        if changed {
            let _ = self.events.send(EngineEvent::CircleUpdated {
                circle_id: new_circle_id,
                epoch,
                member_count,
            });
        }
        for (ep, _) in &replayed {
            if let unisync_protocol::CircleAction::AddMember { member } = &ep.body.action {
                if self
                    .active_members()
                    .iter()
                    .any(|active| active.device_id == member.device_id)
                {
                    self.spawn_circle_peer_retry(member.device_id);
                }
            }
        }
        // 5. Delivery recovery: still missing the current key -> ask this peer explicitly.
        if request_missing_key && key_status == KeyStatus::Stale && !self_revoked {
            self.spawn_reconcile(from_peer, true);
        }
        Ok(CircleReconcileOutcome {
            merge: Some(merge),
            key_status,
            circle_id: new_circle_id,
            epoch,
            replayed_epochs: replayed.len(),
            self_revoked,
            sessions_closed,
        })
    }

    /// Applies a key offer on a copy; persists before install when a key is installed.
    fn apply_key_offer<F>(self: &Arc<Self>, from_peer: DeviceId, offer: F) -> KeyApply
    where
        F: FnOnce(&mut CircleManager) -> KeyApply,
    {
        let res = {
            let mut guard = self.circle.write().expect("circle lock");
            let Some(current) = guard.as_ref() else {
                return KeyApply::Rejected("no active circle");
            };
            let mut next = current.clone();
            let res = offer(&mut next);
            if res == KeyApply::Installed && self.storage.save_circle_snapshot(next.snapshot()).is_err()
            {
                return KeyApply::Rejected("failed to persist rotated key");
            }
            if matches!(res, KeyApply::Installed | KeyApply::Buffered) {
                *guard = Some(next);
            }
            res
        };
        match &res {
            // Key for a rotation epoch we have not seen: we missed epochs, catch up.
            KeyApply::Buffered => self.spawn_reconcile(from_peer, true),
            KeyApply::Rejected(reason) => debug!("rejected circle key from {from_peer}: {reason}"),
            _ => {}
        }
        res
    }

    /// Sends the current key (hash-bound grant + legacy frame for v0.2.0 peers) directly to
    /// every live session authorized by the current head. Never uploaded to the relay.
    async fn send_current_key_to_live_members(&self) {
        let grant = {
            let guard = self.circle.read().expect("circle lock");
            guard.as_ref().and_then(|c| c.key_grant().map(|g| (g, c.clone())))
        };
        let Some((grant, circle)) = grant else {
            return;
        };
        let legacy = WireMessage::CircleKeyRotation {
            circle_id: grant.circle_id,
            epoch: grant.key_epoch,
            circle_secret_epoch_key: grant.circle_secret_epoch_key,
        };
        let msg = WireMessage::CircleKeyGrant(grant);
        let links: Vec<ActivePeerLink> = self.peer_links.read().await.values().cloned().collect();
        for link in links {
            if !circle.is_active_member(&link.device_id) {
                continue;
            }
            let _ = self.send_via_link(&link, &msg).await;
            let _ = self.send_via_link(&link, &legacy).await;
        }
    }

    /// Closes every live session whose device is not an active member of the current head
    /// (all of them when this device itself is no longer a member). Returns the count.
    ///
    /// While this device is still a member, each cut-off session first receives the adopted
    /// signed chain (never the key) so the peer learns its revocation instead of retrying.
    pub async fn enforce_live_membership(&self) -> usize {
        let self_id = self.device_id();
        let (allowed, self_active, notice): (HashSet<DeviceId>, bool, Option<WireMessage>) = {
            let guard = self.circle.read().expect("circle lock");
            match guard.as_ref() {
                Some(c) => {
                    let active = c.is_active_member(&self_id);
                    (
                        c.active_members().iter().map(|m| m.device_id).collect(),
                        active,
                        active.then(|| WireMessage::CircleSyncResponse {
                            circle_id: c.circle_id(),
                            full_chain: true,
                            epochs: c.snapshot().epoch_chain.clone(),
                            key_grant: None,
                        }),
                    )
                }
                None => (HashSet::new(), false, None),
            }
        };
        let removed: Vec<ActivePeerLink> = {
            let mut links = self.peer_links.write().await;
            let ids: Vec<DeviceId> = links
                .keys()
                .filter(|id| !self_active || !allowed.contains(id))
                .cloned()
                .collect();
            ids.iter().filter_map(|id| links.remove(id)).collect()
        };
        if let Some(notice) = &notice {
            for link in &removed {
                self.send_and_await_delivery(link, notice, std::time::Duration::from_secs(2))
                    .await;
            }
        }
        for link in &removed {
            if let Some(q) = &link.quic {
                q.close(1u32.into(), b"revoked");
            }
            #[cfg(feature = "iroh-transport")]
            if let Some(i) = &link.iroh {
                i.close(1u32.into(), b"revoked");
            }
            let _ = self.events.send(EngineEvent::PeerDisconnected {
                device_id: link.device_id,
            });
        }
        removed.len()
    }

    /// Writes one frame on a fresh stream and waits (bounded) until the peer has consumed it,
    /// so a connection close right after cannot discard it in flight.
    async fn send_and_await_delivery(
        &self,
        link: &ActivePeerLink,
        msg: &WireMessage,
        wait: std::time::Duration,
    ) {
        let _ = tokio::time::timeout(wait, async {
            if let Ok((mut send, _recv)) = self.open_bi_on_link(link).await {
                if send.write_wire(msg).await.is_ok() {
                    finish_and_drain(&mut send, wait).await;
                }
            }
        })
        .await;
    }

    async fn broadcast_wire_message(&self, msg: &WireMessage, skip_apple_peers: bool) {
        let links: Vec<ActivePeerLink> = self.peer_links.read().await.values().cloned().collect();
        for link in links {
            if self.replica_peer(link.device_id).is_some_and(|(_, peer)| !skip_apple_peers || !peer.platform.is_apple()) {
                let _ = self.send_via_link(&link, msg).await;
            }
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
                TaskKind::BlobGc => self.run_gc().map(|_| ()),
                TaskKind::SyncPushPaste { .. }
                | TaskKind::SyncPushMutation { .. }
                | TaskKind::RelayUploadEnvelope { .. } => Ok(()),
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

/// Splits `hostname:port` (not an IP literal; those parse as `SocketAddr`).
fn split_host_port(target: &str) -> Option<(&str, u16)> {
    let (host, port) = target.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || (host.contains(':') && host.parse::<IpAddr>().is_err()) {
        return None;
    }
    Some((host, port))
}

/// Network-level failures move on to the next pairing route; protocol / credential / crypto
/// failures (wrong PIN, consumed credential, lockout, cancel) are terminal.
fn is_retryable_pairing_error(e: &EngineError) -> bool {
    matches!(e, EngineError::Network(_) | EngineError::Io(_))
}

async fn finish_and_drain(send: &mut PeerSendStream, wait: std::time::Duration) {
    match send {
        PeerSendStream::Quic(s) => {
            let _ = s.finish();
            let _ = tokio::time::timeout(wait, s.stopped()).await;
        }
        #[cfg(feature = "iroh-transport")]
        PeerSendStream::Iroh(s) => {
            let _ = s.finish();
            let _ = tokio::time::timeout(wait, s.stopped()).await;
        }
    }
}

async fn send_pairing_cancel(send: &mut PeerSendStream, session_id: [u8; 16], reason: String) {
    let _ = send
        .write_wire(&WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
            session_id,
            reason,
        })))
        .await;
    finish_and_drain(send, std::time::Duration::from_secs(2)).await;
}

fn build_local_profile(
    identity: &DeviceIdentity,
    config: &EngineConfig,
    bound: SocketAddr,
    iroh_node_id: Option<String>,
) -> DeviceProfile {
    let endpoints = if bound.ip().is_unspecified() {
        enumerate_ranked_endpoints(bound.port()).into_iter()
            .filter(|ep| bound.is_ipv6() || ep.ip.parse::<Ipv4Addr>().is_ok()).collect()
    } else {
        vec![EndpointAddr { ip: bound.ip().to_string(), port: bound.port(),
            tier: connectivity::route_tier(bound.ip()), prefix_len: 0, interface_name: None,
            last_seen_ms: now_unix_ms() }]
    };
    DeviceProfile {
        device_id: identity.device_id(),
        device_name: config.device_name.clone(),
        platform: config.platform,
        os_version: config.os_version.clone(),
        app_version: config.app_version.clone(),
        ed25519_pub: identity.ed25519_public_bytes(),
        x25519_pub: identity.x25519_public_bytes(),
        iroh_node_id,
        endpoints,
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
        link.quic.as_ref().unwrap().close(0u32.into(), b"interrupted transfer");
        a.ensure_connected(peer).await.unwrap();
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

#[cfg(test)]
mod pairing_recovery_tests {
    use super::*;
    use tempfile::tempdir;

    async fn start(path: &Path, name: &str) -> Arc<UniSyncEngine> {
        let mut config =
            EngineConfig::default_for(path.to_owned(), name.into(), PlatformKind::Linux);
        config.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        config.enable_mdns = false;
        config.enable_iroh = false;
        UniSyncEngine::start(config).await.unwrap()
    }

    fn pin(acceptor: &UniSyncEngine) -> String {
        acceptor
            .start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap()
    }

    fn session(joiner: &UniSyncEngine, pin: &str) -> PairingInitiatorSession {
        PairingInitiatorSession::start(
            joiner.identity.clone(),
            joiner.local_profile(),
            PairingMode::Pin6,
            pin.as_bytes(),
        )
    }

    #[tokio::test]
    async fn pairing_offer_and_commit_survive_acceptor_restarts() {
        let acceptor_dir = tempdir().unwrap();
        let joiner_dir = tempdir().unwrap();
        let acceptor = start(acceptor_dir.path(), "acceptor").await;
        let joiner = start(joiner_dir.path(), "joiner").await;
        let pin = pin(&acceptor);
        let mut attempt = session(&joiner, &pin);
        let offer = acceptor.pairing_offer(attempt.intent()).unwrap();
        let id = acceptor.device_id();

        acceptor.shutdown();
        let acceptor = start(acceptor_dir.path(), "acceptor").await;
        assert_eq!(acceptor.device_id(), id);
        assert_eq!(acceptor.pairing_offer(attempt.intent()).unwrap(), offer);
        assert!(acceptor
            .pairing_offer(session(&joiner, &pin).intent())
            .is_err());
        let proof = attempt.handle_offer(&offer).unwrap();
        let (commit, _) = acceptor.pairing_commit(&proof).unwrap();

        acceptor.shutdown();
        let acceptor = start(acceptor_dir.path(), "acceptor").await;
        assert_eq!(acceptor.pairing_offer(attempt.intent()).unwrap(), offer);
        let (replayed, info) = acceptor.pairing_commit(&proof).unwrap();
        assert_eq!(replayed, commit);
        assert!(info.is_none());
        assert_eq!(acceptor.circle_id_and_epoch().unwrap().1, 1);
        let (joined, _) = attempt.handle_commit(&commit).unwrap();

        let PairingMessage::Joined { session_id, tag } = attempt.joined_message().unwrap() else {
            unreachable!();
        };
        assert!(!acceptor
            .confirm_pairing_join(&session_id, &[0; 32])
            .unwrap());
        joiner
            .storage
            .save_circle_snapshot(joined.snapshot())
            .unwrap();
        assert!(acceptor.confirm_pairing_join(&session_id, &tag).unwrap());
        assert!(
            acceptor.confirm_pairing_join(&session_id, &tag).unwrap(),
            "lost receipt reply"
        );
        acceptor
            .expire_pairing_sessions(now_unix_ms() + 241_000)
            .await
            .unwrap();
        assert_eq!(acceptor.circle_id_and_epoch().unwrap().1, 1);
        assert!(acceptor.pairing_commit(&proof).is_err());
        acceptor.shutdown();
        joiner.shutdown();
    }

    #[tokio::test]
    async fn unclaimed_commit_expires_after_restart_and_rotates_the_key() {
        let acceptor_dir = tempdir().unwrap();
        let joiner_dir = tempdir().unwrap();
        let acceptor = start(acceptor_dir.path(), "acceptor").await;
        let joiner = start(joiner_dir.path(), "joiner").await;
        let mut attempt = session(&joiner, &pin(&acceptor));
        let offer = acceptor.pairing_offer(attempt.intent()).unwrap();
        let proof = attempt.handle_offer(&offer).unwrap();
        acceptor.pairing_commit(&proof).unwrap();
        let key = acceptor.circle_snapshot().unwrap().circle_secret_epoch_key;

        acceptor.shutdown();
        let acceptor = start(acceptor_dir.path(), "acceptor").await;
        let after_deadline = now_unix_ms() + 241_000;
        acceptor
            .expire_pairing_sessions(after_deadline)
            .await
            .unwrap();
        let snapshot = acceptor.storage.load_circle_snapshot().unwrap().unwrap();
        assert!(snapshot
            .latest_epoch
            .body
            .revoked_ids
            .contains(&joiner.device_id()));
        assert_ne!(snapshot.circle_secret_epoch_key, key);
        assert!(acceptor.pairing_commit(&proof).is_err());
        acceptor
            .expire_pairing_sessions(after_deadline)
            .await
            .unwrap();
        assert_eq!(acceptor.circle_id_and_epoch().unwrap().1, 2);
        acceptor.shutdown();
        joiner.shutdown();
    }

    #[tokio::test]
    async fn replayed_admission_keeps_its_confirmation_deadline() {
        let sponsor_dir = tempdir().unwrap();
        let joiner_dir = tempdir().unwrap();
        let founder = DeviceIdentity::generate();
        let sponsor = start(sponsor_dir.path(), "sponsor").await;
        let joiner = start(joiner_dir.path(), "joiner").await;
        let founder_profile = build_local_profile(
            &founder,
            &sponsor.config.read().unwrap(),
            sponsor.local_quic_addr(),
            None,
        );
        let mut winning = CircleManager::create(&founder, founder_profile).unwrap();
        winning
            .add_member(&founder, sponsor.local_profile())
            .unwrap();
        sponsor
            .storage
            .save_circle_snapshot(winning.snapshot())
            .unwrap();
        *sponsor.circle.write().unwrap() = Some(winning.clone());

        let mut attempt = session(&joiner, &pin(&sponsor));
        let proof = attempt
            .handle_offer(&sponsor.pairing_offer(attempt.intent()).unwrap())
            .unwrap();
        let (first_commit, _) = sponsor.pairing_commit(&proof).unwrap();

        let alternative = DeviceIdentity::generate();
        let alternate_profile = build_local_profile(
            &alternative,
            &sponsor.config.read().unwrap(),
            sponsor.local_quic_addr(),
            None,
        );
        winning.add_member(&founder, alternate_profile).unwrap();
        sponsor
            .apply_circle_sync(
                founder.device_id(),
                winning.circle_id(),
                true,
                winning.snapshot().epoch_chain.clone(),
                None,
                false,
            )
            .await
            .unwrap();

        sponsor.shutdown();
        let sponsor = start(sponsor_dir.path(), "sponsor").await;
        let (replayed, info) = sponsor.pairing_commit(&proof).unwrap();
        assert!(info.is_none());
        assert_ne!(replayed, first_commit);
        assert_eq!(
            attempt.handle_commit(&replayed).unwrap().0.current_epoch(),
            3
        );
        sponsor
            .expire_pairing_sessions(now_unix_ms() + 241_000)
            .await
            .unwrap();
        assert!(sponsor
            .circle_snapshot()
            .unwrap()
            .latest_epoch
            .body
            .revoked_ids
            .contains(&joiner.device_id()));
        assert_eq!(sponsor.circle_id_and_epoch().unwrap().1, 4);
        sponsor.shutdown();
        joiner.shutdown();
    }

    #[tokio::test]
    async fn orphan_recovers_after_restart_when_sponsor_replays_admission() {
        let sponsor_dir = tempdir().unwrap();
        let joiner_dir = tempdir().unwrap();
        let founder = DeviceIdentity::generate();
        let sponsor = start(sponsor_dir.path(), "sponsor").await;
        let joiner = start(joiner_dir.path(), "joiner").await;
        let founder_profile = build_local_profile(
            &founder,
            &sponsor.config.read().unwrap(),
            sponsor.local_quic_addr(),
            None,
        );
        let mut base = CircleManager::create(&founder, founder_profile).unwrap();
        base.add_member(&founder, sponsor.local_profile()).unwrap();
        sponsor
            .storage
            .save_circle_snapshot(base.snapshot())
            .unwrap();
        *sponsor.circle.write().unwrap() = Some(base.clone());

        joiner
            .pair_with_pin(sponsor.local_quic_addr(), &pin(&sponsor))
            .await
            .unwrap();
        let sponsor_id = sponsor.device_id();
        let joiner_id = joiner.device_id();
        let circle_id = base.circle_id();
        let alternative = DeviceIdentity::generate();
        let alternate_profile = build_local_profile(
            &alternative,
            &sponsor.config.read().unwrap(),
            sponsor.local_quic_addr(),
            None,
        );
        base.add_member(&founder, alternate_profile).unwrap();
        let winning = base.snapshot().epoch_chain.clone();

        joiner
            .apply_circle_sync(
                founder.device_id(),
                circle_id,
                true,
                winning.clone(),
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(
            joiner.storage.circle_recovery_sponsor(&circle_id).unwrap(),
            Some(sponsor_id)
        );
        assert!(!joiner
            .active_members()
            .iter()
            .any(|m| m.device_id == joiner_id));

        joiner.shutdown();
        let joiner = start(joiner_dir.path(), "joiner").await;
        sponsor
            .apply_circle_sync(founder.device_id(), circle_id, true, winning, None, false)
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if joiner
                    .active_members()
                    .iter()
                    .any(|m| m.device_id == joiner_id)
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(joiner.circle_id_and_epoch().unwrap().1, 3);
        assert!(joiner
            .storage
            .circle_recovery_sponsor(&circle_id)
            .unwrap()
            .is_none());
        sponsor.shutdown();
        joiner.shutdown();
    }
}
