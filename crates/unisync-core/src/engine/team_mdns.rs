//! Dedicated `_unisync-team._tcp.local.` mDNS discovery & blinded presence beacon module.
//!
//! Strictly separated from Personal `_unisync._tcp.local.` discovery:
//! - Active Team Circle presence beacons publish ONLY a 96-bit keyed BLAKE3 blinded `ptag`
//!   (zero cleartext `team_circle_id`, `device_id`, `user_id`, or room name) and rotate immediately
//!   whenever `team_secret_epoch_key` rotates.
//! - Joinable room beacons are published ONLY by active Host/CoHost devices when
//!   `join_policy != TeamJoinPolicy::Locked`, and suppress human-readable `name`, `monogram`,
//!   and `host` TXT keys whenever `policy.stealth_mdns == true`.

use crate::clock::now_unix_ms;
use crate::network::NetworkError;
use crate::team_circle::TeamCircleRegistry;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, RwLock};
use tokio::sync::mpsc;
use unisync_protocol::{
    DeviceId, EndpointAddr, TeamCircleId, TeamJoinPolicy, TeamRole, TransportTier,
    MDNS_TEAM_SERVICE_TYPE, PROTOCOL_VERSION,
};

/// Joinable LAN Team Circle room discovered via `_unisync-team._tcp.local.`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredTeamRoom {
    pub team_circle_id: TeamCircleId,
    /// `None` when the Host has `stealth_mdns == true`.
    pub name: Option<String>,
    pub monogram: Option<String>,
    pub host_user_name: Option<String>,
    pub join_policy: TeamJoinPolicy,
    pub stealth_mdns: bool,
    pub endpoints: Vec<EndpointAddr>,
    pub last_seen_ms: u64,
}

/// Deterministic mDNS record specification emitted for `_unisync-team._tcp.local.`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMdnsRecordSpec {
    pub instance_name: String,
    pub properties: HashMap<String, String>,
}

/// Event yielded by the `_unisync-team._tcp.local.` browser thread.
#[derive(Debug, Clone)]
pub(super) enum TeamMdnsEvent {
    RoomDiscovered(DiscoveredTeamRoom),
    RoomRemoved(TeamCircleId),
    PresenceResolved {
        team_circle_id: TeamCircleId,
        peer_device_id: DeviceId,
        endpoints: Vec<EndpointAddr>,
    },
}

/// Deterministically builds all `_unisync-team._tcp.local.` TXT advertisements for the local
/// device's active Team Circles, respecting `stealth_mdns`, `join_policy`, and blinded `ptag`.
pub fn build_team_mdns_records(
    registry: &TeamCircleRegistry,
    local_device_id: DeviceId,
    local_user_name: &str,
    now_ms: u64,
) -> Vec<TeamMdnsRecordSpec> {
    let mut records = Vec::new();

    for tid in registry.circle_ids() {
        let Some(mgr) = registry.get(&tid) else {
            continue;
        };
        if mgr.is_dissolved() {
            continue;
        }
        let policy = mgr.policy();
        if policy.expires_at_ms.is_some_and(|exp| exp <= now_ms) {
            continue;
        }
        let Some((local_user, _)) = mgr.find_device(&local_device_id) else {
            continue;
        };

        // 1. Blinded 96-bit `ptag` presence beacon (never leaks team ID, device ID, or room name).
        let ptag = mgr.presence_tag_for(local_device_id);
        let ptag_hex = hex::encode(ptag);
        let mut presence_props = HashMap::new();
        presence_props.insert("v".to_string(), PROTOCOL_VERSION.to_string());
        presence_props.insert("kind".to_string(), "presence".to_string());
        presence_props.insert("ptag".to_string(), ptag_hex.clone());
        records.push(TeamMdnsRecordSpec {
            instance_name: format!("tptag-{}", &ptag_hex[..12]),
            properties: presence_props,
        });

        // 2. Joinable room beacon (Host / CoHost only, suppressed when Locked, redacted when stealth).
        if matches!(local_user.role, TeamRole::Host | TeamRole::CoHost)
            && policy.join_policy != TeamJoinPolicy::Locked
        {
            let tid_hex = tid.to_hex();
            let mut room_props = HashMap::new();
            room_props.insert("v".to_string(), PROTOCOL_VERSION.to_string());
            room_props.insert("kind".to_string(), "room".to_string());
            room_props.insert("tid".to_string(), tid_hex.clone());
            room_props.insert("join".to_string(), policy.join_policy.as_str().to_string());
            room_props.insert(
                "stealth".to_string(),
                if policy.stealth_mdns { "1" } else { "0" }.to_string(),
            );
            if !policy.stealth_mdns {
                room_props.insert("name".to_string(), policy.name.clone());
                room_props.insert("monogram".to_string(), policy.monogram.clone());
                let host_label = if local_user.profile.display_name.trim().is_empty() {
                    local_user_name.to_string()
                } else {
                    local_user.profile.display_name.clone()
                };
                room_props.insert("host".to_string(), host_label);
            }
            records.push(TeamMdnsRecordSpec {
                instance_name: format!("troom-{}", &tid_hex[..12]),
                properties: room_props,
            });
        }
    }

    records
}

