use std::fs::File;
use std::io::Write;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use wet_core::{Engine, EngineEvent, StartOptions};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mb: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(256);

    let data_a = TempDir::new()?;
    let dest_a = TempDir::new()?;
    let data_b = TempDir::new()?;
    let dest_b = TempDir::new()?;

    let eng_a = Engine::start(StartOptions {
        data_dir: data_a.path().to_path_buf(),
        device_name: Some("bench-sender".into()),
        platform: "linux".into(),
        port: 49200,
        discovery_port: Some(49221),
        default_destination_dir: Some(dest_a.path().to_path_buf()),
    })
    .await?;

    let eng_b = Engine::start(StartOptions {
        data_dir: data_b.path().to_path_buf(),
        device_name: Some("bench-receiver".into()),
        platform: "android".into(),
        port: 49210,
        discovery_port: Some(49221),
        default_destination_dir: Some(dest_b.path().to_path_buf()),
    })
    .await?;

    let snap_b = eng_b.snapshot();
    let dev_b = eng_a.probe_address("127.0.0.1", snap_b.port).await?;
    let mut ev_b = eng_b.subscribe();
    let _prompt = eng_a.request_trust(&dev_b.id).await?;
    loop {
        if let Ok(EngineEvent::TrustRequested { prompt }) = ev_b.recv().await {
            eng_b.respond_trust(&prompt.request_id, true)?;
            break;
        }
    }
    while !eng_a.snapshot().devices.iter().any(|d| d.id == dev_b.id && d.trusted) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let src = TempDir::new()?;
    let file_path = src.path().join("payload.bin");
    {
        let mut f = File::create(&file_path)?;
        let block = vec![0x5Au8; 1024 * 1024];
        for _ in 0..mb {
            f.write_all(&block)?;
        }
        f.sync_all()?;
    }

    let start = Instant::now();
    let tx_id = eng_a.send_paths(&dev_b.id, vec![file_path.to_string_lossy().into_owned()])?;
    loop {
        let snap = eng_a.snapshot();
        if let Some(t) = snap.transfers.into_iter().find(|t| t.id == tx_id) {
            if t.status == "done" {
                let elapsed = start.elapsed().as_secs_f64();
                let mbps = (mb as f64) / elapsed;
                println!("wet transfer benchmark: {mb} MiB in {elapsed:.2}s => {mbps:.1} MiB/s (incl. TLS 1.3 + chunk & full BLAKE3)");
                break;
            } else if t.status == "error" {
                anyhow::bail!("benchmark failed: {}", t.error);
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    eng_a.shutdown().await;
    eng_b.shutdown().await;
    Ok(())
}
