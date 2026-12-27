mod android_migration;

use clap::{Parser, Subcommand};
use directories::ProjectDirs;
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use tracing::info;
use unisync_cli::{
    acquire_and_cleanup_stale_owner_endpoint, dispatch_ipc_local, has_owner_endpoint,
    load_owner_endpoint, run_native_host_stdio, serve_owner_ipc, transact, DaemonEventMonitor,
    IpcRequest,
};
use unisync_core::{
    apply_verified_update, check_sparkle_appcast, derive_sparkle_public_key,
    download_and_verify_update, generate_sparkle_appcast_xml, generate_sparkle_keypair,
    pinned_sparkle_public_key, sign_update_file, EngineConfig, OtpCaptureInput, SparkleEnclosure,
    SparkleItem, UniSyncEngine, UpdateTarget, DEFAULT_QUIC_PORT, DEFAULT_SPARKLE_FEED_URL,
};
use unisync_protocol::{OtpChannel, PlatformKind, SpaceId};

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
        /// Optional Space filter (all, personal, work)
        #[arg(long)]
        space: Option<String>,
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
    /// Trigger the Quick Copied Stack overlay via the running UniSync desktop owner (Wayland / scripting)
    Stack {
        #[arg(long)]
        json: bool,
    },
    /// Trigger the Quick Shelf bottom overlay via the running UniSync desktop owner (Wayland / scripting)
    Shelf {
        #[arg(long)]
        json: bool,
    },
    /// Pop and paste the next queued item from the Paste Stack via the running UniSync desktop owner
    PasteNext {
        #[arg(long)]
        json: bool,
    },
    /// Manage UniSync Spaces auto-routing rules and item Space assignments (Personal | Work)
    Space {
        #[command(subcommand)]
        action: SpaceCmd,
    },
    /// Inspect LAN Team Circles and the quarantined Team Inbox
    Team {
        #[command(subcommand)]
        action: TeamCmd,
    },
    /// Export or verify a v0.2.0 Android migration archive.
    AndroidMigration {
        #[command(subcommand)]
        action: android_migration::MigrationCommand,
    },
}

