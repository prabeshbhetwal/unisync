//! Pure-Rust X11 clipboard reader & multi-MIME ICCCM selection owner built on `x11rb`.
//!
//! Capabilities:
//! - Multi-MIME selection ownership (`TARGETS`, `TIMESTAMP`, `MULTIPLE`, `INCR`,
//!   `application/x-unisync-origin`, UTF-8 text, HTML, RTF, PNG/JPEG/BMP/TIFF images,
//!   and `text/uri-list` + `x-special/gnome-copied-files`).
//! - Privacy-first reading: inspects `TARGETS` and owner attribution (`WM_CLASS` / `_NET_WM_PID`)
//!   and evaluates `evaluate_capture_policy` BEFORE reading any sensitive clipboard bytes.
//! - Full `INCR` chunked transfer on both read and write so multi-megabyte images paste intact.
//! - Self-ownership awareness so UniSync never recaptures its own X11 clipboard writes.

use crate::media::{
    advertised_has_gnome_file_format, advertised_has_uri_list_format,
    decode_and_normalize_captured_image, decode_html_bytes, normalize_existing_linux_paths,
    parse_gnome_copied_files, parse_uri_list, resolve_linux_snapshot_disposition,
    text_preempts_linux_image, trim_rtf_nul_padding, LinuxCaptureSelection, LinuxImageFormat,
    LinuxSnapshotDisposition,
};
use crate::state::{
    clipboard_text_matches_expected, X11CommandQueue, X11OwnerGenerationFence, X11OwnerToken,
};
use crate::{LinuxClipboardSnapshot, LinuxPlatformError};
use std::collections::{HashMap, VecDeque};
use std::net::{Shutdown, TcpStream};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};
use tokio::io::unix::AsyncFd;
use tokio::sync::Notify;
use tracing::{debug, warn};
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardProbe, PrivacyPolicyConfig,
    ORIGIN_MARKER_MIME,
};
use unisync_protocol::PlatformKind;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xfixes::{ConnectionExt as XFixesConnectionExt, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, CreateWindowAux,
    EventMask, PropMode, Property, SelectionNotifyEvent, SelectionRequestEvent, Window,
    WindowClass, SELECTION_NOTIFY_EVENT,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

const MAX_READ_BYTES: usize = 64 * 1024 * 1024;
const TARGET_READ_TIMEOUT: Duration = Duration::from_millis(1500);
const OWNER_ACK_TIMEOUT: Duration = Duration::from_secs(3);
const INCR_STALE_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const PASSWORD_HINT_TARGET: &str = "x-kde-passwordManagerHint";

#[derive(Clone, Copy)]
struct X11Atoms {
    clipboard: Atom,
    targets: Atom,
    timestamp: Atom,
    multiple: Atom,
    incr: Atom,
    atom_pair: Atom,
    password_hint: Atom,
    ts_prop: Atom,
    origin_marker: Atom,
    net_wm_pid: Atom,
}

impl X11Atoms {
    fn intern(conn: &RustConnection) -> Result<Self, LinuxPlatformError> {
        let intern = |name: &str| -> Result<Atom, LinuxPlatformError> {
            let reply = conn
                .intern_atom(false, name.as_bytes())
                .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 intern {name}: {e}")))?
                .reply()
                .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 intern reply {name}: {e}")))?;
            Ok(reply.atom)
        };
        Ok(Self {
            clipboard: intern("CLIPBOARD")?,
            targets: intern("TARGETS")?,
            timestamp: intern("TIMESTAMP")?,
            multiple: intern("MULTIPLE")?,
            incr: intern("INCR")?,
            atom_pair: intern("ATOM_PAIR")?,
            password_hint: intern(PASSWORD_HINT_TARGET)?,
            ts_prop: intern("_UNISYNC_TS_PROP")?,
            origin_marker: intern(ORIGIN_MARKER_MIME)?,
            net_wm_pid: intern("_NET_WM_PID")?,
        })
    }
}

struct WritePayload {
    targets: Vec<(String, Vec<u8>)>,
    origin_value: Vec<u8>,
    cancelled: Arc<AtomicBool>,
}

struct PendingWriteCommand {
    payload: WritePayload,
    ack: mpsc::Sender<Result<(), LinuxPlatformError>>,
}

// Each successful OTP claim has a distinct identity, even for identical digits.
struct Otp {
    text: Option<String>,
    revoked: AtomicBool,
}

struct PendingClearCommand {
    otp: Arc<Otp>,
    ack: mpsc::Sender<Result<bool, LinuxPlatformError>>,
}

impl PendingClearCommand {
    fn matches(&self, current: Option<&ServedPayload>) -> bool {
        current
            .and_then(|payload| payload.otp.as_ref())
            .is_some_and(|otp| Arc::ptr_eq(otp, &self.otp))
    }
}

enum OwnerCommand {
    Write(PendingWriteCommand),
    Clear(PendingClearCommand),
}

impl OwnerCommand {
    fn cancel_with_error(self) {
        match self {
            OwnerCommand::Write(cmd) => {
                cmd.payload.cancelled.store(true, Ordering::Release);
                let _ = cmd.ack.send(Err(LinuxPlatformError::BackendUnavailable(
                    "X11 clipboard ownership write cancelled".into(),
                )));
            }
            OwnerCommand::Clear(cmd) => {
                let _ = cmd.ack.send(Err(LinuxPlatformError::BackendUnavailable(
                    "X11 clipboard clear cancelled".into(),
                )));
            }
        }
    }
}

fn extract_plain_text_from_targets(targets: &[(String, Vec<u8>)]) -> Option<String> {
    for wanted in [
        "UTF8_STRING",
        "text/plain;charset=utf-8",
        "text/plain; charset=utf-8",
        "text/plain",
        "STRING",
        "TEXT",
    ] {
        if let Some((_, bytes)) = targets
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        {
            let text = String::from_utf8_lossy(bytes).into_owned();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

// One write per connection, including while waiting for a late X11 reply.
// Never hold this lock across socket I/O or while waiting for an acknowledgment.
enum CommandPhase {
    Idle,
    Preparing(Instant),
    Submitted,
}

struct OwnerThreadShared {
    queue: X11CommandQueue<OwnerCommand>,
    phase: Mutex<CommandPhase>,
    otp: Mutex<Weak<Otp>>,
    owner_window: AtomicU32,
    has_payload: AtomicBool,
    socket: OnceLock<TcpStream>,
    wake: Notify,
}

impl OwnerThreadShared {
    fn attach_socket(&self, socket: TcpStream) -> Result<(), LinuxPlatformError> {
        // Pair registration with the timeout decision. If cancellation won
        // during connect, do not start waiting for the first atom reply.
        let _phase = lock_unpoisoned(&self.phase);
        if !self.token().can_claim_selection() {
            return Err(LinuxPlatformError::BackendUnavailable(
                "X11 connection cancelled during startup".into(),
            ));
        }
        self.socket.set(socket).map_err(|_| {
            LinuxPlatformError::BackendUnavailable("X11 socket already registered".into())
        })
    }

    // Serialize cancellation with the last local decision to issue a mutation.
    // From this point even a blocked x11rb call may have sent the request.
    fn begin_submission(&self, cancelled: &AtomicBool) -> bool {
        let mut phase = lock_unpoisoned(&self.phase);
        if !matches!(*phase, CommandPhase::Preparing(deadline) if Instant::now() < deadline)
            || !self.token().can_execute_write(cancelled)
        {
            return false;
        }
        *phase = CommandPhase::Submitted;
        true
    }

    fn complete<T>(&self, ack: mpsc::Sender<T>, result: T) -> bool {
        let mut phase = lock_unpoisoned(&self.phase);
        let delivered = ack.send(result).is_ok();
        *phase = CommandPhase::Idle;
        delivered
    }

    fn token(&self) -> &Arc<X11OwnerToken> {
        self.queue.token()
    }

    fn window(&self) -> Window {
        self.owner_window.load(Ordering::Acquire)
    }

    /// Cancels this owner lock-free and drains any queued commands without blocking on the
    /// queue mutex so timeout cancellation can NEVER deadlock against a stalled X11 worker.
    fn cancel(&self) {
        let drained = self.queue.cancel_and_drain();
        for cmd in drained {
            cmd.cancel_with_error();
        }
    }
}

struct X11OwnerHandle {
    display_key: String,
    shared: Arc<OwnerThreadShared>,
}

impl X11OwnerHandle {
    fn cancel_and_wake(&self) {
        self.shared.cancel();
        // Notify wakes an idle task. shutdown also interrupts x11rb blocked
        // on a reply, without waiting on any of the connection's locks.
        if let Some(socket) = self.shared.socket.get() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.shared.wake.notify_one();
    }
}

static X11_OWNER: OnceLock<Mutex<Option<Arc<X11OwnerHandle>>>> = OnceLock::new();
static X11_OWNER_FENCE: OnceLock<Arc<X11OwnerGenerationFence>> = OnceLock::new();

fn owner_slot() -> &'static Mutex<Option<Arc<X11OwnerHandle>>> {
    X11_OWNER.get_or_init(|| Mutex::new(None))
}

fn owner_fence() -> &'static Arc<X11OwnerGenerationFence> {
    X11_OWNER_FENCE.get_or_init(X11OwnerGenerationFence::new)
}

fn invalidate_owner_if_matching(shared: &Arc<OwnerThreadShared>) {
    let mut slot = lock_unpoisoned(owner_slot());
    if slot
        .as_ref()
        .is_some_and(|h| Arc::ptr_eq(&h.shared, shared))
    {
        slot.take();
    }
}

struct OwnerSlotGuard(Arc<X11OwnerHandle>);

impl Drop for OwnerSlotGuard {
    fn drop(&mut self) {
        let handle = &self.0;
        handle.shared.cancel();
        invalidate_owner_if_matching(&handle.shared);
    }
}

fn current_display_key() -> String {
    std::env::var("DISPLAY").unwrap_or_default()
}

/// Returns our active X11 selection owner window ID if we own one on the current `DISPLAY`.
pub fn our_owner_window_id() -> Option<Window> {
    let key = current_display_key();
    let guard = owner_slot().lock().ok()?;
    guard
        .as_ref()
        .filter(|h| h.display_key == key && h.shared.token().can_claim_selection())
        .map(|h| h.shared.window())
        .filter(|&window| window != NONE)
}

fn active_owner_handle_for_display(key: &str) -> Option<Arc<X11OwnerHandle>> {
    let guard = owner_slot().lock().ok()?;
    guard
        .as_ref()
        .filter(|h| h.display_key == key && h.shared.token().can_claim_selection())
        .cloned()
}

fn get_or_start_owner() -> Result<Arc<X11OwnerHandle>, LinuxPlatformError> {
    let key = current_display_key();
    if key.is_empty() {
        return Err(LinuxPlatformError::BackendUnavailable(
            "DISPLAY environment variable is not set".into(),
        ));
    }

    let mut guard = lock_unpoisoned(owner_slot());
    if let Some(existing) = guard.as_ref() {
        if existing.display_key == key && existing.shared.token().can_claim_selection() {
            return Ok(existing.clone());
        }
        // Only the exiting thread vacates its slot. Repeated retries must not
        // spawn replacements behind a stalled connection or interrupt a claim.
        let phase = lock_unpoisoned(&existing.shared.phase);
        if matches!(*phase, CommandPhase::Idle) {
            existing.cancel_and_wake();
        }
        return Err(LinuxPlatformError::BackendUnavailable(
            "previous X11 selection owner is still active".into(),
        ));
    }

    let token = owner_fence().issue();
    let shared = Arc::new(OwnerThreadShared {
        queue: X11CommandQueue::new(token),
        phase: Mutex::new(CommandPhase::Idle),
        otp: Mutex::new(Weak::new()),
        owner_window: AtomicU32::new(NONE),
        has_payload: AtomicBool::new(false),
        socket: OnceLock::new(),
        wake: Notify::new(),
    });
    let handle = Arc::new(X11OwnerHandle {
        display_key: key,
        shared,
    });
    let thread_handle = handle.clone();

    if let Err(err) = std::thread::Builder::new()
        .name("unisync-x11-selection".into())
        .spawn(move || {
            let guard = OwnerSlotGuard(thread_handle);
            let key = &guard.0.display_key;
            if let Err(err) = start_owner_thread(guard.0.shared.clone(), key) {
                warn!(display = key, "could not start X11 owner: {err}");
            }
        })
    {
        handle.shared.cancel();
        return Err(err.into());
    }

    *guard = Some(handle.clone());
    Ok(handle)
}

// Use x11rb's display parsing, address order and Xauthority lookup, but
// register the socket before waiting for even the initial setup reply.
fn connect_owner(
    shared: &OwnerThreadShared,
    key: &str,
) -> Result<(RustConnection, usize), LinuxPlatformError> {
    use x11rb::reexports::x11rb_protocol::{parse_display::parse_display, xauth::get_auth};
    use x11rb::rust_connection::DefaultStream;

    let display = parse_display(Some(key))
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("invalid X11 display: {e}")))?;
    let screen = usize::from(display.screen);
    for addr in display.connect_instruction() {
        let Ok((stream, (family, address))) = DefaultStream::connect(&addr) else {
            continue;
        };
        // shutdown(2) works on both TCP and Unix-domain display sockets.
        shared.attach_socket(TcpStream::from(stream.as_fd().try_clone_to_owned()?))?;
        let (name, data) = get_auth(family, &address, display.display)
            .ok()
            .flatten()
            .unwrap_or_default();
        let conn = RustConnection::connect_to_stream_with_auth_info(stream, screen, name, data)
            .map_err(|e| {
                LinuxPlatformError::BackendUnavailable(format!("X11 setup failed: {e}"))
            })?;
        return Ok((conn, screen));
    }
    Err(LinuxPlatformError::BackendUnavailable(format!(
        "cannot open X11 display {key}"
    )))
}

