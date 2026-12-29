use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, Notify};
use tracing::warn;

use crate::client::PeerClient;
use crate::hash;
use crate::stream::{self, ACK_OK, EOF_FILE_INDEX, IO_SLICE};
use crate::trust::now_ms;
use crate::types::*;

struct JobInner {
    status: String,
    bytes_done: u64,
    total_bytes: u64,
    files_done: u64,
    total_files: u64,
    skipped_files: u64,
    current_file: String,
    speed_bps: u64,
    avg_speed_bps: u64,
    max_speed_bps: u64,
    min_speed_bps: u64,
    duration_ms: u64,
    destination_dir: String,
    saved_paths: Vec<String>,
    error: String,
}

pub struct TransferJob {
    pub id: String,
    pub direction: String,
    pub peer_id: String,
    pub peer_name: String,
    inner: Mutex<JobInner>,
    cancel: AtomicBool,
    started_ms: u64,
    run_started_ms: AtomicU64,
    ended_ms: AtomicU64,
    bytes_transferred_wire: AtomicU64,
    last_bytes: AtomicU64,
    last_sample_ms: AtomicU64,
}

impl TransferJob {
    pub fn new(
        id: String,
        direction: &str,
        peer_id: &str,
        peer_name: &str,
        destination_dir: String,
    ) -> Arc<Self> {
        let now = now_ms();
        Arc::new(Self {
            id,
            direction: direction.to_string(),
            peer_id: peer_id.to_string(),
            peer_name: peer_name.to_string(),
            inner: Mutex::new(JobInner {
                status: "preparing".into(),
                bytes_done: 0,
                total_bytes: 0,
                files_done: 0,
                total_files: 0,
                skipped_files: 0,
                current_file: String::new(),
                speed_bps: 0,
                avg_speed_bps: 0,
                max_speed_bps: 0,
                min_speed_bps: 0,
                duration_ms: 0,
                destination_dir,
                saved_paths: Vec::new(),
                error: String::new(),
            }),
            cancel: AtomicBool::new(false),
            started_ms: now,
            run_started_ms: AtomicU64::new(0),
            ended_ms: AtomicU64::new(0),
            bytes_transferred_wire: AtomicU64::new(0),
            last_bytes: AtomicU64::new(0),
            last_sample_ms: AtomicU64::new(now),
        })
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn set_status(&self, status: &str) {
        if status == "running" {
            let now = now_ms();
            let _ = self
                .run_started_ms
                .compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
            self.last_sample_ms.store(now, Ordering::Relaxed);
        }
        self.inner.lock().status = status.into();
    }

    pub fn set_totals(&self, total_bytes: u64, total_files: u64) {
        let mut i = self.inner.lock();
        i.total_bytes = total_bytes;
        i.total_files = total_files;
    }

    pub fn set_current(&self, name: &str) {
        self.inner.lock().current_file = name.into();
    }

    /// Credit bytes that actually moved over the wire (used for speed telemetry).
    pub fn add_bytes(&self, n: u64) {
        self.bytes_transferred_wire.fetch_add(n, Ordering::Relaxed);
        let mut i = self.inner.lock();
        i.bytes_done = i.bytes_done.saturating_add(n);
    }

    /// Credit skipped / already-resumed bytes without inflating live wire speed.
    pub fn add_credited_bytes(&self, n: u64) {
        let mut i = self.inner.lock();
        i.bytes_done = i.bytes_done.saturating_add(n);
    }

    pub fn file_done(&self, saved_path: Option<String>, skipped: bool) {
        let mut i = self.inner.lock();
        i.files_done += 1;
        if skipped {
            i.skipped_files += 1;
        }
        if let Some(p) = saved_path {
            if i.saved_paths.len() < 200 {
                i.saved_paths.push(p);
            }
        }
    }

    pub fn finish(&self, status: &str, error: impl Into<String>) {
        let now = now_ms();
        let start = self.run_started_ms.load(Ordering::Relaxed);
        let base = if start > 0 { start } else { self.started_ms };
        let dur_ms = now.saturating_sub(base).max(1);
        let wire_bytes = self.bytes_transferred_wire.load(Ordering::Relaxed);
        let avg = wire_bytes.saturating_mul(1000) / dur_ms;

        let mut i = self.inner.lock();
        i.status = status.into();
        i.error = error.into();
        i.speed_bps = 0;
        i.duration_ms = dur_ms;
        if wire_bytes > 0 {
            i.avg_speed_bps = avg;
            if i.max_speed_bps < avg {
                i.max_speed_bps = avg;
            }
            if i.min_speed_bps == 0 || i.min_speed_bps > avg {
                i.min_speed_bps = avg;
            }
        }
        if status == "done" {
            i.bytes_done = i.total_bytes;
        }
        drop(i);
        self.ended_ms.store(now, Ordering::Relaxed);
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.inner.lock().status.as_str(),
            "waiting_trust" | "preparing" | "running" | "verifying"
        )
    }

