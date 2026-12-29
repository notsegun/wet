use std::fs;
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;
use wet_core::{Engine, EngineEvent, StartOptions};

async fn start_peer(name: &str, platform: &str, base_port: u16, disc_port: u16) -> (TempDir, TempDir, std::sync::Arc<Engine>) {
    let data = TempDir::new().unwrap();
    let dest = TempDir::new().unwrap();
    let engine = Engine::start(StartOptions {
        data_dir: data.path().to_path_buf(),
        device_name: Some(name.into()),
        platform: platform.into(),
        port: base_port,
        discovery_port: Some(disc_port),
        default_destination_dir: Some(dest.path().to_path_buf()),
    })
    .await
    .unwrap();
    (data, dest, engine)
}

async fn wait_transfer_done(engine: &Engine, id: &str) -> wet_core::TransferView {
    for _ in 0..300 {
        let snap = engine.snapshot();
        if let Some(t) = snap.transfers.into_iter().find(|t| t.id == id) {
            if matches!(t.status.as_str(), "done" | "error" | "cancelled") {
                return t;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("transfer {id} timed out");
}

#[tokio::test]
async fn mutual_trust_and_bidirectional_transfers() {
    let disc_port = 49111;
    let (_da, dest_a, eng_a) = start_peer("fedora-pc", "linux", 49120, disc_port).await;
    let (_db, dest_b, eng_b) = start_peer("pixel-phone", "android", 49130, disc_port).await;

    let snap_b = eng_b.snapshot();
    // Probe over localhost directly so tests work even in isolated loopback environments
    let dev_b = eng_a.probe_address("127.0.0.1", snap_b.port).await.unwrap();
    assert_eq!(dev_b.name, "pixel-phone");
    assert!(!dev_b.trusted);

    // 1. One-time mutual trust handshake
    let mut ev_b = eng_b.subscribe();
    let prompt = eng_a.request_trust(&dev_b.id).await.unwrap();
    assert_eq!(prompt.code.len(), 7); // "XXX XXX"

    let incoming_req_id = loop {
        match tokio::time::timeout(Duration::from_secs(3), ev_b.recv()).await {
            Ok(Ok(EngineEvent::TrustRequested { prompt: p })) => {
                assert_eq!(p.code, prompt.code);
                break p.request_id;
            }
            Ok(Ok(_)) => continue,
            other => panic!("expected TrustRequested, got {other:?}"),
        }
    };

    // Approve once on B -> mutual trust established in BOTH directions!
    eng_b.respond_trust(&incoming_req_id, true).unwrap();

    // Wait for A to finalize mutual trust
    for _ in 0..40 {
        if eng_a.snapshot().devices.iter().any(|d| d.id == dev_b.id && d.trusted) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let snap_a = eng_a.snapshot();
    assert!(snap_a.devices.iter().any(|d| d.id == dev_b.id && d.trusted));
    // First trusted device automatically becomes preferred!
    assert_eq!(snap_a.preferred_device_id.as_deref(), Some(dev_b.id.as_str()));

    // 2. Send nested directory + small files + zero-byte file + 14 MiB large file from A -> B
    let src_dir = TempDir::new().unwrap();
    let folder = src_dir.path().join("trip-photos");
    fs::create_dir_all(folder.join("day1/raw")).unwrap();
    fs::create_dir_all(folder.join("empty-folder")).unwrap();

    fs::write(folder.join("notes.txt"), b"hello wet transfer").unwrap();
    fs::write(folder.join("empty.txt"), b"").unwrap();
    for i in 0..10 {
        let content = format!("photo payload #{i} ").repeat(1024);
        fs::write(folder.join(format!("day1/img_{i:02}.jpg")), content).unwrap();
    }
    // 14 MiB deterministic binary file (exercises 4 MiB parallel chunking)
    let large_len = 14 * 1024 * 1024 + 1337;
    let large_data: Vec<u8> = (0..large_len).map(|i| ((i * 31 + 17) & 0xFF) as u8).collect();
    fs::write(folder.join("day1/raw/clip.mp4"), &large_data).unwrap();

    let tx_id = eng_a
        .send_paths(&dev_b.id, vec![folder.to_string_lossy().into_owned()])
        .unwrap();
    let view = wait_transfer_done(&eng_a, &tx_id).await;
    assert_eq!(view.status, "done", "error: {}", view.error);
    assert_eq!(view.files_done, 13);
    assert_eq!(view.skipped_files, 0);
    assert!(view.duration_ms > 0);
    assert!(view.avg_speed_bps > 0);
    assert!(view.max_speed_bps >= view.avg_speed_bps);
    assert!(view.min_speed_bps > 0 && view.min_speed_bps <= view.max_speed_bps);

    // Verify receiver B saved exact structure and exact contents
    assert_eq!(
        fs::read(dest_b.path().join("trip-photos/notes.txt")).unwrap(),
        b"hello wet transfer"
    );
    assert_eq!(
        fs::read(dest_b.path().join("trip-photos/empty.txt")).unwrap(),
        b""
    );
    assert!(dest_b.path().join("trip-photos/empty-folder").is_dir());
    assert_eq!(
        fs::read(dest_b.path().join("trip-photos/day1/raw/clip.mp4")).unwrap(),
        large_data
    );
    // Receiver should also have a completed receive job visible!
    let recv_job = eng_b
        .snapshot()
        .transfers
        .into_iter()
        .find(|t| t.id == tx_id)
        .expect("receiver transfer job present");
    assert_eq!(recv_job.direction, "receive");
    assert_eq!(recv_job.status, "done");

    // 3. Duplicate handling: resend identical notes.txt -> skipped; send modified notes.txt -> renamed!
    let single_file = src_dir.path().join("readme.md");
    fs::write(&single_file, b"v1 content").unwrap();
    let t1 = eng_a
        .send_paths(&dev_b.id, vec![single_file.to_string_lossy().into_owned()])
        .unwrap();
    assert_eq!(wait_transfer_done(&eng_a, &t1).await.status, "done");

    // Identical resend -> skipped!
    let t2 = eng_a
        .send_paths(&dev_b.id, vec![single_file.to_string_lossy().into_owned()])
        .unwrap();
    let v2 = wait_transfer_done(&eng_a, &t2).await;
    assert_eq!(v2.status, "done");
    assert_eq!(v2.skipped_files, 1);

    // Modified content with same name -> disambiguated as "readme (1).md", original untouched!
    fs::write(&single_file, b"v2 updated content").unwrap();
    let t3 = eng_a
        .send_paths(&dev_b.id, vec![single_file.to_string_lossy().into_owned()])
        .unwrap();
    let v3 = wait_transfer_done(&eng_a, &t3).await;
    assert_eq!(v3.status, "done");
    assert_eq!(v3.skipped_files, 0);
    assert_eq!(fs::read(dest_b.path().join("readme.md")).unwrap(), b"v1 content");
    assert_eq!(
        fs::read(dest_b.path().join("readme (1).md")).unwrap(),
        b"v2 updated content"
    );

    // 4. Reverse direction B -> A WITHOUT any new confirmation (mutual trust!)
    let snap_a_now = eng_a.snapshot();
    eng_b.probe_address("127.0.0.1", snap_a_now.port).await.unwrap();
    let phone_photo = src_dir.path().join("DCIM_001.jpg");
    let photo_bytes = vec![0xABu8; 512 * 1024];
    fs::write(&phone_photo, &photo_bytes).unwrap();

    let t_rev = eng_b
        .send_paths(&snap_a_now.device_id, vec![phone_photo.to_string_lossy().into_owned()])
        .unwrap();
    let v_rev = wait_transfer_done(&eng_b, &t_rev).await;
    assert_eq!(v_rev.status, "done", "reverse error: {}", v_rev.error);
    assert_eq!(fs::read(dest_a.path().join("DCIM_001.jpg")).unwrap(), photo_bytes);

    eng_a.shutdown().await;
    eng_b.shutdown().await;
}

#[tokio::test]
async fn resume_interrupted_large_transfer() {
    let disc_port = 49141;
    let (_da, _dest_a, eng_a) = start_peer("sender", "linux", 49150, disc_port).await;
    let (_db, dest_b, eng_b) = start_peer("receiver", "android", 49160, disc_port).await;

    let snap_b = eng_b.snapshot();
    let dev_b = eng_a.probe_address("127.0.0.1", snap_b.port).await.unwrap();

    // Auto-trust-then-send! Send directly without pre-trusting, approve when prompted.
    let src = TempDir::new().unwrap();
    let big = src.path().join("movie.bin");
    let total_size = 12 * 1024 * 1024 + 500;
    let payload: Vec<u8> = (0..total_size).map(|i| ((i * 13 + 7) & 0xFF) as u8).collect();
    fs::write(&big, &payload).unwrap();

    // Pre-populate chunk 0 inside receiver's .wet-partial to simulate an interrupted transfer
    let quick_sig = wet_core::hash::quick_sig_sync(&big, total_size as u64).unwrap();
    let mut hasher = sha2::Sha256::new();
    use sha2::Digest;
    hasher.update(b"movie.bin");
    hasher.update(&(total_size as u64).to_le_bytes());
    hasher.update(quick_sig.as_bytes());
    let key = hex::encode(&hasher.finalize()[..12]);

    let partial_dir = dest_b.path().join(".wet-partial");
    fs::create_dir_all(&partial_dir).unwrap();
    let part_path = partial_dir.join(format!("{key}.part"));
    let meta_path = partial_dir.join(format!("{key}.meta"));

    // Write valid chunk 0 into part file and mark chunk 0 received in meta
    let mut pre = vec![0u8; total_size];
    pre[..wet_core::CHUNK_SIZE as usize].copy_from_slice(&payload[..wet_core::CHUNK_SIZE as usize]);
    fs::write(&part_path, &pre).unwrap();
    let meta = serde_json::json!({
        "rel_path": "movie.bin",
        "size": total_size,
        "quick_sig": quick_sig,
        "chunk_size": wet_core::CHUNK_SIZE,
        "chunk_count": (total_size as u64).div_ceil(wet_core::CHUNK_SIZE),
        "received": [0],
        "updated_ms": 1700000000000u64
    });
    fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();

    // Subscribe on B to auto-approve the incoming trust prompt triggered by send_paths
    let mut ev_b = eng_b.subscribe();
    let tx_id = eng_a
        .send_paths(&dev_b.id, vec![big.to_string_lossy().into_owned()])
        .unwrap();

    let req_id = loop {
        match tokio::time::timeout(Duration::from_secs(3), ev_b.recv()).await {
            Ok(Ok(EngineEvent::TrustRequested { prompt })) => break prompt.request_id,
            Ok(Ok(_)) => continue,
            other => panic!("expected trust prompt, got {other:?}"),
        }
    };
    eng_b.respond_trust(&req_id, true).unwrap();

    let done = wait_transfer_done(&eng_a, &tx_id).await;
    assert_eq!(done.status, "done", "resume error: {}", done.error);
    assert_eq!(fs::read(dest_b.path().join("movie.bin")).unwrap(), payload);
    assert!(!Path::new(&part_path).exists());
    assert!(!Path::new(&meta_path).exists());

    eng_a.shutdown().await;
    eng_b.shutdown().await;
}

#[tokio::test]
async fn automatic_udp_discovery_and_path_traversal_guard() {
    let disc_port = 49181;
    let (_da, _dest_a, eng_a) = start_peer("laptop-fedora", "linux", 49185, disc_port).await;
    let (_db, _dest_b, eng_b) = start_peer("phone-android", "android", 49190, disc_port).await;

    // Trigger instant UDP probe and wait up to 3s for automatic LAN discovery
    eng_a.probe_now();
    eng_b.probe_now();
    let mut discovered = false;
    for _ in 0..30 {
        if eng_a.snapshot().devices.iter().any(|d| d.name == "phone-android" && d.online) {
            discovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(discovered, "expected automatic UDP discovery of phone-android");

    // Verify path traversal attempt is rejected by the server
    let snap_b = eng_b.snapshot();
    let dev_b = eng_a.probe_address("127.0.0.1", snap_b.port).await.unwrap();
    let mut ev_b = eng_b.subscribe();
    let _ = eng_a.request_trust(&dev_b.id).await.unwrap();
    let req_id = loop {
        match tokio::time::timeout(Duration::from_secs(3), ev_b.recv()).await {
            Ok(Ok(EngineEvent::TrustRequested { prompt })) => break prompt.request_id,
            Ok(Ok(_)) => continue,
            other => panic!("expected trust prompt, got {other:?}"),
        }
    };
    eng_b.respond_trust(&req_id, true).unwrap();
    for _ in 0..40 {
        if eng_a.snapshot().devices.iter().any(|d| d.id == dev_b.id && d.trusted) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let peer_cfg = eng_a
        .state
        .config
        .read()
        .peer(&dev_b.id)
        .unwrap()
        .clone();
    let client = wet_core::client::PeerClient::new(
        &peer_cfg.cert_fp,
        "127.0.0.1",
        snap_b.port,
        &peer_cfg.outgoing_token,
    )
    .unwrap();
    let evil_offer = wet_core::OfferRequest {
        batch_id: "evil-1".into(),
        directories: vec![],
        files: vec![wet_core::OfferedFile {
            index: 0,
            rel_path: "../escaped.txt".into(),
            size: 5,
            quick_sig: "abc".into(),
            blake3: None,
        }],
    };
    assert!(client.offer(&evil_offer).await.is_err());

    eng_a.shutdown().await;
    eng_b.shutdown().await;
}

