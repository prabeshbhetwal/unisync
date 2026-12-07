use clap::{Parser, Subcommand};
use directories::ProjectDirs;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tracing::info;
use unisync_core::{
    apply_verified_update, check_sparkle_appcast, derive_sparkle_public_key,
    download_and_verify_update, generate_sparkle_appcast_xml, generate_sparkle_keypair,
    pinned_sparkle_public_key, sign_update_file, ClipboardProbe, EngineConfig, EngineEvent,
    SearchFilter, SparkleEnclosure, SparkleItem, UniSyncEngine, UpdateTarget, DEFAULT_QUIC_PORT,
    DEFAULT_SPARKLE_FEED_URL,
};
use unisync_presence::{
    assemble_presence, format_socket, DiagnosticsView, DiscoveredView, MemberView,
};
use unisync_protocol::{DeviceId, DeviceProfile, PairingMode, PasteType, PlatformKind};
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "unisync",
    version,
    about = "UniSync — Free, open-source E2EE universal clipboard CLI & headless daemon"
)]
struct Cli {
    /// Override UniSync data directory (defaults to platform user data dir)
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the UniSync headless background sync daemon & authenticated local IPC server
    Daemon {
        /// Device display name announced to circle peers
        #[arg(long)]
        name: Option<String>,
        /// UDP/QUIC listen port (default 14129; 0 = ephemeral)
        #[arg(long, default_value_t = DEFAULT_QUIC_PORT)]
        port: u16,
        /// Disable mDNS LAN discovery
        #[arg(long)]
        no_mdns: bool,
        /// Disable Tier 3 iroh internet P2P
        #[arg(long)]
        no_iroh: bool,
        /// Optional Tier 4 zero-knowledge offline relay URL
        #[arg(long)]
        relay_url: Option<String>,
    },
    /// Print daemon status, device ID, circle epoch, and active peers
    Status,
    /// List recent clipboard items
    History {
        #[arg(short, long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        pinned: bool,
        #[arg(long)]
        json: bool,
    },
    /// Full-text search encrypted clipboard history (FTS5)
    Search {
        query: String,
        #[arg(short, long, default_value_t = 20)]
        limit: u32,
    },
    /// Copy text, stdin, or file(s) into UniSync and broadcast to all circle peers
    Copy {
        /// Text to copy (omit to read UTF-8 from stdin)
        text: Option<String>,
        /// Copy one or more local files instead of text (lazy-synced to peers!)
        #[arg(long)]
        file: Vec<PathBuf>,
    },
    /// Print the latest (or specified) clipboard item
    Paste {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Lazily pull a remote file blob in 1 MiB verified BLAKE3 chunks and save to disk
    Pull { item_id: String, out_path: PathBuf },
    /// Delete an item across all circle devices (or locally only with --local-only)
    Delete {
        item_id: String,
        #[arg(long)]
        local_only: bool,
    },
    /// Pin or unpin an item (synced across circle)
    Pin {
        item_id: String,
        #[arg(long)]
        unpin: bool,
    },
    /// Set tags on an item (synced across circle)
    Tag { item_id: String, tags: Vec<String> },
    /// Manage Signed Device Circle pairing and revocation
    Pair {
        #[command(subcommand)]
        action: PairCmd,
    },
    /// Export or import passphrase-encrypted `.unisync-backup` archives
    Backup {
        #[command(subcommand)]
        action: BackupCmd,
    },
    /// Send any-size file(s) or folder(s) directly to a connected Circle device (SendAnywhere / LocalSend style)
    Send {
        /// Recipient device name or hex DeviceId
        peer: String,
        /// One or more files or folders to stream directly over E2EE QUIC / Tailscale / iroh
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Optional short note shown to recipient
        #[arg(long)]
        note: Option<String>,
    },
    /// List active and recent direct file transfers
    Transfers,
    /// Accept, decline, or cancel a direct file transfer
    Transfer {
        #[command(subcommand)]
        action: TransferCmd,
    },
    /// Sparkle 2.0 self-update checks, verified installs, and Ed25519 appcast signing tools
    Update {
        #[command(subcommand)]
        action: UpdateCmd,
    },
}

#[derive(Subcommand)]
enum TransferCmd {
    Accept {
        transfer_id: String,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    Decline {
        transfer_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    Cancel {
        transfer_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
}

#[derive(Subcommand)]
enum UpdateCmd {
    /// Check the Sparkle 2.0 Appcast for a newer signed UniSync release
    Check {
        #[arg(long, default_value = DEFAULT_SPARKLE_FEED_URL)]
        feed_url: String,
    },
    /// Download, verify Sparkle Ed25519 signature, and apply/launch the update
    Install {
        #[arg(long, default_value = DEFAULT_SPARKLE_FEED_URL)]
        feed_url: String,
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Generate a Sparkle 2-compatible Ed25519 keypair (private seed + SUPublicEDKey)
    Keygen,
    /// Derive Base64 SUPublicEDKey from a Base64 Sparkle private seed (or $SPARKLE_ED_PRIVATE_KEY)
    Pubkey {
        #[arg(long)]
        private_key: Option<String>,
    },
    /// Sign a release file with pure Ed25519 (100% Sparkle 2 `sign_update` compatible)
    Sign {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        private_key: Option<String>,
    },
    /// Scan a release directory, sign every platform artifact with Sparkle Ed25519, and generate `appcast.xml`
    GenerateAppcast {
        #[arg(long)]
        version: String,
        #[arg(long)]
        build: String,
        #[arg(long)]
        base_url: String,
        #[arg(long)]
        dist_dir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        private_key: Option<String>,
        #[arg(long)]
        notes: Option<String>,
    },
}

#[derive(Subcommand)]
enum PairCmd {
    /// Display a 6-digit SPAKE2 PIN to let a new device join this circle
    ShowPin {
        #[arg(long, default_value_t = 180)]
        ttl: u64,
    },
    /// Display a `unisync://pair/v1/...` QR pairing URI
    ShowQr {
        #[arg(long, default_value_t = 180)]
        ttl: u64,
    },
    /// Join an existing circle using `host:port` OR an `iroh` NodeId and a 6-digit SPAKE2 PIN
    Pin { addr: String, pin: String },
    /// Join an existing circle using a `unisync://pair/v1/...` QR URI
    Qr { uri: String },
    /// Revoke a device from the circle and rotate the circle secret key
    Revoke {
        device_id: String,
        #[arg(default_value = "revoked via cli")]
        reason: String,
    },
}

#[derive(Subcommand)]
enum BackupCmd {
    Export { path: PathBuf, passphrase: String },
    Import { path: PathBuf, passphrase: String },
}

/// Persisted inside `<data_dir>/cli-endpoint.json` (`0600` on Unix) so only the owning OS user
/// can authenticate against the running daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CliEndpointFile {
    pid: u32,
    addr: String,
    bearer_token: String,
    api_version: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcEnvelope {
    token: String,
    req: IpcRequest,
}

#[derive(Debug, Serialize, Deserialize)]
enum IpcRequest {
    Status,
    History {
        query: Option<String>,
        pinned_only: bool,
        limit: u32,
    },
    CopyText {
        text: String,
    },
    CopyFiles {
        paths: Vec<PathBuf>,
    },
    GetPaste {
        id: Option<String>,
    },
    PullBlob {
        item_id: String,
        out_path: PathBuf,
    },
    Delete {
        item_id: String,
        local_only: bool,
    },
    Pin {
        item_id: String,
        pinned: bool,
    },
    Tag {
        item_id: String,
        tags: Vec<String>,
    },
    PairShowPin {
        ttl: u64,
    },
    PairShowQr {
        ttl: u64,
    },
    PairWithPin {
        addr: String,
        pin: String,
    },
    PairWithQr {
        uri: String,
    },
    Revoke {
        device_id: String,
        reason: String,
    },
    ExportBackup {
        path: PathBuf,
        passphrase: String,
    },
    ImportBackup {
        path: PathBuf,
        passphrase: String,
    },
    SendFiles {
        peer: String,
        paths: Vec<PathBuf>,
        note: Option<String>,
    },
    ListTransfers,
    AcceptTransfer {
        transfer_id: String,
        dir: Option<PathBuf>,
    },
    DeclineTransfer {
        transfer_id: String,
        reason: Option<String>,
    },
    CancelTransfer {
        transfer_id: String,
        reason: Option<String>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcResponse {
    ok: bool,
    data: serde_json::Value,
    error: Option<String>,
}

fn default_data_dir() -> PathBuf {
    ProjectDirs::from("org", "unisync", "UniSync")
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".unisync-data"))
}

fn endpoint_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("cli-endpoint.json")
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let data_dir = cli.data_dir.unwrap_or_else(default_data_dir);

    match cli.command {
        Commands::Daemon {
            name,
            port,
            no_mdns,
            no_iroh,
            relay_url,
        } => {
            if let Err(e) = run_daemon(data_dir, name, port, !no_mdns, !no_iroh, relay_url).await {
                eprintln!("daemon error: {e}");
                std::process::exit(1);
            }
        }
        Commands::Update { action } => {
            if let Err(e) = run_update_command(&data_dir, action).await {
                eprintln!("update error: {e}");
                std::process::exit(1);
            }
        }
        other => {
            if let Err(code) = run_client(&data_dir, other).await {
                std::process::exit(code);
            }
        }
    }
}

async fn run_daemon(
    data_dir: PathBuf,
    name: Option<String>,
    port: u16,
    enable_mdns: bool,
    enable_iroh: bool,
    relay_url: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("unisync=info,warn")
        .try_init();

    std::fs::create_dir_all(&data_dir)?;
    let _data_owner = unisync_presence::try_acquire_data_dir(&data_dir, "daemon")?;
    let device_name = name.unwrap_or_else(|| {
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "UniSync Headless".to_string())
    });
    let platform = if cfg!(target_os = "macos") {
        PlatformKind::MacOs
    } else if cfg!(windows) {
        PlatformKind::Windows
    } else {
        PlatformKind::Linux
    };

    let mut cfg = EngineConfig::default_for(data_dir.clone(), device_name, platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    cfg.enable_mdns = enable_mdns;
    cfg.enable_iroh = enable_iroh;
    cfg.relay_url = relay_url;

    let engine = UniSyncEngine::start(cfg).await?;

    // Bind authenticated local IPC listener on 127.0.0.1:0 with 256-bit bearer token
    let ipc_listener = TcpListener::bind("127.0.0.1:0").await?;
    let ipc_addr = ipc_listener.local_addr()?;
    let mut tok_bytes = [0u8; 32];
    OsRng.fill_bytes(&mut tok_bytes);
    let bearer_token = hex::encode(tok_bytes);

    let ep_file = CliEndpointFile {
        pid: std::process::id(),
        addr: ipc_addr.to_string(),
        bearer_token: bearer_token.clone(),
        api_version: 1,
    };
    let ep_path = endpoint_file_path(&data_dir);
    let tmp = ep_path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&ep_file)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &ep_path)?;

    // Log remote paste arrivals cleanly
    {
        let mut rx = engine.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) => {
                        info!(
                            "REMOTE PASTE received id={} type={:?} preview={:?}",
                            rec.id,
                            rec.primary_type,
                            rec.plain_text_preview()
                                .map(|s| s.chars().take(60).collect::<String>())
                        );
                    }
                    Ok(EngineEvent::PeerConnected {
                        device_name, tier, ..
                    }) => {
                        info!("PEER CONNECTED {} via {:?}", device_name, tier);
                    }
                    Ok(EngineEvent::PeerDiscoveryChanged) => {
                        info!("peer discovery snapshot changed");
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        info!(
                            "engine event stream lagged by {skipped}; status reads the live snapshot"
                        );
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    info!(
        "UniSync headless daemon ready: device_id={} quic={} ipc={}",
        engine.device_id(),
        engine.local_quic_addr(),
        ipc_addr
    );

    let token_arc = Arc::new(bearer_token);
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("Shutting down UniSync daemon...");
                break;
            }
            accepted = ipc_listener.accept() => {
                let Ok((stream, _)) = accepted else { continue; };
                let eng = engine.clone();
                let expected_tok = token_arc.clone();
                tokio::spawn(async move {
                    handle_ipc_client(stream, eng, &expected_tok).await;
                });
            }
        }
    }

