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
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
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
    pub supports_nearby_pairing: bool,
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
    pub supports_nearby_pairing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceSnapshot {
    pub peers: Vec<PeerPresence>,
    pub nearby_unpaired: Vec<NearbyDevice>,
}

/// Formats `ip` and `port` when `ip` parses and is dialable. Link-local, unspecified,
/// multicast, port-0, and garbage strings are dropped so the UI never offers an address
/// the engine cannot dial.
pub fn format_socket(ip: &str, port: u16) -> Option<String> {
    if port == 0 {
        return None;
    }
    let ip: IpAddr = ip.trim().parse().ok()?;
    if ip.is_unspecified() || ip.is_multicast() {
        return None;
    }
    match ip {
        IpAddr::V4(v4) if v4.is_link_local() => return None,
        IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80 => return None,
        _ => {}
    }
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
    let mut discovered_map: HashMap<&str, DiscoveredView> = HashMap::new();
    for peer in discovered {
        discovered_map
            .entry(peer.device_id.as_str())
            .and_modify(|existing| merge_discovered_view(existing, peer))
            .or_insert_with(|| peer.clone());
    }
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
            let seen = discovered_map.get(member.device_id.as_str());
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
            let device_name = valid_nonempty_name(&member.device_name)
                .or_else(|| seen.and_then(|peer| valid_nonempty_name(&peer.device_name)))
                .unwrap_or_else(|| member.device_name.clone());
            PeerPresence {
                device_id: member.device_id.clone(),
                device_name,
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

/// Discovery rows that are not this device and not already in the circle (deduplicated by device_id).
pub fn unpaired_nearby(
    self_id: &str,
    member_ids: &HashSet<&str>,
    discovered: &[DiscoveredView],
) -> Vec<NearbyDevice> {
    let mut order: Vec<&str> = Vec::new();
    let mut merged: HashMap<&str, DiscoveredView> = HashMap::new();
    for peer in discovered {
        if peer.device_id == self_id || member_ids.contains(peer.device_id.as_str()) {
            continue;
        }
        merged
            .entry(peer.device_id.as_str())
            .and_modify(|existing| merge_discovered_view(existing, peer))
            .or_insert_with(|| {
                order.push(peer.device_id.as_str());
                peer.clone()
            });
    }
    order
        .into_iter()
        .filter_map(|id| merged.remove(id))
        .filter_map(|peer| {
            let addr = peer
                .addr
                .clone()
                .filter(|value| !value.is_empty())
                .or_else(|| nonempty(peer.iroh_node_id.clone()))?;
            Some(NearbyDevice {
                device_id: peer.device_id,
                device_name: peer.device_name,
                platform: peer.platform,
                addr,
                iroh_node_id: nonempty(peer.iroh_node_id),
                supports_nearby_pairing: peer.supports_nearby_pairing,
            })
        })
        .collect()
}

fn merge_discovered_view(existing: &mut DiscoveredView, incoming: &DiscoveredView) {
    if existing.addr.as_deref().is_none_or(str::is_empty) {
        if let Some(addr) = incoming.addr.as_ref().filter(|s| !s.is_empty()) {
            existing.addr = Some(addr.clone());
        }
    }
    if existing.iroh_node_id.as_deref().is_none_or(str::is_empty) {
        if let Some(iroh) = incoming.iroh_node_id.as_ref().filter(|s| !s.is_empty()) {
            existing.iroh_node_id = Some(iroh.clone());
        }
    }
    existing.has_direct_endpoint |= incoming.has_direct_endpoint;
    existing.supports_nearby_pairing |= incoming.supports_nearby_pairing;
    if let Some(updated_name) = valid_nonempty_name(&incoming.device_name) {
        existing.device_name = updated_name;
    }
}

fn valid_nonempty_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_string())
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
    for part in raw.split([';', '\n', '|']) {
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
    owner_path: PathBuf,
    role: String,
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
const OWNER_FILE: &str = "instance.owner";

/// Takes the exclusive owner lock for `data_dir`.
///
/// The lock itself is `instance.lock`. Role and pid are written to
/// `instance.owner`, which stays readable while the lock is held. Windows
/// `LockFileEx` rejects reads of the locked file, so the metadata cannot live
/// there. This does not open, migrate, or delete `unisync.db`.
pub fn try_acquire_data_dir(data_dir: &Path, role: &str) -> Result<DataDirGuard, AcquireError> {
    std::fs::create_dir_all(data_dir)?;
    let lock_path = data_dir.join(LOCK_FILE);
    let owner_path = data_dir.join(OWNER_FILE);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            let (busy_role, pid) = read_owner_metadata(&owner_path);
            return Err(AcquireError::Busy {
                role: busy_role,
                pid,
            });
        }
        Err(std::fs::TryLockError::Error(error)) => return Err(AcquireError::Io(error)),
    }
    if let Err(error) = write_owner_file(&owner_path, role) {
        let _ = file.unlock();
        return Err(error.into());
    }
    Ok(DataDirGuard {
        file: Mutex::new(file),
        owner_path,
        role: role.to_string(),
    })
}

impl Drop for DataDirGuard {
    fn drop(&mut self) {
        // Remove owner metadata BEFORE releasing the exclusive lock so a subsequent
        // acquirer cannot race with our cleanup.
        if owner_file_matches(&self.owner_path, &self.role) {
            let _ = std::fs::remove_file(&self.owner_path);
        }
        if let Ok(file) = self.file.get_mut() {
            let _ = file.unlock();
        }
    }
}

