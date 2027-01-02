//! Authenticated local IPC shared by the headless daemon and the desktop owner.
//!
//! One process holds the data-directory lock and the engine. It publishes
//! `<data_dir>/cli-endpoint.json` (`0600` atomically on Unix, owner-only DACL on Windows)
//! and serves the CLI and MCP control surface with bounded reads, timeouts, concurrency
//! caps, and constant-time hashed bearer authentication.

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tracing::{info, warn};
use unisync_core::{
    classify_smart_lens, detect_entities, now_unix_ms,
    ClipboardProbe, EngineEvent, JoinConsent, OtpCaptureInput, OtpConfig, ReliableEngineEvent,
    ReliableEventStream, ShelfSearchFilter, TeamCircleRecord, TeamInboxItemRow, TransferStatus,
    UniSyncEngine,
};
use unisync_presence::{
    assemble_presence, format_socket, DiagnosticsView, DiscoveredView, MemberView,
};
use unisync_protocol::{
    DeviceId, DeviceProfile, PairingMode, PasteRecord, PasteType, SmartLens, SpaceId, TeamCircleId,
    TeamRole,
};
use uuid::Uuid;

/// Hard cap on a single incoming IPC request line (8 MiB).
const MAX_IPC_REQUEST_BYTES: usize = 8 * 1024 * 1024;
/// Hard cap on a single IPC response line read by clients (32 MiB).
const MAX_IPC_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum time allowed for an IPC client to send its request line.
const IPC_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum time allowed for the daemon to flush an IPC response to a local client.
const IPC_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum time a CLI client waits to connect to the local owner IPC port.
const IPC_CLIENT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum time a CLI client waits for a response from the local owner IPC server.
const IPC_CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum concurrent local IPC connections served simultaneously.
const MAX_IPC_CONNECTIONS: usize = 64;

/// Persisted inside `<data_dir>/cli-endpoint.json` (`0600` on Unix, owner-only ACL on Windows)
/// so only the owning OS user can authenticate against the running daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CliEndpointFile {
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

/// Overlay trigger action dispatched from local CLI / Wayland hotkeys (`CD-02`) to the desktop UI owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayTrigger {
    Stack,
    Shelf,
    PasteNext,
}

impl OverlayTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stack => "stack",
            Self::Shelf => "shelf",
            Self::PasteNext => "paste_next",
        }
    }
}

/// Callback registered by the desktop UI owner to handle sub-5ms local overlay IPC triggers.
pub type OverlayHandler = Arc<dyn Fn(OverlayTrigger) -> Result<(), String> + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcRequest {
    Status,
    History {
        query: Option<String>,
        #[serde(default)]
        smart_lens: Option<String>,
        #[serde(default)]
        space: Option<String>,
        pinned_only: bool,
        limit: u32,
    },
    CopyText {
        text: String,
        #[serde(default)]
        browser_profile_hint: Option<String>,
        #[serde(default)]
        tab_domain: Option<String>,
        #[serde(default)]
        space: Option<SpaceId>,
    },
    /// Used by standalone MCP clients to add text (with optional tags and live Circle broadcast).
    AddClipboardText {
        text: String,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default)]
        sync_to_circle: bool,
    },
    CopyFiles {
        paths: Vec<PathBuf>,
    },
    GetPaste {
        id: Option<String>,
    },
    GetPasteText {
        item_id: String,
    },
    PullBlob {
        item_id: String,
        out_path: PathBuf,
        /// Replace an existing file at `out_path`.
        #[serde(default)]
        force: bool,
    },
    Delete {
        item_id: String,
        local_only: bool,
    },
    Restore {
        item_id: String,
    },
    Pin {
        item_id: String,
        pinned: bool,
    },
    Tag {
        item_id: String,
        tags: Vec<String>,
    },
    ActiveOtps,
    CaptureOtp {
        input: OtpCaptureInput,
    },
    ConsumeOtp {
        item_id: String,
        #[serde(default)]
        burn: bool,
    },
    DismissOtp {
        item_id: String,
        #[serde(default)]
        suppress_sender: bool,
    },
    GetOtpConfig,
    SetOtpConfig {
        config: OtpConfig,
    },
    SmartLensCounts,
    PairShowPin {
        ttl: u64,
    },
    PairShowQr {
        ttl: u64,
    },
    PairWithPin {
        addr: String,
        pin: String,
        /// Agreement to leave a Circle that has other devices.
        #[serde(default)]
        replace_circle: bool,
    },
    PairWithQr {
        uri: String,
        #[serde(default)]
        replace_circle: bool,
    },
    /// The device waiting to be approved or declined, if any.
    PairRequest,
    PairRespond {
        request_id: Uuid,
        approve: bool,
    },
    Revoke {
        device_id: String,
        reason: String,
    },
    ExportBackup {
        path: PathBuf,
        passphrase: String,
        /// Replace an existing file at `path`.
        #[serde(default)]
        force: bool,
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
    /// Wayland / scripting hotkey triggers (`CD-02`) routed to the desktop UI owner.
    TriggerStack,
    TriggerShelf,
    PasteNext,
    /// UniSync Spaces (`CD-16`–`CD-19`) auto-routing rules and item Space reassignment.
    ListSpaceRules,
    SetItemSpace {
        item_id: String,
        space: SpaceId,
    },
    /// LAN Team Circles and quarantined Team Inbox inspection (`CD-14`).
    TeamList {
        #[serde(default)]
        include_inactive: bool,
    },
    TeamInbox {
        #[serde(default)]
        circle: Option<String>,
        #[serde(default)]
        limit: u32,
        #[serde(default)]
        include_dismissed: bool,
    },
    /// Writes readable copies of a Team Inbox item's files into a folder.
    TeamSaveFiles {
        team_item_id: String,
        dest: PathBuf,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub data: serde_json::Value,
    pub error: Option<String>,
}

pub(crate) fn endpoint_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("cli-endpoint.json")
}

async fn read_bounded_line(
    read_half: tokio::net::tcp::OwnedReadHalf,
    max_bytes: usize,
) -> Result<Option<String>, &'static str> {
    let mut limited = BufReader::new(read_half.take((max_bytes as u64).saturating_add(1)));
    let mut buf = Vec::new();
    match tokio::time::timeout(IPC_READ_TIMEOUT, limited.read_until(b'\n', &mut buf)).await {
        Ok(Ok(0)) => Ok(None),
        Ok(Ok(_)) => {
            if buf.len() > max_bytes {
                return Err("IPC request exceeds maximum allowed size");
            }
            String::from_utf8(buf)
                .map(Some)
                .map_err(|_| "IPC request must be valid UTF-8")
        }
        Ok(Err(_)) => Err("IPC read failed"),
        Err(_) => Err("IPC request timed out"),
    }
}

async fn handle_ipc_client(
    stream: TcpStream,
    engine: Arc<UniSyncEngine>,
    expected_token_hash: [u8; 32],
    overlay_handler: Option<OverlayHandler>,
) {
    let (read_half, mut write_half) = stream.into_split();
    let line = match read_bounded_line(read_half, MAX_IPC_REQUEST_BYTES).await {
        Ok(Some(l)) if !l.trim().is_empty() => l,
        Ok(_) => return,
        Err(msg) => {
            let _ = write_ipc_resp(&mut write_half, err_resp(msg)).await;
            return;
        }
    };

    let env: IpcEnvelope = match serde_json::from_str(&line) {
        Ok(e) => e,
        Err(e) => {
            let _ = write_ipc_resp(&mut write_half, err_resp(format!("bad request: {e}"))).await;
            return;
        }
    };

    let provided_hash = blake3::hash(env.token.as_bytes());
    let auth_ok: bool = provided_hash.as_bytes().ct_eq(&expected_token_hash).into();
    if !auth_ok {
        let _ = write_ipc_resp(&mut write_half, err_resp("unauthorized IPC token")).await;
        return;
    }

    let resp = dispatch_ipc(engine, env.req, overlay_handler).await;
    let _ = write_ipc_resp(&mut write_half, resp).await;
}

async fn write_ipc_resp(
    w: &mut tokio::net::tcp::OwnedWriteHalf,
    resp: IpcResponse,
) -> io::Result<()> {
    let mut json = serde_json::to_string(&resp).unwrap_or_default();
    json.push('\n');
    match tokio::time::timeout(IPC_WRITE_TIMEOUT, async {
        w.write_all(json.as_bytes()).await?;
        w.flush().await?;
        w.shutdown().await
    })
    .await
    {
        Ok(res) => res,
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "IPC response write timed out",
        )),
    }
}

fn is_hydratable_text_rep(rep_type: PasteType) -> bool {
    matches!(
        rep_type,
        PasteType::Text | PasteType::Url | PasteType::Color | PasteType::Html | PasteType::Rtf
    )
}

async fn hydrate_text_representations(engine: &Arc<UniSyncEngine>, rec: &mut PasteRecord) {
    let item_id = rec.id;
    let origin = Some(rec.origin_device_id);
    for rep in &mut rec.representations {
        if !is_hydratable_text_rep(rep.rep_type) {
            continue;
        }
        let Some(bref) = rep.blob_ref.as_ref() else {
            continue;
        };
        if bref.total_size_bytes > unisync_protocol::DEFAULT_MAX_INLINE_BYTES as u64 {
            warn!(
                item_id = %item_id,
                rep_type = ?rep.rep_type,
                bytes = bref.total_size_bytes,
                "skipping spilled text representation exceeding inline hydration cap"
            );
            continue;
        }
        match engine.load_representation_bytes(item_id, rep, origin).await {
            Ok(bytes) => {
                rep.inline_data = Some(bytes);
            }
            Err(err) => {
                warn!(
                    item_id = %item_id,
                    rep_type = ?rep.rep_type,
                    "failed hydrating spilled representation: {err}"
                );
            }
        }
    }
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
                supports_nearby_pairing: peer.supports_nearby_pairing,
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
    let spaces = engine.get_spaces_state();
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
        "spaces_enabled": spaces.enabled,
        "work_safe": spaces.work_safe,
    })
}

fn ipc_item_json_with_space(
    r: &PasteRecord,
    space: SpaceId,
    is_bridged: bool,
) -> serde_json::Value {
    serde_json::json!({
        "id": r.id.to_string(),
        "type": format!("{:?}", r.primary_type),
        "preview": r.plain_text_preview().unwrap_or_default(),
        "pinned": r.is_pinned,
        "tags": r.tags,
        "size_bytes": r.total_size_bytes,
        "origin_device_id": r.origin_device_id.to_hex(),
        "created_ms": r.created_hlc.physical_ms,
        "updated_ms": r.updated_hlc.physical_ms,
        "copied_ms": r.last_copied_hlc().physical_ms,
        "copied_logical": r.last_copied_hlc().logical,
        "expires_at_ms": r.expires_at_ms,
        "otp_info": r.otp_info,
        "smart_lens": classify_smart_lens(r),
        "detected_entities": detect_entities(r),
        "space": space.as_str(),
        "is_bridged": is_bridged,
    })
}

fn ipc_items_with_spaces(engine: &Arc<UniSyncEngine>, items: &[PasteRecord]) -> Vec<serde_json::Value> {
    let ids: Vec<Uuid> = items.iter().map(|r| r.id).collect();
    let spaces = engine.storage().get_items_spaces(&ids).unwrap_or_default();
    items
        .iter()
        .map(|r| {
            let (space, is_bridged) = spaces.get(&r.id).copied().unwrap_or((SpaceId::Personal, false));
            ipc_item_json_with_space(r, space, is_bridged)
        })
        .collect()
}

fn parse_space_filter(raw: Option<&str>) -> Result<Option<SpaceId>, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    match trimmed.to_ascii_lowercase().as_str() {
        "all" => Ok(None),
        "personal" => Ok(Some(SpaceId::Personal)),
        "work" => Ok(Some(SpaceId::Work)),
        _ => Err(format!(
            "unknown space '{trimmed}' (expected 'personal', 'work', or 'all')"
        )),
    }
}

fn team_role_str(role: TeamRole) -> &'static str {
    match role {
        TeamRole::Host => "host",
        TeamRole::CoHost => "co_host",
        TeamRole::Member => "member",
    }
}

fn team_circle_json(rec: &TeamCircleRecord, member_devices: usize) -> serde_json::Value {
    serde_json::json!({
        "team_circle_id": rec.team_circle_id.to_hex(),
        "name": rec.name,
        "monogram": rec.monogram,
        "local_role": team_role_str(rec.local_role),
        "ttl_mode": rec.ttl_mode.as_str(),
        "expires_at_ms": rec.expires_at_ms,
        "join_policy": rec.join_policy.as_str(),
        "lan_only": rec.lan_only,
        "allow_mesh_vpn": rec.allow_mesh_vpn,
        "auto_accept_policy": rec.auto_accept_policy.as_str(),
        "epoch": rec.epoch,
        "status": rec.status.as_str(),
        "member_devices": member_devices,
        "created_at_ms": rec.created_at_ms,
        "updated_at_ms": rec.updated_at_ms,
    })
}

fn team_inbox_item_json(item: &TeamInboxItemRow) -> serde_json::Value {
    serde_json::json!({
        "team_item_id": item.team_item_id.to_string(),
        "dispatch_id": item.dispatch_id.0.to_string(),
        "team_circle_id": item.team_circle_id.to_hex(),
        "sender_user_id": item.sender_user_id.to_hex(),
        "sender_user_name": item.sender_user_name,
        "sender_device_name": item.sender_device_name,
        "type": format!("{:?}", item.primary_type),
        "title_preview": item.title_preview,
        "content_hash": hex::encode(item.content_hash),
        "total_size_bytes": item.total_size_bytes,
        "marked_sensitive": item.marked_sensitive,
        "is_read": item.is_read,
        "is_dismissed": item.is_dismissed,
        "promoted_paste_id": item.promoted_paste_id.map(|id| id.to_string()),
        "saved_file_dir": item.saved_file_dir,
        "expires_at_ms": item.expires_at_ms,
        "received_at_ms": item.received_at_ms,
    })
}

