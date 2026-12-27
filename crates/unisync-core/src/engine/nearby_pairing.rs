//! Pairing approval. Nearby pairing runs over a direct LAN-only, mutually authenticated QUIC
//! connection and needs both people to approve after comparing a code. Joining with a PIN or QR
//! code uses the same prompt on the device that shows the code.

use super::{
    enumerate_ranked_endpoints, now_unix_ms, CircleManager, DeviceId, DeviceProfile, EngineError,
    EngineEvent, KeyStatus, PeerSendStream, QuicTransport, TransportTier, UniSyncEngine,
    WireMessage,
};
use crate::network::{
    is_unsupported_protocol, read_wire_message_within, MAX_UNPAIRED_FRAME_SIZE,
    NEARBY_PAIR_V1_ALPN,
};
use rand::{rngs::OsRng, RngCore};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use unisync_protocol::{
    is_valid_wire_device_name, EndpointAddr, NearbyPairingChallenge, NearbyPairingDevice,
    NearbyPairingHello, NearbyPairingMessage, PairingMode, PlatformKind, MAX_FRAME_SIZE,
};
use uuid::Uuid;

pub(super) const APPROVAL_WINDOW: Duration = Duration::from_secs(60);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(8);
const LAN_DIAL_TIMEOUT: Duration = Duration::from_secs(3);
const LAN_DIAL_STAGGER: Duration = Duration::from_millis(150);
/// How long a request keeps starting dials. Discovery reports a device one network adapter at a
/// time, so the first address can be one that this device cannot use.
const LAN_DIAL_WINDOW: Duration = Duration::from_secs(5);
const LAN_DIAL_RETRY: Duration = Duration::from_secs(1);
const LAN_DIAL_POLL: Duration = Duration::from_millis(200);
const MAX_LAN_DIALS: usize = 12;
const PEER_RATE_WINDOW: Duration = Duration::from_secs(60);
const PEER_MAX_ATTEMPTS_PER_WINDOW: u32 = 3;
const PEER_COOLDOWN_DURATION: Duration = Duration::from_secs(30);
/// Several devices can share one address, so an address gets more room than a device.
const ADDRESS_MAX_ATTEMPTS_PER_WINDOW: u32 = 6;
const MAX_TRACKED_RATE_PEERS: usize = 128;
/// A joining device reconnects between routes. Once it stays away this long, stop asking.
const JOINER_ABSENT_TIMEOUT: Duration = Duration::from_secs(12);
/// 0.12.x gives up on a joining attempt after two connections, and the second one lasts at least
/// 10 seconds. A device that reconnects gets its answer within that time.
const RECONNECTED_JOIN_WAIT: Duration = Duration::from_secs(8);
/// How long a device that was told to join again can do so with the same code and approval.
const JOIN_AGAIN_WINDOW: Duration = Duration::from_secs(180);
const JOIN_DECISION_RETENTION: Duration = Duration::from_secs(600);
/// Pairing connections being served at once, in total and from one address or iroh node.
const MAX_PAIRING_CONNECTIONS: usize = 32;
const MAX_PAIRING_CONNECTIONS_PER_SOURCE: usize = 4;
const UPDATE_THIS_DEVICE: &str =
    "Update UniSync on this device to pair with nearby devices, or pair with a PIN or QR code.";
const UPDATE_OTHER_DEVICE: &str = "The other device does not support this kind of nearby pairing. \
     Update UniSync on it, or pair with a PIN or QR code.";

const OTHER_DEVICE_LEFT: &str = "The other device cancelled or disconnected";

/// How the device in a pairing prompt reached this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PairingRoute {
    Nearby,
    Pin,
    Qr,
}

/// A pairing decision this device's user has to make. Nothing is shared or joined before it.
#[derive(Clone, Debug, Serialize)]
pub struct NearbyPairingPrompt {
    pub request_id: Uuid,
    pub device_name: String,
    pub platform: String,
    /// Six digits to compare on both screens. Empty for a PIN or QR code, which already
    /// authenticates both devices.
    pub verification_code: String,
    pub expires_at_ms: u64,
    /// True when the other device asked to pair with this one.
    pub incoming: bool,
    pub route: PairingRoute,
    /// This device's user approved, and the other device has not answered yet.
    pub approved: bool,
}

struct PendingPrompt {
    details: NearbyPairingPrompt,
    /// Takes the approval and, until the other device has answered, its withdrawal.
    response: Option<mpsc::UnboundedSender<bool>>,
}

struct PeerRateLimit {
    window_start: Instant,
    attempts: u32,
    blocked_until: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum RateKey {
    Device(DeviceId),
    Address(IpAddr),
}

/// Outcome of asking this device's user about a device that proved the PIN or QR secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JoinDecision {
    Approved,
    Denied,
    Expired,
    /// Nobody has answered yet, and the joining device is about to stop waiting. The question
    /// stays open for when it joins again.
    NotYet,
    Busy,
    /// This device's Circle is no longer the one its user was asked about.
    CircleChanged,
    /// The approval has already let the device in.
    Used,
}

impl JoinDecision {
    /// What the joining device is told, or `None` when it may join.
    pub(super) fn refusal(self) -> Option<&'static str> {
        Some(match self {
            Self::Approved => return None,
            Self::Denied => "The other device declined to pair.",
            Self::Expired => "The time to approve pairing on the other device ran out. Try again.",
            Self::NotYet => {
                "Nobody has approved this device yet. Approve it on the other device, then join \
                 again here with the code from that device."
            }
            Self::Busy => "The other device is already handling a pairing request. Try again.",
            Self::CircleChanged => {
                "The Circle on the other device changed during pairing. Show a new code there \
                 and try again."
            }
            Self::Used => {
                "This approval was already used. Show a new code on the other device to pair again."
            }
        })
    }
}

#[derive(Clone)]
pub(super) struct JoinApproval {
    device: DeviceId,
    decision: watch::Sender<Option<JoinDecision>>,
    /// Connections from the joining device that are currently waiting for the decision.
    waiting: Arc<AtomicUsize>,
    /// Number of the joining device's newest connection. The device has left the earlier ones,
    /// even if this device has not noticed yet, so they must not use up the approval.
    newest: watch::Sender<u64>,
    /// Number of the connection that holds this copy.
    number: u64,
    /// The device was told to join again, so its absence does not end the question.
    join_again: Arc<AtomicBool>,
    used: Arc<AtomicBool>,
    created: Instant,
    /// This device's Circle when its user was asked.
    circle: String,
}

impl JoinApproval {
    /// Why nobody can join on this question any more, if so.
    fn ended(&self, circle: &str) -> Option<JoinDecision> {
        let decision = *self.decision.borrow();
        match decision {
            None | Some(JoinDecision::Approved) if self.circle != circle => {
                Some(JoinDecision::CircleChanged)
            }
            None | Some(JoinDecision::Approved) => {
                (self.created.elapsed() >= JOIN_AGAIN_WINDOW).then_some(JoinDecision::Expired)
            }
            ended => ended,
        }
    }

    /// Whether `device` may continue with this question in a new session.
    fn continues_for(&self, device: DeviceId, circle: &str) -> bool {
        self.device == device
            && self.join_again.load(Ordering::Acquire)
            && !self.used.load(Ordering::Acquire)
            && self.ended(circle).is_none()
    }

    /// The decision as it stands when the device is about to be added to `circle`.
    pub(super) fn for_commit(&self, circle: &str) -> JoinDecision {
        if self.used.load(Ordering::Acquire) {
            return JoinDecision::Used;
        }
        if *self.newest.borrow() != self.number {
            return JoinDecision::NotYet;
        }
        let decision = *self.decision.borrow();
        self.ended(circle)
            .or(decision)
            .unwrap_or(JoinDecision::NotYet)
    }
}

/// The code a session was started with.
struct JoinCode {
    mode: PairingMode,
    secret: Vec<u8>,
    /// The device proved the code in this session.
    proved: bool,
    since: Instant,
}

struct Waiting(Arc<AtomicUsize>);