// All potentially blocking X11 operations, including connection setup, belong
// to the owner thread. Neither the slot mutex nor a caller is held up by X11.
fn start_owner_thread(shared: Arc<OwnerThreadShared>, key: &str) -> Result<(), LinuxPlatformError> {
    let (owner_conn, screen_num) = connect_owner(&shared, key)?;
    let atoms = X11Atoms::intern(&owner_conn)?;
    let screen = &owner_conn.setup().roots[screen_num];
    let root = screen.root;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    runtime.block_on(run_x11_owner_loop(owner_conn, atoms, shared, root, key))
}

fn create_owner_window(
    owner_conn: &RustConnection,
    root: Window,
) -> Result<Window, LinuxPlatformError> {
    let owner_window = owner_conn
        .generate_id()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 generate_id: {e}")))?;
    owner_conn
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            owner_window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 create_window: {e}")))?;
    owner_conn
        .flush()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 flush: {e}")))?;
    Ok(owner_window)
}

struct ActiveIncrTransfer {
    otp: Option<Arc<Otp>>,
    target: Atom,
    data: Arc<Vec<u8>>,
    offset: usize,
    last_progress: Instant,
}

struct ServedPayload {
    otp: Option<Arc<Otp>>,
    /// Atom -> payload bytes (includes `application/x-unisync-origin`)
    by_atom: HashMap<Atom, Arc<Vec<u8>>>,
    /// Ordered TARGETS list (`TARGETS`, `TIMESTAMP`, `MULTIPLE`, origin marker, offered MIME atoms)
    targets_list: Vec<Atom>,
    ownership_time: u32,
}

impl ServedPayload {
    fn revoked(&self) -> bool {
        self.otp
            .as_ref()
            .is_some_and(|otp| otp.revoked.load(Ordering::Acquire))
    }
}

fn unsubscribe_requestor(conn: &RustConnection, requestor: Window) {
    let _ = conn.change_window_attributes(
        requestor,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
    );
}

/// Obtains a genuine X11 server timestamp (ICCCM 2.1) by appending a zero-byte property on
/// our own window and reading `PropertyNotify.time`, buffering any unrelated events so none
/// are lost.
fn obtain_server_timestamp(
    conn: &RustConnection,
    atoms: X11Atoms,
    owner_window: Window,
    token: &X11OwnerToken,
    buffered_events: &mut VecDeque<Event>,
) -> u32 {
    if !token.can_claim_selection() {
        return CURRENT_TIME;
    }
    if conn
        .change_property8(
            PropMode::APPEND,
            owner_window,
            atoms.ts_prop,
            AtomEnum::STRING,
            &[],
        )
        .is_err()
        || conn.flush().is_err()
    {
        return CURRENT_TIME;
    }
    let deadline = Instant::now() + Duration::from_millis(80);
    while Instant::now() < deadline {
        if !token.can_claim_selection() {
            return CURRENT_TIME;
        }
        match conn.poll_for_event() {
            Ok(Some(Event::PropertyNotify(pn)))
                if pn.window == owner_window && pn.atom == atoms.ts_prop =>
            {
                return pn.time;
            }
            Ok(Some(other)) => buffered_events.push_back(other),
            Ok(None) => std::thread::sleep(Duration::from_millis(2)),
            Err(_) => break,
        }
    }
    CURRENT_TIME
}

