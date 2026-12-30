//! The broadcast cursors are the sequence numbers. A slow reader pins at most the
//! shared replay window, never a private queue of cloned records or manifests.
use super::{now_unix_ms, EngineEvent, PasteRecord, Storage};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Weak};
use tokio::runtime::Handle;
use tokio::sync::broadcast::{
    self,
    error::{RecvError, TryRecvError},
};
use tokio::sync::oneshot;
use unisync_protocol::{HlcTimestamp, PasteType, MAX_DEVICE_NAME_BYTES};
use uuid::Uuid;

const REPLAY_SLOTS: usize = 16_384;
const HOT_PASTES: usize = 32;
const MIB: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub enum ReliableEngineEvent {
    Event(Box<EngineEvent>),
    /// Retention was exceeded or a stored arrival could no longer be recovered exactly.
    /// Reconcile current state. Never synthesize clipboard writes from a history scan.
    UrgentLagged {
        skipped: u64,
    },
    NonUrgentLagged {
        skipped: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReliableTryRecvError {
    Empty,
    Closed,
}

// Only live events get a replay key. In particular a history sync, even of the
// same item, must never turn into a clipboard write. Preserve OTP vs paste and
// the original display name rather than consulting the current peer directory.
struct PasteKey {
    id: Uuid,
    revision: blake3::Hash,
    otp_origin: Option<String>,
    live_hlc: Option<HlcTimestamp>,
}

impl PasteKey {
    // A concurrent field mutation can change the materialized record without
    // advancing its maximum HLC. The primary content hash also omits metadata.
    fn revision(record: &PasteRecord) -> Option<blake3::Hash> {
        let mut writer = std::io::BufWriter::new(blake3::Hasher::new());
        ciborium::into_writer(record, &mut writer).ok()?;
        Some(writer.into_inner().ok()?.finalize())
    }

    fn of(event: &EngineEvent) -> Option<Self> {
        let (record, otp_origin) = match event {
            EngineEvent::RemotePasteReceived(record) => (record, None),
            EngineEvent::OtpReceived {
                record,
                origin_device_name,
            } if origin_device_name.len() <= MAX_DEVICE_NAME_BYTES => {
                (record, Some(origin_device_name.clone()))
            }
            _ => return None,
        };
        Some(Self {
            id: record.id,
            revision: Self::revision(record)?,
            otp_origin,
            live_hlc: None,
        })
    }

    fn load(&self, storage: &Storage) -> Option<EngineEvent> {
        let mut record = if let Some(live_hlc) = self.live_hlc {
            let (record, _, current_hlc) = storage.get_visible_live_item(self.id, now_unix_ms()).ok()??;
            if current_hlc != live_hlc { return None; }
            record
        } else {
            storage.get_visible_item_with_space(self.id, now_unix_ms()).ok()??.0
        };
        if record.id != self.id || Self::revision(&record)? != self.revision || record.is_deleted {
            return None;
        }
        if let Some(live_hlc) = self.live_hlc { record.updated_hlc = live_hlc; }
        Some(match &self.otp_origin {
            Some(origin) => {
                record.otp_info.as_ref()?;
                EngineEvent::OtpReceived {
                    record,
                    origin_device_name: origin.clone(),
                }
            }
            None => EngineEvent::RemotePasteReceived(record),
        })
    }
}

struct Entry {
    key: Option<PasteKey>,
    payload: Mutex<Option<Arc<EngineEvent>>>,
}

impl Entry {
    fn event(self: &Arc<Self>) -> Option<EngineEvent> {
        // Move the payload to the last reader when possible. The cache holds
        // weak references, so get_mut on the entry itself would always fail.
        let mut payload = self.payload.lock().unwrap_or_else(|e| e.into_inner());
        let event = if Arc::strong_count(self) == 1 {
            payload.take()?
        } else {
            payload.as_ref()?.clone()
        };
        drop(payload);
        Some(Arc::unwrap_or_clone(event))
    }
}

// Weak references let broadcast discard payloads immediately once the last
// subscriber advances or goes away. The FIFO only evicts; it cannot keep an
// already-consumed OTP or manifest alive.
struct Cache {
    entries: VecDeque<(Weak<Entry>, usize)>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl Cache {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            max_entries,
            max_bytes,
        }
    }

    fn insert(&mut self, entry: &Arc<Entry>, bytes: usize) {
        if bytes > self.max_bytes {
            entry
                .payload
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            return;
        }
        while self.entries.len() >= self.max_entries || self.bytes + bytes > self.max_bytes {
            let (old, size) = self.entries.pop_front().expect("non-empty cache");
            self.bytes -= size;
            if let Some(old) = old.upgrade() {
                old.payload.lock().unwrap_or_else(|e| e.into_inner()).take();
            }
        }
        self.entries.push_back((Arc::downgrade(entry), bytes));
        self.bytes += bytes;
    }
}

pub(super) struct EngineEventBus {
    // Preserve the raw subscribe() API. Reliable clients never subscribe to this
    // ring, which would otherwise retain a second full copy of urgent payloads.
    broadcast: broadcast::Sender<EngineEvent>,
    urgent: broadcast::Sender<Arc<Entry>>,
    background: broadcast::Sender<Arc<Entry>>,
    pastes: Mutex<Cache>,
    arrivals: Mutex<Cache>,
    receipts: Mutex<Cache>,
    updates: Mutex<Cache>,
    // The desktop holds at most one pending live image retry.
    live_image: Mutex<Option<(Uuid, HlcTimestamp, blake3::Hash)>>,
}

impl EngineEventBus {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            broadcast: broadcast::channel(capacity).0,
            urgent: broadcast::channel(REPLAY_SLOTS).0,
            background: broadcast::channel(capacity).0,
            pastes: Mutex::new(Cache::new(HOT_PASTES, 4 * MIB)),
            arrivals: Mutex::new(Cache::new(REPLAY_SLOTS, 32 * MIB)),
            receipts: Mutex::new(Cache::new(REPLAY_SLOTS, 8 * MIB)),
            updates: Mutex::new(Cache::new(capacity, 16 * MIB)),
            live_image: Mutex::new(None),
        }
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.broadcast.subscribe()
    }

    pub(super) fn subscribe_urgent(
        &self,
        storage: &Arc<Storage>,
        runtime: &Handle,
    ) -> UrgentEventStream {
        UrgentEventStream {
            rx: self.urgent.subscribe(),
            storage: Arc::downgrade(storage),
            runtime: runtime.clone(),
            pending: None,
        }
    }

    pub(super) fn subscribe_reliable(
        &self,
        storage: &Arc<Storage>,
        runtime: &Handle,
    ) -> ReliableEventStream {
        ReliableEventStream {
            urgent: self.subscribe_urgent(storage, runtime),
            background: self.background.subscribe(),
            urgent_closed: false,
            background_closed: false,
        }
    }

    pub(super) fn send(&self, event: EngineEvent) -> usize {
        self.send_inner(event, None)
    }

    pub(super) fn send_live_paste(&self, mut record: PasteRecord, live_hlc: HlcTimestamp) -> usize {
        if record.updated_hlc == live_hlc {
            return self.send(EngineEvent::RemotePasteReceived(record));
        }
        // A pin, OCR result or title can be newer than the copy. Match the stored
        // revision on replay, but only the original copy can win clipboard ordering.
        let key = PasteKey::revision(&record).map(|revision| PasteKey {
            id: record.id, revision, otp_origin: None, live_hlc: Some(live_hlc),
        });
        if record.primary_type == PasteType::Image {
            let mut image = self.live_image.lock().unwrap_or_else(|e| e.into_inner());
            if image.is_none_or(|(_, previous, _)| previous <= live_hlc) {
                *image = key.as_ref().map(|key| (record.id, live_hlc, key.revision));
            }
        }
        record.updated_hlc = live_hlc;
        self.send_inner(EngineEvent::RemotePasteReceived(record), key)
    }

    pub(super) fn matches_live_image(&self, record: &PasteRecord, revision: HlcTimestamp) -> bool {
        let saved = *self.live_image.lock().unwrap_or_else(|e| e.into_inner());
        saved.is_some_and(|(id, hlc, hash)| {
            id == record.id && hlc == revision && PasteKey::revision(record) == Some(hash)
        })
    }

    fn send_inner(&self, event: EngineEvent, live_key: Option<PasteKey>) -> usize {
        let urgent = event.is_urgent();
        let lane = if urgent {
            &self.urgent
        } else {
            &self.background
        };
        if lane.receiver_count() == 0 {
            return self.broadcast.send(event).unwrap_or(0);
        }
        let cache = match &event {
            _ if !urgent => &self.updates,
            EngineEvent::RemotePasteReceived(_) | EngineEvent::OtpReceived { .. } => &self.pastes,
            EngineEvent::TeamReceiptUpdated(_) => &self.receipts,
            _ => &self.arrivals,
        };
        let bytes = retained_bytes(&event);
        let legacy = (self.broadcast.receiver_count() != 0).then(|| event.clone());
        let entry = Arc::new(Entry {
            key: live_key.or_else(|| PasteKey::of(&event)),
            payload: Mutex::new(Some(Arc::new(event))),
        });
        {
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(&entry, bytes);
            let _ = lane.send(entry);
        }
        legacy
            .and_then(|event| self.broadcast.send(event).ok())
            .unwrap_or(0)
    }
}

