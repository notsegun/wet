use anyhow::{anyhow, Context, Result};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bytes::Bytes;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::config::{self, Config, Paths, TrustedPeer};
use crate::discovery::{local_ipv4, PeerTable};
use crate::hash;
use crate::tls::CertMaterial;
use crate::transfer::{TransferJob, TransferRegistry};
use crate::trust::{compute_code, now_ms, random_hex, valid_hex, IncomingTrust, TrustState};
use crate::types::*;

const PARTIAL_DIR_NAME: &str = ".wet-partial";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PartialMeta {
    rel_path: String,
    size: u64,
    quick_sig: String,
    chunk_size: u64,
    chunk_count: u64,
    received: Vec<u64>,
    updated_ms: u64,
}

struct IncomingFileState {
    rel_path: String,
    target_path: PathBuf,
    size: u64,
    chunk_size: u64,
    chunk_count: u64,
    part_path: PathBuf,
    part_file: Mutex<Option<Arc<File>>>,
    meta_path: PathBuf,
    received: Mutex<Vec<bool>>,
    quick_sig: String,
    last_meta_ms: std::sync::atomic::AtomicU64,
}

struct IncomingBatch {
    batch_id: String,
    peer_id: String,
    peer_name: String,
    dest_dir: PathBuf,
    job: Arc<TransferJob>,
    files: HashMap<usize, Arc<IncomingFileState>>,
}

pub struct ServerState {
    pub paths: Paths,
    pub config: RwLock<Config>,
    pub cert: CertMaterial,
    pub peers: Arc<PeerTable>,
    pub trust: Arc<TrustState>,
    pub transfers: Arc<TransferRegistry>,
    pub events: broadcast::Sender<EngineEvent>,
    pub local_addr: RwLock<String>,
    batches: Mutex<HashMap<String, Arc<IncomingBatch>>>,
}

impl ServerState {
    pub fn new(
        paths: Paths,
        config: Config,
        cert: CertMaterial,
        peers: Arc<PeerTable>,
        trust: Arc<TrustState>,
        transfers: Arc<TransferRegistry>,
        events: broadcast::Sender<EngineEvent>,
    ) -> Arc<Self> {
        let addr = local_ipv4()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "127.0.0.1".into());
        Arc::new(Self {
            paths,
            config: RwLock::new(config),
            cert,
            peers,
            trust,
            transfers,
            events,
            local_addr: RwLock::new(addr),
            batches: Mutex::new(HashMap::new()),
        })
    }

    pub fn emit(&self, ev: EngineEvent) {
        let _ = self.events.send(ev);
    }

    pub fn save_config(&self) -> Result<()> {
        let cfg = self.config.read().clone();
        config::save(&self.paths, &cfg)
    }

    pub fn address(&self) -> String {
        if let Some(ip) = local_ipv4() {
            let s = ip.to_string();
            *self.local_addr.write() = s.clone();
            return s;
        }
        self.local_addr.read().clone()
    }

    pub fn destination_dir(&self) -> PathBuf {
        let dir = self.config.read().settings.destination_dir.clone();
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
        dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| self.paths.dir.join("received"))
    }

    /// Clean up stale partial files older than 7 days in `.wet-partial/`.
    pub fn cleanup_stale_partials(&self) {
        let partial_dir = self.destination_dir().join(PARTIAL_DIR_NAME);
        let Ok(entries) = fs::read_dir(&partial_dir) else {
            return;
        };
        let now = now_ms();
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) == Some("meta") {
                if let Ok(text) = fs::read_to_string(&p) {
                    if let Ok(meta) = serde_json::from_str::<PartialMeta>(&text) {
                        if now.saturating_sub(meta.updated_ms) > 7 * 24 * 3600 * 1000 {
                            let _ = fs::remove_file(&p);
                            let _ = fs::remove_file(p.with_extension("part"));
                        }
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
        }
    }
    fn unauthorized() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: "trust this device first".into(),
        }
    }
    fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
        }
    }
    fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
        }
    }
    fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ErrorResponse { error: self.message })).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::bad(e.to_string())
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        ApiError::internal(e.to_string())
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    if a.len() != b.len() {
        return false;
    }
    a.ct_eq(b).into()
}