async fn run_x11_owner_loop(
    conn: RustConnection,
    atoms: X11Atoms,
    shared: Arc<OwnerThreadShared>,
    root: Window,
    display_key: &str,
) -> Result<(), LinuxPlatformError> {
    let fd = conn.stream().as_fd().try_clone_to_owned()?;
    // SAFETY: AsyncFd exclusively owns this duplicated OwnedFd. Its descriptor
    // stays open and unchanged until Tokio deregisters it on drop.
    let socket = unsafe { AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE) }
        .map_err(std::io::Error::from)?;
    // Resolve every format before the first claim, when closing a stalled
    // connection cannot destroy an earlier selection. Later writes only look
    // up atoms locally, even when switching from text to images or files.
    let write_atoms = intern_write_targets(&conn)?;
    let mut current: Option<ServedPayload> = None;
    let mut incr_transfers: HashMap<(Window, Atom), ActiveIncrTransfer> = HashMap::new();
    let mut buffered_events: VecDeque<Event> = VecDeque::new();
    let max_chunk = (conn.maximum_request_bytes() / 2).clamp(4096, 128 * 1024);

    'owner_loop: loop {
        if !shared.token().can_claim_selection() {
            debug!(
                display = display_key,
                generation = shared.token().generation(),
                "X11 selection owner cancelled or superseded; exiting cleanly"
            );
            break 'owner_loop;
        }

        // Drain x11rb's internal queue before waiting for fd readiness. Notify
        // stores a permit even if the sender ran just before we started waiting.
        let event = loop {
            // A backlog of selection requests must not starve a revoked OTP's clear.
            if current.as_ref().is_some_and(ServedPayload::revoked) {
                shared.wake.notified().await;
                break None;
            }
            if let Some(ev) = buffered_events.pop_front() {
                break Some(ev);
            }
            match conn.poll_for_event() {
                Ok(Some(ev)) => break Some(ev),
                Ok(None) => {}
                Err(err) => {
                    warn!(display = display_key, "X11 selection owner disconnected: {err}");
                    break 'owner_loop;
                }
            }
            tokio::select! {
                _ = shared.wake.notified() => break None,
                ready = socket.readable() => ready?.clear_ready(),
            }
        };

        if !shared.token().can_claim_selection() {
            debug!(
                display = display_key,
                generation = shared.token().generation(),
                "X11 selection owner cancelled while waiting; exiting cleanly"
            );
            break 'owner_loop;
        }

        // Prune abandoned INCR transfers and release foreign-window event subscriptions
        if !incr_transfers.is_empty() {
            let stale_keys: Vec<(Window, Atom)> = incr_transfers
                .iter()
                .filter(|(_, tr)| tr.last_progress.elapsed() >= INCR_STALE_TIMEOUT)
                .map(|(k, _)| *k)
                .collect();
            for key in stale_keys {
                incr_transfers.remove(&key);
                let still_active_for_win = incr_transfers.keys().any(|(w, _)| *w == key.0);
                if !still_active_for_win {
                    unsubscribe_requestor(&conn, key.0);
                }
            }
        }

        let Some(event) = event else {
            // `pop_next()` drops the queue MutexGuard BEFORE returning so blocking X11 I/O
            // below NEVER holds the queue mutex (preventing timeout-cancellation deadlocks).
            while let Some(cmd) = shared.queue.pop_next() {
                if !shared.token().can_claim_selection() {
                    cmd.cancel_with_error();
                    break 'owner_loop;
                }
                match cmd {
                    OwnerCommand::Write(cmd) => {
                        let cancelled = || {
                            Err(LinuxPlatformError::BackendUnavailable(
                                "X11 clipboard ownership write cancelled".into(),
                            ))
                        };
                        if cmd.payload.cancelled.load(Ordering::Acquire) {
                            shared.complete(cmd.ack, cancelled());
                            continue;
                        }
                        if shared.window() == NONE {
                            let window = create_owner_window(&conn, root)?;
                            shared.owner_window.store(window, Ordering::Release);
                        }
                        let ts = obtain_server_timestamp(
                            &conn,
                            atoms,
                            shared.window(),
                            shared.token(),
                            &mut buffered_events,
                        );
                        if !shared.token().can_execute_write(&cmd.payload.cancelled) {
                            shared.complete(cmd.ack, cancelled());
                            if !shared.token().can_claim_selection() {
                                break 'owner_loop;
                            }
                            continue;
                        }
                        if ts == CURRENT_TIME {
                            shared.complete(
                                cmd.ack,
                                Err(LinuxPlatformError::BackendUnavailable(
                                    "missing X11 selection timestamp".into(),
                                )),
                            );
                            continue;
                        }
                        match install_served_payload(
                            &conn,
                            atoms,
                            &shared,
                            ts,
                            &write_atoms,
                            cmd.payload,
                        ) {
                            InstallOutcome::Installed(served) => {
                                // Keep active INCR transfers alive (they own Arc<Vec<u8>>) so an in-flight
                                // large paste finishes cleanly even if another remote clip arrives.
                                // Ordinary late claims must still serve their data. An
                                // unacknowledged OTP has no expiry tracking in the desktop
                                // worker and must never become readable after timeout.
                                // Publish before the caller can observe a successful write.
                                *lock_unpoisoned(&shared.otp) =
                                    served.otp.as_ref().map(Arc::downgrade).unwrap_or_default();
                                shared.has_payload.store(true, Ordering::Release);
                                let acknowledged = shared.complete(cmd.ack, Ok(()));
                                current = (acknowledged || served.otp.is_none()).then_some(served);
                                if current.is_none() {
                                    shared.has_payload.store(false, Ordering::Release);
                                }
                            }
                            InstallOutcome::Cancelled => {
                                shared.complete(cmd.ack, cancelled());
                                if !shared.token().can_claim_selection() {
                                    break 'owner_loop;
                                }
                            }
                            InstallOutcome::Failed(err) => {
                                shared.complete(cmd.ack, Err(err));
                            }
                        }
                    }
                    OwnerCommand::Clear(cmd) => {
                        if !cmd.matches(current.as_ref()) {
                            let _ = cmd.ack.send(Ok(false));
                            continue;
                        }
                        // Retire the payload even if X11 fails or already changed owners.
                        // Expiry never completes or cancels a concurrent write's phase.
                        current = None;
                        shared.has_payload.store(false, Ordering::Release);
                        *lock_unpoisoned(&shared.otp) = Weak::new();
                        let clear_res = release_matching_selection(&conn, atoms, &shared);
                        if matches!(clear_res, Ok(true)) {
                            let windows: Vec<Window> =
                                incr_transfers.keys().map(|(w, _)| *w).collect();
                            incr_transfers.clear();
                            for w in windows {
                                unsubscribe_requestor(&conn, w);
                            }
                            let _ = conn.flush();
                        }
                        let _ = cmd.ack.send(clear_res);
                    }
                }
            }
            continue;
        };

        match event {
            Event::SelectionRequest(req) => {
                handle_selection_request(
                    &conn,
                    atoms,
                    &req,
                    current.as_ref(),
                    &mut incr_transfers,
                    max_chunk,
                );
            }
            Event::PropertyNotify(prop) if prop.state == Property::DELETE => {
                let key = (prop.window, prop.atom);
                let mut finished = false;
                if let Some(tr) = incr_transfers.get_mut(&key) {
                    if tr.offset >= tr.data.len()
                        || tr
                            .otp
                            .as_ref()
                            .is_some_and(|otp| otp.revoked.load(Ordering::Acquire))
                    {
                        let _ = conn.change_property8(
                            PropMode::REPLACE,
                            prop.window,
                            prop.atom,
                            tr.target,
                            &[],
                        );
                        let _ = conn.flush();
                        finished = true;
                    } else {
                        let end = (tr.offset + max_chunk).min(tr.data.len());
                        let chunk = &tr.data[tr.offset..end];
                        tr.offset = end;
                        if conn
                            .change_property8(
                                PropMode::REPLACE,
                                prop.window,
                                prop.atom,
                                tr.target,
                                chunk,
                            )
                            .is_err()
                        {
                            finished = true;
                        } else {
                            tr.last_progress = Instant::now();
                            let _ = conn.flush();
                        }
                    }
                }
                if finished {
                    incr_transfers.remove(&key);
                    if !incr_transfers.keys().any(|(w, _)| *w == prop.window) {
                        unsubscribe_requestor(&conn, prop.window);
                        let _ = conn.flush();
                    }
                }
            }
            Event::SelectionClear(clear)
                if clear.selection == atoms.clipboard
                    && clear.owner == shared.window()
                    // Timestamp acquisition buffers events. An older SelectionClear
                    // must not discard a subsequent claim made on the same window.
                    && current.as_ref().is_some_and(|payload| {
                        if clear.time == payload.ownership_time {
                            // X11 timestamps have millisecond precision. A buffered
                            // loss and a confirmed reacquisition can have the same time.
                            conn.get_selection_owner(atoms.clipboard)
                                .ok()
                                .and_then(|cookie| cookie.reply().ok())
                                .is_some_and(|reply| reply.owner != shared.window())
                        } else {
                            clear.time.wrapping_sub(payload.ownership_time) < (1 << 31)
                        }
                    }) =>
            {
                current = None;
                shared.has_payload.store(false, Ordering::Release);
                *lock_unpoisoned(&shared.otp) = Weak::new();
                // An accepted transfer keeps its own payload until the requestor finishes.
                debug!("UniSync lost X11 CLIPBOARD ownership to another application");
            }
            _ => {}
        }
    }

    // Ensure any queued callers unblock immediately and destroy our unmapped owner window
    // (safely relinquishing CLIPBOARD only if we still owned it, never disturbing a newer owner).
    shared.cancel();
    for ((win, _), _) in incr_transfers.drain() {
        unsubscribe_requestor(&conn, win);
    }
    if shared.window() != NONE {
        let _ = conn.destroy_window(shared.window());
        let _ = conn.flush();
    }
    Ok(())
}

/// Release only our own window. If a different X11 client takes CLIPBOARD
/// between the owner query and DestroyWindow, its selection remains untouched.
fn release_matching_selection(
    conn: &RustConnection,
    atoms: X11Atoms,
    shared: &OwnerThreadShared,
) -> Result<bool, LinuxPlatformError> {
    let window = shared.window();
    let owner = conn
        .get_selection_owner(atoms.clipboard)
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("get_selection_owner: {e}")))?
        .reply()
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("get_selection_owner reply: {e}"))
        })?
        .owner;
    if window == NONE || owner != window {
        return Ok(false);
    }
    conn.destroy_window(window)
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("destroy_window: {e}")))?
        .check()
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("destroy_window reply: {e}"))
        })?;
    shared.owner_window.store(NONE, Ordering::Release);
    Ok(true)
}

