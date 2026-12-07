//! Shared circle-presence assembly and data-directory ownership.
//!
//! Desktop, the CLI daemon, and the mobile FFI bridge all ask the engine for a
//! live `connected_peers` / `discovered_peers` / `peer_diagnostics` snapshot.
//! This crate turns those snapshots into one presence record so a lagged event
//! stream cannot leave a peer looking online, and so an unpaired circle stays
//! empty instead of accumulating discovered devices that have since left.
//!
//! The data-directory guard is the one lock both the desktop app and
//! `unisync daemon` take before opening `unisync.db`. It does not rewrite or
//! delete an existing v0.2.0 database.

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;

/// A circle member as reported by the engine, without a connection judgement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberView {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub iroh_node_id: Option<String>,
    /// Dialable `ip:port` strings already filtered to parseable addresses.
    pub endpoints: Vec<String>,
}

/// One row from the engine's current discovery snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredView {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    /// Address or iroh node id a pairing form can paste.
    pub addr: Option<String>,
    pub iroh_node_id: Option<String>,
    pub has_direct_endpoint: bool,
}

/// `UniSyncEngine::peer_diagnostics` fields, copied so this crate does not
/// depend on the engine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiagnosticsView {
    pub last_seen_ms: Option<u64>,
    pub last_connected_ms: Option<u64>,
    pub last_error: Option<String>,
    pub next_retry_ms: Option<u64>,
}

/// Paired device plus live presence and both lookup paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PeerPresence {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub is_self: bool,
    pub connected: bool,
    pub transport_tier: Option<String>,
    pub seen_on_lan: bool,
    pub iroh_node_id: Option<String>,
    pub endpoints: Vec<String>,
    pub last_seen_ms: Option<u64>,
    pub last_connected_ms: Option<u64>,
    pub last_error: Option<String>,
    pub next_retry_ms: Option<u64>,
    pub direct_lookup_ready: bool,
    pub direct_close_reason: Option<String>,
    pub iroh_lookup_ready: bool,
    pub iroh_close_reason: Option<String>,
}

/// Unpaired device currently in the discovery snapshot. Paired devices are
/// omitted; they surface as `seen_on_lan` on [`PeerPresence`] instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NearbyDevice {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub addr: String,
    pub iroh_node_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceSnapshot {
    pub peers: Vec<PeerPresence>,
    pub nearby_unpaired: Vec<NearbyDevice>,
}

/// Formats `ip` and `port` when `ip` parses. Link-local and garbage strings
/// are dropped so the UI never offers an address the engine cannot dial.
pub fn format_socket(ip: &str, port: u16) -> Option<String> {
    let ip: IpAddr = ip.parse().ok()?;
    Some(SocketAddr::new(ip, port).to_string())
}