#[derive(Subcommand)]
enum SpaceCmd {
    /// List configured Personal / Work Space auto-routing rules
    ListRules {
        #[arg(long)]
        json: bool,
    },
    /// Reassign a clipboard item to the Personal or Work Space
    Set {
        /// Clipboard item UUID
        item_id: String,
        /// Target Space (`personal` or `work`)
        space: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum TeamCmd {
    /// List locally tracked LAN Team Circles
    List {
        /// Include expired, left, revoked, and dissolved Team Circles
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// List quarantined items in the LAN Team Inbox
    Inbox {
        /// Optional Team Circle ID (32-char hex), name, or monogram filter
        #[arg(long)]
        circle: Option<String>,
        /// Maximum number of inbox items to list
        #[arg(short, long, default_value_t = 20)]
        limit: u32,
        /// Include dismissed Team Inbox items
        #[arg(long)]
        include_dismissed: bool,
        #[arg(long)]
        json: bool,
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
    /// Display a 6-digit PIN for a new device; let it in with `pair approve`
    ShowPin {
        #[arg(long, default_value_t = 180)]
        ttl: u64,
    },
    /// Display a `unisync://pair/v1/...` QR pairing URI; let the device in with `pair approve`
    ShowQr {
        #[arg(long, default_value_t = 180)]
        ttl: u64,
    },
    /// Join an existing circle using `host:port` OR an `iroh` NodeId and a 6-digit SPAKE2 PIN
    Pin {
        addr: String,
        pin: String,
        /// Leave the current circle even though it has other devices
        #[arg(long)]
        replace_circle: bool,
    },
    /// Join an existing circle using a `unisync://pair/v1/...` QR URI
    Qr {
        uri: String,
        /// Leave the current circle even though it has other devices
        #[arg(long)]
        replace_circle: bool,
    },
    /// Show the device waiting to join this circle, if any
    Request,
    /// Let the waiting device join (take the request ID from `pair request`)
    Approve { request_id: uuid::Uuid },
    /// Turn the waiting device away
    Deny { request_id: uuid::Uuid },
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
        Commands::Space { action } => {
            if let Err(code) = run_space_command(&data_dir, action).await {
                std::process::exit(code);
            }
        }
        Commands::Team { action } => {
            if let Err(code) = run_team_command(&data_dir, action).await {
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
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_shutdown};
        let mut sig_c = ctrl_c()?;
        let mut sig_break = ctrl_break().ok();
        let mut sig_close = ctrl_close().ok();
        let mut sig_shutdown = ctrl_shutdown().ok();
        tokio::select! {
            _ = sig_c.recv() => Ok(()),
            _ = async {
                match sig_break.as_mut() {
                    Some(s) => {
                        let _ = s.recv().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => Ok(()),
            _ = async {
                match sig_close.as_mut() {
                    Some(s) => {
                        let _ = s.recv().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => Ok(()),
            _ = async {
                match sig_shutdown.as_mut() {
                    Some(s) => {
                        let _ = s.recv().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => Ok(()),
        }
    }
    #[cfg(not(any(unix, windows)))]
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
    // Acquire exclusive `instance.lock` BEFORE clearing any stale cli-endpoint.json from a prior
    // abrupt daemon crash so concurrent startups can never unlink a live owner's endpoint.
    let _data_owner = acquire_and_cleanup_stale_owner_endpoint(&data_dir, "daemon")?;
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

    // Consume the overflow-safe reliable event stream (lossless urgent lane + broadcast lane +
    // snapshot reconciliation on non-urgent lag) without exposing plaintext clipboard contents.
    let event_monitor = DaemonEventMonitor::spawn(engine.clone());

    info!(
        "UniSync headless daemon ready: device_id={} quic={} ipc={}",
        engine.device_id(),
        engine.local_quic_addr(),
        owner_ipc.addr
    );

    wait_for_shutdown_signal().await?;
    info!("Shutting down UniSync daemon...");
    drop(event_monitor);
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
    let mut format_overlay_text = false;
    let req = match cmd {
        Commands::Status => IpcRequest::Status,
        Commands::History {
            limit,
            pinned,
            lens,
            space,
            json,
        } => {
            format_history_text = !json;
            IpcRequest::History {
                query: None,
                smart_lens: lens,
                space,
                pinned_only: pinned,
                limit,
            }
        }
        Commands::Search { query, limit } => IpcRequest::History {
            query: Some(query),
            smart_lens: None,
            space: None,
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
                IpcRequest::CopyText {
                    text: body,
                    browser_profile_hint: None,
                    tab_domain: None,
                    space: None,
                }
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
            PairCmd::Pin {
                addr,
                pin,
                replace_circle,
            } => IpcRequest::PairWithPin {
                addr,
                pin,
                replace_circle,
            },
            PairCmd::Qr {
                uri,
                replace_circle,
            } => IpcRequest::PairWithQr {
                uri,
                replace_circle,
            },
            PairCmd::Request => IpcRequest::PairRequest,
            PairCmd::Approve { request_id } => IpcRequest::PairRespond {
                request_id,
                approve: true,
            },
            PairCmd::Deny { request_id } => IpcRequest::PairRespond {
                request_id,
                approve: false,
            },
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
        Commands::Stack { json } => {
            format_overlay_text = !json;
            IpcRequest::TriggerStack
        }
        Commands::Shelf { json } => {
            format_overlay_text = !json;
            IpcRequest::TriggerShelf
        }
        Commands::PasteNext { json } => {
            format_overlay_text = !json;
            IpcRequest::PasteNext
        }
        Commands::Daemon { .. }
        | Commands::Update { .. }
        | Commands::AndroidMigration { .. }
        | Commands::Otp { .. }
        | Commands::Space { .. }
        | Commands::Team { .. }
        | Commands::NativeHost => {
            unreachable!()
        }
    };

    let resp = transact(data_dir, req).await?;

    if !resp.ok {
        eprintln!("Error: {}", resp.error.unwrap_or_else(|| "unknown".into()));
        return Err(1);
    }

    if format_overlay_text {
        let action = resp
            .data
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("overlay");
        let elapsed_ms = resp
            .data
            .get("elapsed_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        println!("Dispatched {action} ({elapsed_ms}ms)");
        return Ok(());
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

    // Prefer live IPC when UniSync Desktop or daemon owns `data_dir`; fall back cleanly
    // to a short-lived local offline engine when no owner process is running (or when a
    // stale cli-endpoint.json remains after an abrupt crash).
    let data = execute_ipc_or_offline(data_dir, req).await?;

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

fn parse_cli_space_arg(raw: &str) -> Result<SpaceId, i32> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "personal" => Ok(SpaceId::Personal),
        "work" => Ok(SpaceId::Work),
        _ => {
            eprintln!("Invalid space '{raw}' (expected 'personal' or 'work')");
            Err(1)
        }
    }
}

async fn execute_ipc_or_offline(data_dir: &Path, req: IpcRequest) -> Result<serde_json::Value, i32> {
    let mut acquired_owner: Option<unisync_presence::DataDirGuard> = None;
    if has_owner_endpoint(data_dir) {
        match transact(data_dir, req.clone()).await {
            Ok(resp) if resp.ok => return Ok(resp.data),
            Ok(resp) => {
                eprintln!("Error: {}", resp.error.unwrap_or_else(|| "unknown".into()));
                return Err(1);
            }
            Err(3) => {
                // Acquire exclusive `instance.lock` BEFORE unlinking any potentially stale
                // `cli-endpoint.json` so a client can NEVER race a starting daemon or desktop owner.
                match acquire_and_cleanup_stale_owner_endpoint(data_dir, "cli-offline") {
                    Ok(lock) => acquired_owner = Some(lock),
                    Err(unisync_presence::AcquireError::Busy { .. }) => {
                        // A live (or starting) owner holds `instance.lock`; preserve its endpoint
                        // file and propagate the IPC connection error.
                        return Err(3);
                    }
                    Err(err) => {
                        eprintln!("Failed acquiring UniSync data directory lock: {err}");
                        return Err(1);
                    }
                }
            }
            Err(code) => return Err(code),
        }
    }

    if let Err(err) = std::fs::create_dir_all(data_dir) {
        eprintln!("Failed creating data directory: {err}");
        return Err(1);
    }
    let _owner = match acquired_owner {
        Some(lock) => lock,
        None => match unisync_presence::try_acquire_data_dir(data_dir, "cli-offline") {
            Ok(lock) => lock,
            Err(err) => {
                eprintln!("UniSync data directory is locked by another process: {err}");
                return Err(1);
            }
        },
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
    let resp = dispatch_ipc_local(engine.clone(), req).await;
    engine.shutdown();
    if resp.ok {
        Ok(resp.data)
    } else {
        eprintln!("Error: {}", resp.error.unwrap_or_else(|| "unknown".into()));
        Err(1)
    }
}

async fn run_space_command(data_dir: &Path, action: SpaceCmd) -> Result<(), i32> {
    match action {
        SpaceCmd::ListRules { json } => {
            let data = execute_ipc_or_offline(data_dir, IpcRequest::ListSpaceRules).await?;
            if !json {
                if let Some(rules) = data.as_array() {
                    if rules.is_empty() {
                        println!("No Space auto-routing rules configured.");
                        return Ok(());
                    }
                    for rule in rules {
                        let id = rule.get("rule_id").and_then(|v| v.as_str()).unwrap_or("-");
                        let kind = rule.get("match_kind").and_then(|v| v.as_str()).unwrap_or("?");
                        let pattern = rule.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
                        let target = rule
                            .get("target_space")
                            .and_then(|v| v.as_str())
                            .unwrap_or("personal");
                        let priority = rule.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
                        let state = if rule.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true)
                        {
                            "enabled"
                        } else {
                            "disabled"
                        };
                        println!(
                            "[{priority:>3}] {id:<20} {kind}:{pattern} -> {target} ({state})"
                        );
                    }
                    return Ok(());
                }
            }
            println!("{}", serde_json::to_string_pretty(&data).unwrap_or_default());
            Ok(())
        }
        SpaceCmd::Set {
            item_id,
            space,
            json,
        } => {
            let parsed_id = uuid::Uuid::parse_str(item_id.trim()).map_err(|e| {
                eprintln!("Invalid item UUID '{item_id}': {e}");
                1
            })?;
            let target_space = parse_cli_space_arg(&space)?;
            let data = execute_ipc_or_offline(
                data_dir,
                IpcRequest::SetItemSpace {
                    item_id: parsed_id.to_string(),
                    space: target_space,
                },
            )
            .await?;
            if !json {
                println!(
                    "Assigned item {parsed_id} to {} Space.",
                    target_space.as_str()
                );
                return Ok(());
            }
            println!("{}", serde_json::to_string_pretty(&data).unwrap_or_default());
            Ok(())
        }
    }
}

async fn run_team_command(data_dir: &Path, action: TeamCmd) -> Result<(), i32> {
    match action {
        TeamCmd::List { all, json } => {
            let data = execute_ipc_or_offline(
                data_dir,
                IpcRequest::TeamList {
                    include_inactive: all,
                },
            )
            .await?;
            if !json {
                if let Some(circles) = data.as_array() {
                    if circles.is_empty() {
                        println!("No LAN Team Circles found.");
                        return Ok(());
                    }
                    for circle in circles {
                        let mono = circle.get("monogram").and_then(|v| v.as_str()).unwrap_or("TM");
                        let name = circle.get("name").and_then(|v| v.as_str()).unwrap_or("Unnamed");
                        let id = circle
                            .get("team_circle_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("-");
                        let role = circle
                            .get("local_role")
                            .and_then(|v| v.as_str())
                            .unwrap_or("member");
                        let status = circle
                            .get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("active");
                        let devices = circle
                            .get("member_devices")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        let epoch = circle.get("epoch").and_then(|v| v.as_u64()).unwrap_or(0);
                        println!(
                            "[{mono}] {name} ({id})  role={role}  status={status}  devices={devices}  epoch={epoch}"
                        );
                    }
                    return Ok(());
                }
            }
            println!("{}", serde_json::to_string_pretty(&data).unwrap_or_default());
            Ok(())
        }
        TeamCmd::Inbox {
            circle,
            limit,
            include_dismissed,
            json,
        } => {
            let data = execute_ipc_or_offline(
                data_dir,
                IpcRequest::TeamInbox {
                    circle,
                    limit,
                    include_dismissed,
                },
            )
            .await?;
            if !json {
                if let Some(items) = data.as_array() {
                    if items.is_empty() {
                        println!("Team Inbox is empty.");
                        return Ok(());
                    }
                    for item in items {
                        let id = item
                            .get("team_item_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("-");
                        let kind = item.get("type").and_then(|v| v.as_str()).unwrap_or("?");
                        let sender = item
                            .get("sender_user_name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Unknown");
                        let device = item
                            .get("sender_device_name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let unread = if item.get("is_read").and_then(|v| v.as_bool()).unwrap_or(false)
                        {
                            " "
                        } else {
                            "*"
                        };
                        let sensitive = if item
                            .get("marked_sensitive")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                        {
                            "[SENSITIVE] "
                        } else {
                            ""
                        };
                        let preview: String = item
                            .get("title_preview")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .replace(['\r', '\n'], " ")
                            .chars()
                            .take(72)
                            .collect();
                        println!(
                            "{unread} {id} [{kind}] from {sender} ({device}) {sensitive}{preview}"
                        );
                    }
                    return Ok(());
                }
            }
            println!("{}", serde_json::to_string_pretty(&data).unwrap_or_default());
            Ok(())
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
                let mut item = SparkleItem {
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
                        manifest_signature: None,
                    },
                };
                if let Some(key) = &priv_b64 {
                    unisync_core::sign_sparkle_item_metadata(key, &mut item)?;
                }
                items.push(item);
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

    #[tokio::test]
    async fn generated_appcast_updates_current_and_legacy_readers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("UniSync-x86_64.AppImage");
        let artifact = b"synthetic package";
        std::fs::write(&archive, artifact).unwrap();
        let out = dir.path().join("appcast.xml");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let key = generate_sparkle_keypair();
        run_update_command(
            dir.path(),
            UpdateCmd::GenerateAppcast {
                version: "0.12.5".into(),
                build: "125".into(),
                base_url: base_url.clone(),
                dist_dir: dir.path().to_owned(),
                out: out.clone(),
                private_key: Some(key.private_seed_b64),
                notes: None,
                notes_file: None,
                changelog: None,
            },
        )
        .await
        .unwrap();
        let xml = std::fs::read_to_string(out).unwrap();

        // 0.12.x reads the item body and scans the enclosure's quoted attributes by name.
        let old_item = xml
            .split_once("<item>")
            .unwrap()
            .1
            .split_once("</item>")
            .unwrap()
            .0;
        assert!(
            old_item.contains("<sparkle:shortVersionString>0.12.5</sparkle:shortVersionString>")
        );
        let old_attrs = old_item
            .split_once("<enclosure ")
            .unwrap()
            .1
            .split_once('>')
            .unwrap()
            .0;
        let attr = |name: &str| {
            old_attrs
                .split_once(&format!(" {name}=\""))
                .unwrap()
                .1
                .split_once('"')
                .unwrap()
                .0
        };
        assert_eq!(attr("sparkle:os"), "linux");
        assert_eq!(attr("unisync:arch"), "x86_64");
        assert_eq!(attr("length").parse::<usize>().unwrap(), artifact.len());
        unisync_core::verify_sparkle_ed25519_bytes(
            &key.public_key_b64,
            attr("sparkle:edSignature"),
            artifact,
        )
        .unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                xml.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(xml.as_bytes()).await.unwrap();
        });
        let target = UpdateTarget {
            os: "linux".into(),
            arch: "x86_64".into(),
        };
        let result = check_sparkle_appcast(
            &format!("{base_url}/appcast.xml"),
            "0.12.4",
            &target,
            Some(&key.public_key_b64),
        )
        .await
        .unwrap();
        assert!(result.update_available);
        assert_eq!(result.latest_version, "0.12.5");
        server.await.unwrap();
    }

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

    #[test]
    fn cli_parses_overlay_space_and_team_subcommands() {
        // Overlay triggers (CD-02 Wayland / scripting)
        let stack = Cli::try_parse_from(["unisync", "stack"]).unwrap();
        assert!(matches!(stack.command, Commands::Stack { json: false }));

        let stack_json = Cli::try_parse_from(["unisync", "stack", "--json"]).unwrap();
        assert!(matches!(stack_json.command, Commands::Stack { json: true }));

        let shelf = Cli::try_parse_from(["unisync", "shelf", "--json"]).unwrap();
        assert!(matches!(shelf.command, Commands::Shelf { json: true }));

        let paste_next = Cli::try_parse_from(["unisync", "paste-next"]).unwrap();
        assert!(matches!(
            paste_next.command,
            Commands::PasteNext { json: false }
        ));

        let paste_next_json = Cli::try_parse_from(["unisync", "paste-next", "--json"]).unwrap();
        assert!(matches!(
            paste_next_json.command,
            Commands::PasteNext { json: true }
        ));

        // Spaces subcommands
        let rules = Cli::try_parse_from(["unisync", "space", "list-rules", "--json"]).unwrap();
        assert!(matches!(
            rules.command,
            Commands::Space {
                action: SpaceCmd::ListRules { json: true }
            }
        ));

        let sample_id = uuid::Uuid::now_v7().to_string();
        let set_space =
            Cli::try_parse_from(["unisync", "space", "set", &sample_id, "work", "--json"])
                .unwrap();
        match set_space.command {
            Commands::Space {
                action:
                    SpaceCmd::Set {
                        item_id,
                        space,
                        json,
                    },
            } => {
                assert_eq!(item_id, sample_id);
                assert_eq!(space, "work");
                assert!(json);
            }
            _ => panic!("expected Space::Set"),
        }

        // Team subcommands
        let team_list = Cli::try_parse_from(["unisync", "team", "list", "--all", "--json"]).unwrap();
        assert!(matches!(
            team_list.command,
            Commands::Team {
                action: TeamCmd::List {
                    all: true,
                    json: true
                }
            }
        ));

        let team_inbox = Cli::try_parse_from([
            "unisync",
            "team",
            "inbox",
            "--circle",
            "deadbeef",
            "--limit",
            "5",
            "--include-dismissed",
            "--json",
        ])
        .unwrap();
        match team_inbox.command {
            Commands::Team {
                action:
                    TeamCmd::Inbox {
                        circle,
                        limit,
                        include_dismissed,
                        json,
                    },
            } => {
                assert_eq!(circle.as_deref(), Some("deadbeef"));
                assert_eq!(limit, 5);
                assert!(include_dismissed);
                assert!(json);
            }
            _ => panic!("expected Team::Inbox"),
        }

        // History with optional --space filter
        let hist = Cli::try_parse_from(["unisync", "history", "--space", "work", "--json"]).unwrap();
        match hist.command {
            Commands::History { space, json, .. } => {
                assert_eq!(space.as_deref(), Some("work"));
                assert!(json);
            }
            _ => panic!("expected History"),
        }
    }

    #[test]
    fn parse_cli_space_arg_accepts_personal_or_work_and_rejects_others() {
        assert_eq!(parse_cli_space_arg("personal"), Ok(SpaceId::Personal));
        assert_eq!(parse_cli_space_arg("WORK"), Ok(SpaceId::Work));
        assert!(parse_cli_space_arg("team").is_err());
        assert!(parse_cli_space_arg("").is_err());
    }

    #[tokio::test]
    async fn space_and_team_commands_support_standalone_offline_fallback() {
        let dir = tempfile::tempdir().unwrap();
        // Seed local SQLCipher DB, then shut down so NO live cli-endpoint.json exists.
        let seeded_item_id = {
            let mut cfg = EngineConfig::default_for(
                dir.path().to_path_buf(),
                "OfflineSeed".into(),
                PlatformKind::Linux,
            );
            cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
            cfg.enable_mdns = false;
            cfg.enable_iroh = false;
            let engine = UniSyncEngine::start(cfg).await.unwrap();
            engine
                .storage()
                .upsert_space_routing_rule(&unisync_core::SpaceRoutingRule {
                    rule_id: "offline-rule".into(),
                    match_kind: unisync_core::SpaceRuleMatchKind::AppId,
                    pattern: "Slack".into(),
                    target_space: SpaceId::Work,
                    priority: 1,
                    enabled: true,
                })
                .unwrap();
            let rec = engine
                .capture_local_text(
                    "offline space test item".into(),
                    None,
                    None,
                    &unisync_core::ClipboardProbe::default(),
                )
                .await
                .unwrap()
                .unwrap();
            let id = rec.id.to_string();
            engine.shutdown();
            id
        };

        assert!(!has_owner_endpoint(dir.path()));

        let rules = execute_ipc_or_offline(dir.path(), IpcRequest::ListSpaceRules)
            .await
            .expect("offline list rules");
        assert_eq!(rules.as_array().unwrap().len(), 1);
        assert_eq!(rules[0]["rule_id"], "offline-rule");

        let moved = execute_ipc_or_offline(
            dir.path(),
            IpcRequest::SetItemSpace {
                item_id: seeded_item_id.clone(),
                space: SpaceId::Work,
            },
        )
        .await
        .expect("offline set space");
        assert_eq!(moved["space"], "work");
        assert_eq!(moved["changed"], true);

        let teams = execute_ipc_or_offline(
            dir.path(),
            IpcRequest::TeamList {
                include_inactive: false,
            },
        )
        .await
        .expect("offline team list");
        assert!(teams.as_array().unwrap().is_empty());

        let inbox = execute_ipc_or_offline(
            dir.path(),
            IpcRequest::TeamInbox {
                circle: None,
                limit: 20,
                include_dismissed: false,
            },
        )
        .await
        .expect("offline team inbox");
        assert!(inbox.as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn malformed_endpoint_recovers_only_after_owner_releases_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cli-endpoint.json");
        let truncated = br#"{"pid":123,"addr":"127.0.0.1:"#;
        {
            let _owner = unisync_presence::try_acquire_data_dir(dir.path(), "desktop").unwrap();
            std::fs::write(&path, truncated).unwrap();
            assert_eq!(
                execute_ipc_or_offline(dir.path(), IpcRequest::ListSpaceRules).await,
                Err(3)
            );
            assert_eq!(std::fs::read(&path).unwrap(), truncated.as_slice());
        }

        let rules = execute_ipc_or_offline(dir.path(), IpcRequest::ListSpaceRules)
            .await
            .expect("an unlocked malformed endpoint must allow offline recovery");
        assert!(rules.as_array().unwrap().is_empty());
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn stale_endpoint_cleanup_requires_instance_lock_and_never_unlinks_locked_owner() {
        let dir = tempfile::tempdir().unwrap();
        let ep_path = dir.path().join("cli-endpoint.json");

        // Reserve and immediately release a loopback port so connecting to it yields ECONNREFUSED (Err(3)).
        let dead_addr = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap()
        };
        let endpoint_json = serde_json::json!({
            "pid": 999999u32,
            "addr": dead_addr.to_string(),
            "bearer_token": "0".repeat(64),
            "api_version": 1
        });
        std::fs::write(&ep_path, endpoint_json.to_string()).unwrap();

        // Case 1: Active owner holds `instance.lock` via `try_acquire_data_dir` (e.g. daemon
        // booting before serving IPC). `execute_ipc_or_offline` MUST fail with Err(3) and MUST
        // NOT unlink `cli-endpoint.json`.
        {
            let _live_lock = unisync_presence::try_acquire_data_dir(dir.path(), "daemon").unwrap();
            assert!(acquire_and_cleanup_stale_owner_endpoint(dir.path(), "cli-offline").is_err());
            assert!(
                ep_path.is_file(),
                "locked owner must prevent stale-endpoint helper from unlinking cli-endpoint.json"
            );
            let res = execute_ipc_or_offline(dir.path(), IpcRequest::ListSpaceRules).await;
            assert_eq!(res, Err(3));
            assert!(
                ep_path.is_file(),
                "execute_ipc_or_offline must never unlink cli-endpoint.json while instance.lock is held"
            );
        }

        // Case 2: Startup race window where a daemon has ALREADY acquired `instance.lock`,
        // BEFORE `instance.owner` has even been written (`read_live_owner` returns `None`!).
        // Locking `instance.lock` directly MUST still prevent unlinking `cli-endpoint.json`.
        {
            let raw_lock_file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.path().join("instance.lock"))
                .unwrap();
            raw_lock_file.try_lock().unwrap();
            assert!(
                unisync_presence::read_live_owner(dir.path()).is_none(),
                "reproduces the startup race window where instance.owner is absent"
            );

            let res = execute_ipc_or_offline(dir.path(), IpcRequest::ListSpaceRules).await;
            assert_eq!(res, Err(3));
            assert!(
                ep_path.is_file(),
                "holding raw instance.lock must prevent unlinking cli-endpoint.json even without instance.owner"
            );
            raw_lock_file.unlock().unwrap();
        }

        // Case 3: No process holds `instance.lock` (crashed/dead owner). `execute_ipc_or_offline`
        // acquires `instance.lock`, safely unlinks stale `cli-endpoint.json`, and succeeds offline.
        let rules = execute_ipc_or_offline(dir.path(), IpcRequest::ListSpaceRules)
            .await
            .expect("unlocked dead owner must be cleaned up and fall back offline");
        assert!(rules.as_array().unwrap().is_empty());
        assert!(
            !ep_path.exists(),
            "stale cli-endpoint.json must be cleaned up once instance.lock is acquired"
        );
    }
}