impl Waiting {
    fn new(count: Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PairingSource {
    Address(IpAddr),
    #[cfg_attr(not(feature = "iroh-transport"), allow(dead_code))]
    Node([u8; 32]),
}

impl PairingSource {
    pub(super) fn address(ip: IpAddr) -> Self {
        Self::Address(source_network(ip))
    }
}

/// One served pairing connection, released on drop.
pub(super) struct PairingSlot {
    slots: Arc<Mutex<HashMap<PairingSource, usize>>>,
    source: PairingSource,
}

impl Drop for PairingSlot {
    fn drop(&mut self) {
        let mut slots = self.slots.lock().expect("pairing slots");
        if let Some(count) = slots.get_mut(&self.source) {
            *count -= 1;
            if *count == 0 {
                slots.remove(&self.source);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct NearbyPairing {
    // Only one pairing request at a time, including between simultaneous initiators.
    gate: tokio::sync::Mutex<()>,
    prompt: Mutex<Option<PendingPrompt>>,
    rate_limits: Mutex<HashMap<RateKey, PeerRateLimit>>,
    joins: Mutex<HashMap<[u8; 16], JoinApproval>>,
    join_codes: Mutex<HashMap<[u8; 16], JoinCode>>,
    slots: Arc<Mutex<HashMap<PairingSource, usize>>>,
}

impl NearbyPairing {
    /// Reserves room to serve one pairing connection, or `None` when too many are open.
    pub(super) fn admit(&self, source: PairingSource) -> Option<PairingSlot> {
        let mut slots = self.slots.lock().expect("pairing slots");
        let from_source = slots.get(&source).copied().unwrap_or(0);
        if slots.values().sum::<usize>() >= MAX_PAIRING_CONNECTIONS
            || from_source >= MAX_PAIRING_CONNECTIONS_PER_SOURCE
        {
            return None;
        }
        slots.insert(source, from_source + 1);
        Some(PairingSlot {
            slots: self.slots.clone(),
            source,
        })
    }

    fn check_and_record_attempt(&self, peer_id: RateKey) -> Result<(), EngineError> {
        let now = Instant::now();
        let mut limits = self.rate_limits.lock().expect("nearby rate limit");
        limits.retain(|_, entry| {
            entry.blocked_until.is_some_and(|until| until > now)
                || now.saturating_duration_since(entry.window_start) < PEER_RATE_WINDOW
        });
        let max_attempts = match peer_id {
            RateKey::Device(_) => PEER_MAX_ATTEMPTS_PER_WINDOW,
            RateKey::Address(_) => ADDRESS_MAX_ATTEMPTS_PER_WINDOW,
        };
        // Device identities are free to create, so forget the oldest rather than refuse a new one.
        if !limits.contains_key(&peer_id) && limits.len() >= MAX_TRACKED_RATE_PEERS {
            let oldest = limits
                .iter()
                .filter(|(key, _)| matches!(key, RateKey::Device(_)))
                .min_by_key(|(_, entry)| entry.window_start)
                .map(|(key, _)| *key);
            match oldest {
                Some(oldest) => limits.remove(&oldest),
                None => {
                    return Err(pairing_error(
                        "Too many nearby pairing requests; please wait a moment and try again",
                    ))
                }
            };
        }
        let entry = limits.entry(peer_id).or_insert(PeerRateLimit {
            window_start: now,
            attempts: 0,
            blocked_until: None,
        });
        if entry.blocked_until.is_some_and(|until| until > now) {
            return Err(pairing_error(
                "Too many pairing requests from this device; please wait before retrying",
            ));
        }
        if now.saturating_duration_since(entry.window_start) >= PEER_RATE_WINDOW {
            entry.window_start = now;
            entry.attempts = 0;
            entry.blocked_until = None;
        }
        entry.attempts += 1;
        if entry.attempts > max_attempts {
            entry.blocked_until = Some(now + PEER_COOLDOWN_DURATION);
            return Err(pairing_error(
                "Too many pairing requests from this device; please wait before retrying",
            ));
        }
        Ok(())
    }

    pub(super) fn remember_join_code(
        &self,
        session_id: [u8; 16],
        mode: PairingMode,
        secret: Vec<u8>,
    ) {
        let mut codes = self.join_codes.lock().expect("join codes");
        codes.retain(|_, code| code.since.elapsed() < JOIN_AGAIN_WINDOW);
        codes.insert(
            session_id,
            JoinCode {
                mode,
                secret,
                proved: false,
                since: Instant::now(),
            },
        );
    }

    /// Takes the code `device` proved before it was told to join again, and ties `new_session` to
    /// the question asked then. That session can only end with the answer to that question. The
    /// device must prove the code once more before it can do this another time.
    pub(super) fn take_join_code(
        &self,
        new_session: [u8; 16],
        device: DeviceId,
        mode: PairingMode,
        circle: &str,
    ) -> Option<Vec<u8>> {
        let mut joins = self.joins.lock().expect("join approvals");
        let mut codes = self.join_codes.lock().expect("join codes");
        let (earlier, join) = joins.iter().find_map(|(session_id, join)| {
            let usable = codes
                .get(session_id)
                .is_some_and(|code| code.proved && code.mode == mode);
            (usable && join.continues_for(device, circle)).then(|| (*session_id, join.clone()))
        })?;
        let code = codes.remove(&earlier)?;
        joins.insert(new_session, join);
        Some(code.secret)
    }

    /// Retires the codes that devices could join again with, optionally only those of `mode`.
    pub(super) fn forget_join_codes(&self, mode: Option<PairingMode>) {
        self.join_codes
            .lock()
            .expect("join codes")
            .retain(|_, code| mode.is_some_and(|mode| mode != code.mode));
    }

    /// An approval admits a device once.
    pub(super) fn use_joins(&self, device: DeviceId) {
        let joins = self.joins.lock().expect("join approvals");
        let mut codes = self.join_codes.lock().expect("join codes");
        for (session_id, join) in joins.iter().filter(|(_, join)| join.device == device) {
            join.used.store(true, Ordering::Release);
            codes.remove(session_id);
        }
    }

    fn clear_rate_limit(&self, peer_id: RateKey) {
        self.rate_limits
            .lock()
            .expect("nearby rate limit")
            .remove(&peer_id);
    }
}

struct VisiblePrompt<'a>(&'a UniSyncEngine);

impl Drop for VisiblePrompt<'_> {
    fn drop(&mut self) {
        self.0
            .nearby_pairing
            .prompt
            .lock()
            .expect("pairing prompt")
            .take();
        let _ = self.0.events.send(EngineEvent::NearbyPairingChanged);
    }
}

impl UniSyncEngine {
    pub fn nearby_pairing_prompt(&self) -> Option<NearbyPairingPrompt> {
        self.nearby_pairing
            .prompt
            .lock()
            .expect("pairing prompt")
            .as_ref()
            .map(|prompt| prompt.details.clone())
    }

    /// Approves or declines the current request. While an approved nearby request still waits for
    /// the other device, `approve: false` cancels it.
    pub fn respond_to_nearby_pairing(
        &self,
        request_id: Uuid,
        approve: bool,
    ) -> Result<(), EngineError> {
        let mut state = self.nearby_pairing.prompt.lock().expect("pairing prompt");
        let prompt = state
            .as_mut()
            .filter(|prompt| prompt.details.request_id == request_id)
            .ok_or_else(|| pairing_error("This pairing request is no longer pending"))?;
        let sender = prompt
            .response
            .as_ref()
            .filter(|_| !(approve && prompt.details.approved))
            .ok_or_else(|| pairing_error("This pairing request is no longer pending"))?;
        sender
            .send(approve)
            .map_err(|_| pairing_error("This pairing request has expired"))?;
        prompt.details.approved = approve;
        if !approve {
            prompt.response = None;
        }
        drop(state);
        let _ = self.events.send(EngineEvent::NearbyPairingChanged);
        Ok(())
    }

    /// Asks this device's user whether the device that proved the code may join. Every connection
    /// carrying the same session shares one question and one answer, and so does a device that was
    /// told to join again. Call this under the sessions lock: the new connection replaces the
    /// device's earlier ones. Check the approval once more when adding the device.
    pub(super) fn register_join(
        self: &Arc<Self>,
        session_id: [u8; 16],
        mode: PairingMode,
        joining: &DeviceProfile,
    ) -> JoinApproval {
        let circle = super::membership_tag(self.circle.read().expect("circle lock").as_ref());
        let mut joins = self.nearby_pairing.joins.lock().expect("join approvals");
        joins.retain(|_, join| join.created.elapsed() < JOIN_DECISION_RETENTION);
        if let Some(code) = self
            .nearby_pairing
            .join_codes
            .lock()
            .expect("join codes")
            .get_mut(&session_id)
        {
            code.proved = true;
        }
        let asked = joins
            .get(&session_id)
            .filter(|join| join.device == joining.device_id)
            .or_else(|| {
                joins
                    .values()
                    .find(|join| join.continues_for(joining.device_id, &circle))
            })
            .cloned();
        let mut join = asked.unwrap_or_else(|| {
            let join = JoinApproval {
                device: joining.device_id,
                decision: watch::channel(None).0,
                waiting: Arc::new(AtomicUsize::new(0)),
                newest: watch::channel(0).0,
                number: 0,
                join_again: Arc::new(AtomicBool::new(false)),
                used: Arc::new(AtomicBool::new(false)),
                created: Instant::now(),
                circle,
            };
            let engine = self.clone();
            let question = join.clone();
            let device = (joining.device_name.clone(), joining.platform);
            tokio::spawn(async move {
                let answer = engine.ask_about_join(mode, device, &question).await;
                question.decision.send_replace(Some(answer));
            });
            join
        });
        join.newest.send_modify(|newest| {
            *newest += 1;
            join.number = *newest;
        });
        joins.insert(session_id, join.clone());
        join
    }

    /// Waits for the answer to the question that `join` was registered for.
    pub(super) async fn wait_for_approval(&self, join: &JoinApproval) -> JoinDecision {
        // Once the device was added, its own session still gets the reply kept for it.
        if !join.used.load(Ordering::Acquire) {
            let circle = super::membership_tag(self.circle.read().expect("circle lock").as_ref());
            if let Some(ended) = join.ended(&circle) {
                return ended;
            }
        }
        let wait = if join.number == 1 {
            APPROVAL_WINDOW + Duration::from_secs(5)
        } else {
            RECONNECTED_JOIN_WAIT
        };
        let _waiting = Waiting::new(join.waiting.clone());
        let mut newest = join.newest.subscribe();
        let mut decision = join.decision.subscribe();
        let answered = tokio::select! {
            biased;
            () = async { let _ = newest.wait_for(|newest| *newest != join.number).await; } => {
                return JoinDecision::NotYet;
            }
            answered = async {
                timeout(wait, decision.wait_for(Option::is_some)).await.is_ok()
            } => answered,
        };
        let answer = *join.decision.borrow();
        if !answered && answer.is_none() {
            join.join_again.store(true, Ordering::Release);
        }
        answer.unwrap_or(JoinDecision::NotYet)
    }

    async fn ask_about_join(
        self: Arc<Self>,
        mode: PairingMode,
        (device_name, platform): (String, PlatformKind),
        join: &JoinApproval,
    ) -> JoinDecision {
        let Ok(_gate) = self.nearby_pairing.gate.try_lock() else {
            return JoinDecision::Busy;
        };
        if !is_valid_wire_device_name(&device_name) {
            return JoinDecision::Denied;
        }
        let (response, mut answer) = mpsc::unbounded_channel();
        let _prompt = self.show_pairing_prompt(
            NearbyPairingPrompt {
                request_id: Uuid::new_v4(),
                device_name,
                platform: platform.display_name().to_string(),
                verification_code: String::new(),
                expires_at_ms: now_unix_ms() + APPROVAL_WINDOW.as_millis() as u64,
                incoming: true,
                route: match mode {
                    PairingMode::Pin6 => PairingRoute::Pin,
                    PairingMode::QrSecret => PairingRoute::Qr,
                },
                approved: false,
            },
            response,
        );
        let expires = Instant::now() + APPROVAL_WINDOW;
        let mut last_seen = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        loop {
            tokio::select! {
                answer = answer.recv() => return match answer {
                    Some(true) => JoinDecision::Approved,
                    Some(false) => JoinDecision::Denied,
                    None => JoinDecision::Expired,
                },
                _ = tick.tick() => {
                    if join.waiting.load(Ordering::Acquire) > 0
                        || join.join_again.load(Ordering::Acquire)
                    {
                        last_seen = Instant::now();
                    }
                    if Instant::now() >= expires || last_seen.elapsed() >= JOINER_ABSENT_TIMEOUT {
                        return JoinDecision::Expired;
                    }
                }
            }
        }
    }

    /// Request approval on a currently discovered device. The selected advertisement is a hint;
    /// the connection must prove possession of the corresponding device identity before use.
    pub async fn request_nearby_pairing(
        self: &Arc<Self>,
        peer_id: DeviceId,
    ) -> Result<DeviceProfile, EngineError> {
        let _gate = self
            .nearby_pairing
            .gate
            .try_lock()
            .map_err(|_| pairing_error("Another pairing request is already in progress"))?;
        let discovered = self
            .discovered_peers()
            .into_iter()
            .find(|peer| peer.device_id == peer_id && peer.supports_nearby_pairing)
            .ok_or_else(|| {
                pairing_error("This nearby device is unavailable for approval pairing")
            })?;
        // Only reject as already paired if the peer is actively connected; if a previous
        // commit dropped before the peer received the circle snapshot, allow re-delivery!
        if self.member_profile(peer_id).is_ok() && self.online(peer_id).await {
            return Err(pairing_error("This device is already paired"));
        }

        let (addr, conn) = self.dial_nearby(&discovered).await?;
        let (mut send, mut recv) = open_stream(&conn).await?;
        let local = self.nearby_pairing_device()?;
        let mut nonce = [0u8; 32];
        OsRng.fill_bytes(&mut nonce);
        write(
            &mut send,
            NearbyPairingMessage::Hello(NearbyPairingHello {
                device_name: local.profile.device_name.clone(),
                platform: local.profile.platform,
                has_other_members: local.has_other_members,
                commitment: nonce_commitment(self.device_id(), &nonce),
            }),
        )
        .await?;
        let NearbyPairingMessage::Challenge(challenge) = read(&mut recv, EXCHANGE_TIMEOUT).await?
        else {
            return Err(pairing_error(
                "The device did not accept the pairing request",
            ));
        };
        if QuicTransport::peer_identity_from_connection(&conn).map(|(_, id)| id) != Some(peer_id) {
            return Err(pairing_error(
                "The pairing request does not match the authenticated device",
            ));
        }
        write(&mut send, NearbyPairingMessage::Reveal(nonce)).await?;
        let code =
            verification_code(&conn, self.device_id(), peer_id, &nonce, &challenge.nonce)?;
        let intro = (challenge.device_name, challenge.platform);
        let remote = self
            .confirm_on_both_devices(&conn, &mut send, &mut recv, &local, intro, code, false)
            .await?;
        let requester_owns_circle = circle_owner(&local, &remote)?;

        let profile = remote.profile.clone();
        if requester_owns_circle {
            self.send_nearby_circle(&mut send, &mut recv, &local, &remote, Some(addr))
                .await?;
        } else {
            self.receive_nearby_circle(&mut send, &mut recv, &local, &remote, Some(addr))
                .await?;
        }
        Ok(profile)
    }

    /// Shows the code, then waits until this device's user has approved and the other device has
    /// sent its own approval. Neither circle can change before both have happened.
    #[allow(clippy::too_many_arguments)]
    async fn confirm_on_both_devices(
        &self,
        conn: &quinn::Connection,
        send: &mut PeerSendStream,
        recv: &mut quinn::RecvStream,
        local: &NearbyPairingDevice,
        (device_name, platform): (String, PlatformKind),
        verification_code: String,
        incoming: bool,
    ) -> Result<NearbyPairingDevice, EngineError> {
        if !is_valid_wire_device_name(&device_name) {
            return Err(pairing_error("The other device sent an invalid name"));
        }
        let (response, mut answer) = mpsc::unbounded_channel();
        let _prompt = self.show_pairing_prompt(
            NearbyPairingPrompt {
                request_id: Uuid::new_v4(),
                device_name: device_name.clone(),
                platform: platform.display_name().to_string(),
                verification_code,
                expires_at_ms: now_unix_ms() + APPROVAL_WINDOW.as_millis() as u64,
                incoming,
                route: PairingRoute::Nearby,
                approved: false,
            },
            response,
        );
        let approved_here = AtomicBool::new(false);
        let (confirmed, mut confirmation) = mpsc::unbounded_channel();
        // Ends only when the other device does not go through with it.
        let refusal = async {
            let wait = APPROVAL_WINDOW + EXCHANGE_TIMEOUT;
            match read(recv, wait).await {
                Ok(NearbyPairingMessage::Confirmed(device)) => {
                    let _ = confirmed.send(device);
                }
                Ok(_) => return pairing_error("The device did not approve the pairing request"),
                Err(error) => return cancelled_unless_explained(error),
            }
            // The other device sends its Circle only after our approval, and that is not read
            // here. Before our approval, anything more it sends is a cancellation.
            if approved_here.load(Ordering::Acquire) {
                return std::future::pending().await;
            }
            cancellation(recv, wait).await
        };
        let expiry = sleep(APPROVAL_WINDOW);
        tokio::pin!(refusal, expiry);
        let mut approved = false;
        let mut remote = None;
        // A cancellation that has arrived counts before an approval given here.
        while !approved || remote.is_none() {
            tokio::select! {
                biased;
                error = &mut refusal => return Err(error),
                Some(device) = confirmation.recv(), if remote.is_none() => remote = Some(device),
                _ = conn.closed() => return Err(pairing_error(OTHER_DEVICE_LEFT)),
                answer = answer.recv() => match answer {
                    Some(true) if !approved => {
                        approved_here.store(true, Ordering::Release);
                        write(send, NearbyPairingMessage::Confirmed(local.clone())).await?;
                        approved = true;
                    }
                    Some(true) => {}
                    Some(false) if !approved => {
                        return Err(pairing_error("Pairing request was denied"));
                    }
                    _ => return Err(pairing_error("Pairing request was cancelled")),
                },
                _ = &mut expiry => return Err(pairing_error("Pairing request expired")),
            }
        }
        let remote = remote.expect("loop ends once the other device confirmed");
        verify_device(conn, &remote, None)?;
        if remote.profile.device_name != device_name || remote.profile.platform != platform {
            return Err(pairing_error(
                "The other device changed its name during pairing. Try again.",
            ));
        }
        Ok(remote)
    }

    pub(super) async fn serve_nearby_pairing(self: &Arc<Self>, conn: quinn::Connection) {
        if !on_lan(
            conn.remote_address().ip(),
            conn.local_ip(),
            self.local_quic_addr(),
        ) {
            tracing::debug!(remote = %conn.remote_address(), local = ?conn.local_ip(), "Rejected nearby pairing from outside the LAN");
            return;
        }
        let Some(_slot) = self
            .nearby_pairing
            .admit(PairingSource::address(conn.remote_address().ip()))
        else {
            return;
        };
        let Ok(Ok((send, mut recv))) = timeout(EXCHANGE_TIMEOUT, conn.accept_bi()).await else {
            return;
        };
        let mut send = PeerSendStream::Quic(send);
        let outcome = if QuicTransport::negotiated_alpn(&conn).as_deref()
            == Some(NEARBY_PAIR_V1_ALPN)
        {
            Err(pairing_error(UPDATE_THIS_DEVICE))
        } else {
            self.answer_nearby(&conn, &mut send, &mut recv).await
        };
        if let Err(error) = outcome {
            tracing::debug!(%error, "Nearby pairing did not complete");
            let reason = match error {
                EngineError::State(reason) => reason,
                _ => "The other device could not complete pairing".to_string(),
            };
            let _ = write(&mut send, NearbyPairingMessage::Rejected(reason)).await;
            super::finish_and_drain(&mut send, Duration::from_secs(1)).await;
        }
    }

    async fn answer_nearby(
        self: &Arc<Self>,
        conn: &quinn::Connection,
        send: &mut PeerSendStream,
        recv: &mut quinn::RecvStream,
    ) -> Result<(), EngineError> {
        let NearbyPairingMessage::Hello(hello) = read(recv, EXCHANGE_TIMEOUT).await? else {
            return Err(pairing_error("Invalid pairing request"));
        };
        let Some((_, peer_id)) = QuicTransport::peer_identity_from_connection(conn) else {
            return Err(pairing_error("Invalid pairing request"));
        };
        let device_key = RateKey::Device(peer_id);
        let address_key = RateKey::Address(source_network(conn.remote_address().ip()));
        self.nearby_pairing.check_and_record_attempt(address_key)?;
        self.nearby_pairing.check_and_record_attempt(device_key)?;
        let _gate =
            self.nearby_pairing.gate.try_lock().map_err(|_| {
                pairing_error("The other device is already handling a pairing request")
            })?;
        let local = self.nearby_pairing_device()?;
        if hello.has_other_members && local.has_other_members {
            return Err(both_have_circles());
        }
        // The requester is bound to its nonce before it learns ours, so neither side, nor
        // anything between them, can choose the resulting code.
        let mut nonce = [0u8; 32];
        OsRng.fill_bytes(&mut nonce);
        write(
            send,
            NearbyPairingMessage::Challenge(NearbyPairingChallenge {
                device_name: local.profile.device_name.clone(),
                platform: local.profile.platform,
                nonce,
            }),
        )
        .await?;
        let NearbyPairingMessage::Reveal(their_nonce) = read(recv, EXCHANGE_TIMEOUT).await? else {
            return Err(pairing_error("Invalid pairing request"));
        };
        if nonce_commitment(peer_id, &their_nonce) != hello.commitment {
            return Err(pairing_error("Could not verify the pairing connection"));
        }
        let code = verification_code(conn, peer_id, self.device_id(), &their_nonce, &nonce)?;
        let intro = (hello.device_name, hello.platform);
        let remote = self
            .confirm_on_both_devices(conn, send, recv, &local, intro, code, true)
            .await?;
        self.nearby_pairing.clear_rate_limit(device_key);
        self.nearby_pairing.clear_rate_limit(address_key);
        let requester_owns_circle = circle_owner(&remote, &local)?;
        // The connecting source port is not necessarily the trusted service's advertised port.
        // Let the initiator establish live sync; normal discovery can also resolve the peer.
        if requester_owns_circle {
            self.receive_nearby_circle(send, recv, &local, &remote, None)
                .await
        } else {
            self.send_nearby_circle(send, recv, &local, &remote, None)
                .await
        }
    }

    /// Dials every current LAN address of `peer`, including ones discovered while this runs, until
    /// one answers as that device or [`LAN_DIAL_WINDOW`] has passed. An address that turns out to
    /// be of no use, whatever the reason, does not end the search.
    async fn dial_nearby(
        self: &Arc<Self>,
        peer: &super::DiscoveredPeer,
    ) -> Result<(SocketAddr, quinn::Connection), EngineError> {
        let expected = peer.device_id;
        let deadline = Instant::now() + LAN_DIAL_WINDOW;
        // A stale Wi-Fi or Ethernet route should not delay a usable address on the other interface.
        // Only the winning connection opens the request stream and prompts the receiver.
        let mut attempts = JoinSet::new();
        let mut plan = LanDialPlan::default();
        let mut outdated = false;
        loop {
            let now = Instant::now();
            if now < deadline {
                let due = plan.next(&self.nearby_lan_addresses(peer), now);
                for (index, address) in due.into_iter().enumerate() {
                    let engine = self.clone();
                    attempts.spawn(async move {
                        sleep(LAN_DIAL_STAGGER * index as u32).await;
                        (address, engine.dial_nearby_address(address, expected).await)
                    });
                }
            } else if attempts.is_empty() {
                break;
            }
            tokio::select! {
                Some(attempt) = attempts.join_next(), if !attempts.is_empty() => match attempt {
                    Ok((address, Ok(conn))) => return Ok((address, conn)),
                    Ok((address, Err(failure))) => {
                        outdated |= failure == DialFailure::Outdated;
                        let retry = failure == DialFailure::Unreachable;
                        plan.failed(address, retry.then(|| Instant::now() + LAN_DIAL_RETRY));
                    }
                    Err(_) => {}
                },
                _ = sleep(LAN_DIAL_POLL) => {}
            }
        }
        if outdated {
            return Err(pairing_error(UPDATE_OTHER_DEVICE));
        }
        self.verify_discovered_peer(expected);
        Err(pairing_error(
            "Could not reach this device on the local network. Try pairing with a PIN or QR code.",
        ))
    }

    async fn dial_nearby_address(
        &self,
        address: SocketAddr,
        expected: DeviceId,
    ) -> Result<quinn::Connection, DialFailure> {
        let dial = self.quic.connect_for_nearby_pairing(address);
        match timeout(LAN_DIAL_TIMEOUT, dial).await {
            Ok(Ok(conn)) => {
                if QuicTransport::peer_identity_from_connection(&conn)
                    .is_some_and(|(_, id)| id == expected)
                {
                    return Ok(conn);
                }
                conn.close(1u32.into(), b"nearby pairing identity mismatch");
                Err(DialFailure::OtherDevice)
            }
            Ok(Err(error)) => {
                tracing::debug!(%address, %error, "Nearby pairing dial failed");
                Err(if is_unsupported_protocol(&error) {
                    DialFailure::Outdated
                } else {
                    DialFailure::Unreachable
                })
            }
            Err(_) => {
                tracing::debug!(%address, "Nearby pairing dial timed out");
                Err(DialFailure::Unreachable)
            }
        }
    }

    /// The addresses in `peer` and any discovered since, limited to those on a network this
    /// device is on right now.
    fn nearby_lan_addresses(&self, peer: &super::DiscoveredPeer) -> Vec<SocketAddr> {
        let current = self
            .discovered_peers()
            .into_iter()
            .find(|current| current.device_id == peer.device_id);
        let bound = self.local_quic_addr();
        let networks = enumerate_ranked_endpoints(bound.port());
        let mut addresses = Vec::new();
        for endpoint in peer
            .endpoints
            .iter()
            .chain(current.iter().flat_map(|current| &current.endpoints))
        {
            let Ok(ip) = endpoint.ip.parse() else {
                continue;
            };
            let address = SocketAddr::new(ip, endpoint.port);
            if self.dialable(&address)
                && on_networks(ip, None, bound, &networks)
                && !addresses.contains(&address)
            {
                addresses.push(address);
            }
        }
        addresses
    }

    fn nearby_pairing_device(&self) -> Result<NearbyPairingDevice, EngineError> {
        let profile = self.local_profile();
        let circle = self.circle.read().expect("circle lock");
        let circle = circle
            .as_ref()
            .ok_or_else(|| pairing_error("No active Device Circle"))?;
        Ok(NearbyPairingDevice {
            profile,
            circle_id: circle.circle_id(),
            has_other_members: circle.active_members().len() > 1,
        })
    }

    fn show_pairing_prompt(
        &self,
        details: NearbyPairingPrompt,
        response: mpsc::UnboundedSender<bool>,
    ) -> VisiblePrompt<'_> {
        *self.nearby_pairing.prompt.lock().expect("pairing prompt") = Some(PendingPrompt {
            details,
            response: Some(response),
        });
        let _ = self.events.send(EngineEvent::NearbyPairingChanged);
        VisiblePrompt(self)
    }

    async fn send_nearby_circle(
        self: &Arc<Self>,
        send: &mut PeerSendStream,
        recv: &mut quinn::RecvStream,
        local: &NearbyPairingDevice,
        remote: &NearbyPairingDevice,
        address: Option<SocketAddr>,
    ) -> Result<(), EngineError> {
        // The other device waits for our Circle now, so anything it sent means it cancelled.
        tokio::select! {
            biased;
            error = cancellation(recv, EXCHANGE_TIMEOUT) => return Err(error),
            _ = std::future::ready(()) => {}
        }
        let (snapshot, minted_epoch) = {
            let mut circle = self.circle.write().expect("circle lock");
            let current = current_circle(&mut circle, local)?;
            if current.key_status() == KeyStatus::Stale {
                return Err(pairing_error(
                    "Sync the current Device Circle before adding another device",
                ));
            }
            let mut minted = false;
            if !current.is_active_member(&remote.profile.device_id) {
                if !local.has_other_members && current.active_members().len() != 1 {
                    return Err(pairing_error(
                        "The Device Circle changed during pairing. Try again.",
                    ));
                }
                let mut next = current.clone();
                self.connectivity
                    .validate_profile(&self.storage, current, self.device_id(), &remote.profile)
                    .map_err(pairing_error)?;
                self.reconcile_team_identity(current)?;
                next.add_member(&self.identity, remote.profile.clone())?;
                self.storage.save_circle_snapshot(next.snapshot())?;
                *current = next;
                minted = true;
            }
            (current.snapshot().clone(), minted)
        };
        let epoch = snapshot.latest_epoch.clone();
        let sent = async {
            write(send, NearbyPairingMessage::Circle(Box::new(snapshot))).await?;
            match read(recv, EXCHANGE_TIMEOUT).await? {
                NearbyPairingMessage::Joined => Ok(()),
                _ => Err(pairing_error("The other device did not confirm pairing")),
            }
        }
        .await;
        if minted_epoch {
            let _ = timeout(
                EXCHANGE_TIMEOUT,
                self.broadcast_wire_message(&WireMessage::CircleUpdate(epoch.clone()), false),
            )
            .await;
            let _ = self.events.send(EngineEvent::CircleUpdated {
                circle_id: epoch.body.circle_id,
                epoch: epoch.body.epoch,
                member_count: epoch.body.members.len(),
            });
        }
        sent?;
        if let Some(address) = address {
            self.remember_pairing_address(epoch.body.circle_id, remote.profile.device_id, address);
            let _ = timeout(
                Duration::from_secs(2),
                self.ensure_connected(remote.profile.device_id),
            )
            .await;
        }
        let _ = self.events.send(EngineEvent::PairingCompleted {
            peer: remote.profile.clone(),
            circle_id: epoch.body.circle_id,
            epoch: epoch.body.epoch,
        });
        Ok(())
    }

    async fn receive_nearby_circle(
        self: &Arc<Self>,
        send: &mut PeerSendStream,
        recv: &mut quinn::RecvStream,
        local: &NearbyPairingDevice,
        remote: &NearbyPairingDevice,
        address: Option<SocketAddr>,
    ) -> Result<(), EngineError> {
        let NearbyPairingMessage::Circle(snapshot) =
            read_within(recv, EXCHANGE_TIMEOUT, MAX_FRAME_SIZE).await?
        else {
            return Err(pairing_error(
                "The other device did not provide its Device Circle",
            ));
        };
        let joined = CircleManager::from_verified_snapshot(*snapshot)?;
        if joined.circle_id() != remote.circle_id
            || joined.key_status() == KeyStatus::Stale
            || !matches_member(&joined, &remote.profile)
            || !matches_member(&joined, &local.profile)
            || (!remote.has_other_members && joined.active_members().len() != 2)
        {
            return Err(pairing_error(
                "The approved device does not match the signed Device Circle",
            ));
        }
        let circle_id = joined.circle_id();
        let epoch = joined.current_epoch();
        let member_count = joined.active_members().len();
        {
            let mut circle = self.circle.write().expect("circle lock");
            let current = current_circle(&mut circle, local)?;
            if current.active_members().len() != 1 {
                return Err(pairing_error(
                    "This device already belongs to another Device Circle",
                ));
            }
            self.reconcile_team_identity(current)?;
            self.storage.save_circle_snapshot(joined.snapshot())?;
            *current = joined;
        }
        *self.pending_pairing.lock().expect("pairing lock") = None;
        self.enforce_live_membership().await;
        let _ = self.events.send(EngineEvent::CircleUpdated {
            circle_id,
            epoch,
            member_count,
        });
        let _ = self.events.send(EngineEvent::PairingCompleted {
            peer: remote.profile.clone(),
            circle_id,
            epoch,
        });
        write(send, NearbyPairingMessage::Joined).await?;
        super::finish_and_drain(send, Duration::from_secs(1)).await;
        if let Some(address) = address {
            self.remember_pairing_address(circle_id, remote.profile.device_id, address);
            let _ = timeout(
                Duration::from_secs(2),
                self.ensure_connected(remote.profile.device_id),
            )
            .await;
        }
        Ok(())
    }
}

async fn open_stream(
    conn: &quinn::Connection,
) -> Result<(PeerSendStream, quinn::RecvStream), EngineError> {
    let (send, recv) = timeout(EXCHANGE_TIMEOUT, conn.open_bi())
        .await
        .map_err(|_| pairing_error("Opening the pairing connection timed out"))?
        .map_err(|error| pairing_error(error.to_string()))?;
    Ok((PeerSendStream::Quic(send), recv))
}

async fn write(send: &mut PeerSendStream, msg: NearbyPairingMessage) -> Result<(), EngineError> {
    timeout(
        EXCHANGE_TIMEOUT,
        send.write_wire(&WireMessage::NearbyPairing(Box::new(msg))),
    )
    .await
    .map_err(|_| pairing_error("Sending the pairing request timed out"))??;
    Ok(())
}

async fn read(
    recv: &mut quinn::RecvStream,
    wait: Duration,
) -> Result<NearbyPairingMessage, EngineError> {
    read_within(recv, wait, MAX_UNPAIRED_FRAME_SIZE).await
}

async fn read_within(
    recv: &mut quinn::RecvStream,
    wait: Duration,
    max_frame: usize,
) -> Result<NearbyPairingMessage, EngineError> {
    let Some(WireMessage::NearbyPairing(message)) =
        timeout(wait, read_wire_message_within(recv, max_frame))
            .await
            .map_err(|_| pairing_error("Pairing request timed out"))??
    else {
        return Err(pairing_error(
            "The pairing connection closed or returned an invalid response",
        ));
    };
    match *message {
        NearbyPairingMessage::Rejected(reason) => {
            Err(pairing_error(super::readable_peer_reason(&reason)))
        }
        message => Ok(message),
    }
}

/// Waits for the other device to cancel, at a point where it has nothing else to send.
async fn cancellation(recv: &mut quinn::RecvStream, wait: Duration) -> EngineError {
    match read(recv, wait).await {
        Ok(_) => pairing_error(OTHER_DEVICE_LEFT),
        Err(error) => cancelled_unless_explained(error),
    }
}

fn cancelled_unless_explained(error: EngineError) -> EngineError {
    match error {
        EngineError::State(_) => error,
        _ => pairing_error(OTHER_DEVICE_LEFT),
    }
}

fn pairing_error(message: impl Into<String>) -> EngineError {
    EngineError::State(message.into())
}

fn both_have_circles() -> EngineError {
    pairing_error("Both devices already belong to different shared Device Circles")
}

fn nonce_commitment(requester: DeviceId, nonce: &[u8; 32]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"unisync-nearby-pairing-commitment-v2");
    hash.update(requester.0);
    hash.update(nonce);
    hash.finalize().into()
}

/// Six digits bound to this TLS connection, both device identities and both nonces.
fn verification_code(
    conn: &quinn::Connection,
    requester: DeviceId,
    approver: DeviceId,
    requester_nonce: &[u8; 32],
    approver_nonce: &[u8; 32],
) -> Result<String, EngineError> {
    let mut exported = [0u8; 32];
    conn.export_keying_material(&mut exported, b"unisync-nearby-pairing-verification-v2", b"")
        .map_err(|_| pairing_error("Could not verify the pairing connection"))?;
    let mut hash = Sha256::new();
    hash.update(b"unisync-nearby-pairing-code-v2");
    hash.update(exported);
    hash.update(requester.0);
    hash.update(approver.0);
    hash.update(requester_nonce);
    hash.update(approver_nonce);
    let digest = hash.finalize();
    let value = u64::from_be_bytes(digest[..8].try_into().expect("eight bytes"));
    Ok(format!("{:06}", value % 1_000_000))
}

/// One home or office usually holds a whole IPv6 /64, so count it as one source.
fn source_network(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) if !v6.is_loopback() => {
            IpAddr::V6(Ipv6Addr::from(u128::from(v6) & !(u128::from(u64::MAX))))
        }
        other => other,
    }
}