/// Returns the process that currently holds `instance.lock`.
///
/// A leftover `instance.owner` whose pid is still alive is ignored once the
/// lock itself is free. That is what distinguishes a crashed owner from the
/// live one.
pub fn read_live_owner(data_dir: &Path) -> Option<LiveOwner> {
    if !lock_is_held(&data_dir.join(LOCK_FILE)) {
        return None;
    }
    let (role, pid) = read_owner_metadata(&data_dir.join(OWNER_FILE));
    let pid = pid?;
    Some(LiveOwner { role, pid })
}

fn lock_is_held(lock_path: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).write(true).open(lock_path) else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(_)) => false,
    }
}

fn read_owner_metadata(path: &Path) -> (String, Option<u32>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return ("another process".into(), None);
    };
    parse_owner(&text).unwrap_or_else(|| ("another process".into(), None))
}

fn write_owner_file(path: &Path, role: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        writeln!(file, "role={role}")?;
        writeln!(file, "pid={}", std::process::id())?;
        file.sync_all()?;
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path).map_err(|_| error)
        }
    }
}

fn owner_file_matches(path: &Path, role: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    matches!(
        parse_owner(&text),
        Some((found, Some(pid))) if found == role && pid == std::process::id()
    )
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
            supports_nearby_pairing: false,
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
        let still_busy = try_acquire_data_dir(&dir, "daemon").unwrap_err();
        assert!(matches!(
            still_busy,
            AcquireError::Busy { role, .. } if role == "desktop"
        ));
        drop(first);

        let second = try_acquire_data_dir(&dir, "daemon").unwrap();
        assert_eq!(std::fs::read(&db).unwrap(), b"v0.2.0-keep");
        drop(second);
        assert_eq!(std::fs::read(&db).unwrap(), b"v0.2.0-keep");
        std::fs::write(
            dir.join("instance.owner"),
            format!("role=desktop\npid={}\n", std::process::id()),
        )
        .unwrap();
        assert!(read_live_owner(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_socket_rejects_garbage_link_local_unspecified_and_port_zero() {
        assert_eq!(
            format_socket("192.168.1.2", 14129).as_deref(),
            Some("192.168.1.2:14129")
        );
        assert_eq!(
            format_socket("2001:db8::1", 14129).as_deref(),
            Some("[2001:db8::1]:14129")
        );
        assert_eq!(format_socket("not-an-ip", 1), None);
        assert_eq!(format_socket("192.168.1.2", 0), None);
        assert_eq!(format_socket("0.0.0.0", 14129), None);
        assert_eq!(format_socket("::", 14129), None);
        assert_eq!(format_socket("169.254.10.20", 14129), None);
        assert_eq!(format_socket("fe80::1", 14129), None);
        assert_eq!(format_socket("224.0.0.251", 14129), None);
    }

    #[test]
    fn duplicate_discovered_views_merge_without_duplicate_nearby_rows() {
        let members = vec![member("self", &[], None), member("paired", &[], None)];
        let discovered = vec![
            discovered("nearby", Some("192.168.1.20:14129"), true, None),
            discovered("nearby", None, false, Some("node-nearby")),
            discovered("paired", Some("192.168.1.21:14129"), true, None),
            discovered("paired", None, false, Some("node-paired")),
        ];
        let snap = assemble_presence("self", &members, &[], &discovered, &HashMap::new());
        assert_eq!(snap.nearby_unpaired.len(), 1);
        assert_eq!(snap.nearby_unpaired[0].addr, "192.168.1.20:14129");
        assert_eq!(
            snap.nearby_unpaired[0].iroh_node_id.as_deref(),
            Some("node-nearby")
        );
        let paired = snap.peers.iter().find(|p| p.device_id == "paired").unwrap();
        assert!(paired.direct_lookup_ready);
        assert!(paired.iroh_lookup_ready);
        assert_eq!(paired.iroh_node_id.as_deref(), Some("node-paired"));
    }

    #[test]
    fn newer_non_empty_discovered_name_updates_existing_nearby_device() {
        let members = vec![member("self", &[], None)];
        let mut initial = discovered("samsung", Some("192.168.1.30:14129"), true, None);
        initial.device_name = "samsung SM-S928B".into();
        let mut renamed = discovered("samsung", Some("192.168.1.30:14129"), true, Some("node-s24"));
        renamed.device_name = "Prabesh24Ultra".into();
        let mut blank = discovered("samsung", None, false, None);
        blank.device_name = "   ".into();
        let mut control = discovered("samsung", None, false, None);
        control.device_name = "Evil\nInject".into();

        let snap = assemble_presence(
            "self",
            &members,
            &[],
            &[initial, renamed, blank, control],
            &HashMap::new(),
        );
        assert_eq!(snap.nearby_unpaired.len(), 1);
        assert_eq!(snap.nearby_unpaired[0].device_name, "Prabesh24Ultra");
        assert_eq!(
            snap.nearby_unpaired[0].iroh_node_id.as_deref(),
            Some("node-s24")
        );
    }

    #[test]
    fn paired_member_signed_name_takes_precedence_over_unauthenticated_discovery() {
        let mut paired_member = member("peer", &["192.168.1.31:14129"], None);
        paired_member.device_name = "Prabesh24Ultra".into();
        let mut spoofed_mdns = discovered("peer", Some("192.168.1.31:14129"), true, None);
        spoofed_mdns.device_name = "SpoofedLANName".into();

        let snap = assemble_presence(
            "self",
            &[member("self", &[], None), paired_member],
            &[("peer".into(), "Lan".into())],
            &[spoofed_mdns],
            &HashMap::new(),
        );
        let peer = snap.peers.iter().find(|p| p.device_id == "peer").unwrap();
        assert_eq!(peer.device_name, "Prabesh24Ultra");
    }
}
