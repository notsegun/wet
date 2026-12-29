use anyhow::{anyhow, Context, Result};
use bytes::Bytes;
use futures::stream::{self, StreamExt, TryStreamExt};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::{Notify, Semaphore};
use tracing::warn;

use crate::client::PeerClient;
use crate::hash;
use crate::trust::now_ms;
use crate::types::*;

const GLOBAL_WORKERS: usize = 6;
const SMALL_FILE_CONCURRENCY: usize = 6;
const LARGE_FILE_CONCURRENCY: usize = 2;
const CHUNKS_PER_FILE: usize = 4;

struct JobInner {
    status: String,
    bytes_done: u64,
    total_bytes: u64,
    files_done: u64,
    total_files: u64,
    skipped_files: u64,
    current_file: String,
    speed_bps: u64,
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
    ended_ms: AtomicU64,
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
                destination_dir,
                saved_paths: Vec::new(),
                error: String::new(),
            }),
            cancel: AtomicBool::new(false),
            started_ms: now,
            ended_ms: AtomicU64::new(0),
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

    pub fn add_bytes(&self, n: u64) {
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
        let mut i = self.inner.lock();
        i.status = status.into();
        i.error = error.into();
        i.speed_bps = 0;
        if status == "done" {
            i.bytes_done = i.total_bytes;
        }
        drop(i);
        self.ended_ms.store(now_ms(), Ordering::Relaxed);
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
            eta_secs: eta,
            destination_dir: i.destination_dir.clone(),
            saved_paths: i.saved_paths.clone(),
            error: i.error.clone(),
            started_ms: self.started_ms,
            ended_ms: self.ended_ms.load(Ordering::Relaxed),
        }
    }
}

pub struct TransferRegistry {
    jobs: Mutex<HashMap<String, Arc<TransferJob>>>,
    sem: Arc<Semaphore>,
    wake_sampler: Arc<Notify>,
    on_event: Arc<dyn Fn(EngineEvent) + Send + Sync>,
}