    pub fn view(&self) -> TransferView {
        let i = self.inner.lock();
        let speed = i.speed_bps;
        let remaining = i.total_bytes.saturating_sub(i.bytes_done);
        let eta = if speed > 0 { remaining / speed } else { 0 };
        let ended = self.ended_ms.load(Ordering::Relaxed);
        let duration_ms = if i.duration_ms > 0 {
            i.duration_ms
        } else if ended > 0 {
            ended.saturating_sub(self.started_ms)
        } else {
            let start = self.run_started_ms.load(Ordering::Relaxed);
            if start > 0 {
                now_ms().saturating_sub(start)
            } else {
                0
            }
        };
        TransferView {
            id: self.id.clone(),
            direction: self.direction.clone(),
            peer_id: self.peer_id.clone(),
            peer_name: self.peer_name.clone(),
            status: i.status.clone(),
            bytes_done: i.bytes_done,
            total_bytes: i.total_bytes,
            files_done: i.files_done,
            total_files: i.total_files,
            skipped_files: i.skipped_files,
            current_file: i.current_file.clone(),
            speed_bps: speed,
            avg_speed_bps: i.avg_speed_bps,
            max_speed_bps: i.max_speed_bps,
            min_speed_bps: i.min_speed_bps,
            duration_ms,
            eta_secs: eta,
            destination_dir: i.destination_dir.clone(),
            saved_paths: i.saved_paths.clone(),
            error: i.error.clone(),
            started_ms: self.started_ms,
            ended_ms: ended,
        }
    }
}

pub struct TransferRegistry {
    jobs: Mutex<HashMap<String, Arc<TransferJob>>>,
    wake_sampler: Arc<Notify>,
    on_event: Arc<dyn Fn(EngineEvent) + Send + Sync>,
}

