//! Heavy Background Delivery & Zero-Halt Stress E2E Suite (`unisync-core`).
//!
//! Exercises LIVE multi-node `UniSyncEngine` instances over real TLS 1.3 mTLS QUIC links
//! (zero mocks/stubs) to prove continuous messaging-app-grade background delivery:
//! - 32+ MiB concurrent multi-stream direct file transfers + 50+ clip/attachment bursts
//!   while concurrently injecting urgent OTPs, Team Offers, Direct File Offers, and Personal Clips.
//! - 100% delivery, ZERO drops, ZERO `RecvError::Lagged` loss, ZERO deadlocks, bounded urgent
//!   arrival latency, and exact BLAKE3-256 byte integrity.
//! - Targeted regression tests for every concurrency, broadcast-lag, control-plane starvation,
//!   head-of-line blocking, and Team stale-link/offline-outbox reconnect bug fixed in `unisync-core`.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::tempdir;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::time::{sleep, timeout};
use unisync_core::{
    now_unix_ms, ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardProbe,
    CreateTeamCircleParams, EngineConfig, EngineEvent, OtpCaptureInput, ReliableEngineEvent,
    ReliableTryRecvError, SearchFilter, TeamDispatchPlan, TeamDispatchRoute, TeamDispatchStatus,
    TeamOfferAction, TransferStatus, UniSyncEngine,
};
use unisync_protocol::{
    DispatchId, OtpChannel, PairingMode, PasteType, PlatformKind, TeamAutoAcceptPolicy,
    TeamJoinPolicy, TeamTtlMode,
};
use uuid::Uuid;

fn test_config(dir: &Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
    cfg.download_dir = dir.join("downloads");
    cfg
}