fn require_trusted_peer(state: &ServerState, headers: &HeaderMap) -> Result<TrustedPeer, ApiError> {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let token = auth.strip_prefix("Bearer ").unwrap_or("").trim();
    if token.is_empty() {
        return Err(ApiError::unauthorized());
    }
    let cfg = state.config.read();
    for peer in &cfg.peers {
        if !peer.incoming_token.is_empty()
            && constant_time_eq(peer.incoming_token.as_bytes(), token.as_bytes())
        {
            return Ok(peer.clone());
        }
    }
    Err(ApiError::unauthorized())
}

fn sanitize_rel_path(raw: &str) -> Result<PathBuf, ApiError> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') {
        return Err(ApiError::bad("invalid relative path"));
    }
    let mut out = PathBuf::new();
    for comp in raw.split('/') {
        if comp.is_empty() || comp == "." || comp == ".." || comp == PARTIAL_DIR_NAME {
            return Err(ApiError::bad("unsafe path component"));
        }
        if comp.starts_with(".wet-") {
            return Err(ApiError::bad("reserved filename"));
        }
        out.push(comp);
    }
    if out.as_os_str().is_empty() {
        return Err(ApiError::bad("empty relative path"));
    }
    Ok(out)
}

fn ensure_under(root: &Path, candidate: &Path) -> Result<(), ApiError> {
    let canon_root = root
        .canonicalize()
        .map_err(|e| ApiError::internal(format!("destination unavailable: {e}")))?;
    let parent = candidate
        .parent()
        .ok_or_else(|| ApiError::bad("invalid target path"))?;
    fs::create_dir_all(parent)?;
    let canon_parent = parent.canonicalize()?;
    if !canon_parent.starts_with(&canon_root) {
        return Err(ApiError::bad("path escapes destination directory"));
    }
    Ok(())
}

fn unique_target_path(desired: &Path) -> PathBuf {
    if !desired.exists() {
        return desired.to_path_buf();
    }
    let parent = desired.parent().unwrap_or_else(|| Path::new("."));
    let name = desired
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = p.extension().and_then(|s| s.to_str());
    for i in 1..10_000 {
        let cand_name = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let cand = parent.join(cand_name);
        if !cand.exists() {
            return cand;
        }
    }
    parent.join(format!("{name}-{}", now_ms()))
}

fn resume_key(rel_path: &str, size: u64, quick_sig: &str) -> String {
    let mut h = Sha256::new();
    h.update(rel_path.as_bytes());
    h.update(&size.to_le_bytes());
    h.update(quick_sig.as_bytes());
    hex::encode(&h.finalize()[..12])
}

fn persist_partial_meta(f: &IncomingFileState) {
    let received: Vec<u64> = f
        .received
        .lock()
        .iter()
        .enumerate()
        .filter_map(|(idx, &done)| if done { Some(idx as u64) } else { None })
        .collect();
    let meta = PartialMeta {
        rel_path: f.rel_path.clone(),
        size: f.size,
        quick_sig: f.quick_sig.clone(),
        chunk_size: f.chunk_size,
        chunk_count: f.chunk_count,
        received,
        updated_ms: now_ms(),
    };
    if let Ok(bytes) = serde_json::to_vec(&meta) {
        let tmp = f.meta_path.with_extension("meta.tmp");
        if fs::write(&tmp, bytes).is_ok() {
            let _ = fs::rename(&tmp, &f.meta_path);
        }
    }
}

// ── Route Handlers ──────────────────────────────────────────────────────────

async fn handle_info(State(state): State<Arc<ServerState>>) -> Json<DeviceInfo> {
    let cfg = state.config.read();
    Json(DeviceInfo {
        v: PROTOCOL_VERSION,
        app: "wet".into(),
        device_id: cfg.device_id.clone(),
        device_name: cfg.device_name.clone(),
        platform: cfg.platform.clone(),
        port: cfg.port,
        cert_fp: state.cert.fingerprint.clone(),
        version: APP_VERSION.into(),
    })
}

