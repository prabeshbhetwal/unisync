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
    text_preempts_linux_image, trim_rtf_nul_padding, LinuxCaptureSelection,
    LinuxSnapshotDisposition,
};
use crate::state::{
    clipboard_text_matches_expected, X11CommandQueue, X11OwnerGenerationFence, X11OwnerToken,
    X11WakeKind, X11WakeMailbox,
};
use crate::{LinuxClipboardSnapshot, LinuxPlatformError};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tracing::{debug, warn};
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardProbe, PrivacyPolicyConfig,
    ORIGIN_MARKER_MIME,
};
use unisync_protocol::PlatformKind;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xfixes::{ConnectionExt as XFixesConnectionExt, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt, CreateWindowAux,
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
const WAKE_CMD_WRITE: u32 = 1;
const WAKE_CMD_CANCEL: u32 = 2;

#[derive(Clone, Copy)]
struct X11Atoms {
    clipboard: Atom,
    targets: Atom,
    timestamp: Atom,
    multiple: Atom,
    incr: Atom,
    atom_pair: Atom,
    sel_prop: Atom,
    ts_prop: Atom,
    wake: Atom,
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
            sel_prop: intern("_UNISYNC_SEL_PROP")?,
            ts_prop: intern("_UNISYNC_TS_PROP")?,
            wake: intern("_UNISYNC_WAKE")?,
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

struct PendingClearCommand {
    expected_text: Option<String>,
    cancelled: Arc<AtomicBool>,
    ack: mpsc::Sender<Result<bool, LinuxPlatformError>>,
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
                cmd.cancelled.store(true, Ordering::Release);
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

struct OwnerThreadShared {
    queue: X11CommandQueue<OwnerCommand>,
    owner_window: Window,
    current_plain_text: Mutex<Option<String>>,
}

impl OwnerThreadShared {
    fn token(&self) -> &Arc<X11OwnerToken> {
        self.queue.token()
    }

    fn current_plain_text(&self) -> Option<String> {
        lock_unpoisoned(&self.current_plain_text).clone()
    }

    fn set_current_plain_text(&self, text: Option<String>) {
        *lock_unpoisoned(&self.current_plain_text) = text;
    }

    /// Marks this owner cancelled strictly lock-free (zero mutex wait).
    fn cancel_lock_free(&self) {
        self.queue.cancel_lock_free();
    }

    /// Opportunistically drains and fails any queued commands without blocking on the queue mutex.
    fn drain_cancelled(&self) {
        for cmd in self.queue.try_drain() {
            cmd.cancel_with_error();
        }
    }

    /// Cancels this owner lock-free and opportunistically drains queued commands without blocking.
    fn cancel(&self) {
        self.cancel_lock_free();
        self.drain_cancelled();
    }
}

struct X11OwnerHandle {
    display_key: String,
    shared: Arc<OwnerThreadShared>,
    wake: Arc<X11WakeMailbox>,
}

impl X11OwnerHandle {
    /// Cancels this owner thread strictly lock-free, advances the monotonic generation fence,
    /// signals the offloaded wake worker to send a best-effort cancel event (zero blocking X11
    /// I/O on the caller thread!), and opportunistically drains queued commands.
    fn cancel_and_wake(&self) {
        self.shared.cancel_lock_free();
        self.wake.signal_cancel();
        self.shared.drain_cancelled();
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

fn invalidate_owner_if_matching(owner_window: Window) {
    let removed = {
        let mut slot = lock_unpoisoned(owner_slot());
        if slot
            .as_ref()
            .is_some_and(|h| h.shared.owner_window == owner_window)
        {
            slot.take()
        } else {
            None
        }
    };
    if let Some(handle) = removed {
        handle.shared.cancel();
    }
}

struct OwnerSlotGuard {
    owner_window: Window,
}

impl Drop for OwnerSlotGuard {
    fn drop(&mut self) {
        invalidate_owner_if_matching(self.owner_window);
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
        .map(|h| h.shared.owner_window)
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
    }
    if let Some(stale) = guard.take() {
        stale.cancel_and_wake();
    }

    let (owner_conn, screen_num) = RustConnection::connect(Some(&key)).map_err(|e| {
        LinuxPlatformError::BackendUnavailable(format!("cannot open X11 display {key}: {e}"))
    })?;
    let atoms = X11Atoms::intern(&owner_conn)?;
    let screen = &owner_conn.setup().roots[screen_num];
    let owner_window = owner_conn
        .generate_id()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 generate_id: {e}")))?;
    owner_conn
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            owner_window,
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
    owner_conn
        .flush()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 flush: {e}")))?;

    let (wake_conn, _) = RustConnection::connect(Some(&key)).map_err(|e| {
        LinuxPlatformError::BackendUnavailable(format!("cannot open X11 wake conn {key}: {e}"))
    })?;

    let token = owner_fence().issue();
    let shared = Arc::new(OwnerThreadShared {
        queue: X11CommandQueue::new(token),
        owner_window,
        current_plain_text: Mutex::new(None),
    });
    let wake = Arc::new(X11WakeMailbox::new());
    let thread_shared = shared.clone();
    let thread_key = key.clone();
    let wake_for_owner = Arc::clone(&wake);

    if let Err(err) = std::thread::Builder::new()
        .name("unisync-x11-selection".into())
        .spawn(move || {
            run_x11_owner_loop(owner_conn, atoms, thread_shared, &thread_key);
            wake_for_owner.signal_cancel();
        })
    {
        shared.cancel();
        wake.signal_cancel();
        return Err(err.into());
    }

    let wake_for_worker = Arc::clone(&wake);
    let wake_atom = atoms.wake;
    if let Err(err) = std::thread::Builder::new()
        .name("unisync-x11-wake".into())
        .spawn(move || {
            run_x11_wake_loop(wake_conn, owner_window, wake_atom, wake_for_worker);
        })
    {
        shared.cancel();
        wake.signal_cancel();
        return Err(err.into());
    }

    let handle = Arc::new(X11OwnerHandle {
        display_key: key,
        shared,
        wake,
    });
    *guard = Some(handle.clone());
    Ok(handle)
}

fn run_x11_wake_loop(
    wake_conn: RustConnection,
    owner_window: Window,
    wake_atom: Atom,
    wake: Arc<X11WakeMailbox>,
) {
    loop {
        match wake.wait_next() {
            X11WakeKind::Write => {
                let wake_msg = ClientMessageEvent::new(
                    32,
                    owner_window,
                    wake_atom,
                    [WAKE_CMD_WRITE, 0, 0, 0, 0],
                );
                if wake_conn
                    .send_event(false, owner_window, EventMask::NO_EVENT, wake_msg)
                    .and_then(|_| wake_conn.flush())
                    .is_err()
                {
                    break;
                }
            }
            X11WakeKind::Cancel => {
                let wake_msg = ClientMessageEvent::new(
                    32,
                    owner_window,
                    wake_atom,
                    [WAKE_CMD_CANCEL, 0, 0, 0, 0],
                );
                let _ = wake_conn
                    .send_event(false, owner_window, EventMask::NO_EVENT, wake_msg)
                    .and_then(|_| wake_conn.flush());
                break;
            }
        }
    }
}

struct ActiveIncrTransfer {
    target: Atom,
    data: Arc<Vec<u8>>,
    offset: usize,
    started_at: Instant,
}

struct ServedPayload {
    /// Atom -> payload bytes (includes `application/x-unisync-origin`)
    by_atom: HashMap<Atom, Arc<Vec<u8>>>,
    /// Ordered TARGETS list (`TARGETS`, `TIMESTAMP`, `MULTIPLE`, origin marker, offered MIME atoms)
    targets_list: Vec<Atom>,
    ownership_time: u32,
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

fn run_x11_owner_loop(
    conn: RustConnection,
    atoms: X11Atoms,
    shared: Arc<OwnerThreadShared>,
    display_key: &str,
) {
    let _slot_guard = OwnerSlotGuard {
        owner_window: shared.owner_window,
    };
    let mut atom_cache: HashMap<String, Atom> = HashMap::new();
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

        let event = if let Some(ev) = buffered_events.pop_front() {
            ev
        } else {
            match conn.wait_for_event() {
                Ok(ev) => ev,
                Err(err) => {
                    warn!(display = display_key, "X11 selection owner disconnected: {err}");
                    break 'owner_loop;
                }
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
                .filter(|(_, tr)| tr.started_at.elapsed() >= INCR_STALE_TIMEOUT)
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

        match event {
            Event::ClientMessage(msg) if msg.type_ == atoms.wake => {
                // `pop_next()` drops the queue MutexGuard BEFORE returning so blocking X11 I/O
                // below NEVER holds the queue mutex (preventing timeout-cancellation deadlocks).
                while let Some(cmd) = shared.queue.pop_next() {
                    if !shared.token().can_claim_selection() {
                        cmd.cancel_with_error();
                        break 'owner_loop;
                    }
                    match cmd {
                        OwnerCommand::Write(cmd) => {
                            if cmd.payload.cancelled.load(Ordering::Acquire) {
                                let _ = cmd.ack.send(Err(LinuxPlatformError::BackendUnavailable(
                                    "X11 clipboard ownership write cancelled".into(),
                                )));
                                continue;
                            }
                            let ts = obtain_server_timestamp(
                                &conn,
                                atoms,
                                shared.owner_window,
                                shared.token(),
                                &mut buffered_events,
                            );
                            if !shared.token().can_execute_write(&cmd.payload.cancelled) {
                                let _ = cmd.ack.send(Err(LinuxPlatformError::BackendUnavailable(
                                    "X11 clipboard ownership write cancelled".into(),
                                )));
                                if !shared.token().can_claim_selection() {
                                    break 'owner_loop;
                                }
                                continue;
                            }
                            let plain_text = extract_plain_text_from_targets(&cmd.payload.targets);
                            match install_served_payload(
                                &conn,
                                atoms,
                                &shared,
                                ts,
                                &mut atom_cache,
                                cmd.payload,
                            ) {
                                InstallOutcome::Installed(served) => {
                                    // Keep active INCR transfers alive (they own Arc<Vec<u8>>) so an in-flight
                                    // large paste finishes cleanly even if another remote clip arrives.
                                    current = Some(served);
                                    shared.set_current_plain_text(plain_text);
                                    let _ = cmd.ack.send(Ok(()));
                                }
                                InstallOutcome::Cancelled => {
                                    let _ = cmd.ack.send(Err(
                                        LinuxPlatformError::BackendUnavailable(
                                            "X11 clipboard ownership write cancelled".into(),
                                        ),
                                    ));
                                    if !shared.token().can_claim_selection() {
                                        break 'owner_loop;
                                    }
                                }
                                InstallOutcome::Failed(err) => {
                                    let _ = cmd.ack.send(Err(err));
                                }
                            }
                        }
                        OwnerCommand::Clear(cmd) => {
                            if !shared.token().can_execute_write(&cmd.cancelled) {
                                let _ = cmd.ack.send(Err(LinuxPlatformError::BackendUnavailable(
                                    "X11 clipboard clear cancelled".into(),
                                )));
                                if !shared.token().can_claim_selection() {
                                    break 'owner_loop;
                                }
                                continue;
                            }
                            if let Some(ref expected) = cmd.expected_text {
                                let still_matches = current.is_some()
                                    && clipboard_text_matches_expected(
                                        shared.current_plain_text().as_deref(),
                                        expected,
                                    );
                                if !still_matches {
                                    let _ = cmd.ack.send(Ok(false));
                                    continue;
                                }
                            }
                            // Use our ICCCM ownership timestamp when clearing our own selection so
                            // a newer external owner that claimed CLIPBOARD in the meantime is
                            // never overwritten (unlike blind CURRENT_TIME).
                            let clear_ts = current
                                .as_ref()
                                .map(|served| served.ownership_time)
                                .unwrap_or(CURRENT_TIME);
                            let clear_res = conn
                                .set_selection_owner(NONE, atoms.clipboard, clear_ts)
                                .and_then(|_| conn.flush())
                                .map(|()| true)
                                .map_err(|e| {
                                    LinuxPlatformError::BackendUnavailable(format!(
                                        "set_selection_owner(NONE): {e}"
                                    ))
                                });
                            if clear_res.is_ok() {
                                current = None;
                                shared.set_current_plain_text(None);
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
            }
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
                    if tr.offset >= tr.data.len() {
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
            Event::SelectionClear(clear) if clear.selection == atoms.clipboard => {
                current = None;
                shared.set_current_plain_text(None);
                let windows: Vec<Window> = incr_transfers.keys().map(|(w, _)| *w).collect();
                incr_transfers.clear();
                for w in windows {
                    unsubscribe_requestor(&conn, w);
                }
                let _ = conn.flush();
                debug!("UniSync lost X11 CLIPBOARD ownership to another application");
            }
            _ => {}
        }
    }

    // Ensure any queued callers unblock immediately and destroy our unmapped owner window
    // (safely relinquishing CLIPBOARD only if we still owned it, never disturbing a newer owner).
    shared.set_current_plain_text(None);
    shared.cancel();
    for ((win, _), _) in incr_transfers.drain() {
        unsubscribe_requestor(&conn, win);
    }
    let _ = conn.destroy_window(shared.owner_window);
    let _ = conn.flush();
}

enum InstallOutcome {
    Installed(ServedPayload),
    Cancelled,
    Failed(LinuxPlatformError),
}

fn intern_cached(
    conn: &RustConnection,
    cache: &mut HashMap<String, Atom>,
    name: &str,
) -> Result<Atom, LinuxPlatformError> {
    if let Some(&atom) = cache.get(name) {
        return Ok(atom);
    }
    let atom = conn
        .intern_atom(false, name.as_bytes())
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("intern {name}: {e}")))?
        .reply()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("intern reply {name}: {e}")))?
        .atom;
    cache.insert(name.to_string(), atom);
    Ok(atom)
}

fn install_served_payload(
    conn: &RustConnection,
    atoms: X11Atoms,
    shared: &OwnerThreadShared,
    ownership_time: u32,
    atom_cache: &mut HashMap<String, Atom>,
    payload: WritePayload,
) -> InstallOutcome {
    if !shared.token().can_execute_write(&payload.cancelled) {
        return InstallOutcome::Cancelled;
    }

    let mut by_atom: HashMap<Atom, Arc<Vec<u8>>> = HashMap::new();
    let mut targets_list = vec![
        atoms.targets,
        atoms.timestamp,
        atoms.multiple,
        atoms.origin_marker,
    ];
    by_atom.insert(atoms.origin_marker, Arc::new(payload.origin_value));

    for (name, bytes) in payload.targets {
        let atom = match intern_cached(conn, atom_cache, &name) {
            Ok(atom) => atom,
            Err(err) => return InstallOutcome::Failed(err),
        };
        if !targets_list.contains(&atom) {
            targets_list.push(atom);
        }
        by_atom.insert(atom, Arc::new(bytes));
    }

    // Re-check cancellation and generation fence immediately BEFORE claiming X11 selection
    // ownership so a delayed old owner thread can never reclaim CLIPBOARD after timeout.
    if !shared.token().can_execute_write(&payload.cancelled) {
        return InstallOutcome::Cancelled;
    }

    if let Err(e) = conn.set_selection_owner(shared.owner_window, atoms.clipboard, ownership_time) {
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

    if !shared.token().can_execute_write(&payload.cancelled) {
        return InstallOutcome::Cancelled;
    }

    if owner != shared.owner_window {
        return InstallOutcome::Failed(LinuxPlatformError::BackendUnavailable(
            "failed to acquire X11 CLIPBOARD selection ownership".into(),
        ));
    }

    InstallOutcome::Installed(ServedPayload {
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
            target,
            data: data.clone(),
            offset: 0,
            started_at: Instant::now(),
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
    let Some(served) = current else {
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
    timeout_msg: &'static str,
) -> Result<T, LinuxPlatformError> {
    let enqueued = handle
        .shared
        .queue
        .enqueue_or_cancel(cmd, OwnerCommand::cancel_with_error);
    if !enqueued {
        invalidate_owner_if_matching(handle.shared.owner_window);
        return Err(LinuxPlatformError::BackendUnavailable(
            "X11 selection owner cancelled before command enqueue".into(),
        ));
    }

    // Signal the dedicated wake thread without doing blocking X11 I/O on the caller thread,
    // so a backpressured X11 socket cannot stall before `OWNER_ACK_TIMEOUT` begins.
    if !handle.wake.signal_write() {
        cmd_cancelled.store(true, Ordering::Release);
        handle.cancel_and_wake();
        invalidate_owner_if_matching(handle.shared.owner_window);
        return Err(LinuxPlatformError::BackendUnavailable(
            "X11 selection owner wake worker stopped before dispatch".into(),
        ));
    }

    match ack_rx.recv_timeout(OWNER_ACK_TIMEOUT) {
        Ok(res) => res,
        Err(_) => {
            // Owner thread disconnected or wedged: mark command cancelled, cancel/fence the old
            // owner thread strictly lock-free, and signal the wake thread off-thread BEFORE
            // dropping the cached handle so a delayed old owner can never reclaim X11 CLIPBOARD.
            cmd_cancelled.store(true, Ordering::Release);
            handle.cancel_and_wake();
            invalidate_owner_if_matching(handle.shared.owner_window);
            Err(LinuxPlatformError::BackendUnavailable(timeout_msg.into()))
        }
    }
}

/// Writes multi-MIME targets to the X11 `CLIPBOARD` selection atomically and awaits ownership ack.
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
        "timed out waiting for X11 clipboard ownership",
    )
}

/// Clears the X11 `CLIPBOARD` selection by setting its owner to `NONE`.
///
/// If UniSync's own selection owner thread is active on `DISPLAY`, clears synchronously through
/// the owner loop so cached selection payloads and active `INCR` transfers are dropped cleanly.
pub fn clear_x11_clipboard() -> Result<(), LinuxPlatformError> {
    let key = current_display_key();
    if key.is_empty() {
        return Err(LinuxPlatformError::BackendUnavailable(
            "DISPLAY environment variable is not set".into(),
        ));
    }
    if let Some(handle) = active_owner_handle_for_display(&key) {
        let (ack_tx, ack_rx) = mpsc::channel();
        let cmd_cancelled = Arc::new(AtomicBool::new(false));
        let cmd = OwnerCommand::Clear(PendingClearCommand {
            expected_text: None,
            cancelled: cmd_cancelled.clone(),
            ack: ack_tx,
        });
        return dispatch_owner_command(
            &handle,
            cmd,
            &cmd_cancelled,
            ack_rx,
            "timed out waiting for X11 clipboard clear",
        )
        .map(|_| ());
    }

    let (conn, _) = RustConnection::connect(Some(&key)).map_err(|e| {
        LinuxPlatformError::BackendUnavailable(format!("cannot open X11 display {key}: {e}"))
    })?;
    let clipboard_atom = conn
        .intern_atom(false, b"CLIPBOARD")
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 intern CLIPBOARD: {e}")))?
        .reply()
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("x11 intern CLIPBOARD reply: {e}"))
        })?
        .atom;
    conn.set_selection_owner(NONE, clipboard_atom, CURRENT_TIME)
        .and_then(|_| conn.flush())
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("set_selection_owner(NONE): {e}"))
        })
}

/// Atomically verifies the current X11 `CLIPBOARD` text matches `expected` (trimmed) and clears
/// it only while selection ownership has not changed.
///
/// - When UniSync owns `CLIPBOARD`, re-checks `current_plain_text` inside the owner loop and
///   releases using our exact ICCCM `ownership_time` so a newer external copy is never wiped.
/// - When an external client owns `CLIPBOARD`, verifies `owner_before == owner_after` right
///   before clearing so a concurrent user copy is not cleared.
pub fn clear_x11_clipboard_if_matches(expected: &str) -> Result<bool, LinuxPlatformError> {
    if expected.trim().is_empty() {
        return Ok(false);
    }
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
        return Ok(false);
    }

    if let Some(handle) = active_owner_handle_for_display(&key) {
        if handle.shared.owner_window == owner_before {
            let (ack_tx, ack_rx) = mpsc::channel();
            let cmd_cancelled = Arc::new(AtomicBool::new(false));
            let cmd = OwnerCommand::Clear(PendingClearCommand {
                expected_text: Some(expected.to_string()),
                cancelled: cmd_cancelled.clone(),
                ack: ack_tx,
            });
            return dispatch_owner_command(
                &handle,
                cmd,
                &cmd_cancelled,
                ack_rx,
                "timed out waiting for guarded X11 clipboard clear",
            );
        }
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

    let read_res = read_x11_plain_text_with_window(&conn, atoms, req_win, owner_before);
    let _ = conn.destroy_window(req_win);
    let _ = conn.flush();

    let current = read_res?;
    if !clipboard_text_matches_expected(current.as_deref(), expected) {
        return Ok(false);
    }

    let owner_after = conn
        .get_selection_owner(atoms.clipboard)
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("get_selection_owner: {e}")))?
        .reply()
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("get_selection_owner reply: {e}"))
        })?
        .owner;
    if owner_after != owner_before {
        return Ok(false);
    }

    conn.set_selection_owner(NONE, atoms.clipboard, CURRENT_TIME)
        .and_then(|_| conn.flush())
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("set_selection_owner(NONE): {e}"))
        })?;
    Ok(true)
}