/// Builds circle rows from the engine's current snapshots.
///
/// `members` is the signed circle only. Discovery never adds a circle row.
/// A discovered device that is not a member is an unpaired nearby row, and
/// only while it is still in `discovered`.
pub fn assemble_presence(
    self_id: &str,
    members: &[MemberView],
    connected: &[(String, String)],
    discovered: &[DiscoveredView],
    diagnostics: &HashMap<String, DiagnosticsView>,
) -> PresenceSnapshot {
    let connected_map: HashMap<&str, &str> = connected
        .iter()
        .map(|(id, tier)| (id.as_str(), tier.as_str()))
        .collect();
    let discovered_map: HashMap<&str, &DiscoveredView> = discovered
        .iter()
        .map(|peer| (peer.device_id.as_str(), peer))
        .collect();
    let member_ids: HashSet<&str> = members
        .iter()
        .map(|member| member.device_id.as_str())
        .collect();

    let peers = members
        .iter()
        .map(|member| {
            let is_self = member.device_id == self_id;
            let transport_tier = if is_self {
                None
            } else {
                connected_map
                    .get(member.device_id.as_str())
                    .map(|tier| (*tier).to_string())
            };
            let connected_now = is_self || transport_tier.is_some();
            let seen = discovered_map.get(member.device_id.as_str()).copied();
            let seen_on_lan = !is_self && !connected_now && seen.is_some();
            let direct_lookup_ready = !is_self
                && (!member.endpoints.is_empty()
                    || seen.is_some_and(|peer| peer.has_direct_endpoint));
            let iroh_node_id = nonempty(member.iroh_node_id.clone())
                .or_else(|| seen.and_then(|peer| nonempty(peer.iroh_node_id.clone())));
            let iroh_lookup_ready = !is_self && iroh_node_id.is_some();
            let diag = diagnostics
                .get(&member.device_id)
                .cloned()
                .unwrap_or_default();
            let (direct_close_reason, iroh_close_reason) = if is_self {
                (None, None)
            } else {
                lookup_close_reasons(
                    diag.last_error.as_deref(),
                    direct_lookup_ready,
                    iroh_lookup_ready,
                    transport_tier.as_deref(),
                )
            };
            PeerPresence {
                device_id: member.device_id.clone(),
                device_name: member.device_name.clone(),
                platform: member.platform.clone(),
                is_self,
                connected: connected_now,
                transport_tier,
                seen_on_lan,
                iroh_node_id,
                endpoints: member.endpoints.clone(),
                last_seen_ms: if is_self { None } else { diag.last_seen_ms },
                last_connected_ms: if is_self {
                    None
                } else {
                    diag.last_connected_ms
                },
                last_error: if is_self {
                    None
                } else {
                    diag.last_error.clone()
                },
                next_retry_ms: if is_self { None } else { diag.next_retry_ms },
                direct_lookup_ready,
                direct_close_reason,
                iroh_lookup_ready,
                iroh_close_reason,
            }
        })
        .collect();

    PresenceSnapshot {
        peers,
        nearby_unpaired: unpaired_nearby(self_id, &member_ids, discovered),
    }
}

/// Discovery rows that are not this device and not already in the circle.
pub fn unpaired_nearby(
    self_id: &str,
    member_ids: &HashSet<&str>,
    discovered: &[DiscoveredView],
) -> Vec<NearbyDevice> {
    discovered
        .iter()
        .filter(|peer| peer.device_id != self_id && !member_ids.contains(peer.device_id.as_str()))
        .filter_map(|peer| {
            let addr = peer
                .addr
                .clone()
                .filter(|value| !value.is_empty())
                .or_else(|| nonempty(peer.iroh_node_id.clone()))?;
            Some(NearbyDevice {
                device_id: peer.device_id.clone(),
                device_name: peer.device_name.clone(),
                platform: peer.platform.clone(),
                addr,
                iroh_node_id: nonempty(peer.iroh_node_id.clone()),
            })
        })
        .collect()
}

/// Splits `peer_diagnostics.last_error` into direct and iroh close reasons.
///
/// Labeled fragments (`direct: …`, `iroh: …`, also `=` and `;` / `|` separators)
/// stay on their path. An unlabeled error is applied to each lookup that is
/// ready and is not the path currently carrying the connection. When nothing
/// is ready and the peer is offline, both paths show it so the failure is
/// visible either way.
pub fn lookup_close_reasons(
    last_error: Option<&str>,
    direct_ready: bool,
    iroh_ready: bool,
    connected_tier: Option<&str>,
) -> (Option<String>, Option<String>) {
    let Some(raw) = last_error.map(str::trim).filter(|text| !text.is_empty()) else {
        return (None, None);
    };
    let (labeled_direct, labeled_iroh) = parse_labeled(raw);
    if labeled_direct.is_some() || labeled_iroh.is_some() {
        return (labeled_direct, labeled_iroh);
    }

    let direct_live = connected_tier.is_some_and(is_direct_tier);
    let iroh_live = connected_tier.is_some_and(is_iroh_tier);
    let direct = (direct_ready && !direct_live).then(|| raw.to_string());
    let iroh = (iroh_ready && !iroh_live).then(|| raw.to_string());
    if direct.is_none() && iroh.is_none() && connected_tier.is_none() {
        return (Some(raw.to_string()), Some(raw.to_string()));
    }
    (direct, iroh)
}