/// Urgent-only cursor. Both receive methods expose gaps as `Lagged` and continue
/// from the first remaining event. A freshly subscribed cursor never sees history.
pub struct UrgentEventStream {
    rx: broadcast::Receiver<Arc<Entry>>,
    storage: Weak<Storage>,
    runtime: Handle,
    // Keep the in-flight read here, not in a recv future that select! may cancel.
    pending: Option<oneshot::Receiver<Option<EngineEvent>>>,
}

impl UrgentEventStream {
    fn start(&mut self, entry: Arc<Entry>) -> Result<EngineEvent, TryRecvError> {
        if let Some(event) = entry.event() {
            return Ok(event);
        }
        if entry.key.is_none() {
            return Err(TryRecvError::Lagged(1));
        }
        let storage = self.storage.clone();
        let (tx, rx) = oneshot::channel();
        self.pending = Some(rx);
        self.runtime.spawn_blocking(move || {
            if !tx.is_closed() {
                let event = storage
                    .upgrade()
                    .and_then(|db| entry.key.as_ref()?.load(&db));
                let _ = tx.send(event);
            }
        });
        Err(TryRecvError::Empty)
    }

    /// Starts at most one background storage read. While it is pending, returns
    /// Empty; use recv to wait without polling or allowing later events to overtake.
    pub fn try_recv(&mut self) -> Result<EngineEvent, TryRecvError> {
        if let Some(rx) = &mut self.pending {
            let result = match rx.try_recv() {
                Err(oneshot::error::TryRecvError::Empty) => return Err(TryRecvError::Empty),
                Ok(Some(event)) => Ok(event),
                _ => Err(TryRecvError::Lagged(1)),
            };
            self.pending = None;
            return result;
        }
        let entry = self.rx.try_recv()?;
        self.start(entry)
    }