    let _ = std::fs::remove_file(&ep_path);
    engine.shutdown();
    Ok(())
}

async fn handle_ipc_client(stream: TcpStream, engine: Arc<UniSyncEngine>, expected_token: &str) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    if reader.read_line(&mut line).await.is_err() || line.trim().is_empty() {
        return;
    }

    let env: IpcEnvelope = match serde_json::from_str(&line) {
        Ok(e) => e,
        Err(e) => {
            let _ = write_ipc_resp(
                &mut write_half,
                IpcResponse {
                    ok: false,
                    data: serde_json::Value::Null,
                    error: Some(format!("bad request: {e}")),
                },
            )
            .await;
            return;
        }
    };

    if env.token != expected_token {
        let _ = write_ipc_resp(
            &mut write_half,
            IpcResponse {
                ok: false,
                data: serde_json::Value::Null,
                error: Some("unauthorized IPC token".into()),
            },
        )
        .await;
        return;
    }

    let resp = dispatch_ipc(engine, env.req).await;
    let _ = write_ipc_resp(&mut write_half, resp).await;
}

async fn write_ipc_resp(
    w: &mut tokio::net::tcp::OwnedWriteHalf,
    resp: IpcResponse,
) -> io::Result<()> {
    let mut json = serde_json::to_string(&resp).unwrap_or_default();
    json.push('\n');
    w.write_all(json.as_bytes()).await
}