/// Reads current plain text from the X11 `CLIPBOARD` selection (including text currently owned
/// by UniSync itself) for OTP match-before-clear verification.
pub fn read_x11_plain_text() -> Result<Option<String>, LinuxPlatformError> {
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
    if let Some(handle) = active_owner_handle_for_display(&key) {
        if handle.shared.owner_window == owner_before {
            return Ok(handle.shared.current_plain_text());
        }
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

    let result = read_x11_plain_text_with_window(&conn, atoms, req_win, owner_before);
    let _ = conn.destroy_window(req_win);
    let _ = conn.flush();
    result
}

fn read_x11_plain_text_with_window(
    conn: &RustConnection,
    atoms: X11Atoms,
    req_win: Window,
    owner_before: Window,
) -> Result<Option<String>, LinuxPlatformError> {
    let mut advertised: Vec<(String, Atom)> = Vec::new();
    if let Some((_, format, raw_atoms)) =
        read_selection_target_raw(conn, atoms, req_win, owner_before, atoms.targets)?
    {
        if format == 32 {
            let cookies: Vec<_> = raw_atoms
                .as_chunks::<4>()
                .0
                .iter()
                .filter_map(|chunk| {
                    let atom = u32::from_ne_bytes(*chunk);
                    if atom == NONE {
                        None
                    } else {
                        conn.get_atom_name(atom).ok().map(|cookie| (atom, cookie))
                    }
                })
                .collect();
            for (atom, cookie) in cookies {
                if let Ok(reply) = cookie.reply() {
                    let name = String::from_utf8_lossy(&reply.name).into_owned();
                    if !name.is_empty() {
                        advertised.push((name, atom));
                    }
                }
            }
        }
    }

    for text_target in [
        "UTF8_STRING",
        "text/plain;charset=utf-8",
        "text/plain; charset=utf-8",
        "text/plain",
        "STRING",
        "TEXT",
    ] {
        if let Some((_, atom)) = find_advertised_atom(&advertised, &[text_target]) {
            if let Some((_, _, bytes)) =
                read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
            {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                if !text.is_empty() {
                    return Ok(Some(text));
                }
            }
        }
    }

    if advertised.is_empty() {
        for fallback_name in ["UTF8_STRING", "STRING"] {
            if let Ok(atom_reply) = conn
                .intern_atom(false, fallback_name.as_bytes())
                .map(|c| c.reply())
            {
                if let Ok(atom) = atom_reply.map(|r| r.atom) {
                    if let Some((_, _, bytes)) =
                        read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
                    {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        if !text.is_empty() {
                            return Ok(Some(text));
                        }
                    }
                }
            }
        }
    }

    Ok(None)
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
    (None, None)
}

fn read_selection_target_raw(
    conn: &RustConnection,
    atoms: X11Atoms,
    req_win: Window,
    owner_before: Window,
    target: Atom,
) -> Result<Option<(Atom, u8, Vec<u8>)>, LinuxPlatformError> {
    let _ = conn.delete_property(req_win, atoms.sel_prop);
    conn.convert_selection(req_win, atoms.clipboard, target, atoms.sel_prop, CURRENT_TIME)
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("convert_selection: {e}")))?;
    conn.flush()
        .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 flush: {e}")))?;

    let deadline = Instant::now() + TARGET_READ_TIMEOUT;
    let mut sleep_ms = 1u64;
    let mut checks = 0u32;

    let notified_prop = loop {
        while let Some(ev) = conn
            .poll_for_event()
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 poll_for_event: {e}")))?
        {
            if let Event::SelectionNotify(sn) = ev {
                if sn.requestor == req_win && sn.selection == atoms.clipboard && sn.target == target {
                    if sn.property == NONE {
                        return Ok(None);
                    }
                    break;
                }
            }
        }
        // Re-check if property was already set by SelectionNotify above
        let check = conn
            .get_property(false, req_win, atoms.sel_prop, AtomEnum::ANY, 0, 0)
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("get_property check: {e}")))?
            .reply()
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("get_property reply: {e}")))?;
        if check.type_ != NONE {
            break atoms.sel_prop;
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
            return Ok(None);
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
            if chunk_reply.value.is_empty() {
                break;
            }
            if accumulated.len().saturating_add(chunk_reply.value.len()) > MAX_READ_BYTES {
                return Ok(None);
            }
            final_type = chunk_reply.type_;
            final_format = chunk_reply.format;
            accumulated.extend_from_slice(&chunk_reply.value);
            let _ = conn.flush();
        } else {
            if Instant::now() >= incr_deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(incr_sleep));
            incr_sleep = (incr_sleep * 2).min(15);
        }
    }

    Ok(Some((final_type, final_format, accumulated)))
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

    /// Returns `Ok(true)` if a non-self X11 clipboard change occurred since the last check.
    pub fn poll_changed(&mut self) -> Result<bool, LinuxPlatformError> {
        if self.display_key != current_display_key() {
            return Err(LinuxPlatformError::BackendUnavailable(
                "X11 DISPLAY changed".into(),
            ));
        }
        if self.initial_pending {
            self.initial_pending = false;
            return Ok(true);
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
        Ok(changed)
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

fn read_x11_snapshot_with_window(
    conn: &RustConnection,
    atoms: X11Atoms,
    req_win: Window,
    owner_before: Window,
    policy: &PrivacyPolicyConfig,
) -> Result<Option<LinuxClipboardSnapshot>, LinuxPlatformError> {
    let (source_app_id, source_app_name) = read_owner_attribution(conn, atoms, owner_before);

    // 1. Read TARGETS first (metadata only — pipeline all get_atom_name requests in 1 round-trip!)
    let mut advertised: Vec<(String, Atom)> = Vec::new();
    if let Some((_, format, raw_atoms)) =
        read_selection_target_raw(conn, atoms, req_win, owner_before, atoms.targets)?
    {
        if format == 32 {
            let cookies: Vec<_> = raw_atoms
                .as_chunks::<4>()
                .0
                .iter()
                .filter_map(|chunk| {
                    let atom = u32::from_ne_bytes(*chunk);
                    if atom == NONE {
                        None
                    } else {
                        conn.get_atom_name(atom).ok().map(|cookie| (atom, cookie))
                    }
                })
                .collect();
            for (atom, cookie) in cookies {
                if let Ok(reply) = cookie.reply() {
                    let name = String::from_utf8_lossy(&reply.name).into_owned();
                    if !name.is_empty() {
                        advertised.push((name, atom));
                    }
                }
            }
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

    if matches!(
        evaluate_capture_policy(&probe, policy),
        CaptureDecision::Ignore { .. }
    ) {
        return Ok(None);
    }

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
        let owner_after = conn
            .get_selection_owner(atoms.clipboard)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.owner);
        if owner_after != Some(owner_before) {
            return Err(LinuxPlatformError::TornRead);
        }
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

    // 3. Read RichText (HTML / RTF) and PlainText FIRST so rich-text selections with companion
    //    bitmaps (LibreOffice/Firefox/Chrome) skip unnecessary multi-MB INCR image transfers.
    let html = if let Some((_, atom)) =
        find_advertised_atom(&advertised, &["text/html", "text/html;charset=utf-8"])
    {
        read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
            .and_then(|(_, _, bytes)| decode_html_bytes(&bytes))
    } else {
        None
    };

    let rtf = if let Some((_, atom)) =
        find_advertised_atom(&advertised, &["text/rtf", "application/rtf"])
    {
        read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
            .and_then(|(_, _, bytes)| trim_rtf_nul_padding(bytes))
    } else {
        None
    };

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
            if let Some((_, _, bytes)) =
                read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
            {
                let s = String::from_utf8_lossy(&bytes).into_owned();
                if !s.is_empty() {
                    plain_text = Some(s);
                    break;
                }
            }
        }
    }

    // 4. Only read Image targets (PNG > JPEG > TIFF > BMP) if rich text didn't preempt image capture.
    let mut image = None;
    if !text_preempts_linux_image(plain_text.as_deref(), html.as_deref(), rtf.is_some()) {
        for mime in ["image/png", "image/jpeg", "image/tiff", "image/bmp", "image/x-ms-bmp"] {
            if let Some((_, atom)) = find_advertised_atom(&advertised, &[mime]) {
                if let Some((_, _, bytes)) =
                    read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
                {
                    if let Some(decoded) = decode_and_normalize_captured_image(&bytes) {
                        image = Some(decoded);
                        break;
                    }
                }
            }
        }
    }

    // Fallback when a legacy X11 client does not advertise TARGETS at all: probe UTF8_STRING / STRING
    if advertised.is_empty() && plain_text.is_none() && image.is_none() {
        for fallback_name in ["UTF8_STRING", "STRING"] {
            if let Ok(atom_reply) = conn
                .intern_atom(false, fallback_name.as_bytes())
                .map(|c| c.reply())
            {
                if let Ok(atom) = atom_reply.map(|r| r.atom) {
                    if let Some((_, _, bytes)) =
                        read_selection_target_raw(conn, atoms, req_win, owner_before, atom)?
                    {
                        let s = String::from_utf8_lossy(&bytes).into_owned();
                        if !s.is_empty() {
                            plain_text = Some(s);
                            break;
                        }
                    }
                }
            }
        }
    }

    // Torn-read check
    let owner_after = conn
        .get_selection_owner(atoms.clipboard)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.owner);
    if owner_after != Some(owner_before) {
        return Err(LinuxPlatformError::TornRead);
    }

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