    async fn finish(&mut self) -> Result<EngineEvent, RecvError> {
        let event = self.pending.as_mut().expect("pending replay").await;
        self.pending = None;
        event.ok().flatten().ok_or(RecvError::Lagged(1))
    }

    pub async fn recv(&mut self) -> Result<EngineEvent, RecvError> {
        if self.pending.is_some() {
            return self.finish().await;
        }
        let entry = self.rx.recv().await?;
        self.resolve(entry).await
    }

    async fn resolve(&mut self, entry: Arc<Entry>) -> Result<EngineEvent, RecvError> {
        match self.start(entry) {
            Ok(event) => Ok(event),
            Err(TryRecvError::Empty) => self.finish().await,
            Err(TryRecvError::Lagged(n)) => Err(RecvError::Lagged(n)),
            Err(TryRecvError::Closed) => Err(RecvError::Closed),
        }
    }
}

/// Independent cursors for urgent arrivals and best-effort background updates.
pub struct ReliableEventStream {
    urgent: UrgentEventStream,
    background: broadcast::Receiver<Arc<Entry>>,
    urgent_closed: bool,
    background_closed: bool,
}

impl ReliableEventStream {
    fn arrival(event: Result<EngineEvent, RecvError>) -> ReliableEngineEvent {
        match event {
            Ok(event) => ReliableEngineEvent::Event(Box::new(event)),
            Err(RecvError::Lagged(skipped)) => ReliableEngineEvent::UrgentLagged { skipped },
            Err(RecvError::Closed) => unreachable!("resolving an existing arrival"),
        }
    }

    fn update(entry: Arc<Entry>) -> ReliableEngineEvent {
        match entry.event() {
            Some(event) => ReliableEngineEvent::Event(Box::new(event)),
            None => ReliableEngineEvent::NonUrgentLagged { skipped: 1 },
        }
    }