fn is_direct_tier(tier: &str) -> bool {
    tier.eq_ignore_ascii_case("Lan") || tier.eq_ignore_ascii_case("MeshVpn")
}

fn is_iroh_tier(tier: &str) -> bool {
    let lower = tier.to_ascii_lowercase();
    lower.contains("iroh") || lower == "p2p"
}

fn parse_labeled(raw: &str) -> (Option<String>, Option<String>) {
    let mut direct = Vec::new();
    let mut iroh = Vec::new();
    let mut any_label = false;
    for part in raw.split(|ch: char| ch == ';' || ch == '\n' || ch == '|') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(rest) = strip_label(part, "direct") {
            any_label = true;
            if !rest.is_empty() {
                direct.push(rest.to_string());
            }
        } else if let Some(rest) = strip_label(part, "iroh") {
            any_label = true;
            if !rest.is_empty() {
                iroh.push(rest.to_string());
            }
        }
    }
    if !any_label {
        return (None, None);
    }
    (
        (!direct.is_empty()).then(|| direct.join("; ")),
        (!iroh.is_empty()).then(|| iroh.join("; ")),
    )
}

fn strip_label<'a>(part: &'a str, label: &str) -> Option<&'a str> {
    let rest = part.get(label.len()..)?;
    if !part[..label.len()].eq_ignore_ascii_case(label) {
        return None;
    }
    let rest = rest.trim_start();
    rest.strip_prefix(':')
        .or_else(|| rest.strip_prefix('='))
        .map(str::trim)
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty())
}

/// Held for the life of the desktop process or the headless daemon.
/// Dropping it releases the advisory lock. The existing database is left in place.
#[derive(Debug)]
pub struct DataDirGuard {
    file: Mutex<File>,
    _path: PathBuf,
}

#[derive(Debug)]
pub enum AcquireError {
    Busy { role: String, pid: Option<u32> },
    Io(io::Error),
}

impl std::fmt::Display for AcquireError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy { role, pid } => match pid {
                Some(pid) => write!(formatter, "data directory owned by {role} (pid {pid})"),
                None => write!(formatter, "data directory owned by {role}"),
            },
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for AcquireError {}

impl From<io::Error> for AcquireError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveOwner {
    pub role: String,
    pub pid: u32,
}

const LOCK_FILE: &str = "instance.lock";

/// Takes the exclusive owner lock for `data_dir`.
///
/// Creates the directory when needed and writes `instance.lock`. It does not
/// open, migrate, or delete `unisync.db`.
pub fn try_acquire_data_dir(data_dir: &Path, role: &str) -> Result<DataDirGuard, AcquireError> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(LOCK_FILE);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            let (busy_role, pid) = read_role_pid(&mut file);
            return Err(AcquireError::Busy {
                role: busy_role,
                pid,
            });
        }
        Err(std::fs::TryLockError::Error(error)) => return Err(AcquireError::Io(error)),
    }
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    writeln!(file, "role={role}")?;
    writeln!(file, "pid={}", std::process::id())?;
    file.sync_all()?;
    Ok(DataDirGuard {
        file: Mutex::new(file),
        _path: path,
    })
}

impl Drop for DataDirGuard {
    fn drop(&mut self) {
        if let Ok(file) = self.file.get_mut() {
            let _ = file.unlock();
        }
    }
}

/// Reads `instance.lock` and returns the owner when that pid is still alive.
/// A stale file left by a process that already exited is ignored.
pub fn read_live_owner(data_dir: &Path) -> Option<LiveOwner> {
    let text = std::fs::read_to_string(data_dir.join(LOCK_FILE)).ok()?;
    let (role, pid) = parse_owner(&text)?;
    let pid = pid?;
    if pid_alive(pid) {
        Some(LiveOwner { role, pid })
    } else {
        None
    }
}