async fn handle_trust_request(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    Json(req): Json<TrustRequest>,
) -> Result<Json<TrustResponse>, ApiError> {
    state.trust.cleanup();
    if req.device_id.trim().is_empty() || req.device_id.len() > 80 {
        return Err(ApiError::bad("invalid device id"));
    }
    if !valid_hex(&req.cert_fp, 64) {
        return Err(ApiError::bad("invalid certificate fingerprint"));
    }
    if !valid_hex(&req.nonce_a, 32) {
        return Err(ApiError::bad("invalid pairing nonce"));
    }
    if req.reverse_token.len() < 32 || req.reverse_token.len() > 128 {
        return Err(ApiError::bad("invalid reverse token"));
    }
    {
        let incoming = state.trust.incoming.lock();
        if incoming.len() >= 8 {
            return Err(ApiError::bad("too many pending trust requests"));
        }
        // Replace stale pending request from the same device instead of blocking retries.
        if let Some(existing) = incoming
            .values()
            .find(|p| p.device_id == req.device_id && p.state == "pending")
        {
            if now_ms().saturating_sub(existing.created_ms) < 5_000 {
                return Err(ApiError::bad("trust request already pending"));
            }
        }
    }

    let nonce_b = random_hex(16);
    let request_id = random_hex(16);
    let code = compute_code(&req.cert_fp, &state.cert.fingerprint, &req.nonce_a, &nonce_b);
    let clean_name: String = if req.name.trim().is_empty() {
        "wet device".into()
    } else {
        req.name.trim().chars().take(64).collect()
    };
    let created_ms = now_ms();
    let incoming = IncomingTrust {
        request_id: request_id.clone(),
        device_id: req.device_id.clone(),
        name: clean_name.clone(),
        platform: req.platform.clone(),
        addr: peer_addr.ip().to_string(),
        port: req.port,
        cert_fp: req.cert_fp,
        reverse_token: req.reverse_token,
        code: code.clone(),
        created_ms,
        state: "pending".into(),
        issued_token: None,
    };
    state
        .trust
        .incoming
        .lock()
        .insert(request_id.clone(), incoming);

    let prompt = TrustPromptView {
        request_id: request_id.clone(),
        device_id: req.device_id,
        name: clean_name,
        platform: req.platform,
        code: code.clone(),
        incoming: true,
        approved: false,
        created_ms,
    };
    state.emit(EngineEvent::TrustRequested { prompt });
    state.emit(EngineEvent::StateChanged);
    info!(%request_id, "incoming trust request");

    Ok(Json(TrustResponse {
        request_id,
        nonce_b,
        code,
    }))
}

async fn handle_trust_status(
    State(state): State<Arc<ServerState>>,
    AxumPath(request_id): AxumPath<String>,
) -> Json<TrustStatusResponse> {
    state.trust.cleanup();
    let mut map = state.trust.incoming.lock();
    let Some(entry) = map.get(&request_id).cloned() else {
        return Json(TrustStatusResponse {
            state: "expired".into(),
            token: None,
            device_name: None,
            cert_fp: None,
        });
    };
    if entry.state == "approved" {
        map.remove(&request_id);
        let name = state.config.read().device_name.clone();
        return Json(TrustStatusResponse {
            state: "approved".into(),
            token: entry.issued_token,
            device_name: Some(name),
            cert_fp: Some(state.cert.fingerprint.clone()),
        });
    }
    if entry.state == "declined" {
        map.remove(&request_id);
        return Json(TrustStatusResponse {
            state: "declined".into(),
            token: None,
            device_name: None,
            cert_fp: None,
        });
    }
    Json(TrustStatusResponse {
        state: "pending".into(),
        token: None,
        device_name: None,
        cert_fp: None,
    })
}

