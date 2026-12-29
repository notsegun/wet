use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u8 = 3;
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_PORT: u16 = 48300;
pub const DISCOVERY_PORT: u16 = 48321;
/// Files <= 4 MiB are sent as a single streamed chunk on the binary TLS data plane.
pub const SINGLE_SHOT_MAX: u64 = 4 * 1024 * 1024;
/// 4 MiB chunk size gives optimal parallelism across 4-6 raw TLS streams,
/// tiny memory footprint (~2 MiB total), and fast resume granularity.
pub const CHUNK_SIZE: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub v: u8,
    pub app: String,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub port: u16,
    pub cert_fp: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub version: String,
    pub addr: String,
    pub port: u16,
    pub trusted: bool,
    pub preferred: bool,
    pub online: bool,
    pub last_seen_ms: u64,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustPromptView {
    pub request_id: String,
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub code: String,
    pub incoming: bool,
    pub approved: bool,
    pub created_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferView {
    pub id: String,
    /// "send" or "receive"
    pub direction: String,
    pub peer_id: String,
    pub peer_name: String,
    /// "waiting_trust" | "preparing" | "running" | "verifying" | "done" | "cancelled" | "error"
    pub status: String,
    pub bytes_done: u64,
    pub total_bytes: u64,
    pub files_done: u64,
    pub total_files: u64,
    pub skipped_files: u64,
    pub current_file: String,
    pub speed_bps: u64,
    #[serde(default)]
    pub avg_speed_bps: u64,
    #[serde(default)]
    pub max_speed_bps: u64,
    #[serde(default)]
    pub min_speed_bps: u64,
    #[serde(default)]
    pub duration_ms: u64,
    pub eta_secs: u64,
    pub destination_dir: String,
    #[serde(default)]
    pub saved_paths: Vec<String>,
    pub error: String,
    pub started_ms: u64,
    pub ended_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedFileEvent {
    pub path: String,
    pub rel_path: String,
    pub size: u64,
    pub peer_name: String,
    pub transfer_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub destination_dir: String,
    #[serde(default = "default_true")]
    pub close_to_background: bool,
    #[serde(default)]
    pub launch_at_login: bool,
    #[serde(default = "default_true")]
    pub notify_transfers: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub onboarding_done: bool,
    /// "system" | "light" | "dark"
    #[serde(default = "default_theme")]
    pub theme: String,
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "system".into()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            destination_dir: dirs::download_dir()
                .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            close_to_background: true,
            launch_at_login: false,
            notify_transfers: true,
            auto_check_updates: true,
            onboarding_done: false,
            theme: default_theme(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SettingsPatch {
    pub device_name: Option<String>,
    pub destination_dir: Option<String>,
    pub preferred_device_id: Option<String>,
    pub clear_preferred_device: Option<bool>,
    pub close_to_background: Option<bool>,
    pub launch_at_login: Option<bool>,
    pub notify_transfers: Option<bool>,
    pub auto_check_updates: Option<bool>,
    pub onboarding_done: Option<bool>,
    pub theme: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineSnapshot {
    pub running: bool,
    pub version: String,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub port: u16,
    pub address: String,
    pub fingerprint: String,
    pub destination_dir: String,
    pub preferred_device_id: Option<String>,
    pub devices: Vec<DeviceView>,
    pub trust_prompts: Vec<TrustPromptView>,
    pub transfers: Vec<TransferView>,
    pub settings: Settings,
    pub active_transfers: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineEvent {
    StateChanged,
    TrustRequested { prompt: TrustPromptView },
    FileSaved { file: SavedFileEvent },
    TransferFinished { transfer: TransferView },
}

// ── Wire protocol DTOs ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustRequest {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub port: u16,
    pub cert_fp: String,
    pub nonce_a: String,
    /// Token the responder can immediately use to push files back to the initiator
    /// once approved (mutual one-time trust).
    pub reverse_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustResponse {
    pub request_id: String,
    pub nonce_b: String,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustStatusResponse {
    /// "pending" | "approved" | "declined" | "expired"
    pub state: String,
    pub token: Option<String>,
    pub device_name: Option<String>,
    pub cert_fp: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferedFile {
    pub index: usize,
    pub rel_path: String,
    pub size: u64,
    pub quick_sig: String,
    /// Present for small files (<= SINGLE_SHOT_MAX) so receiver can skip identical
    /// files in the offer response without extra round trips.
    #[serde(default)]
    pub blake3: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferRequest {
    pub batch_id: String,
    #[serde(default)]
    pub directories: Vec<String>,
    pub files: Vec<OfferedFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileAction {
    Skip,
    Single,
    Chunked,
    Stream,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePlan {
    pub index: usize,
    pub action: FileAction,
    pub target_rel_path: String,
    pub chunk_size: u64,
    pub chunk_count: u64,
    #[serde(default)]
    pub received_chunks: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferResponse {
    pub batch_id: String,
    #[serde(default)]
    pub data_port: u16,
    pub chunk_size: u64,
    pub files: Vec<FilePlan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileCommit {
    pub index: usize,
    pub merkle_blake3: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitBatchRequest {
    pub files: Vec<FileCommit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitRequest {
    pub blake3: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitResponse {
    pub ok: bool,
    pub path: String,
    pub size: u64,
    pub blake3: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: String,
}
