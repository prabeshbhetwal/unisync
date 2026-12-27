//! Mobile Teams. Keep the shared recipient directory independent of host credentials.
use serde_json::{json, Value};
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use unisync_core::{
    now_unix_ms, parse_team_qr_invite_at, CreateTeamCircleParams, DiscoveredTeamRoom, EngineError,
    TeamCircleStatus, TeamCircleView, TeamJoinError, TeamMemberUserView, TeamNearbyJoinPrompt,
    UniSyncEngine,
};
use unisync_protocol::{
    validate_team_monogram, validate_team_name, DeviceId, EndpointAddr, TeamAutoAcceptPolicy,
    TeamCircleId, TeamJoinPolicy, TeamRole, TeamTtlMode, UserId, TEAM_QR_URI_PREFIX,
};
use uuid::Uuid;
use zeroize::Zeroizing;

const STALE: &str = "Team membership changed. Refresh and try again.";
const DENIED: &str = "Your role does not allow this action.";
const INVALID: &str = "Invalid Teams request.";
const JOIN_FAILED: &str =
    "Couldn’t join. Check the invite and network with the host, then try again.";
const MISSING_ROOM: &str =
    "Room unavailable. Check that both devices are on the same network or scan the team QR code.";

// Engine errors can contain untrusted wire strings, addresses or storage paths.
fn failure(e: EngineError) -> String {
    match e {
        EngineError::Network(_) | EngineError::Io(_) =>
            "Couldn’t complete the Teams action. Check your connection and local storage, then refresh.",
        EngineError::Storage(_) => "Couldn’t access local team data. Check available storage.",
        _ => "Couldn’t complete the Teams action. Refresh and try again.",
    }.into()
}

fn join_failure(e: EngineError) -> String {
    match e {
        EngineError::TeamJoin(TeamJoinError::RateLimited) => {
            "Too many attempts. Wait a minute before trying again."
        }
        EngineError::TeamJoin(TeamJoinError::Expired) => {
            "Invite expired. Ask the host for a new one."
        }
        EngineError::TeamJoin(TeamJoinError::JoinPolicyRejected) => {
            "This team does not allow that join method."
        }
        EngineError::TeamJoin(_)
        | EngineError::State(_)
        | EngineError::Network(_)
        | EngineError::Io(_) => JOIN_FAILED,
        other => return failure(other),
    }
    .into()
}

fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| INVALID.into())
}

fn flag(args: &Value, key: &str) -> Result<bool, String> {
    args[key].as_bool().ok_or_else(|| INVALID.into())
}

fn team_id(args: &Value) -> Result<TeamCircleId, String> {
    TeamCircleId::from_hex(string(args, "id")?).map_err(|_| INVALID.into())
}

fn create_params(args: &Value) -> Result<CreateTeamCircleParams, String> {
    let name = validate_team_name(string(args, "name")?)
        .map_err(|_| "Use a team name of up to 64 bytes without control characters.")?;
    let monogram = args["monogram"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_team_monogram(&s.to_ascii_uppercase()))
        .transpose()
        .map_err(|_| "Use one or two letters A–Z or digits for the monogram.")?;
    let ttl_mode = TeamTtlMode::from_str_loose(string(args, "ttl")?).ok_or(INVALID)?;
    let join_policy = TeamJoinPolicy::from_str_loose(string(args, "joinPolicy")?).ok_or(INVALID)?;
    let allow_mesh_vpn = flag(args, "mesh")?;
    Ok(CreateTeamCircleParams {
        name,
        monogram,
        ttl_mode,
        join_policy,
        lan_only: !allow_mesh_vpn,
        allow_mesh_vpn,
        stealth_mdns: flag(args, "stealth")? && join_policy != TeamJoinPolicy::Locked,
    })
}

fn role(role: TeamRole) -> &'static str {
    match role {
        TeamRole::Host => "Host",
        TeamRole::CoHost => "Co-host",
        TeamRole::Member => "Member",
    }
}

fn can_manage(local: TeamRole, member: &TeamMemberUserView) -> bool {
    local == TeamRole::Host || (local == TeamRole::CoHost && member.role == TeamRole::Member)
}

fn can_invite(t: &TeamCircleView) -> bool {
    matches!(t.local_role, TeamRole::Host | TeamRole::CoHost)
        && t.join_policy != TeamJoinPolicy::Locked
}

// The final Host device may only leave by explicitly dissolving the team.
// Another member's device never counts as a remaining Host device.
fn can_leave_device(t: &TeamCircleView) -> bool {
    t.members.iter().any(|m| {
        m.is_self
            && m.devices.iter().any(|d| d.is_self)
            && (t.local_role != TeamRole::Host || m.devices.iter().any(|d| !d.is_self))
    })
}

fn leave_mode(t: &TeamCircleView, args: &Value) -> Result<bool, String> {
    check_epoch(t, args)?;
    let dissolve = flag(args, "dissolve")?;
    if (dissolve && t.local_role != TeamRole::Host) || (!dissolve && !can_leave_device(t)) {
        return Err(DENIED.into());
    }
    Ok(dissolve)
}