fn verify_device(
    conn: &quinn::Connection,
    device: &NearbyPairingDevice,
    expected: Option<DeviceId>,
) -> Result<(), EngineError> {
    let profile = &device.profile;
    if QuicTransport::peer_identity_from_connection(conn)
        != Some((profile.ed25519_pub, profile.device_id))
        || expected.is_some_and(|id| id != profile.device_id)
        || profile.device_name.is_empty()
        || profile.device_name.len() > 256
        || profile.device_name.chars().any(char::is_control)
    {
        return Err(pairing_error(
            "The pairing request does not match the authenticated device",
        ));
    }
    Ok(())
}

fn matches_member(circle: &CircleManager, profile: &DeviceProfile) -> bool {
    circle
        .find_member(&profile.device_id)
        .is_some_and(|member| {
            member.ed25519_pub == profile.ed25519_pub && member.x25519_pub == profile.x25519_pub
        })
}

/// Preserve whichever device already has a circle with other members. When both are solo,
/// the approving device owns the new shared circle.
fn circle_owner(
    requester: &NearbyPairingDevice,
    approver: &NearbyPairingDevice,
) -> Result<bool, EngineError> {
    if requester.profile.device_id == approver.profile.device_id
        || requester.circle_id == approver.circle_id
    {
        return Err(pairing_error("These devices already share a Device Circle"));
    }
    if requester.has_other_members && approver.has_other_members {
        return Err(both_have_circles());
    }
    Ok(requester.has_other_members)
}

