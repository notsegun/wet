use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

use crate::types::Settings;

pub const CONFIG_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedPeer {
    pub device_id: String,
    pub name: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    pub cert_fp: String,
    /// Bearer token WE present when pushing to this peer.
    pub outgoing_token: String,
    /// Bearer token THIS PEER presents when pushing to us.
    pub incoming_token: String,
    #[serde(default)]
    pub last_addr: String,
    #[serde(default)]
    pub last_port: u16,
    #[serde(default)]
    pub trusted_ms: u64,
}

fn default_platform() -> String {
    "unknown".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_version")]
    pub version: u32,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub port: u16,
    #[serde(default)]
    pub preferred_device_id: Option<String>,
    #[serde(default)]
    pub peers: Vec<TrustedPeer>,
    #[serde(default)]
    pub settings: Settings,
}

fn default_version() -> u32 {
    CONFIG_VERSION
}

impl Config {
    pub fn new(name: String, platform: String, port: u16) -> Self {
        Self {
            version: CONFIG_VERSION,
            device_id: Uuid::new_v4().to_string(),
            device_name: name,
            platform,
            port,
            preferred_device_id: None,
            peers: Vec::new(),
            settings: Settings::default(),
        }
    }

    pub fn peer(&self, device_id: &str) -> Option<&TrustedPeer> {
        self.peers.iter().find(|p| p.device_id == device_id)
    }

    pub fn peer_mut(&mut self, device_id: &str) -> Option<&mut TrustedPeer> {
        self.peers.iter_mut().find(|p| p.device_id == device_id)
    }
}

pub fn default_device_name() -> String {
    if let Ok(name) = std::env::var("WET_DEVICE_NAME") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(name) = fs::read_to_string("/etc/hostname") {
        let trimmed = name.trim();
        if !trimmed.is_empty() && trimmed != "localhost" && trimmed != "localhost.localdomain" {
            return trimmed.to_string();
        }
    }
    if let Ok(name) = std::env::var("HOSTNAME") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "wet device".into()
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub dir: PathBuf,
    pub config_file: PathBuf,
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

impl Paths {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            config_file: dir.join("config.json"),
            cert_file: dir.join("cert.pem"),
            key_file: dir.join("key.pem"),
            dir,
        }
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }
}

pub fn load_or_create(paths: &Paths, name: &str, platform: &str, port: u16) -> Result<Config> {
    paths.ensure()?;
    if paths.config_file.exists() {
        let text = fs::read_to_string(&paths.config_file)?;
        if let Ok(mut cfg) = serde_json::from_str::<Config>(&text) {
            if cfg.device_name.trim().is_empty() {
                cfg.device_name = name.to_string();
            }
            if cfg.platform.is_empty() {
                cfg.platform = platform.to_string();
            }
            if cfg.port == 0 {
                cfg.port = port;
            }
            if cfg.device_id.is_empty() {
                cfg.device_id = Uuid::new_v4().to_string();
            }
            return Ok(cfg);
        }
    }
    let cfg = Config::new(name.to_string(), platform.to_string(), port);
    save(paths, &cfg)?;
    Ok(cfg)
}

pub fn save(paths: &Paths, config: &Config) -> Result<()> {
    paths.ensure()?;
    static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = paths
        .dir
        .join(format!(".config-{}-{}.tmp", std::process::id(), seq));
    let data = serde_json::to_vec_pretty(config)?;
    let write = (|| -> Result<()> {
        let mut f = open_private(&tmp)?;
        f.write_all(&data)?;
        f.sync_all()?;
        fs::rename(&tmp, &paths.config_file)?;
        Ok(())
    })();
    if write.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write
}

pub fn open_private(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

pub fn secure_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
}
