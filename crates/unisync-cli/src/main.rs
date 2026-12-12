mod android_migration;

use clap::{Parser, Subcommand};
use directories::ProjectDirs;
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use tracing::info;
use unisync_cli::{
    load_owner_endpoint, run_native_host_stdio, serve_owner_ipc, transact, IpcRequest,
};
use unisync_core::{
    apply_verified_update, check_sparkle_appcast, classify_smart_lens, derive_sparkle_public_key,
    detect_entities, download_and_verify_update, generate_sparkle_appcast_xml,
    generate_sparkle_keypair, pinned_sparkle_public_key, sign_update_file, EngineConfig,
    EngineEvent, OtpCaptureInput, SparkleEnclosure, SparkleItem, UniSyncEngine, UpdateTarget,
    DEFAULT_QUIC_PORT, DEFAULT_SPARKLE_FEED_URL,
};
use unisync_protocol::{OtpChannel, PlatformKind};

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
        #[arg(long, env = "UNISYNC_RELAY_URL")]
        relay_url: Option<String>,
        /// Optional Bearer token for the Tier 4 offline relay
        #[arg(long, env = "UNISYNC_RELAY_TOKEN")]
        relay_token: Option<String>,
    },
    /// Print daemon status, device ID, circle epoch, and active peers
    Status,
    /// List recent clipboard items
    History {
        #[arg(short, long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        pinned: bool,
        /// Optional Smart Lens filter (codes, notes, web_contacts, dev_design, media, files)
        #[arg(long)]
        lens: Option<String>,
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
    /// Manage ephemeral cross-device one-time verification codes (OTP)
    Otp {
        #[command(subcommand)]
        action: OtpCmd,
    },
    /// Run the Chrome/Firefox WebExtensions Native Messaging stdio host bridged to local IPC
    NativeHost,
    /// Export or verify a v0.2.0 Android migration archive.
    AndroidMigration {
        #[command(subcommand)]
        action: android_migration::MigrationCommand,
    },
}