fn current_circle<'a>(
    current: &'a mut Option<CircleManager>,
    expected: &NearbyPairingDevice,
) -> Result<&'a mut CircleManager, EngineError> {
    current
        .as_mut()
        .filter(|circle| {
            circle.circle_id() == expected.circle_id && matches_member(circle, &expected.profile)
        })
        .ok_or_else(|| pairing_error("The Device Circle changed during pairing. Try again."))
}

#[derive(Debug, PartialEq, Eq)]
enum DialFailure {
    Unreachable,
    /// The device answered but has no nearby pairing version in common with this one.
    Outdated,
    /// A different device answered.
    OtherDevice,
}

/// Decides which addresses to dial next while one nearby request looks for its device.
#[derive(Default)]
struct LanDialPlan {
    /// When a dialed address may be tried again. `None` while it is being dialed, or if it
    /// belongs to another device.
    retry_at: HashMap<SocketAddr, Option<Instant>>,
    active: usize,
}

impl LanDialPlan {
    fn next(&mut self, current: &[SocketAddr], now: Instant) -> Vec<SocketAddr> {
        let mut due = Vec::new();
        for address in current {
            if self.active >= MAX_LAN_DIALS {
                break;
            }
            let ready = self
                .retry_at
                .get(address)
                .is_none_or(|retry| retry.is_some_and(|at| at <= now));
            if ready {
                self.retry_at.insert(*address, None);
                self.active += 1;
                due.push(*address);
            }
        }
        due
    }

