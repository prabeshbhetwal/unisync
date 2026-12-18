//! Mobile Teams. Keep the shared recipient directory independent of host credentials.
use serde_json::{json, Value};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use unisync_core::{
    now_unix_ms, parse_team_qr_invite_at, CreateTeamCircleParams, DiscoveredTeamRoom, EngineError,
    TeamCircleStatus, TeamCircleView, TeamJoinError, TeamMemberUserView, TeamNearbyJoinPrompt,
    UniSyncEngine,
};
use unisync_protocol::{
    validate_team_monogram, validate_team_name, DeviceId, TeamAutoAcceptPolicy, TeamCircleId,
    TeamJoinPolicy, TeamRole, TeamTtlMode, UserId, TEAM_QR_URI_PREFIX,
};
use uuid::Uuid;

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
        EngineError::TeamJoin(TeamJoinError::RateLimited) => {
            "Too many attempts. Wait a minute before trying again."
        }
        EngineError::TeamJoin(TeamJoinError::Expired) => {
            "Invite expired. Ask the host for a new one."
        }
        EngineError::TeamJoin(TeamJoinError::JoinPolicyRejected) => {
            "This team does not allow that join method."
        }
        EngineError::TeamJoin(_) | EngineError::Network(_) | EngineError::Io(_) => JOIN_FAILED,
        EngineError::Storage(_) => "Couldn’t access local team data. Check available storage.",
        _ => "Couldn’t complete the Teams action. Refresh and try again.",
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
        stealth_mdns: flag(args, "stealth")?,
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
        "canInvite":can_invite(t)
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
            let glyph = ["", "●", "○", "╱"][(tile.shape as usize + i) % 4];
            let background = if tile.translucent {
                DEEP[tone]
            } else {
                BRIGHT[tone]
            };
            json!({"background":background,"lightInk":tile.translucent,"glyph":glyph})
        })
        .collect();
    json!({
        "id":p.request_id.to_string(), "teamId":p.team_circle_id.to_hex(), "incoming":p.incoming,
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

// Only dial addresses returned by the engine for the chosen room. Never take a
// socket address from a text field or fall through to a different selected room.
async fn join_room(
    engine: &Arc<UniSyncEngine>,
    room: &DiscoveredTeamRoom,
    code: &str,
) -> Result<TeamCircleView, String> {
    let mut last = None;
    for ep in &room.endpoints {
        let Ok(ip) = ep.ip.parse::<IpAddr>() else {
            continue;
        };
        let ip = ip.to_canonical();
        if ep.port == 0
            || ip.is_unspecified()
            || ip.is_loopback()
            || ip.is_multicast()
            || (ip.is_ipv6() && engine.local_quic_addr().is_ipv4())
        {
            continue;
        }
        let addr = SocketAddr::new(ip, ep.port);
        match engine
            .join_team_circle_room_code(room.team_circle_id, addr, code)
            .await
        {
            Ok(t) => return Ok(t),
            Err(e @ (EngineError::Network(_) | EngineError::Io(_))) => last = Some(failure(e)),
            Err(e) => return Err(failure(e)),
        }
    }
    Err(last.unwrap_or_else(|| MISSING_ROOM.into()))
}

pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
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
        let rooms: Vec<_> = engine
            .list_discovered_team_rooms()
            .into_iter()
            .filter(|r| r.join_policy != TeamJoinPolicy::Locked && !joined(r.team_circle_id))
            .collect();
        if op == "state" {
            return Ok(json!({
                "teams":teams.iter().map(|t| directory(t,true)).collect::<Vec<_>>(),
                "rooms":rooms.iter().map(room_view).collect::<Vec<_>>(),
                "requests":requests.iter().filter(|p| joined(p.team_circle_id) == p.incoming).map(prompt).collect::<Vec<_>>(),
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
            let p = engine
                .request_team_nearby_join(r.team_circle_id, None)
                .await
                .map_err(failure)?;
            return Ok(json!({"request":prompt(&p)}));
        }
        let input = string(&args, "credential")?;
        if input.len() > 8192 {
            return Err(INVALID.into());
        }
        let t = if input.starts_with(TEAM_QR_URI_PREFIX) {
            let qr = parse_team_qr_invite_at(input, now_unix_ms())
                .map_err(|_| "Invalid or expired team QR link.")?;
            if joined(qr.team_circle_id) {
                return Err("You’re already in this team.".into());
            }
            if selected.is_some_and(|id| id != qr.team_circle_id) {
                return Err("This QR link belongs to another room.".into());
            }
            engine.join_team_circle_qr(input).await.map_err(failure)?
        } else {
            let digits = code_digits(input)?;
            join_room(&engine, room()?, &digits).await?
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
            engine
                .rotate_team_join_credentials(id, 4 * 3600)
                .map_err(failure)?;
        }
        "respond" => {
            let (rid, approve) = decision(t, &args)?;
            engine
                .respond_team_nearby_join(rid, approve)
                .map_err(|_| "This join request has ended.")?;
        }
        "policy" => {
            let policy =
                TeamAutoAcceptPolicy::from_str_loose(string(&args, "policy")?).ok_or(INVALID)?;
            engine
                .set_team_auto_accept_policy(id, policy)
                .map_err(failure)?;
        }
        "sender" => {
            let m = member(t, &args)?;
            if m.is_self {
                return Err(INVALID.into());
            }
            let changed = engine
                .storage()
                .set_team_sender_auto_accept(id, m.user_id, flag(&args, "trusted")?)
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
            check_epoch(t, &args)?;
            let dissolve = flag(&args, "dissolve")?;
            if dissolve != (t.local_role == TeamRole::Host) {
                return Err(DENIED.into());
            }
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
        handle(host.clone(), "respond", args.clone()).await.unwrap();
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