#[derive(Subcommand)]
enum OtpCmd {
    /// List active (unexpired) verification codes
    List {
        #[arg(long)]
        json: bool,
    },
    /// Extract and sync an OTP locally from text or stdin (privacy-preserving: code only)
    Capture {
        /// Raw message text containing a verification code (omit to read UTF-8 from stdin)
        text: Option<String>,
        /// Source channel: sms, email, notification, clipboard, imap, shortcut
        #[arg(long, default_value = "clipboard")]
        channel: String,
        #[arg(long)]
        sender: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        app_name: Option<String>,
    },
    /// Mark an OTP as consumed across the Circle (optionally burning/deleting immediately)
    Consume {
        item_id: String,
        #[arg(long)]
        burn: bool,
    },
    /// Dismiss an OTP classification across the Circle (optionally suppressing its sender)
    Dismiss {
        item_id: String,
        #[arg(long)]
        suppress_sender: bool,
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
    /// Extract a version's release notes from CHANGELOG.md (fails if missing or empty)
    ExtractChangelog {
        #[arg(long, default_value = "CHANGELOG.md")]
        changelog: PathBuf,
        #[arg(long)]
        version: String,
        #[arg(long)]
        out: Option<PathBuf>,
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
        #[arg(long)]
        notes_file: Option<PathBuf>,
        #[arg(long)]
        changelog: Option<PathBuf>,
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
    Export {
        path: PathBuf,
        /// Optional passphrase (omit to prompt interactively without exposing it in process args)
        passphrase: Option<String>,
    },
    Import {
        path: PathBuf,
        /// Optional passphrase (omit to prompt interactively without exposing it in process args)
        passphrase: Option<String>,
    },
}

fn default_data_dir() -> PathBuf {
    ProjectDirs::from("org", "unisync", "UniSync")
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".unisync-data"))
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
            relay_token,
        } => {
            if let Err(e) = run_daemon(
                data_dir,
                name,
                port,
                !no_mdns,
                !no_iroh,
                relay_url,
                relay_token,
            )
            .await
            {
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
        Commands::AndroidMigration { action } => {
            if let Err(error) = android_migration::run(action) {
                eprintln!("Android migration: {error}");
                std::process::exit(1);
            }
        }
        Commands::Otp { action } => {
            if let Err(code) = run_otp_command(&data_dir, action).await {
                std::process::exit(code);
            }
        }
        Commands::NativeHost => {
            if let Err(err) = run_native_host_stdio(&data_dir).await {
                eprintln!("native-host error: {err}");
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

async fn wait_for_shutdown_signal() -> io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            res = tokio::signal::ctrl_c() => res,
            _ = term.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
    }
}

async fn run_daemon(
    data_dir: PathBuf,
    name: Option<String>,
    port: u16,
    enable_mdns: bool,
    enable_iroh: bool,
    relay_url: Option<String>,
    relay_token: Option<String>,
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
    cfg.relay_url = relay_url.filter(|s| !s.trim().is_empty());
    cfg.relay_token = relay_token.filter(|s| !s.trim().is_empty());

    let engine = UniSyncEngine::start(cfg).await?;
    let owner_ipc = serve_owner_ipc(engine.clone(), &data_dir).await?;

    // Log remote paste arrivals without exposing plaintext clipboard contents in logs
    {
        let mut rx = engine.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) => {
                        info!(
                            "REMOTE PASTE received id={} type={:?} size_bytes={}",
                            rec.id, rec.primary_type, rec.total_size_bytes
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
        owner_ipc.addr
    );

    wait_for_shutdown_signal().await?;
    info!("Shutting down UniSync daemon...");
    drop(owner_ipc);
    engine.shutdown();
    Ok(())
}

fn resolve_client_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        return path;
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(path),
        Err(_) => path,
    }
}

fn resolve_passphrase(provided: Option<String>, confirm: bool) -> Result<String, i32> {
    if let Some(p) = provided {
        return Ok(p);
    }
    let pw = zeroize::Zeroizing::new(rpassword::prompt_password("Backup passphrase: ").map_err(
        |e| {
            eprintln!("Failed to read passphrase: {e}");
            1
        },
    )?);
    if confirm {
        let again = zeroize::Zeroizing::new(
            rpassword::prompt_password("Confirm passphrase: ").map_err(|e| {
                eprintln!("Failed to read confirmation passphrase: {e}");
                1
            })?,
        );
        if *pw != *again {
            eprintln!("Passphrases do not match.");
            return Err(1);
        }
    }
    Ok(pw.to_string())
}

async fn run_client(data_dir: &Path, cmd: Commands) -> Result<(), i32> {
    load_owner_endpoint(data_dir)?;
    let mut plain_paste_only = false;
    let mut format_history_text = false;
    let req = match cmd {
        Commands::Status => IpcRequest::Status,
        Commands::History {
            limit,
            pinned,
            lens,
            json,
        } => {
            format_history_text = !json;
            IpcRequest::History {
                query: None,
                smart_lens: lens,
                pinned_only: pinned,
                limit,
            }
        }
        Commands::Search { query, limit } => IpcRequest::History {
            query: Some(query),
            smart_lens: None,
            pinned_only: false,
            limit,
        },
        Commands::Copy { text, file } => {
            if !file.is_empty() {
                IpcRequest::CopyFiles {
                    paths: file.into_iter().map(resolve_client_path).collect(),
                }
            } else {
                let body = match text {
                    Some(t) => t,
                    None => {
                        let mut buf = String::new();
                        if let Err(err) = io::stdin().read_to_string(&mut buf) {
                            eprintln!("Failed reading UTF-8 from stdin: {err}");
                            return Err(1);
                        }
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
        Commands::Pull { item_id, out_path } => IpcRequest::PullBlob {
            item_id,
            out_path: resolve_client_path(out_path),
        },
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
            BackupCmd::Export { path, passphrase } => IpcRequest::ExportBackup {
                path: resolve_client_path(path),
                passphrase: resolve_passphrase(passphrase, true)?,
            },
            BackupCmd::Import { path, passphrase } => IpcRequest::ImportBackup {
                path: resolve_client_path(path),
                passphrase: resolve_passphrase(passphrase, false)?,
            },
        },
        Commands::Send { peer, paths, note } => IpcRequest::SendFiles {
            peer,
            paths: paths.into_iter().map(resolve_client_path).collect(),
            note,
        },
        Commands::Transfers => IpcRequest::ListTransfers,
        Commands::Transfer { action } => match action {
            TransferCmd::Accept { transfer_id, dir } => IpcRequest::AcceptTransfer {
                transfer_id,
                dir: dir.map(resolve_client_path),
            },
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
        Commands::Daemon { .. }
        | Commands::Update { .. }
        | Commands::AndroidMigration { .. }
        | Commands::Otp { .. }
        | Commands::NativeHost => {
            unreachable!()
        }
    };

    let resp = transact(data_dir, req).await?;

    if !resp.ok {
        eprintln!("Error: {}", resp.error.unwrap_or_else(|| "unknown".into()));
        return Err(1);
    }

    if plain_paste_only {
        if let Some(text) = resp
            .data
            .get("text")
            .and_then(|v| v.as_str())
            .or_else(|| resp.data.get("preview").and_then(|v| v.as_str()))
        {
            print!("{text}");
            return Ok(());
        }
    }
    if format_history_text {
        if let Some(items) = resp.data.as_array() {
            for item in items {
                let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("-");
                let kind = item.get("type").and_then(|v| v.as_str()).unwrap_or("?");
                let pin = if item.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false) {
                    "*"
                } else {
                    " "
                };
                let preview: String = item
                    .get("preview")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .replace(['\r', '\n'], " ")
                    .chars()
                    .take(80)
                    .collect();
                println!("{pin} {id} [{kind}] {preview}");
            }
            return Ok(());
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&resp.data).unwrap_or_default()
    );
    Ok(())
}

async fn run_otp_command(data_dir: &Path, action: OtpCmd) -> Result<(), i32> {
    let mut format_list_text = false;
    let req = match action {
        OtpCmd::List { json } => {
            format_list_text = !json;
            IpcRequest::ActiveOtps
        }
        OtpCmd::Capture {
            text,
            channel,
            sender,
            title,
            app_name,
        } => {
            let raw_text = match text {
                Some(t) => t,
                None => {
                    let mut buf = String::new();
                    if let Err(err) = io::stdin().read_to_string(&mut buf) {
                        eprintln!("Failed reading UTF-8 from stdin: {err}");
                        return Err(1);
                    }
                    buf
                }
            };
            let parsed_channel = OtpChannel::from_str_loose(&channel).ok_or_else(|| {
                eprintln!(
                    "Invalid channel '{channel}' (expected sms, email, notification, clipboard, imap, or shortcut)"
                );
                1
            })?;
            IpcRequest::CaptureOtp {
                input: OtpCaptureInput {
                    raw_text,
                    title,
                    sender,
                    app_id: None,
                    app_name,
                    channel: parsed_channel,
                    received_at_ms: 0,
                },
            }
        }
        OtpCmd::Consume { item_id, burn } => IpcRequest::ConsumeOtp { item_id, burn },
        OtpCmd::Dismiss {
            item_id,
            suppress_sender,
        } => IpcRequest::DismissOtp {
            item_id,
            suppress_sender,
        },
    };

    // Prefer live IPC when UniSync Desktop or daemon owns `data_dir`; fall back to a
    // short-lived local offline engine when no owner process is running.
    let data = if load_owner_endpoint(data_dir).is_ok() {
        match transact(data_dir, req).await {
            Ok(resp) if resp.ok => resp.data,
            Ok(resp) => {
                eprintln!("Error: {}", resp.error.unwrap_or_else(|| "unknown".into()));
                return Err(1);
            }
            Err(code) => return Err(code),
        }
    } else {
        run_otp_offline(data_dir, req).await?
    };

    if format_list_text {
        if let Some(items) = data.as_array() {
            if items.is_empty() {
                println!("No active verification codes.");
                return Ok(());
            }
            for item in items {
                let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("-");
                let otp = &item["otp_info"];
                let code = otp
                    .get("code")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| item.get("preview").and_then(|v| v.as_str()).unwrap_or(""));
                let svc = otp
                    .get("service_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown");
                let chan = otp.get("channel").and_then(|v| v.as_str()).unwrap_or("?");
                let status = if otp.get("consumed_at_ms").and_then(|v| v.as_u64()).is_some() {
                    "used"
                } else {
                    "active"
                };
                println!("{id}  {code:<10}  {svc:<16}  [{chan}]  ({status})");
            }
            return Ok(());
        }
    }

    println!("{}", serde_json::to_string_pretty(&data).unwrap_or_default());
    Ok(())
}

async fn run_otp_offline(data_dir: &Path, req: IpcRequest) -> Result<serde_json::Value, i32> {
    if let Err(err) = std::fs::create_dir_all(data_dir) {
        eprintln!("Failed creating data directory: {err}");
        return Err(1);
    }
    let _owner = match unisync_presence::try_acquire_data_dir(data_dir, "cli-offline") {
        Ok(lock) => lock,
        Err(err) => {
            eprintln!("UniSync data directory is locked by another process: {err}");
            return Err(1);
        }
    };
    let platform = if cfg!(target_os = "macos") {
        PlatformKind::MacOs
    } else if cfg!(windows) {
        PlatformKind::Windows
    } else {
        PlatformKind::Linux
    };
    let mut cfg = EngineConfig::default_for(
        data_dir.to_path_buf(),
        "UniSync CLI".to_string(),
        platform,
    );
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;

    let engine = match UniSyncEngine::start(cfg).await {
        Ok(eng) => eng,
        Err(err) => {
            eprintln!("Failed starting offline UniSync engine: {err}");
            return Err(1);
        }
    };

    let result: Result<serde_json::Value, String> = match req {
        IpcRequest::ActiveOtps => engine
            .list_active_otps()
            .map(|items| {
                serde_json::Value::Array(
                    items
                        .iter()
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
                                "expires_at_ms": r.expires_at_ms,
                                "otp_info": r.otp_info,
                                "smart_lens": classify_smart_lens(r),
                                "detected_entities": detect_entities(r),
                            })
                        })
                        .collect(),
                )
            })
            .map_err(|e| e.to_string()),
        IpcRequest::CaptureOtp { input } => match engine.capture_otp(input).await {
            Ok(Some(r)) => Ok(serde_json::json!({
                "id": r.id.to_string(),
                "type": format!("{:?}", r.primary_type),
                "preview": r.plain_text_preview().unwrap_or_default(),
                "expires_at_ms": r.expires_at_ms,
                "otp_info": r.otp_info,
                "smart_lens": classify_smart_lens(&r),
                "detected_entities": detect_entities(&r),
            })),
            Ok(None) => Ok(serde_json::Value::Null),
            Err(e) => Err(e.to_string()),
        },
        IpcRequest::ConsumeOtp { item_id, burn } => match uuid::Uuid::parse_str(item_id.trim()) {
            Ok(id) => engine
                .consume_otp(id, burn)
                .await
                .map(|changed| serde_json::json!({ "consumed": changed, "burned": burn }))
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        },
        IpcRequest::DismissOtp {
            item_id,
            suppress_sender,
        } => match uuid::Uuid::parse_str(item_id.trim()) {
            Ok(id) => engine
                .dismiss_otp(id, suppress_sender)
                .await
                .map(|changed| {
                    serde_json::json!({
                        "dismissed": changed,
                        "suppressed": suppress_sender
                    })
                })
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        },
        _ => Err("unsupported offline OTP request".into()),
    };

    engine.shutdown();
    match result {
        Ok(val) => Ok(val),
        Err(msg) => {
            eprintln!("Error: {msg}");
            Err(1)
        }
    }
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
        UpdateCmd::ExtractChangelog {
            changelog,
            version,
            out,
        } => {
            let content = std::fs::read_to_string(&changelog)?;
            let section = unisync_core::extract_changelog_section(&content, &version)
                .ok_or_else(|| {
                    format!(
                        "CHANGELOG entry for version {version} is missing or empty in {}",
                        changelog.display()
                    )
                })?;
            if let Some(path) = out {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)?;
                    }
                }
                std::fs::write(&path, format!("{section}\n"))?;
                println!(
                    "Extracted changelog for v{} to {}",
                    version.trim_start_matches(['v', 'V']),
                    path.display()
                );
            } else {
                println!("{section}");
            }
        }
        UpdateCmd::GenerateAppcast {
            version,
            build,
            base_url,
            dist_dir,
            out,
            private_key,
            notes,
            notes_file,
            changelog,
        } => {
            let html_notes: Option<String> = if let Some(changelog_path) = changelog {
                let raw = std::fs::read_to_string(&changelog_path)?;
                let section = unisync_core::extract_changelog_section(&raw, &version)
                    .ok_or_else(|| {
                        format!(
                            "CHANGELOG entry for version {version} is missing or empty in {}",
                            changelog_path.display()
                        )
                    })?;
                Some(unisync_core::render_sparkle_release_notes_html(
                    &version, &section,
                ))
            } else if let Some(file_path) = notes_file {
                let raw = std::fs::read_to_string(&file_path)?;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(format!("release notes file {} is empty", file_path.display()).into());
                }
                if trimmed.starts_with('<') {
                    Some(trimmed.to_string())
                } else {
                    Some(unisync_core::render_sparkle_release_notes_html(
                        &version, trimmed,
                    ))
                }
            } else {
                notes
            };
            let plain_notes: Option<String> = html_notes
                .as_deref()
                .map(unisync_core::release_notes_to_plain_text)
                .filter(|s| !s.is_empty());
            let pub_date = unisync_core::format_rfc2822_utc_now();

            let priv_b64 = private_key
                .or_else(|| std::env::var("SPARKLE_ED_PRIVATE_KEY").ok())
                .filter(|s| !s.trim().is_empty());

            let clean_base = base_url.trim_end_matches('/');
            let mut files = Vec::new();
            collect_release_files(&dist_dir, &mut files);
            files.sort();

            type ReleaseTargetKey = (&'static str, &'static str);
            type BestReleaseAsset = (u8, PathBuf, &'static str, Option<&'static str>);
            let mut best_by_target: std::collections::BTreeMap<
                ReleaseTargetKey,
                BestReleaseAsset,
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
                    pub_date: Some(pub_date.clone()),
                    release_notes: release_notes_for_target(
                        os,
                        html_notes.as_deref(),
                        plain_notes.as_deref(),
                    ),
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
        let arch = if lower.contains("arm64") || lower.contains("aarch64") {
            "arm64-v8a"
        } else if lower.contains("armeabi") || lower.contains("armv7") {
            "armeabi-v7a"
        } else if lower.contains("x86_64") || lower.contains("x64") || lower.contains("amd64") {
            "x86_64"
        } else {
            "universal"
        };
        return Some((
            "android",
            arch,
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

/// Only macOS uses Sparkle 2's native WebView for `<description>`; all other platforms
/// (Windows, Linux, Android, iOS, Browser) receive clean plain-text release notes so both
/// current and older clients render readable changelogs instead of raw HTML/CSS.
fn release_notes_for_target(
    os: &str,
    html_notes: Option<&str>,
    plain_notes: Option<&str>,
) -> Option<String> {
    if os == "macos" {
        html_notes.map(str::to_string)
    } else {
        plain_notes.or(html_notes).map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appcast_release_notes_use_html_only_for_macos() {
        let html = unisync_core::render_sparkle_release_notes_html(
            "0.5.3",
            "### Fixed\n- Fixed Windows updater lock handling.\n",
        );
        let plain = unisync_core::release_notes_to_plain_text(&html);

        let mac = release_notes_for_target("macos", Some(&html), Some(&plain)).unwrap();
        assert!(mac.starts_with("<!doctype html>"));
        assert!(mac.contains("<style>"));

        for os in ["windows", "linux", "android", "ios", "browser"] {
            let notes = release_notes_for_target(os, Some(&html), Some(&plain)).unwrap();
            assert!(!notes.contains("<!doctype html>"), "{os} should not receive raw HTML");
            assert!(!notes.contains("<style>"), "{os} should not receive raw CSS");
            assert!(notes.contains("Fixed"));
            assert!(notes.contains("• Fixed Windows updater lock handling."));
        }
    }
}