fn cli_member(member: &DeviceProfile) -> MemberView {
    MemberView {
        device_id: member.device_id.to_hex(),
        device_name: member.device_name.clone(),
        platform: member.platform.display_name().to_string(),
        iroh_node_id: member.iroh_node_id.clone(),
        endpoints: member
            .endpoints
            .iter()
            .filter_map(|endpoint| format_socket(&endpoint.ip, endpoint.port))
            .collect(),
    }
}

async fn status_payload(engine: &Arc<UniSyncEngine>) -> serde_json::Value {
    let snap = engine.circle_snapshot();
    let prof = engine.local_profile();
    let connected = engine
        .connected_peers()
        .await
        .into_iter()
        .map(|(id, tier)| (id.to_hex(), format!("{tier:?}")))
        .collect::<Vec<_>>();
    let discovered = engine
        .discovered_peers()
        .iter()
        .map(|peer| {
            let endpoints: Vec<String> = peer
                .endpoints
                .iter()
                .filter_map(|endpoint| format_socket(&endpoint.ip, endpoint.port))
                .collect();
            DiscoveredView {
                device_id: peer.device_id.to_hex(),
                device_name: peer.device_name.clone(),
                platform: peer.platform.display_name().to_string(),
                addr: endpoints.first().cloned(),
                iroh_node_id: peer.iroh_node_id.clone(),
                has_direct_endpoint: !endpoints.is_empty(),
            }
        })
        .collect::<Vec<_>>();
    let members = engine.active_members();
    let mut diagnostics = HashMap::new();
    for member in &members {
        let diag = engine.peer_diagnostics(member.device_id);
        diagnostics.insert(
            member.device_id.to_hex(),
            DiagnosticsView {
                last_seen_ms: diag.last_seen_ms,
                last_connected_ms: diag.last_connected_ms,
                last_error: diag.last_error,
                next_retry_ms: diag.next_retry_ms,
            },
        );
    }
    let presence = assemble_presence(
        &engine.device_id().to_hex(),
        &members.iter().map(cli_member).collect::<Vec<_>>(),
        &connected,
        &discovered,
        &diagnostics,
    );
    let connected_peers: Vec<serde_json::Value> = presence
        .peers
        .iter()
        .filter(|peer| peer.connected && !peer.is_self)
        .map(|peer| {
            serde_json::json!({
                "device_id": peer.device_id,
                "tier": peer.transport_tier,
            })
        })
        .collect();
    serde_json::json!({
        "device_id": engine.device_id().to_hex(),
        "device_name": prof.device_name,
        "platform": prof.platform.display_name(),
        "quic_addr": engine.local_quic_addr().to_string(),
        "endpoints": prof.endpoints.iter().map(|endpoint| format!("{}:{} ({:?})", endpoint.ip, endpoint.port, endpoint.tier)).collect::<Vec<_>>(),
        "iroh_node_id": engine.iroh_node_id(),
        "circle_id": snap.as_ref().map(|circle| circle.latest_epoch.body.circle_id.to_hex()),
        "circle_epoch": snap.as_ref().map(|circle| circle.latest_epoch.body.epoch).unwrap_or(0),
        "members": presence.peers.clone(),
        "peers": presence.peers,
        "nearby_unpaired": presence.nearby_unpaired,
        "connected_peers": connected_peers,
    })
}