enum InstallOutcome {
    Installed(ServedPayload),
    Cancelled,
    Failed(LinuxPlatformError),
}

fn intern_write_targets(
    conn: &RustConnection,
) -> Result<HashMap<&'static str, Atom>, LinuxPlatformError> {
    // Pipeline the fixed set emitted by the Linux clipboard writer in one round trip.
    let names = [
        "UTF8_STRING", "text/plain;charset=utf-8", "text/plain", "STRING", "TEXT",
        "text/html", "text/rtf", "application/rtf", "text/uri-list",
        "x-special/gnome-copied-files", PASSWORD_HINT_TARGET,
        LinuxImageFormat::Png.mime_type(),
        LinuxImageFormat::Jpeg.mime_type(),
        LinuxImageFormat::Bmp.mime_type(),
        LinuxImageFormat::Tiff.mime_type(),
    ];
    let mut requests = Vec::with_capacity(names.len());
    for name in names {
        let request = conn
            .intern_atom(false, name.as_bytes())
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("intern {name}: {e}")))?;
        requests.push((name, request));
    }
    let mut atoms = HashMap::with_capacity(names.len());
    for (name, request) in requests {
        let reply = request.reply().map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("intern reply {name}: {e}"))
        })?;
        atoms.insert(name, reply.atom);
    }
    Ok(atoms)
}

fn install_served_payload(
    conn: &RustConnection,
    atoms: X11Atoms,
    shared: &OwnerThreadShared,
    ownership_time: u32,
    write_atoms: &HashMap<&'static str, Atom>,
    payload: WritePayload,
) -> InstallOutcome {
    if !shared.token().can_execute_write(&payload.cancelled) {
        return InstallOutcome::Cancelled;
    }

    let otp = (payload.origin_value == b"unisync-otp").then(|| {
        Arc::new(Otp {
            text: extract_plain_text_from_targets(&payload.targets),
            revoked: AtomicBool::new(false),
        })
    });
    let mut by_atom: HashMap<Atom, Arc<Vec<u8>>> = HashMap::new();
    let mut targets_list = vec![
        atoms.targets,
        atoms.timestamp,
        atoms.multiple,
        atoms.origin_marker,
    ];
    by_atom.insert(atoms.origin_marker, Arc::new(payload.origin_value));

    for (name, bytes) in payload.targets {
        let Some(&atom) = write_atoms.get(name.as_str()) else {
            return InstallOutcome::Failed(LinuxPlatformError::InvalidPayload(
                "unsupported X11 clipboard target".into(),
            ));
        };
        if !targets_list.contains(&atom) {
            targets_list.push(atom);
        }
        by_atom.insert(atom, Arc::new(bytes));
    }

    if !shared.begin_submission(&payload.cancelled) {
        return InstallOutcome::Cancelled;
    }

    if let Err(e) = conn.set_selection_owner(shared.window(), atoms.clipboard, ownership_time) {
        return InstallOutcome::Failed(LinuxPlatformError::BackendUnavailable(format!(
            "set_selection_owner: {e}"
        )));
    }
    if let Err(e) = conn.flush() {
        return InstallOutcome::Failed(LinuxPlatformError::BackendUnavailable(format!(
            "x11 flush: {e}"
        )));
    }

    let owner = match conn.get_selection_owner(atoms.clipboard) {
        Ok(cookie) => match cookie.reply() {
            Ok(reply) => reply.owner,
            Err(e) => {
                return InstallOutcome::Failed(LinuxPlatformError::BackendUnavailable(format!(
                    "get_selection_owner reply: {e}"
                )));
            }
        },
        Err(e) => {
            return InstallOutcome::Failed(LinuxPlatformError::BackendUnavailable(format!(
                "get_selection_owner: {e}"
            )));
        }
    };

    // A late successful claim still needs its payload. Never try to undo it
    // by destroying the window, reclaiming ownership or clearing CLIPBOARD.
    if owner != shared.window() {
        return InstallOutcome::Failed(LinuxPlatformError::BackendUnavailable(
            "failed to acquire X11 CLIPBOARD selection ownership".into(),
        ));
    }

    InstallOutcome::Installed(ServedPayload {
        otp,
        by_atom,
        targets_list,
        ownership_time,
    })
}

fn send_selection_notify(
    conn: &RustConnection,
    req: &SelectionRequestEvent,
    property: Atom,
) {
    let notify = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: req.time,
        requestor: req.requestor,
        selection: req.selection,
        target: req.target,
        property,
    };
    let _ = conn.send_event(false, req.requestor, EventMask::NO_EVENT, notify);
    let _ = conn.flush();
}

struct TargetRequest {
    requestor: Window,
    target: Atom,
    property: Atom,
}

fn fulfill_single_target(
    conn: &RustConnection,
    atoms: X11Atoms,
    req: TargetRequest,
    served: &ServedPayload,
    incr_transfers: &mut HashMap<(Window, Atom), ActiveIncrTransfer>,
    max_chunk: usize,
) -> bool {
    // MULTIPLE can block on a property reply between the request and each target.
    if served.revoked() {
        return false;
    }
    let TargetRequest {
        requestor,
        target,
        property,
    } = req;
    if target == atoms.targets {
        return conn
            .change_property32(
                PropMode::REPLACE,
                requestor,
                property,
                AtomEnum::ATOM,
                &served.targets_list,
            )
            .is_ok();
    }
    if target == atoms.timestamp {
        return conn
            .change_property32(
                PropMode::REPLACE,
                requestor,
                property,
                AtomEnum::INTEGER,
                &[served.ownership_time],
            )
            .is_ok();
    }
    let Some(data) = served.by_atom.get(&target) else {
        return false;
    };
    if data.len() <= max_chunk {
        return conn
            .change_property8(PropMode::REPLACE, requestor, property, target, data)
            .is_ok();
    }

    // Large payload -> ICCCM INCR protocol
    let _ = conn.change_window_attributes(
        requestor,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    );
    let total_u32 = u32::try_from(data.len()).unwrap_or(u32::MAX);
    if conn
        .change_property32(
            PropMode::REPLACE,
            requestor,
            property,
            atoms.incr,
            &[total_u32],
        )
        .is_err()
    {
        return false;
    }
    incr_transfers.insert(
        (requestor, property),
        ActiveIncrTransfer {
            otp: served.otp.clone(),
            target,
            data: data.clone(),
            offset: 0,
            last_progress: Instant::now(),
        },
    );
    true
}

fn handle_selection_request(
    conn: &RustConnection,
    atoms: X11Atoms,
    req: &SelectionRequestEvent,
    current: Option<&ServedPayload>,
    incr_transfers: &mut HashMap<(Window, Atom), ActiveIncrTransfer>,
    max_chunk: usize,
) {
    let Some(served) = current.filter(|payload| !payload.revoked()) else {
        send_selection_notify(conn, req, NONE);
        return;
    };
    if req.selection != atoms.clipboard {
        send_selection_notify(conn, req, NONE);
        return;
    }

    if req.target == atoms.multiple {
        if req.property == NONE {
            send_selection_notify(conn, req, NONE);
            return;
        }
        let pairs_opt = conn
            .get_property(false, req.requestor, req.property, AtomEnum::ANY, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|it| it.collect::<Vec<u32>>()));
        let Some(mut pairs) = pairs_opt else {
            send_selection_notify(conn, req, NONE);
            return;
        };
        for chunk in pairs.as_chunks_mut::<2>().0 {
            let sub_target = chunk[0];
            let sub_prop = chunk[1];
            if sub_prop == NONE
                || !fulfill_single_target(
                    conn,
                    atoms,
                    TargetRequest {
                        requestor: req.requestor,
                        target: sub_target,
                        property: sub_prop,
                    },
                    served,
                    incr_transfers,
                    max_chunk,
                )
            {
                chunk[1] = NONE;
            }
        }
        let _ = conn.change_property32(
            PropMode::REPLACE,
            req.requestor,
            req.property,
            atoms.atom_pair,
            &pairs,
        );
        send_selection_notify(conn, req, req.property);
        return;
    }

    // Per ICCCM 2.2: obsolete clients may pass property=NONE, meaning use target as property.
    let dest_prop = if req.property == NONE {
        req.target
    } else {
        req.property
    };
    if fulfill_single_target(
        conn,
        atoms,
        TargetRequest {
            requestor: req.requestor,
            target: req.target,
            property: dest_prop,
        },
        served,
        incr_transfers,
        max_chunk,
    ) {
        send_selection_notify(conn, req, dest_prop);
    } else {
        send_selection_notify(conn, req, NONE);
    }
}