fn resolve_team_circle_filter(
    engine: &Arc<UniSyncEngine>,
    raw: &str,
) -> Result<TeamCircleId, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("team circle identifier must not be empty".into());
    }
    if let Ok(id) = TeamCircleId::from_hex(trimmed) {
        return Ok(id);
    }
    let want = trimmed.to_ascii_lowercase();
    let circles = engine
        .storage()
        .list_team_circles(false)
        .map_err(|e| e.to_string())?;
    let matches: Vec<TeamCircleId> = circles
        .into_iter()
        .filter(|c| {
            c.team_circle_id.to_hex().starts_with(&want)
                || c.name.eq_ignore_ascii_case(trimmed)
                || c.monogram.eq_ignore_ascii_case(trimmed)
        })
        .map(|c| c.team_circle_id)
        .collect();
    match matches.as_slice() {
        [only] => Ok(*only),
        [] => Err(format!("invalid or unknown team circle '{trimmed}'")),
        _ => Err(format!(
            "ambiguous team circle '{trimmed}'; provide the full 32-character hex team_circle_id"
        )),
    }
}

/// Picks the one peer `raw` names: an exact device id or name first, then the only peer
/// whose name or id starts with it, then the only name containing it.
fn resolve_peer(peers: &[(DeviceId, String)], raw: &str) -> Result<DeviceId, String> {
    let want = raw.trim().to_ascii_lowercase();
    if want.is_empty() {
        return Err("name the device to send to".into());
    }
    type Rule = fn(&str, &str, &str) -> bool;
    let tiers: [Rule; 4] = [
        |_, id, want| id == want,
        |name, _, want| name == want,
        |name, id, want| name.starts_with(want) || id.starts_with(want),
        |name, _, want| name.contains(want),
    ];
    for matches in tiers {
        let found: Vec<&(DeviceId, String)> = peers
            .iter()
            .filter(|(id, name)| matches(&name.to_ascii_lowercase(), &id.to_hex(), &want))
            .collect();
        match found.as_slice() {
            [] => continue,
            [(id, _)] => return Ok(*id),
            several => {
                let list: Vec<String> = several
                    .iter()
                    .map(|(id, name)| format!("{name} ({})", id.to_hex()))
                    .collect();
                return Err(format!(
                    "'{}' matches more than one device; use one of these ids: {}",
                    raw.trim(),
                    list.join(", ")
                ));
            }
        }
    }
    // A full id of a device that is not listed still gets the connection error.
    DeviceId::from_hex(raw.trim()).map_err(|_| format!("no circle peer matching '{}'", raw.trim()))
}