impl TransferRegistry {
    pub fn new(on_event: Arc<dyn Fn(EngineEvent) + Send + Sync>) -> Arc<Self> {
        let reg = Arc::new(Self {
            jobs: Mutex::new(HashMap::new()),
            wake_sampler: Arc::new(Notify::new()),
            on_event,
        });
        // Event-driven 250ms speed sampler: completely asleep when no transfers are active!
        let weak = Arc::downgrade(&reg);
        tokio::spawn(async move {
            loop {
                let Some(r) = Weak::upgrade(&weak) else {
                    break;
                };
                if r.active_count() == 0 {
                    let notify = r.wake_sampler.clone();
                    drop(r);
                    notify.notified().await;
                    continue;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Some(r) = Weak::upgrade(&weak) {
                    r.sample_speeds();
                }
            }
        });
        reg
    }

    pub fn insert(&self, job: Arc<TransferJob>) {
        self.jobs.lock().insert(job.id.clone(), job);
        self.prune();
        self.wake_sampler.notify_one();
        (self.on_event)(EngineEvent::StateChanged);
    }

    pub fn get(&self, id: &str) -> Option<Arc<TransferJob>> {
        self.jobs.lock().get(id).cloned()
    }

    pub fn notify_update(&self) {
        (self.on_event)(EngineEvent::StateChanged);
    }

    pub fn notify_finished(&self, job: &TransferJob) {
        let view = job.view();
        (self.on_event)(EngineEvent::TransferFinished { transfer: view });
        (self.on_event)(EngineEvent::StateChanged);
    }

    pub fn cancel(&self, id: &str) -> bool {
        if let Some(j) = self.jobs.lock().get(id).cloned() {
            j.cancel();
            if j.is_active() {
                j.finish("cancelled", "");
            }
            (self.on_event)(EngineEvent::StateChanged);
            return true;
        }
        false
    }

    pub fn clear_finished(&self) {
        self.jobs.lock().retain(|_, j| j.is_active());
        (self.on_event)(EngineEvent::StateChanged);
    }

    pub fn active_count(&self) -> usize {
        self.jobs.lock().values().filter(|j| j.is_active()).count()
    }

    pub fn views(&self) -> Vec<TransferView> {
        let mut v: Vec<TransferView> = self.jobs.lock().values().map(|j| j.view()).collect();
        v.sort_by(|a, b| b.started_ms.cmp(&a.started_ms));
        v
    }

    fn sample_speeds(&self) {
        let active: Vec<Arc<TransferJob>> = self
            .jobs
            .lock()
            .values()
            .filter(|j| j.is_active())
            .cloned()
            .collect();
        if active.is_empty() {
            return;
        }
        let now = now_ms();
        for job in &active {
            let wire = job.bytes_transferred_wire.load(Ordering::Relaxed);
            let last = job.last_bytes.swap(wire, Ordering::Relaxed);
            let last_t = job.last_sample_ms.swap(now, Ordering::Relaxed);
            let dt = now.saturating_sub(last_t).max(1);
            let delta = wire.saturating_sub(last);
            let instant_bps = delta.saturating_mul(1000) / dt;

            let mut inner = job.inner.lock();
            if instant_bps > 0 {
                if instant_bps > inner.max_speed_bps {
                    inner.max_speed_bps = instant_bps;
                }
                if inner.min_speed_bps == 0 || instant_bps < inner.min_speed_bps {
                    inner.min_speed_bps = instant_bps;
                }
            }
            inner.speed_bps = if inner.speed_bps == 0 {
                instant_bps
            } else {
                (inner.speed_bps * 4 + instant_bps * 6) / 10
            };
        }
        (self.on_event)(EngineEvent::StateChanged);
    }

    fn prune(&self) {
        let mut jobs = self.jobs.lock();
        if jobs.len() <= 50 {
            return;
        }
        let mut finished: Vec<(u64, String)> = jobs
            .iter()
            .filter(|(_, j)| !j.is_active())
            .map(|(id, j)| (j.started_ms, id.clone()))
            .collect();
        finished.sort();
        for (_, id) in finished.into_iter().take(jobs.len().saturating_sub(30)) {
            jobs.remove(&id);
        }
    }
}

struct LocalFile {
    index: usize,
    path: PathBuf,
    rel_path: String,
    size: u64,
    quick_sig: String,
}

#[derive(Clone, Copy)]
struct ChunkWork {
    file_index: usize,
    chunk_idx: u64,
    offset: u64,
    len: usize,
}

struct FileSendState {
    file: Arc<File>,
    rel_path: String,
    size: u64,
    chunk_size: u64,
    chunk_count: usize,
    chunk_hashes: Mutex<Vec<Option<[u8; 32]>>>,
    chunks_acked: AtomicU64,
}

/// Execute an outgoing transfer batch at maximum possible speed over Wet Stream v3
/// (parallel pipelined raw TLS 1.3 streams + zero-re-read Merkle verification).
pub async fn run_send_batch(
    registry: Arc<TransferRegistry>,
    job: Arc<TransferJob>,
    client: PeerClient,
    peer_addr: String,
    cert_fp: String,
    local_paths: Vec<String>,
) -> Result<()> {
    job.set_status("preparing");
    registry.notify_update();

    let (dirs, raw_files) = tokio::task::spawn_blocking(move || walk_sources(&local_paths))
        .await
        .map_err(|e| anyhow!(e))??;

    if raw_files.is_empty() && dirs.is_empty() {
        return Err(anyhow!("nothing selected to send"));
    }

    let mut files: Vec<LocalFile> = Vec::with_capacity(raw_files.len());
    let mut total_bytes: u64 = 0;
    for (idx, (path, rel_path, size)) in raw_files.into_iter().enumerate() {
        if job.cancelled() {
            return Err(anyhow!("cancelled"));
        }
        total_bytes = total_bytes.saturating_add(size);
        let sig = hash::quick_sig(path.clone(), size).await?;
        files.push(LocalFile {
            index: idx,
            path,
            rel_path,
            size,
            quick_sig: sig,
        });
    }

    job.set_totals(total_bytes, files.len() as u64);
    job.set_status("running");
    registry.notify_update();

    let offered: Vec<OfferedFile> = files
        .iter()
        .map(|f| OfferedFile {
            index: f.index,
            rel_path: f.rel_path.clone(),
            size: f.size,
            quick_sig: f.quick_sig.clone(),
            blake3: None,
        })
        .collect();

    let batch_id = job.id.clone();
    let offer_resp = client
        .offer(&OfferRequest {
            batch_id: batch_id.clone(),
            directories: dirs,
            files: offered,
        })
        .await?;

    if offer_resp.data_port == 0 {
        return Err(anyhow!("receiver does not support wet stream v3"));
    }

    let mut plan_by_idx: HashMap<usize, FilePlan> = offer_resp
        .files
        .into_iter()
        .map(|p| (p.index, p))
        .collect();

    let mut send_states: HashMap<usize, Arc<FileSendState>> = HashMap::new();
    let mut work_items: Vec<ChunkWork> = Vec::new();
    let mut bytes_to_stream: u64 = 0;

    for f in files {
        let Some(plan) = plan_by_idx.remove(&f.index) else {
            continue;
        };
        if plan.action == FileAction::Skip {
            job.add_credited_bytes(f.size);
            job.file_done(None, true);
            continue;
        }
        let chunk_size = plan.chunk_size.max(1);
        let chunk_count = plan.chunk_count as usize;
        let received: HashSet<u64> = plan.received_chunks.iter().copied().collect();

        let fh = Arc::new(File::open(&f.path).with_context(|| format!("open {}", f.rel_path))?);
        let mut hashes = vec![None; chunk_count];

        // For any already-resumed chunks, compute their chunk hash quickly on demand
        // so the final Merkle digest matches the receiver's persisted chunk hashes!
        let mut resumed_bytes: u64 = 0;
        for &cidx in &received {
            let off = cidx * chunk_size;
            let len = std::cmp::min(chunk_size, f.size.saturating_sub(off)) as usize;
            resumed_bytes = resumed_bytes.saturating_add(len as u64);
            let fh_c = fh.clone();
            let h = tokio::task::spawn_blocking(move || -> Result<[u8; 32]> {
                let mut buf = vec![0u8; len];
                fh_c.read_exact_at(&mut buf, off)?;
                Ok(*blake3::hash(&buf).as_bytes())
            })
            .await
            .map_err(|e| anyhow!(e))??;
            if (cidx as usize) < hashes.len() {
                hashes[cidx as usize] = Some(h);
            }
        }
        if resumed_bytes > 0 {
            job.add_credited_bytes(resumed_bytes);
        }

        for cidx in 0..plan.chunk_count {
            if !received.contains(&cidx) {
                let offset = cidx * chunk_size;
                let len = std::cmp::min(chunk_size, f.size.saturating_sub(offset)) as usize;
                bytes_to_stream = bytes_to_stream.saturating_add(len as u64);
                work_items.push(ChunkWork {
                    file_index: f.index,
                    chunk_idx: cidx,
                    offset,
                    len,
                });
            }
        }

        let acked_init = received.len() as u64;
        if chunk_count == 0 || acked_init as usize == chunk_count {
            job.file_done(None, false);
        }
        send_states.insert(
            f.index,
            Arc::new(FileSendState {
                file: fh,
                rel_path: f.rel_path,
                size: f.size,
                chunk_size,
                chunk_count,
                chunk_hashes: Mutex::new(hashes),
                chunks_acked: AtomicU64::new(acked_init),
            }),
        );
    }
    registry.notify_update();

    // Stream all pending chunks across parallel full-duplex raw TLS 1.3 TCP streams!
    if !work_items.is_empty() {
        let num_streams = choose_stream_count(work_items.len(), bytes_to_stream);
        let shared_states = Arc::new(send_states.clone());
        let queue = Arc::new(Mutex::new(VecDeque::from(work_items)));
        let failed_queue = Arc::new(Mutex::new(Vec::<ChunkWork>::new()));

        for attempt in 0..4u32 {
            if job.cancelled() {
                let _ = client.cancel_batch(&batch_id).await;
                return Err(anyhow!("cancelled"));
            }
            if queue.lock().is_empty() {
                break;
            }
            let active_streams = std::cmp::min(num_streams, queue.lock().len()).max(1);
            let mut handles = Vec::with_capacity(active_streams);
            for _ in 0..active_streams {
                let addr = peer_addr.clone();
                let port = offer_resp.data_port;
                let fp = cert_fp.clone();
                let tok = client.token.clone();
                let bid = batch_id.clone();
                let q = queue.clone();
                let fq = failed_queue.clone();
                let states = shared_states.clone();
                let j = job.clone();
                handles.push(tokio::spawn(async move {
                    run_stream_worker(addr, port, fp, tok, bid, q, fq, states, j).await
                }));
            }
            let mut last_err = None;
            for h in handles {
                match h.await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => last_err = Some(e),
                    Err(e) => last_err = Some(anyhow!(e)),
                }
            }

            let retries: Vec<ChunkWork> = std::mem::take(&mut *failed_queue.lock());
            if retries.is_empty() && queue.lock().is_empty() {
                break;
            }
            if !retries.is_empty() {
                let mut q = queue.lock();
                for item in retries {
                    q.push_back(item);
                }
            }
            if attempt == 3 {
                return Err(last_err.unwrap_or_else(|| anyhow!("transfer stream failed")));
            }
            tokio::time::sleep(Duration::from_millis(250 * (attempt as u64 + 1))).await;
        }
    }