fn dispatch_owner_command<T>(
    handle: &Arc<X11OwnerHandle>,
    cmd: OwnerCommand,
    cmd_cancelled: &Arc<AtomicBool>,
    ack_rx: mpsc::Receiver<Result<T, LinuxPlatformError>>,
    timeout: Duration,
    timeout_msg: &'static str,
) -> Result<T, LinuxPlatformError> {
    let deadline = Instant::now() + timeout;
    {
        let mut phase = lock_unpoisoned(&handle.shared.phase);
        if !matches!(*phase, CommandPhase::Idle) {
            return Err(LinuxPlatformError::BackendUnavailable(
                "X11 selection owner is busy".into(),
            ));
        }
        *phase = CommandPhase::Preparing(deadline);
    }
    let enqueued = handle
        .shared
        .queue
        .enqueue_or_cancel(cmd, OwnerCommand::cancel_with_error);
    if !enqueued {
        return Err(LinuxPlatformError::BackendUnavailable(
            "X11 selection owner cancelled before command enqueue".into(),
        ));
    }

    handle.shared.wake.notify_one();
    wait_for_owner_ack(handle, cmd_cancelled, ack_rx, deadline, timeout_msg)
}

fn wait_for_owner_ack<T>(
    handle: &X11OwnerHandle,
    cmd_cancelled: &AtomicBool,
    ack_rx: mpsc::Receiver<Result<T, LinuxPlatformError>>,
    deadline: Instant,
    timeout_msg: &'static str,
) -> Result<T, LinuxPlatformError> {
    match ack_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(res) => res,
        Err(_) => {
            let phase = lock_unpoisoned(&handle.shared.phase);
            // complete() publishes the result under this lock before admitting
            // another command. A racing ack must not cancel that newer command.
            if let Ok(result) = ack_rx.try_recv() {
                return result;
            }
            if matches!(*phase, CommandPhase::Submitted) {
                // Disconnect under the phase lock, so a late complete() cannot
                // race with the caller's decision to abandon this write.
                drop(ack_rx);
                return Err(LinuxPlatformError::BackendUnavailable(format!(
                    "{timeout_msg}; request may have been sent, outcome indeterminate"
                )));
            }
            cmd_cancelled.store(true, Ordering::Release);
            // A window exists before timestamp and target atom queries. Only
            // a previously installed selection requires keeping the socket.
            if !handle.shared.has_payload.load(Ordering::Acquire) {
                handle.cancel_and_wake();
            }
            Err(LinuxPlatformError::BackendUnavailable(format!(
                "{timeout_msg}; cancelled before submission"
            )))
        }
    }
}

/// Waits for X11 ownership confirmation. A timeout after submission cannot revoke the claim.
pub fn write_x11_targets(
    targets: Vec<(String, Vec<u8>)>,
    origin_value: Vec<u8>,
) -> Result<(), LinuxPlatformError> {
    let handle = get_or_start_owner()?;
    let (ack_tx, ack_rx) = mpsc::channel();
    let cmd_cancelled = Arc::new(AtomicBool::new(false));
    let cmd = OwnerCommand::Write(PendingWriteCommand {
        payload: WritePayload {
            targets,
            origin_value,
            cancelled: cmd_cancelled.clone(),
        },
        ack: ack_tx,
    });
    dispatch_owner_command(
        &handle,
        cmd,
        &cmd_cancelled,
        ack_rx,
        OWNER_ACK_TIMEOUT,
        "timed out waiting for X11 clipboard ownership",
    )
}

/// Revoke immediately, then wait only for confirmation of the X11 release.
pub fn clear_x11_if_matches(expected: &str) -> Result<bool, LinuxPlatformError> {
    let Some(handle) = active_owner_handle_for_display(&current_display_key()) else {
        return Ok(false);
    };
    revoke_matching_otp(&handle.shared, expected, OWNER_ACK_TIMEOUT)
}

fn revoke_matching_otp(
    shared: &OwnerThreadShared,
    expected: &str,
    timeout: Duration,
) -> Result<bool, LinuxPlatformError> {
    let deadline = Instant::now() + timeout;
    let Some(otp) = lock_unpoisoned(&shared.otp).upgrade() else {
        return Ok(false);
    };
    if !clipboard_text_matches_expected(otp.text.as_deref(), expected)
        || otp.revoked.swap(true, Ordering::AcqRel)
    {
        return Ok(false);
    }

    // Queue even behind a stalled write. Dropping the receiver on timeout must
    // never cancel expiry, and the worker rechecks identity before any X11 I/O.
    let (ack, rx) = mpsc::channel();
    let cmd = OwnerCommand::Clear(PendingClearCommand { otp, ack });
    if !shared
        .queue
        .enqueue_or_cancel(cmd, OwnerCommand::cancel_with_error)
    {
        return Err(LinuxPlatformError::BackendUnavailable(
            "X11 owner cancelled before clipboard clear".into(),
        ));
    }
    shared.wake.notify_one();
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("X11 clipboard clear unconfirmed: {e}"))
        })?
}

// -----------------------------------------------------------------------------
// X11 Reader (Privacy-First TARGETS Probe + Owner Attribution + INCR Support)
// -----------------------------------------------------------------------------

fn read_owner_attribution(
    conn: &RustConnection,
    atoms: X11Atoms,
    start_win: Window,
) -> (Option<String>, Option<String>) {
    let mut win = start_win;
    for _ in 0..6 {
        if win == NONE {
            break;
        }
        // Check WM_CLASS (`instance\0Class\0`)
        if let Ok(cookie) = conn.get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256) {
            if let Ok(reply) = cookie.reply() {
                if !reply.value.is_empty() {
                    let parts: Vec<String> = reply
                        .value
                        .split(|&b| b == 0)
                        .filter(|s| !s.is_empty())
                        .map(|s| String::from_utf8_lossy(s).into_owned())
                        .collect();
                    if let Some(instance) = parts.first() {
                        let class_name = parts.get(1).unwrap_or(instance);
                        return (Some(instance.clone()), Some(class_name.clone()));
                    }
                }
            }
        }
        // Fallback: _NET_WM_PID -> /proc/<pid>/comm
        if let Ok(cookie) = conn.get_property(false, win, atoms.net_wm_pid, AtomEnum::CARDINAL, 0, 1) {
            if let Ok(reply) = cookie.reply() {
                if let Some(pid) = reply.value32().and_then(|mut it| it.next()) {
                    if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
                        let clean = comm.trim().to_string();
                        if !clean.is_empty() {
                            return (Some(clean.clone()), Some(clean));
                        }
                    }
                }
            }
        }
        match conn.query_tree(win).ok().and_then(|c| c.reply().ok()) {
            Some(tree) if tree.parent != NONE && tree.parent != tree.root => win = tree.parent,
            _ => break,
        }
    }
    // Selection owners often use a hidden window with no WM_CLASS or _NET_WM_PID.
    // XRes can identify the local client that created that window.
    use x11rb::protocol::res::{query_client_ids, ClientIdMask, ClientIdSpec};
    let spec = [ClientIdSpec {
        client: start_win,
        mask: ClientIdMask::LOCAL_CLIENT_PID,
    }];
    let process_name = query_client_ids(conn, &spec)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| {
            reply
                .ids
                .into_iter()
                .find(|id| id.spec.mask == ClientIdMask::LOCAL_CLIENT_PID)
                .and_then(|id| id.value.first().copied())
        })
        .filter(|pid| *pid > 0)
        .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/exe")).ok())
        .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()));
    (process_name.clone(), process_name)
}

