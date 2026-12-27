//! Direct personal-session RPC. No offline queue, replica, relay, or Team handler.
use super::*;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
const REMOTE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const REMOTE_GRANT_LIFETIME_MS: u64 = 90 * 24 * 60 * 60 * 1000;
const REMOTE_ACTIVITY_LIMIT: usize = 64;
#[cfg(test)]
mod tests;
use unisync_protocol::{
    LocalOnlyStatus, RemoteControlAction as Action, RemoteControlGrant, RemoteControlRequest,
    RemoteControlResponse, RemoteControlResultStatus as Status, RemoteControlScope as Scope,
    RemoteDisplaySession, RemoteHostPlatform, RemoteHostSnapshot,
};

/// Platform state, read back after any OS change. No file paths, tokens or commands.
#[derive(Clone, Default)]
pub struct RemoteHostSettings {
    pub display_session: RemoteDisplaySession,
    pub startup_enabled: Option<bool>,
    pub hotkey_preset: Option<String>,
    pub available_hotkey_presets: Vec<String>,
    pub auto_sync: Option<bool>,
    pub local_only_statuses: Vec<LocalOnlyStatus>,
}

/// The only changes the desktop adapter can ever be asked to make.
pub enum RemoteHostChange {
    Startup(bool),
    HotkeyPreset(String),
    AutoSync(bool),
}

#[derive(Debug)]
pub enum RemoteHostError {
    Declined,
    LocalApprovalRequired,
    UnsupportedOnPlatform,
}

/// Called on a blocking worker while consent is held. Implementations must be
/// bounded, must persist changes before returning, and must not re-enter the engine.
/// Automatic sync is the desktop watcher preference, distinct from capture/pause.
pub trait RemoteHostControlDelegate: Send + Sync {
    fn settings(&self) -> RemoteHostSettings;
    fn apply(&self, change: RemoteHostChange) -> Result<(), RemoteHostError>;
    fn remote_change_recorded(&self, _activity: &RemoteHostActivity) {}
}

#[derive(Default)]
pub(super) struct RemoteControl {
    host: Mutex<Option<Arc<dyn RemoteHostControlDelegate>>>,
    activity: Mutex<Option<VecDeque<RemoteHostActivity>>>,
}

/// Bounded local record of a committed setting change from a paired phone.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RemoteHostActivity {
    pub controller_device_id: DeviceId,
    pub controller_name: String,
    pub at_ms: u64,
    pub setting: String,
}

fn grant_is_active(grant: &RemoteControlGrant, now: u64) -> bool {
    grant.granted_at_ms != 0
        && grant.granted_at_ms <= now
        && now - grant.granted_at_ms < REMOTE_GRANT_LIFETIME_MS
}

fn load_activity(path: &Path) -> VecDeque<RemoteHostActivity> {
    use std::io::Read;
    let mut data = Vec::new();
    let Ok(file) = std::fs::File::open(path) else {
        return Default::default();
    };
    if file.take(64 * 1024).read_to_end(&mut data).is_err() {
        return Default::default();
    }
    serde_json::from_slice(&data).unwrap_or_default()
}

#[derive(serde::Serialize)]
pub struct RemoteHostInfo {
    pub device_id: String,
    pub host_name: String,
    pub platform: RemoteHostPlatform,
    pub online: bool,
    pub last_seen_ms: Option<u64>,
    /// Last confirmed authorization. Never used by the host for enforcement.
    pub authorized: bool,
    pub snapshot: Option<RemoteHostSnapshot>,
}

fn phone(platform: PlatformKind) -> bool {
    matches!(platform, PlatformKind::Android | PlatformKind::Ios)
}