impl TransferRegistry {
    pub fn new(on_event: Arc<dyn Fn(EngineEvent) + Send + Sync>) -> Arc<Self> {
        let reg = Arc::new(Self {
            jobs: Mutex::new(HashMap::new()),
            sem: Arc::new(Semaphore::new(GLOBAL_WORKERS)),
            wake_sampler: Arc::new(Notify::new()),
            on_event,
        });
        // Event-driven speed sampler: completely asleep when no transfers are active!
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
                tokio::time::sleep(Duration::from_millis(500)).await;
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

    pub fn semaphore(&self) -> Arc<Semaphore> {
        self.sem.clone()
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
            let done = job.inner.lock().bytes_done;
            let last = job.last_bytes.swap(done, Ordering::Relaxed);
            let last_t = job.last_sample_ms.swap(now, Ordering::Relaxed);
            let dt = now.saturating_sub(last_t).max(1);
            let instant_bps = done.saturating_sub(last).saturating_mul(1000) / dt;
            let mut inner = job.inner.lock();
            // Smooth speed with light EMA so readout stays calm and readable.
            inner.speed_bps = if inner.speed_bps == 0 {
                instant_bps
            } else {
                (inner.speed_bps * 3 + instant_bps * 7) / 10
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

#[derive(Clone)]
struct LocalFile {
    index: usize,
    path: PathBuf,
    rel_path: String,
    size: u64,
    quick_sig: String,
    small_bytes: Option<(Bytes, String)>,
}

fn read_slice(file: &File, offset: u64, len: usize) -> Result<Bytes> {
    let mut buf = vec![0u8; len];
    file.read_exact_at(&mut buf, offset)?;
    Ok(Bytes::from(buf))
}

/// Execute an outgoing transfer batch over a connected pinned PeerClient.
pub async fn run_send_batch(
    registry: Arc<TransferRegistry>,
    job: Arc<TransferJob>,
    client: PeerClient,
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

    // Build quick signatures in parallel (sub-millisecond per file!).
    let mut files: Vec<LocalFile> = Vec::with_capacity(raw_files.len());
    let mut total_bytes: u64 = 0;
    for (idx, (path, rel_path, size)) in raw_files.into_iter().enumerate() {
        if job.cancelled() {
            return Err(anyhow!("cancelled"));
        }
        total_bytes = total_bytes.saturating_add(size);
        let sig = hash::quick_sig(path.clone(), size).await?;
        let small_bytes = if size <= SINGLE_SHOT_MAX {
            let p = path.clone();
            let (data, b3) = tokio::task::spawn_blocking(move || -> Result<(Bytes, String)> {
                let raw = fs::read(&p)?;
                let b3 = hash::blake3_bytes(&raw);
                Ok((Bytes::from(raw), b3))
            })
            .await
            .map_err(|e| anyhow!(e))??;
            Some((data, b3))
        } else {
            None
        };
        files.push(LocalFile {
            index: idx,
            path,
            rel_path,
            size,
            quick_sig: sig,
            small_bytes,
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
            blake3: f.small_bytes.as_ref().map(|(_, h)| h.clone()),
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

    let mut plan_by_idx: HashMap<usize, FilePlan> = offer_resp
        .files
        .into_iter()
        .map(|p| (p.index, p))
        .collect();

    let mut single_files: Vec<(LocalFile, FilePlan)> = Vec::new();
    let mut chunked_files: Vec<(LocalFile, FilePlan)> = Vec::new();

    for f in files {
        let Some(plan) = plan_by_idx.remove(&f.index) else {
            continue;
        };
        match plan.action {
            FileAction::Skip => {
                job.add_bytes(f.size);
                job.file_done(None, true);
            }
            FileAction::Single => single_files.push((f, plan)),
            FileAction::Chunked => chunked_files.push((f, plan)),
        }
    }
    registry.notify_update();

    // 1. Fast single-shot pipeline for all files <= 4 MiB (e.g. photo bursts!)
    if !single_files.is_empty() {
        let sem = registry.semaphore();
        let client_ref = &client;
        let batch_ref = &batch_id;
        let job_ref = &job;
        stream::iter(single_files)
            .map(|(file, _plan)| {
                let sem = sem.clone();
                async move {
                    if job_ref.cancelled() {
                        return Err(anyhow!("cancelled"));
                    }
                    let _permit = sem.acquire().await.map_err(|_| anyhow!("cancelled"))?;
                    job_ref.set_current(&file.rel_path);
                    let (data, b3) = match file.small_bytes {
                        Some(pair) => pair,
                        None => {
                            let p = file.path.clone();
                            tokio::task::spawn_blocking(move || -> Result<(Bytes, String)> {
                                let raw = fs::read(&p)?;
                                let b3 = hash::blake3_bytes(&raw);
                                Ok((Bytes::from(raw), b3))
                            })
                            .await
                            .map_err(|e| anyhow!(e))??
                        }
                    };
                    let mut last_err = None;
                    for attempt in 0..4u64 {
                        match client_ref
                            .upload_single(batch_ref, file.index, &b3, data.clone())
                            .await
                        {
                            Ok(_) => {
                                job_ref.add_bytes(file.size);
                                job_ref.file_done(None, false);
                                return Ok(());
                            }
                            Err(e) => {
                                if job_ref.cancelled() {
                                    return Err(anyhow!("cancelled"));
                                }
                                last_err = Some(e);
                                tokio::time::sleep(Duration::from_millis(200 * (attempt + 1)))
                                    .await;
                            }
                        }
                    }
                    Err(last_err.unwrap_or_else(|| anyhow!("failed to send {}", file.rel_path)))
                }
            })
            .buffer_unordered(SMALL_FILE_CONCURRENCY)
            .try_collect::<Vec<_>>()
            .await?;
    }

    // 2. Parallel chunked streaming for large files (> 4 MiB) with instant resume
    if !chunked_files.is_empty() {
        let sem = registry.semaphore();
        let client_ref = &client;
        let batch_ref = &batch_id;
        let job_ref = &job;
        stream::iter(chunked_files)
            .map(|(file, plan)| {
                let sem = sem.clone();
                async move {
                    send_chunked_file(client_ref, batch_ref, job_ref, sem, file, plan).await
                }
            })
            .buffer_unordered(LARGE_FILE_CONCURRENCY)
            .try_collect::<Vec<_>>()
            .await?;
    }

    if job.cancelled() {
        let _ = client.cancel_batch(&batch_id).await;
        return Err(anyhow!("cancelled"));
    }

    client.complete_batch(&batch_id).await?;
    job.finish("done", "");
    Ok(())
}

async fn send_chunked_file(
    client: &PeerClient,
    batch_id: &str,
    job: &Arc<TransferJob>,
    sem: Arc<Semaphore>,
    file: LocalFile,
    plan: FilePlan,
) -> Result<()> {
    if job.cancelled() {
        return Err(anyhow!("cancelled"));
    }
    job.set_current(&file.rel_path);

    let chunk_size = plan.chunk_size.max(1);
    let received: HashSet<u64> = plan.received_chunks.iter().copied().collect();

    // Credit already-resumed bytes immediately so progress reflects resumed state!
    let mut resumed_bytes: u64 = 0;
    for &idx in &received {
        let offset = idx * chunk_size;
        let len = std::cmp::min(chunk_size, file.size.saturating_sub(offset));
        resumed_bytes = resumed_bytes.saturating_add(len);
    }
    if resumed_bytes > 0 {
        job.add_bytes(resumed_bytes);
    }

    let missing: Vec<u64> = (0..plan.chunk_count)
        .filter(|i| !received.contains(i))
        .collect();

    // Keep one shared read handle for all concurrent chunk workers (Unix pread is lock-free!)
    let shared_file = Arc::new(File::open(&file.path)?);
    // Compute full-file BLAKE3 concurrently in the background while chunks stream!
    let hash_task = tokio::spawn(hash::blake3_file(file.path.clone()));

    let upload_res: Result<()> = stream::iter(missing)
        .map(|chunk_idx| {
            let sem = sem.clone();
            let src_file = shared_file.clone();
            let total_size = file.size;
            let file_index = file.index;
            async move {
                if job.cancelled() {
                    return Err(anyhow!("cancelled"));
                }
                let _permit = sem.acquire().await.map_err(|_| anyhow!("cancelled"))?;
                let offset = chunk_idx * chunk_size;
                let len = std::cmp::min(chunk_size, total_size.saturating_sub(offset)) as usize;
                let (data, chunk_hash) = tokio::task::spawn_blocking(move || -> Result<(Bytes, String)> {
                    let bytes = read_slice(&src_file, offset, len)?;
                    let h = hash::blake3_bytes(&bytes);
                    Ok((bytes, h))
                })
                .await
                .map_err(|e| anyhow!(e))??;

                let mut last_err = None;
                for attempt in 0..5u64 {
                    match client
                        .upload_chunk(batch_id, file_index, chunk_idx, &chunk_hash, data.clone())
                        .await
                    {
                        Ok(()) => {
                            job.add_bytes(len as u64);
                            return Ok(());
                        }
                        Err(e) => {
                            if job.cancelled() {
                                return Err(anyhow!("cancelled"));
                            }
                            last_err = Some(e);
                            let delay = 200u64.saturating_mul(1u64 << attempt.min(4));
                            tokio::time::sleep(Duration::from_millis(delay)).await;
                        }
                    }
                }
                Err(last_err.unwrap_or_else(|| anyhow!("chunk {chunk_idx} failed")))
            }
        })
        .buffer_unordered(CHUNKS_PER_FILE)
        .try_collect::<Vec<_>>()
        .await
        .map(|_| ());

    if let Err(e) = upload_res {
        hash_task.abort();
        return Err(e);
    }

    job.set_status("verifying");
    let full_hash = hash_task.await.map_err(|e| anyhow!(e))??;
    let commit = client.commit_file(batch_id, file.index, &full_hash).await?;
    if !commit.blake3.eq_ignore_ascii_case(&full_hash) {
        return Err(anyhow!("integrity check failed for {}", file.rel_path));
    }
    job.set_status("running");
    job.file_done(None, false);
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