    if job.cancelled() {
        let _ = client.cancel_batch(&batch_id).await;
        return Err(anyhow!("cancelled"));
    }

    // Build Merkle commitments for every file in < 0.01 ms (ZERO disk re-read!)
    job.set_status("verifying");
    registry.notify_update();
    let mut commits = Vec::with_capacity(send_states.len());
    for (&index, st) in &send_states {
        let hashes_guard = st.chunk_hashes.lock();
        let mut raw_hashes = Vec::with_capacity(st.chunk_count);
        for h in hashes_guard.iter() {
            let Some(bytes) = h else {
                return Err(anyhow!("incomplete chunks for {}", st.rel_path));
            };
            raw_hashes.push(*bytes);
        }
        let merkle = hash::merkle_digest(st.size, st.chunk_size, &raw_hashes);
        commits.push(FileCommit {
            index,
            merkle_blake3: merkle,
        });
    }

    client
        .commit_batch(&batch_id, &CommitBatchRequest { files: commits })
        .await?;

    job.finish("done", "");
    Ok(())
}

fn choose_stream_count(chunks: usize, total_bytes: u64) -> usize {
    if chunks <= 1 {
        1
    } else if total_bytes >= 64 * 1024 * 1024 {
        6.min(chunks)
    } else if total_bytes >= 8 * 1024 * 1024 {
        4.min(chunks)
    } else {
        2.min(chunks)
    }
}