fn read_role_pid(file: &mut File) -> (String, Option<u32>) {
    let mut buf = String::new();
    let _ = file.seek(SeekFrom::Start(0));
    let _ = file.read_to_string(&mut buf);
    parse_owner(&buf).unwrap_or_else(|| ("another process".into(), None))
}

fn parse_owner(text: &str) -> Option<(String, Option<u32>)> {
    let mut role = None;
    let mut pid = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("role=") {
            let value = value.trim();
            if !value.is_empty() {
                role = Some(value.to_string());
            }
        } else if let Some(value) = line.strip_prefix("pid=") {
            pid = value.trim().parse().ok();
        }
    }
    Some((role?, pid))
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .map(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .any(|token| token == pid.to_string())
            })
            .unwrap_or(false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, endpoints: &[&str], iroh: Option<&str>) -> MemberView {
        MemberView {
            device_id: id.into(),
            device_name: format!("device-{id}"),
            platform: "macOS".into(),
            iroh_node_id: iroh.map(str::to_string),
            endpoints: endpoints.iter().map(|value| (*value).to_string()).collect(),
        }
    }

    fn discovered(
        id: &str,
        addr: Option<&str>,
        direct: bool,
        iroh: Option<&str>,
    ) -> DiscoveredView {
        DiscoveredView {
            device_id: id.into(),
            device_name: format!("seen-{id}"),
            platform: "Windows".into(),
            addr: addr.map(str::to_string),
            iroh_node_id: iroh.map(str::to_string),
            has_direct_endpoint: direct,
        }
    }

    fn diag(error: &str) -> DiagnosticsView {
        DiagnosticsView {
            last_seen_ms: Some(10),
            last_connected_ms: Some(5),
            last_error: Some(error.into()),
            next_retry_ms: Some(20),
        }
    }

    #[test]
    fn paired_device_seen_on_lan_stays_out_of_nearby() {
        let members = vec![member("self", &[], None), member("peer", &[], None)];
        let discovered = vec![discovered("peer", Some("192.168.1.8:14129"), true, None)];
        let snap = assemble_presence("self", &members, &[], &discovered, &HashMap::new());
        let peer = snap
            .peers
            .iter()
            .find(|peer| peer.device_id == "peer")
            .unwrap();
        assert!(!peer.connected);
        assert!(peer.seen_on_lan);
        assert!(peer.direct_lookup_ready);
        assert!(snap.nearby_unpaired.is_empty());
        assert!(snap
            .peers
            .iter()
            .any(|peer| peer.is_self && peer.connected && !peer.seen_on_lan));
    }

    #[test]
    fn unpaired_snapshot_is_nearby_and_circle_stays_honest() {
        let members = vec![member("self", &[], None)];
        let discovered = vec![
            discovered("other", Some("10.0.0.4:14129"), true, Some("node")),
            discovered("self", Some("10.0.0.2:14129"), true, None),
        ];
        let snap = assemble_presence("self", &members, &[], &discovered, &HashMap::new());
        assert_eq!(snap.peers.len(), 1);
        assert!(snap.peers[0].is_self);
        assert_eq!(snap.nearby_unpaired.len(), 1);
        assert_eq!(snap.nearby_unpaired[0].device_id, "other");
        assert_eq!(snap.nearby_unpaired[0].addr, "10.0.0.4:14129");
    }

    #[test]
    fn empty_discovery_is_an_empty_unpaired_list() {
        let members = vec![member("self", &[], None)];
        let snap = assemble_presence("self", &members, &[], &[], &HashMap::new());
        assert!(snap.nearby_unpaired.is_empty());
        assert_eq!(snap.peers.len(), 1);
    }

    #[test]
    fn connected_peer_is_not_marked_seen_on_lan() {
        let members = vec![
            member("self", &[], None),
            member("peer", &["192.168.1.9:14129"], Some("node")),
        ];
        let discovered = vec![discovered(
            "peer",
            Some("192.168.1.9:14129"),
            true,
            Some("node"),
        )];
        let snap = assemble_presence(
            "self",
            &members,
            &[("peer".into(), "Lan".into())],
            &discovered,
            &HashMap::new(),
        );
        let peer = snap
            .peers
            .iter()
            .find(|peer| peer.device_id == "peer")
            .unwrap();
        assert!(peer.connected);
        assert_eq!(peer.transport_tier.as_deref(), Some("Lan"));
        assert!(!peer.seen_on_lan);
        assert!(peer.direct_lookup_ready);
        assert!(peer.iroh_lookup_ready);
    }

    #[test]
    fn labeled_close_reasons_stay_on_their_lookup() {
        let (direct, iroh) = lookup_close_reasons(
            Some("direct: connection reset | iroh: node lookup failed"),
            true,
            true,
            None,
        );
        assert_eq!(direct.as_deref(), Some("connection reset"));
        assert_eq!(iroh.as_deref(), Some("node lookup failed"));
    }

    #[test]
    fn unlabeled_error_follows_the_lookup_that_is_not_live() {
        let (direct, iroh) = lookup_close_reasons(Some("timed out"), true, true, Some("Lan"));
        assert_eq!(direct, None);
        assert_eq!(iroh.as_deref(), Some("timed out"));

        let (direct, iroh) = lookup_close_reasons(Some("timed out"), true, true, None);
        assert_eq!(direct.as_deref(), Some("timed out"));
        assert_eq!(iroh.as_deref(), Some("timed out"));
    }

    #[test]
    fn diagnostics_attach_to_the_paired_peer() {
        let members = vec![member("self", &[], None), member("peer", &[], Some("node"))];
        let mut diagnostics = HashMap::new();
        diagnostics.insert("peer".into(), diag("direct: reset; iroh: relay refused"));
        let snap = assemble_presence("self", &members, &[], &[], &diagnostics);
        let peer = snap
            .peers
            .iter()
            .find(|peer| peer.device_id == "peer")
            .unwrap();
        assert_eq!(peer.last_seen_ms, Some(10));
        assert_eq!(peer.next_retry_ms, Some(20));
        assert_eq!(peer.direct_close_reason.as_deref(), Some("reset"));
        assert_eq!(peer.iroh_close_reason.as_deref(), Some("relay refused"));
        assert!(peer.iroh_lookup_ready);
        assert!(!peer.direct_lookup_ready);
        assert!(snap.peers[0].last_error.is_none());
    }

    #[test]
    fn data_dir_lock_is_exclusive_and_leaves_existing_db() {
        let dir = std::env::temp_dir().join(format!(
            "unisync-presence-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("unisync.db");
        std::fs::write(&db, b"v0.2.0-keep").unwrap();

        let first = try_acquire_data_dir(&dir, "desktop").unwrap();
        let busy = try_acquire_data_dir(&dir, "daemon").unwrap_err();
        match busy {
            AcquireError::Busy { role, pid } => {
                assert_eq!(role, "desktop");
                assert_eq!(pid, Some(std::process::id()));
            }
            other => panic!("expected busy, got {other}"),
        }
        let owner = read_live_owner(&dir).unwrap();
        assert_eq!(owner.role, "desktop");
        assert_eq!(owner.pid, std::process::id());
        drop(first);

        let second = try_acquire_data_dir(&dir, "daemon").unwrap();
        assert_eq!(std::fs::read(&db).unwrap(), b"v0.2.0-keep");
        drop(second);
        assert_eq!(std::fs::read(&db).unwrap(), b"v0.2.0-keep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_socket_rejects_garbage() {
        assert_eq!(
            format_socket("192.168.1.2", 14129).as_deref(),
            Some("192.168.1.2:14129")
        );
        assert_eq!(format_socket("not-an-ip", 1), None);
    }
}