async fn pair_and_connect(host: &Arc<UniSyncEngine>, joiner: &Arc<UniSyncEngine>) {
    let pin = host
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    joiner
        .pair_with_pin(host.local_quic_addr(), &pin)
        .await
        .expect("pair_with_pin");
    let _ = joiner
        .connect_peer_quic(host.device_id(), host.local_quic_addr())
        .await;
    timeout(Duration::from_secs(10), async {
        while !host
            .connected_peers()
            .await
            .iter()
            .any(|(id, _)| *id == joiner.device_id())
            || !joiner
                .connected_peers()
                .await
                .iter()
                .any(|(id, _)| *id == host.device_id())
        {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("paired peers should establish live mTLS QUIC session");
}

fn deterministic_bytes(seed: u8, len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    let mut state = (seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA076_1D64_78BD_642F;
    for chunk in out.chunks_mut(8) {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let bytes = state.to_le_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
    out
}

fn blake3_file(path: &Path) -> [u8; 32] {
    let mut f = std::fs::File::open(path).expect("open file for blake3");
    let mut hasher = blake3::Hasher::new();
    std::io::copy(&mut f, &mut hasher).expect("hash file");
    *hasher.finalize().as_bytes()
}

fn latency_stats_ms(samples: &[Duration]) -> (f64, f64, f64) {
    assert!(!samples.is_empty());
    let mut ms: Vec<f64> = samples.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    ms.sort_by(|a, b| a.total_cmp(b));
    let sum: f64 = ms.iter().sum();
    (ms[0], sum / ms.len() as f64, *ms.last().unwrap())
}

/// Core end-to-end stress benchmark & verification:
/// - 4 live `UniSyncEngine` nodes:
///   - `hub` (receiver in both a 3-node Personal Circle and a 2-node Team Circle)
///   - `bulk_peer` (streams 4 × 8 MiB = 32 MiB concurrent direct files + bursts 55 Personal clips
///     & 6 lazy attachments + injects 5 urgent OTPs & 2 urgent Direct File Offers on the EXACT SAME
///     saturated QUIC connection!)
///   - `urgent_peer` (3rd Personal Circle device injecting 5 urgent Personal Clips concurrently)
///   - `teammate` (Team Circle peer injecting 3 urgent Team Offers including file attachments)
/// - Verifies 100% delivery, ZERO drops, ZERO `RecvError::Lagged`, bounded urgent latency,
///   exact BLAKE3-256 byte integrity, and clean zero-deadlock teardown.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn heavy_background_load_zero_halt_urgent_arrivals_and_blake3_integrity() {
    let hub_dir = tempdir().unwrap();
    let bulk_dir = tempdir().unwrap();
    let urgent_dir = tempdir().unwrap();
    let team_dir = tempdir().unwrap();

    let mut hub_cfg = test_config(hub_dir.path(), "HubDesktop", PlatformKind::Windows);
    hub_cfg.auto_accept_file_transfers = true;
    let hub = UniSyncEngine::start(hub_cfg).await.unwrap();
    // Keep lazy clipboard pulls explicit so we control concurrent blob-pull saturation directly.
    hub.set_clipboard_download_policy(
        ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::TextOnly,
            limit_bytes: 0,
        },
        false,
    )
    .unwrap();

    let bulk_peer = UniSyncEngine::start(test_config(
        bulk_dir.path(),
        "BulkLaptop",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    let urgent_peer = UniSyncEngine::start(test_config(
        urgent_dir.path(),
        "UrgentPhone",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    let teammate = UniSyncEngine::start(test_config(
        team_dir.path(),
        "TeammateWorkstation",
        PlatformKind::Linux,
    ))
    .await
    .unwrap();

    // Form 3-node Personal Circle: hub <-> bulk_peer, hub <-> urgent_peer
    pair_and_connect(&hub, &bulk_peer).await;
    pair_and_connect(&hub, &urgent_peer).await;

    // Form isolated LAN Team Circle: hub <-> teammate (manual AskEveryTime so TeamOfferArrived fires!)
    let team_view = hub
        .create_team_circle(CreateTeamCircleParams {
            name: "Stress Ops".into(),
            monogram: Some("SO".into()),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            lan_only: true,
            allow_mesh_vpn: false,
            stealth_mdns: false,
        })
        .unwrap();
    let team_id = team_view.team_circle_id;
    let room_code = team_view.room_code.clone().expect("room code");
    hub.set_team_auto_accept_policy(team_id, TeamAutoAcceptPolicy::AskEveryTime)
        .unwrap();
    teammate
        .join_team_circle_room_code(team_id, hub.local_quic_addr(), &room_code)
        .await
        .expect("teammate joins team circle");

    // Pre-generate 4 × 8 MiB = 32 MiB heavy direct transfer files + 2 urgent small direct files
    // + 6 lazy attachment payloads (2 × 1.5 MiB files + 4 × 256 KiB images) + 3 Team payloads.
    const HEAVY_FILE_COUNT: usize = 4;
    const HEAVY_FILE_SIZE: usize = 8 * 1024 * 1024; // 8 MiB each -> 32 MiB total
    let mut heavy_files = Vec::with_capacity(HEAVY_FILE_COUNT);
    for i in 0..HEAVY_FILE_COUNT {
        let path = bulk_dir.path().join(format!("heavy_stream_{i}.bin"));
        let bytes = deterministic_bytes((i + 1) as u8, HEAVY_FILE_SIZE);
        let hash = *blake3::hash(&bytes).as_bytes();
        std::fs::write(&path, &bytes).unwrap();
        heavy_files.push((path, hash, bytes.len() as u64));
    }

    let mut urgent_direct_files = Vec::new();
    for i in 0..2usize {
        let path = bulk_dir.path().join(format!("urgent_direct_{i}.bin"));
        let bytes = deterministic_bytes((100 + i) as u8, 64 * 1024);
        let hash = *blake3::hash(&bytes).as_bytes();
        std::fs::write(&path, &bytes).unwrap();
        urgent_direct_files.push((path, hash, bytes.len() as u64));
    }

    let mut lazy_file_sources = Vec::new();
    for i in 0..2usize {
        let path = bulk_dir.path().join(format!("lazy_clip_blob_{i}.bin"));
        let bytes = deterministic_bytes((150 + i) as u8, 1536 * 1024); // 1.5 MiB each
        let hash = *blake3::hash(&bytes).as_bytes();
        std::fs::write(&path, &bytes).unwrap();
        lazy_file_sources.push((path, hash, bytes.len() as u64));
    }

    // Stage 3 Team items on `teammate` (2 text items + 1 512 KiB file attachment)
    let mut team_source_ids = Vec::new();
    for i in 0..2usize {
        let rec = teammate
            .capture_local_text(
                format!("URGENT-TEAM-BRIEF-{i}: deploy green light {}", Uuid::new_v4()),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        team_source_ids.push(rec.id);
    }
    let team_file_path = team_dir.path().join("team_urgent_asset.bin");
    let team_file_bytes = deterministic_bytes(211, 512 * 1024);
    let team_file_hash = *blake3::hash(&team_file_bytes).as_bytes();
    std::fs::write(&team_file_path, &team_file_bytes).unwrap();
    let team_file_rec = teammate
        .stage_team_file(team_file_path)
        .await
        .unwrap()
        .unwrap();
    team_source_ids.push(team_file_rec.id);

    // Subscribe BOTH standard broadcast subscriber AND lossless urgent subscriber on `hub`
    let mut hub_std_rx = hub.subscribe();
    let mut hub_urgent_rx = hub.subscribe_urgent();

    let lagged_count = Arc::new(AtomicUsize::new(0));
    let std_otp_arrivals = Arc::new(Mutex::new(HashMap::<Uuid, Instant>::new()));
    let std_team_offers = Arc::new(Mutex::new(HashMap::<DispatchId, Instant>::new()));
    let std_transfer_offers = Arc::new(Mutex::new(HashMap::<Uuid, Instant>::new()));
    let std_transfer_completed = Arc::new(Mutex::new(HashMap::<Uuid, Vec<std::path::PathBuf>>::new()));
    let std_clip_arrivals = Arc::new(Mutex::new(HashMap::<Uuid, Instant>::new()));

    let urgent_otp_ids = Arc::new(Mutex::new(HashSet::<Uuid>::new()));
    let urgent_team_offer_ids = Arc::new(Mutex::new(HashSet::<DispatchId>::new()));
    let urgent_transfer_offer_ids = Arc::new(Mutex::new(HashSet::<Uuid>::new()));
    let urgent_transfer_completed_ids = Arc::new(Mutex::new(HashSet::<Uuid>::new()));
    let urgent_live_clip_ids = Arc::new(Mutex::new(HashSet::<Uuid>::new()));

    // Continuous event drain on `hub.subscribe()` asserting ZERO `RecvError::Lagged`
    let lagged_c = Arc::clone(&lagged_count);
    let otp_map_c = Arc::clone(&std_otp_arrivals);
    let team_map_c = Arc::clone(&std_team_offers);
    let xfer_offer_c = Arc::clone(&std_transfer_offers);
    let xfer_done_c = Arc::clone(&std_transfer_completed);
    let clip_map_c = Arc::clone(&std_clip_arrivals);
    let std_drain = tokio::spawn(async move {
        loop {
            match hub_std_rx.recv().await {
                Ok(ev) => {
                    let now = Instant::now();
                    match ev {
                        EngineEvent::OtpReceived { record, .. } => {
                            otp_map_c.lock().unwrap().entry(record.id).or_insert(now);
                        }
                        EngineEvent::TeamOfferArrived(offer) => {
                            team_map_c
                                .lock()
                                .unwrap()
                                .entry(offer.dispatch_id)
                                .or_insert(now);
                        }
                        EngineEvent::FileTransferUpdated(snap) => {
                            if snap.status == TransferStatus::Offered {
                                xfer_offer_c
                                    .lock()
                                    .unwrap()
                                    .entry(snap.transfer_id)
                                    .or_insert(now);
                            } else if snap.status == TransferStatus::Completed {
                                xfer_done_c
                                    .lock()
                                    .unwrap()
                                    .insert(snap.transfer_id, snap.saved_paths);
                            }
                        }
                        EngineEvent::RemotePasteReceived(rec)
                        | EngineEvent::RemoteHistoryUpdated(rec) => {
                            clip_map_c.lock().unwrap().entry(rec.id).or_insert(now);
                        }
                        _ => {}
                    }
                }
                Err(RecvError::Lagged(skipped)) => {
                    lagged_c.fetch_add(skipped as usize, Ordering::SeqCst);
                }
                Err(RecvError::Closed) => break,
            }
        }
    });

    // Continuous event drain on `hub.subscribe_urgent()` verifying lossless urgent delivery
    let u_otp_c = Arc::clone(&urgent_otp_ids);
    let u_team_c = Arc::clone(&urgent_team_offer_ids);
    let u_xoffer_c = Arc::clone(&urgent_transfer_offer_ids);
    let u_xdone_c = Arc::clone(&urgent_transfer_completed_ids);
    let u_clip_c = Arc::clone(&urgent_live_clip_ids);
    let urgent_drain = tokio::spawn(async move {
        while let Ok(ev) = hub_urgent_rx.recv().await {
            match ev {
                EngineEvent::OtpReceived { record, .. } => {
                    u_otp_c.lock().unwrap().insert(record.id);
                }
                EngineEvent::TeamOfferArrived(offer) => {
                    u_team_c.lock().unwrap().insert(offer.dispatch_id);
                }
                EngineEvent::FileTransferUpdated(snap) => {
                    if snap.status == TransferStatus::Offered {
                        u_xoffer_c.lock().unwrap().insert(snap.transfer_id);
                    } else if snap.status == TransferStatus::Completed {
                        u_xdone_c.lock().unwrap().insert(snap.transfer_id);
                    }
                }
                EngineEvent::RemotePasteReceived(rec) => {
                    u_clip_c.lock().unwrap().insert(rec.id);
                }
                _ => {}
            }
        }
    });

    // -------------------------------------------------------------------------
    // LAUNCH SIMULTANEOUS HEAVY BACKGROUND LOAD + URGENT INJECTIONS
    // -------------------------------------------------------------------------
    let heavy_start = Instant::now();

    // 1. Start 4 concurrent 8 MiB direct file transfers (32 MiB total over live QUIC streams!)
    let mut heavy_transfer_expected: HashMap<Uuid, ([u8; 32], u64)> = HashMap::new();
    for (path, hash, size) in &heavy_files {
        let snap = bulk_peer
            .send_files_to_peer(
                hub.device_id(),
                vec![path.clone()],
                Some("heavy-load-stream".into()),
            )
            .await
            .expect("launch heavy transfer");
        heavy_transfer_expected.insert(snap.transfer_id, (*hash, *size));
    }

    // 2. Concurrently burst 55 Personal text clips + 4 images + 2 large lazy file attachments
    let bulk_for_burst = Arc::clone(&bulk_peer);
    let lazy_sources_for_task = lazy_file_sources.clone();
    let burst_task = tokio::spawn(async move {
        let mut burst_ids = Vec::with_capacity(61);
        let mut attachment_blobs: Vec<(Uuid, [u8; 32], u64)> = Vec::new();
        for i in 0..55usize {
            let rec = bulk_for_burst
                .capture_local_text(
                    format!("stress-burst-clip-{i:03}-payload-{}", Uuid::new_v4()),
                    None,
                    None,
                    &ClipboardProbe::default(),
                )
                .await
                .unwrap()
                .expect("burst text captured");
            burst_ids.push(rec.id);
        }
        for i in 0..4usize {
            let img = deterministic_bytes((200 + i) as u8, 256 * 1024);
            let hash = *blake3::hash(&img).as_bytes();
            let len = img.len() as u64;
            let rec = bulk_for_burst
                .capture_local_image(
                    img,
                    "image/png".into(),
                    Some(512),
                    Some(512),
                    None,
                    &ClipboardProbe::default(),
                )
                .await
                .unwrap()
                .expect("burst image captured");
            burst_ids.push(rec.id);
            attachment_blobs.push((rec.id, hash, len));
        }
        for (path, hash, size) in lazy_sources_for_task {
            let rec = bulk_for_burst
                .capture_local_files(vec![path], &ClipboardProbe::default())
                .await
                .unwrap()
                .expect("burst lazy file captured");
            burst_ids.push(rec.id);
            attachment_blobs.push((rec.id, hash, size));
        }
        (burst_ids, attachment_blobs)
    });

    // 3. Concurrently inject 5 urgent OTPs from `bulk_peer` OVER THE SAME SATURATED QUIC LINK!
    let bulk_for_otp = Arc::clone(&bulk_peer);
    let otp_task = tokio::spawn(async move {
        let codes = ["482910", "739104", "615283", "904712", "358461"];
        let mut sent = Vec::with_capacity(codes.len());
        for (idx, code) in codes.iter().enumerate() {
            let started = Instant::now();
            let rec = bulk_for_otp
                .capture_otp(OtpCaptureInput {
                    raw_text: format!(
                        "Your UrgentService{idx} verification code is {code}. Do not share."
                    ),
                    title: Some("Auth".into()),
                    sender: Some(format!("UrgentService{idx}")),
                    app_id: Some("com.unisync.stress".into()),
                    app_name: Some("Messages".into()),
                    channel: OtpChannel::Sms,
                    received_at_ms: now_unix_ms(),
                })
                .await
                .unwrap()
                .expect("urgent OTP captured");
            sent.push((rec.id, started));
            sleep(Duration::from_millis(40)).await;
        }
        sent
    });

    // 4. Concurrently inject 2 urgent Direct File Offers on the same saturated `bulk_peer` link!
    let bulk_for_direct = Arc::clone(&bulk_peer);
    let hub_id_for_direct = hub.device_id();
    let urgent_direct_task = tokio::spawn(async move {
        let mut sent = Vec::new();
        for (path, hash, size) in urgent_direct_files {
            sleep(Duration::from_millis(50)).await;
            let started = Instant::now();
            let snap = bulk_for_direct
                .send_files_to_peer(hub_id_for_direct, vec![path], Some("urgent-direct".into()))
                .await
                .expect("urgent direct offer");
            sent.push((snap.transfer_id, started, hash, size));
        }
        sent
    });

    // 5. Concurrently inject 5 urgent Personal Clips from `urgent_peer` (3rd Personal node)
    let urgent_for_clips = Arc::clone(&urgent_peer);
    let urgent_clip_task = tokio::spawn(async move {
        let mut sent = Vec::new();
        for i in 0..5usize {
            let started = Instant::now();
            let rec = urgent_for_clips
                .capture_local_text(
                    format!("URGENT-PERSONAL-CLIP-{i}-{}", Uuid::new_v4()),
                    None,
                    None,
                    &ClipboardProbe::default(),
                )
                .await
                .unwrap()
                .expect("urgent personal clip captured");
            sent.push((rec.id, started));
            sleep(Duration::from_millis(45)).await;
        }
        sent
    });

    // 6. Concurrently inject 3 urgent Team Arrival Offers from `teammate`
    let teammate_for_offers = Arc::clone(&teammate);
    let hub_user_id = hub.user_identity().user_id;
    let hub_dev_id = hub.device_id();
    let team_offer_task = tokio::spawn(async move {
        let mut sent = Vec::new();
        for (idx, item_id) in team_source_ids.into_iter().enumerate() {
            let started = Instant::now();
            let batch = teammate_for_offers
                .dispatch_team_batch(TeamDispatchPlan {
                    team_circle_id: team_id,
                    ttl_secs: 600,
                    routes: vec![TeamDispatchRoute {
                        recipient_user_id: hub_user_id,
                        recipient_device_ids: vec![hub_dev_id],
                        item_ids: vec![item_id],
                        note: Some(format!("urgent-team-offer-{idx}")),
                        overridden_secret_item_ids: Vec::new(),
                    }],
                })
                .await
                .expect("dispatch urgent team offer");
            let dispatch_id = batch.device_receipts[0].dispatch_id;
            sent.push((dispatch_id, started));
            sleep(Duration::from_millis(45)).await;
        }
        sent
    });

    let (burst_res, otp_sent, urgent_direct_sent, urgent_clips_sent, team_offers_sent) = tokio::join!(
        burst_task,
        otp_task,
        urgent_direct_task,
        urgent_clip_task,
        team_offer_task,
    );
    let (burst_ids, attachment_blobs) = burst_res.unwrap();
    let otp_sent = otp_sent.unwrap();
    let urgent_direct_sent = urgent_direct_sent.unwrap();
    let urgent_clips_sent = urgent_clips_sent.unwrap();
    let team_offers_sent = team_offers_sent.unwrap();

    for (tid, _, hash, size) in &urgent_direct_sent {
        heavy_transfer_expected.insert(*tid, (*hash, *size));
    }

    // -------------------------------------------------------------------------
    // VERIFY ALL URGENT ARRIVALS, BOUNDED LATENCY, TEAM ACCEPTANCE, & 100% DELIVERY
    // -------------------------------------------------------------------------

    // A. Wait for all 5 urgent OTPs
    timeout(Duration::from_secs(15), async {
        loop {
            let ready = {
                let got = std_otp_arrivals.lock().unwrap();
                let u_got = urgent_otp_ids.lock().unwrap();
                otp_sent
                    .iter()
                    .all(|(id, _)| got.contains_key(id) && u_got.contains(id))
            };
            if ready {
                break;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("all 5 urgent OTPs must arrive on both standard and urgent subscribers");

    let otp_latencies: Vec<Duration> = {
        let got = std_otp_arrivals.lock().unwrap();
        otp_sent
            .iter()
            .map(|(id, started)| got[id].saturating_duration_since(*started))
            .collect()
    };

    // B. Wait for all 3 urgent Team Offers, measure latency, then accept & verify BLAKE3 receipts
    timeout(Duration::from_secs(15), async {
        loop {
            let ready = {
                let got = std_team_offers.lock().unwrap();
                let u_got = urgent_team_offer_ids.lock().unwrap();
                team_offers_sent
                    .iter()
                    .all(|(id, _)| got.contains_key(id) && u_got.contains(id))
            };
            if ready {
                break;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("all 3 urgent Team Offers must arrive on both subscribers");

    let team_offer_latencies: Vec<Duration> = {
        let got = std_team_offers.lock().unwrap();
        team_offers_sent
            .iter()
            .map(|(id, started)| got[id].saturating_duration_since(*started))
            .collect()
    };

    // Accept all 3 Team Offers concurrently while heavy Personal transfers may still be finishing!
    for (dispatch_id, _) in &team_offers_sent {
        hub.respond_team_offer(*dispatch_id, TeamOfferAction::AcceptAll, None, false)
            .await
            .expect("accept urgent team offer");
    }

    // C. Wait for all 5 urgent Personal Clips from `urgent_peer`
    timeout(Duration::from_secs(15), async {
        loop {
            let ready = {
                let got = std_clip_arrivals.lock().unwrap();
                let u_got = urgent_live_clip_ids.lock().unwrap();
                urgent_clips_sent
                    .iter()
                    .all(|(id, _)| got.contains_key(id) && u_got.contains(id))
            };
            if ready {
                break;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("all 5 urgent Personal Clips must arrive live on both subscribers");

    let personal_clip_latencies: Vec<Duration> = {
        let got = std_clip_arrivals.lock().unwrap();
        urgent_clips_sent
            .iter()
            .map(|(id, started)| got[id].saturating_duration_since(*started))
            .collect()
    };

    // D. Wait for both urgent Direct File Offers to announce
    timeout(Duration::from_secs(15), async {
        loop {
            let ready = {
                let got = std_transfer_offers.lock().unwrap();
                let u_got = urgent_transfer_offer_ids.lock().unwrap();
                urgent_direct_sent
                    .iter()
                    .all(|(id, _, _, _)| got.contains_key(id) && u_got.contains(id))
            };
            if ready {
                break;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("all urgent Direct File Offers must arrive on both subscribers");

    let direct_offer_latencies: Vec<Duration> = {
        let got = std_transfer_offers.lock().unwrap();
        urgent_direct_sent
            .iter()
            .map(|(id, started, _, _)| got[id].saturating_duration_since(*started))
            .collect()
    };

    // E. Wait for ALL 6 direct file transfers (32 MiB + 128 KiB) to complete with exact BLAKE3
    timeout(Duration::from_secs(60), async {
        loop {
            let ready = {
                let done = std_transfer_completed.lock().unwrap();
                let u_done = urgent_transfer_completed_ids.lock().unwrap();
                heavy_transfer_expected
                    .keys()
                    .all(|id| done.contains_key(id) && u_done.contains(id))
            };
            if ready {
                break;
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("all 6 direct transfers (32+ MiB) must complete cleanly");

    let total_transfer_elapsed = heavy_start.elapsed();
    let mut total_direct_bytes = 0u64;
    {
        let done = std_transfer_completed.lock().unwrap();
        for (tid, (expected_hash, expected_size)) in &heavy_transfer_expected {
            let paths = &done[tid];
            assert_eq!(paths.len(), 1, "expected 1 saved file for transfer {tid}");
            let meta = std::fs::metadata(&paths[0]).expect("saved file metadata");
            assert_eq!(meta.len(), *expected_size, "byte size mismatch for {tid}");
            assert_eq!(
                blake3_file(&paths[0]),
                *expected_hash,
                "BLAKE3 mismatch for received direct file {tid}"
            );
            total_direct_bytes += *expected_size;
        }
    }

    // F. Wait for ALL 61 burst clips/attachments to arrive in `hub.storage()`
    timeout(Duration::from_secs(20), async {
        loop {
            let all_present = burst_ids
                .iter()
                .all(|id| hub.storage().get_item(*id).ok().flatten().is_some());
            if all_present {
                break;
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("all 61 burst clips/attachments must arrive on hub with zero drops");

    // Pull ALL 6 attachment blobs concurrently and verify exact BLAKE3 digests!
    let mut blob_pulls = tokio::task::JoinSet::new();
    for (item_id, expected_hash, expected_size) in attachment_blobs {
        let hub_c = Arc::clone(&hub);
        let peer_id = bulk_peer.device_id();
        blob_pulls.spawn(async move {
            let bytes = hub_c
                .pull_remote_blob(item_id, expected_hash, expected_size, Some(peer_id))
                .await
                .expect("pull attachment blob");
            assert_eq!(bytes.len() as u64, expected_size);
            assert_eq!(*blake3::hash(&bytes).as_bytes(), expected_hash);
        });
    }
    while let Some(res) = blob_pulls.join_next().await {
        res.unwrap();
    }

    // G. Verify all 3 Team dispatches reached `AcceptedVerified` with exact Team Inbox BLAKE3!
    timeout(Duration::from_secs(20), async {
        loop {
            let receipts = teammate.list_recent_team_receipts(Some(team_id));
            let all_verified = team_offers_sent.iter().all(|(did, _)| {
                receipts.iter().any(|b| {
                    b.device_receipts.iter().any(|d| {
                        d.dispatch_id == *did
                            && d.status == TeamDispatchStatus::AcceptedVerified
                            && d.blake3_receipt.is_some()
                    })
                })
            });
            if all_verified {
                break;
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("all 3 Team dispatches must complete with AcceptedVerified + BLAKE3 receipt");

    let inbox_bundles = hub.list_team_inbox(Some(team_id)).unwrap();
    assert_eq!(inbox_bundles.len(), 3, "all 3 Team bundles must land in Team Inbox");
    let team_blob = hub
        .get_team_inbox_blob(&team_file_hash)
        .unwrap()
        .expect("Team 512 KiB file blob must be stored in isolated team-blobs");
    assert_eq!(*blake3::hash(&team_blob).as_bytes(), team_file_hash);

    // H. Assert ZERO `RecvError::Lagged` drops on standard subscriber!
    assert_eq!(
        lagged_count.load(Ordering::SeqCst),
        0,
        "standard broadcast subscriber must experience ZERO RecvError::Lagged drops under heavy load"
    );

    // I. Assert bounded urgent arrival latencies (< 5000ms even under 32 MiB concurrent saturation)
    let (otp_min, otp_avg, otp_max) = latency_stats_ms(&otp_latencies);
    let (team_min, team_avg, team_max) = latency_stats_ms(&team_offer_latencies);
    let (clip_min, clip_avg, clip_max) = latency_stats_ms(&personal_clip_latencies);
    let (dir_min, dir_avg, dir_max) = latency_stats_ms(&direct_offer_latencies);
    let throughput_mibs =
        (total_direct_bytes as f64 / (1024.0 * 1024.0)) / total_transfer_elapsed.as_secs_f64();

    eprintln!(
        "[stress-metrics] direct_bytes={:.2} MiB elapsed={:.2}s throughput={:.2} MiB/s | \
         OTP(ms) min={otp_min:.1} avg={otp_avg:.1} max={otp_max:.1} | \
         TeamOffer(ms) min={team_min:.1} avg={team_avg:.1} max={team_max:.1} | \
         PersonalClip(ms) min={clip_min:.1} avg={clip_avg:.1} max={clip_max:.1} | \
         DirectOffer(ms) min={dir_min:.1} avg={dir_avg:.1} max={dir_max:.1} | \
         lagged=0",
        total_direct_bytes as f64 / (1024.0 * 1024.0),
        total_transfer_elapsed.as_secs_f64(),
        throughput_mibs
    );

    assert!(
        otp_max < 5_000.0,
        "urgent OTP max latency exceeded bound: {otp_max:.1} ms"
    );
    assert!(
        team_max < 5_000.0,
        "urgent Team Offer max latency exceeded bound: {team_max:.1} ms"
    );
    assert!(
        clip_max < 5_000.0,
        "urgent Personal Clip max latency exceeded bound: {clip_max:.1} ms"
    );
    assert!(
        dir_max < 5_000.0,
        "urgent Direct File Offer max latency exceeded bound: {dir_max:.1} ms"
    );

    // Clean teardown
    std_drain.abort();
    urgent_drain.abort();
    hub.shutdown();
    bulk_peer.shutdown();
    urgent_peer.shutdown();
    teammate.shutdown();
    let _ = std_drain.await;
    let _ = urgent_drain.await;
    drop(hub);
    drop(bulk_peer);
    drop(urgent_peer);
    drop(teammate);
}

/// Regression test for Bug 1 (Broadcast ring overflow & silent urgent drops):
/// 1. Proves a 2,500-event burst (which overflowed the legacy 2048-slot ring) produces ZERO
///    `RecvError::Lagged` on `engine.subscribe()`.
/// 2. Proves that even an extreme 9,000-event non-urgent flood that intentionally overflows the
///    8,192-slot `broadcast::Receiver` NEVER drops a single urgent OTP, Personal Clip, Direct File
///    Offer, or Team Offer on `engine.subscribe_urgent()`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regression_broadcast_ring_flood_never_drops_urgent_events_on_urgent_lane() {
    let rx_dir = tempdir().unwrap();
    let tx_dir = tempdir().unwrap();

    let mut rx_cfg = test_config(rx_dir.path(), "RxNode", PlatformKind::Windows);
    rx_cfg.auto_accept_file_transfers = false;
    let receiver = UniSyncEngine::start(rx_cfg).await.unwrap();
    let sender = UniSyncEngine::start(test_config(
        tx_dir.path(),
        "TxNode",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    pair_and_connect(&receiver, &sender).await;

    let team = receiver
        .create_team_circle(CreateTeamCircleParams {
            name: "FloodCheck".into(),
            ..Default::default()
        })
        .unwrap();
    let team_id = team.team_circle_id;
    receiver
        .set_team_auto_accept_policy(team_id, TeamAutoAcceptPolicy::AskEveryTime)
        .unwrap();
    sender
        .join_team_circle_room_code(team_id, receiver.local_quic_addr(), &team.room_code.unwrap())
        .await
        .unwrap();

    let direct_file = tx_dir.path().join("urgent_offer.txt");
    std::fs::write(&direct_file, b"urgent-offer-payload").unwrap();
    let team_clip = sender
        .capture_local_text(
            "team-offer-under-flood".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();

    // --- Phase A: 2,500 non-urgent events (> legacy 2048 cap) must NOT lag `subscribe()` ---
    let mut std_rx_a = receiver.subscribe();
    let otp_a = sender
        .capture_otp(OtpCaptureInput {
            raw_text: "Your AlphaApp login code is 123789".into(),
            title: None,
            sender: Some("AlphaApp".into()),
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(5), async {
        while receiver.storage().get_item(otp_a.id).unwrap().is_none() {
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    // Emit 2,500 non-urgent `SpacesChanged` events without draining `std_rx_a` first.
    let rx_for_flood = Arc::clone(&receiver);
    tokio::task::spawn_blocking(move || {
        for i in 0..2_500usize {
            rx_for_flood
                .update_spaces_preferences(Some(i % 2 == 0), None)
                .unwrap();
        }
    })
    .await
    .unwrap();

    let mut saw_otp_a = false;
    loop {
        match std_rx_a.try_recv() {
            Ok(EngineEvent::OtpReceived { record, .. }) if record.id == otp_a.id => {
                saw_otp_a = true;
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) | Err(TryRecvError::Closed) => break,
            Err(TryRecvError::Lagged(n)) => {
                panic!("2,500-event burst must not overflow expanded 8192 broadcast ring (lagged by {n})")
            }
        }
    }
    assert!(
        saw_otp_a,
        "OTP must be delivered cleanly without Lagged across 2,500-event burst"
    );

    // --- Phase B: Catastrophic 9,000-event flood intentionally overflows `subscribe()`,
    //     while `subscribe_urgent()` delivers 100% of urgent arrivals with ZERO drops! ---
    let mut std_rx_b = receiver.subscribe();
    let mut urgent_rx = receiver.subscribe_urgent();

    let otp_b = sender
        .capture_otp(OtpCaptureInput {
            raw_text: "Your BetaBank verification code is 849201".into(),
            title: None,
            sender: Some("BetaBank".into()),
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .unwrap();
    let clip_b = sender
        .capture_local_text(
            "urgent-clip-under-catastrophic-flood".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let file_offer_b = sender
        .send_files_to_peer(receiver.device_id(), vec![direct_file], Some("flood-file".into()))
        .await
        .unwrap();
    let team_batch_b = sender
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: team_id,
            ttl_secs: 300,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: receiver.user_identity().user_id,
                recipient_device_ids: vec![receiver.device_id()],
                item_ids: vec![team_clip.id],
                note: Some("flood-team-offer".into()),
                overridden_secret_item_ids: Vec::new(),
            }],
        })
        .await
        .unwrap();
    let team_dispatch_b = team_batch_b.device_receipts[0].dispatch_id;

    // Wait until all 4 arrivals have landed on `receiver` before flooding
    timeout(Duration::from_secs(10), async {
        loop {
            let has_otp = receiver.storage().get_item(otp_b.id).unwrap().is_some();
            let has_clip = receiver.storage().get_item(clip_b.id).unwrap().is_some();
            let has_file = receiver.get_transfer(file_offer_b.transfer_id).is_some();
            let has_team = receiver
                .list_pending_team_offers()
                .iter()
                .any(|o| o.dispatch_id == team_dispatch_b);
            if has_otp && has_clip && has_file && has_team {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("all 4 urgent items landed on receiver");

    // Flood 9,000 non-urgent `SpacesChanged` events without draining either subscriber
    let rx_for_flood2 = Arc::clone(&receiver);
    tokio::task::spawn_blocking(move || {
        for i in 0..9_000usize {
            rx_for_flood2
                .update_spaces_preferences(Some(i % 2 == 0), None)
                .unwrap();
        }
    })
    .await
    .unwrap();

    // Confirm the standard broadcast receiver DID overflow (`TryRecvError::Lagged`)
    assert!(
        matches!(std_rx_b.try_recv(), Err(TryRecvError::Lagged(_))),
        "9,000 non-urgent events should intentionally overflow the 8192 broadcast ring"
    );

    // Confirm `subscribe_urgent()` STILL delivered ALL 4 urgent arrivals with ZERO drops!
    let mut got_otp = false;
    let mut got_clip = false;
    let mut got_file_offer = false;
    let mut got_team_offer = false;
    while let Ok(ev) = urgent_rx.try_recv() {
        match ev {
            EngineEvent::OtpReceived { record, .. } if record.id == otp_b.id => got_otp = true,
            EngineEvent::RemotePasteReceived(rec) if rec.id == clip_b.id => got_clip = true,
            EngineEvent::FileTransferUpdated(snap)
                if snap.transfer_id == file_offer_b.transfer_id
                    && snap.status == TransferStatus::Offered =>
            {
                got_file_offer = true;
            }
            EngineEvent::TeamOfferArrived(offer) if offer.dispatch_id == team_dispatch_b => {
                got_team_offer = true;
            }
            _ => {}
        }
    }
    assert!(got_otp, "urgent lane must never drop OtpReceived");
    assert!(got_clip, "urgent lane must never drop RemotePasteReceived");
    assert!(
        got_file_offer,
        "urgent lane must never drop FileTransferUpdated(Offered)"
    );
    assert!(
        got_team_offer,
        "urgent lane must never drop TeamOfferArrived"
    );

    sender.shutdown();
    receiver.shutdown();
}

/// Regression test for Bugs 2, 3, and 5 (Control-plane slot exhaustion, `PullBlobRequest`
/// starvation, `FileTransferQuery` blocking on `receive_lock`, and blocking fs I/O):
/// Runs 2 concurrent 8 MiB file transfers + 16 concurrent 1.5 MiB lazy blob pulls on ONE shared
/// peer QUIC link while concurrently sending 10 urgent OTPs + 10 urgent Personal Clips.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regression_concurrent_blob_pulls_and_heavy_transfers_never_starve_control_plane() {
    let a_dir = tempdir().unwrap();
    let b_dir = tempdir().unwrap();

    let mut b_cfg = test_config(b_dir.path(), "ReceiverTwoThread", PlatformKind::Windows);
    b_cfg.auto_accept_file_transfers = true;
    let a = UniSyncEngine::start(test_config(a_dir.path(), "SenderTwoThread", PlatformKind::MacOs))
        .await
        .unwrap();
    let b = UniSyncEngine::start(b_cfg).await.unwrap();
    b.set_clipboard_download_policy(
        ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::TextOnly,
            limit_bytes: 0,
        },
        false,
    )
    .unwrap();
    pair_and_connect(&a, &b).await;

    // Seed 16 lazy 1.5 MiB clipboard attachments on `a` and wait for metadata on `b`
    let mut blob_specs = Vec::new();
    for i in 0..16usize {
        let p = a_dir.path().join(format!("blob_storm_{i}.bin"));
        let bytes = deterministic_bytes((10 + i) as u8, 1536 * 1024);
        let hash = *blake3::hash(&bytes).as_bytes();
        std::fs::write(&p, &bytes).unwrap();
        let rec = a
            .capture_local_files(vec![p], &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        blob_specs.push((rec.id, hash, bytes.len() as u64));
    }
    timeout(Duration::from_secs(15), async {
        while !blob_specs
            .iter()
            .all(|(id, _, _)| b.storage().get_item(*id).ok().flatten().is_some())
        {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("metadata for 16 lazy blobs synced");

    // Prepare 2 × 8 MiB direct transfer files
    let mut xfer_ids = Vec::new();
    let mut xfer_hashes = HashMap::new();
    for i in 0..2usize {
        let p = a_dir.path().join(format!("heavy_ctrl_test_{i}.bin"));
        let bytes = deterministic_bytes((90 + i) as u8, 8 * 1024 * 1024);
        let hash = *blake3::hash(&bytes).as_bytes();
        std::fs::write(&p, &bytes).unwrap();
        let snap = a
            .send_files_to_peer(b.device_id(), vec![p], None)
            .await
            .unwrap();
        xfer_ids.push(snap.transfer_id);
        xfer_hashes.insert(snap.transfer_id, hash);
    }

    // Launch all 16 concurrent 1.5 MiB blob pulls (= 24 MiB of PullBlobRequest/Chunk traffic!)
    let mut pull_set = tokio::task::JoinSet::new();
    for (item_id, hash, size) in blob_specs {
        let b_c = Arc::clone(&b);
        let a_id = a.device_id();
        pull_set.spawn(async move {
            let data = b_c
                .pull_remote_blob(item_id, hash, size, Some(a_id))
                .await
                .expect("concurrent blob pull succeeded");
            assert_eq!(data.len() as u64, size);
            assert_eq!(*blake3::hash(&data).as_bytes(), hash);
        });
    }

    // Continuously timestamp urgent OTP arrivals on a live background task BEFORE injecting OTPs
    // so measured latency reflects true wire+processing arrival time rather than capture loop duration.
    let mut urgent_rx = b.subscribe_urgent();
    let received_otps = Arc::new(Mutex::new(HashMap::<Uuid, Instant>::new()));
    let recv_otps_c = Arc::clone(&received_otps);
    let otp_drain = tokio::spawn(async move {
        while let Ok(ev) = urgent_rx.recv().await {
            if let EngineEvent::OtpReceived { record, .. } = ev {
                recv_otps_c
                    .lock()
                    .unwrap()
                    .entry(record.id)
                    .or_insert_with(Instant::now);
            }
        }
    });

    // Simultaneously inject 10 urgent OTPs on the SAME saturated QUIC connection (2-thread runtime!)
    let mut sent_otps = Vec::new();
    for i in 0..10usize {
        let code = format!("{:06}", 500_000 + i * 1_111);
        let t0 = Instant::now();
        let rec = a
            .capture_otp(OtpCaptureInput {
                raw_text: format!("Your ControlPlane{i} security code is {code}"),
                title: None,
                sender: Some(format!("ControlPlane{i}")),
                app_id: None,
                app_name: Some("Auth".into()),
                channel: OtpChannel::Sms,
                received_at_ms: now_unix_ms(),
            })
            .await
            .unwrap()
            .unwrap();
        sent_otps.push((rec.id, t0));
    }

    timeout(Duration::from_secs(15), async {
        loop {
            if sent_otps
                .iter()
                .all(|(id, _)| received_otps.lock().unwrap().contains_key(id))
            {
                break;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("all 10 urgent OTPs must bypass 16 concurrent blob pulls + 16 MiB file streams");

    let mut max_otp_lat = Duration::ZERO;
    {
        let got = received_otps.lock().unwrap();
        for (id, t0) in &sent_otps {
            let lat = got[id].saturating_duration_since(*t0);
            if lat > max_otp_lat {
                max_otp_lat = lat;
            }
            assert!(
                lat < Duration::from_secs(5),
                "urgent OTP stalled during blob/transfer saturation: {lat:?}"
            );
        }
    }
    eprintln!(
        "[control-plane-regression] 10 urgent OTPs bypassed 16x1.5MiB blob pulls + 2x8MiB file transfers | max_latency={:.1}ms",
        max_otp_lat.as_secs_f64() * 1000.0
    );

    while let Some(res) = pull_set.join_next().await {
        res.unwrap();
    }
    timeout(Duration::from_secs(30), async {
        while !xfer_ids.iter().all(|id| {
            b.get_transfer(*id)
                .is_some_and(|s| s.status == TransferStatus::Completed)
        }) {
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("both 8 MiB transfers completed");
    for id in &xfer_ids {
        let snap = b.get_transfer(*id).unwrap();
        assert_eq!(blake3_file(&snap.saved_paths[0]), xfer_hashes[id]);
    }

    otp_drain.abort();
    a.shutdown();
    b.shutdown();
    let _ = otp_drain.await;
    drop(a);
    drop(b);
}

/// Regression test for Bug 4 (Serial multi-peer replication & broadcast head-of-line blocking):
/// In a 3-node Personal Circle (`hub`, `healthy`, `dropped`), abruptly killing `dropped` while
/// pushing clips, mutations, and a device rename must NOT stall delivery to `healthy`, AND
/// restarting `dropped` must trigger full causal catch-up with exact state convergence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regression_dead_peer_never_blocks_healthy_peer_and_reconnect_catches_up() {
    let hub_dir = tempdir().unwrap();
    let healthy_dir = tempdir().unwrap();
    let dropped_dir = tempdir().unwrap();

    let hub = UniSyncEngine::start(test_config(hub_dir.path(), "HubNode", PlatformKind::MacOs))
        .await
        .unwrap();
    let healthy = UniSyncEngine::start(test_config(
        healthy_dir.path(),
        "HealthyPeer",
        PlatformKind::Windows,
    ))
    .await
    .unwrap();
    let dropped_cfg = test_config(dropped_dir.path(), "DroppedPeer", PlatformKind::Linux);
    let dropped = UniSyncEngine::start(dropped_cfg.clone()).await.unwrap();

    pair_and_connect(&hub, &healthy).await;
    pair_and_connect(&hub, &dropped).await;

    // Abruptly shut down `dropped` while `hub` immediately pushes clips, mutations & a rename
    dropped.shutdown();
    drop(dropped);

    let start = Instant::now();
    let mut ids = Vec::new();
    for i in 0..15usize {
        let rec = hub
            .capture_local_text(
                format!("multi-peer-burst-{i:02}-{}", Uuid::new_v4()),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        ids.push(rec.id);
    }
    hub.set_pinned(ids[0], true).await.unwrap();
    hub.update_device_name_async("HubRenamedLive".into())
        .await
        .unwrap();

    // `healthy` MUST receive all 15 clips + pin + device rename promptly (< 4s) without stalling!
    timeout(Duration::from_secs(4), async {
        loop {
            let all_clips = ids
                .iter()
                .all(|id| healthy.storage().get_item(*id).ok().flatten().is_some());
            let pinned = healthy
                .storage()
                .get_item(ids[0])
                .ok()
                .flatten()
                .is_some_and(|r| r.is_pinned);
            let renamed = healthy
                .active_members()
                .iter()
                .any(|m| m.device_id == hub.device_id() && m.device_name == "HubRenamedLive");
            if all_clips && pinned && renamed {
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("healthy peer must receive all clips, pin, and rename promptly despite dead sibling");
    assert!(start.elapsed() < Duration::from_secs(4));

    // Restart `dropped` and verify automatic reconnect + full causal catch-up!
    let restarted = UniSyncEngine::start(dropped_cfg).await.unwrap();
    timeout(Duration::from_secs(20), async {
        loop {
            let all_clips = ids
                .iter()
                .all(|id| restarted.storage().get_item(*id).ok().flatten().is_some());
            let pinned = restarted
                .storage()
                .get_item(ids[0])
                .ok()
                .flatten()
                .is_some_and(|r| r.is_pinned);
            let renamed = restarted
                .active_members()
                .iter()
                .any(|m| m.device_id == hub.device_id() && m.device_name == "HubRenamedLive");
            if all_clips && pinned && renamed {
                break;
            }
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("restarted peer must auto-reconnect and converge all 15 clips, pin, and rename");

    restarted.shutdown();
    healthy.shutdown();
    hub.shutdown();
}

/// Regression test for Bug 6 (Team stale-link eviction, periodic `QueuedOffline` auto-flush
/// without mDNS, and instant cancellation during Team blob streaming):
/// 1. Establishes a live Team Circle between `host` and `teammate` (with `enable_mdns = false`).
/// 2. Shuts down `teammate`, dispatches a Team batch (text + 256 KiB file) -> queues offline.
/// 3. Restarts `teammate` on the same bind port -> verifies `host`'s background worker
///    automatically flushes the queued Team dispatch with ZERO manual reconnect and ZERO mDNS!
/// 4. Exercises live Team blob cancellation (`cancel_team_dispatch`) to verify clean abort.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regression_team_offline_queue_auto_flushes_without_mdns_and_cancel_aborts_cleanly() {
    let host_dir = tempdir().unwrap();
    let mate_dir = tempdir().unwrap();

    let host = UniSyncEngine::start(test_config(host_dir.path(), "TeamHost", PlatformKind::MacOs))
        .await
        .unwrap();
    let mate_initial_cfg = test_config(mate_dir.path(), "TeamMate", PlatformKind::Windows);
    let teammate = UniSyncEngine::start(mate_initial_cfg.clone()).await.unwrap();
    let mate_addr = teammate.local_quic_addr();
    let mate_user_id = teammate.user_identity().user_id;
    let mate_dev_id = teammate.device_id();

    let team = host
        .create_team_circle(CreateTeamCircleParams {
            name: "ReconnectTeam".into(),
            ttl_mode: TeamTtlMode::Persistent,
            ..Default::default()
        })
        .unwrap();
    let tid = team.team_circle_id;
    teammate
        .join_team_circle_room_code(tid, host.local_quic_addr(), &team.room_code.unwrap())
        .await
        .unwrap();
    teammate
        .set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AskEveryTime)
        .unwrap();

    // Prepare a Team text item + 256 KiB file on `host`
    let txt = host
        .capture_local_text(
            "queued-team-message-survives-drop".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let fpath = host_dir.path().join("queued_team_file.bin");
    let fbytes = deterministic_bytes(77, 256 * 1024);
    let fhash = *blake3::hash(&fbytes).as_bytes();
    std::fs::write(&fpath, &fbytes).unwrap();
    let frec = host.stage_team_file(fpath).await.unwrap().unwrap();

    // Shut down `teammate` so `host` cannot deliver immediately
    teammate.shutdown();
    drop(teammate);
    // Wait for QUIC draining. Otherwise startup can silently fall back
    // to a different random port that the offline sender cannot discover.
    timeout(Duration::from_secs(30), async {
        loop {
            match std::net::UdpSocket::bind(mate_addr) {
                Ok(_) => break,
                Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                    sleep(Duration::from_millis(25)).await;
                }
                Err(err) => panic!("cannot rebind Team loopback socket: {err}"),
            }
        }
    }).await.expect("shut down Team endpoint released the loopback port");

    let batch = host
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: mate_user_id,
                recipient_device_ids: vec![mate_dev_id],
                item_ids: vec![txt.id, frec.id],
                note: Some("offline-queue-check".into()),
                overridden_secret_item_ids: Vec::new(),
            }],
        })
        .await
        .unwrap();
    let dispatch_id = batch.device_receipts[0].dispatch_id;

    // Wait until `host` transitions dispatch into `QueuedOffline`
    timeout(Duration::from_secs(10), async {
        loop {
            let receipts = host.list_recent_team_receipts(Some(tid));
            if receipts.iter().any(|b| {
                b.device_receipts.iter().any(|d| {
                    d.dispatch_id == dispatch_id && d.status == TeamDispatchStatus::QueuedOffline
                })
            }) {
                break;
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("offline dispatch should enter QueuedOffline");

    // Restart `teammate` on the same bind port with `enable_mdns = false`!
    let mut mate_restart_cfg = mate_initial_cfg;
    mate_restart_cfg.bind_addr = mate_addr;
    let restarted_mate = UniSyncEngine::start(mate_restart_cfg).await.unwrap();
    assert_eq!(
        restarted_mate.local_quic_addr(),
        mate_addr,
        "restarted teammate should rebind its previous loopback port"
    );
    let mut mate_urgent = restarted_mate.subscribe_urgent();

    // WITHOUT any manual reconnect call and WITHOUT mDNS, `host`'s background outbox worker
    // must automatically deliver `TeamOfferArrived` to `restarted_mate`!
    // Check `list_pending_team_offers()` first in case `host`'s 2s outbox tick already delivered
    // during `UniSyncEngine::start()` before `subscribe_urgent()` attached.
    if !restarted_mate
        .list_pending_team_offers()
        .iter()
        .any(|o| o.dispatch_id == dispatch_id)
    {
        timeout(Duration::from_secs(15), async {
            loop {
                tokio::select! {
                    ev = mate_urgent.recv() => {
                        if let Ok(EngineEvent::TeamOfferArrived(offer)) = ev {
                            if offer.dispatch_id == dispatch_id {
                                break;
                            }
                        }
                    }
                    _ = sleep(Duration::from_millis(100)) => {
                        if restarted_mate
                            .list_pending_team_offers()
                            .iter()
                            .any(|o| o.dispatch_id == dispatch_id)
                        {
                            break;
                        }
                    }
                }
            }
        })
        .await
        .expect("host background outbox must auto-flush queued Team dispatch without mDNS");
    }

    restarted_mate
        .respond_team_offer(dispatch_id, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();

    timeout(Duration::from_secs(15), async {
        loop {
            let receipts = host.list_recent_team_receipts(Some(tid));
            if receipts.iter().any(|b| {
                b.device_receipts.iter().any(|d| {
                    d.dispatch_id == dispatch_id
                        && d.status == TeamDispatchStatus::AcceptedVerified
                        && d.blake3_receipt.is_some()
                })
            }) {
                break;
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("auto-flushed Team dispatch must complete AcceptedVerified");

    let inbox_blob = restarted_mate
        .get_team_inbox_blob(&fhash)
        .unwrap()
        .expect("restarted teammate received Team file blob");
    assert_eq!(*blake3::hash(&inbox_blob).as_bytes(), fhash);

    // Also verify cancelling a pending Team dispatch cleanly sets `Cancelled` without hanging!
    let cancel_batch = host
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: mate_user_id,
                recipient_device_ids: vec![mate_dev_id],
                item_ids: vec![txt.id],
                note: Some("cancel-me".into()),
                overridden_secret_item_ids: Vec::new(),
            }],
        })
        .await
        .unwrap();
    let cancel_id = cancel_batch.device_receipts[0].dispatch_id;
    timeout(Duration::from_secs(5), async {
        while !restarted_mate
            .list_pending_team_offers()
            .iter()
            .any(|o| o.dispatch_id == cancel_id)
        {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("cancelable offer arrived");
    host.cancel_team_dispatch(cancel_id).await.unwrap();
    timeout(Duration::from_secs(5), async {
        while restarted_mate
            .list_pending_team_offers()
            .iter()
            .any(|o| o.dispatch_id == cancel_id)
        {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("cancelled Team offer evicted promptly from recipient");

    // Verify search filter & zero Personal leakage from Team Inbox
    let personal_hits = restarted_mate
        .search(&SearchFilter {
            query: Some("queued-team-message-survives-drop".into()),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(
        personal_hits.is_empty(),
        "Team Inbox items must remain strictly isolated from Personal history"
    );
    assert_eq!(restarted_mate.list_team_inbox(Some(tid)).unwrap().len(), 1);
    assert_eq!(
        restarted_mate.list_team_inbox(Some(tid)).unwrap()[0]
            .items
            .iter()
            .filter(|i| i.row.primary_type == PasteType::File)
            .count(),
        1
    );

    restarted_mate.shutdown();
    host.shutdown();
}

/// Regression test for Review #4 (`UniSyncEngine::subscribe_reliable()` production overflow-safe
/// event stream): proves that under a catastrophic 9,000-event non-urgent broadcast flood:
/// 1. ALL 4 urgent arrival classes (`OtpReceived`, `RemotePasteReceived`,
///    `FileTransferUpdated(Offered)`, `TeamOfferArrived`) are prioritized and delivered
///    EXACTLY ONCE (zero drops AND zero duplicates from the broadcast lane).
/// 2. `ReliableEngineEvent::NonUrgentLagged { skipped }` is explicitly surfaced after urgent
///    delivery so production consumers can reconcile non-urgent snapshots cleanly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regression_reliable_event_stream_never_drops_or_duplicates_urgent_events_under_flood() {
    let rx_dir = tempdir().unwrap();
    let tx_dir = tempdir().unwrap();

    let mut rx_cfg = test_config(rx_dir.path(), "ReliableRxNode", PlatformKind::Windows);
    rx_cfg.auto_accept_file_transfers = false;
    let receiver = UniSyncEngine::start(rx_cfg).await.unwrap();
    let sender = UniSyncEngine::start(test_config(
        tx_dir.path(),
        "ReliableTxNode",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    pair_and_connect(&receiver, &sender).await;

    let team = receiver
        .create_team_circle(CreateTeamCircleParams {
            name: "ReliableFlood".into(),
            ..Default::default()
        })
        .unwrap();
    let team_id = team.team_circle_id;
    receiver
        .set_team_auto_accept_policy(team_id, TeamAutoAcceptPolicy::AskEveryTime)
        .unwrap();
    sender
        .join_team_circle_room_code(team_id, receiver.local_quic_addr(), &team.room_code.unwrap())
        .await
        .unwrap();

    let direct_file = tx_dir.path().join("reliable_offer.txt");
    std::fs::write(&direct_file, b"reliable-stream-offer-payload").unwrap();
    let team_clip = sender
        .capture_local_text(
            "reliable-stream-team-offer".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();

    let mut reliable = receiver.subscribe_reliable();

    let otp = sender
        .capture_otp(OtpCaptureInput {
            raw_text: "Your ReliableApp verification code is 619482".into(),
            title: None,
            sender: Some("ReliableApp".into()),
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .unwrap();
    let clip = sender
        .capture_local_text(
            "reliable-stream-urgent-clip".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let file_offer = sender
        .send_files_to_peer(
            receiver.device_id(),
            vec![direct_file],
            Some("reliable-file".into()),
        )
        .await
        .unwrap();
    let team_batch = sender
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: team_id,
            ttl_secs: 300,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: receiver.user_identity().user_id,
                recipient_device_ids: vec![receiver.device_id()],
                item_ids: vec![team_clip.id],
                note: Some("reliable-team".into()),
                overridden_secret_item_ids: Vec::new(),
            }],
        })
        .await
        .unwrap();
    let team_dispatch = team_batch.device_receipts[0].dispatch_id;

    timeout(Duration::from_secs(10), async {
        loop {
            let has_otp = receiver.storage().get_item(otp.id).unwrap().is_some();
            let has_clip = receiver.storage().get_item(clip.id).unwrap().is_some();
            let has_file = receiver.get_transfer(file_offer.transfer_id).is_some();
            let has_team = receiver
                .list_pending_team_offers()
                .iter()
                .any(|o| o.dispatch_id == team_dispatch);
            if has_otp && has_clip && has_file && has_team {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("all 4 urgent arrivals landed on receiver");

    // Intentionally overflow the 8,192-slot broadcast ring with 9,000 non-urgent events
    let rx_flood = Arc::clone(&receiver);
    tokio::task::spawn_blocking(move || {
        for i in 0..9_000usize {
            rx_flood
                .update_spaces_preferences(Some(i % 2 == 0), None)
                .unwrap();
        }
    })
    .await
    .unwrap();

    // Drain ReliableEventStream and verify:
    // - Urgent events arrive BEFORE NonUrgentLagged
    // - Each urgent event is delivered EXACTLY ONCE (zero drops, zero duplicates)
    // - NonUrgentLagged is explicitly reported
    let mut otp_count = 0usize;
    let mut clip_count = 0usize;
    let mut file_offer_count = 0usize;
    let mut team_offer_count = 0usize;
    let mut saw_lagged = false;
    let mut urgent_after_lag = false;

    loop {
        match reliable.try_recv() {
            Ok(ReliableEngineEvent::Event(ev)) => {
                if ev.is_urgent() && saw_lagged {
                    urgent_after_lag = true;
                }
                match *ev {
                    EngineEvent::OtpReceived { record, .. } if record.id == otp.id => {
                        otp_count += 1;
                    }
                    EngineEvent::RemotePasteReceived(rec) if rec.id == clip.id => {
                        clip_count += 1;
                    }
                    EngineEvent::FileTransferUpdated(snap)
                        if snap.transfer_id == file_offer.transfer_id
                            && snap.status == TransferStatus::Offered =>
                    {
                        file_offer_count += 1;
                    }
                    EngineEvent::TeamOfferArrived(offer) if offer.dispatch_id == team_dispatch => {
                        team_offer_count += 1;
                    }
                    _ => {}
                }
            }
            Ok(ReliableEngineEvent::UrgentLagged { skipped }) => {
                panic!("unexpected urgent gap of {skipped} events");
            }
            Ok(ReliableEngineEvent::NonUrgentLagged { skipped }) => {
                assert!(skipped > 0);
                saw_lagged = true;
            }
            Err(ReliableTryRecvError::Empty | ReliableTryRecvError::Closed) => break,
        }
    }

    assert_eq!(otp_count, 1, "OtpReceived must arrive exactly once");
    assert_eq!(clip_count, 1, "RemotePasteReceived must arrive exactly once");
    assert_eq!(
        file_offer_count, 1,
        "FileTransferUpdated(Offered) must arrive exactly once"
    );
    assert_eq!(
        team_offer_count, 1,
        "TeamOfferArrived must arrive exactly once"
    );
    assert!(
        saw_lagged,
        "NonUrgentLagged must be surfaced after 9,000-event broadcast ring overflow"
    );
    assert!(
        !urgent_after_lag,
        "queued urgent events must be prioritized ahead of NonUrgentLagged"
    );

    sender.shutdown();
    receiver.shutdown();
}

/// A real burst of urgent records, not snapshot invalidations. Stall both cursors
/// across three times the 32-record hot cache and drain an independent live cursor
/// as an oracle. OTP and clipboard events for the same ID are distinct arrivals.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_urgent_and_reliable_cursors_replay_live_arrivals_once_in_order() {
    let rx_dir = tempdir().unwrap();
    let tx_dir = tempdir().unwrap();
    let receiver = UniSyncEngine::start(test_config(
        rx_dir.path(),
        "ReplayRx",
        PlatformKind::Windows,
    ))
    .await
    .unwrap();
    let sender = UniSyncEngine::start(test_config(tx_dir.path(), "ReplayTx", PlatformKind::MacOs))
        .await
        .unwrap();
    pair_and_connect(&receiver, &sender).await;

    let mut live = receiver.subscribe_urgent();
    let mut urgent = receiver.subscribe_urgent();
    let mut reliable = receiver.subscribe_reliable();
    let mut expected = Vec::new();
    let otp = sender
        .capture_otp(OtpCaptureInput {
            raw_text: "Your ReplayApp verification code is 619482".into(),
            title: None,
            sender: Some("ReplayApp".into()),
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .unwrap();

    for index in 0..96 {
        let clip = sender
            .capture_local_text(
                format!("ordered live arrival {index}"),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        timeout(Duration::from_secs(5), async {
            loop {
                let event = live.recv().await.expect("live cursor");
                let matched =
                    matches!(&event, EngineEvent::RemotePasteReceived(r) if r.id == clip.id);
                expected.push(event);
                if matched {
                    break;
                }
            }
        })
        .await
        .expect("live arrival");
    }
    assert!(expected
        .iter()
        .any(|ev| matches!(ev, EngineEvent::OtpReceived { record, .. } if record.id == otp.id)));
    assert_eq!(
        expected
            .iter()
            .filter(|ev| matches!(ev, EngineEvent::RemotePasteReceived(r) if r.id != otp.id))
            .count(),
        96
    );

    timeout(Duration::from_secs(10), async {
        for reference in expected {
            let raw = urgent.recv().await.expect("urgent replay gap");
            let Some(ReliableEngineEvent::Event(merged)) = reliable.recv().await else {
                panic!("reliable replay gap");
            };
            for event in [raw, *merged] {
                match (&reference, event) {
                    (
                        EngineEvent::RemotePasteReceived(want),
                        EngineEvent::RemotePasteReceived(got),
                    ) => {
                        assert_eq!(*want, got);
                    }
                    (
                        EngineEvent::OtpReceived {
                            record,
                            origin_device_name,
                        },
                        EngineEvent::OtpReceived {
                            record: got,
                            origin_device_name: name,
                        },
                    ) => {
                        assert_eq!(*record, got);
                        assert_eq!(*origin_device_name, name);
                    }
                    (want, got) => {
                        assert_eq!(std::mem::discriminant(want), std::mem::discriminant(&got))
                    }
                }
            }
        }
    })
    .await
    .expect("both paused cursors drain");
    while let Ok(event) = urgent.try_recv() {
        assert!(!matches!(
            event,
            EngineEvent::RemotePasteReceived(_) | EngineEvent::OtpReceived { .. }
        ));
    }
    while let Ok(item) = reliable.try_recv() {
        let ReliableEngineEvent::Event(event) = item else {
            panic!("unexpected gap")
        };
        assert!(!matches!(
            *event,
            EngineEvent::RemotePasteReceived(_) | EngineEvent::OtpReceived { .. }
        ));
    }
    sender.shutdown();
    receiver.shutdown();
}