// The narrow teams.list shape is shared with dispatch and the inbox. Extra
// fields, including sender trust settings, are only for the Teams screen.
fn directory(t: &TeamCircleView, detailed: bool) -> Value {
    let members: Vec<_> = t
        .members
        .iter()
        .map(|m| {
            let devices: Vec<_> = m
                .devices
                .iter()
                .map(|d| {
                    let mut device =
                        json!({"id":d.device_id.to_hex(),"name":d.device_name,"online":d.online});
                    if detailed {
                        device["platform"] = json!(d.platform.display_name());
                        device["isSelf"] = json!(d.is_self);
                        device["canRevoke"] = json!(can_manage(t.local_role, m) && !d.is_self);
                    }
                    device
                })
                .collect();
            let mut member =
                json!({"id":m.user_id.to_hex(),"name":m.display_name,"devices":devices});
            if detailed {
                member["role"] = json!(role(m.role));
                member["isSelf"] = json!(m.is_self);
                member["fingerprint"] = json!(m.fingerprint_short);
                member["canRevoke"] = json!(can_manage(t.local_role, m) && !m.is_self);
                member["trusted"] = json!(m.auto_accept_sender);
            }
            member
        })
        .collect();
    if !detailed {
        return json!({"id":t.team_circle_id.to_hex(),"name":t.name,"members":members});
    }
    json!({
        "id":t.team_circle_id.to_hex(), "name":t.name, "members":members,
        "monogram":t.monogram, "role":role(t.local_role), "epoch":t.epoch,
        "expiresAt":t.expires_at_ms, "online":t.online_member_count,
        "joinPolicy":t.join_policy.as_str(), "mesh":t.allow_mesh_vpn,
        "stealth":t.stealth_mdns, "policy":t.auto_accept_policy.as_str(),
        "canInvite":can_invite(t), "canLeaveDevice":can_leave_device(t)
    })
}

fn prompt(p: &TeamNearbyJoinPrompt) -> Value {
    // Mirror deriveMotifTiles in desktop/src/motif.tsx using only the public
    // verification bits from core. Never return the TLS exporter (motif_seed).
    const BRIGHT: [&str; 8] = [
        "#2FE39A", "#67E3F9", "#F5B94E", "#93A8FF", "#F47E96", "#C49BFF", "#FB9A65", "#60A5FA",
    ];
    const DEEP: [&str; 8] = [
        "#0E8A58", "#0D799E", "#B56C0B", "#4353D8", "#BE3B58", "#6D3CC9", "#C05218", "#1D4ED8",
    ];
    let mut used = [false; 8];
    let tiles: Vec<_> = p
        .motif
        .tiles
        .iter()
        .enumerate()
        .map(|(i, tile)| {
            let mut tone = (tile.color as usize + 3 * i) % 8;
            while used[tone] {
                tone = (tone + 1) % 8;
            }
            used[tone] = true;
            let shape = (tile.shape as usize + i) % 4;
            let glyph = ["", "●", "○", "╱"][shape];
            let color = ["green","cyan","gold","periwinkle","pink","purple","orange","blue"][tone];
            let mark = ["solid","dot","ring","slash"][shape];
            let depth = if tile.translucent { "dark" } else { "bright" };
            let description = format!("Tile {}: {depth} {color}, {mark}", i + 1);
            let background = if tile.translucent {
                DEEP[tone]
            } else {
                BRIGHT[tone]
            };
            json!({"background":background,"lightInk":tile.translucent,"glyph":glyph,"description":description})
        })
        .collect();
    json!({
        "id":p.request_id.to_string(), "teamId":p.team_circle_id.to_hex(), "incoming":p.incoming,
        "peerDeviceId":p.peer_device_id.to_hex(),
        "name":p.display_name, "device":p.device_name, "platform":p.platform.display_name(),
        "code":p.verification_code, "tiles":tiles
    })
}

fn room_view(r: &DiscoveredTeamRoom) -> Value {
    let id = r.team_circle_id.to_hex();
    let mut room = json!({"id":id,"name":format!("Private room · {}", &id[..8]),"host":"",
        "nearby":r.join_policy == TeamJoinPolicy::CodeAndNearby});
    if !r.stealth_mdns {
        if let Some(name) = &r.name {
            room["name"] = json!(name);
        }
        if let Some(host) = &r.host_user_name {
            room["host"] = json!(host);
        }
    }
    room
}

fn invite(t: &TeamCircleView) -> Result<Value, String> {
    if !can_invite(t) {
        return Err(DENIED.into());
    }
    let (Some(code), Some(qr)) = (&t.room_code, &t.qr_uri) else {
        return Err("Invite unavailable. Rotate the invite to try again.".into());
    };
    let payload =
        parse_team_qr_invite_at(qr, now_unix_ms()).map_err(|_| "Invite expired. Try again.")?;
    let expiry = payload
        .expires_at_ms
        .min(t.expires_at_ms.unwrap_or(u64::MAX));
    Ok(json!({"id":t.team_circle_id.to_hex(),"name":t.name,"code":code,"qr":qr,"expiresAt":expiry}))
}

fn code_digits(raw: &str) -> Result<String, String> {
    let digits = raw.replace([' ', '-'], "");
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Enter six digits or a UniSync team QR link.".into());
    }
    Ok(digits)
}

fn check_epoch(t: &TeamCircleView, args: &Value) -> Result<(), String> {
    if args["epoch"].as_u64() != Some(t.epoch) {
        return Err(STALE.into());
    }
    Ok(())
}