async fn run_stream_worker(
    addr: String,
    data_port: u16,
    cert_fp: String,
    token: String,
    batch_id: String,
    queue: Arc<Mutex<VecDeque<ChunkWork>>>,
    failed_queue: Arc<Mutex<Vec<ChunkWork>>>,
    states: Arc<HashMap<usize, Arc<FileSendState>>>,
    job: Arc<TransferJob>,
) -> Result<()> {
    let tls = stream::connect_stream(&addr, data_port, &cert_fp, &token, &batch_id).await?;
    let (mut reader, mut writer) = tokio::io::split(tls);

    // Track in-flight chunks sent on this stream so any unacked chunk can be retried on drop!
    let inflight: Arc<Mutex<HashMap<(u32, u64), ChunkWork>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let inflight_rx = inflight.clone();
    let fq_rx = failed_queue.clone();
    let states_rx = states.clone();
    let job_rx = job.clone();

    // Concurrent ACK reader task — never stalls outbound chunk streaming!
    let ack_reader = tokio::spawn(async move {
        let mut ack = [0u8; 13];
        loop {
            if reader.read_exact(&mut ack).await.is_err() {
                break;
            }
            let fidx = u32::from_le_bytes(ack[0..4].try_into().unwrap());
            let cidx = u64::from_le_bytes(ack[4..12].try_into().unwrap());
            let status = ack[12];
            if fidx == EOF_FILE_INDEX {
                break;
            }
            if let Some(work) = inflight_rx.lock().remove(&(fidx, cidx)) {
                if status == ACK_OK {
                    if let Some(st) = states_rx.get(&(fidx as usize)) {
                        let done = st.chunks_acked.fetch_add(1, Ordering::Relaxed) + 1;
                        if done as usize == st.chunk_count {
                            job_rx.file_done(None, false);
                        }
                    }
                } else {
                    fq_rx.lock().push(work);
                }
            }
        }
    });

    let mut write_err: Option<anyhow::Error> = None;

    while !job.cancelled() {
        let next = queue.lock().pop_front();
        let Some(work) = next else {
            break;
        };
        let Some(st) = states.get(&work.file_index).cloned() else {
            continue;
        };
        job.set_current(&st.rel_path);
        inflight
            .lock()
            .insert((work.file_index as u32, work.chunk_idx), work);

        // Write 16-byte frame header
        let mut hdr = [0u8; 16];
        hdr[0..4].copy_from_slice(&(work.file_index as u32).to_le_bytes());
        hdr[4..12].copy_from_slice(&work.chunk_idx.to_le_bytes());
        hdr[12..16].copy_from_slice(&(work.len as u32).to_le_bytes());
        if let Err(e) = writer.write_all(&hdr).await {
            write_err = Some(e.into());
            break;
        }

        // Double-buffered disk prefetch overlapped with TLS writes & BLAKE3 hashing!
        let (slice_tx, mut slice_rx) = mpsc::channel::<Result<Vec<u8>>>(4);
        let fh = st.file.clone();
        let start_off = work.offset;
        let total_len = work.len;
        let reader_task = tokio::task::spawn_blocking(move || {
            let mut off = start_off;
            let mut rem = total_len;
            while rem > 0 {
                let n = std::cmp::min(rem, IO_SLICE);
                let mut buf = vec![0u8; n];
                match fh.read_exact_at(&mut buf, off) {
                    Ok(()) => {
                        if slice_tx.blocking_send(Ok(buf)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = slice_tx.blocking_send(Err(e.into()));
                        break;
                    }
                }
                off += n as u64;
                rem -= n;
            }
        });

        let mut hasher = blake3::Hasher::new();
        while let Some(slice_res) = slice_rx.recv().await {
            match slice_res {
                Ok(buf) => {
                    hasher.update(&buf);
                    if let Err(e) = writer.write_all(&buf).await {
                        write_err = Some(e.into());
                        break;
                    }
                    job.add_bytes(buf.len() as u64);
                }
                Err(e) => {
                    write_err = Some(e);
                    break;
                }
            }
        }
        let _ = reader_task.await;
        if write_err.is_some() {
            break;
        }

        let chunk_hash: [u8; 32] = *hasher.finalize().as_bytes();
        st.chunk_hashes.lock()[work.chunk_idx as usize] = Some(chunk_hash);
        if let Err(e) = writer.write_all(&chunk_hash).await {
            write_err = Some(e.into());
            break;
        }
    }

    if write_err.is_none() && !job.cancelled() {
        let mut eof = [0u8; 16];
        eof[0..4].copy_from_slice(&EOF_FILE_INDEX.to_le_bytes());
        if let Err(e) = writer.write_all(&eof).await {
            write_err = Some(e.into());
        } else if let Err(e) = writer.flush().await {
            write_err = Some(e.into());
        }
    }

    // Wait for all ACKs on this stream to drain cleanly
    let _ = tokio::time::timeout(Duration::from_secs(30), ack_reader).await;

    // Re-queue any unacknowledged chunks for clean retry!
    let leftover: Vec<ChunkWork> = inflight.lock().drain().map(|(_, v)| v).collect();
    if !leftover.is_empty() {
        failed_queue.lock().extend(leftover);
    }

    if let Some(e) = write_err {
        return Err(e);
    }
    Ok(())
}

fn walk_sources(local_paths: &[String]) -> Result<(Vec<String>, Vec<(PathBuf, String, u64)>)> {
    let mut dirs: Vec<String> = Vec::new();
    let mut files: Vec<(PathBuf, String, u64)> = Vec::new();
    let mut used_top_names: HashSet<String> = HashSet::new();

    for raw in local_paths {
        let p = PathBuf::from(raw);
        let meta = fs::symlink_metadata(&p).with_context(|| format!("cannot read {raw}"))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let base_name = p
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "item".into());
        let top_name = disambiguate_top(&base_name, &mut used_top_names);

        if meta.is_dir() {
            dirs.push(top_name.clone());
            for entry in walkdir::WalkDir::new(&p).follow_links(false) {
                let entry = match entry {
                    Ok(e) => e,
                    Err(e) => {
                        warn!("skipping unreadable entry: {e}");
                        continue;
                    }
                };
                if entry.path() == p {
                    continue;
                }
                let Ok(m) = entry.metadata() else { continue };
                if m.file_type().is_symlink() {
                    continue;
                }
                let rel_tail = entry
                    .path()
                    .strip_prefix(&p)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .replace('\\', "/");
                let rel = format!("{top_name}/{rel_tail}");
                if m.is_dir() {
                    dirs.push(rel);
                } else if m.is_file() {
                    files.push((entry.path().to_path_buf(), rel, m.len()));
                }
            }
        } else if meta.is_file() {
            files.push((p, top_name, meta.len()));
        }
    }

    dirs.sort_by_key(|d| d.matches('/').count());
    Ok((dirs, files))
}

fn disambiguate_top(name: &str, used: &mut HashSet<String>) -> String {
    if used.insert(name.to_string()) {
        return name.to_string();
    }
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = p.extension().and_then(|s| s.to_str());
    for i in 1..10_000 {
        let cand = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        if used.insert(cand.clone()) {
            return cand;
        }
    }
    name.to_string()
}