    /// Drains urgent arrivals, including any in-flight replay, before background updates.
    pub async fn recv(&mut self) -> Option<ReliableEngineEvent> {
        loop {
            if self.urgent.pending.is_some() {
                return Some(Self::arrival(self.urgent.finish().await));
            }
            tokio::select! {
                biased;
                result = self.urgent.rx.recv(), if !self.urgent_closed => match result {
                    Ok(entry) => return Some(Self::arrival(self.urgent.resolve(entry).await)),
                    Err(RecvError::Lagged(skipped)) => return Some(ReliableEngineEvent::UrgentLagged { skipped }),
                    Err(RecvError::Closed) => self.urgent_closed = true,
                },
                result = self.background.recv(), if !self.background_closed => match result {
                    Ok(entry) => return Some(Self::update(entry)),
                    Err(RecvError::Lagged(skipped)) => return Some(ReliableEngineEvent::NonUrgentLagged { skipped }),
                    Err(RecvError::Closed) => self.background_closed = true,
                },
                else => return None,
            }
        }
    }

    /// Returns Empty while an earlier arrival is being recovered from storage.
    pub fn try_recv(&mut self) -> Result<ReliableEngineEvent, ReliableTryRecvError> {
        if !self.urgent_closed {
            match self.urgent.try_recv() {
                Ok(event) => return Ok(ReliableEngineEvent::Event(Box::new(event))),
                Err(TryRecvError::Lagged(skipped)) => {
                    return Ok(ReliableEngineEvent::UrgentLagged { skipped })
                }
                Err(TryRecvError::Closed) => self.urgent_closed = true,
                Err(TryRecvError::Empty) if self.urgent.pending.is_some() => {
                    return Err(ReliableTryRecvError::Empty)
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if !self.background_closed {
            match self.background.try_recv() {
                Ok(entry) => return Ok(Self::update(entry)),
                Err(TryRecvError::Lagged(skipped)) => {
                    return Ok(ReliableEngineEvent::NonUrgentLagged { skipped })
                }
                Err(TryRecvError::Closed) => self.background_closed = true,
                Err(TryRecvError::Empty) => {}
            }
        }
        Err(if self.urgent_closed && self.background_closed {
            ReliableTryRecvError::Closed
        } else {
            ReliableTryRecvError::Empty
        })
    }
}

// Account for the allocations actually retained, including spare capacity,
// rather than trusting wire sizes or charging for lazy multi-GB attachments.
fn retained_bytes(event: &EngineEvent) -> usize {
    use unisync_protocol::{EndpointAddr, PasteMutation};
    fn vec_bytes<T>(values: &Vec<T>) -> usize {
        values.capacity() * std::mem::size_of::<T>()
    }
    fn string(s: &Option<String>) -> usize {
        s.as_ref().map_or(0, String::capacity)
    }
    fn strings(v: &Vec<String>) -> usize {
        vec_bytes(v) + v.iter().map(String::capacity).sum::<usize>()
    }
    fn endpoints(v: &Vec<EndpointAddr>) -> usize {
        vec_bytes(v)
            + v.iter()
                .map(|e| e.ip.capacity() + string(&e.interface_name))
                .sum::<usize>()
    }
    fn paste(p: &PasteRecord) -> usize {
        let mut bytes = vec_bytes(&p.representations)
            + vec_bytes(&p.relay_seen)
            + strings(&p.tags)
            + string(&p.source_app_id)
            + string(&p.source_app_name)
            + string(&p.code_language)
            + string(&p.ocr_text)
            + string(&p.url_title)
            + p.color_info.as_ref().map_or(0, |c| c.hex.capacity());
        if let Some(otp) = &p.otp_info {
            bytes += otp.code.capacity()
                + otp.normalized_code.capacity()
                + string(&otp.service_name)
                + string(&otp.domain_hint)
                + string(&otp.sender_label);
        }
        for rep in &p.representations {
            bytes += rep.mime_type.capacity() + rep.inline_data.as_ref().map_or(0, Vec::capacity);
            if let Some(blob) = &rep.blob_ref {
                bytes += string(&blob.file_name)
                    + blob.thumbnail_bytes.as_ref().map_or(0, Vec::capacity)
                    + vec_bytes(&blob.file_manifest)
                    + blob
                        .file_manifest
                        .iter()
                        .map(|f| f.relative_path.capacity())
                        .sum::<usize>();
            }
        }
        bytes
    }

    let heap = match event {
        EngineEvent::LocalPasteCaptured(p)
        | EngineEvent::RemoteHistoryUpdated(p)
        | EngineEvent::RemotePasteReceived(p) => paste(p),
        EngineEvent::OtpReceived {
            record,
            origin_device_name,
        } => paste(record) + origin_device_name.capacity(),
        EngineEvent::TeamOfferArrived(o) => {
            o.team_circle_name.capacity()
                + o.team_circle_monogram.capacity()
                + o.sender_display_name.capacity()
                + o.sender_initials.capacity()
                + o.sender_device_name.capacity()
                + string(&o.note)
                + vec_bytes(&o.items)
                + o.items
                    .iter()
                    .map(|i| {
                        i.preview_text.capacity()
                            + string(&i.file_name)
                            + i.thumbnail_bytes.as_ref().map_or(0, Vec::capacity)
                    })
                    .sum::<usize>()
        }
        EngineEvent::TeamReceiptUpdated(b) => {
            b.team_circle_name.capacity()
                + vec_bytes(&b.device_receipts)
                + b.device_receipts
                    .iter()
                    .map(|r| {
                        r.recipient_user_name.capacity()
                            + r.recipient_initials.capacity()
                            + r.recipient_device_name.capacity()
                            + string(&r.blake3_receipt)
                            + string(&r.error)
                    })
                    .sum::<usize>()
        }
        EngineEvent::FileTransferUpdated(t) => {
            t.peer_device_name.capacity()
                + string(&t.current_file)
                + string(&t.note)
                + string(&t.error)
                + vec_bytes(&t.entries)
                + t.entries
                    .iter()
                    .map(|e| e.relative_path.capacity() + string(&e.mime_type))
                    .sum::<usize>()
                + vec_bytes(&t.saved_paths)
                + t.saved_paths
                    .iter()
                    .chain(t.save_dir.iter())
                    .map(|p| p.capacity())
                    .sum::<usize>()
        }
        EngineEvent::PeerConnected { device_name, .. } => device_name.capacity(),
        EngineEvent::PairingCompleted { peer, .. } => {
            peer.device_name.capacity()
                + peer.os_version.capacity()
                + peer.app_version.capacity()
                + string(&peer.iroh_node_id)
                + endpoints(&peer.endpoints)
        }
        EngineEvent::PeerDiscovered(p) => {
            p.device_name.capacity() + string(&p.iroh_node_id) + endpoints(&p.endpoints)
        }
        EngineEvent::ItemMutated(m) => match m {
            PasteMutation::EditText {
                new_text, new_html, ..
            } => new_text.capacity() + string(new_html),
            PasteMutation::SetTags { tags, .. } => strings(tags),
            PasteMutation::SetOcrText { ocr_text, .. } => ocr_text.capacity(),
            PasteMutation::SetUrlTitle { url_title, .. } => url_title.capacity(),
            _ => 0,
        },
        EngineEvent::SpacesChanged(s) => {
            s.device_roles.capacity() * 64
                + s.device_roles.keys().map(String::capacity).sum::<usize>()
                + vec_bytes(&s.routing_rules)
                + s.routing_rules
                    .iter()
                    .map(|r| r.rule_id.capacity() + r.pattern.capacity())
                    .sum::<usize>()
        }
        EngineEvent::ClipboardDeliveryChanged(_)
        | EngineEvent::PeerDisconnected { .. }
        | EngineEvent::CircleUpdated { .. }
        | EngineEvent::PeerDiscoveryChanged
        | EngineEvent::NearbyPairingChanged
        | EngineEvent::ClipboardDownloadPolicyChanged
        | EngineEvent::ClipboardDownloadAvailabilityChanged(_)
        | EngineEvent::ItemExpired { .. }
        | EngineEvent::TeamCirclesChanged
        | EngineEvent::TeamNearbyJoinChanged
        | EngineEvent::TeamInboxChanged => 0,
    };
    std::mem::size_of::<EngineEvent>() + heap
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_protocol::{CircleId, DeviceId, TransportTier};

    #[tokio::test]
    async fn stalled_cursors_report_the_exact_gap_then_drain_in_order_and_close() {
        let bus = EngineEventBus::new(4);
        let storage = Arc::new(Storage::open_in_memory(&[7; 32]).unwrap());
        let mut urgent = bus.subscribe_urgent(&storage, &Handle::current());
        let mut reliable = bus.subscribe_reliable(&storage, &Handle::current());
        assert_eq!(bus.broadcast.receiver_count(), 0);
        bus.send(EngineEvent::PeerDiscoveryChanged);
        let count = REPLAY_SLOTS + 19;
        for epoch in 0..count {
            bus.send(EngineEvent::CircleUpdated {
                circle_id: CircleId([3; 16]),
                epoch: epoch as u64,
                member_count: 1,
            });
        }
        assert_eq!(bus.urgent.len(), REPLAY_SLOTS);
        {
            let cache = bus.arrivals.lock().unwrap();
            assert_eq!(cache.entries.len(), REPLAY_SLOTS);
            assert!(cache.bytes <= cache.max_bytes);
        }
        let mut late = bus.subscribe_urgent(&storage, &Handle::current());
        assert!(matches!(late.try_recv(), Err(TryRecvError::Empty)));
        drop(bus);
        assert!(matches!(urgent.recv().await, Err(RecvError::Lagged(19))));
        assert!(matches!(
            reliable.try_recv(),
            Ok(ReliableEngineEvent::UrgentLagged { skipped: 19 })
        ));
        for expected in 19..count {
            let Some(ReliableEngineEvent::Event(event)) = reliable.recv().await else {
                panic!("missing retained event");
            };
            for next in [urgent.try_recv().unwrap(), *event] {
                assert!(
                    matches!(next, EngineEvent::CircleUpdated { epoch, .. } if epoch == expected as u64)
                );
            }
        }
        assert!(matches!(urgent.try_recv(), Err(TryRecvError::Closed)));
        assert!(
            matches!(reliable.recv().await, Some(ReliableEngineEvent::Event(event))
            if matches!(*event, EngineEvent::PeerDiscoveryChanged))
        );
        assert!(reliable.recv().await.is_none());
    }

    #[tokio::test]
    async fn live_paste_uses_copy_time_with_newer_metadata_on_hot_and_cold_delivery() {
        use crate::engine::{transfer_recovery_tests::{config, pair}, UniSyncEngine};
        use crate::ClipboardProbe;
        use unisync_protocol::{HlcTimestamp, PasteMutation, ReplicaState, SharingScope};

        let sender_dir = tempfile::tempdir().unwrap();
        let receiver_dir = tempfile::tempdir().unwrap();
        let sender = UniSyncEngine::start(config(sender_dir.path(), "Sender")).await.unwrap();
        let receiver = UniSyncEngine::start(config(receiver_dir.path(), "Receiver")).await.unwrap();
        pair(&sender, &receiver).await;
        let local = receiver.capture_local_text("newer local".into(), None, None, &ClipboardProbe::default())
            .await.unwrap().unwrap();
        let mut base = local.clone();
        base.id = Uuid::now_v7();
        base.origin_device_id = sender.device_id();
        base.created_hlc = HlcTimestamp::new(local.updated_hlc.physical_ms - 2, 0, sender.device_id());
        base.updated_hlc = base.created_hlc;
        let metadata_hlc = HlcTimestamp::new(local.updated_hlc.physical_ms + 2, 0, sender.device_id());
        let state = ReplicaState {
            scope: SharingScope::Circle,
            mutations: vec![PasteMutation::SetPinned { item_id: base.id, pinned: true, hlc: metadata_hlc }],
            base: base.clone(),
        };
        let mut hot = receiver.subscribe_urgent();
        let mut cold = receiver.subscribe_urgent();
        receiver.receive_replica_revision(sender.device_id(), state, true, None, None).unwrap();
        let hot_record = match hot.recv().await.unwrap() {
            EngineEvent::RemotePasteReceived(record) => record,
            event => panic!("unexpected event: {event:?}"),
        };
        assert!(hot_record.is_pinned);
        assert_eq!(hot_record.updated_hlc, base.updated_hlc);
        assert!(hot_record.updated_hlc < local.updated_hlc, "newer local copy must win");
        assert_eq!(receiver.storage.get_item(base.id).unwrap().unwrap().updated_hlc, metadata_hlc);

        let entry = receiver.events.pastes.lock().unwrap().entries.front().unwrap().0.upgrade().unwrap();
        entry.payload.lock().unwrap().take();
        let cold_record = match cold.recv().await.unwrap() {
            EngineEvent::RemotePasteReceived(record) => record,
            event => panic!("unexpected event: {event:?}"),
        };
        assert_eq!(cold_record, hot_record);
        let mut stale = receiver.subscribe_urgent();
        let stored = receiver.storage.get_item(base.id).unwrap().unwrap();
        receiver.events.send_live_paste(stored, base.updated_hlc);
        receiver.set_pinned(base.id, false).await.unwrap();
        let entry = receiver.events.pastes.lock().unwrap().entries.back().unwrap().0.upgrade().unwrap();
        entry.payload.lock().unwrap().take();
        assert!(matches!(stale.recv().await, Err(RecvError::Lagged(1))));
        sender.shutdown();
        receiver.shutdown();
    }

    #[tokio::test]
    async fn cold_clip_replay_survives_try_recv_and_rejects_a_changed_revision() {
        use crate::engine::{transfer_recovery_tests::config, UniSyncEngine};
        use crate::ClipboardProbe;

        let dir = tempfile::tempdir().unwrap();
        let engine = UniSyncEngine::start(config(dir.path(), "Cursor"))
            .await
            .unwrap();
        let clip = engine
            .capture_local_text(
                "original arrival".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let mut urgent = engine.subscribe_urgent();
        let mut reliable = engine.subscribe_reliable();
        // Force the original record past the payload limit with real, distinct
        // live sequence entries. A superseded version of the same ID must
        // produce a gap, never a second delivery of the current revision.
        let mut prior = clip.clone();
        prior.tags.push("earlier revision".into());
        engine.events.send(EngineEvent::RemotePasteReceived(prior));
        engine
            .events
            .send(EngineEvent::RemotePasteReceived(clip.clone()));
        for i in 0..HOT_PASTES {
            let mut other = clip.clone();
            other.id = Uuid::from_u128(i as u128);
            engine.events.send(EngineEvent::RemotePasteReceived(other));
        }
        {
            let cache = engine.events.pastes.lock().unwrap();
            assert_eq!(cache.entries.len(), HOT_PASTES);
            assert!(cache.bytes <= cache.max_bytes);
        }
        assert!(matches!(urgent.try_recv(), Err(TryRecvError::Empty)));
        assert!(matches!(
            reliable.try_recv(),
            Err(ReliableTryRecvError::Empty)
        ));
        assert!(matches!(urgent.recv().await, Err(RecvError::Lagged(1))));
        assert!(matches!(
            reliable.recv().await,
            Some(ReliableEngineEvent::UrgentLagged { skipped: 1 })
        ));
        assert!(
            matches!(urgent.recv().await, Ok(EngineEvent::RemotePasteReceived(r)) if r == clip)
        );
        assert!(
            matches!(reliable.recv().await, Some(ReliableEngineEvent::Event(event))
            if matches!(&*event, EngineEvent::RemotePasteReceived(r) if *r == clip))
        );
        engine.shutdown();
    }

    #[tokio::test]
    async fn payload_eviction_is_shared_and_explicit_before_the_slot_limit() {
        let bus = EngineEventBus::new(4);
        let storage = Arc::new(Storage::open_in_memory(&[9; 32]).unwrap());
        let mut urgent = bus.subscribe_urgent(&storage, &Handle::current());
        let mut reliable = bus.subscribe_reliable(&storage, &Handle::current());
        let event = EngineEvent::PeerConnected {
            device_id: DeviceId([1; 16]),
            device_name: "a".repeat(128),
            tier: TransportTier::Lan,
        };
        let bytes = retained_bytes(&event);
        bus.arrivals.lock().unwrap().max_bytes = bytes;
        bus.send(event.clone());
        bus.send(event);
        {
            let cache = bus.arrivals.lock().unwrap();
            assert_eq!(cache.bytes, bytes);
            assert_eq!(cache.entries.len(), 1);
        }
        assert!(matches!(urgent.try_recv(), Err(TryRecvError::Lagged(1))));
        assert!(matches!(
            reliable.recv().await,
            Some(ReliableEngineEvent::UrgentLagged { skipped: 1 })
        ));
        assert!(matches!(
            urgent.recv().await,
            Ok(EngineEvent::PeerConnected { .. })
        ));
        assert!(
            matches!(reliable.try_recv(), Ok(ReliableEngineEvent::Event(event))
            if matches!(*event, EngineEvent::PeerConnected { .. }))
        );
        assert!(bus.arrivals.lock().unwrap().entries[0]
            .0
            .upgrade()
            .is_none());
    }
}