fn response(id: Uuid, host: DeviceId, status: Status) -> RemoteControlResponse {
    let message = match status {
        Status::Confirmed => "Confirmed by host.",
        Status::Declined => "The host could not confirm the request.",
        Status::Unauthorized => "Permission required from this computer.",
        Status::TeamPeerForbidden => "Team membership cannot control this computer.",
        Status::LocalApprovalRequired => "Requires local approval on the computer.",
        Status::UnsupportedOnPlatform => "This setting is unavailable on the host.",
        Status::HostOffline => "No confirmation from host. Any displayed settings are cached.",
        Status::InvalidRequest => "Invalid remote control request.",
    };
    RemoteControlResponse {
        request_id: id,
        host_device_id: host,
        status,
        snapshot: None,
        message: message.into(),
    }
}

impl UniSyncEngine {
    pub fn set_remote_host_delegate(&self, delegate: Option<Arc<dyn RemoteHostControlDelegate>>) {
        *self.remote_control.host.lock().expect("host controls") = delegate;
    }

    fn remote_peer<'a>(
        &self,
        circle: &'a CircleManager,
        peer: DeviceId,
    ) -> Result<&'a DeviceProfile, Status> {
        if peer == self.device_id()
            || !circle.is_active_member(&self.device_id())
            || circle.is_revoked(&peer)
        {
            return Err(Status::Unauthorized);
        }
        if let Some(member) = circle.active_members().iter().find(|m| m.device_id == peer) {
            return Ok(member);
        }
        let teams = self.team_circles.read().expect("team_circles lock");
        if teams.iter().any(|(_, t)| t.is_active_device(&peer)) {
            return Err(Status::TeamPeerForbidden);
        }
        Err(Status::Unauthorized)
    }

    pub fn list_remote_grants(&self) -> Result<Vec<RemoteControlGrant>, EngineError> {
        let guard = self.circle.read().expect("circle lock");
        let Some(circle) = guard.as_ref() else {
            return Ok(Vec::new());
        };
        let now = now_unix_ms();
        Ok(self
            .storage
            .remote_grants(self.device_id(), circle.circle_id())?
            .into_iter()
            .filter(|grant| grant_is_active(grant, now))
            .collect())
    }

    pub fn recent_remote_host_activity(&self) -> Vec<RemoteHostActivity> {
        let path = self
            .config
            .read()
            .expect("config lock")
            .data_dir
            .join("remote-host-activity.json");
        self.remote_control
            .activity
            .lock()
            .expect("remote host activity")
            .get_or_insert_with(|| load_activity(&path))
            .iter()
            .cloned()
            .collect()
    }

    fn record_remote_change(&self, entry: RemoteHostActivity) {
        let directory = self.config.read().expect("config lock").data_dir.clone();
        let path = directory.join("remote-host-activity.json");
        let mut log = self
            .remote_control
            .activity
            .lock()
            .expect("remote host activity");
        let log = log.get_or_insert_with(|| load_activity(&path));
        log.push_front(entry);
        log.truncate(REMOTE_ACTIVITY_LIMIT);
        let saved = tempfile::NamedTempFile::new_in(directory).and_then(|mut file| {
            serde_json::to_writer(&mut file, log)?;
            file.as_file().sync_all()?;
            file.persist(path).map_err(|error| error.error)?;
            Ok(())
        });
        if saved.is_err() {
            warn!("Could not persist the local remote settings activity record");
        }
    }

    /// Local API only. Pairing, Team invitations and remote RPC cannot call it.
    pub fn set_remote_grant(
        &self,
        controller: DeviceId,
        scopes: Vec<Scope>,
        label: String,
    ) -> Result<RemoteControlGrant, EngineError> {
        let _host = self.remote_control.host.lock().expect("host controls");
        let guard = self.circle.read().expect("circle lock");
        let invalid = || EngineError::State("Invalid remote control grant".into());
        let circle = guard.as_ref().ok_or_else(invalid)?;
        let peer = self
            .remote_peer(circle, controller)
            .map_err(|_| invalid())?;
        if !phone(peer.platform)
            || RemoteHostPlatform::from_platform(self.local_profile().platform).is_none()
            || scopes.is_empty()
            || scopes.len() > 5
            || label.len() > 128
            || label.chars().any(char::is_control)
            || scopes
                .iter()
                .enumerate()
                .any(|(i, s)| scopes[..i].contains(s))
        {
            return Err(invalid());
        }
        let grant = RemoteControlGrant {
            controller_device_id: controller,
            granted_scopes: scopes,
            granted_at_ms: now_unix_ms(),
            label,
        };
        self.storage
            .save_remote_grant(self.device_id(), circle.circle_id(), &grant)?;
        Ok(grant)
    }

    pub fn revoke_remote_grant(&self, controller: DeviceId) -> Result<bool, EngineError> {
        let _host = self.remote_control.host.lock().expect("host controls");
        if RemoteHostPlatform::from_platform(self.local_profile().platform).is_none() {
            return Err(EngineError::State("Not a computer".into()));
        }
        Ok(self.storage.remove_remote_peer(controller)?)
    }

    /// from_peer comes exclusively from the authenticated session, never the request.
    pub(super) fn handle_remote_control(
        &self,
        from_peer: DeviceId,
        request: RemoteControlRequest,
    ) -> RemoteControlResponse {
        let mut reply = response(request.request_id, self.device_id(), Status::Confirmed);
        match self.apply_remote_request(from_peer, &request) {
            Ok(snapshot) => {
                reply.snapshot = Some(snapshot);
                reply
            }
            Err(status) => response(request.request_id, self.device_id(), status),
        }
    }

    fn apply_remote_request(
        &self,
        peer: DeviceId,
        request: &RemoteControlRequest,
    ) -> Result<RemoteHostSnapshot, Status> {
        // Keep authorization and execution atomic with respect to grant changes and
        // Circle revocation. Never reacquire circle or call the adapter under the policy mutex.
        let host = self
            .remote_control
            .host
            .lock()
            .map_err(|_| Status::Declined)?;
        let guard = self.circle.read().expect("circle lock");
        let circle = guard.as_ref().ok_or(Status::Unauthorized)?;
        let controller = self.remote_peer(circle, peer)?;
        if !phone(controller.platform) {
            return Err(Status::Unauthorized);
        }
        let scopes = self
            .storage
            .remote_grants(self.device_id(), circle.circle_id())
            .map_err(|_| Status::Unauthorized)?
            .into_iter()
            .find(|g| {
                g.controller_device_id == peer
                    && !g.granted_scopes.is_empty()
                    && grant_is_active(g, now_unix_ms())
            })
            .ok_or(Status::Unauthorized)?
            .granted_scopes;
        if request.target_device_id != self.device_id() || request.request_id.is_nil() {
            return Err(Status::InvalidRequest);
        }
        let required = match &request.action {
            Action::SetStartup(_) => Some(Scope::Startup),
            Action::SetHotkeyPreset(_) => Some(Scope::Hotkeys),
            Action::SetWorkSafe(_) => Some(Scope::WorkSafe),
            Action::SetAutoSync(_) | Action::SetIncomingPolicy { .. } => Some(Scope::SyncPolicy),
            // Fetch only reveals settings in the caller's grant. Diagnostics
            // are independently gated, including the display session.
            Action::FetchSnapshot | Action::SetLocalOnly(_) => None,
        };
        if required.is_some_and(|scope| !scopes.contains(&scope)) {
            return Err(Status::Unauthorized);
        }
        if !request.action.valid_parameters() {
            return Err(Status::InvalidRequest);
        }
        let local = self.local_profile();
        let platform = RemoteHostPlatform::from_platform(local.platform)
            .ok_or(Status::UnsupportedOnPlatform)?;
        let settings = || {
            catch_unwind(AssertUnwindSafe(|| {
                host.as_ref().map(|d| d.settings()).unwrap_or_default()
            }))
            .map_err(|_| Status::Declined)
        };
        let apply = |change| {
            let delegate = host.as_ref().ok_or(Status::UnsupportedOnPlatform)?;
            catch_unwind(AssertUnwindSafe(|| delegate.apply(change)))
                .map_err(|_| Status::Declined)?
                .map_err(|err| match err {
                    RemoteHostError::Declined => Status::Declined,
                    RemoteHostError::LocalApprovalRequired => Status::LocalApprovalRequired,
                    RemoteHostError::UnsupportedOnPlatform => Status::UnsupportedOnPlatform,
                })
        };
        let mut changed_spaces = None;
        match &request.action {
            Action::FetchSnapshot => {}
            Action::SetLocalOnly(_) => return Err(Status::LocalApprovalRequired),
            Action::SetStartup(enabled) => apply(RemoteHostChange::Startup(*enabled))?,
            Action::SetAutoSync(enabled) => apply(RemoteHostChange::AutoSync(*enabled))?,
            Action::SetHotkeyPreset(name) => {
                let settings = settings()?;
                if settings.available_hotkey_presets.is_empty() {
                    return Err(Status::UnsupportedOnPlatform);
                }
                if !settings.available_hotkey_presets.contains(name) {
                    return Err(Status::InvalidRequest);
                }
                apply(RemoteHostChange::HotkeyPreset(name.clone()))?;
            }
            Action::SetWorkSafe(enabled) => {
                changed_spaces = Some(
                    self.persist_work_safe(*enabled)
                        .map_err(|_| Status::Declined)?,
                );
            }
            Action::SetIncomingPolicy { mode, limit_bytes } => {
                let policy = ClipboardDownloadPolicy {
                    mode: *mode,
                    limit_bytes: *limit_bytes,
                };
                self.set_clipboard_policy_for_circle(circle.circle_id(), policy, false)
                    .map_err(|_| Status::Declined)?;
            }
        }

        // Read under the original grant, but finish a committed Work Safe change
        // outside the Circle lock, even if a snapshot read failed.
        let settings = settings();
        let read = |scope| scopes.contains(&scope);
        let incoming = read(Scope::SyncPolicy)
            .then(|| {
                self.read_clipboard_policy(Some(circle.circle_id()))
                    .map(|policy| policy.effective)
            })
            .transpose();
        let work_safe = read(Scope::WorkSafe).then(|| {
            self.spaces_runtime
                .state
                .read()
                .expect("spaces lock")
                .work_safe
        });
        let activity = required.map(|scope| RemoteHostActivity {
            controller_device_id: peer,
            controller_name: controller.device_name.clone(),
            at_ms: now_unix_ms(),
            setting: match scope {
                Scope::Startup => "Launch at login",
                Scope::Hotkeys => "Keyboard shortcuts",
                Scope::WorkSafe => "Work Safe",
                Scope::SyncPolicy if matches!(request.action, Action::SetAutoSync(_)) => {
                    "Automatic sync"
                }
                Scope::SyncPolicy => "Incoming downloads",
                Scope::DiagnosticsRead => "Diagnostics",
            }
            .into(),
        });
        let delegate = activity.as_ref().and(host.as_ref()).cloned();
        drop(guard);
        drop(host);
        if let Some(next) = changed_spaces {
            self.finish_work_safe(&next);
        }
        if let Some(activity) = activity {
            self.record_remote_change(activity.clone());
            if let Some(delegate) = delegate {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    delegate.remote_change_recorded(&activity)
                }));
            }
        }
        let settings = settings?;
        let incoming = incoming.map_err(|_| Status::Declined)?;
        let diagnostics = read(Scope::DiagnosticsRead);
        let snapshot = RemoteHostSnapshot {
            host_device_id: local.device_id,
            host_name: local.device_name,
            platform,
            display_session: if diagnostics {
                settings.display_session
            } else {
                RemoteDisplaySession::Unknown
            },
            online: true,
            last_seen_ms: now_unix_ms(),
            authorized: true,
            startup_enabled: settings.startup_enabled.filter(|_| read(Scope::Startup)),
            hotkey_preset: settings.hotkey_preset.filter(|_| read(Scope::Hotkeys)),
            available_hotkey_presets: if read(Scope::Hotkeys) {
                settings.available_hotkey_presets
            } else {
                vec![]
            },
            work_safe,
            auto_sync: settings.auto_sync.filter(|_| read(Scope::SyncPolicy)),
            incoming_mode: incoming.map(|p| p.mode),
            limit_bytes: incoming.map(|p| p.limit_bytes),
            local_only_statuses: if diagnostics {
                settings.local_only_statuses
            } else {
                vec![]
            },
            granted_scopes: scopes,
        };
        if !snapshot.valid_settings() || !confirmed(&request.action, &snapshot) {
            return Err(Status::Declined);
        }
        Ok(snapshot)
    }

    pub async fn list_remote_hosts(self: &Arc<Self>) -> Result<Vec<RemoteHostInfo>, EngineError> {
        // Grants can change while a link stays open. Refresh online hosts in parallel,
        // so a new authorization is discoverable without a prior explicit fetch.
        let mut refresh = tokio::task::JoinSet::new();
        if phone(self.local_profile().platform) {
            let links = self.peer_links.read().await;
            for member in self.active_members() {
                let id = member.device_id;
                if RemoteHostPlatform::from_platform(member.platform).is_some()
                    && links.get(&id).is_some_and(|l| !l.is_closed())
                {
                    let engine = self.clone();
                    refresh.spawn(async move {
                        let response = engine
                            .request_remote_control(id, Action::FetchSnapshot)
                            .await;
                        (id, response.status)
                    });
                }
            }
        }
        let mut status = HashMap::new();
        while let Some(result) = refresh.join_next().await {
            let (id, state) =
                result.map_err(|_| EngineError::State("Host refresh interrupted".into()))?;
            status.insert(id, state);
        }
        let online = self.connected_peers().await;
        let guard = self.circle.read().expect("circle lock");
        let Some(circle) = guard.as_ref() else {
            return Ok(vec![]);
        };
        let mut hosts = Vec::new();
        for member in circle.active_members() {
            let id = member.device_id;
            if id == self.device_id() {
                continue;
            }
            let Some(platform) = RemoteHostPlatform::from_platform(member.platform) else {
                continue;
            };
            let online = online.iter().any(|(peer, _)| *peer == id)
                && status.get(&id) != Some(&Status::HostOffline);
            let mut snapshot =
                self.storage
                    .cached_remote_host(self.device_id(), circle.circle_id(), id)?;
            let authorized = if online {
                status.get(&id) == Some(&Status::Confirmed)
            } else {
                snapshot.as_ref().is_some_and(|s| s.authorized)
            };
            if !authorized {
                snapshot = None;
            }
            if let Some(cached) = &mut snapshot {
                cached.online = online;
                cached.authorized = authorized;
                cached.host_name.clone_from(&member.device_name);
            }
            let history = self.peer_diagnostics(id);
            let last_seen_ms = history
                .last_seen_ms
                .max(history.last_connected_ms)
                .max(snapshot.as_ref().map(|s| s.last_seen_ms))
                .or_else(|| member.endpoints.iter().map(|e| e.last_seen_ms).max());
            hosts.push(RemoteHostInfo {
                device_id: id.to_hex(),
                host_name: member.device_name.clone(),
                platform,
                online,
                last_seen_ms,
                authorized,
                snapshot,
            });
        }
        Ok(hosts)
    }

    pub async fn request_remote_control(
        &self,
        target: DeviceId,
        action: Action,
    ) -> RemoteControlResponse {
        let request_id = Uuid::new_v4();
        let fail = |status| response(request_id, target, status);
        let circle_id = {
            let guard = self.circle.read().expect("circle lock");
            let Some(circle) = guard.as_ref() else {
                return fail(Status::Unauthorized);
            };
            let peer = match self.remote_peer(circle, target) {
                Ok(p) => p,
                Err(status) => return fail(status),
            };
            if !phone(self.local_profile().platform) {
                return fail(Status::Unauthorized);
            }
            if RemoteHostPlatform::from_platform(peer.platform).is_none() {
                return fail(Status::UnsupportedOnPlatform);
            }
            circle.circle_id()
        };
        if !action.valid_parameters() {
            return fail(Status::InvalidRequest);
        }
        let link = self
            .peer_links
            .read()
            .await
            .get(&target)
            .cloned()
            .filter(|l| !l.is_closed());
        let _order;
        let wire_reply = if let Some(link) = &link {
            let Some(queue) = &link.remote_control else {
                return fail(Status::UnsupportedOnPlatform);
            };
            _order = queue.lock().await;
            let msg = WireMessage::RemoteControlRequest(RemoteControlRequest {
                request_id,
                target_device_id: target,
                action: action.clone(),
            });
            // One request, one reply on the same mutually authenticated stream.
            // No retry after an ambiguous timeout, especially for mutations.
            self.exchange_with_timeout(link, &msg, REMOTE_TIMEOUT).await
        } else {
            None
        };

        let guard = self.circle.read().expect("circle lock");
        let Some(peer) = guard
            .as_ref()
            .filter(|c| c.circle_id() == circle_id && c.is_active_member(&self.device_id()))
            .and_then(|c| c.find_member(&target))
        else {
            return fail(Status::Unauthorized);
        };
        let offline = || {
            let mut result = fail(Status::HostOffline);
            result.snapshot = self
                .storage
                .cached_remote_host(self.device_id(), circle_id, target)
                .ok()
                .flatten();
            if let Some(cached) = &mut result.snapshot {
                cached.online = false;
                cached.host_name.clone_from(&peer.device_name);
            }
            result
        };
        let Some(reply) = wire_reply else {
            return offline();
        };
        let WireMessage::RemoteControlResponse(reply) = reply else {
            return fail(Status::InvalidRequest);
        };
        if reply.host_device_id != target || reply.request_id != request_id {
            return fail(Status::InvalidRequest);
        }
        if reply.status != Status::Confirmed {
            if matches!(
                reply.status,
                Status::Unauthorized | Status::TeamPeerForbidden
            ) {
                let _ = self.storage.remove_remote_peer(target);
            }
            if reply.status == Status::HostOffline {
                return offline();
            }
            return fail(reply.status);
        }
        let Some(snapshot) = reply.snapshot else {
            return fail(Status::InvalidRequest);
        };
        self.confirm_remote_snapshot(circle_id, peer, request_id, &action, snapshot)
    }

    fn confirm_remote_snapshot(
        &self,
        circle_id: CircleId,
        peer: &DeviceProfile,
        request_id: Uuid,
        action: &Action,
        mut snapshot: RemoteHostSnapshot,
    ) -> RemoteControlResponse {
        let target = peer.device_id;
        if snapshot.host_device_id != target
            || Some(snapshot.platform) != RemoteHostPlatform::from_platform(peer.platform)
            || !snapshot.online
            || !snapshot.authorized
            || !snapshot.valid_settings()
            || !confirmed(action, &snapshot)
        {
            return response(request_id, target, Status::InvalidRequest);
        }
        snapshot.host_name.clone_from(&peer.device_name);
        snapshot.last_seen_ms = now_unix_ms();
        // A cache failure cannot undo or invalidate the host's confirmation.
        if self
            .storage
            .cache_remote_host(self.device_id(), circle_id, &snapshot)
            .is_err()
        {
            warn!("could not cache remote host status");
        }
        let mut result = response(request_id, target, Status::Confirmed);
        result.snapshot = Some(snapshot);
        result
    }
}

fn confirmed(action: &Action, state: &RemoteHostSnapshot) -> bool {
    match action {
        Action::FetchSnapshot => true,
        Action::SetStartup(v) => state.startup_enabled == Some(*v),
        Action::SetAutoSync(v) => state.auto_sync == Some(*v),
        Action::SetWorkSafe(v) => state.work_safe == Some(*v),
        Action::SetHotkeyPreset(name) => state.hotkey_preset.as_ref() == Some(name),
        Action::SetIncomingPolicy { mode, limit_bytes } => {
            state.incoming_mode == Some(*mode) && state.limit_bytes == Some(*limit_bytes)
        }
        Action::SetLocalOnly(_) => false,
    }
}