fn read_selection_target_raw(
    conn: &RustConnection,
    atoms: X11Atoms,
    req_win: Window,
    owner_before: Window,
    target: Atom,
) -> Result<Option<(Atom, u8, Vec<u8>)>, LinuxPlatformError> {
    // This private request window can use the target atom as its reply property.
    // Different targets therefore cannot overwrite one another's replies.
    let property = target;
    let metadata =
        target == atoms.targets || target == atoms.password_hint || target == atoms.timestamp;
    let _ = conn.delete_property(req_win, property);
    conn.convert_selection(req_win, atoms.clipboard, target, property, CURRENT_TIME)
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("convert_selection: {e}")))?;
    conn.flush()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 flush: {e}")))?;

    let deadline = Instant::now() + TARGET_READ_TIMEOUT;
    let mut sleep_ms = 1u64;
    let mut checks = 0u32;

    // Only a matching SelectionNotify completes this request. A late reply for
    // a timed-out format has its own target and property.
    let notified_prop = 'wait: loop {
        while let Some(ev) = conn
            .poll_for_event()
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 poll_for_event: {e}")))?
        {
            if let Event::SelectionNotify(sn) = ev {
                if sn.requestor == req_win && sn.selection == atoms.clipboard && sn.target == target {
                    if sn.property == NONE {
                        return Ok(None);
                    }
                    if sn.property == property {
                        break 'wait sn.property;
                    }
                }
            }
        }
        // Fast bail-out if selection owner changed or exited while waiting (prevents 1.5s stall)
        checks += 1;
        if checks.is_multiple_of(4) {
            let cur_owner = conn
                .get_selection_owner(atoms.clipboard)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| r.owner);
            if cur_owner != Some(owner_before) {
                return Err(LinuxPlatformError::TornRead);
            }
        }
        if Instant::now() >= deadline {
            return Err(LinuxPlatformError::ReadTimedOut);
        }
        std::thread::sleep(Duration::from_millis(sleep_ms));
        sleep_ms = (sleep_ms * 2).min(15);
    };

    let reply = conn
        .get_property(true, req_win, notified_prop, AtomEnum::ANY, 0, (MAX_READ_BYTES / 4) as u32)
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("get_property: {e}")))?
        .reply()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("get_property reply: {e}")))?;

    if reply.type_ == NONE {
        return Err(LinuxPlatformError::InvalidPayload(
            "X11 selection reply contained no property".into(),
        ));
    }
    if reply.bytes_after != 0 {
        if metadata {
            return Err(LinuxPlatformError::InvalidPayload(
                "X11 selection metadata exceeded the clipboard read limit".into(),
            ));
        }
        return Ok(None);
    }

    if reply.type_ != atoms.incr {
        return Ok(Some((reply.type_, reply.format, reply.value)));
    }

    // Receive ICCCM INCR chunked payload
    let mut accumulated = Vec::new();
    let mut final_type = target;
    let mut final_format = 8u8;
    let incr_deadline = Instant::now() + Duration::from_secs(8);
    let mut incr_sleep = 1u64;

    loop {
        let mut saw_new_value = false;
        while let Some(ev) = conn
            .poll_for_event()
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 incr poll: {e}")))?
        {
            if let Event::PropertyNotify(pn) = ev {
                if pn.window == req_win && pn.atom == notified_prop && pn.state == Property::NEW_VALUE {
                    saw_new_value = true;
                }
            }
        }
        if saw_new_value {
            incr_sleep = 1;
            let chunk_reply = conn
                .get_property(true, req_win, notified_prop, AtomEnum::ANY, 0, (MAX_READ_BYTES / 4) as u32)
                .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("incr get_property: {e}")))?
                .reply()
                .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("incr get_property reply: {e}")))?;
            if chunk_reply.type_ == NONE {
                continue;
            }
            if chunk_reply.value.is_empty() && chunk_reply.bytes_after == 0 {
                break;
            }
            if chunk_reply.bytes_after != 0
                || accumulated.len().saturating_add(chunk_reply.value.len()) > MAX_READ_BYTES
            {
                if metadata {
                    return Err(LinuxPlatformError::InvalidPayload(
                        "X11 INCR metadata exceeded the clipboard read limit".into(),
                    ));
                }
                // Each requested format has its own property. Other formats may still fit.
                return Ok(None);
            }
            final_type = chunk_reply.type_;
            final_format = chunk_reply.format;
            accumulated.extend_from_slice(&chunk_reply.value);
            let _ = conn.flush();
        } else {
            if Instant::now() >= incr_deadline {
                return Err(LinuxPlatformError::ReadTimedOut);
            }
            std::thread::sleep(Duration::from_millis(incr_sleep));
            incr_sleep = (incr_sleep * 2).min(15);
        }
    }

    Ok(Some((final_type, final_format, accumulated)))
}

fn read_optional_selection_target(
    conn: &RustConnection,
    atoms: X11Atoms,
    window: Window,
    owner: Window,
    target: Atom,
) -> Result<Option<(Atom, u8, Vec<u8>)>, LinuxPlatformError> {
    match read_selection_target_raw(conn, atoms, window, owner, target) {
        Err(LinuxPlatformError::ReadTimedOut) => Ok(None),
        result => result,
    }
}

fn find_advertised_atom(
    advertised: &[(String, Atom)],
    candidates: &[&str],
) -> Option<(String, Atom)> {
    for &wanted in candidates {
        if let Some((name, atom)) = advertised
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(wanted))
        {
            return Some((name.clone(), *atom));
        }
    }
    None
}

/// Event-driven XFixes clipboard change watcher.
///
/// Receives `XFixesSelectionNotify` whenever any X11 application claims `CLIPBOARD`,
/// eliminating redundant `ConvertSelection` polling on unchanged clipboards while detecting
/// new copies in milliseconds.
pub struct X11ChangeWatcher {
    display_key: String,
    conn: RustConnection,
    clipboard_atom: Atom,
    initial_pending: bool,
}

impl X11ChangeWatcher {
    pub fn try_connect() -> Option<Self> {
        let key = current_display_key();
        if key.is_empty() {
            return None;
        }
        let (conn, screen_num) = RustConnection::connect(Some(&key)).ok()?;
        let clipboard_atom = conn
            .intern_atom(false, b"CLIPBOARD")
            .ok()?
            .reply()
            .ok()?
            .atom;
        // Initialize XFixes extension and subscribe to CLIPBOARD ownership changes
        conn.xfixes_query_version(5, 0).ok()?.reply().ok()?;
        let root = conn.setup().roots[screen_num].root;
        conn.xfixes_select_selection_input(
            root,
            clipboard_atom,
            SelectionEventMask::SET_SELECTION_OWNER,
        )
        .ok()?;
        conn.flush().ok()?;
        Some(Self {
            display_key: key,
            conn,
            clipboard_atom,
            initial_pending: true,
        })
    }

    /// Marks a change pending so a retried read (e.g. after `TornRead`) is not lost.
    pub fn mark_pending(&mut self) {
        self.initial_pending = true;
    }

    /// Returns whether a read is needed and whether the watcher reported a non-self change.
    pub fn poll_changed(&mut self) -> Result<(bool, bool), LinuxPlatformError> {
        if self.display_key != current_display_key() {
            return Err(LinuxPlatformError::BackendUnavailable(
                "X11 DISPLAY changed".into(),
            ));
        }
        let mut changed = false;
        let our_win = our_owner_window_id();
        while let Some(ev) = self.conn.poll_for_event().map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("xfixes poll_for_event: {e}"))
        })? {
            if let Event::XfixesSelectionNotify(sn) = ev {
                if sn.selection == self.clipboard_atom
                    && sn.owner != NONE
                    && our_win != Some(sn.owner)
                {
                    changed = true;
                }
            }
        }
        Ok((std::mem::take(&mut self.initial_pending) || changed, changed))
    }
}

/// Reads a full multi-format snapshot from the X11 `CLIPBOARD` selection using `x11rb`.
///
/// Evaluates `evaluate_capture_policy` strictly BEFORE reading any payload target bytes.
pub fn read_x11_snapshot(
    policy: &PrivacyPolicyConfig,
) -> Result<Option<LinuxClipboardSnapshot>, LinuxPlatformError> {
    let key = current_display_key();
    if key.is_empty() {
        return Err(LinuxPlatformError::BackendUnavailable(
            "DISPLAY environment variable is not set".into(),
        ));
    }

    let (conn, screen_num) = RustConnection::connect(Some(&key)).map_err(|e| {
        LinuxPlatformError::BackendUnavailable(format!("cannot open X11 display {key}: {e}"))
    })?;
    let atoms = X11Atoms::intern(&conn)?;

    let owner_before = conn
        .get_selection_owner(atoms.clipboard)
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("get_selection_owner: {e}")))?
        .reply()
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("get_selection_owner reply: {e}"))
        })?
        .owner;
    if owner_before == NONE {
        return Ok(None);
    }
    if our_owner_window_id() == Some(owner_before) {
        return Ok(None);
    }

    let screen = &conn.setup().roots[screen_num];
    let req_win = conn
        .generate_id()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 generate_id: {e}")))?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        req_win,
        screen.root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 create_window: {e}")))?;
    conn.flush()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 flush: {e}")))?;

    let result = read_x11_snapshot_with_window(&conn, atoms, req_win, owner_before, policy);
    let _ = conn.destroy_window(req_win);
    let _ = conn.flush();
    result
}