fn member<'a>(t: &'a TeamCircleView, args: &Value) -> Result<&'a TeamMemberUserView, String> {
    let user = UserId::from_hex(string(args, "userId")?).map_err(|_| INVALID)?;
    t.members
        .iter()
        .find(|m| m.user_id == user)
        .ok_or_else(|| STALE.into())
}

fn revoke_target(t: &TeamCircleView, args: &Value) -> Result<(UserId, Option<DeviceId>), String> {
    check_epoch(t, args)?;
    let m = member(t, args)?;
    if !can_manage(t.local_role, m) {
        return Err(DENIED.into());
    }
    let device = match string(args, "scope")? {
        "person" if !m.is_self && args.get("deviceId").is_none() => None,
        "device" => {
            let did = DeviceId::from_hex(string(args, "deviceId")?).map_err(|_| INVALID)?;
            if !m.devices.iter().any(|d| d.device_id == did && !d.is_self) {
                return Err(STALE.into());
            }
            Some(did)
        }
        _ => return Err(INVALID.into()),
    };
    Ok((m.user_id, device))
}

fn decision(t: &TeamCircleView, args: &Value) -> Result<(Uuid, bool), String> {
    if !can_invite(t) || t.join_policy != TeamJoinPolicy::CodeAndNearby {
        return Err(DENIED.into());
    }
    let id = Uuid::parse_str(string(args, "requestId")?).map_err(|_| INVALID)?;
    let request = t
        .pending_join_requests
        .iter()
        .find(|p| p.incoming && p.request_id == id && p.team_circle_id == t.team_circle_id)
        .ok_or("This join request has ended.")?;
    let approve = flag(args, "approve")?;
    if approve && string(args, "code")? != request.verification_code {
        return Err("The verification code changed. Do not approve this request.".into());
    }
    Ok((id, approve))
}

// Room advertisements are untrusted. Recompute the address family and range
// from the IP itself, ignoring the advertised interface and transport tier.
fn room_addresses(local: SocketAddr, endpoints: &[EndpointAddr]) -> Vec<SocketAddr> {
    let mut candidates = Vec::new();
    for ep in endpoints {
        let Ok(ip) = ep.ip.parse::<IpAddr>() else {
            continue;
        };
        let ip = ip.to_canonical();
        let allowed = match ip {
            // Private LANs and the 100.64.0.0/10 mesh VPN range.
            IpAddr::V4(v4) => v4.is_private() || matches!(v4.octets(), [100, 64..=127, _, _]),
            // Only unique-local v6 addresses on a v6-capable socket.
            IpAddr::V6(v6) => local.is_ipv6() && (v6.octets()[0] & 0xfe) == 0xfc,
        };
        let addr = SocketAddr::new(ip, ep.port);
        if allowed && ep.port != 0 && !candidates.contains(&addr) {
            candidates.push(addr);
        }
    }
    candidates
}

// Retry only failed transports within the chosen room. Authentication failures,
// rate limits and explicit refusals must terminate the attempt immediately.
async fn try_room<T, F, Fut>(addresses: Vec<SocketAddr>, mut connect: F) -> Result<T, String>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = Result<T, EngineError>>,
{
    let mut error = MISSING_ROOM.to_owned();
    for addr in addresses {
        match connect(addr).await {
            Ok(result) => return Ok(result),
            Err(e @ (EngineError::Network(_) | EngineError::Io(_))) => error = join_failure(e),
            Err(e) => return Err(join_failure(e)),
        }
    }
    Err(error)
}

pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    mut args: Value,
) -> Result<Value, String> {
    if op == "cancelRequest" {
        let rid = Uuid::parse_str(string(&args, "requestId")?).map_err(|_| INVALID)?;
        if !engine.pending_team_nearby_joins().iter().any(|p| !p.incoming && p.request_id == rid) {
            return Err("This join request has ended.".into());
        }
        engine.respond_team_nearby_join(rid, false)
            .map_err(|_| "This request has already ended. Check your circles.")?;
        return Ok(json!({}));
    }
    if op == "respond" && args.get("chooseCircle").and_then(Value::as_bool) == Some(true) {
        let rid = Uuid::parse_str(string(&args, "requestId")?).map_err(|_| INVALID)?;
        let request = engine.pending_team_nearby_joins().into_iter().find(|p|
            p.incoming && p.request_id == rid && p.team_circle_id == TeamCircleId([0; 16])
        ).ok_or("This join request has ended.")?;
        if !flag(&args, "approve")? {
            engine.respond_team_join_in(rid, None).map_err(failure)?;
            return Ok(json!({}));
        }
        if string(&args, "code")? != request.verification_code {
            return Err("The verification code changed. Do not approve this request.".into());
        }
        let selected = team_id(&args)?;
        let id = if args.get("newCircleName").is_some() {
            if selected != request.team_circle_id {
                return Err(INVALID.into());
            }
            let name = validate_team_name(string(&args, "newCircleName")?)
                .map_err(|_| "Choose a shorter circle name without line breaks.")?;
            engine.create_circle_for_team_join(rid, name).await.map_err(failure)?
        } else {
            engine.approve_team_join_in(rid, selected).await.map_err(failure)?
        };
        return Ok(json!({ "id": id.to_hex() }));
    }
    if op == "create" {
        let params = create_params(&args)?;
        let created = tokio::task::spawn_blocking(move || engine.create_team_circle(params))
            .await
            .map_err(|_| "Couldn’t create the team.")?
            .map_err(failure)?;
        return Ok(json!({"id":created.team_circle_id.to_hex()}));
    }

    // Read pending requests first. A successful nearby join installs the new
    // membership before removing its request, so this order avoids a false decline.
    let requests = matches!(op, "state" | "join" | "nearby")
        .then(|| engine.pending_team_nearby_joins())
        .unwrap_or_default();
    let source = engine.clone();
    let mut teams = tokio::task::spawn_blocking(move || source.list_team_circles())
        .await
        .map_err(|_| "Couldn’t load teams.")?
        .map_err(failure)?;
    teams.retain(|t| {
        t.status == TeamCircleStatus::Active
            && t.members
                .iter()
                .any(|m| m.devices.iter().any(|d| d.is_self))
    });
    if op == "list" {
        return Ok(json!({"teams":teams.iter().map(|t| directory(t,false)).collect::<Vec<_>>()}));
    }

    if matches!(op, "state" | "join" | "nearby") {
        let joined = |id| teams.iter().any(|t| t.team_circle_id == id);
        let local = engine.local_quic_addr();
        let rooms: Vec<_> = engine
            .list_discovered_team_rooms()
            .into_iter()
            .filter(|r| r.join_policy != TeamJoinPolicy::Locked && !joined(r.team_circle_id))
            .filter(|r| !room_addresses(local, &r.endpoints).is_empty())
            .collect();
        if op == "state" {
            let nearby = engine.nearby_team_hosts().into_iter().map(|p| json!({
                "id": p.device_id.to_hex(), "name": p.device_name,
                "platform": p.platform.display_name()
            })).collect::<Vec<_>>();
            let last_joined = engine.last_joined_team_request()
                .filter(|(_, tid)| joined(*tid))
                .map(|(request, tid)| json!({"requestId":request, "teamId":tid.to_hex()}));
            return Ok(json!({
                "teams":teams.iter().map(|t| directory(t,true)).collect::<Vec<_>>(),
                "nearbyDevices":nearby,
                "lastJoinedRequest":last_joined,
                "rooms":rooms.iter().map(room_view).collect::<Vec<_>>(),
                "requests":requests.iter().filter(|p| p.team_circle_id == TeamCircleId([0; 16]) || joined(p.team_circle_id) == p.incoming).map(prompt).collect::<Vec<_>>(),
                "profile":engine.user_identity().display_name
            }));
        }
        if requests
            .iter()
            .any(|p| !p.incoming && !joined(p.team_circle_id))
        {
            return Err(
                "A nearby request is already pending. Wait for the host to respond.".into(),
            );
        }
        if args.get("deviceId").is_some() {
            if op != "nearby" || args.get("id").is_some() || args.get("credential").is_some() {
                return Err(INVALID.into());
            }
            let device = DeviceId::from_hex(string(&args, "deviceId")?).map_err(|_| INVALID)?;
            if !engine.nearby_team_hosts().iter().any(|p| p.device_id == device) {
                return Err("Device unavailable. Check that both apps are open and nearby.".into());
            }
            let p = engine.ask_to_join_team(device).await
                .map_err(|_| "Couldn’t reach this device. Try again or use a team invite.")?;
            return Ok(json!({"request":prompt(&p)}));
        }
        let selected = args.get("id").map(|_| team_id(&args)).transpose()?;
        let room = || match selected {
            Some(id) => rooms
                .iter()
                .find(|r| r.team_circle_id == id)
                .ok_or(MISSING_ROOM),
            None if rooms.len() == 1 => Ok(&rooms[0]),
            None if rooms.is_empty() => Err(MISSING_ROOM),
            None => Err("Choose the room that matches your code."),
        };
        if op == "nearby" {
            let r = room()?;
            if selected.is_none() || r.join_policy != TeamJoinPolicy::CodeAndNearby {
                return Err("This room needs an invite code or QR link.".into());
            }
            let p = try_room(room_addresses(local, &r.endpoints), |addr| {
                engine.request_team_nearby_join(r.team_circle_id, Some(addr))
            })
            .await?;
            return Ok(json!({"request":prompt(&p)}));
        }
        let Some(Value::String(raw)) = args.get_mut("credential") else {
            return Err(INVALID.into());
        };
        let credential = Zeroizing::new(std::mem::take(raw));
        if credential.len() > 8192 {
            return Err("Invite too long. Use a team code or scan the QR again.".into());
        }
        let input = credential.trim();
        let t = if input.starts_with(TEAM_QR_URI_PREFIX) {
            let qr = parse_team_qr_invite_at(input, now_unix_ms())
                .map_err(|_| "Invalid or expired team QR link.")?;
            if joined(qr.team_circle_id) {
                return Err("You’re already in this team.".into());
            }
            if selected.is_some_and(|id| id != qr.team_circle_id) {
                return Err("This QR link belongs to another room.".into());
            }
            // Core verifies the signed invite and filters QR and discovered endpoints.
            engine
                .join_team_circle_qr(input)
                .await
                .map_err(join_failure)?
        } else {
            let digits = Zeroizing::new(code_digits(input)?);
            let r = room()?;
            try_room(room_addresses(local, &r.endpoints), |addr| {
                engine.join_team_circle_room_code(r.team_circle_id, addr, digits.as_str())
            })
            .await?
        };
        return Ok(json!({"id":t.team_circle_id.to_hex()}));
    }

    let id = team_id(&args)?;
    let t = teams.iter().find(|t| t.team_circle_id == id).ok_or(STALE)?;
    match op {
        "invite" => return invite(t),
        "rotate" => {
            if !can_invite(t) {
                return Err(DENIED.into());
            }
            tokio::task::spawn_blocking(move || {
                engine
                    .rotate_team_join_credentials(id, 4 * 3600)
                    .map(|_| ())
            })
            .await
            .map_err(|_| "Couldn’t rotate the invite.")?
            .map_err(failure)?;
        }
        "respond" => {
            let (rid, approve) = decision(t, &args)?;
            if approve {
                engine.approve_team_join_in(rid, id).await.map_err(failure)?;
                return Ok(json!({"id":id.to_hex()}));
            } else {
                engine.respond_team_nearby_join(rid, false)
                    .map_err(|_| "This join request has ended.")?;
            }
        }
        "policy" => {
            check_epoch(t, &args)?;
            let policy =
                TeamAutoAcceptPolicy::from_str_loose(string(&args, "policy")?).ok_or(INVALID)?;
            tokio::task::spawn_blocking(move || engine.set_team_auto_accept_policy(id, policy))
                .await
                .map_err(|_| "Couldn’t update the inbox setting.")?
                .map_err(failure)?;
        }
        "sender" => {
            check_epoch(t, &args)?;
            let m = member(t, &args)?;
            if m.is_self {
                return Err(INVALID.into());
            }
            let uid = m.user_id;
            let trusted = flag(&args, "trusted")?;
            let changed = tokio::task::spawn_blocking(move || {
                engine.set_team_sender_auto_accept(id, uid, trusted)
            })
            .await
            .map_err(|_| "Couldn’t update sender settings.")?
            .map_err(|_| "Couldn’t update sender settings.")?;
            if changed == 0 {
                return Err(STALE.into());
            }
        }
        "revoke" => {
            let (uid, did) = revoke_target(t, &args)?;
            engine
                .revoke_team_member(id, uid, did, None)
                .await
                .map_err(failure)?;
        }
        "leave" => {
            let dissolve = leave_mode(t, &args)?;
            engine
                .leave_team_circle(id, dissolve)
                .await
                .map_err(failure)?;
        }
        _ => return Err(INVALID.into()),
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_core::{derive_visual_verification_motif, EngineConfig};
    use unisync_protocol::PlatformKind;

    #[test]
    fn only_six_ascii_digits_or_formatted_codes() {
        assert_eq!(code_digits("010 201").unwrap(), "010201");
        for bad in [
            "12345",
            "1234567",
            "１２３４５６",
            "ABC123456",
            "unisync://pair/v1/123456",
        ] {
            assert!(code_digits(bad).is_err());
        }
    }

    #[test]
    fn room_endpoints_are_private_deduplicated_and_dialable() {
        let endpoint = |ip: &str, port| EndpointAddr {
            ip: ip.into(),
            port,
            prefix_len: 24,
            tier: unisync_protocol::TransportTier::Lan,
            interface_name: None,
            last_seen_ms: 0,
        };
        let candidates = [
            endpoint("127.0.0.1", 1),
            endpoint("::ffff:127.0.0.1", 1),
            endpoint("0.0.0.0", 1),
            endpoint("10.1.2.3", 0),
            endpoint("224.0.0.3", 2),
            endpoint("169.254.1.1", 1),
            endpoint("203.0.113.1", 1),
            endpoint("100.128.0.2", 1),
            endpoint("invalid", 2),
            endpoint("::1", 1),
            endpoint("fe80::1", 1),
            endpoint("2001:db8::4", 1),
            endpoint("ff02::1", 1),
            endpoint("192.168.1.7", 3),
            endpoint("::ffff:192.168.1.7", 3),
            endpoint("100.64.0.2", 4),
            endpoint("fd12::45", 5),
        ];
        let ipv4 = room_addresses("0.0.0.0:8".parse().unwrap(), &candidates);
        assert_eq!(
            ipv4,
            vec![
                SocketAddr::from(([192, 168, 1, 7], 3)),
                SocketAddr::from(([100, 64, 0, 2], 4))
            ]
        );
        let dual = room_addresses("[::]:8".parse().unwrap(), &candidates);
        assert_eq!(dual.len(), 3);
        assert_eq!(dual[2], "[fd12::45]:5".parse::<SocketAddr>().unwrap());
    }

    #[tokio::test]
    async fn join_retries_only_transport_failures_and_never_reports_raw_errors() {
        let first = SocketAddr::from(([10, 1, 2, 3], 1));
        let second = SocketAddr::from(([10, 1, 2, 4], 2));
        let transport_error = || EngineError::Io(std::io::ErrorKind::ConnectionRefused.into());
        let mut attempts = Vec::new();
        let result = try_room(vec![first, second], |addr| {
            attempts.push(addr);
            std::future::ready(if addr == first {
                Err(transport_error())
            } else {
                Ok(addr)
            })
        })
        .await
        .unwrap();
        assert_eq!(result, second);
        assert_eq!(attempts, [first, second]);
        attempts.clear();
        let error = try_room(vec![first, second], |addr| {
            attempts.push(addr);
            std::future::ready(Err::<(), _>(EngineError::State("untrusted reason".into())))
        })
        .await
        .unwrap_err();
        assert_eq!(attempts, [first]);
        assert_eq!(error, JOIN_FAILED);
        assert_ne!(failure(transport_error()), JOIN_FAILED);
        assert!(join_failure(EngineError::TeamJoin(TeamJoinError::Expired)).contains("expired"));
        let empty = try_room(Vec::new(), |_| std::future::ready(Ok(()))).await;
        assert_eq!(empty.unwrap_err(), MISSING_ROOM);
    }

    #[tokio::test]
    async fn host_can_leave_only_with_another_host_device_and_matching_epoch() {
        let tmp = tempfile::tempdir().unwrap();
        let host = fixture(tmp.path().join("multihost"), "Host fixture").await;
        let mut team = host
            .create_team_circle(CreateTeamCircleParams::default())
            .unwrap();
        let mut args =
            json!({"id":team.team_circle_id.to_hex(),"epoch": team.epoch,"dissolve":false});
        assert!(!can_leave_device(&team));
        assert!(handle(host.clone(), "leave", args.clone()).await.is_err());
        assert_eq!(host.list_team_circles().unwrap().len(), 1);
        let me = team.members.iter_mut().find(|m| m.is_self).unwrap();
        let mut other = me.devices[0].clone();
        other.is_self = false;
        other.device_id = DeviceId([8; 16]);
        me.devices.push(other);
        assert_eq!(directory(&team, true)["canLeaveDevice"], true);
        assert_eq!(leave_mode(&team, &args), Ok(false));
        args["dissolve"] = json!(true);
        assert_eq!(leave_mode(&team, &args), Ok(true));
        args["epoch"] = json!(team.epoch + 1);
        assert!(leave_mode(&team, &args).is_err());
        for op in ["policy", "sender"] {
            assert_eq!(
                handle(host.clone(), op, args.clone()).await.unwrap_err(),
                STALE
            );
        }
        host.shutdown();
    }

    #[test]
    fn hidden_room_exposes_no_names_or_endpoints() {
        let room = DiscoveredTeamRoom {
            team_circle_id: TeamCircleId([23; 16]),
            name: Some("hidden".into()),
            host_user_name: Some("secret".into()),
            monogram: Some("XX".into()),
            join_policy: TeamJoinPolicy::CodeOrQrOnly,
            stealth_mdns: true,
            endpoints: vec![],
            last_seen_ms: 0,
        };
        let view = room_view(&room);
        assert_eq!(view["nearby"], false);
        assert_eq!(view["host"], "");
        assert!(!view.to_string().contains("hidden"));
        assert!(view.get("endpoints").is_none());
    }

    async fn fixture(path: std::path::PathBuf, name: &str) -> Arc<UniSyncEngine> {
        let mut cfg = EngineConfig::default_for(path, name.into(), PlatformKind::Android);
        cfg.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.enable_clipboard_download_worker = false;
        UniSyncEngine::start(cfg).await.unwrap()
    }

    #[tokio::test]
    async fn mobile_host_can_create_the_first_circle_while_confirming_the_code() {
        let tmp = tempfile::tempdir().unwrap();
        let host = fixture(tmp.path().join("host"), "Host fixture").await;
        let peer = fixture(tmp.path().join("peer"), "Guest fixture").await;
        let choose = TeamCircleId([0; 16]);
        let pending = peer.request_team_nearby_join(choose, Some(host.local_quic_addr())).await.unwrap();
        let waiting = handle(peer.clone(), "state", json!({})).await.unwrap();
        assert_eq!(waiting["requests"][0]["peerDeviceId"], host.device_id().to_hex());
        assert!(waiting["lastJoinedRequest"].is_null());
        let incoming = host.pending_team_nearby_joins().pop().unwrap();
        let mut args = json!({
            "chooseCircle": true, "id": choose.to_hex(), "newCircleName": "Studio",
            "requestId": incoming.request_id, "approve": true, "code": "wrong"
        });
        assert!(handle(host.clone(), "respond", args.clone()).await.is_err());
        assert!(host.list_team_circles().unwrap().is_empty());
        args["code"] = json!(pending.verification_code);
        let result = handle(host.clone(), "respond", args.clone()).await.unwrap();
        let team = peer.list_team_circles().unwrap().pop().unwrap();
        assert_eq!(result["id"], team.team_circle_id.to_hex());
        assert_eq!(team.name, "Studio");
        assert_eq!(team.local_role, TeamRole::Member);
        assert_eq!(host.active_members().len(), 1);
        assert_eq!(peer.active_members().len(), 1);
        assert!(handle(host.clone(), "respond", args).await.is_err());
        assert_eq!(host.list_team_circles().unwrap().len(), 1);
        let late = json!({"requestId":pending.request_id});
        assert!(handle(peer.clone(), "cancelRequest", late).await.is_err());
        peer.shutdown();
        drop(peer);
        let peer = fixture(tmp.path().join("peer"), "Guest fixture").await;
        let state = handle(peer.clone(), "state", json!({})).await.unwrap();
        assert_eq!(state["lastJoinedRequest"], json!({
            "requestId":pending.request_id, "teamId":team.team_circle_id.to_hex()
        }));
        // The restarted device calls the host again by itself. Leaving over that
        // connection returns once the host has recorded it.
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while !peer.list_team_circles().unwrap()[0].members.iter()
                .flat_map(|m| &m.devices)
                .any(|d| d.device_id == host.device_id() && d.online)
            {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        }).await.unwrap();
        peer.leave_team_circle(team.team_circle_id, false).await.unwrap();
        let state = handle(peer.clone(), "state", json!({})).await.unwrap();
        assert!(state["lastJoinedRequest"].is_null());
        let tid = team.team_circle_id;
        // Somebody who left may return with a new code. A removal needs the host.
        assert!(!host.team_circles_registry().read().unwrap().get(&tid).unwrap().is_active_device(&peer.device_id()));
        let (code, _) = host.rotate_team_join_credentials(tid, 3600).unwrap();
        peer.join_team_circle_room_code(tid, host.local_quic_addr(), &code).await.unwrap();
        peer.shutdown();
        drop(peer);
        let peer = fixture(tmp.path().join("peer"), "Guest fixture").await;
        let state = handle(peer.clone(), "state", json!({})).await.unwrap();
        assert_eq!(state["teams"][0]["id"], tid.to_hex());
        assert!(state["lastJoinedRequest"].is_null());
        host.shutdown();
        peer.shutdown();
    }

    #[tokio::test]
    async fn device_requests_never_fall_back_to_room_or_personal_pairing() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = fixture(tmp.path().to_owned(), "Phone").await;
        let id = engine.device_id().to_hex();
        for args in [
            json!({"deviceId":id}),
            json!({"deviceId":id, "id":TeamCircleId([0;16]).to_hex()}),
            json!({"deviceId":"missing", "credential":"123456"}),
        ] {
            assert!(handle(engine.clone(), "nearby", args).await.is_err());
        }
        let state = handle(engine.clone(), "state", json!({})).await.unwrap();
        assert_eq!(state["nearbyDevices"], json!([]));
        assert_eq!(state["requests"], json!([]));
        assert_eq!(state["teams"], json!([]));
        assert_eq!(engine.active_members().len(), 1);
        engine.shutdown();
    }

    #[tokio::test]
    async fn nearby_approval_is_bound_to_the_live_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        let host = fixture(tmp.path().join("host"), "Host fixture").await;
        let peer = fixture(tmp.path().join("peer"), "Guest fixture").await;
        let t = host
            .create_team_circle(CreateTeamCircleParams::default())
            .unwrap();
        let peer_prompt = peer
            .request_team_nearby_join(t.team_circle_id, Some(host.local_quic_addr()))
            .await
            .unwrap();
        let host_prompt = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let mut team = host.list_team_circles().unwrap().remove(0);
                if let Some(p) = team.pending_join_requests.pop() {
                    break p;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(host_prompt.verification_code, peer_prompt.verification_code);
        assert_eq!(prompt(&host_prompt)["tiles"], prompt(&peer_prompt)["tiles"]);
        let mut args = json!({
            "id": t.team_circle_id.to_hex(), "requestId": host_prompt.request_id.to_string(),
            "approve": true, "code": "incorrect"
        });
        assert!(handle(host.clone(), "respond", args.clone()).await.is_err());
        args["code"] = json!(peer_prompt.verification_code);
        let response = handle(host.clone(), "respond", args.clone()).await.unwrap();
        assert_eq!(response["id"], t.team_circle_id.to_hex());
        assert!(handle(host.clone(), "respond", args).await.is_err());
        let joined = tokio::time::timeout(std::time::Duration::from_secs(6), async {
            loop {
                if let Some(team) = peer.list_team_circles().unwrap().pop() {
                    break team;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(joined.local_role, TeamRole::Member);
        handle(
            peer.clone(),
            "leave",
            json!({
                "id": joined.team_circle_id.to_hex(), "epoch": joined.epoch, "dissolve": false
            }),
        )
        .await
        .unwrap();
        assert!(peer.list_team_circles().unwrap().is_empty());
        peer.shutdown();
        host.shutdown();
    }

    #[tokio::test]
    async fn invite_lifecycle_and_membership_on_loopback() {
        let tmp = tempfile::tempdir().unwrap();
        let host = fixture(tmp.path().join("host"), "Host fixture").await;
        let peer = fixture(tmp.path().join("peer"), "Peer fixture").await;
        let created = handle(
            host.clone(),
            "create",
            json!({
                "name":"Fixture","monogram":"fx","ttl":"session","joinPolicy":"code_and_nearby",
                "stealth":true,"mesh":false
            }),
        )
        .await
        .unwrap();
        let list = handle(host.clone(), "list", json!({})).await.unwrap();
        assert_eq!(
            list,
            json!({"teams":[{
                "id":created["id"],"name":"Fixture","members":[{
                    "id":host.user_identity().user_id.to_hex(),"name":host.user_identity().display_name,
                    "devices":[{"id":host.device_id().to_hex(),"name":"Host fixture","online":true}]
                }]
            }]})
        );
        let first = handle(host.clone(), "invite", created.clone())
            .await
            .unwrap();
        handle(host.clone(), "rotate", created.clone())
            .await
            .unwrap();
        let fresh = handle(host.clone(), "invite", created.clone())
            .await
            .unwrap();
        assert_ne!(first["qr"], fresh["qr"]);
        let state = handle(host.clone(), "state", json!({})).await.unwrap();
        assert_eq!(state["teams"][0]["monogram"], "FX");
        assert!(state["teams"][0].get("qr").is_none());
        assert!(state["teams"][0].get("code").is_none());
        let joined = handle(peer.clone(), "join", json!({"credential":fresh["qr"]}))
            .await
            .unwrap();
        assert_eq!(joined, created);
        assert!(handle(peer.clone(), "invite", created.clone())
            .await
            .is_err());
        assert!(handle(peer.clone(), "rotate", created.clone())
            .await
            .is_err());
        let mut t = host.list_team_circles().unwrap().remove(0);
        // An unrelated person's device must not unlock the last Host device.
        assert!(!can_leave_device(&t));
        let teammate = t.members.iter().find(|m| !m.is_self).unwrap();
        assert!(can_manage(TeamRole::CoHost, teammate));
        assert!(!can_manage(
            TeamRole::CoHost,
            t.members.iter().find(|m| m.is_self).unwrap()
        ));
        handle(
            host.clone(),
            "sender",
            json!({"id":created["id"], "epoch":t.epoch,
            "userId":teammate.user_id.to_hex(), "trusted":true}),
        )
        .await
        .unwrap();
        assert!(host.list_team_circles().unwrap()[0]
            .members
            .iter()
            .any(|m| !m.is_self && m.auto_accept_sender));
        let mut args = json!({"id":created["id"],"epoch":t.epoch,"dissolve":true});
        assert!(handle(peer.clone(), "leave", args.clone()).await.is_err());
        args["policy"] = json!("auto_accept_under_10mb");
        handle(peer.clone(), "policy", args.clone()).await.unwrap();
        assert_eq!(
            peer.list_team_circles().unwrap()[0].auto_accept_policy,
            TeamAutoAcceptPolicy::AutoAcceptUnder10Mb
        );
        args["userId"] = json!(peer.user_identity().user_id.to_hex());
        args["scope"] = json!("device");
        assert!(revoke_target(&t, &args).is_err());
        args["deviceId"] = json!(host.device_id().to_hex());
        assert!(revoke_target(&t, &args).is_err());
        args["deviceId"] = json!(peer.device_id().to_hex());
        assert_eq!(revoke_target(&t, &args).unwrap().1, Some(peer.device_id()));
        args["scope"] = json!("person");
        assert!(revoke_target(&t, &args).is_err());
        args.as_object_mut().unwrap().remove("deviceId");
        assert!(revoke_target(&t, &args).unwrap().1.is_none());
        t.local_role = TeamRole::Member;
        assert!(revoke_target(&t, &args).is_err());
        t.local_role = TeamRole::Host;

        let request_id = Uuid::now_v7();
        t.pending_join_requests.push(TeamNearbyJoinPrompt {
            request_id,
            peer_device_id: peer.device_id(),
            team_circle_id: t.team_circle_id,
            user_id: UserId([1; 16]),
            display_name: "Fixture".into(),
            device_name: "Phone".into(),
            platform: PlatformKind::Ios,
            verification_code: "000 000".into(),
            motif_seed: "sensitive".into(),
            motif: derive_visual_verification_motif(&[0; 8]),
            requested_at_ms: 0,
            incoming: true,
        });
        let mut approval =
            json!({"requestId":request_id.to_string(),"approve":true,"code":"123 456"});
        assert!(decision(&t, &approval).is_err());
        approval["code"] = json!("000 000");
        assert_eq!(decision(&t, &approval).unwrap(), (request_id, true));
        assert!(!prompt(&t.pending_join_requests[0])
            .to_string()
            .contains("sensitive"));
        let tiles = &prompt(&t.pending_join_requests[0])["tiles"];
        assert_eq!(tiles[0]["background"], "#2FE39A");
        assert_eq!(tiles[1]["glyph"], "●");
        assert_eq!(tiles[2]["background"], "#FB9A65");
        assert_eq!(tiles[3]["glyph"], "╱");
        assert_eq!(tiles[0]["description"], "Tile 1: bright green, solid");
        t.join_policy = TeamJoinPolicy::CodeOrQrOnly;
        assert!(decision(&t, &approval).is_err());
        t.join_policy = TeamJoinPolicy::Locked;
        assert!(invite(&t).is_err());

        handle(host.clone(), "revoke", args.clone()).await.unwrap();
        assert!(handle(host.clone(), "leave", args.clone()).await.is_err());
        let after = host.list_team_circles().unwrap().remove(0);
        assert_eq!(after.members.len(), 1);
        args["epoch"] = json!(after.epoch);
        handle(host.clone(), "leave", args).await.unwrap();
        assert!(host.list_team_circles().unwrap().is_empty());
        peer.shutdown();
        host.shutdown();
    }
}