/// Manages `_unisync-team._tcp.local.` mDNS registration and browsing independently of Personal mDNS.
pub(super) struct TeamMdnsDiscovery {
    daemon: ServiceDaemon,
    bound: SocketAddr,
    registered_fullnames: Vec<String>,
}

impl TeamMdnsDiscovery {
    pub(super) fn start(
        bound: SocketAddr,
        local_device_id: DeviceId,
        team_circles: Arc<RwLock<TeamCircleRegistry>>,
        initial_records: Vec<TeamMdnsRecordSpec>,
    ) -> Result<(Self, mpsc::Receiver<TeamMdnsEvent>), NetworkError> {
        let daemon = ServiceDaemon::new().map_err(|e| NetworkError::Mdns(e.to_string()))?;
        if bound.is_ipv4() {
            daemon
                .disable_interface(mdns_sd::IfKind::IPv6)
                .map_err(|e| NetworkError::Mdns(e.to_string()))?;
        }

        let mut discovery = Self {
            daemon,
            bound,
            registered_fullnames: Vec::new(),
        };
        discovery.apply_records(initial_records)?;

        let receiver = discovery
            .daemon
            .browse(MDNS_TEAM_SERVICE_TYPE)
            .map_err(|e| NetworkError::Mdns(e.to_string()))?;
        let (tx, rx) = mpsc::channel(128);

        std::thread::spawn(move || {
            let mut room_instances: HashMap<String, TeamCircleId> = HashMap::new();
            while let Ok(event) = receiver.recv() {
                match event {
                    ServiceEvent::ServiceRemoved(_, ref fullname) => {
                        if let Some(tid) = room_instances.remove(&fullname.to_ascii_lowercase()) {
                            if !room_instances.values().any(|&other| other == tid)
                                && tx.blocking_send(TeamMdnsEvent::RoomRemoved(tid)).is_err()
                            {
                                break;
                            }
                        }
                    }
                    ServiceEvent::ServiceResolved(info) => {
                        let props = info.get_properties();
                        let kind = props.get_property_val_str("kind").unwrap_or_default();
                        let now = now_unix_ms();
                        let endpoints = extract_team_endpoints(&info, now);
                        if endpoints.is_empty() {
                            continue;
                        }

                        if kind == "presence" {
                            let Some(ptag_hex) = props.get_property_val_str("ptag") else {
                                continue;
                            };
                            let Ok(bytes) = hex::decode(ptag_hex) else {
                                continue;
                            };
                            let Ok(ptag) = <[u8; 12]>::try_from(bytes.as_slice()) else {
                                continue;
                            };
                            let resolved = team_circles
                                .read()
                                .expect("team_circles lock")
                                .resolve_ptag_across_circles(&ptag);
                            if let Some((team_circle_id, peer_device_id)) = resolved {
                                if peer_device_id != local_device_id
                                    && tx
                                        .blocking_send(TeamMdnsEvent::PresenceResolved {
                                            team_circle_id,
                                            peer_device_id,
                                            endpoints,
                                        })
                                        .is_err()
                                {
                                    break;
                                }
                            }
                        } else if kind == "room" {
                            let Some(tid_str) = props.get_property_val_str("tid") else {
                                continue;
                            };
                            let Ok(team_circle_id) = TeamCircleId::from_hex(tid_str) else {
                                continue;
                            };
                            let join_policy = props
                                .get_property_val_str("join")
                                .and_then(TeamJoinPolicy::from_str_loose)
                                .unwrap_or(TeamJoinPolicy::CodeAndNearby);
                            let stealth_mdns =
                                props.get_property_val_str("stealth") == Some("1");
                            let name = (!stealth_mdns)
                                .then(|| props.get_property_val_str("name").map(str::to_string))
                                .flatten();
                            let monogram = (!stealth_mdns)
                                .then(|| {
                                    props.get_property_val_str("monogram").map(str::to_string)
                                })
                                .flatten();
                            let host_user_name = (!stealth_mdns)
                                .then(|| props.get_property_val_str("host").map(str::to_string))
                                .flatten();

                            room_instances
                                .insert(info.get_fullname().to_ascii_lowercase(), team_circle_id);
                            if tx
                                .blocking_send(TeamMdnsEvent::RoomDiscovered(DiscoveredTeamRoom {
                                    team_circle_id,
                                    name,
                                    monogram,
                                    host_user_name,
                                    join_policy,
                                    stealth_mdns,
                                    endpoints,
                                    last_seen_ms: now,
                                }))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
        });

        Ok((discovery, rx))
    }

    pub(super) fn apply_records(
        &mut self,
        records: Vec<TeamMdnsRecordSpec>,
    ) -> Result<(), NetworkError> {
        // Unregister prior records that are no longer active (e.g. rotated ptag or locked room).
        let desired_fullnames: Vec<String> = records
            .iter()
            .map(|r| format!("{}.{MDNS_TEAM_SERVICE_TYPE}", r.instance_name))
            .collect();
        for old in &self.registered_fullnames {
            if !desired_fullnames.iter().any(|d| d.eq_ignore_ascii_case(old)) {
                let _ = self.daemon.unregister(old);
            }
        }

        let bound_ip = self.bound.ip();
        let advertised_ips: Vec<_> = (!bound_ip.is_unspecified())
            .then_some(bound_ip)
            .into_iter()
            .collect();

        let mut next_fullnames = Vec::with_capacity(records.len());
        for spec in records {
            let host_name = format!("{}.local.", spec.instance_name);
            let service = ServiceInfo::new(
                MDNS_TEAM_SERVICE_TYPE,
                &spec.instance_name,
                &host_name,
                advertised_ips.as_slice(),
                self.bound.port(),
                spec.properties,
            )
            .map_err(|e| NetworkError::Mdns(e.to_string()))?;
            let service = if bound_ip.is_unspecified() {
                service.enable_addr_auto()
            } else {
                service
            };
            let fullname = service.get_fullname().to_string();
            self.daemon
                .register(service)
                .map_err(|e| NetworkError::Mdns(e.to_string()))?;
            next_fullnames.push(fullname);
        }
        self.registered_fullnames = next_fullnames;
        Ok(())
    }

    pub(super) fn shutdown(self) {
        let grace = std::time::Duration::from_millis(200);
        for fullname in &self.registered_fullnames {
            if let Ok(rx) = self.daemon.unregister(fullname) {
                let _ = rx.recv_timeout(grace);
            }
        }
        if let Ok(rx) = self.daemon.shutdown() {
            let _ = rx.recv_timeout(grace);
        }
    }
}

fn extract_team_endpoints(info: &mdns_sd::ResolvedService, now: u64) -> Vec<EndpointAddr> {
    let mut endpoints: Vec<EndpointAddr> = info
        .get_addresses()
        .iter()
        .filter_map(|ip| {
            let std_ip = ip.to_ip_addr();
            let tier = match std_ip {
                IpAddr::V4(v4) => {
                    if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() {
                        return None;
                    }
                    let octets = v4.octets();
                    if octets[0] == 100 && (octets[1] & 0b1100_0000) == 64 {
                        TransportTier::MeshVpn
                    } else {
                        TransportTier::Lan
                    }
                }
                IpAddr::V6(v6) => {
                    if v6.is_loopback()
                        || v6.is_unspecified()
                        || (v6.segments()[0] & 0xffc0) == 0xfe80
                    {
                        return None;
                    }
                    let segs = v6.segments();
                    if segs[0] == 0xfd7a && segs[1] == 0x115c && segs[2] == 0xa1e0 {
                        TransportTier::MeshVpn
                    } else {
                        TransportTier::Lan
                    }
                }
            };
            Some(EndpointAddr {
                ip: std_ip.to_string(),
                port: info.get_port(),
                prefix_len: 0,
                tier,
                interface_name: None,
                last_seen_ms: now,
            })
        })
        .collect();
    endpoints.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then_with(|| a.ip.contains(':').cmp(&b.ip.contains(':')))
            .then_with(|| a.ip.cmp(&b.ip))
    });
    endpoints.dedup_by(|a, b| a.ip == b.ip && a.port == b.port);
    endpoints
}