fn read_selection_timestamp(
    conn: &RustConnection,
    atoms: X11Atoms,
    window: Window,
    owner: Window,
) -> Result<Option<u32>, LinuxPlatformError> {
    match read_optional_selection_target(conn, atoms, window, owner, atoms.timestamp) {
        Ok(Some((kind, 32, bytes))) if kind == u32::from(AtomEnum::INTEGER) => {
            Ok(bytes.try_into().ok().map(u32::from_ne_bytes))
        }
        Ok(_) | Err(LinuxPlatformError::InvalidPayload(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

fn verify_selection_unchanged(
    conn: &RustConnection,
    atoms: X11Atoms,
    window: Window,
    owner: Window,
    timestamp: Option<u32>,
) -> Result<(), LinuxPlatformError> {
    if timestamp.is_some() && read_selection_timestamp(conn, atoms, window, owner)? != timestamp {
        return Err(LinuxPlatformError::TornRead);
    }
    let actual = conn
        .get_selection_owner(atoms.clipboard)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.owner);
    if actual != Some(owner) {
        return Err(LinuxPlatformError::TornRead);
    }
    Ok(())
}

fn decode_x11_text(kind: Atom, bytes: &[u8]) -> String {
    if kind == u32::from(AtomEnum::STRING) {
        bytes.iter().copied().map(char::from).collect()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn read_x11_snapshot_with_window(
    conn: &RustConnection,
    atoms: X11Atoms,
    req_win: Window,
    owner_before: Window,
    policy: &PrivacyPolicyConfig,
) -> Result<Option<LinuxClipboardSnapshot>, LinuxPlatformError> {
    let (source_app_id, source_app_name) = read_owner_attribution(conn, atoms, owner_before);

    // Get the advertised formats before asking the owner for any clipboard content.
    let targets = read_selection_target_raw(conn, atoms, req_win, owner_before, atoms.targets)?;
    let mut advertised: Vec<(String, Atom)> = Vec::new();
    if let Some((target_type, format, raw_atoms)) = &targets {
        if *target_type != u32::from(AtomEnum::ATOM) || *format != 32 || raw_atoms.len() % 4 != 0 {
            return Err(LinuxPlatformError::InvalidPayload("invalid X11 TARGETS reply".into()));
        }
        let cookies: Result<Vec<_>, _> = raw_atoms
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| u32::from_ne_bytes(*chunk))
            .filter(|atom| *atom != NONE)
            .map(|atom| conn.get_atom_name(atom).map(|cookie| (atom, cookie)))
            .collect();
        for (atom, cookie) in cookies.map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("X11 format lookup failed: {e}"))
        })? {
            let reply = cookie.reply().map_err(|e| {
                LinuxPlatformError::BackendUnavailable(format!("X11 format lookup failed: {e}"))
            })?;
            advertised.push((String::from_utf8_lossy(&reply.name).into_owned(), atom));
        }
    } else {
        // Some older selection owners explicitly refuse TARGETS. Probe the KDE privacy
        // marker before falling back to a legacy text target.
        if read_selection_target_raw(conn, atoms, req_win, owner_before, atoms.password_hint)?
            .is_some()
        {
            return Err(LinuxPlatformError::ProtectedSelection);
        }
    }

    let advertised_formats: Vec<String> = advertised.iter().map(|(n, _)| n.clone()).collect();
    let probe = ClipboardProbe {
        platform: Some(PlatformKind::Linux),
        advertised_formats: advertised_formats.clone(),
        source_app_id,
        source_app_name,
        ..Default::default()
    };

    // Fail closed if user configured excluded apps and X11 owner attribution is unavailable.
    if probe.source_app_name.is_none()
        && probe.source_app_id.is_none()
        && (!policy.excluded_app_substrings.is_empty() || !policy.excluded_app_ids.is_empty())
    {
        return Err(LinuxPlatformError::AttributionUnavailable);
    }

    if let CaptureDecision::Ignore { reason } = evaluate_capture_policy(&probe, policy) {
        return if reason == "self_origin_marker" {
            Ok(None)
        } else {
            Err(LinuxPlatformError::ProtectedSelection)
        };
    }

    // Some X11 owners return clipboard data for an unrecognized target.
    let timestamp = if advertised.iter().any(|(_, atom)| *atom == atoms.timestamp) {
        read_selection_timestamp(conn, atoms, req_win, owner_before)?
    } else {
        None
    };

    // 2. Check File targets (`x-special/gnome-copied-files`, `text/uri-list`)
    let mut has_file_uri = false;
    let mut raw_file_paths = Vec::new();
    if advertised_has_gnome_file_format(&advertised_formats) {
        if let Some((_, atom)) = find_advertised_atom(&advertised, &["x-special/gnome-copied-files"]) {
            if let Some((_, _, bytes)) =
                read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
            {
                let parsed = parse_gnome_copied_files(&bytes);
                has_file_uri |= parsed.has_file_uri;
                raw_file_paths.extend(parsed.paths);
            }
        }
    }
    if raw_file_paths.is_empty() && advertised_has_uri_list_format(&advertised_formats) {
        if let Some((_, atom)) = find_advertised_atom(&advertised, &["text/uri-list"]) {
            if let Some((_, _, bytes)) =
                read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
            {
                let parsed = parse_uri_list(&bytes);
                has_file_uri |= parsed.has_file_uri;
                raw_file_paths.extend(parsed.paths);
            }
        }
    }
    let existing_files = normalize_existing_linux_paths(raw_file_paths);

    // If file formats are advertised (and confirmed file://), do not waste work reading images/text
    if advertised_has_gnome_file_format(&advertised_formats) || has_file_uri {
        verify_selection_unchanged(conn, atoms, req_win, owner_before, timestamp)?;
        return match resolve_linux_snapshot_disposition(
            &advertised_formats,
            has_file_uri,
            !existing_files.is_empty(),
            None,
            None,
            None,
            false,
        ) {
            LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::Files) => {
                Ok(Some(LinuxClipboardSnapshot {
                    probe,
                    files: existing_files,
                    ..Default::default()
                }))
            }
            _ => Ok(None),
        };
    }

    // 3. Read plain text first so optional rich formats can time out safely.
    let mut plain_text = None;
    for text_target in [
        "UTF8_STRING",
        "text/plain;charset=utf-8",
        "text/plain; charset=utf-8",
        "text/plain",
        "STRING",
        "TEXT",
    ] {
        if let Some((_, atom)) = find_advertised_atom(&advertised, &[text_target]) {
            if let Some((kind, _, bytes)) =
                read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
            {
                let s = decode_x11_text(kind, &bytes);
                if !s.is_empty() {
                    plain_text = Some(s);
                    break;
                }
            }
        }
    }

    let html = if let Some((_, atom)) =
        find_advertised_atom(&advertised, &["text/html", "text/html;charset=utf-8"])
    {
        read_optional_selection_target(conn, atoms, req_win, owner_before, atom)?
            .and_then(|(_, _, bytes)| decode_html_bytes(&bytes))
    } else {
        None
    };

    let rtf = if let Some((_, atom)) =
        find_advertised_atom(&advertised, &["text/rtf", "application/rtf"])
    {
        read_optional_selection_target(conn, atoms, req_win, owner_before, atom)?
            .and_then(|(_, _, bytes)| trim_rtf_nul_padding(bytes))
    } else {
        None
    };

    // 4. Only read Image targets (PNG > JPEG > TIFF > BMP) if rich text didn't preempt image capture.
    let mut image = None;
    if !text_preempts_linux_image(plain_text.as_deref(), html.as_deref(), rtf.is_some()) {
        for mime in ["image/png", "image/jpeg", "image/tiff", "image/bmp", "image/x-ms-bmp"] {
            if let Some((_, atom)) = find_advertised_atom(&advertised, &[mime]) {
                let image_read = if plain_text.is_some() || html.is_some() || rtf.is_some() {
                    read_optional_selection_target(conn, atoms, req_win, owner_before, atom)?
                } else {
                    read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
                };
                if let Some((_, _, bytes)) = image_read {
                    if let Some(decoded) = decode_and_normalize_captured_image(&bytes) {
                        image = Some(decoded);
                        break;
                    }
                }
            }
        }
    }

    // Fallback when a legacy X11 client does not advertise TARGETS at all: probe UTF8_STRING / STRING
    if targets.is_none() && plain_text.is_none() && image.is_none() {
        for fallback_name in ["UTF8_STRING", "STRING"] {
            if let Ok(atom_reply) = conn
                .intern_atom(false, fallback_name.as_bytes())
                .map(|c| c.reply())
            {
                if let Ok(atom) = atom_reply.map(|r| r.atom) {
                    if let Some((kind, _, bytes)) =
                        read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
                    {
                        let s = decode_x11_text(kind, &bytes);
                        if !s.is_empty() {
                            plain_text = Some(s);
                            break;
                        }
                    }
                }
            }
        }
    }

    verify_selection_unchanged(conn, atoms, req_win, owner_before, timestamp)?;

    match resolve_linux_snapshot_disposition(
        &advertised_formats,
        false,
        false,
        image.as_ref().map(|i| i.mime_type.as_str()),
        plain_text.as_deref(),
        html.as_deref(),
        rtf.is_some(),
    ) {
        LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::Image) => {
            Ok(Some(LinuxClipboardSnapshot {
                probe,
                image,
                ..Default::default()
            }))
        }
        LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::RichText) => {
            Ok(Some(LinuxClipboardSnapshot {
                probe,
                text: plain_text,
                html,
                rtf,
                ..Default::default()
            }))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    fn test_owner(window: Window) -> Arc<X11OwnerHandle> {
        Arc::new(X11OwnerHandle {
            display_key: String::new(),
            shared: Arc::new(OwnerThreadShared {
                queue: X11CommandQueue::new(X11OwnerGenerationFence::new().issue()),
                phase: Mutex::new(CommandPhase::Idle),
                otp: Mutex::new(Weak::new()),
                owner_window: AtomicU32::new(window),
                has_payload: AtomicBool::new(window != NONE),
                socket: OnceLock::new(),
                wake: Notify::new(),
            }),
        })
    }

    fn dispatch_stalled_write(handle: &Arc<X11OwnerHandle>) -> LinuxPlatformError {
        let (ack, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cmd = OwnerCommand::Write(PendingWriteCommand {
            payload: WritePayload {
                targets: vec![],
                origin_value: vec![],
                cancelled: cancelled.clone(),
            },
            ack,
        });
        dispatch_owner_command(handle, cmd, &cancelled, rx, Duration::ZERO, "timeout").unwrap_err()
    }

    #[test]
    fn unsubmitted_timeout_interrupts_a_stalled_reply_even_after_window_creation() {
        use std::io::Read;
        use std::os::unix::net::UnixStream;

        let handle = test_owner(NONE);
        let (mut worker, server) = UnixStream::pair().unwrap();
        let socket = TcpStream::from(worker.as_fd().try_clone_to_owned().unwrap());
        handle.shared.attach_socket(socket).unwrap();
        handle.shared.owner_window.store(42, Ordering::Release);
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _ = tx.send(worker.read(&mut [0]));
        });
        assert!(dispatch_stalled_write(&handle)
            .to_string()
            .contains("before submission"));
        let read = rx.recv_timeout(Duration::from_secs(2));
        drop(server);
        thread.join().unwrap();
        assert_eq!(read.unwrap().unwrap(), 0);
        assert!(!handle.shared.token().can_claim_selection());
    }

    #[test]
    fn cancellation_interrupts_an_x11_setup_reply_before_atom_registration() {
        use std::io::Read;
        use std::os::unix::net::UnixStream;
        use x11rb::rust_connection::DefaultStream;

        let handle = test_owner(NONE);
        let (worker, mut server) = UnixStream::pair().unwrap();
        let (stream, _) = DefaultStream::from_unix_stream(worker).unwrap();
        let socket = TcpStream::from(stream.as_fd().try_clone_to_owned().unwrap());
        handle.shared.attach_socket(socket).unwrap();
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _ = tx.send(RustConnection::connect_to_stream(stream, 0).is_err());
        });
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        // Receipt of the complete setup request synchronizes without sleeps.
        server.read_exact(&mut [0; 12]).unwrap();
        dispatch_stalled_write(&handle);
        let failed = rx.recv_timeout(Duration::from_secs(2));
        drop(server);
        thread.join().unwrap();
        assert!(failed.unwrap());
    }

    #[test]
    fn timeout_before_socket_registration_prevents_startup_reads() {
        let handle = test_owner(NONE);
        dispatch_stalled_write(&handle);
        let (worker, _server) = std::os::unix::net::UnixStream::pair().unwrap();
        let socket = TcpStream::from(worker.as_fd().try_clone_to_owned().unwrap());
        assert!(handle.shared.attach_socket(socket).is_err());
    }

    #[test]
    fn expired_write_cannot_submit_or_discard_a_previous_selection() {
        let handle = test_owner(42);
        let shared = &handle.shared;
        assert!(dispatch_stalled_write(&handle)
            .to_string()
            .contains("before submission"));
        let Some(OwnerCommand::Write(cmd)) = shared.queue.pop_next() else {
            panic!("expected the cancelled write");
        };
        assert!(cmd.payload.cancelled.load(Ordering::Acquire));
        assert!(!shared.begin_submission(&cmd.payload.cancelled));
        assert!(shared.token().can_claim_selection());
        assert_eq!(shared.window(), 42);
        // Even before the caller wakes up to cancel, the deadline applies.
        assert!(!shared.begin_submission(&AtomicBool::new(false)));
    }

    #[test]
    fn submitted_timeout_keeps_owner_alive_and_rejects_retries_until_late_ack() {
        let handle = test_owner(NONE);
        let shared = &handle.shared;
        shared.owner_window.store(42, Ordering::Release);
        let cancelled = AtomicBool::new(false);
        let (ack, rx) = mpsc::channel();
        *lock_unpoisoned(&shared.phase) =
            CommandPhase::Preparing(Instant::now() + OWNER_ACK_TIMEOUT);
        assert!(shared.begin_submission(&cancelled));
        let err =
            wait_for_owner_ack(&handle, &cancelled, rx, Instant::now(), "timeout").unwrap_err();
        assert!(err.to_string().contains("indeterminate"));
        assert!(!cancelled.load(Ordering::Acquire));
        assert!(shared.token().can_claim_selection());
        assert_eq!(shared.window(), 42);
        for _ in 0..3 {
            assert!(dispatch_stalled_write(&handle).to_string().contains("busy"));
        }
        assert!(shared.queue.pop_next().is_none());
        // The worker can still commit its payload and accept another command
        // after the original caller has dropped the receiver.
        shared.has_payload.store(true, Ordering::Release);
        assert!(!shared.complete(ack, Ok(())));
        assert!(dispatch_stalled_write(&handle)
            .to_string()
            .contains("before submission"));
    }

    #[test]
    fn stalled_owner_timeout_never_needs_a_writable_x11_connection() {
        // No display socket and no worker draining wakes. Even a pending wake
        // cannot block timeout, queue cancellation, or a later notification.
        let handle = test_owner(NONE);
        handle.shared.wake.notify_one();
        let (ack, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cmd = OwnerCommand::Write(PendingWriteCommand {
            payload: WritePayload {
                targets: vec![],
                origin_value: vec![],
                cancelled: cancelled.clone(),
            },
            ack,
        });
        let started = Instant::now();
        let result = dispatch_owner_command(
            &handle,
            cmd,
            &cancelled,
            rx,
            Duration::from_millis(20),
            "stalled owner",
        );
        assert!(matches!(
            result,
            Err(LinuxPlatformError::BackendUnavailable(_))
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(cancelled.load(Ordering::Acquire));
        assert!(!handle.shared.token().can_claim_selection());
        assert!(handle.shared.queue.pop_next().is_none());
    }

    fn test_otp(shared: &OwnerThreadShared) -> ServedPayload {
        let otp = Arc::new(Otp {
            text: Some("123456".into()),
            revoked: AtomicBool::new(false),
        });
        *lock_unpoisoned(&shared.otp) = Arc::downgrade(&otp);
        ServedPayload {
            otp: Some(otp),
            by_atom: HashMap::new(),
            targets_list: vec![],
            ownership_time: 42,
        }
    }

    #[test]
    fn stalled_clear_revokes_immediately_and_wakes_owner_after_timeout() {
        use std::future::Future;
        use std::task::{Context, Waker};

        let handle = test_owner(42);
        let shared = &handle.shared;
        let current = test_otp(shared);
        assert!(!revoke_matching_otp(shared, "654321", Duration::ZERO).unwrap());
        assert!(!current.revoked());
        assert!(shared.queue.pop_next().is_none());

        assert!(revoke_matching_otp(shared, "123456", Duration::ZERO).is_err());
        assert!(current.revoked());
        assert!(shared.token().can_claim_selection());
        let wake = std::pin::pin!(shared.wake.notified());
        assert!(wake
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready());
        let Some(OwnerCommand::Clear(clear)) = shared.queue.pop_next() else {
            panic!("expiry must survive caller timeout");
        };
        assert!(clear.matches(Some(&current)));
        assert!(clear.ack.send(Ok(true)).is_err());
    }

    #[test]
    fn busy_owner_keeps_expiry_scoped_to_the_original_otp() {
        let handle = test_owner(42);
        let shared = &handle.shared;
        let original = test_otp(shared);
        *lock_unpoisoned(&shared.phase) = CommandPhase::Submitted;
        assert!(revoke_matching_otp(shared, "123456", Duration::ZERO).is_err());
        assert!(original.revoked());
        assert!(matches!(
            *lock_unpoisoned(&shared.phase),
            CommandPhase::Submitted
        ));
        let Some(OwnerCommand::Clear(clear)) = shared.queue.pop_next() else {
            panic!("busy owner discarded expiry");
        };
        let mut replacement = test_otp(shared);
        assert!(!clear.matches(Some(&replacement)));
        assert!(!replacement.revoked());
        replacement.otp = None;
        assert!(!clear.matches(Some(&replacement)));
        assert!(!clear.matches(None));
    }

    // Only run against an isolated display, e.g. xvfb-run, never a user's clipboard.
    #[test]
    #[ignore = "requires a disposable X11 display"]
    fn matching_clear_releases_only_our_window_and_allows_reacquisition() {
        let write = |value: &str| {
            write_x11_targets(
                vec![("UTF8_STRING".to_owned(), value.as_bytes().to_vec())],
                b"unisync-otp".to_vec(),
            )
            .unwrap()
        };
        let (foreign, screen) = RustConnection::connect(None).unwrap();
        let window = create_owner_window(&foreign, foreign.setup().roots[screen].root).unwrap();
        let clipboard = X11Atoms::intern(&foreign).unwrap().clipboard;
        let owner = || {
            foreign
                .get_selection_owner(clipboard)
                .unwrap()
                .reply()
                .unwrap()
                .owner
        };
        write("123456");
        // A cache miss with an existing payload must fail locally, never wait
        // on an InternAtom reply or destroy the current selection.
        let original = owner();
        assert!(matches!(
            write_x11_targets(
                vec![("application/x-unknown-target".into(), vec![1])],
                b"unisync-text".to_vec(),
            ),
            Err(LinuxPlatformError::InvalidPayload(_))
        ));
        assert_eq!(owner(), original);
        assert!(clear_x11_if_matches("123456").unwrap());
        write_x11_targets(
            vec![("text/html".into(), b"<b>next</b>".to_vec())],
            b"unisync-text".to_vec(),
        )
        .unwrap();
        assert_eq!(Some(owner()), our_owner_window_id());
        write("newer content");
        assert!(!clear_x11_if_matches("123456").unwrap());
        assert_eq!(Some(owner()), our_owner_window_id());
        assert!(clear_x11_if_matches("newer content").unwrap());
        assert_eq!(owner(), NONE);
        write_x11_targets(
            vec![("UTF8_STRING".to_owned(), b"123456".to_vec())],
            b"unisync-text".to_vec(),
        ).unwrap();
        assert!(!clear_x11_if_matches("123456").unwrap());
        assert_eq!(Some(owner()), our_owner_window_id());
        write("123456");
        foreign
            .set_selection_owner(window, clipboard, CURRENT_TIME)
            .unwrap()
            .check()
            .unwrap();
        assert!(!clear_x11_if_matches("123456").unwrap());
        assert_eq!(owner(), window);
    }
}