    fn failed(&mut self, address: SocketAddr, retry_at: Option<Instant>) {
        self.active = self.active.saturating_sub(1);
        self.retry_at.insert(address, retry_at);
    }
}

fn on_lan(remote: IpAddr, local: Option<IpAddr>, bound: SocketAddr) -> bool {
    on_networks(remote, local, bound, &enumerate_ranked_endpoints(bound.port()))
}

/// Whether `remote` is on one of this device's own LAN `networks`.
fn on_networks(
    remote: IpAddr,
    local: Option<IpAddr>,
    bound: SocketAddr,
    networks: &[EndpointAddr],
) -> bool {
    let remote = remote.to_canonical();
    if remote.is_loopback() {
        return bound.ip().is_loopback();
    }
    if remote.is_unspecified() || remote.is_multicast() {
        return false;
    }
    if super::connectivity::route_tier(remote) != TransportTier::Lan {
        return false;
    }
    networks
        .iter()
        .any(|endpoint| {
            let Ok(ip) = endpoint.ip.parse::<IpAddr>() else {
                return false;
            };
            endpoint.tier == TransportTier::Lan
                && local.is_none_or(|received| received.to_canonical() == ip)
                && same_prefix(remote, ip, endpoint.prefix_len)
        })
}

fn same_prefix(remote: IpAddr, local: IpAddr, prefix: u8) -> bool {
    match (remote, local, prefix) {
        (IpAddr::V4(a), IpAddr::V4(b), 1..=32) => {
            u32::from(a) >> (32 - prefix) == u32::from(b) >> (32 - prefix)
        }
        (IpAddr::V6(a), IpAddr::V6(b), 1..=128) => {
            u128::from(a) >> (128 - prefix) == u128::from(b) >> (128 - prefix)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{EngineConfig, JoinConsent, PairCandidate};
    use crate::pairing::PairingInitiatorSession;
    use crate::network::{DiscoveredPeer, DiscoveryUpdate};
    use std::path::Path;
    use unisync_protocol::{PairingMessage, PROTOCOL_VERSION};

    async fn start(path: &Path, name: &str, platform: PlatformKind) -> Arc<UniSyncEngine> {
        let mut config = EngineConfig::default_for(path.to_path_buf(), name.to_string(), platform);
        config.bind_addr = "127.0.0.1:0".parse().unwrap();
        config.enable_mdns = false;
        config.enable_iroh = false;
        UniSyncEngine::start(config).await.unwrap()
    }

    fn observe(source: &UniSyncEngine, target: &UniSyncEngine) {
        let profile = target.local_profile();
        let addr = target.local_quic_addr();
        source.observe(DiscoveryUpdate::Resolved(DiscoveredPeer {
            device_id: target.device_id(),
            device_name: profile.device_name,
            platform: profile.platform,
            iroh_node_id: None,
            endpoints: vec![EndpointAddr {
                ip: addr.ip().to_string(),
                port: addr.port(),
                prefix_len: 8,
                tier: TransportTier::Lan,
                interface_name: None,
                last_seen_ms: now_unix_ms(),
            }],
            protocol_version: PROTOCOL_VERSION,
            supports_nearby_pairing: true,
        }));
    }

    async fn prompt(engine: &UniSyncEngine) -> NearbyPairingPrompt {
        timeout(Duration::from_secs(5), async {
            loop {
                if let Some(prompt) = engine.nearby_pairing_prompt() {
                    return prompt;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    /// Approves on the requesting device, then answers on the receiving one.
    async fn decide(
        source: &Arc<UniSyncEngine>,
        target: &Arc<UniSyncEngine>,
        approve: bool,
        decision_delay: Duration,
    ) -> Result<DeviceProfile, EngineError> {
        observe(source, target);
        let (result, ()) = tokio::join!(source.request_nearby_pairing(target.device_id()), async {
            let (outgoing, incoming) = tokio::join!(prompt(source), prompt(target));
            assert!(!outgoing.incoming);
            assert!(incoming.incoming);
            assert_eq!(outgoing.verification_code, incoming.verification_code);
            assert!(target
                .respond_to_nearby_pairing(Uuid::new_v4(), true)
                .is_err());
            assert!(!outgoing.approved && !incoming.approved);
            source
                .respond_to_nearby_pairing(outgoing.request_id, true)
                .unwrap();
            assert!(source.nearby_pairing_prompt().is_none_or(|p| p.approved));
            tokio::time::sleep(decision_delay).await;
            target
                .respond_to_nearby_pairing(incoming.request_id, approve)
                .unwrap();
        });
        result
    }

    async fn assert_live_lan(source: &UniSyncEngine, target: &UniSyncEngine) {
        timeout(Duration::from_secs(5), async {
            loop {
                let (source_links, target_links) =
                    tokio::join!(source.connected_peers(), target.connected_peers());
                if source_links.contains(&(target.device_id(), TransportTier::Lan))
                    && target_links.contains(&(source.device_id(), TransportTier::Lan))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both devices established a trusted LAN session");
    }

    #[tokio::test]
    async fn cancelling_team_request_closes_the_host_prompt_without_granting_access() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let host = start(a.path(), "Host", PlatformKind::Windows).await;
        let guest = start(b.path(), "Guest", PlatformKind::MacOs).await;
        observe(&guest, &host);
        let request = guest.ask_to_join_team(host.device_id()).await.unwrap();
        let target = host.create_team_circle(crate::CreateTeamCircleParams {
            name: "Shared".into(), ..Default::default()
        }).unwrap();
        let incoming = host.pending_team_nearby_joins().pop().unwrap();
        assert!(incoming.incoming);
        assert_eq!(incoming.verification_code, request.verification_code);
        assert!(guest.respond_team_nearby_join(request.request_id, true).is_err());
        observe(&guest, &host);
        assert!(guest.ask_to_join_team(host.device_id()).await.is_err());
        assert_eq!(host.pending_team_nearby_joins().len(), 1);
        guest.respond_team_nearby_join(request.request_id, false).unwrap();
        timeout(Duration::from_secs(5), async {
            while !guest.pending_team_nearby_joins().is_empty() || !host.pending_team_nearby_joins().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert!(guest.list_team_circles().unwrap().is_empty());
        assert!(host.respond_team_join_in(incoming.request_id, Some(target.team_circle_id)).is_err());
        assert!(host.create_circle_for_team_join(incoming.request_id, "Too late".into()).await.is_err());
        assert_eq!(host.list_team_circles().unwrap().len(), 1);
        assert_eq!(host.list_team_circles().unwrap()[0].members.len(), 1);
        assert_eq!(host.active_members().len(), 1);
        assert_eq!(guest.active_members().len(), 1);
        guest.shutdown();
        host.shutdown();
    }

    #[tokio::test]
    async fn new_circle_and_first_guest_are_committed_together() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let host = start(a.path(), "Host", PlatformKind::Windows).await;
        let guest = start(b.path(), "Guest", PlatformKind::MacOs).await;
        observe(&guest, &host);
        guest.ask_to_join_team(host.device_id()).await.unwrap();
        let incoming = host.pending_team_nearby_joins().pop().unwrap();
        assert!(host.create_circle_for_team_join(incoming.request_id, " ".into()).await.is_err());
        assert!(host.list_team_circles().unwrap().is_empty());
        let id = host.create_circle_for_team_join(incoming.request_id, "Our circle".into()).await.unwrap();
        assert!(host.create_circle_for_team_join(incoming.request_id, "Duplicate".into()).await.is_err());
        let circles = host.list_team_circles().unwrap();
        assert_eq!(circles.len(), 1);
        assert_eq!(circles[0].members.len(), 2);
        assert_eq!(circles[0].team_circle_id, id);
        assert_eq!(circles[0].ttl_mode, unisync_protocol::TeamTtlMode::Persistent);
        timeout(Duration::from_secs(5), async {
            while guest.list_team_circles().unwrap().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(guest.list_team_circles().unwrap()[0].team_circle_id, id);
        assert_eq!(guest.active_members().len(), 1);
        assert_eq!(host.active_members().len(), 1);
        guest.shutdown();
        host.shutdown();
    }

    #[tokio::test]
    async fn team_request_never_pairs_and_only_joins_the_chosen_circle() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let host = start(a.path(), "Host", PlatformKind::Windows).await;
        let guest = start(b.path(), "Guest", PlatformKind::MacOs).await;
        observe(&guest, &host);
        let request = guest.ask_to_join_team(host.device_id()).await.unwrap();
        let incoming = timeout(Duration::from_secs(3), async {
            loop {
                if let Some(req) = host.pending_team_nearby_joins().pop() { break req; }
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(incoming.verification_code, request.verification_code);
        assert!(host.nearby_pairing_prompt().is_none());
        assert!(host.respond_team_nearby_join(incoming.request_id, true).is_err());
        host.respond_team_nearby_join(incoming.request_id, false).unwrap();
        timeout(Duration::from_secs(3), async {
            while !guest.pending_team_nearby_joins().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert!(guest.list_team_circles().unwrap().is_empty());
        observe(&guest, &host);
        guest.ask_to_join_team(host.device_id()).await.unwrap();
        let host_request = timeout(Duration::from_secs(3), async {
            loop {
                if let Some(req) = host.pending_team_nearby_joins().pop() { break req; }
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let other = host.create_team_circle(crate::CreateTeamCircleParams {
            name: "Other".into(), ..Default::default()
        }).unwrap();
        let team = host.create_team_circle(crate::CreateTeamCircleParams {
            name: "Shared".into(), ..Default::default()
        }).unwrap();
        assert_eq!(host.active_members().len(), 1);
        assert!(guest.list_team_circles().unwrap().is_empty());
        host.respond_team_join_in(host_request.request_id, Some(team.team_circle_id)).unwrap();
        timeout(Duration::from_secs(5), async {
            while guest.list_team_circles().unwrap().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let joined = guest.list_team_circles().unwrap();
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].team_circle_id, team.team_circle_id);
        assert_eq!(host.list_team_circles().unwrap().iter().find(|c| c.team_circle_id == other.team_circle_id)
            .unwrap().members.len(), 1);
        assert_eq!(host.active_members().len(), 1);
        assert_eq!(guest.active_members().len(), 1);
        guest.shutdown();
        host.shutdown();
    }

    #[tokio::test]
    async fn mixed_version_nearby_approval_does_not_create_ghost_members() {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Linux).await;
        let phone = start(&dirs.path().join("phone"), "Phone", PlatformKind::Android).await;
        phone.config.write().unwrap().app_version = "0.7.1".into();
        host.set_device_space_role(host.device_id(), crate::DeviceSpaceRole::Personal)
            .await
            .unwrap();
        let before = host.circle_snapshot().unwrap();
        assert!(decide(&phone, &host, true, Duration::ZERO).await.is_err());
        assert_eq!(host.circle_snapshot().unwrap(), before);
        assert_eq!(
            host.storage.load_circle_snapshot().unwrap().unwrap(),
            before
        );
        assert_eq!(phone.active_members().len(), 1);
        host.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn reachable_address_wins_while_the_first_address_is_silent() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        observe(&win, &mac);

        let silent = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut peer = win.discovered_peers().pop().unwrap();
        peer.endpoints.insert(
            0,
            EndpointAddr {
                port: silent.local_addr().unwrap().port(),
                ..peer.endpoints[0].clone()
            },
        );

        let (address, _) = timeout(Duration::from_secs(2), win.dial_nearby(&peer))
            .await
            .expect("reachable address should not wait for the first dial to time out")
            .unwrap();
        assert_eq!(address, mac.local_quic_addr());
        win.shutdown();
        mac.shutdown();
    }

    fn endpoint(ip: &str, prefix_len: u8) -> EndpointAddr {
        EndpointAddr {
            ip: ip.into(),
            port: 4000,
            prefix_len,
            tier: TransportTier::Lan,
            interface_name: None,
            last_seen_ms: 0,
        }
    }

    #[test]
    fn only_addresses_on_a_network_of_this_device_are_dialed() {
        let bound = "0.0.0.0:4000".parse().unwrap();
        let networks = [endpoint("10.1.0.4", 20), endpoint("192.168.1.20", 24)];
        let usable = |ip: &str| on_networks(ip.parse().unwrap(), None, bound, &networks);
        assert!(usable("10.1.0.9"));
        assert!(usable("192.168.1.7"));
        // A virtual adapter of the other device, another network, and a VPN address.
        assert!(!usable("172.20.0.1"));
        assert!(!usable("192.168.2.7"));
        assert!(!usable("100.64.0.7"));
    }

    #[test]
    fn a_dial_plan_adds_new_addresses_and_retries_failed_ones() {
        let address = |n: u16| SocketAddr::from(([10, 1, 0, 4], n));
        let start = Instant::now();
        let later = start + LAN_DIAL_RETRY;
        let mut plan = LanDialPlan::default();
        assert!(plan.next(&[], start).is_empty());
        assert_eq!(
            plan.next(&[address(1), address(2)], start),
            [address(1), address(2)]
        );
        // Being dialed already; only the new address is due.
        let current = [address(1), address(2), address(3)];
        assert_eq!(plan.next(&current, start), [address(3)]);

        plan.failed(address(1), Some(later));
        plan.failed(address(2), None);
        assert!(plan.next(&current, start).is_empty());
        assert_eq!(plan.next(&current, later), [address(1)]);

        // Many advertised addresses are dialed a few at a time, and none is left out.
        let many: Vec<_> = (10..40).map(address).collect();
        let mut plan = LanDialPlan::default();
        let mut dialed = Vec::new();
        loop {
            let due = plan.next(&many, start);
            if due.is_empty() {
                break;
            }
            assert!(due.len() <= MAX_LAN_DIALS);
            due.iter().for_each(|dialed| plan.failed(*dialed, None));
            dialed.extend(due);
        }
        assert_eq!(dialed, many);
    }

    #[tokio::test]
    async fn a_nearby_request_uses_an_address_discovered_after_it_started() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        observe(&win, &mac);
        let mut first = win.discovered_peers().pop().unwrap();
        first.endpoints = vec![endpoint("203.0.113.1", 0)];
        win.observe(DiscoveryUpdate::Resolved(first));

        let (result, ()) = tokio::join!(win.request_nearby_pairing(mac.device_id()), async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            observe(&win, &mac);
            let incoming = prompt(&mac).await;
            mac.respond_to_nearby_pairing(incoming.request_id, false)
                .unwrap();
        });
        assert!(result.unwrap_err().to_string().contains("denied"));
        win.shutdown();
        mac.shutdown();
    }

    #[tokio::test]
    async fn an_approved_nearby_request_can_be_cancelled_while_it_waits() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        let before = (win.circle_snapshot(), mac.circle_snapshot());
        observe(&win, &mac);
        let (result, ()) = tokio::join!(win.request_nearby_pairing(mac.device_id()), async {
            let (outgoing, _) = tokio::join!(prompt(&win), prompt(&mac));
            win.respond_to_nearby_pairing(outgoing.request_id, true)
                .unwrap();
            assert!(win
                .respond_to_nearby_pairing(outgoing.request_id, true)
                .is_err());
            tokio::time::sleep(Duration::from_millis(200)).await;
            win.respond_to_nearby_pairing(outgoing.request_id, false)
                .unwrap();
        });
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        timeout(Duration::from_secs(5), async {
            while mac.nearby_pairing_prompt().is_some() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the other device stops asking");
        assert_eq!((win.circle_snapshot(), mac.circle_snapshot()), before);
        win.shutdown();
        mac.shutdown();
    }

    fn pin_session(joiner: &UniSyncEngine, pin: &str) -> Mutex<PairingInitiatorSession> {
        Mutex::new(PairingInitiatorSession::start(
            joiner.identity.clone(),
            joiner.local_profile(),
            PairingMode::Pin6,
            pin.as_bytes(),
        ))
    }

    /// One connection of a 0.12.x device that joins with a PIN.
    async fn connect_like_0_12(
        joiner: &Arc<UniSyncEngine>,
        session: &Mutex<PairingInitiatorSession>,
        route: &PairCandidate,
    ) -> Result<CircleManager, String> {
        let consent = joiner.bind_consent(JoinConsent::default());
        let (_send, mut recv, _conn) = joiner
            .prove_pairing_secret(session, route, None, &consent)
            .await
            .map_err(|error| error.to_string())?;
        match recv.read_reply().await {
            Ok(Some(WireMessage::Pairing(PairingMessage::Commit(commit)))) => session
                .lock()
                .unwrap()
                .handle_commit(&commit)
                .map(|(circle, _)| circle)
                .map_err(|error| error.to_string()),
            Ok(Some(WireMessage::Pairing(PairingMessage::Cancel(cancel)))) => Err(cancel.reason),
            _ => Err("unexpected reply".into()),
        }
    }

    /// Joins with the limits of 0.12.x on one direct route: 3 seconds, then 10, for everything.
    async fn join_like_0_12(
        joiner: &Arc<UniSyncEngine>,
        host: &UniSyncEngine,
        pin: &str,
    ) -> Result<CircleManager, String> {
        let session = pin_session(joiner, pin);
        let route = PairCandidate::Direct(host.local_quic_addr());
        for limit in [3, 10] {
            let attempt = connect_like_0_12(joiner, &session, &route);
            if let Ok(result) = timeout(Duration::from_secs(limit), attempt).await {
                return result;
            }
        }
        Err("timed out without an answer".into())
    }

    async fn an_old_device_joins_on_its_second_try(approve_first: bool) {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Windows).await;
        let old = start(&dirs.path().join("old"), "Old", PlatformKind::Android).await;
        let other = start(&dirs.path().join("other"), "Other", PlatformKind::Linux).await;
        let before = host.circle_snapshot();
        let pin = host
            .offer_pairing(PairingMode::Pin6, 60)
            .unwrap()
            .pin6
            .unwrap();

        // Nobody approves in time, so the old device is told what to do before it gives up.
        let reason = join_like_0_12(&old, &host, &pin).await.unwrap_err();
        assert!(reason.contains("join again"), "{reason}");
        assert_eq!(host.circle_snapshot(), before);
        let question = host.nearby_pairing_prompt().expect("still waiting for an answer");
        assert_eq!(question.device_name, "Old");
        let approve = || {
            host.respond_to_nearby_pairing(question.request_id, true)
                .unwrap()
        };
        if approve_first {
            approve();
        }
        // The used code works for that device only.
        let refused = join_like_0_12(&other, &host, &pin).await;
        assert!(refused.is_err());
        assert_eq!(host.circle_snapshot(), before);

        let (joined, ()) = tokio::join!(join_like_0_12(&old, &host, &pin), async {
            if !approve_first {
                sleep(Duration::from_millis(500)).await;
                approve();
            }
        });
        let joined = joined.expect("the approval lets the device in");
        assert_eq!(Some(joined.snapshot().clone()), host.circle_snapshot());
        assert_eq!(host.active_members().len(), 2);
        assert!(host.nearby_pairing.join_codes.lock().unwrap().is_empty());
        for join in host.nearby_pairing.joins.lock().unwrap().values() {
            assert_eq!(join.for_commit(&join.circle), JoinDecision::Used);
        }
        for engine in [host, old, other] {
            engine.shutdown();
        }
    }

    #[tokio::test]
    async fn an_old_device_can_join_again_after_a_late_approval() {
        an_old_device_joins_on_its_second_try(true).await;
    }

    #[tokio::test]
    async fn an_old_device_can_join_again_before_the_approval() {
        an_old_device_joins_on_its_second_try(false).await;
    }

    /// `host` shows a PIN, `old` proves it and is told to join again before anyone has answered.
    /// Returns the PIN and the connection that `old` has left without `host` noticing.
    async fn told_to_join_again(
        host: &Arc<UniSyncEngine>,
        old: &Arc<UniSyncEngine>,
    ) -> (String, Box<dyn std::any::Any + Send>) {
        let offer = host.offer_pairing(PairingMode::Pin6, 60).unwrap();
        let pin = offer.pin6.unwrap();
        let session = pin_session(old, &pin);
        let route = PairCandidate::Direct(host.local_quic_addr());
        let consent = old.bind_consent(JoinConsent::default());
        let left = old
            .prove_pairing_secret(&session, &route, None, &consent)
            .await
            .unwrap();
        prompt(host).await;
        let reason = connect_like_0_12(old, &session, &route).await.unwrap_err();
        assert!(reason.contains("join again"), "{reason}");
        (pin, Box::new(left))
    }

    /// `joiner` starts another session with `pin` and has not sent its proof yet.
    fn begin_joining(
        host: &UniSyncEngine,
        joiner: &UniSyncEngine,
        pin: &str,
    ) -> Mutex<PairingInitiatorSession> {
        let session = pin_session(joiner, pin);
        let intent = session.lock().unwrap().intent().clone();
        host.answer_pairing_intent(joiner.device_id(), &intent)
            .unwrap();
        session
    }

    fn change_circle(host: &UniSyncEngine, member: &UniSyncEngine) {
        let mut circle = host.circle.write().unwrap();
        let circle = circle.as_mut().unwrap();
        circle
            .add_member(&host.identity, member.local_profile())
            .unwrap();
    }

    async fn joining_again_ends_as_the_first_request(ending: &str) {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Windows).await;
        let old = start(&dirs.path().join("old"), "Old", PlatformKind::Android).await;
        let other = start(&dirs.path().join("other"), "Other", PlatformKind::Linux).await;
        let (pin, _left) = told_to_join_again(&host, &old).await;
        let question = host.nearby_pairing_prompt().unwrap().request_id;
        let session = begin_joining(&host, &old, &pin);

        // The request ends after the new session has started and before it is proved.
        host.respond_to_nearby_pairing(question, ending != "declined")
            .unwrap();
        timeout(Duration::from_secs(5), async {
            while host.nearby_pairing_prompt().is_some() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if ending == "changed during pairing" {
            change_circle(&host, &other);
        }
        if ending == "ran out" {
            for join in host.nearby_pairing.joins.lock().unwrap().values_mut() {
                join.created = join.created.checked_sub(JOIN_AGAIN_WINDOW).unwrap();
            }
        }
        let before = host.circle_snapshot();
        let route = PairCandidate::Direct(host.local_quic_addr());
        let reason = connect_like_0_12(&old, &session, &route).await.unwrap_err();
        assert!(reason.contains(ending), "{reason}");
        assert!(host.nearby_pairing_prompt().is_none(), "asked again: {ending}");
        assert_eq!(host.circle_snapshot(), before);
        for engine in [host, old, other] {
            engine.shutdown();
        }
    }

    #[tokio::test]
    async fn joining_again_does_not_reopen_a_declined_request() {
        joining_again_ends_as_the_first_request("declined").await;
    }

    #[tokio::test]
    async fn joining_again_does_not_reopen_a_request_for_another_circle() {
        joining_again_ends_as_the_first_request("changed during pairing").await;
    }

    #[tokio::test]
    async fn joining_again_does_not_reopen_a_request_that_ran_out() {
        joining_again_ends_as_the_first_request("ran out").await;
    }

    #[tokio::test]
    async fn an_approval_is_checked_again_when_the_device_is_added() {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Windows).await;
        let old = start(&dirs.path().join("old"), "Old", PlatformKind::Android).await;
        let _left = told_to_join_again(&host, &old).await;
        let question = host.nearby_pairing_prompt().unwrap().request_id;
        let join = {
            let joins = host.nearby_pairing.joins.lock().unwrap();
            joins.values().next().unwrap().clone()
        };
        assert_eq!(join.for_commit(&join.circle), JoinDecision::NotYet);
        host.respond_to_nearby_pairing(question, true).unwrap();
        let mut decision = join.decision.subscribe();
        timeout(Duration::from_secs(5), decision.wait_for(Option::is_some))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(join.for_commit(&join.circle), JoinDecision::Approved);
        assert_eq!(join.for_commit("another"), JoinDecision::CircleChanged);
        let mut late = join.clone();
        late.created = late.created.checked_sub(JOIN_AGAIN_WINDOW).unwrap();
        assert_eq!(late.for_commit(&late.circle), JoinDecision::Expired);
        host.nearby_pairing.use_joins(old.device_id());
        assert_eq!(join.for_commit(&join.circle), JoinDecision::Used);
        host.shutdown();
        old.shutdown();
    }

    #[tokio::test]
    async fn an_earlier_code_is_only_for_the_device_that_is_connected() {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Windows).await;
        let old = start(&dirs.path().join("old"), "Old", PlatformKind::Android).await;
        let other = start(&dirs.path().join("other"), "Other", PlatformKind::Linux).await;
        let (pin, _left) = told_to_join_again(&host, &old).await;

        // The request names another device than the one that opened the connection.
        let intent = pin_session(&other, &pin).lock().unwrap().intent().clone();
        assert!(host.answer_pairing_intent(old.device_id(), &intent).is_err());
        assert_eq!(host.nearby_pairing.join_codes.lock().unwrap().len(), 1);

        // An unusable request counts as a failed attempt.
        let mut intent = pin_session(&old, &pin).lock().unwrap().intent().clone();
        intent.pake_msg_a.clear();
        let failures = host.pairing_guard.lock().unwrap().failures();
        assert!(host.answer_pairing_intent(old.device_id(), &intent).is_err());
        assert_eq!(host.pairing_guard.lock().unwrap().failures(), failures + 1);
        for engine in [host, old, other] {
            engine.shutdown();
        }
    }

    #[tokio::test]
    async fn a_new_code_replaces_the_one_a_device_could_join_again_with() {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Windows).await;
        let old = start(&dirs.path().join("old"), "Old", PlatformKind::Android).await;
        let _left = told_to_join_again(&host, &old).await;
        let question = host.nearby_pairing_prompt().unwrap().request_id;
        let shown = host.offer_pairing(PairingMode::Pin6, 60).unwrap();
        assert!(host.nearby_pairing.join_codes.lock().unwrap().is_empty());

        // The device can use the code on display at its first try.
        host.respond_to_nearby_pairing(question, true).unwrap();
        let joined = join_like_0_12(&old, &host, &shown.pin6.unwrap())
            .await
            .unwrap();
        assert_eq!(Some(joined.snapshot().clone()), host.circle_snapshot());
        host.shutdown();
        old.shutdown();
    }

    #[tokio::test]
    async fn finishing_an_earlier_request_keeps_a_newer_code_usable() {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Windows).await;
        let first = start(&dirs.path().join("first"), "First", PlatformKind::Android).await;
        let second = start(&dirs.path().join("second"), "Second", PlatformKind::Linux).await;
        let route = PairCandidate::Direct(host.local_quic_addr());
        let show = || {
            let offer = host.offer_pairing(PairingMode::Pin6, 60).unwrap();
            offer.pin6.unwrap()
        };
        let approve = |question: NearbyPairingPrompt| {
            host.respond_to_nearby_pairing(question.request_id, true)
                .unwrap()
        };

        let session = pin_session(&first, &show());
        let (joined, newer) = tokio::join!(connect_like_0_12(&first, &session, &route), async {
            let question = prompt(&host).await;
            let newer = show();
            approve(question);
            newer
        });
        joined.unwrap();
        assert_eq!(host.active_members().len(), 2);

        let session = pin_session(&second, &newer);
        let (joined, ()) = tokio::join!(connect_like_0_12(&second, &session, &route), async {
            approve(prompt(&host).await);
        });
        joined.expect("the newer code works at the first try");
        assert_eq!(host.active_members().len(), 3);
        // That code is used up now.
        assert!(host.pending_pairing.lock().unwrap().is_none());
        for engine in [host, first, second] {
            engine.shutdown();
        }
    }

    #[tokio::test]
    async fn a_connection_replaced_after_its_approval_does_not_add_the_device() {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Windows).await;
        let old = start(&dirs.path().join("old"), "Old", PlatformKind::Android).await;
        let pin = host
            .offer_pairing(PairingMode::Pin6, 60)
            .unwrap()
            .pin6
            .unwrap();
        let session = pin_session(&old, &pin);
        let intent = session.lock().unwrap().intent().clone();
        let offer = host.answer_pairing_intent(old.device_id(), &intent).unwrap();
        let proof = session.lock().unwrap().handle_offer(&offer).unwrap();

        let earlier = host.check_pairing_proof(&proof).unwrap().unwrap();
        let question = prompt(&host).await.request_id;
        host.respond_to_nearby_pairing(question, true).unwrap();
        assert_eq!(host.wait_for_approval(&earlier).await, JoinDecision::Approved);

        // The device connects again before the earlier connection adds it.
        let newest = host.check_pairing_proof(&proof).unwrap().unwrap();
        let conn = old
            .quic
            .connect_for_pairing(host.local_quic_addr())
            .await
            .unwrap();
        let (send, _recv) = conn.open_bi().await.unwrap();
        let mut send = PeerSendStream::Quic(send);
        host.commit_pairing(&mut send, &proof, Some(&earlier)).await;
        assert_eq!(host.active_members().len(), 1);
        assert_eq!(host.wait_for_approval(&newest).await, JoinDecision::Approved);
        host.commit_pairing(&mut send, &proof, Some(&newest)).await;
        assert_eq!(host.active_members().len(), 2);
        host.shutdown();
        old.shutdown();
    }

    #[tokio::test]
    async fn closing_the_offer_retires_the_code_a_device_could_join_again_with() {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::Windows).await;
        let old = start(&dirs.path().join("old"), "Old", PlatformKind::Android).await;
        let before = host.circle_snapshot();
        let (pin, _left) = told_to_join_again(&host, &old).await;
        let question = host.nearby_pairing_prompt().unwrap().request_id;

        // Closing the other kind of offer changes nothing.
        host.cancel_pairing_acceptor(Some(PairingMode::QrSecret));
        assert_eq!(host.nearby_pairing.join_codes.lock().unwrap().len(), 1);

        host.cancel_pairing_acceptor(Some(PairingMode::Pin6));
        host.respond_to_nearby_pairing(question, true).unwrap();
        let reason = join_like_0_12(&old, &host, &pin).await.unwrap_err();
        assert!(reason.contains("Show a new code"), "{reason}");
        assert_eq!(host.circle_snapshot(), before);
        host.shutdown();
        old.shutdown();
    }

    /// A service that has no protocol in common with UniSync.
    fn unrelated_service() -> (quinn::Endpoint, SocketAddr) {
        let identity = crate::crypto::DeviceIdentity::generate();
        let (cert, key) = crate::network::build_identity_cert(&identity).unwrap();
        let mut tls = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        tls.alpn_protocols = vec![b"unrelated".to_vec()];
        let tls = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
        let config = quinn::ServerConfig::with_crypto(Arc::new(tls));
        let endpoint = quinn::Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
        tokio::spawn({
            let endpoint = endpoint.clone();
            async move {
                while let Some(incoming) = endpoint.accept().await {
                    let _ = incoming.await;
                }
            }
        });
        let address = endpoint.local_addr().unwrap();
        (endpoint, address)
    }

    #[tokio::test]
    async fn an_address_without_nearby_pairing_does_not_end_the_search() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        let (service, address) = unrelated_service();
        observe(&win, &mac);
        let mut peer = win.discovered_peers().pop().unwrap();
        peer.endpoints[0].port = address.port();
        win.observe(DiscoveryUpdate::Resolved(peer.clone()));
        assert_eq!(
            win.dial_nearby_address(address, mac.device_id())
                .await
                .unwrap_err(),
            DialFailure::Outdated
        );

        let (found, ()) = tokio::join!(win.dial_nearby(&peer), async {
            sleep(Duration::from_millis(800)).await;
            observe(&win, &mac);
        });
        assert_eq!(found.unwrap().0, mac.local_quic_addr());

        // With no other address, that answer is the reason given.
        win.observe(DiscoveryUpdate::Resolved(peer.clone()));
        let error = win.dial_nearby(&peer).await.unwrap_err();
        assert!(error.to_string().contains("Update UniSync"), "{error}");
        service.close(0u32.into(), b"done");
        win.shutdown();
        mac.shutdown();
    }

    #[tokio::test]
    async fn a_cancellation_reaches_the_circle_owner_before_it_saves_the_membership() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        let phone = start(&dirs.path().join("phone"), "Phone", PlatformKind::Android).await;
        let pin = win
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .unwrap()
            .pin6
            .unwrap();
        mac.pair_with_pin(win.local_quic_addr(), &pin)
            .await
            .unwrap();
        // The requesting device has the shared Circle, so it is the one that adds a member.
        let before = (win.circle_snapshot(), phone.circle_snapshot());
        observe(&win, &phone);
        let (result, ()) = tokio::join!(win.request_nearby_pairing(phone.device_id()), async {
            let (outgoing, incoming) = tokio::join!(prompt(&win), prompt(&phone));
            phone
                .respond_to_nearby_pairing(incoming.request_id, true)
                .unwrap();
            sleep(Duration::from_millis(200)).await;
            phone
                .respond_to_nearby_pairing(incoming.request_id, false)
                .unwrap();
            // The refused connection stays open for a second, so that its reason arrives.
            sleep(Duration::from_millis(300)).await;
            let _ = win.respond_to_nearby_pairing(outgoing.request_id, true);
        });
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        assert_eq!((win.circle_snapshot(), phone.circle_snapshot()), before);
        win.shutdown();
        mac.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn a_nearby_request_gives_up_when_no_address_can_be_used() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        observe(&win, &mac);
        let mut peer = win.discovered_peers().pop().unwrap();
        peer.endpoints = vec![endpoint("203.0.113.1", 0)];
        win.observe(DiscoveryUpdate::Resolved(peer));
        let error = timeout(
            LAN_DIAL_WINDOW + LAN_DIAL_TIMEOUT,
            win.request_nearby_pairing(mac.device_id()),
        )
        .await
        .expect("the search for an address is bounded")
        .unwrap_err();
        assert!(error.to_string().contains("Could not reach this device"));
        assert!(mac.nearby_pairing_prompt().is_none());
        win.shutdown();
        mac.shutdown();
    }

    #[tokio::test]
    async fn denial_preserves_circles_and_delayed_approval_joins_the_receivers_circle() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let phone = start(&dirs.path().join("phone"), "Samsung", PlatformKind::Android).await;
        let original_win = win.circle_snapshot().unwrap();
        let original_phone = phone.circle_snapshot().unwrap();
        let denied = decide(&win, &phone, false, Duration::ZERO)
            .await
            .unwrap_err();
        assert!(denied.to_string().contains("denied"));
        assert_eq!(win.circle_snapshot().unwrap(), original_win);
        assert_eq!(phone.circle_snapshot().unwrap(), original_phone);
        assert!(win.nearby_pairing_prompt().is_none());
        assert!(phone.nearby_pairing_prompt().is_none());

        // Approve after the transfer stream's 30-second timeout but before the prompt expires.
        let peer = decide(&win, &phone, true, Duration::from_secs(31))
            .await
            .unwrap();
        assert_eq!(peer.device_id, phone.device_id());
        assert_eq!(
            win.circle_id_and_epoch().unwrap(),
            (original_phone.latest_epoch.body.circle_id, 1)
        );
        assert_eq!(win.circle_snapshot(), phone.circle_snapshot());
        assert_live_lan(&win, &phone).await;
        win.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn approving_on_a_solo_phone_preserves_the_requesters_existing_circle() {
        let dirs = tempfile::tempdir().unwrap();
        let win = start(&dirs.path().join("win"), "Windows", PlatformKind::Windows).await;
        let mac = start(&dirs.path().join("mac"), "Mac", PlatformKind::MacOs).await;
        let phone = start(&dirs.path().join("phone"), "Samsung", PlatformKind::Android).await;
        let pin = win
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .unwrap()
            .pin6
            .unwrap();
        mac.pair_with_pin(win.local_quic_addr(), &pin)
            .await
            .unwrap();
        let original_circle = win.circle_id_and_epoch().unwrap().0;

        decide(&win, &phone, true, Duration::ZERO).await.unwrap();
        assert_eq!(win.circle_id_and_epoch().unwrap(), (original_circle, 2));
        assert_eq!(phone.circle_snapshot(), win.circle_snapshot());
        assert!(win.member_profile(mac.device_id()).is_ok());
        assert_live_lan(&win, &phone).await;
        win.shutdown();
        mac.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn nearby_pairing_rate_limits_rapid_requests_and_retries_disconnected_member_idempotently()
    {
        let dirs = tempfile::tempdir().unwrap();
        let host = start(&dirs.path().join("host"), "Host", PlatformKind::MacOs).await;
        let guest = start(&dirs.path().join("guest"), "Guest", PlatformKind::Windows).await;

        // 1. Per-peer rate limit allows 3 attempts per 60s window and blocks the 4th.
        let spammer = DeviceId::from_ed25519_pub(&[0x99u8; 32]);
        for _ in 0..PEER_MAX_ATTEMPTS_PER_WINDOW {
            host.nearby_pairing.check_and_record_attempt(RateKey::Device(spammer)).unwrap();
        }
        assert!(
            host.nearby_pairing.check_and_record_attempt(RateKey::Device(spammer)).is_err(),
            "4th rapid attempt from same peer must hit cooldown"
        );
        host.nearby_pairing.clear_rate_limit(RateKey::Device(spammer));
        host.nearby_pairing.check_and_record_attempt(RateKey::Device(spammer)).unwrap();

        // 2. If host already admitted guest (e.g. response lost before guest saved snapshot)
        //    and guest is NOT currently online, retrying nearby pairing re-delivers the circle
        //    snapshot cleanly WITHOUT minting a duplicate epoch!
        let guest_profile = guest.local_profile();
        {
            let mut guard = host.circle.write().unwrap();
            guard
                .as_mut()
                .unwrap()
                .add_member(&host.identity, guest_profile)
                .unwrap();
        }
        let epoch_before = host.circle_id_and_epoch().unwrap();
        assert!(!host.online(guest.device_id()).await);

        let joined = decide(&guest, &host, true, Duration::ZERO).await.unwrap();
        assert_eq!(joined.device_id, host.device_id());
        assert_eq!(
            host.circle_id_and_epoch().unwrap(),
            epoch_before,
            "idempotent retry must not mint a duplicate epoch"
        );
        assert_eq!(guest.circle_snapshot(), host.circle_snapshot());
        assert_live_lan(&guest, &host).await;

        guest.shutdown();
        host.shutdown();
    }

    #[tokio::test]
    async fn nearby_pairing_needs_approval_on_the_requesting_device_too() {
        let dirs = tempfile::tempdir().unwrap();
        let source = start(&dirs.path().join("a"), "Laptop", PlatformKind::Windows).await;
        let target = start(&dirs.path().join("b"), "Phone", PlatformKind::Android).await;
        let before = (source.circle_snapshot(), target.circle_snapshot());

        // The other device approves at once. Without an answer here, nothing may change.
        observe(&source, &target);
        let request = {
            let source = source.clone();
            let id = target.device_id();
            tokio::spawn(async move { source.request_nearby_pairing(id).await })
        };
        let (outgoing, incoming) = tokio::join!(prompt(&source), prompt(&target));
        assert_eq!(outgoing.device_name, "Phone");
        assert_eq!(incoming.device_name, "Laptop");
        target
            .respond_to_nearby_pairing(incoming.request_id, true)
            .unwrap();
        sleep(Duration::from_millis(600)).await;
        assert!(!request.is_finished());
        assert_eq!((source.circle_snapshot(), target.circle_snapshot()), before);

        // Declining on the requesting device ends it on both.
        source
            .respond_to_nearby_pairing(outgoing.request_id, false)
            .unwrap();
        assert!(request.await.unwrap().is_err());
        timeout(Duration::from_secs(5), async {
            while target.nearby_pairing_prompt().is_some() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!((source.circle_snapshot(), target.circle_snapshot()), before);
        source.shutdown();
        target.shutdown();
    }

    #[tokio::test]
    async fn nearby_request_is_refused_unless_the_nonce_matches_its_commitment() {
        let dirs = tempfile::tempdir().unwrap();
        let source = start(&dirs.path().join("a"), "Laptop", PlatformKind::Windows).await;
        let target = start(&dirs.path().join("b"), "Phone", PlatformKind::Android).await;
        let conn = source
            .quic
            .connect_for_nearby_pairing(target.local_quic_addr())
            .await
            .unwrap();
        let (mut send, mut recv) = open_stream(&conn).await.unwrap();
        write(
            &mut send,
            NearbyPairingMessage::Hello(NearbyPairingHello {
                device_name: "Laptop".into(),
                platform: PlatformKind::Windows,
                has_other_members: false,
                commitment: nonce_commitment(source.device_id(), &[1; 32]),
            }),
        )
        .await
        .unwrap();
        // The reply names the device but carries no keys, addresses or Circle ID.
        let NearbyPairingMessage::Challenge(challenge) =
            read(&mut recv, EXCHANGE_TIMEOUT).await.unwrap()
        else {
            panic!("expected a challenge");
        };
        assert_eq!(challenge.device_name, "Phone");
        write(&mut send, NearbyPairingMessage::Reveal([2; 32]))
            .await
            .unwrap();
        assert!(read(&mut recv, EXCHANGE_TIMEOUT).await.is_err());
        assert!(target.nearby_pairing_prompt().is_none());
        source.shutdown();
        target.shutdown();
    }

    #[tokio::test]
    async fn older_nearby_requests_are_told_to_update() {
        let dirs = tempfile::tempdir().unwrap();
        let old = start(&dirs.path().join("a"), "Old", PlatformKind::Windows).await;
        let new = start(&dirs.path().join("b"), "New", PlatformKind::Android).await;
        let conn = old
            .quic
            .connect_with_alpn(new.local_quic_addr(), NEARBY_PAIR_V1_ALPN)
            .await
            .unwrap();
        let (mut send, mut recv) = open_stream(&conn).await.unwrap();
        let request = NearbyPairingMessage::Request(old.nearby_pairing_device().unwrap());
        write(&mut send, request).await.unwrap();
        let error = read(&mut recv, EXCHANGE_TIMEOUT).await.unwrap_err();
        assert!(error.to_string().contains("Update UniSync"), "{error}");
        assert!(new.nearby_pairing_prompt().is_none());

        // The reverse case: the other device does not offer this version at all.
        let error = old
            .quic
            .connect_with_alpn(new.local_quic_addr(), b"/unisync/pair/nearby/99")
            .await
            .unwrap_err();
        assert!(is_unsupported_protocol(&error), "{error}");
        old.shutdown();
        new.shutdown();
    }

    #[test]
    fn pairing_connections_are_limited_in_total_and_per_source() {
        let pairing = NearbyPairing::default();
        let v6 = |tail| PairingSource::address(format!("2001:db8:1:2::{tail}").parse().unwrap());
        let mut held: Vec<_> = (1..=MAX_PAIRING_CONNECTIONS_PER_SOURCE)
            .map(|tail| pairing.admit(v6(tail)).unwrap())
            .collect();
        assert!(pairing.admit(v6(99)).is_none(), "one /64 is one source");
        for host in 0.. {
            let source = PairingSource::address(IpAddr::from([10, 0, 0, host]));
            match pairing.admit(source) {
                Some(slot) => held.push(slot),
                None => break,
            }
        }
        assert_eq!(held.len(), MAX_PAIRING_CONNECTIONS);
        held.clear();
        assert!(pairing.admit(v6(1)).is_some());
    }

    #[test]
    fn many_device_identities_do_not_block_a_new_nearby_device() {
        let pairing = NearbyPairing::default();
        for n in 0..=MAX_TRACKED_RATE_PEERS as u8 {
            let device = DeviceId::from_ed25519_pub(&[n; 32]);
            pairing
                .check_and_record_attempt(RateKey::Device(device))
                .unwrap();
        }
        let address = RateKey::Address("192.168.1.9".parse().unwrap());
        for _ in 0..ADDRESS_MAX_ATTEMPTS_PER_WINDOW {
            pairing.check_and_record_attempt(address).unwrap();
        }
        assert!(pairing.check_and_record_attempt(address).is_err());
    }
}