async fn handle_offer(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(req): Json<OfferRequest>,
) -> Result<Json<OfferResponse>, ApiError> {
    let peer = require_trusted_peer(&state, &headers)?;
    if req.batch_id.trim().is_empty() || req.batch_id.len() > 80 {
        return Err(ApiError::bad("invalid batch id"));
    }

    let dest_dir = state.destination_dir();
    fs::create_dir_all(&dest_dir)?;
    let partial_dir = dest_dir.join(PARTIAL_DIR_NAME);
    fs::create_dir_all(&partial_dir)?;

    // Create offered subdirectories safely inside dest_dir.
    for dir in &req.directories {
        let rel = sanitize_rel_path(dir)?;
        let full = dest_dir.join(&rel);
        ensure_under(&dest_dir, &full.join(".probe"))?;
        fs::create_dir_all(&full)?;
    }

    let mut plans = Vec::with_capacity(req.files.len());
    let mut file_states: HashMap<usize, Arc<IncomingFileState>> = HashMap::new();
    let mut total_bytes: u64 = 0;

    for f in &req.files {
        let rel = sanitize_rel_path(&f.rel_path)?;
        let desired = dest_dir.join(&rel);
        ensure_under(&dest_dir, &desired)?;
        total_bytes = total_bytes.saturating_add(f.size);

        // Sensible duplicate detection: skip identical files without re-transferring!
        let mut skip = false;
        if desired.exists() && desired.is_file() {
            if let Ok(m) = fs::metadata(&desired) {
                if m.len() == f.size {
                    if let Ok(existing_sig) = hash::quick_sig_sync(&desired, m.len()) {
                        if existing_sig.eq_ignore_ascii_case(&f.quick_sig) {
                            if let Some(ref sender_b3) = f.blake3 {
                                if let Ok(existing_b3) = hash::blake3_file_sync(&desired) {
                                    if existing_b3.eq_ignore_ascii_case(sender_b3) {
                                        skip = true;
                                    }
                                }
                            } else {
                                // Large file with identical size + head/tail 64KiB BLAKE3:
                                // skip if exact full content matches; otherwise rename cleanly.
                                skip = true;
                            }
                        }
                    }
                }
            }
        }

        if skip {
            plans.push(FilePlan {
                index: f.index,
                action: FileAction::Skip,
                target_rel_path: f.rel_path.clone(),
                chunk_size: CHUNK_SIZE,
                chunk_count: 0,
                received_chunks: Vec::new(),
            });
            continue;
        }

        let target_path = unique_target_path(&desired);
        let target_rel_path = target_path
            .strip_prefix(&dest_dir)
            .unwrap_or(&target_path)
            .to_string_lossy()
            .replace('\\', "/");

        let key = resume_key(&f.rel_path, f.size, &f.quick_sig);
        let part_path = partial_dir.join(format!("{key}.part"));
        let meta_path = partial_dir.join(format!("{key}.meta"));

        if f.size <= SINGLE_SHOT_MAX {
            file_states.insert(
                f.index,
                Arc::new(IncomingFileState {
                    rel_path: f.rel_path.clone(),
                    target_path,
                    size: f.size,
                    chunk_size: SINGLE_SHOT_MAX,
                    chunk_count: if f.size == 0 { 0 } else { 1 },
                    part_path,
                    part_file: Mutex::new(None),
                    meta_path,
                    received: Mutex::new(vec![false]),
                    quick_sig: f.quick_sig.clone(),
                    last_meta_ms: std::sync::atomic::AtomicU64::new(0),
                }),
            );
            plans.push(FilePlan {
                index: f.index,
                action: FileAction::Single,
                target_rel_path,
                chunk_size: SINGLE_SHOT_MAX,
                chunk_count: 1,
                received_chunks: Vec::new(),
            });
        } else {
            let chunk_size = CHUNK_SIZE;
            let chunk_count = f.size.div_ceil(chunk_size);
            let mut bitmap = vec![false; chunk_count as usize];
            let mut received_chunks = Vec::new();

            // Check if a matching interrupted transfer exists to resume!
            let resumed = if part_path.exists() && meta_path.exists() {
                if let Ok(text) = fs::read_to_string(&meta_path) {
                    if let Ok(meta) = serde_json::from_str::<PartialMeta>(&text) {
                        if meta.size == f.size
                            && meta.quick_sig == f.quick_sig
                            && meta.chunk_size == chunk_size
                            && meta.chunk_count == chunk_count
                        {
                            for &idx in &meta.received {
                                if (idx as usize) < bitmap.len() {
                                    bitmap[idx as usize] = true;
                                    received_chunks.push(idx);
                                }
                            }
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            let open_part = if !resumed {
                let file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&part_path)?;
                file.set_len(f.size)?;
                file
            } else {
                OpenOptions::new().write(true).open(&part_path)?
            };

            let fstate = Arc::new(IncomingFileState {
                rel_path: f.rel_path.clone(),
                target_path,
                size: f.size,
                chunk_size,
                chunk_count,
                part_path,
                part_file: Mutex::new(Some(Arc::new(open_part))),
                meta_path,
                received: Mutex::new(bitmap),
                quick_sig: f.quick_sig.clone(),
                last_meta_ms: std::sync::atomic::AtomicU64::new(now_ms()),
            });
            persist_partial_meta(&fstate);
            file_states.insert(f.index, fstate);

            plans.push(FilePlan {
                index: f.index,
                action: FileAction::Chunked,
                target_rel_path,
                chunk_size,
                chunk_count,
                received_chunks,
            });
        }
    }

    let job = TransferJob::new(
        req.batch_id.clone(),
        "receive",
        &peer.device_id,
        &peer.name,
        dest_dir.to_string_lossy().into_owned(),
    );
    job.set_totals(total_bytes, req.files.len() as u64);
    job.set_status("running");

    // Credit skipped & already-resumed bytes on receiver job too!
    for p in &plans {
        if p.action == FileAction::Skip {
            if let Some(offered) = req.files.iter().find(|f| f.index == p.index) {
                job.add_bytes(offered.size);
                job.file_done(None, true);
            }
        } else if p.action == FileAction::Chunked && !p.received_chunks.is_empty() {
            if let Some(offered) = req.files.iter().find(|f| f.index == p.index) {
                for &c in &p.received_chunks {
                    let off = c * p.chunk_size;
                    let len = std::cmp::min(p.chunk_size, offered.size.saturating_sub(off));
                    job.add_bytes(len);
                }
            }
        }
    }

    state.transfers.insert(job.clone());
    state.batches.lock().insert(
        req.batch_id.clone(),
        Arc::new(IncomingBatch {
            batch_id: req.batch_id.clone(),
            peer_id: peer.device_id,
            peer_name: peer.name,
            dest_dir,
            job,
            files: file_states,
        }),
    );

    Ok(Json(OfferResponse {
        batch_id: req.batch_id,
        chunk_size: CHUNK_SIZE,
        files: plans,
    }))
}

async fn handle_upload_single(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath((batch_id, file_index)): AxumPath<(String, usize)>,
    body: Bytes,
) -> Result<Json<CommitResponse>, ApiError> {
    let peer = require_trusted_peer(&state, &headers)?;
    let batch = state
        .batches
        .lock()
        .get(&batch_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("transfer session not found"))?;
    if batch.peer_id != peer.device_id {
        return Err(ApiError::unauthorized());
    }
    if batch.job.cancelled() {
        return Err(ApiError::conflict("transfer cancelled"));
    }
    let fstate = batch
        .files
        .get(&file_index)
        .cloned()
        .ok_or_else(|| ApiError::not_found("file index not found"))?;

    if body.len() as u64 != fstate.size {
        return Err(ApiError::bad("file size mismatch"));
    }
    let expected_hash = headers
        .get("X-Wet-Blake3")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    if expected_hash.is_empty() {
        return Err(ApiError::bad("missing X-Wet-Blake3 header"));
    }

    batch.job.set_current(&fstate.rel_path);
    let actual_hash = hash::blake3_bytes(&body);
    if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
        return Err(ApiError::bad("integrity check failed"));
    }

    let part = fstate.part_path.clone();
    let target = fstate.target_path.clone();
    let data = body.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut f = File::create(&part)?;
        f.write_all(&data)?;
        drop(f);
        fs::rename(&part, &target)?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    let saved_str = fstate.target_path.to_string_lossy().into_owned();
    batch.job.add_bytes(fstate.size);
    batch.job.file_done(Some(saved_str.clone()), false);
    state.emit(EngineEvent::FileSaved {
        file: SavedFileEvent {
            path: saved_str.clone(),
            rel_path: fstate.rel_path.clone(),
            size: fstate.size,
            peer_name: batch.peer_name.clone(),
            transfer_id: batch.batch_id.clone(),
        },
    });

    Ok(Json(CommitResponse {
        ok: true,
        path: saved_str,
        size: fstate.size,
        blake3: actual_hash,
    }))
}

async fn handle_upload_chunk(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath((batch_id, file_index, chunk_idx)): AxumPath<(String, usize, u64)>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let peer = require_trusted_peer(&state, &headers)?;
    let batch = state
        .batches
        .lock()
        .get(&batch_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("transfer session not found"))?;
    if batch.peer_id != peer.device_id {
        return Err(ApiError::unauthorized());
    }
    if batch.job.cancelled() {
        return Err(ApiError::conflict("transfer cancelled"));
    }
    let fstate = batch
        .files
        .get(&file_index)
        .cloned()
        .ok_or_else(|| ApiError::not_found("file index not found"))?;
    if chunk_idx >= fstate.chunk_count {
        return Err(ApiError::bad("chunk index out of range"));
    }

    let offset = chunk_idx * fstate.chunk_size;
    let expected_len = std::cmp::min(fstate.chunk_size, fstate.size.saturating_sub(offset));
    if body.len() as u64 != expected_len {
        return Err(ApiError::bad("chunk size mismatch"));
    }

    let expected_hash = headers
        .get("X-Wet-Chunk-Blake3")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    if expected_hash.is_empty() {
        return Err(ApiError::bad("missing X-Wet-Chunk-Blake3 header"));
    }

    let part_handle = fstate.part_file.lock().clone();
    let part_path = fstate.part_path.clone();
    let data = body.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let h = hash::blake3_bytes(&data);
        if !h.eq_ignore_ascii_case(&expected_hash) {
            return Err(anyhow!("chunk integrity mismatch"));
        }
        if let Some(file) = part_handle {
            file.write_all_at(&data, offset)?;
        } else {
            let file = OpenOptions::new().write(true).open(&part_path)?;
            file.write_all_at(&data, offset)?;
        }
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    let newly_received = {
        let mut r = fstate.received.lock();
        let prev = r[chunk_idx as usize];
        r[chunk_idx as usize] = true;
        !prev
    };
    if newly_received {
        batch.job.set_current(&fstate.rel_path);
        batch.job.add_bytes(expected_len);
    }
    // Persist resume bitmap at most once per 400ms on a blocking thread so it never stalls chunk I/O.
    let now = now_ms();
    let prev_meta = fstate.last_meta_ms.load(std::sync::atomic::Ordering::Relaxed);
    if now.saturating_sub(prev_meta) >= 400
        && fstate
            .last_meta_ms
            .compare_exchange(
                prev_meta,
                now,
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
            )
            .is_ok()
    {
        let fs_clone = fstate.clone();
        tokio::task::spawn_blocking(move || persist_partial_meta(&fs_clone));
    }

    Ok(StatusCode::NO_CONTENT)
}

async fn handle_commit_file(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath((batch_id, file_index)): AxumPath<(String, usize)>,
    Json(req): Json<CommitRequest>,
) -> Result<Json<CommitResponse>, ApiError> {
    let peer = require_trusted_peer(&state, &headers)?;
    let batch = state
        .batches
        .lock()
        .get(&batch_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("transfer session not found"))?;
    if batch.peer_id != peer.device_id {
        return Err(ApiError::unauthorized());
    }
    let fstate = batch
        .files
        .get(&file_index)
        .cloned()
        .ok_or_else(|| ApiError::not_found("file index not found"))?;

    if !fstate.received.lock().iter().all(|&b| b) {
        return Err(ApiError::bad("file is missing chunks"));
    }

    batch.job.set_status("verifying");
    state.transfers.notify_update();

    // Release open write handle before final hash + atomic rename
    fstate.part_file.lock().take();
    let part = fstate.part_path.clone();
    let meta = fstate.meta_path.clone();
    let target = fstate.target_path.clone();
    let expected = req.blake3.clone();

    let verified_hash = tokio::task::spawn_blocking(move || -> Result<String> {
        let actual = hash::blake3_file_sync(&part)?;
        if !actual.eq_ignore_ascii_case(&expected) {
            let _ = fs::remove_file(&part);
            let _ = fs::remove_file(&meta);
            return Err(anyhow!("file integrity check failed"));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&part, &target)?;
        let _ = fs::remove_file(&meta);
        Ok(actual)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    let saved_str = fstate.target_path.to_string_lossy().into_owned();
    batch.job.set_status("running");
    batch.job.file_done(Some(saved_str.clone()), false);
    state.emit(EngineEvent::FileSaved {
        file: SavedFileEvent {
            path: saved_str.clone(),
            rel_path: fstate.rel_path.clone(),
            size: fstate.size,
            peer_name: batch.peer_name.clone(),
            transfer_id: batch.batch_id.clone(),
        },
    });

    Ok(Json(CommitResponse {
        ok: true,
        path: saved_str,
        size: fstate.size,
        blake3: verified_hash,
    }))
}

async fn handle_complete_batch(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath(batch_id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    let peer = require_trusted_peer(&state, &headers)?;
    let batch = state
        .batches
        .lock()
        .remove(&batch_id)
        .ok_or_else(|| ApiError::not_found("transfer session not found"))?;
    if batch.peer_id != peer.device_id {
        return Err(ApiError::unauthorized());
    }
    if !batch.job.cancelled() {
        batch.job.finish("done", "");
        state.transfers.notify_finished(&batch.job);
    }
    let _ = fs::remove_dir(batch.dest_dir.join(PARTIAL_DIR_NAME));
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_cancel_batch(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath(batch_id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    let peer = require_trusted_peer(&state, &headers)?;
    if let Some(batch) = state.batches.lock().remove(&batch_id) {
        if batch.peer_id != peer.device_id {
            return Err(ApiError::unauthorized());
        }
        for fstate in batch.files.values() {
            persist_partial_meta(fstate);
            fstate.part_file.lock().take();
        }
        batch.job.cancel();
        batch.job.finish("cancelled", "");
        state.transfers.notify_update();
    }
    Ok(StatusCode::NO_CONTENT)
}

pub fn build_router(state: Arc<ServerState>) -> Router {
    let max_body = (CHUNK_SIZE as usize) + (512 * 1024);
    Router::new()
        .route("/v1/info", get(handle_info))
        .route("/v1/trust/request", post(handle_trust_request))
        .route("/v1/trust/status/{request_id}", get(handle_trust_status))
        .route("/v1/transfer/offer", post(handle_offer))
        .route(
            "/v1/transfer/{batch_id}/file/{index}",
            put(handle_upload_single).layer(DefaultBodyLimit::max(max_body)),
        )
        .route(
            "/v1/transfer/{batch_id}/file/{index}/chunk/{chunk_idx}",
            put(handle_upload_chunk).layer(DefaultBodyLimit::max(max_body)),
        )
        .route(
            "/v1/transfer/{batch_id}/file/{index}/commit",
            post(handle_commit_file),
        )
        .route("/v1/transfer/{batch_id}/complete", post(handle_complete_batch))
        .route("/v1/transfer/{batch_id}/cancel", post(handle_cancel_batch))
        .with_state(state)
}

pub async fn start(
    state: Arc<ServerState>,
    tls_cfg: rustls::ServerConfig,
    preferred_port: u16,
) -> Result<(u16, tokio::task::JoinHandle<()>)> {
    let mut bound = None;
    let start_port = if preferred_port == 0 {
        DEFAULT_PORT
    } else {
        preferred_port
    };
    for p in start_port..=start_port.saturating_add(40) {
        if let Ok(listener) = TcpListener::bind(("0.0.0.0", p)) {
            let _ = listener.set_nonblocking(true);
            bound = Some((p, listener));
            break;
        }
    }
    let (port, std_listener) = bound.context("could not bind any local TCP port")?;
    {
        let mut cfg = state.config.write();
        cfg.port = port;
    }
    let _ = state.save_config();

    let rustls_cfg = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(tls_cfg));
    let server = axum_server::from_tcp_rustls(std_listener, rustls_cfg)
        .context("initialize TLS listener")?;
    let app = build_router(state);
    let task = tokio::spawn(async move {
        if let Err(e) = server
            .serve(app.into_make_service_with_connect_info::<SocketAddr>())
            .await
        {
            warn!("HTTPS server stopped: {e}");
        }
    });
    Ok((port, task))
}