async fn dispatch_ipc(engine: Arc<UniSyncEngine>, req: IpcRequest) -> IpcResponse {
    match req {
        IpcRequest::Status => ok_json(status_payload(&engine).await),
        IpcRequest::History {
            query,
            pinned_only,
            limit,
        } => match engine.search(&SearchFilter {
            query,
            pinned_only,
            limit,
            ..Default::default()
        }) {
            Ok(items) => {
                let list: Vec<serde_json::Value> = items
                    .into_iter()
                    .map(|r| {
                        serde_json::json!({
                            "id": r.id.to_string(),
                            "type": format!("{:?}", r.primary_type),
                            "preview": r.plain_text_preview().unwrap_or_default(),
                            "pinned": r.is_pinned,
                            "tags": r.tags,
                            "size_bytes": r.total_size_bytes,
                            "origin_device_id": r.origin_device_id.to_hex(),
                            "updated_ms": r.updated_hlc.physical_ms,
                        })
                    })
                    .collect();
                ok_json(serde_json::Value::Array(list))
            }
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::CopyText { text } => {
            match engine
                .capture_local_text(
                    text,
                    None,
                    None,
                    &ClipboardProbe {
                        source_app_name: Some("unisync-cli".into()),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(Some(rec)) => ok_json(serde_json::json!({
                    "id": rec.id.to_string(),
                    "type": format!("{:?}", rec.primary_type),
                    "size_bytes": rec.total_size_bytes,
                })),
                Ok(None) => err_resp("item suppressed by dedup or policy"),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::CopyFiles { paths } => {
            match engine
                .capture_local_files(
                    paths,
                    &ClipboardProbe {
                        source_app_name: Some("unisync-cli".into()),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(Some(rec)) => ok_json(serde_json::json!({
                    "id": rec.id.to_string(),
                    "type": "File",
                    "size_bytes": rec.total_size_bytes,
                })),
                Ok(None) => err_resp("no readable files provided"),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::GetPaste { id } => {
            let rec_opt = if let Some(id_str) = id {
                match Uuid::parse_str(&id_str) {
                    Ok(u) => engine.storage().get_item(u).ok().flatten(),
                    Err(e) => return err_resp(e.to_string()),
                }
            } else {
                engine
                    .search(&SearchFilter {
                        limit: 1,
                        ..Default::default()
                    })
                    .ok()
                    .and_then(|mut v| v.pop())
            };
            match rec_opt {
                Some(r) => ok_json(serde_json::json!({
                    "id": r.id.to_string(),
                    "type": format!("{:?}", r.primary_type),
                    "preview": r.plain_text_preview().unwrap_or_default(),
                    "pinned": r.is_pinned,
                    "tags": r.tags,
                    "size_bytes": r.total_size_bytes,
                    "is_file": r.primary_type == PasteType::File,
                })),
                None => err_resp("no clipboard item found"),
            }
        }
        IpcRequest::PullBlob { item_id, out_path } => {
            let Ok(id) = Uuid::parse_str(&item_id) else {
                return err_resp("invalid UUID");
            };
            let Ok(Some(rec)) = engine.storage().get_item(id) else {
                return err_resp("item not found");
            };
            let Some(bref) = rec.representations.iter().find_map(|r| r.blob_ref.as_ref()) else {
                return err_resp("item has no binary blob");
            };
            match engine
                .pull_remote_blob_to_path(
                    id,
                    bref.blob_hash,
                    bref.total_size_bytes,
                    Some(rec.origin_device_id),
                    &out_path,
                )
                .await
            {
                Ok(saved) => ok_json(serde_json::json!({
                    "saved_to": saved.to_string_lossy(),
                    "bytes": bref.total_size_bytes,
                    "blake3": hex::encode(bref.blob_hash),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::Delete {
            item_id,
            local_only,
        } => match Uuid::parse_str(&item_id) {
            Ok(id) => match engine.delete_item(id, local_only).await {
                Ok(changed) => ok_json(serde_json::json!({ "deleted": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::Pin { item_id, pinned } => match Uuid::parse_str(&item_id) {
            Ok(id) => match engine.set_pinned(id, pinned).await {
                Ok(changed) => ok_json(serde_json::json!({ "pinned": pinned, "changed": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::Tag { item_id, tags } => match Uuid::parse_str(&item_id) {
            Ok(id) => match engine.set_tags(id, tags.clone()).await {
                Ok(changed) => ok_json(serde_json::json!({ "tags": tags, "changed": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::PairShowPin { ttl } => {
            match engine.start_pairing_acceptor(PairingMode::Pin6, ttl) {
                Ok(o) => ok_json(serde_json::json!({
                    "pin6": o.pin6,
                    "expires_at_ms": o.expires_at_ms,
                    "quic_addr": engine.local_quic_addr().to_string(),
                    "iroh_node_id": engine.iroh_node_id(),
                    "endpoints": engine.local_profile().endpoints.iter().map(|e| format!("{}:{}", e.ip, e.port)).collect::<Vec<_>>(),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::PairShowQr { ttl } => {
            match engine.start_pairing_acceptor(PairingMode::QrSecret, ttl) {
                Ok(o) => ok_json(serde_json::json!({
                    "qr_uri": o.qr_uri,
                    "expires_at_ms": o.expires_at_ms,
                    "iroh_node_id": engine.iroh_node_id(),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::PairWithPin { addr, pin } => {
            let res = if let Ok(sock) = addr.parse::<SocketAddr>() {
                engine.pair_with_pin(sock, &pin).await
            } else {
                engine.pair_with_iroh_pin(&addr, &pin).await
            };
            match res {
                Ok(peer) => ok_json(serde_json::json!({
                    "paired_with": peer.device_name,
                    "peer_device_id": peer.device_id.to_hex(),
                    "circle_members": engine.active_members().len(),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::PairWithQr { uri } => match engine.pair_with_qr_uri(&uri).await {
            Ok(peer) => ok_json(serde_json::json!({
                "paired_with": peer.device_name,
                "peer_device_id": peer.device_id.to_hex(),
                "circle_members": engine.active_members().len(),
            })),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::Revoke { device_id, reason } => match DeviceId::from_hex(&device_id) {
            Ok(id) => match engine.revoke_device(id, reason).await {
                Ok(()) => ok_json(serde_json::json!({ "revoked": device_id })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::ExportBackup { path, passphrase } => match engine.export_backup(&passphrase) {
            Ok(bytes) => match std::fs::write(&path, &bytes) {
                Ok(()) => ok_json(serde_json::json!({ "path": path, "bytes": bytes.len() })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::ImportBackup { path, passphrase } => match std::fs::read(&path) {
            Ok(bytes) => match engine.import_backup(&bytes, &passphrase) {
                Ok(count) => ok_json(serde_json::json!({ "imported": count })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::SendFiles { peer, paths, note } => {
            let target_id = DeviceId::from_hex(peer.trim()).ok().or_else(|| {
                let want = peer.trim().to_ascii_lowercase();
                engine
                    .active_members()
                    .into_iter()
                    .find(|m| {
                        m.device_id != engine.device_id()
                            && (m.device_name.to_ascii_lowercase() == want
                                || m.device_name.to_ascii_lowercase().contains(&want)
                                || m.device_id.to_hex().starts_with(&want))
                    })
                    .map(|m| m.device_id)
            });
            let Some(peer_id) = target_id else {
                return err_resp(format!("no circle peer matching '{peer}'"));
            };
            if let Err(error) = engine.ensure_connected(peer_id).await {
                return err_resp(error.to_string());
            }
            match engine.send_files_to_peer(peer_id, paths, note).await {
                Ok(snap) => ok_json(serde_json::to_value(&snap).unwrap_or_default()),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::ListTransfers => {
            let list = engine.list_transfers();
            ok_json(serde_json::to_value(&list).unwrap_or_default())
        }
        IpcRequest::AcceptTransfer { transfer_id, dir } => match Uuid::parse_str(&transfer_id) {
            Ok(id) => match engine.accept_transfer(id, dir).await {
                Ok(snap) => ok_json(serde_json::to_value(&snap).unwrap_or_default()),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::DeclineTransfer {
            transfer_id,
            reason,
        } => match Uuid::parse_str(&transfer_id) {
            Ok(id) => match engine.decline_transfer(id, reason).await {
                Ok(()) => ok_json(serde_json::json!({ "declined": transfer_id })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::CancelTransfer {
            transfer_id,
            reason,
        } => match Uuid::parse_str(&transfer_id) {
            Ok(id) => match engine.cancel_transfer(id, reason).await {
                Ok(()) => ok_json(serde_json::json!({ "cancelled": transfer_id })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
    }
}

fn ok_json(data: serde_json::Value) -> IpcResponse {
    IpcResponse {
        ok: true,
        data,
        error: None,
    }
}

fn err_resp(msg: impl Into<String>) -> IpcResponse {
    IpcResponse {
        ok: false,
        data: serde_json::Value::Null,
        error: Some(msg.into()),
    }
}

async fn run_client(data_dir: &Path, cmd: Commands) -> Result<(), i32> {
    let ep_path = endpoint_file_path(data_dir);
    let raw = std::fs::read_to_string(&ep_path).map_err(|_| {
        if let Some(owner) = unisync_presence::read_live_owner(data_dir) {
            eprintln!(
                "UniSync data directory is owned by the {} process (pid {}). `unisync` commands use `unisync daemon`, which cannot start while that owner holds the directory.",
                owner.role, owner.pid
            );
        } else {
            eprintln!(
                "UniSync daemon is not running (missing {}). Start it with `unisync daemon`.",
                ep_path.display()
            );
        }
        3 // Exit code 3 = daemon not running
    })?;
    let ep: CliEndpointFile = serde_json::from_str(&raw).map_err(|e| {
        eprintln!("corrupt cli-endpoint.json: {e}");
        1
    })?;

    let mut plain_paste_only = false;
    let req = match cmd {
        Commands::Status => IpcRequest::Status,
        Commands::History {
            limit,
            pinned,
            json: _,
        } => IpcRequest::History {
            query: None,
            pinned_only: pinned,
            limit,
        },
        Commands::Search { query, limit } => IpcRequest::History {
            query: Some(query),
            pinned_only: false,
            limit,
        },
        Commands::Copy { text, file } => {
            if !file.is_empty() {
                IpcRequest::CopyFiles { paths: file }
            } else {
                let body = match text {
                    Some(t) => t,
                    None => {
                        let mut buf = String::new();
                        let _ = io::stdin().read_to_string(&mut buf);
                        buf
                    }
                };
                IpcRequest::CopyText { text: body }
            }
        }
        Commands::Paste { id, json } => {
            plain_paste_only = !json;
            IpcRequest::GetPaste { id }
        }
        Commands::Pull { item_id, out_path } => IpcRequest::PullBlob { item_id, out_path },
        Commands::Delete {
            item_id,
            local_only,
        } => IpcRequest::Delete {
            item_id,
            local_only,
        },
        Commands::Pin { item_id, unpin } => IpcRequest::Pin {
            item_id,
            pinned: !unpin,
        },
        Commands::Tag { item_id, tags } => IpcRequest::Tag { item_id, tags },
        Commands::Pair { action } => match action {
            PairCmd::ShowPin { ttl } => IpcRequest::PairShowPin { ttl },
            PairCmd::ShowQr { ttl } => IpcRequest::PairShowQr { ttl },
            PairCmd::Pin { addr, pin } => IpcRequest::PairWithPin { addr, pin },
            PairCmd::Qr { uri } => IpcRequest::PairWithQr { uri },
            PairCmd::Revoke { device_id, reason } => IpcRequest::Revoke { device_id, reason },
        },
        Commands::Backup { action } => match action {
            BackupCmd::Export { path, passphrase } => IpcRequest::ExportBackup { path, passphrase },
            BackupCmd::Import { path, passphrase } => IpcRequest::ImportBackup { path, passphrase },
        },
        Commands::Send { peer, paths, note } => IpcRequest::SendFiles { peer, paths, note },
        Commands::Transfers => IpcRequest::ListTransfers,
        Commands::Transfer { action } => match action {
            TransferCmd::Accept { transfer_id, dir } => {
                IpcRequest::AcceptTransfer { transfer_id, dir }
            }
            TransferCmd::Decline {
                transfer_id,
                reason,
            } => IpcRequest::DeclineTransfer {
                transfer_id,
                reason,
            },
            TransferCmd::Cancel {
                transfer_id,
                reason,
            } => IpcRequest::CancelTransfer {
                transfer_id,
                reason,
            },
        },
        Commands::Daemon { .. } | Commands::Update { .. } => unreachable!(),
    };

    let mut stream = TcpStream::connect(&ep.addr).await.map_err(|e| {
        eprintln!("Failed to connect to UniSync daemon at {}: {e}", ep.addr);
        3
    })?;

    let mut line = serde_json::to_string(&IpcEnvelope {
        token: ep.bearer_token,
        req,
    })
    .unwrap();
    line.push('\n');
    stream.write_all(line.as_bytes()).await.map_err(|_| 1)?;

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).await.map_err(|_| 1)?;
    let resp: IpcResponse = serde_json::from_str(&resp_line).map_err(|e| {
        eprintln!("Invalid IPC response: {e}");
        1
    })?;

    if !resp.ok {
        eprintln!("Error: {}", resp.error.unwrap_or_else(|| "unknown".into()));
        return Err(1);
    }

    if plain_paste_only {
        if let Some(text) = resp.data.get("preview").and_then(|v| v.as_str()) {
            print!("{text}");
            return Ok(());
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&resp.data).unwrap_or_default()
    );
    Ok(())
}

async fn run_update_command(
    data_dir: &Path,
    action: UpdateCmd,
) -> Result<(), Box<dyn std::error::Error>> {
    match action {
        UpdateCmd::Check { feed_url } => {
            let current = env!("CARGO_PKG_VERSION");
            let target = UpdateTarget::current();
            let res =
                check_sparkle_appcast(&feed_url, current, &target, pinned_sparkle_public_key())
                    .await?;
            println!("{}", serde_json::to_string_pretty(&res)?);
        }
        UpdateCmd::Install { feed_url, out_dir } => {
            let pub_key = pinned_sparkle_public_key()
                .ok_or("No pinned Sparkle Ed25519 key (SUPublicEDKey) in this local dev build")?;
            let current = env!("CARGO_PKG_VERSION");
            let target = UpdateTarget::current();
            let check = check_sparkle_appcast(&feed_url, current, &target, Some(pub_key)).await?;
            if !check.update_available {
                println!("UniSync v{current} is already up to date.");
                return Ok(());
            }
            let dir = out_dir.unwrap_or_else(|| data_dir.join("updates"));
            let dl = download_and_verify_update(&check, pub_key, &dir, |done, total| {
                if total > 0 {
                    eprint!(
                        "\rDownloading v{}: {} / {} bytes",
                        check.latest_version, done, total
                    );
                }
            })
            .await?;
            eprintln!();
            let msg = apply_verified_update(&dl)?;
            println!("{msg}");
        }
        UpdateCmd::Keygen => {
            let kp = generate_sparkle_keypair();
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "SPARKLE_ED_PRIVATE_KEY": kp.private_seed_b64,
                    "SUPublicEDKey": kp.public_key_b64,
                    "note": "Store SPARKLE_ED_PRIVATE_KEY in GitHub Actions Secrets (never commit it!). CI automatically derives SUPublicEDKey and injects it into Info.plist and all platforms."
                }))?
            );
        }
        UpdateCmd::Pubkey { private_key } => {
            let priv_b64 = private_key
                .or_else(|| std::env::var("SPARKLE_ED_PRIVATE_KEY").ok())
                .ok_or("provide --private-key or set SPARKLE_ED_PRIVATE_KEY")?;
            let pub_b64 = derive_sparkle_public_key(&priv_b64)?;
            println!("{pub_b64}");
        }
        UpdateCmd::Sign { file, private_key } => {
            let priv_b64 = private_key
                .or_else(|| std::env::var("SPARKLE_ED_PRIVATE_KEY").ok())
                .ok_or("provide --private-key or set SPARKLE_ED_PRIVATE_KEY")?;
            let (sig, len, sha) = sign_update_file(&priv_b64, &file)?;
            println!("sparkle:edSignature=\"{sig}\" length=\"{len}\" unisync:sha256=\"{sha}\"");
        }
        UpdateCmd::GenerateAppcast {
            version,
            build,
            base_url,
            dist_dir,
            out,
            private_key,
            notes,
        } => {
            let priv_b64 = private_key
                .or_else(|| std::env::var("SPARKLE_ED_PRIVATE_KEY").ok())
                .filter(|s| !s.trim().is_empty());

            let clean_base = base_url.trim_end_matches('/');
            let mut files = Vec::new();
            collect_release_files(&dist_dir, &mut files);
            files.sort();

            let mut best_by_target: std::collections::BTreeMap<
                (&'static str, &'static str),
                (u8, PathBuf, &'static str, Option<&'static str>),
            > = std::collections::BTreeMap::new();
            for path in files {
                let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Some((os, arch, mime, min_sys, priority)) = classify_release_asset(file_name)
                else {
                    continue;
                };
                let replace = best_by_target
                    .get(&(os, arch))
                    .map(|(cur_p, _, _, _)| priority > *cur_p)
                    .unwrap_or(true);
                if replace {
                    best_by_target.insert((os, arch), (priority, path, mime, min_sys));
                }
            }

            let mut items = Vec::new();
            for ((os, arch), (_, path, mime, min_sys)) in best_by_target {
                let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                let (ed_signature, length, sha256) = if let Some(ref key) = priv_b64 {
                    let (s, l, h) = sign_update_file(key, &path)?;
                    (Some(s), l, Some(h))
                } else {
                    let meta = std::fs::metadata(&path)?;
                    (None, meta.len(), None)
                };
                items.push(SparkleItem {
                    title: format!("UniSync {version} ({os} {arch})"),
                    version: build.clone(),
                    short_version: version.clone(),
                    channel: None,
                    minimum_system_version: min_sys.map(String::from),
                    pub_date: None,
                    release_notes: notes.clone(),
                    enclosure: SparkleEnclosure {
                        url: format!("{clean_base}/{file_name}"),
                        length,
                        mime_type: mime.to_string(),
                        os: Some(os.to_string()),
                        arch: Some(arch.to_string()),
                        ed_signature,
                        sha256,
                    },
                });
            }

            let xml =
                generate_sparkle_appcast_xml("UniSync Updates", DEFAULT_SPARKLE_FEED_URL, &items);
            if let Some(parent) = out.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(&out, xml)?;
            println!(
                "Generated Sparkle 2.0 appcast with {} platform entries at {}",
                items.len(),
                out.display()
            );
        }
    }
    Ok(())
}

fn collect_release_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_release_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn classify_release_asset(
    name: &str,
) -> Option<(
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    u8,
)> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".app.tar.gz")
        || (lower.contains("mac") && lower.ends_with(".zip"))
        || lower.ends_with(".dmg")
    {
        let arch = if lower.contains("x86_64") || lower.contains("x64") {
            "x86_64"
        } else if lower.contains("universal") {
            "universal"
        } else {
            "aarch64"
        };
        let priority = if lower.ends_with(".app.tar.gz") {
            30
        } else if lower.ends_with(".zip") {
            20
        } else {
            10
        };
        return Some((
            "macos",
            arch,
            "application/octet-stream",
            Some("13.0"),
            priority,
        ));
    }
    if lower.ends_with(".exe") || lower.ends_with(".msi") {
        let arch = if lower.contains("arm64") || lower.contains("aarch64") {
            "aarch64"
        } else {
            "x86_64"
        };
        // Skip raw unbundled CLI binaries (`unisync*.exe`, `unisync-mcp*.exe`, `unisync-relay*.exe`)
        if lower == "unisync.exe"
            || lower.starts_with("unisync-mcp")
            || lower.starts_with("unisync-relay")
            || lower.starts_with("unisync-windows-")
        {
            return None;
        }
        let priority = if lower.ends_with(".exe") { 20 } else { 10 };
        return Some(("windows", arch, "application/octet-stream", None, priority));
    }
    if lower.ends_with(".appimage") || lower.ends_with(".deb") {
        let arch = if lower.contains("arm64") || lower.contains("aarch64") {
            "aarch64"
        } else {
            "x86_64"
        };
        let priority = if lower.ends_with(".appimage") { 20 } else { 10 };
        return Some(("linux", arch, "application/octet-stream", None, priority));
    }
    if lower.ends_with(".apk") {
        return Some((
            "android",
            "arm64-v8a",
            "application/vnd.android.package-archive",
            None,
            20,
        ));
    }
    if lower.contains("extension") && lower.ends_with(".zip") {
        return Some(("browser", "universal", "application/zip", None, 20));
    }
    if lower.ends_with(".ipa") || (lower.contains("ios") && lower.ends_with(".zip")) {
        let priority = if lower.ends_with(".ipa") { 20 } else { 10 };
        return Some(("ios", "aarch64", "application/octet-stream", None, priority));
    }
    None
}