/// Parses an item id and checks the item exists, so a mistyped id is an error rather
/// than a command that quietly changes nothing.
fn existing_item_id(engine: &Arc<UniSyncEngine>, raw: &str) -> Result<Uuid, String> {
    let id = Uuid::parse_str(raw.trim()).map_err(|e| e.to_string())?;
    match engine.storage().get_item(id) {
        Ok(Some(_)) => Ok(id),
        Ok(None) => Err("item not found".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Saves text from MCP or the CLI through the engine's capture rules, so one-time codes,
/// excluded apps and Work-Safe apply as they do to copied text, and reports what has
/// actually reached other devices.
pub async fn add_clipboard_text(
    engine: &Arc<UniSyncEngine>,
    text: String,
    tags: Vec<String>,
    sync_to_circle: bool,
) -> Result<serde_json::Value, String> {
    let size = text.len() as u64;
    let probe = ClipboardProbe {
        source_app_id: Some("org.unisync.mcp".into()),
        source_app_name: Some("unisync-mcp".into()),
        ..Default::default()
    };
    let saved = if sync_to_circle {
        engine.capture_local_text_with_hints(text, &probe, None, None, None)
            .await.map(|saved| saved.map(|(record, _)| record))
    } else {
        engine.capture_private_text(text, &probe).await
    };
    let rec = saved
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "clipboard item was suppressed by policy".to_string())?;
    let tags_applied = tags.is_empty() || engine.set_tags(rec.id, tags).await.is_ok();
    let (synced, queued) = if sync_to_circle {
        delivery_state(engine, rec.id).await
    } else {
        (false, false)
    };
    let mut data = serde_json::json!({
        "id": rec.id.to_string(),
        "synced_to_circle": synced,
        "queued": queued,
        "size_bytes": size,
    });
    if !tags_applied {
        data["tags_applied"] = serde_json::json!(false);
    }
    Ok(data)
}

/// `(synced, queued)`: synced once a device confirms it has the item, queued while a device
/// that may receive it has not. Waits a few seconds for connected devices to answer.
async fn delivery_state(engine: &Arc<UniSyncEngine>, item: Uuid) -> (bool, bool) {
    for attempt in 0..=30 {
        if engine
            .clipboard_delivery_acks(item)
            .is_ok_and(|acks| !acks.is_empty())
        {
            return (true, false);
        }
        let eligible = match engine.clipboard_delivery_audience(item) {
            Ok((eligible, _)) => eligible,
            Err(_) => return (false, false),
        };
        if eligible.is_empty() {
            return (false, false);
        }
        let connected = engine.connected_peers().await;
        if attempt == 30 || !connected.iter().any(|(peer, _)| eligible.contains(peer)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    (false, true)
}

/// Output that is written inside a temporary folder beside its destination and then moved
/// into place, so it never replaces something that already exists.
pub struct StagedOutput {
    folder: tempfile::TempDir,
    path: PathBuf,
    destination: PathBuf,
}

impl StagedOutput {
    pub fn beside(destination: &Path) -> Result<Self, String> {
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let folder = tempfile::Builder::new()
            .prefix(".unisync-save-")
            .tempdir_in(parent)
            .map_err(|e| e.to_string())?;
        let name = destination
            .file_name()
            .ok_or_else(|| format!("{} is not a file path", destination.display()))?;
        let path = folder.path().join(name);
        Ok(Self {
            folder,
            path,
            destination: destination.to_path_buf(),
        })
    }

    /// Where to write before `publish`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn publish(self) -> Result<(), String> {
        let exists = || already_exists(&self.destination);
        if std::fs::symlink_metadata(&self.destination).is_ok() {
            return Err(exists());
        }
        let staged = std::fs::symlink_metadata(&self.path).map_err(|e| e.to_string())?;
        if staged.is_dir() {
            std::fs::rename(&self.path, &self.destination).map_err(|e| e.to_string())?;
        } else {
            tempfile::TempPath::try_from_path(&self.path)
                .map_err(|e| e.to_string())?
                .persist_noclobber(&self.destination)
                .map_err(|e| {
                    if e.error.kind() == io::ErrorKind::AlreadyExists {
                        exists()
                    } else {
                        e.error.to_string()
                    }
                })?;
        }
        drop(self.folder);
        Ok(())
    }
}

/// Writes through a temporary file (owner-only on Unix) and replaces an existing file only
/// when `force` is set.
fn write_new_file(path: &Path, bytes: &[u8], force: bool) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    let saved = if force {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    };
    saved.map(|_| ()).map_err(|e| {
        if e.error.kind() == io::ErrorKind::AlreadyExists {
            already_exists(path)
        } else {
            e.error.to_string()
        }
    })
}

fn already_exists(path: &Path) -> String {
    format!(
        "{} already exists; pass --force to replace it",
        path.display()
    )
}

/// Keeps a request without `force` from replacing anything, whichever version of UniSync owns
/// the profile: an older owner ignores `force`, so it is given a temporary path to write to
/// and the result is moved into place from here.
pub async fn transact_without_overwrite(
    data_dir: &Path,
    mut request: IpcRequest,
) -> Result<IpcResponse, i32> {
    let destination = match &mut request {
        IpcRequest::PullBlob {
            out_path,
            force: false,
            ..
        } => {
            // A folder item only adds a new subfolder to an existing empty folder.
            if out_path.is_dir() && !is_occupied(out_path) {
                None
            } else {
                Some(out_path)
            }
        }
        IpcRequest::ExportBackup {
            path, force: false, ..
        } => Some(path),
        _ => None,
    };
    let Some(destination) = destination else {
        return transact(data_dir, request).await;
    };
    let refused = |error: String| IpcResponse {
        ok: false,
        data: serde_json::Value::Null,
        error: Some(error),
    };
    if std::fs::symlink_metadata(&*destination).is_ok() {
        return Ok(refused(already_exists(destination)));
    }
    let staged = match StagedOutput::beside(destination) {
        Ok(staged) => staged,
        Err(e) => return Ok(refused(e)),
    };
    let real = std::mem::replace(destination, staged.path().to_path_buf());
    let from = staged.path().to_string_lossy().into_owned();
    let mut response = transact(data_dir, request.clone()).await?;
    if response.ok {
        // A folder item only ever adds a new subfolder, so it can be pulled again to the real
        // path. The first copy is still there, so this needs no source device and the owner
        // records paths that stay valid.
        if response.data.get("paths").is_some() {
            if let IpcRequest::PullBlob { out_path, .. } = &mut request {
                *out_path = real;
                return transact(data_dir, request).await;
            }
        }
        if let Err(e) = staged.publish() {
            return Ok(refused(e));
        }
        rename_paths(&mut response.data, &from, &real.to_string_lossy());
    }
    Ok(response)
}

/// Reports the final location instead of the temporary one.
fn rename_paths(value: &mut serde_json::Value, from: &str, to: &str) {
    match value {
        serde_json::Value::String(text) => {
            if let Some(rest) = text.strip_prefix(from) {
                *text = format!("{to}{rest}");
            }
        }
        serde_json::Value::Array(items) => {
            items.iter_mut().for_each(|v| rename_paths(v, from, to))
        }
        serde_json::Value::Object(map) => {
            map.values_mut().for_each(|v| rename_paths(v, from, to))
        }
        _ => {}
    }
}

/// An existing empty folder may receive a folder item; anything else needs `--force`.
fn is_occupied(path: &Path) -> bool {
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => std::fs::symlink_metadata(path).is_ok(),
    }
}

/// Executes an [`IpcRequest`] directly against a local [`UniSyncEngine`] without a GUI overlay handler.
/// Used by standalone CLI fallback paths when no daemon or desktop owner is running.
pub async fn dispatch_ipc_local(engine: Arc<UniSyncEngine>, req: IpcRequest) -> IpcResponse {
    dispatch_ipc(engine, req, None).await
}

async fn dispatch_ipc(
    engine: Arc<UniSyncEngine>,
    req: IpcRequest,
    overlay_handler: Option<OverlayHandler>,
) -> IpcResponse {
    match req {
        IpcRequest::Status => ok_json(status_payload(&engine).await),
        IpcRequest::History {
            query,
            smart_lens,
            space,
            pinned_only,
            limit,
        } => {
            let parsed_lens = match smart_lens.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => match SmartLens::from_str_loose(raw) {
                    Some(l) => Some(l),
                    None => return err_resp(format!("unknown smart_lens: {raw}")),
                },
                None => None,
            };
            let parsed_space = match parse_space_filter(space.as_deref()) {
                Ok(s) => s,
                Err(e) => return err_resp(e),
            };
            let filter = ShelfSearchFilter {
                query,
                smart_lens: parsed_lens,
                space_id: parsed_space,
                pinned_only,
                limit,
                ..Default::default()
            };
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || {
                eng.search_extended(&filter)
                    .map(|items| ipc_items_with_spaces(&eng, &items))
                    .map_err(|e| e.to_string())
            })
            .await
            {
                Ok(Ok(items)) => ok_json(serde_json::Value::Array(items)),
                Ok(Err(e)) => err_resp(e),
                Err(e) => err_resp(format!("internal history task error: {e}")),
            }
        }
        IpcRequest::CopyText {
            text,
            browser_profile_hint,
            tab_domain,
            space,
        } => {
            match engine
                .capture_local_text_with_hints(
                    text,
                    &ClipboardProbe {
                        source_app_name: Some("unisync-cli".into()),
                        ..Default::default()
                    },
                    browser_profile_hint,
                    tab_domain,
                    space,
                )
                .await
            {
                Ok(Some((rec, decision))) => {
                    let resolved_space = engine
                        .storage()
                        .get_item_space(rec.id)
                        .ok()
                        .flatten()
                        .map(|(s, _)| s)
                        .unwrap_or(decision.space);
                    ok_json(serde_json::json!({
                        "id": rec.id.to_string(),
                        "type": format!("{:?}", rec.primary_type),
                        "size_bytes": rec.total_size_bytes,
                        "space": resolved_space.as_str(),
                        "space_routing_tier": decision.tier,
                        "space_routing_reason": decision.reason,
                    }))
                }
                Ok(None) => err_resp("item suppressed by dedup or policy"),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::AddClipboardText {
            text,
            tags,
            sync_to_circle,
        } => {
            let size = text.len() as u64;
            if size > unisync_protocol::DEFAULT_MAX_INLINE_BYTES as u64 {
                return err_resp("clipboard text payload exceeds limit");
            }
            match add_clipboard_text(&engine, text, tags, sync_to_circle).await {
                Ok(data) => ok_json(data),
                Err(e) => err_resp(e),
            }
        }
        IpcRequest::CopyFiles { paths } => {
            match engine
                .add_files_to_history(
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
            let parsed_id = match id {
                Some(id_str) => match Uuid::parse_str(&id_str) {
                    Ok(u) => Some(u),
                    Err(e) => return err_resp(e.to_string()),
                },
                None => None,
            };
            let eng = engine.clone();
            let rec_opt = match tokio::task::spawn_blocking(move || {
                if let Some(u) = parsed_id {
                    let rec = eng
                        .storage()
                        .get_item(u)
                        .ok()
                        .flatten()
                        .filter(|r| !r.is_deleted);
                    match rec {
                        Some(r) if eng.item_in_active_space(r.id).unwrap_or(false) => Some(r),
                        _ => None,
                    }
                } else {
                    eng.search_extended(&ShelfSearchFilter {
                        limit: 1,
                        ..Default::default()
                    })
                    .ok()
                    .and_then(|mut v| v.pop())
                }
            })
            .await
            {
                Ok(opt) => opt,
                Err(e) => return err_resp(format!("internal paste lookup error: {e}")),
            };
            match rec_opt {
                Some(mut r) => {
                    hydrate_text_representations(&engine, &mut r).await;
                    let text = [PasteType::Text, PasteType::Url, PasteType::Color]
                        .into_iter()
                        .find_map(|kind| {
                            r.representations
                                .iter()
                                .find(|rep| rep.rep_type == kind)
                                .and_then(|rep| rep.inline_data.as_deref())
                                .and_then(|b| std::str::from_utf8(b).ok())
                                .map(str::to_owned)
                        });
                    let html = r
                        .representations
                        .iter()
                        .find(|rep| rep.rep_type == PasteType::Html)
                        .and_then(|rep| rep.inline_data.as_deref())
                        .and_then(|b| std::str::from_utf8(b).ok())
                        .map(str::to_owned);
                    let rtf = r
                        .representations
                        .iter()
                        .find(|rep| rep.rep_type == PasteType::Rtf)
                        .and_then(|rep| rep.inline_data.as_deref())
                        .map(|b| String::from_utf8_lossy(b).into_owned());
                    let preview = r.plain_text_preview().unwrap_or_default();
                    let (space, is_bridged) = engine
                        .storage()
                        .get_item_space(r.id)
                        .ok()
                        .flatten()
                        .unwrap_or((SpaceId::Personal, false));
                    // Formats of which only the start could be loaded.
                    let partial: Vec<&str> = r
                        .representations
                        .iter()
                        .filter(|rep| {
                            rep.blob_ref.as_ref().is_some_and(|blob| {
                                (rep.inline_data.as_ref().map_or(0, Vec::len) as u64)
                                    < blob.total_size_bytes
                            })
                        })
                        .filter_map(|rep| match rep.rep_type {
                            PasteType::Text | PasteType::Url | PasteType::Color => Some("text"),
                            PasteType::Html => Some("html"),
                            PasteType::Rtf => Some("rtf"),
                            _ => None,
                        })
                        .collect();
                    ok_json(serde_json::json!({
                        "id": r.id.to_string(),
                        "type": format!("{:?}", r.primary_type),
                        "preview": preview,
                        "text": text,
                        "html": html,
                        "rtf": rtf,
                        "pinned": r.is_pinned,
                        "tags": r.tags,
                        "size_bytes": r.total_size_bytes,
                        "is_file": r.primary_type == PasteType::File,
                        "truncated": !partial.is_empty(),
                        "truncated_formats": partial,
                        "space": space.as_str(),
                        "is_bridged": is_bridged,
                    }))
                }
                None => err_resp("no clipboard item found"),
            }
        }
        IpcRequest::GetPasteText { item_id } => {
            let Ok(id) = Uuid::parse_str(&item_id) else {
                return err_resp("invalid UUID");
            };
            let visible = || {
                engine
                    .storage()
                    .is_clipboard_item_visible(id)
                    .unwrap_or(false)
                    && engine.item_in_active_space(id).unwrap_or(false)
            };
            if !visible() {
                return err_resp("item not found");
            }
            let Ok(Some(record)) = engine.storage().get_item(id) else {
                return err_resp("item not found");
            };
            if !is_hydratable_text_rep(record.primary_type) {
                return err_resp("this clip needs UniSync Desktop");
            }
            let rep = [PasteType::Text, PasteType::Url, PasteType::Color]
                .into_iter()
                .find_map(|kind| record.representations.iter().find(|rep| rep.rep_type == kind));
            let Some(rep) = rep else {
                return err_resp("the clip has no plain text; open it in UniSync Desktop");
            };
            let expected = rep.blob_ref.as_ref().map_or(rep.size_bytes, |blob| {
                rep.size_bytes.max(blob.total_size_bytes)
            });
            if expected >= crate::native_host::MAX_NATIVE_MESSAGE_BYTES as u64 {
                return err_resp("the text is too large for the browser; copy it in UniSync Desktop");
            }
            let Ok(bytes) = engine
                .load_representation_bytes(id, rep, Some(record.origin_device_id))
                .await
            else {
                return err_resp("the full text is unavailable; open the clip in UniSync Desktop");
            };
            if !visible() {
                return err_resp("item not found");
            }
            match String::from_utf8(bytes) {
                Ok(text) if text.len() as u64 == expected => {
                    ok_json(serde_json::json!({ "text": text }))
                }
                _ => err_resp("the full text is unavailable; open the clip in UniSync Desktop"),
            }
        }
        IpcRequest::PullBlob {
            item_id,
            out_path,
            force,
        } => {
            let Ok(id) = Uuid::parse_str(&item_id) else {
                return err_resp("invalid UUID");
            };
            // Deleted, expired and hidden items (Work-Safe) cannot be saved by id either.
            let readable = engine
                .storage()
                .is_clipboard_item_visible(id)
                .map_err(|e| e.to_string())
                .and_then(|visible| {
                    Ok(visible && engine.item_in_active_space(id).map_err(|e| e.to_string())?)
                });
            match readable {
                Ok(true) => {}
                Ok(false) => return err_resp("item not found"),
                Err(e) => return err_resp(e),
            }
            let rec = match engine.storage().get_item(id) {
                Ok(Some(rec)) => rec,
                Ok(None) => return err_resp("item not found"),
                Err(e) => return err_resp(e.to_string()),
            };
            // Save what the item is: a rich text clip also carries HTML and RTF blobs.
            let text_kind = matches!(
                rec.primary_type,
                PasteType::Text | PasteType::Url | PasteType::Color
            );
            let primary = rec
                .representations
                .iter()
                .find(|r| r.rep_type == rec.primary_type)
                .or_else(|| {
                    rec.representations
                        .iter()
                        .find(|r| text_kind && r.rep_type == PasteType::Text)
                })
                .or_else(|| rec.representations.first());
            let Some(primary) = primary else {
                return err_resp("item has no content to save");
            };
            let Some(bref) = primary.blob_ref.as_ref() else {
                let Some(bytes) = primary.inline_data.as_deref() else {
                    return err_resp("item has no content to save");
                };
                return match write_new_file(&out_path, bytes, force) {
                    Ok(()) => ok_json(serde_json::json!({
                        "saved_to": out_path.to_string_lossy(),
                        "bytes": bytes.len(),
                        "blake3": blake3::hash(bytes).to_hex().to_string(),
                    })),
                    Err(e) => err_resp(e),
                };
            };
            if bref.file_manifest.len() > 1
                || bref.file_manifest.first().is_some_and(|e| e.is_dir)
            {
                if !force && is_occupied(&out_path) {
                    return err_resp(already_exists(&out_path));
                }
                return match engine.stage_file_bundle(&rec, &out_path).await {
                    Ok(paths) => ok_json(serde_json::json!({
                        "saved_to": out_path.to_string_lossy(),
                        "paths": paths.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
                        "bytes": bref.total_size_bytes,
                        "blake3": hex::encode(bref.blob_hash),
                    })),
                    Err(e) => err_resp(e.to_string()),
                };
            }
            // The download replaces its target, so without `force` it goes to a temporary
            // folder and is then moved into place only if nothing is there.
            let staged = if force {
                None
            } else if std::fs::symlink_metadata(&out_path).is_ok() {
                return err_resp(already_exists(&out_path));
            } else {
                match StagedOutput::beside(&out_path) {
                    Ok(staged) => Some(staged),
                    Err(e) => return err_resp(e),
                }
            };
            let target = staged.as_ref().map_or(out_path.as_path(), StagedOutput::path);
            match engine
                .pull_remote_blob_to_path(
                    id,
                    bref.blob_hash,
                    bref.total_size_bytes,
                    Some(rec.origin_device_id),
                    target,
                )
                .await
            {
                Ok(saved) => {
                    let saved = match staged {
                        Some(staged) => match staged.publish() {
                            Ok(()) => out_path.clone(),
                            Err(e) => return err_resp(e),
                        },
                        None => saved,
                    };
                    ok_json(serde_json::json!({
                        "saved_to": saved.to_string_lossy(),
                        "bytes": bref.total_size_bytes,
                        "blake3": hex::encode(bref.blob_hash),
                    }))
                }
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::Delete {
            item_id,
            local_only,
        } => match existing_item_id(&engine, &item_id) {
            Ok(id) => match engine.delete_item(id, local_only).await {
                Ok(changed) => ok_json(serde_json::json!({ "deleted": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e),
        },
        IpcRequest::Restore { item_id } => match existing_item_id(&engine, &item_id) {
            Ok(id) => match engine.restore_item(id).await {
                Ok(restored) => ok_json(serde_json::json!({ "restored": restored })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e),
        },
        IpcRequest::Pin { item_id, pinned } => match existing_item_id(&engine, &item_id) {
            Ok(id) => match engine.set_pinned(id, pinned).await {
                Ok(changed) => ok_json(serde_json::json!({ "pinned": pinned, "changed": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e),
        },
        IpcRequest::Tag { item_id, tags } => match existing_item_id(&engine, &item_id) {
            Ok(id) => match engine.set_tags(id, tags.clone()).await {
                Ok(changed) => ok_json(serde_json::json!({ "tags": tags, "changed": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e),
        },
        IpcRequest::ActiveOtps => {
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || {
                eng.list_active_otps()
                    .map(|items| ipc_items_with_spaces(&eng, &items))
                    .map_err(|e| e.to_string())
            })
            .await
            {
                Ok(Ok(items)) => ok_json(serde_json::Value::Array(items)),
                Ok(Err(e)) => err_resp(e),
                Err(e) => err_resp(format!("internal otp list error: {e}")),
            }
        }
        IpcRequest::CaptureOtp { input } => match engine.capture_otp(input).await {
            Ok(Some(rec)) => {
                let (space, is_bridged) = engine
                    .storage()
                    .get_item_space(rec.id)
                    .ok()
                    .flatten()
                    .unwrap_or((SpaceId::Personal, false));
                ok_json(ipc_item_json_with_space(&rec, space, is_bridged))
            }
            Ok(None) => ok_json(serde_json::Value::Null),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::ConsumeOtp { item_id, burn } => match Uuid::parse_str(item_id.trim()) {
            Ok(id) => match engine.consume_otp(id, burn).await {
                Ok(changed) => ok_json(serde_json::json!({ "consumed": changed, "burned": burn })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::DismissOtp {
            item_id,
            suppress_sender,
        } => match Uuid::parse_str(item_id.trim()) {
            Ok(id) => match engine.dismiss_otp(id, suppress_sender).await {
                Ok(changed) => ok_json(serde_json::json!({
                    "dismissed": changed,
                    "suppressed": suppress_sender
                })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::GetOtpConfig => ok_json(serde_json::to_value(engine.otp_config()).unwrap_or_default()),
        IpcRequest::SetOtpConfig { config } => match engine.set_otp_config(config) {
            Ok(saved) => ok_json(serde_json::to_value(saved).unwrap_or_default()),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::SmartLensCounts => {
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || {
                eng.smart_lens_counts().map_err(|e| e.to_string())
            })
            .await
            {
                Ok(Ok(counts)) => ok_json(serde_json::to_value(counts).unwrap_or_default()),
                Ok(Err(e)) => err_resp(e),
                Err(e) => err_resp(format!("internal smart lens count error: {e}")),
            }
        }
        IpcRequest::PairShowPin { ttl } => {
            match engine.offer_pairing(PairingMode::Pin6, ttl) {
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
            match engine.offer_pairing(PairingMode::QrSecret, ttl) {
                Ok(o) => ok_json(serde_json::json!({
                    "qr_uri": o.qr_uri,
                    "expires_at_ms": o.expires_at_ms,
                    "iroh_node_id": engine.iroh_node_id(),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::PairRequest => ok_json(serde_json::json!({
            "request": engine.nearby_pairing_prompt(),
        })),
        IpcRequest::PairRespond {
            request_id,
            approve,
        } => match engine.respond_to_nearby_pairing(request_id, approve) {
            Ok(()) => ok_json(serde_json::json!({ "approved": approve })),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::PairWithPin {
            addr,
            pin,
            replace_circle,
        } => {
            let consent = JoinConsent {
                replace_circle,
                circle: None,
            };
            match engine.join_with_pin(&addr, &pin, None, consent).await {
                Ok(peer) => ok_json(serde_json::json!({
                    "paired_with": peer.device_name,
                    "peer_device_id": peer.device_id.to_hex(),
                    "circle_members": engine.active_members().len(),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::PairWithQr {
            uri,
            replace_circle,
        } => match engine
            .join_with_qr_uri(
                &uri,
                JoinConsent {
                    replace_circle,
                    circle: None,
                },
            )
            .await
        {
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
        IpcRequest::ExportBackup {
            path,
            passphrase,
            force,
        } => {
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || {
                // Refuse before the slow key derivation.
                if !force && std::fs::symlink_metadata(&path).is_ok() {
                    return Err(already_exists(&path));
                }
                let report = eng
                    .export_backup_with_report(&passphrase, unisync_core::backup::DEFAULT_BACKUP_PAYLOAD_LIMIT)
                    .map_err(|e| e.to_string())?;
                write_new_file(&path, &report.value, force)?;
                Ok::<_, String>(serde_json::json!({
                    "path": path, "bytes": report.value.len(),
                    "skippedCount": report.skipped.len(), "skipped": report.skipped
                }))
            })
            .await
            {
                Ok(Ok(val)) => ok_json(val),
                Ok(Err(e)) => err_resp(e),
                Err(e) => err_resp(format!("internal backup export error: {e}")),
            }
        }
        IpcRequest::ImportBackup { path, passphrase } => {
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || {
                let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                let report = eng
                    .import_backup_with_report(&bytes, &passphrase)
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>(serde_json::json!({
                    "imported": report.value, "skippedCount": report.skipped.len(), "skipped": report.skipped
                }))
            })
            .await
            {
                Ok(Ok(val)) => ok_json(val),
                Ok(Err(e)) => err_resp(e),
                Err(e) => err_resp(format!("internal backup import error: {e}")),
            }
        }
        IpcRequest::SendFiles { peer, paths, note } => {
            let peers: Vec<(DeviceId, String)> = engine
                .active_members()
                .into_iter()
                .filter(|m| m.device_id != engine.device_id())
                .map(|m| (m.device_id, m.device_name))
                .collect();
            let peer_id = match resolve_peer(&peers, &peer) {
                Ok(id) => id,
                Err(error) => return err_resp(error),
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
        IpcRequest::TriggerStack | IpcRequest::TriggerShelf | IpcRequest::PasteNext => {
            let trigger = match req {
                IpcRequest::TriggerStack => OverlayTrigger::Stack,
                IpcRequest::TriggerShelf => OverlayTrigger::Shelf,
                IpcRequest::PasteNext => OverlayTrigger::PasteNext,
                _ => unreachable!(),
            };
            let started = Instant::now();
            match overlay_handler {
                Some(handler) => match handler(trigger) {
                    Ok(()) => ok_json(serde_json::json!({
                        "action": trigger.as_str(),
                        "dispatched": true,
                        "elapsed_ms": started.elapsed().as_millis() as u64,
                    })),
                    Err(msg) => err_resp(msg),
                },
                None => err_resp(
                    "overlay trigger requires the desktop UI owner; headless daemon has no GUI surface",
                ),
            }
        }
        IpcRequest::ListSpaceRules => {
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || {
                eng.storage()
                    .list_space_routing_rules()
                    .map_err(|e| e.to_string())
            })
            .await
            {
                Ok(Ok(rules)) => ok_json(serde_json::to_value(rules).unwrap_or_default()),
                Ok(Err(e)) => err_resp(e),
                Err(e) => err_resp(format!("internal space rules error: {e}")),
            }
        }
        IpcRequest::SetItemSpace { item_id, space } => match Uuid::parse_str(item_id.trim()) {
            Ok(id) => {
                match engine.storage().get_item(id) {
                    Ok(Some(rec)) if !rec.is_deleted => {}
                    Ok(_) => return err_resp("item not found"),
                    Err(e) => return err_resp(e.to_string()),
                };
                match engine.set_clip_space(id, space).await {
                    Ok(changed) => ok_json(serde_json::json!({
                        "item_id": id.to_string(),
                        "space": space.as_str(),
                        "changed": changed,
                    })),
                    Err(e) => err_resp(e.to_string()),
                }
            }
            Err(e) => err_resp(format!("invalid item UUID: {e}")),
        },
        IpcRequest::TeamList { include_inactive } => {
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || {
                let circles = eng
                    .storage()
                    .list_team_circles(!include_inactive)
                    .map_err(|e| e.to_string())?;
                let list: Vec<serde_json::Value> = circles
                    .iter()
                    .map(|circle| {
                        let member_devices = eng
                            .storage()
                            .list_team_member_devices(circle.team_circle_id)
                            .map(|rows| rows.len())
                            .unwrap_or(0);
                        team_circle_json(circle, member_devices)
                    })
                    .collect();
                Ok::<_, String>(list)
            })
            .await
            {
                Ok(Ok(list)) => ok_json(serde_json::Value::Array(list)),
                Ok(Err(e)) => err_resp(e),
                Err(e) => err_resp(format!("internal team list error: {e}")),
            }
        }
        IpcRequest::TeamInbox {
            circle,
            limit,
            include_dismissed,
        } => {
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || {
                let circle_id = match circle.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(raw) => Some(resolve_team_circle_filter(&eng, raw)?),
                    None => None,
                };
                let effective_limit = if limit == 0 { 50 } else { limit.min(500) };
                let items = eng
                    .storage()
                    .list_team_inbox_items(
                        circle_id,
                        include_dismissed,
                        now_unix_ms(),
                        effective_limit,
                        0,
                    )
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>(items.iter().map(team_inbox_item_json).collect::<Vec<_>>())
            })
            .await
            {
                Ok(Ok(list)) => ok_json(serde_json::Value::Array(list)),
                Ok(Err(e)) => err_resp(e),
                Err(e) => err_resp(format!("internal team inbox error: {e}")),
            }
        }
        IpcRequest::TeamSaveFiles { team_item_id, dest } => {
            let Ok(id) = Uuid::parse_str(team_item_id.trim()) else {
                return err_resp("invalid team_item_id");
            };
            if !dest.is_absolute() {
                return err_resp("the destination must be an absolute path");
            }
            let eng = engine.clone();
            match tokio::task::spawn_blocking(move || eng.save_team_item_files(id, &dest)).await {
                Ok(Ok(paths)) if paths.is_empty() => err_resp("this item has no files"),
                Ok(Ok(paths)) => ok_json(serde_json::json!(paths)),
                Ok(Err(e)) => err_resp(e.to_string()),
                Err(e) => err_resp(format!("internal team file error: {e}")),
            }
        }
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

/// Listener published by whichever process owns the data directory.
pub struct OwnerIpc {
    pub addr: SocketAddr,
    endpoint_path: PathBuf,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for OwnerIpc {
    fn drop(&mut self) {
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
        let _ = std::fs::remove_file(&self.endpoint_path);
    }
}

/// Binds `127.0.0.1:0`, writes `cli-endpoint.json`, and serves the existing CLI commands
/// on `engine`. The caller must already own `data_dir` so a second engine cannot start.
pub async fn serve_owner_ipc(engine: Arc<UniSyncEngine>, data_dir: &Path) -> io::Result<OwnerIpc> {
    serve_owner_ipc_inner(engine, data_dir, None).await
}

/// Like [`serve_owner_ipc`], additionally wiring a GUI [`OverlayHandler`] for `unisync stack`,
/// `unisync shelf`, and `unisync paste-next` authenticated sub-5ms loopback triggers (`CD-02`).
pub async fn serve_owner_ipc_with_overlay_handler(
    engine: Arc<UniSyncEngine>,
    data_dir: &Path,
    overlay_handler: OverlayHandler,
) -> io::Result<OwnerIpc> {
    serve_owner_ipc_inner(engine, data_dir, Some(overlay_handler)).await
}

async fn serve_owner_ipc_inner(
    engine: Arc<UniSyncEngine>,
    data_dir: &Path,
    overlay_handler: Option<OverlayHandler>,
) -> io::Result<OwnerIpc> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let mut token_bytes = [0u8; 32];
    OsRng.fill_bytes(&mut token_bytes);
    let bearer_token = hex::encode(token_bytes);
    let endpoint_path = endpoint_file_path(data_dir);
    write_endpoint_file(
        &endpoint_path,
        &CliEndpointFile {
            pid: std::process::id(),
            addr: addr.to_string(),
            bearer_token: bearer_token.clone(),
            api_version: 1,
        },
    )?;
    let expected_hash = *blake3::hash(bearer_token.as_bytes()).as_bytes();
    let conn_limit = Arc::new(Semaphore::new(MAX_IPC_CONNECTIONS));
    let task = tokio::spawn(async move {
        loop {
            let Ok(permit) = conn_limit.clone().acquire_owned().await else {
                break;
            };
            let stream = match listener.accept().await {
                Ok((stream, _)) => {
                    let _ = stream.set_nodelay(true);
                    stream
                }
                Err(err) => {
                    warn!("owner IPC accept error: {err}");
                    drop(permit);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let engine = engine.clone();
            let overlay_handler = overlay_handler.clone();
            tokio::spawn(async move {
                let _permit = permit;
                handle_ipc_client(stream, engine, expected_hash, overlay_handler).await;
            });
        }
    });
    Ok(OwnerIpc {
        addr,
        endpoint_path,
        task: Mutex::new(Some(task)),
    })
}

#[cfg(windows)]
fn restrict_file_to_current_user(path: &Path) -> io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_CLASS: u32 = 1;
    const SDDL_REVISION_1: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    const SE_FILE_OBJECT: u32 = 1;

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn LocalFree(ptr: *mut c_void) -> *mut c_void;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(proc: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn GetTokenInformation(
            token: *mut c_void,
            info_class: u32,
            info: *mut c_void,
            info_len: u32,
            ret_len: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, out_str: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl: *const u16,
            rev: u32,
            sd_out: *mut *mut c_void,
            sd_size: *mut u32,
        ) -> i32;
        fn GetSecurityDescriptorDacl(
            sd: *mut c_void,
            present: *mut i32,
            dacl: *mut *mut c_void,
            defaulted: *mut i32,
        ) -> i32;
        fn SetNamedSecurityInfoW(
            object_name: *const u16,
            object_type: u32,
            sec_info: u32,
            owner: *mut c_void,
            group: *mut c_void,
            dacl: *mut c_void,
            sacl: *mut c_void,
        ) -> u32;
    }

    // SAFETY: Standard Win32 ACL restriction scoping `path` to current user SID + SYSTEM.
    unsafe {
        let mut token: *mut c_void = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TOKEN_USER_CLASS, ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseHandle(token);
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TOKEN_USER_CLASS,
            buf.as_mut_ptr().cast::<c_void>(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let sid = (*(buf.as_ptr().cast::<SidAndAttributes>())).sid;
        let mut sid_wide_ptr: *mut u16 = ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut sid_wide_ptr) == 0 || sid_wide_ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0usize;
        while *sid_wide_ptr.add(len) != 0 {
            len += 1;
        }
        let sid_str = String::from_utf16_lossy(std::slice::from_raw_parts(sid_wide_ptr, len));
        LocalFree(sid_wide_ptr.cast::<c_void>());

        let sddl = format!("D:P(A;;FA;;;{sid_str})(A;;FA;;;SY)");
        let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd: *mut c_void = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_wide.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            ptr::null_mut(),
        ) == 0
            || sd.is_null()
        {
            return Err(io::Error::last_os_error());
        }
        let mut present = 0i32;
        let mut dacl: *mut c_void = ptr::null_mut();
        let mut defaulted = 0i32;
        let got_dacl = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
        let status = if got_dacl != 0 && present != 0 {
            let path_wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            SetNamedSecurityInfoW(
                path_wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            )
        } else {
            1
        };
        LocalFree(sd);
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }
}

#[cfg(windows)]
fn replace_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(src: *const u16, dst: *const u16, flags: u32) -> i32;
    }

    let src_wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_wide: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: Both pointers are valid NUL-terminated UTF-16 paths.
    let ok = unsafe {
        MoveFileExW(
            src_wide.as_ptr(),
            dst_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
fn replace_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    std::fs::rename(src, dst)
}

fn write_endpoint_file(path: &Path, file: &CliEndpointFile) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;

    let mut nonce = [0u8; 8];
    OsRng.fill_bytes(&mut nonce);
    let tmp = parent.join(format!(
        ".cli-endpoint.{}.{}.tmp",
        std::process::id(),
        hex::encode(nonce)
    ));

    let payload = format!(
        "{}\n",
        serde_json::to_string_pretty(file).map_err(io::Error::other)?
    );

    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> io::Result<()> {
        let mut out = opts.open(&tmp)?;
        #[cfg(windows)]
        {
            // Restrict DACL before writing bearer token bytes.
            if let Err(err) = restrict_file_to_current_user(&tmp) {
                warn!("could not tighten Windows ACL on cli-endpoint temp file: {err}");
            }
        }
        out.write_all(payload.as_bytes())?;
        out.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    if let Err(err) = replace_file_atomic(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Restricts a secret file to the current user. Unix callers create it with mode `0600`;
/// on Windows this replaces the inherited access list.
pub fn restrict_file_to_owner(path: &Path) {
    #[cfg(windows)]
    if let Err(err) = restrict_file_to_current_user(path) {
        warn!("could not tighten Windows ACL on {}: {err}", path.display());
    }
    #[cfg(not(windows))]
    let _ = path;
}

/// An owner holds `instance.lock` for as long as it serves. A free lock beside an endpoint
/// file means the owner is gone, and its port may now belong to another program.
fn endpoint_is_stale(data_dir: &Path) -> bool {
    data_dir.join("instance.lock").is_file()
        && unisync_presence::read_live_owner(data_dir).is_none()
}

/// Returns `true` when `cli-endpoint.json` exists for `data_dir` (without printing diagnostics).
pub fn has_owner_endpoint(data_dir: &Path) -> bool {
    endpoint_file_path(data_dir).is_file()
}

/// Removes `<data_dir>/cli-endpoint.json` if present (ignoring NotFound).
/// Callers must already hold the exclusive data-dir owner lock (`instance.lock`).
pub fn remove_owner_endpoint_file(data_dir: &Path) {
    let _ = std::fs::remove_file(endpoint_file_path(data_dir));
}

/// Acquires the exclusive `instance.lock` for `data_dir` BEFORE unlinking any stale
/// `cli-endpoint.json`. If another live or starting process holds `instance.lock`, returns
/// `Err(AcquireError::Busy { .. })` and leaves `cli-endpoint.json` completely untouched.
pub fn acquire_and_cleanup_stale_owner_endpoint(
    data_dir: &Path,
    role: &str,
) -> Result<unisync_presence::DataDirGuard, unisync_presence::AcquireError> {
    let owner = unisync_presence::try_acquire_data_dir(data_dir, role)?;
    remove_owner_endpoint_file(data_dir);
    Ok(owner)
}

/// Live counters recorded by [`DaemonEventMonitor`] while draining `UniSyncEngine::subscribe_reliable`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DaemonEventStats {
    pub remote_pastes_received: u64,
    pub otps_received: u64,
    pub team_offers_received: u64,
    pub direct_offers_received: u64,
    pub transfers_completed: u64,
    pub urgent_lag_recoveries: u64,
    pub urgent_skipped: u64,
    pub non_urgent_lag_recoveries: u64,
    pub non_urgent_skipped: u64,
    pub last_reconciled_connected_peers: usize,
    pub last_reconciled_active_otps: usize,
    pub last_reconciled_pending_team_offers: usize,
}

/// Production background event consumer used by `unisync daemon`.
///
/// Consumes [`UniSyncEngine::subscribe_reliable`] so urgent OTP, Team Offer, Direct File Offer,
/// Personal Clip, and Peer lifecycle arrivals are never dropped even if a burst overflows the
/// non-urgent broadcast ring. Reconcile snapshots on either kind of lag.
pub struct DaemonEventMonitor {
    stats: Arc<Mutex<DaemonEventStats>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl DaemonEventMonitor {
    /// Spawns the production daemon event monitor on a fresh [`ReliableEventStream`].
    pub fn spawn(engine: Arc<UniSyncEngine>) -> Self {
        let stream = engine.subscribe_reliable();
        Self::from_stream(engine, stream)
    }

    /// Spawns the production daemon event monitor over an existing [`ReliableEventStream`].
    pub fn from_stream(engine: Arc<UniSyncEngine>, mut stream: ReliableEventStream) -> Self {
        let stats = Arc::new(Mutex::new(DaemonEventStats::default()));
        let stats_task = Arc::clone(&stats);
        let task = tokio::spawn(async move {
            let mut reconciled_gap = None;
            while let Some(item) = stream.recv().await {
                let urgent_gap = matches!(&item, ReliableEngineEvent::UrgentLagged { .. });
                if matches!(&item, ReliableEngineEvent::Event(_)) {
                    reconciled_gap = None;
                }
                match item {
                    ReliableEngineEvent::Event(ev) => match *ev {
                        EngineEvent::RemotePasteReceived(rec) => {
                            stats_task
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .remote_pastes_received += 1;
                            info!(
                                "REMOTE PASTE received id={} type={:?} size_bytes={}",
                                rec.id, rec.primary_type, rec.total_size_bytes
                            );
                        }
                        EngineEvent::OtpReceived {
                            record,
                            origin_device_name,
                        } => {
                            stats_task
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .otps_received += 1;
                            let service = record
                                .otp_info
                                .as_ref()
                                .and_then(|o| o.service_name.as_deref())
                                .unwrap_or("unknown");
                            info!(
                                "URGENT OTP received id={} from={} service={}",
                                record.id, origin_device_name, service
                            );
                        }
                        EngineEvent::TeamOfferArrived(offer) => {
                            stats_task
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .team_offers_received += 1;
                            info!(
                                "URGENT TEAM OFFER arrived dispatch_id={} circle={} items={}",
                                offer.dispatch_id.0,
                                offer.team_circle_id.to_hex(),
                                offer.items.len()
                            );
                        }
                        EngineEvent::FileTransferUpdated(snap) => {
                            if snap.status == TransferStatus::Offered {
                                stats_task
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .direct_offers_received += 1;
                                info!(
                                    "URGENT DIRECT TRANSFER OFFER id={} entries={} bytes={}",
                                    snap.transfer_id,
                                    snap.entries.len(),
                                    snap.total_bytes
                                );
                            } else if snap.status == TransferStatus::Completed {
                                stats_task
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .transfers_completed += 1;
                                info!(
                                    "DIRECT TRANSFER completed id={} bytes={}",
                                    snap.transfer_id, snap.total_bytes
                                );
                            }
                        }
                        EngineEvent::PeerConnected {
                            device_name, tier, ..
                        } => {
                            info!("PEER CONNECTED {} via {:?}", device_name, tier);
                        }
                        EngineEvent::PeerDisconnected { device_id } => {
                            info!("PEER DISCONNECTED {}", device_id.to_hex());
                        }
                        EngineEvent::PeerDiscoveryChanged => {
                            info!("peer discovery snapshot changed");
                        }
                        _ => {}
                    },
                    ReliableEngineEvent::UrgentLagged { skipped }
                    | ReliableEngineEvent::NonUrgentLagged { skipped } => {
                        // Adjacent evicted matrices may report individual gaps. Count
                        // each one, but only take one snapshot per contiguous gap.
                        {
                            let mut st = stats_task.lock().unwrap_or_else(|e| e.into_inner());
                            let counter = if urgent_gap {
                                &mut st.urgent_skipped
                            } else {
                                &mut st.non_urgent_skipped
                            };
                            *counter = counter.saturating_add(skipped);
                        }
                        if reconciled_gap == Some(urgent_gap) {
                            continue;
                        }
                        if urgent_gap {
                            warn!(skipped, "urgent arrivals unavailable after replay");
                        }
                        let connected_peers = engine.connected_peers().await.len();
                        let snapshots = Arc::clone(&engine);
                        let result = tokio::task::spawn_blocking(move || {
                            let otps = snapshots.list_active_otps().map(|v| v.len()).ok();
                            (otps, snapshots.list_pending_team_offers().len())
                        })
                        .await;
                        let Ok((Some(active_otps), pending_team_offers)) = result else {
                            warn!("could not reconcile event snapshots after lag");
                            continue;
                        };
                        reconciled_gap = Some(urgent_gap);
                        let mut st = stats_task.lock().unwrap_or_else(|e| e.into_inner());
                        if urgent_gap {
                            st.urgent_lag_recoveries += 1;
                        } else {
                            st.non_urgent_lag_recoveries += 1;
                        }
                        st.last_reconciled_connected_peers = connected_peers;
                        st.last_reconciled_active_otps = active_otps;
                        st.last_reconciled_pending_team_offers = pending_team_offers;
                        info!(skipped, urgent_gap, "reconciled daemon snapshots after event lag");
                    }
                }
            }
        });
        Self {
            stats,
            task: Mutex::new(Some(task)),
        }
    }

    /// Returns a consistent snapshot of observed urgent arrivals and lag-recovery counts.
    pub fn stats(&self) -> DaemonEventStats {
        self.stats
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for DaemonEventMonitor {
    fn drop(&mut self) {
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
    }
}

/// Reads `cli-endpoint.json` or prints why the CLI cannot reach the running owner.
pub fn load_owner_endpoint(data_dir: &Path) -> Result<(), i32> {
    let ep_path = endpoint_file_path(data_dir);
    if ep_path.is_file() {
        return Ok(());
    }
    if let Some(owner) = unisync_presence::read_live_owner(data_dir) {
        eprintln!(
            "UniSync data directory is owned by the {} process (pid {}), but it has not published {}.",
            owner.role,
            owner.pid,
            ep_path.display()
        );
    } else {
        eprintln!(
            "UniSync is not running (missing {}). Start the desktop app or `unisync daemon`.",
            ep_path.display()
        );
    }
    Err(3)
}

/// Same client path `unisync status` uses: read the owner endpoint and send one command.
pub async fn transact(data_dir: &Path, req: IpcRequest) -> Result<IpcResponse, i32> {
    load_owner_endpoint(data_dir)?;
    let ep_path = endpoint_file_path(data_dir);
    let raw = std::fs::read_to_string(&ep_path).map_err(|error| {
        eprintln!("could not read {}: {error}", ep_path.display());
        3
    })?;
    let ep: CliEndpointFile = serde_json::from_str(&raw).map_err(|error| {
        eprintln!("corrupt cli-endpoint.json: {error}");
        // No request has been sent. Offline-capable commands can attempt recovery
        // under instance.lock, just as for a missing or unreachable endpoint.
        3
    })?;
    if endpoint_is_stale(data_dir) {
        eprintln!(
            "UniSync is not running (leftover {}). Start the desktop app or `unisync daemon`.",
            ep_path.display()
        );
        return Err(3);
    }
    let mut stream =
        match tokio::time::timeout(IPC_CLIENT_CONNECT_TIMEOUT, TcpStream::connect(&ep.addr)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => {
                eprintln!(
                    "Failed to connect to the UniSync owner at {}: {error}",
                    ep.addr
                );
                return Err(3);
            }
            Err(_) => {
                eprintln!(
                    "Timed out connecting to the UniSync owner at {}",
                    ep.addr
                );
                return Err(3);
            }
        };
    let _ = stream.set_nodelay(true);
    let mut line = serde_json::to_string(&IpcEnvelope {
        token: ep.bearer_token,
        req,
    })
    .unwrap_or_default();
    line.push('\n');
    match tokio::time::timeout(IPC_WRITE_TIMEOUT, async {
        stream.write_all(line.as_bytes()).await?;
        stream.flush().await
    })
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            eprintln!("Failed sending IPC request: {error}");
            return Err(1);
        }
        Err(_) => {
            eprintln!("Timed out sending IPC request");
            return Err(1);
        }
    }
    let mut limited = BufReader::new(stream.take((MAX_IPC_RESPONSE_BYTES as u64).saturating_add(1)));
    let mut buf = Vec::new();
    match tokio::time::timeout(IPC_CLIENT_READ_TIMEOUT, limited.read_until(b'\n', &mut buf)).await {
        Ok(Ok(0)) => {
            eprintln!("UniSync owner closed IPC connection without responding");
            return Err(1);
        }
        Ok(Ok(_)) => {
            if buf.len() > MAX_IPC_RESPONSE_BYTES {
                eprintln!("IPC response exceeded maximum allowed size");
                return Err(1);
            }
        }
        Ok(Err(error)) => {
            eprintln!("Failed reading IPC response: {error}");
            return Err(1);
        }
        Err(_) => {
            eprintln!("Timed out waiting for IPC response");
            return Err(1);
        }
    }
    serde_json::from_slice(&buf).map_err(|error| {
        eprintln!("Invalid IPC response: {error}");
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};
    use unisync_core::EngineConfig;
    use unisync_protocol::PlatformKind;

    #[tokio::test]
    async fn pulling_a_stored_blob_without_force_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg =
            EngineConfig::default_for(dir.path().into(), "Pull".into(), PlatformKind::Linux);
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let _ipc = serve_owner_ipc(engine.clone(), dir.path()).await.expect("ipc");
        let text = "large clip ".repeat(20_000);
        let item = engine
            .capture_local_text(text.clone(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("captured");

        let out = tempfile::tempdir().unwrap();
        let existing = out.path().join("existing.txt");
        std::fs::write(&existing, "mine").unwrap();
        let pull = |out_path: PathBuf| IpcRequest::PullBlob {
            item_id: item.id.to_string(),
            out_path,
            force: false,
        };
        for response in [
            transact(dir.path(), pull(existing.clone())).await.unwrap(),
            transact_without_overwrite(dir.path(), pull(existing.clone()))
                .await
                .unwrap(),
        ] {
            assert!(!response.ok, "{response:?}");
        }
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "mine");

        let fresh = out.path().join("fresh.txt");
        let saved = transact_without_overwrite(dir.path(), pull(fresh.clone()))
            .await
            .unwrap();
        assert!(saved.ok, "{saved:?}");
        assert_eq!(saved.data["saved_to"].as_str(), fresh.to_str());
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), text);
        // Only the two files remain: the temporary folder is gone.
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 2);
        engine.shutdown();
    }

    #[tokio::test]
    async fn adding_history_from_mcp_or_cli_retains_the_os_clipboard_image() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(dir.path().into(), "History".into(), PlatformKind::Linux);
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.max_storage_bytes = 100 * 1024;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let probe = ClipboardProbe::default();
        let current = engine.capture_local_image(
            vec![1; 60 * 1024], "image/png".into(), None, None, None, &probe,
        ).await.unwrap().unwrap();
        let import = || engine.capture_manual_image(
            vec![2; 60 * 1024], "image/png".into(), None, None, None, &probe,
        );
        add_clipboard_text(&engine, "Synthetic note".into(), vec![], true).await.unwrap();
        assert!(import().await.unwrap_err().to_string().contains("storage is full"));
        let path = dir.path().join("note.txt");
        std::fs::write(&path, b"file").unwrap();
        let result = dispatch_ipc_local(engine.clone(), IpcRequest::CopyFiles { paths: vec![path] }).await;
        assert!(result.ok);
        assert!(import().await.unwrap_err().to_string().contains("storage is full"));
        assert!(engine.storage().visible_item(current.id).unwrap().is_some());
        engine.shutdown();
    }

    #[tokio::test]
    async fn a_private_save_of_a_shared_code_leaves_the_shared_item_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg =
            EngineConfig::default_for(dir.path().into(), "Code".into(), PlatformKind::Linux);
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let shared = engine
            .capture_local_text("482910".into(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("captured");
        let before = engine.storage().get_item(shared.id).unwrap().unwrap();

        let saved = add_clipboard_text(&engine, "482910".into(), vec!["mine".into()], false)
            .await
            .unwrap();
        let id = Uuid::parse_str(saved["id"].as_str().unwrap()).unwrap();
        assert_ne!(id, shared.id);
        assert_eq!(engine.storage().get_item(id).unwrap().unwrap().tags, ["mine"]);
        assert_eq!(engine.storage().get_item(shared.id).unwrap().unwrap(), before);
        engine.shutdown();
    }

    #[tokio::test]
    async fn a_pulled_folder_can_be_pulled_again_after_the_source_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg =
            EngineConfig::default_for(dir.path().into(), "Folder".into(), PlatformKind::Linux);
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        // Files are referenced where they are, not copied into the blob store.
        cfg.local_ref_threshold_bytes = 32;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let _ipc = serve_owner_ipc(engine.clone(), dir.path()).await.expect("ipc");
        let source = tempfile::tempdir().unwrap();
        let album = source.path().join("album");
        std::fs::create_dir(&album).unwrap();
        std::fs::write(album.join("a.txt"), "first file ".repeat(20)).unwrap();
        std::fs::write(album.join("b.txt"), "second file ".repeat(20)).unwrap();
        let item = engine
            .capture_local_files(vec![album], &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("captured");

        let out = tempfile::tempdir().unwrap();
        let pull = |name: &str| IpcRequest::PullBlob {
            item_id: item.id.to_string(),
            out_path: out.path().join(name),
            force: false,
        };
        let first = transact_without_overwrite(dir.path(), pull("first"))
            .await
            .unwrap();
        assert!(first.ok, "{first:?}");
        drop(source);
        let second = transact_without_overwrite(dir.path(), pull("second"))
            .await
            .unwrap();
        assert!(second.ok, "{second:?}");
        let folder = PathBuf::from(second.data["paths"][0].as_str().unwrap());
        assert_eq!(
            std::fs::read_to_string(folder.join("b.txt")).unwrap(),
            "second file ".repeat(20)
        );
        // No temporary folder is left behind.
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 2);
        engine.shutdown();
    }

    #[tokio::test]
    async fn desktop_owner_serves_cli_commands_and_enforces_ipc_hardening() {
        let dir = std::env::temp_dir().join(format!(
            "unisync-owner-ipc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let owner = unisync_presence::try_acquire_data_dir(&dir, "desktop").unwrap();
        let mut cfg = EngineConfig::default_for(dir.clone(), "Desk".into(), PlatformKind::MacOs);
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let ipc = serve_owner_ipc(engine.clone(), &dir).await.expect("ipc");

        let busy = unisync_presence::try_acquire_data_dir(&dir, "daemon").unwrap_err();
        assert!(busy.to_string().contains("desktop"));

        let status = transact(&dir, IpcRequest::Status).await.expect("status");
        assert!(status.ok, "{status:?}");
        assert_eq!(
            status.data["device_id"].as_str(),
            Some(engine.device_id().to_hex().as_str())
        );

        // Copy + delete -> GetPaste must NOT return deleted item
        let copied = transact(
            &dir,
            IpcRequest::CopyText {
                text: "ephemeral-secret".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: None,
            },
        )
        .await
        .expect("copy");
        assert!(copied.ok);
        let item_id = copied.data["id"].as_str().unwrap().to_string();
        let del = transact(
            &dir,
            IpcRequest::Delete {
                item_id: item_id.clone(),
                local_only: false,
            },
        )
        .await
        .expect("delete");
        assert!(del.ok);
        let ghost = transact(
            &dir,
            IpcRequest::GetPaste {
                id: Some(item_id),
            },
        )
        .await
        .expect("get deleted");
        assert!(!ghost.ok);

        // Forged token rejected
        let endpoint = std::fs::read_to_string(endpoint_file_path(&dir)).unwrap();
        let mut forged: CliEndpointFile = serde_json::from_str(&endpoint).unwrap();
        forged.bearer_token = "0".repeat(64);
        let mut stream = TcpStream::connect(&forged.addr).await.unwrap();
        let mut line = serde_json::to_string(&IpcEnvelope {
            token: forged.bearer_token,
            req: IpcRequest::Status,
        })
        .unwrap();
        line.push('\n');
        stream.write_all(line.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut response = String::new();
        reader.read_line(&mut response).await.unwrap();
        let denied: IpcResponse = serde_json::from_str(&response).unwrap();
        assert!(!denied.ok);
        assert_eq!(denied.error.as_deref(), Some("unauthorized IPC token"));

        // Oversized unauthenticated IPC frame rejected without OOM
        let mut flood = TcpStream::connect(&forged.addr).await.unwrap();
        let chunk = vec![b'A'; 1024 * 1024];
        for _ in 0..9 {
            if flood.write_all(&chunk).await.is_err() {
                break;
            }
        }
        let mut resp_reader = BufReader::new(flood);
        let mut flood_resp = String::new();
        let _ = resp_reader.read_line(&mut flood_resp).await;
        if !flood_resp.is_empty() {
            let parsed: IpcResponse = serde_json::from_str(&flood_resp).unwrap();
            assert!(!parsed.ok);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(endpoint_file_path(&dir))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        drop(ipc);
        assert!(!endpoint_file_path(&dir).exists());
        engine.shutdown();
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn get_paste_hydrates_spilled_text_html_and_rtf() {
        let dir = std::env::temp_dir().join(format!(
            "unisync-owner-ipc-spilled-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let owner = unisync_presence::try_acquire_data_dir(&dir, "desktop").unwrap();
        let mut cfg = EngineConfig::default_for(dir.clone(), "Desk".into(), PlatformKind::Windows);
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let ipc = serve_owner_ipc(engine.clone(), &dir).await.expect("ipc");

        // Create >64 KiB plain text, HTML, and RTF so every representation spills to BlobStore.
        let large_text = format!("TEXT-START-{}-TEXT-END", "x".repeat(85 * 1024));
        let large_html = format!("<p>HTML-START-{}-HTML-END</p>", "h".repeat(70 * 1024));
        let large_rtf = format!(r"{{\rtf1 RTF-START-{}-RTF-END}}", "r".repeat(70 * 1024));
        let saved = engine
            .capture_local_text(
                large_text.clone(),
                Some(large_html.clone()),
                Some(large_rtf.clone().into_bytes()),
                &ClipboardProbe::default(),
            )
            .await
            .expect("capture spilled text")
            .expect("record saved");

        // Confirm raw SQLCipher record carries spilled BlobRefs and truncated 8 KiB preview.
        let stored = engine.storage().get_item(saved.id).unwrap().unwrap();
        assert!(
            stored.plain_text_preview().unwrap().len() <= 8 * 1024,
            "expected raw stored preview to be truncated to <= 8 KiB"
        );
        assert!(stored
            .representations
            .iter()
            .filter(|rep| is_hydratable_text_rep(rep.rep_type))
            .all(|rep| rep.blob_ref.is_some()));

        // IpcRequest::GetPaste must hydrate the full bytes of text, HTML, and RTF.
        let resp = transact(
            &dir,
            IpcRequest::GetPaste {
                id: Some(saved.id.to_string()),
            },
        )
        .await
        .expect("get spilled paste");
        assert!(resp.ok, "{resp:?}");
        assert_eq!(resp.data["preview"].as_str(), Some(large_text.as_str()));
        assert_eq!(resp.data["text"].as_str(), Some(large_text.as_str()));
        assert_eq!(resp.data["html"].as_str(), Some(large_html.as_str()));
        assert_eq!(resp.data["rtf"].as_str(), Some(large_rtf.as_str()));

        drop(ipc);
        engine.shutdown();
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ipc_request_serde_preserves_legacy_copy_text_and_history_payloads() {
        let legacy_copy: IpcRequest =
            serde_json::from_str(r#"{"CopyText":{"text":"hello legacy"}}"#).unwrap();
        match legacy_copy {
            IpcRequest::CopyText {
                text,
                browser_profile_hint,
                tab_domain,
                space,
            } => {
                assert_eq!(text, "hello legacy");
                assert!(browser_profile_hint.is_none());
                assert!(tab_domain.is_none());
                assert!(space.is_none());
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let legacy_history: IpcRequest = serde_json::from_str(
            r#"{"History":{"query":"abc","pinned_only":false,"limit":10}}"#,
        )
        .unwrap();
        match legacy_history {
            IpcRequest::History {
                query,
                smart_lens,
                space,
                pinned_only,
                limit,
            } => {
                assert_eq!(query.as_deref(), Some("abc"));
                assert!(smart_lens.is_none());
                assert!(space.is_none());
                assert!(!pinned_only);
                assert_eq!(limit, 10);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[tokio::test]
    async fn overlay_triggers_dispatch_fast_with_handler_and_report_truthfully_when_headless() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "OverlayTest".into(),
            PlatformKind::Linux,
        );
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");

        // 1. Headless serve_owner_ipc (no GUI overlay handler): truthful actionable error.
        let headless_ipc = serve_owner_ipc(engine.clone(), dir.path())
            .await
            .expect("headless ipc");
        for req in [
            IpcRequest::TriggerStack,
            IpcRequest::TriggerShelf,
            IpcRequest::PasteNext,
        ] {
            let resp = transact(dir.path(), req).await.expect("overlay ipc");
            assert!(!resp.ok, "headless daemon must reject overlay triggers");
            assert!(
                resp.error
                    .as_deref()
                    .unwrap_or("")
                    .contains("headless daemon has no GUI surface"),
                "unexpected error: {:?}",
                resp.error
            );
        }
        drop(headless_ipc);

        // 2. Desktop owner with registered OverlayHandler: authenticated loopback <5ms dispatch.
        let observed = Arc::new(Mutex::new(Vec::<OverlayTrigger>::new()));
        let observed_cb = observed.clone();
        let handler: OverlayHandler = Arc::new(move |trigger| {
            observed_cb.lock().unwrap().push(trigger);
            Ok(())
        });
        let desktop_ipc = serve_owner_ipc_with_overlay_handler(engine.clone(), dir.path(), handler)
            .await
            .expect("desktop ipc");

        for (req, expected_action, expected_trigger) in [
            (IpcRequest::TriggerStack, "stack", OverlayTrigger::Stack),
            (IpcRequest::TriggerShelf, "shelf", OverlayTrigger::Shelf),
            (IpcRequest::PasteNext, "paste_next", OverlayTrigger::PasteNext),
        ] {
            let resp = transact(dir.path(), req).await.expect("trigger ipc");
            assert!(resp.ok, "{resp:?}");
            assert_eq!(resp.data["action"].as_str(), Some(expected_action));
            assert_eq!(resp.data["dispatched"].as_bool(), Some(true));
            let elapsed_ms = resp.data["elapsed_ms"].as_u64().unwrap();
            assert!(
                elapsed_ms <= 5,
                "overlay handler dispatch should be sub-5ms, got {elapsed_ms}ms"
            );
            assert_eq!(*observed.lock().unwrap().last().unwrap(), expected_trigger);
        }
        assert_eq!(
            *observed.lock().unwrap(),
            vec![
                OverlayTrigger::Stack,
                OverlayTrigger::Shelf,
                OverlayTrigger::PasteNext
            ]
        );
        drop(desktop_ipc);

        // 3. Handler error propagation
        let err_handler: OverlayHandler =
            Arc::new(|_| Err("paste stack is currently empty".into()));
        let err_ipc = serve_owner_ipc_with_overlay_handler(engine.clone(), dir.path(), err_handler)
            .await
            .expect("err ipc");
        let resp = transact(dir.path(), IpcRequest::PasteNext)
            .await
            .expect("paste-next err");
        assert!(!resp.ok);
        assert_eq!(resp.error.as_deref(), Some("paste stack is currently empty"));

        drop(err_ipc);
        engine.shutdown();
    }

    #[tokio::test]
    async fn ipc_space_rules_and_item_space_reassignment_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "SpaceIpcTest".into(),
            PlatformKind::MacOs,
        );
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let ipc = serve_owner_ipc(engine.clone(), dir.path()).await.expect("ipc");

        // Seed two priority-ordered Space routing rules.
        engine
            .storage()
            .upsert_space_routing_rule(&unisync_core::SpaceRoutingRule {
                rule_id: "r-corp".into(),
                match_kind: unisync_core::SpaceRuleMatchKind::Domain,
                pattern: "acme.internal".into(),
                target_space: SpaceId::Work,
                priority: 20,
                enabled: true,
            })
            .unwrap();
        engine
            .storage()
            .upsert_space_routing_rule(&unisync_core::SpaceRoutingRule {
                rule_id: "r-prof".into(),
                match_kind: unisync_core::SpaceRuleMatchKind::BrowserProfile,
                pattern: "Work*".into(),
                target_space: SpaceId::Work,
                priority: 10,
                enabled: true,
            })
            .unwrap();

        let rules_resp = transact(dir.path(), IpcRequest::ListSpaceRules)
            .await
            .expect("list rules");
        assert!(rules_resp.ok, "{rules_resp:?}");
        let rules = rules_resp.data.as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["rule_id"], "r-prof");
        assert_eq!(rules[0]["priority"], 10);
        assert_eq!(rules[1]["rule_id"], "r-corp");
        assert_eq!(rules[1]["target_space"], "work");

        // Capture a personal item, then reassign it to Work via SetItemSpace.
        let copied = transact(
            dir.path(),
            IpcRequest::CopyText {
                text: "quarterly sprint roadmap".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: None,
            },
        )
        .await
        .expect("copy");
        assert!(copied.ok);
        assert_eq!(copied.data["space"], "personal");
        let item_id = copied.data["id"].as_str().unwrap().to_string();

        let moved = transact(
            dir.path(),
            IpcRequest::SetItemSpace {
                item_id: item_id.clone(),
                space: SpaceId::Work,
            },
        )
        .await
        .expect("set space");
        assert!(moved.ok, "{moved:?}");
        assert_eq!(moved.data["space"], "work");
        assert_eq!(moved.data["changed"], true);

        let work_list = transact(
            dir.path(),
            IpcRequest::History {
                query: None,
                smart_lens: None,
                space: Some("work".into()),
                pinned_only: false,
                limit: 20,
            },
        )
        .await
        .expect("work history");
        assert!(work_list.ok);
        assert_eq!(work_list.data.as_array().unwrap().len(), 1);
        assert_eq!(work_list.data[0]["id"], item_id);
        assert_eq!(work_list.data[0]["space"], "work");

        let personal_list = transact(
            dir.path(),
            IpcRequest::History {
                query: None,
                smart_lens: None,
                space: Some("personal".into()),
                pinned_only: false,
                limit: 20,
            },
        )
        .await
        .expect("personal history");
        assert!(personal_list.ok);
        assert!(personal_list.data.as_array().unwrap().is_empty());

        // Invalid UUID and unknown UUID fail cleanly.
        let bad_uuid = transact(
            dir.path(),
            IpcRequest::SetItemSpace {
                item_id: "not-a-uuid".into(),
                space: SpaceId::Personal,
            },
        )
        .await
        .expect("bad uuid");
        assert!(!bad_uuid.ok);

        let missing = transact(
            dir.path(),
            IpcRequest::SetItemSpace {
                item_id: Uuid::now_v7().to_string(),
                space: SpaceId::Personal,
            },
        )
        .await
        .expect("missing item");
        assert!(!missing.ok);

        drop(ipc);
        engine.shutdown();
    }

    #[tokio::test]
    async fn ipc_team_list_and_team_inbox_queries_respect_quarantine_and_filters() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "TeamIpcTest".into(),
            PlatformKind::Linux,
        );
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let ipc = serve_owner_ipc(engine.clone(), dir.path()).await.expect("ipc");

        let now = now_unix_ms();
        let founder_dev = unisync_core::DeviceIdentity::generate();
        let founder_keys = unisync_core::UserIdentityKeys::generate();
        let founder_user = founder_keys.make_profile("Maya Lin", 7).unwrap();
        let founder_profile = DeviceProfile {
            device_id: founder_dev.device_id(),
            device_name: "MayaBook".into(),
            platform: PlatformKind::MacOs,
            os_version: "15.0".into(),
            app_version: "0.7.1".into(),
            ed25519_pub: founder_dev.ed25519_public_bytes(),
            x25519_pub: founder_dev.x25519_public_bytes(),
            endpoints: vec![],
            iroh_node_id: None,
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
        };
        let policy = unisync_protocol::TeamCirclePolicy {
            name: "Design Sprint".into(),
            monogram: "DS".into(),
            ttl_mode: unisync_protocol::TeamTtlMode::Persistent,
            expires_at_ms: None,
            join_policy: unisync_protocol::TeamJoinPolicy::CodeAndNearby,
            lan_only: true,
            allow_mesh_vpn: false,
            allow_self_device_addition: true,
            stealth_mdns: false,
        };
        let team_mgr = unisync_core::TeamCircleManager::create(
            &founder_keys,
            founder_user.clone(),
            &founder_dev,
            founder_profile,
            policy,
            now,
        )
        .unwrap();
        let circle_id = team_mgr.team_circle_id();
        engine
            .storage()
            .save_team_circle_snapshot(team_mgr.snapshot(), TeamRole::Host)
            .unwrap();

        let dispatch_id = unisync_protocol::DispatchId::new();
        engine
            .storage()
            .insert_team_dispatch(&unisync_core::TeamDispatchRow {
                dispatch_id,
                batch_id: None,
                team_circle_id: circle_id,
                direction: unisync_core::TeamDispatchDirection::Incoming,
                sender_user_id: founder_user.user_id,
                sender_user_name: "Maya Lin".into(),
                sender_device_id: founder_dev.device_id(),
                sender_device_name: "MayaBook".into(),
                recipient_user_id: founder_user.user_id,
                recipient_user_name: "Local User".into(),
                recipient_device_id: engine.device_id(),
                recipient_device_name: "TeamIpcTest".into(),
                status: unisync_core::TeamDispatchStatus::AcceptedVerified,
                note: Some("sprint assets".into()),
                total_items: 2,
                accepted_items: 2,
                total_bytes: 32,
                transferred_bytes: 32,
                aggregate_blake3: Some([0xAB; 32]),
                error_reason: None,
                expires_at_ms: None,
                created_at_ms: now,
                updated_at_ms: now,
            })
            .unwrap();

        let make_inbox = |title: &str, dismissed: bool, ts: u64| {
            let item_id = Uuid::now_v7();
            let bytes = title.as_bytes().to_vec();
            let hash = *blake3::hash(&bytes).as_bytes();
            TeamInboxItemRow {
                team_item_id: item_id,
                dispatch_id,
                team_circle_id: circle_id,
                sender_user_id: founder_user.user_id,
                sender_user_name: "Maya Lin".into(),
                sender_device_name: "MayaBook".into(),
                primary_type: PasteType::Text,
                title_preview: title.into(),
                content_hash: hash,
                total_size_bytes: bytes.len() as u64,
                marked_sensitive: false,
                is_read: false,
                is_dismissed: dismissed,
                promoted_paste_id: None,
                saved_file_dir: None,
                expires_at_ms: None,
                received_at_ms: ts,
                payload: unisync_protocol::TeamItemPayload {
                    item_index: 0,
                    team_item_id: item_id,
                    primary_type: PasteType::Text,
                    content_hash: hash,
                    representations: vec![unisync_protocol::PasteRepresentation {
                        rep_type: PasteType::Text,
                        mime_type: "text/plain; charset=utf-8".into(),
                        inline_data: Some(bytes.clone()),
                        blob_ref: None,
                        size_bytes: bytes.len() as u64,
                    }],
                    is_code_snippet: false,
                    code_language: None,
                    color_info: None,
                    ocr_text: None,
                    total_size_bytes: bytes.len() as u64,
                },
            }
        };
        let active_item = make_inbox("Hero spec link", false, now + 1);
        let dismissed_item = make_inbox("Old draft note", true, now);
        engine
            .storage()
            .insert_team_inbox_item(&active_item, "Design Sprint")
            .unwrap();
        engine
            .storage()
            .insert_team_inbox_item(&dismissed_item, "Design Sprint")
            .unwrap();

        // 1. TeamList returns the active circle with hex ID and member_devices count.
        let circles_resp = transact(
            dir.path(),
            IpcRequest::TeamList {
                include_inactive: false,
            },
        )
        .await
        .expect("team list");
        assert!(circles_resp.ok, "{circles_resp:?}");
        let circles = circles_resp.data.as_array().unwrap();
        assert_eq!(circles.len(), 1);
        assert_eq!(circles[0]["team_circle_id"], circle_id.to_hex());
        assert_eq!(circles[0]["name"], "Design Sprint");
        assert_eq!(circles[0]["monogram"], "DS");
        assert_eq!(circles[0]["local_role"], "host");
        assert_eq!(circles[0]["member_devices"], 1);

        // 2. TeamInbox returns active item, supports circle filter by hex or name, and hides dismissed by default.
        let inbox_resp = transact(
            dir.path(),
            IpcRequest::TeamInbox {
                circle: Some(circle_id.to_hex()),
                limit: 10,
                include_dismissed: false,
            },
        )
        .await
        .expect("team inbox");
        assert!(inbox_resp.ok, "{inbox_resp:?}");
        let inbox = inbox_resp.data.as_array().unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0]["team_item_id"], active_item.team_item_id.to_string());
        assert_eq!(inbox[0]["title_preview"], "Hero spec link");

        let by_name = transact(
            dir.path(),
            IpcRequest::TeamInbox {
                circle: Some("Design Sprint".into()),
                limit: 10,
                include_dismissed: true,
            },
        )
        .await
        .expect("team inbox by name");
        assert!(by_name.ok);
        assert_eq!(by_name.data.as_array().unwrap().len(), 2);

        // 3. Unknown circle returns an error.
        let bad_circle = transact(
            dir.path(),
            IpcRequest::TeamInbox {
                circle: Some("nonexistent-circle".into()),
                limit: 10,
                include_dismissed: false,
            },
        )
        .await
        .expect("bad circle");
        assert!(!bad_circle.ok);

        // Files can be saved only for an item that exists and has some.
        for (item, error) in [
            (active_item.team_item_id, "no files"),
            (Uuid::now_v7(), "no longer available"),
        ] {
            let saved = transact(dir.path(), IpcRequest::TeamSaveFiles {
                team_item_id: item.to_string(),
                dest: dir.path().join("copies"),
            }).await.expect("save files");
            assert!(saved.error.unwrap().contains(error));
        }

        // 4. Personal History stays 100% isolated from quarantined Team Inbox items (CD-14).
        let personal_hist = transact(
            dir.path(),
            IpcRequest::History {
                query: None,
                smart_lens: None,
                space: None,
                pinned_only: false,
                limit: 20,
            },
        )
        .await
        .expect("history");
        assert!(personal_hist.ok);
        assert!(personal_hist.data.as_array().unwrap().is_empty());

        drop(ipc);
        engine.shutdown();
    }

    #[tokio::test]
    async fn ipc_set_item_space_replicates_to_paired_peer_and_work_safe_isolates_history_and_paste() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();

        let make_cfg = |dir: &Path, name: &str| {
            let mut cfg = EngineConfig::default_for(
                dir.to_path_buf(),
                name.to_string(),
                PlatformKind::Windows,
            );
            cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
            cfg.enable_mdns = false;
            cfg.enable_iroh = false;
            cfg
        };

        let engine_a = UniSyncEngine::start(make_cfg(dir_a.path(), "SpacePeerA"))
            .await
            .unwrap();
        let engine_b = UniSyncEngine::start(make_cfg(dir_b.path(), "SpacePeerB"))
            .await
            .unwrap();
        engine_a.set_spaces_enabled(true).unwrap();
        engine_b.set_spaces_enabled(true).unwrap();

        let offer = engine_a
            .start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap();
        engine_b
            .pair_with_pin(engine_a.local_quic_addr(), &offer.pin6.unwrap())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while engine_a.connected_peers().await.is_empty()
                || engine_b.connected_peers().await.is_empty()
            {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("peers connected");

        let ipc_a = serve_owner_ipc(engine_a.clone(), dir_a.path())
            .await
            .unwrap();

        // 1. Copy personal item via IPC, then reassign to Work via SetItemSpace IPC ->
        //    must wake background replication and converge to Work on paired peer B!
        let copied = transact(
            dir_a.path(),
            IpcRequest::CopyText {
                text: "secret-project-space-sync".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: Some(SpaceId::Personal),
            },
        )
        .await
        .unwrap();
        assert!(copied.ok);
        let item_id_str = copied.data["id"].as_str().unwrap().to_string();
        let item_id = Uuid::parse_str(&item_id_str).unwrap();

        let moved = transact(
            dir_a.path(),
            IpcRequest::SetItemSpace {
                item_id: item_id_str.clone(),
                space: SpaceId::Work,
            },
        )
        .await
        .unwrap();
        assert!(moved.ok, "{moved:?}");
        assert_eq!(moved.data["space"], "work");

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(Some((SpaceId::Work, _))) = engine_b.storage().get_item_space(item_id) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        })
        .await
        .expect("IPC SetItemSpace must replicate to paired peer");

        // 2. Capture a second Personal item, then enable Work-Safe mode on engine A:
        //    IPC History, GetPaste(None), GetPaste(Some(personal)), and CopyText must all enforce Work-Safe!
        let personal = transact(
            dir_a.path(),
            IpcRequest::CopyText {
                text: "private-home-note".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: Some(SpaceId::Personal),
            },
        )
        .await
        .unwrap();
        assert!(personal.ok);
        let personal_id = personal.data["id"].as_str().unwrap().to_string();

        engine_a.set_work_safe(true).unwrap();

        let hist = transact(
            dir_a.path(),
            IpcRequest::History {
                query: None,
                smart_lens: None,
                space: Some("personal".into()),
                pinned_only: false,
                limit: 20,
            },
        )
        .await
        .unwrap();
        assert!(hist.ok);
        let items = hist.data.as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], item_id_str);
        assert_eq!(items[0]["space"], "work");

        // GetPaste by personal UUID is blocked while Work-Safe is active
        let hidden = transact(
            dir_a.path(),
            IpcRequest::GetPaste {
                id: Some(personal_id),
            },
        )
        .await
        .unwrap();
        assert!(!hidden.ok);

        // CopyText attempting to target Personal while Work-Safe is active is clamped to Work
        let clamped = transact(
            dir_a.path(),
            IpcRequest::CopyText {
                text: "work-safe-clamped-clip".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: Some(SpaceId::Personal),
            },
        )
        .await
        .unwrap();
        assert!(clamped.ok);
        assert_eq!(clamped.data["space"], "work");
        assert_eq!(clamped.data["space_routing_reason"], "focus_lock:work");

        drop(ipc_a);
        engine_a.shutdown();
        engine_b.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ipc_remains_responsive_under_concurrent_load_and_backup_offload() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "LoadTest".into(),
            PlatformKind::Windows,
        );
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let ipc = serve_owner_ipc(engine.clone(), dir.path()).await.unwrap();

        // Seed an item so backup has real payload
        let seed = transact(
            dir.path(),
            IpcRequest::CopyText {
                text: "backup-load-seed".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: None,
            },
        )
        .await
        .unwrap();
        assert!(seed.ok);

        let backup_path = dir.path().join("concurrent.unisync-backup");
        let dir_backup = dir.path().to_path_buf();
        let export_task = tokio::spawn(async move {
            transact(
                &dir_backup,
                IpcRequest::ExportBackup {
                    path: backup_path,
                    passphrase: "concurrent-test-passphrase".into(),
                    force: false,
                },
            )
            .await
        });

        // Fire 24 concurrent IPC requests while Argon2id backup export runs in parallel
        let mut tasks = Vec::new();
        for idx in 0..24u32 {
            let d = dir.path().to_path_buf();
            tasks.push(tokio::spawn(async move {
                if idx % 2 == 0 {
                    transact(&d, IpcRequest::Status).await
                } else {
                    transact(
                        &d,
                        IpcRequest::History {
                            query: None,
                            smart_lens: None,
                            space: None,
                            pinned_only: false,
                            limit: 10,
                        },
                    )
                    .await
                }
            }));
        }

        let export_res = export_task.await.unwrap().expect("backup export ipc");
        assert!(export_res.ok, "{export_res:?}");

        for t in tasks {
            let resp = t.await.unwrap().expect("concurrent ipc");
            assert!(resp.ok, "{resp:?}");
        }

        drop(ipc);
        engine.shutdown();
    }

    #[tokio::test]
    async fn ipc_copy_text_combines_scope_url_and_schedule_with_browser_hints() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_owned(),
            "IpcRouting".into(),
            PlatformKind::Windows,
        );
        cfg.bind_addr = ([127, 0, 0, 1], 0).into();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        engine.set_spaces_enabled(true).unwrap();
        let copy = |text: &str, profile: Option<&str>, domain: Option<&str>| {
            dispatch_ipc_local(
                engine.clone(),
                IpcRequest::CopyText {
                    text: text.into(),
                    browser_profile_hint: profile.map(str::to_owned),
                    tab_domain: domain.map(str::to_owned),
                    space: None,
                },
            )
        };
        let check_work = |resp: IpcResponse, tier: &str| {
            assert!(resp.ok, "{resp:?}");
            assert_eq!(resp.data["space"], "work");
            assert_eq!(resp.data["space_routing_tier"], tier);
            let id = Uuid::parse_str(resp.data["id"].as_str().unwrap()).unwrap();
            assert_eq!(
                engine.storage().get_item_space(id).unwrap(),
                Some((SpaceId::Work, false))
            );
        };
        engine
            .set_active_space_scope(unisync_core::SpaceScope::Work)
            .unwrap();
        check_work(copy("ordinary CLI copy", None, None).await, "fallback");
        check_work(
            copy("neutral hint", Some("Default"), None).await,
            "fallback",
        );
        engine
            .set_active_space_scope(unisync_core::SpaceScope::Both)
            .unwrap();
        check_work(
            copy("https://linear.app/issue", None, None).await,
            "default_heuristic",
        );
        check_work(
            copy("https://linear.app/blank", None, Some(" ")).await,
            "default_heuristic",
        );
        let tab = copy("https://linear.app/other", None, Some("example.invalid")).await;
        assert!(tab.ok, "{tab:?}");
        assert_eq!(tab.data["space"], "personal");
        engine.update_spaces_preferences(Some(false), None).unwrap();
        let disabled = copy("https://linear.app/disabled", None, None).await;
        assert!(disabled.ok, "{disabled:?}");
        assert_eq!(disabled.data["space"], "personal");
        engine.update_spaces_preferences(Some(true), None).unwrap();

        engine
            .upsert_space_routing_rule(unisync_core::SpaceRoutingRule {
                rule_id: "all-day".into(),
                match_kind: unisync_core::SpaceRuleMatchKind::Schedule,
                pattern: "daily 00:00-24:00".into(),
                target_space: SpaceId::Work,
                priority: 1,
                enabled: true,
            })
            .unwrap();
        check_work(copy("scheduled copy", None, None).await, "rule_match");
        check_work(
            copy("scheduled browser copy", Some("Personal"), None).await,
            "rule_match",
        );
        engine.shutdown();
    }

    #[tokio::test]
    async fn ipc_work_routed_copy_text_never_leaks_to_personal_peer() {
        let dual_dir = tempfile::tempdir().unwrap();
        let personal_dir = tempfile::tempdir().unwrap();
        let work_dir = tempfile::tempdir().unwrap();

        let make_cfg = |dir: &Path, name: &str| {
            let mut cfg = EngineConfig::default_for(
                dir.to_path_buf(),
                name.to_string(),
                PlatformKind::Windows,
            );
            cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
            cfg.enable_mdns = false;
            cfg.enable_iroh = false;
            cfg
        };

        let dual = UniSyncEngine::start(make_cfg(dual_dir.path(), "DualHost"))
            .await
            .unwrap();
        let personal_only = UniSyncEngine::start(make_cfg(personal_dir.path(), "PersonalPhone"))
            .await
            .unwrap();
        let work_only = UniSyncEngine::start(make_cfg(work_dir.path(), "WorkLaptop"))
            .await
            .unwrap();

        dual.set_spaces_enabled(true).unwrap();
        personal_only.set_spaces_enabled(true).unwrap();
        work_only.set_spaces_enabled(true).unwrap();
        personal_only
            .set_device_space_role(
                personal_only.device_id(),
                unisync_core::DeviceSpaceRole::Personal,
            )
            .await
            .unwrap();
        work_only
            .set_device_space_role(work_only.device_id(), unisync_core::DeviceSpaceRole::Work)
            .await
            .unwrap();

        // Pair both PersonalOnly and WorkOnly peers to DualHost.
        for peer in [&personal_only, &work_only] {
            let offer = dual
                .start_pairing_acceptor(PairingMode::Pin6, 120)
                .unwrap();
            peer.pair_with_pin(dual.local_quic_addr(), &offer.pin6.unwrap())
                .await
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            while dual.connected_peers().await.len() < 2
                || personal_only.connected_peers().await.is_empty()
                || work_only.connected_peers().await.is_empty()
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("all peers connected");

        let ipc = serve_owner_ipc(dual.clone(), dual_dir.path())
            .await
            .unwrap();

        // Observe EVERY event on `personal_only` and `dual` while Work-routed CopyText runs!
        let mut personal_events = personal_only.subscribe_reliable();
        let mut dual_events = dual.subscribe();

        let personal_seen_ids = Arc::new(Mutex::new(Vec::<Uuid>::new()));
        let personal_seen_c = Arc::clone(&personal_seen_ids);
        let personal_watcher = tokio::spawn(async move {
            while let Some(item) = personal_events.recv().await {
                if let ReliableEngineEvent::Event(ev) = item {
                    match *ev {
                        EngineEvent::RemotePasteReceived(r)
                        | EngineEvent::RemoteHistoryUpdated(r) => {
                            personal_seen_c.lock().unwrap().push(r.id);
                        }
                        EngineEvent::ItemMutated(m) => {
                            personal_seen_c.lock().unwrap().push(m.item_id());
                        }
                        _ => {}
                    }
                }
            }
        });

        let dual_set_space_ids = Arc::new(Mutex::new(Vec::<Uuid>::new()));
        let dual_set_space_c = Arc::clone(&dual_set_space_ids);
        let dual_watcher = tokio::spawn(async move {
            while let Ok(ev) = dual_events.recv().await {
                if let EngineEvent::ItemMutated(unisync_protocol::PasteMutation::SetSpace {
                    item_id,
                    ..
                }) = ev
                {
                    dual_set_space_c.lock().unwrap().push(item_id);
                }
            }
        });

        // 1. Exercise explicit, browser-hinted and ordinary unhinted CLI routing.
        let work_reqs = [
            IpcRequest::CopyText {
                text: "https://linear.app/confidential-work".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: None,
            },
            IpcRequest::CopyText {
                text: "CONFIDENTIAL-WORK-EXPLICIT-PAYLOAD".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: Some(SpaceId::Work),
            },
            IpcRequest::CopyText {
                text: "CONFIDENTIAL-WORK-PROFILE-PAYLOAD".into(),
                browser_profile_hint: Some("Work Profile".into()),
                tab_domain: None,
                space: None,
            },
            IpcRequest::CopyText {
                text: "CONFIDENTIAL-WORK-DOMAIN-PAYLOAD".into(),
                browser_profile_hint: None,
                tab_domain: Some("linear.app".into()),
                space: None,
            },
        ];

        let mut work_ids = Vec::new();
        for req in work_reqs {
            let resp = transact(dual_dir.path(), req).await.unwrap();
            assert!(resp.ok, "{resp:?}");
            assert_eq!(resp.data["space"], "work");
            let id = Uuid::parse_str(resp.data["id"].as_str().unwrap()).unwrap();
            assert_eq!(
                dual.storage().get_item_space(id).unwrap(),
                Some((SpaceId::Work, false))
            );
            work_ids.push(id);
        }

        // 2. Follow up with a Personal control clip so we prove replication to `personal_only`
        //    is live and fully flushed past the preceding Work captures.
        let control_resp = transact(
            dual_dir.path(),
            IpcRequest::CopyText {
                text: "PERSONAL-CONTROL-MARKER".into(),
                browser_profile_hint: None,
                tab_domain: None,
                space: Some(SpaceId::Personal),
            },
        )
        .await
        .unwrap();
        assert!(control_resp.ok);
        let control_id = Uuid::parse_str(control_resp.data["id"].as_str().unwrap()).unwrap();

        // Wait for WorkOnly peer to receive all Work clips AND PersonalOnly peer to receive control.
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let work_ok = work_ids
                    .iter()
                    .all(|id| work_only.storage().get_item(*id).ok().flatten().is_some());
                let personal_ok = personal_only
                    .storage()
                    .get_item(control_id)
                    .ok()
                    .flatten()
                    .is_some();
                if work_ok && personal_ok {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("work clips must reach work_only and control clip must reach personal_only");

        // Give event watcher a brief tick to settle any in-flight frames.
        tokio::time::sleep(Duration::from_millis(150)).await;

        // Assert ZERO Work clips ever leaked to PersonalOnly (neither DB nor live events)!
        let leaked_events = personal_seen_ids.lock().unwrap().clone();
        for id in &work_ids {
            assert!(
                !leaked_events.contains(id),
                "Work-routed CopyText {id} transiently leaked into Personal peer events!"
            );
            assert!(
                personal_only.storage().get_item(*id).unwrap().is_none(),
                "Work-routed CopyText {id} must NEVER be persisted on PersonalOnly peer!"
            );
            assert_eq!(
                work_only.storage().get_item_space(*id).unwrap(),
                Some((SpaceId::Work, false))
            );
        }
        // WorkOnly peer must NOT receive the Personal control clip either.
        assert!(work_only.storage().get_item(control_id).unwrap().is_none());
        // DualHost must NEVER have published as Personal and then mutated via SetSpace!
        let set_space_mutations = dual_set_space_ids.lock().unwrap().clone();
        for id in &work_ids {
            assert!(
                !set_space_mutations.contains(id),
                "Work-routed CopyText {id} must be stored atomically in Work Space without post-hoc SetSpace"
            );
        }

        personal_watcher.abort();
        dual_watcher.abort();
        drop(ipc);
        dual.shutdown();
        personal_only.shutdown();
        work_only.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn daemon_event_monitor_recovers_all_urgent_arrivals_under_broadcast_ring_flood() {
        let rx_dir = tempfile::tempdir().unwrap();
        let tx_dir = tempfile::tempdir().unwrap();

        let mut rx_cfg = EngineConfig::default_for(
            rx_dir.path().to_path_buf(),
            "DaemonRx".into(),
            PlatformKind::Windows,
        );
        rx_cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        rx_cfg.enable_mdns = false;
        rx_cfg.enable_iroh = false;
        rx_cfg.auto_accept_file_transfers = false;

        let mut tx_cfg = EngineConfig::default_for(
            tx_dir.path().to_path_buf(),
            "DaemonTx".into(),
            PlatformKind::Linux,
        );
        tx_cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        tx_cfg.enable_mdns = false;
        tx_cfg.enable_iroh = false;

        let receiver = UniSyncEngine::start(rx_cfg).await.unwrap();
        let sender = UniSyncEngine::start(tx_cfg).await.unwrap();

        // Pair Personal Circle
        let offer = receiver
            .start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap();
        sender
            .pair_with_pin(receiver.local_quic_addr(), &offer.pin6.unwrap())
            .await
            .unwrap();
        // The transport connects before the paired Team identity is synchronized.
        tokio::time::timeout(Duration::from_secs(10), async {
            while receiver.connected_peers().await.is_empty()
                || sender.connected_peers().await.is_empty()
                || receiver.user_identity().user_id != sender.user_identity().user_id
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("peers connected with a shared Team identity");

        // Pair Team Circle with manual consent so TeamOfferArrived fires
        let team = receiver
            .create_team_circle(unisync_core::CreateTeamCircleParams {
                name: "DaemonFloodOps".into(),
                ..Default::default()
            })
            .unwrap();
        let team_id = team.team_circle_id;
        receiver
            .set_team_auto_accept_policy(team_id, unisync_protocol::TeamAutoAcceptPolicy::AskEveryTime)
            .unwrap();
        sender
            .join_team_circle_room_code(
                team_id,
                receiver.local_quic_addr(),
                &team.room_code.unwrap(),
            )
            .await
            .unwrap();

        let direct_file = tx_dir.path().join("daemon_urgent_offer.txt");
        std::fs::write(&direct_file, b"urgent-daemon-offer").unwrap();
        let team_clip = sender
            .capture_local_text(
                "daemon-team-offer-clip".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();

        // Subscribe BEFORE urgent arrivals and intentional broadcast flood, then attach the
        // production DaemonEventMonitor to prove it recovers 100% of urgent arrivals even after
        // the 8,192-slot broadcast ring has overflowed (`NonUrgentLagged`).
        let stream = receiver.subscribe_reliable();

        let otp = sender
            .capture_otp(OtpCaptureInput {
                raw_text: "Your DaemonBank security code is 731942".into(),
                title: None,
                sender: Some("DaemonBank".into()),
                app_id: None,
                app_name: Some("Messages".into()),
                channel: unisync_protocol::OtpChannel::Sms,
                received_at_ms: now_unix_ms(),
            })
            .await
            .unwrap()
            .unwrap();
        let clip = sender
            .capture_local_text(
                "daemon-urgent-clip-after-flood".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let file_offer = sender
            .send_files_to_peer(
                receiver.device_id(),
                vec![direct_file],
                Some("daemon-flood-offer".into()),
            )
            .await
            .unwrap();
        let team_batch = sender
            .dispatch_team_batch(unisync_core::TeamDispatchPlan {
                team_circle_id: team_id,
                ttl_secs: 300,
                routes: vec![unisync_core::TeamDispatchRoute {
                    recipient_user_id: receiver.user_identity().user_id,
                    recipient_device_ids: vec![receiver.device_id()],
                    item_ids: vec![team_clip.id],
                    note: Some("daemon-flood-team".into()),
                    overridden_secret_item_ids: Vec::new(),
                }],
            })
            .await
            .unwrap();
        let team_dispatch = team_batch.device_receipts[0].dispatch_id;

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let has_otp = receiver.storage().get_item(otp.id).unwrap().is_some();
                let has_clip = receiver.storage().get_item(clip.id).unwrap().is_some();
                let has_file = receiver.get_transfer(file_offer.transfer_id).is_some();
                let has_team = receiver
                    .list_pending_team_offers()
                    .iter()
                    .any(|o| o.dispatch_id == team_dispatch);
                if has_otp && has_clip && has_file && has_team {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("all 4 urgent items landed on receiver");

        // Flood 9,000 non-urgent `SpacesChanged` events to guarantee broadcast ring overflow
        let rx_flood = Arc::clone(&receiver);
        tokio::task::spawn_blocking(move || {
            for i in 0..9_000usize {
                rx_flood
                    .update_spaces_preferences(Some(i % 2 == 0), None)
                    .unwrap();
            }
        })
        .await
        .unwrap();

        // Start the actual production DaemonEventMonitor on the flooded ReliableEventStream.
        let monitor = DaemonEventMonitor::from_stream(Arc::clone(&receiver), stream);

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let st = monitor.stats();
                if st.otps_received >= 1
                    && st.remote_pastes_received >= 1
                    && st.direct_offers_received >= 1
                    && st.team_offers_received >= 1
                    && st.non_urgent_lag_recoveries >= 1
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("production DaemonEventMonitor must receive all urgent arrivals and reconcile on lag");

        let st = monitor.stats();
        assert_eq!(st.otps_received, 1, "OTP delivered exactly once: {st:?}");
        assert!(
            st.remote_pastes_received >= 1,
            "RemotePasteReceived delivered reliably: {st:?}"
        );
        assert_eq!(
            st.direct_offers_received, 1,
            "Direct file offer delivered exactly once: {st:?}"
        );
        assert_eq!(
            st.team_offers_received, 1,
            "Team offer delivered exactly once: {st:?}"
        );
        assert!(
            st.non_urgent_lag_recoveries >= 1 && st.non_urgent_skipped > 0,
            "NonUrgentLagged recovery must fire after 9,000-event flood: {st:?}"
        );
        assert_eq!(st.last_reconciled_connected_peers, 1);
        assert_eq!(st.last_reconciled_active_otps, 1);
        assert_eq!(st.last_reconciled_pending_team_offers, 1);

        drop(monitor);
        sender.shutdown();
        receiver.shutdown();
    }

    #[test]
    fn send_refuses_an_ambiguous_device_name() {
        let peers = vec![
            (DeviceId([0xab; 16]), "Work-PC".to_string()),
            (DeviceId([0xcd; 16]), "PC".to_string()),
            (DeviceId([0xef; 16]), "Work Phone".to_string()),
        ];
        // An exact name wins over a longer name that contains it.
        assert_eq!(resolve_peer(&peers, "pc").unwrap(), peers[1].0);
        assert_eq!(resolve_peer(&peers, "work-pc").unwrap(), peers[0].0);
        assert_eq!(resolve_peer(&peers, "phone").unwrap(), peers[2].0);
        assert_eq!(resolve_peer(&peers, "efef").unwrap(), peers[2].0);
        let ambiguous = resolve_peer(&peers, "work").unwrap_err();
        assert!(ambiguous.contains("Work-PC") && ambiguous.contains("Work Phone"));
        assert!(resolve_peer(&peers, " ").is_err());
        assert!(resolve_peer(&peers, "tablet").is_err());
        let twins = vec![
            (DeviceId([1; 16]), "Laptop".to_string()),
            (DeviceId([2; 16]), "laptop".to_string()),
        ];
        assert!(resolve_peer(&twins, "laptop").is_err());
    }

    #[test]
    fn saving_never_replaces_a_file_unless_forced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.bin");
        write_new_file(&path, b"first", false).unwrap();
        assert!(write_new_file(&path, b"second", false)
            .unwrap_err()
            .contains("--force"));
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        write_new_file(&path, b"second", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert!(is_occupied(dir.path()));
    }
}
