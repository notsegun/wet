use anyhow::{anyhow, Context, Result};
use flate2::read::GzDecoder;
use futures::StreamExt;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tar::Archive;
use tokio::io::AsyncWriteExt;
use tokio::sync::broadcast;
use tracing::{info, warn};

pub const DEFAULT_LINUX_MANIFEST_URL: &str = "https://wet.ntsn.run/releases/linux/latest.json";
pub const FALLBACK_RELEASES_URL: &str = "https://wet.ntsn.run/api/releases/latest";
pub const DEFAULT_RELEASE_HISTORY_URL: &str = "https://github.com/notsegun/wet/releases";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    ReadyToInstall,
    Installing,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateErrorContext {
    Check,
    Download,
    Install,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxRelease {
    pub version: String,
    pub filename: String,
    pub download_url: String,
    pub sha256: Option<String>,
    pub size_bytes: u64,
    pub published_at: Option<String>,
    pub release_notes: Option<String>,
    pub release_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UpdateState {
    pub phase: UpdatePhase,
    pub current_version: String,
    pub release: Option<LinuxRelease>,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub error: Option<String>,
    pub error_context: Option<UpdateErrorContext>,
    pub staged_bundle_dir: Option<PathBuf>,
    pub not_applied_version: Option<String>,
    pub just_updated_from: Option<String>,
    pub dismissed_version: Option<String>,
    pub last_checked_ms: Option<u64>,
}

impl UpdateState {
    pub fn download_fraction(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.bytes_downloaded as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
    }

    pub fn download_percent(&self) -> u32 {
        (self.download_fraction() * 100.0).round() as u32
    }

    pub fn should_show_banner(&self) -> bool {
        match self.phase {
            UpdatePhase::Downloading | UpdatePhase::ReadyToInstall | UpdatePhase::Installing => true,
            UpdatePhase::Available => {
                let ver = self.release.as_ref().map(|r| r.version.as_str());
                ver.is_some() && self.dismissed_version.as_deref() != ver
            }
            UpdatePhase::Error => matches!(
                self.error_context,
                Some(UpdateErrorContext::Download | UpdateErrorContext::Install)
            ),
            _ => false,
        }
    }

    pub fn should_show_header_badge(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::Available
                | UpdatePhase::Downloading
                | UpdatePhase::ReadyToInstall
                | UpdatePhase::Installing
        ) || (self.phase == UpdatePhase::Error
            && matches!(
                self.error_context,
                Some(UpdateErrorContext::Download | UpdateErrorContext::Install)
            ))
            || self.not_applied_version.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingInstallMarker {
    target_version: String,
    previous_version: String,
    written_at_ms: u64,
}

#[derive(Debug, Deserialize)]
struct DirectLinuxManifest {
    version: String,
    filename: Option<String>,
    download_url: String,
    sha256: Option<String>,
    size_bytes: Option<u64>,
    published_at: Option<String>,
    release_notes: Option<String>,
    release_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CombinedReleasesManifest {
    version: String,
    published_at: Option<String>,
    notes: Option<String>,
    release_url: Option<String>,
    assets: CombinedAssets,
}

#[derive(Debug, Deserialize)]
struct CombinedAssets {
    linux: CombinedLinuxAsset,
}

#[derive(Debug, Deserialize)]
struct CombinedLinuxAsset {
    filename: Option<String>,
    url: String,
    size: Option<u64>,
    sha256: Option<String>,
}

pub struct DesktopUpdater {
    state: RwLock<UpdateState>,
    events: broadcast::Sender<UpdateState>,
    cancel_flag: AtomicBool,
    cache_dir: PathBuf,
    manifest_url: String,
    fallback_manifest_url: Option<String>,
    http: reqwest::Client,
}

impl DesktopUpdater {
    pub fn new(current_version: impl Into<String>) -> Arc<Self> {
        let cache_dir = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("wet")
            .join("updates");
        Self::with_urls(
            current_version,
            cache_dir,
            DEFAULT_LINUX_MANIFEST_URL,
            Some(FALLBACK_RELEASES_URL.to_string()),
        )
    }

    pub fn with_urls(
        current_version: impl Into<String>,
        cache_dir: PathBuf,
        manifest_url: impl Into<String>,
        fallback_manifest_url: Option<String>,
    ) -> Arc<Self> {
        let current_version = current_version.into();
        let (just_updated_from, not_applied_version) =
            consume_install_marker(&cache_dir, &current_version);
        let initial = UpdateState {
            phase: UpdatePhase::Idle,
            current_version,
            release: None,
            bytes_downloaded: 0,
            total_bytes: 0,
            error: None,
            error_context: None,
            staged_bundle_dir: None,
            not_applied_version,
            just_updated_from,
            dismissed_version: None,
            last_checked_ms: None,
        };
        let (events, _) = broadcast::channel(64);
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(300))
            .user_agent(format!("wet-desktop/{}", initial.current_version))
            .build()
            .expect("reqwest client");
        Arc::new(Self {
            state: RwLock::new(initial),
            events,
            cancel_flag: AtomicBool::new(false),
            cache_dir,
            manifest_url: manifest_url.into(),
            fallback_manifest_url,
            http,
        })
    }

    pub fn state(&self) -> UpdateState {
        self.state.read().clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<UpdateState> {
        self.events.subscribe()
    }

    fn update_state(&self, f: impl FnOnce(&mut UpdateState)) -> UpdateState {
        let next = {
            let mut guard = self.state.write();
            f(&mut guard);
            guard.clone()
        };
        let _ = self.events.send(next.clone());
        next
    }

    pub fn take_just_updated_from(&self) -> Option<String> {
        let mut guard = self.state.write();
        guard.just_updated_from.take()
    }

    pub fn dismiss_banner(&self) {
        self.update_state(|s| {
            if let Some(rel) = &s.release {
                s.dismissed_version = Some(rel.version.clone());
            }
        });
    }

    pub fn reopen_banner(&self) {
        self.update_state(|s| {
            s.dismissed_version = None;
        });
    }

    pub fn cancel_download(&self) {
        self.cancel_flag.store(true, AtomicOrdering::SeqCst);
    }

    pub async fn check_now(&self, silent: bool) -> Result<UpdateState> {
        {
            let s = self.state.read();
            if matches!(
                s.phase,
                UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing
            ) {
                return Ok(s.clone());
            }
        }

        if !silent {
            self.update_state(|s| {
                s.phase = UpdatePhase::Checking;
                s.error = None;
                s.error_context = None;
            });
        }

        let current_version = self.state.read().current_version.clone();
        match self.fetch_manifest().await {
            Ok(release) => {
                let checked_ms = now_ms();
                if is_newer_version(&current_version, &release.version) {
                    let cached_staged = self.find_verified_staged_bundle(&release);
                    let next = self.update_state(|s| {
                        s.last_checked_ms = Some(checked_ms);
                        s.error = None;
                        s.error_context = None;
                        s.total_bytes = release.size_bytes;
                        if let Some(staged_dir) = cached_staged {
                            s.phase = UpdatePhase::ReadyToInstall;
                            s.bytes_downloaded = release.size_bytes;
                            s.staged_bundle_dir = Some(staged_dir);
                        } else {
                            s.phase = UpdatePhase::Available;
                            s.bytes_downloaded = 0;
                            s.staged_bundle_dir = None;
                        }
                        if !silent {
                            s.dismissed_version = None;
                        }
                        s.release = Some(release);
                    });
                    Ok(next)
                } else {
                    let next = self.update_state(|s| {
                        s.last_checked_ms = Some(checked_ms);
                        s.phase = UpdatePhase::UpToDate;
                        s.release = None;
                        s.staged_bundle_dir = None;
                        s.bytes_downloaded = 0;
                        s.total_bytes = 0;
                        s.error = None;
                        s.error_context = None;
                        s.not_applied_version = None;
                    });
                    Ok(next)
                }
            }
            Err(err) => {
                if silent {
                    warn!("background update check failed: {err:#}");
                    return Err(err);
                }
                let msg = format!("{err}");
                self.update_state(|s| {
                    s.phase = UpdatePhase::Error;
                    s.error = Some(msg);
                    s.error_context = Some(UpdateErrorContext::Check);
                });
                Err(err)
            }
        }
    }

    pub async fn download_update(&self) -> Result<PathBuf> {
        let release = {
            let s = self.state.read();
            if s.phase == UpdatePhase::Downloading || s.phase == UpdatePhase::Installing {
                return Err(anyhow!("update is already in progress"));
            }
            s.release
                .clone()
                .ok_or_else(|| anyhow!("no update available"))?
        };

        self.cancel_flag.store(false, AtomicOrdering::SeqCst);
        fs::create_dir_all(&self.cache_dir).context("create update cache directory")?;

        let safe_ver = sanitize_version(&release.version);
        let tarball_path = self.cache_dir.join(format!("wet-{safe_ver}.tar.gz"));
        let part_path = self.cache_dir.join(format!("wet-{safe_ver}.tar.gz.part"));
        let staged_dir = self.cache_dir.join(format!("staged-{safe_ver}"));

        // Reuse verified staged bundle if already present.
        if let Some(existing) = self.find_verified_staged_bundle(&release) {
            self.update_state(|s| {
                s.phase = UpdatePhase::ReadyToInstall;
                s.bytes_downloaded = release.size_bytes;
                s.total_bytes = release.size_bytes;
                s.staged_bundle_dir = Some(existing.clone());
                s.error = None;
                s.error_context = None;
                s.dismissed_version = None;
            });
            return Ok(existing);
        }

        self.update_state(|s| {
            s.phase = UpdatePhase::Downloading;
            s.bytes_downloaded = 0;
            s.total_bytes = release.size_bytes;
            s.error = None;
            s.error_context = None;
            s.dismissed_version = None;
        });

        let expected_sha = release
            .sha256
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let result: Result<PathBuf> = async {
            // Check if tarball itself is already cached & verified before hitting network.
            let need_download = if tarball_path.is_file() && tarball_path.metadata()?.len() > 0 {
                match expected_sha.as_deref() {
                    Some(exp) => sha256_file(&tarball_path)? != exp,
                    None => false,
                }
            } else {
                true
            };

            if need_download {
                let _ = fs::remove_file(&part_path);
                let resp = self
                    .http
                    .get(&release.download_url)
                    .header("Cache-Control", "no-cache")
                    .send()
                    .await
                    .context("could not connect to download update")?;
                let status = resp.status();
                if !status.is_success() {
                    return Err(anyhow!("download failed (http {})", status.as_u16()));
                }
                let total = resp.content_length().unwrap_or(release.size_bytes);
                self.update_state(|s| {
                    s.total_bytes = total;
                    s.bytes_downloaded = 0;
                });

                let mut file = tokio::fs::File::create(&part_path)
                    .await
                    .context("create temporary update file")?;
                let mut stream = resp.bytes_stream();
                let mut hasher = Sha256::new();
                let mut written: u64 = 0;
                let mut last_emit = Instant::now();

                while let Some(chunk) = stream.next().await {
                    if self.cancel_flag.load(AtomicOrdering::SeqCst) {
                        drop(file);
                        let _ = fs::remove_file(&part_path);
                        return Err(anyhow!("download cancelled"));
                    }
                    let bytes = chunk.context("interrupted while downloading update")?;
                    file.write_all(&bytes)
                        .await
                        .context("write downloaded update bytes")?;
                    hasher.update(&bytes);
                    written += bytes.len() as u64;

                    if last_emit.elapsed() >= Duration::from_millis(100) {
                        last_emit = Instant::now();
                        self.update_state(|s| {
                            s.bytes_downloaded = written;
                            if total > 0 {
                                s.total_bytes = total;
                            }
                        });
                    }
                }
                file.flush().await.context("flush update file")?;
                drop(file);

                if written == 0 {
                    let _ = fs::remove_file(&part_path);
                    return Err(anyhow!("downloaded update file was empty"));
                }

                let actual_sha = hex::encode(hasher.finalize());
                if let Some(exp) = expected_sha.as_deref() {
                    if actual_sha != exp {
                        let _ = fs::remove_file(&part_path);
                        return Err(anyhow!(
                            "update verification failed (checksum mismatch)"
                        ));
                    }
                }

                if tarball_path.exists() {
                    let _ = fs::remove_file(&tarball_path);
                }
                fs::rename(&part_path, &tarball_path).context("finalize update tarball")?;
            }

            // Extract tarball into staged directory safely on a blocking worker thread.
            let tb = tarball_path.clone();
            let sd = staged_dir.clone();
            let bundle_dir = tokio::task::spawn_blocking(move || extract_linux_bundle(&tb, &sd))
                .await
                .context("extract task failed")??;

            // Remove older cached update files to keep disk usage tiny.
            cleanup_old_cache(&self.cache_dir, &safe_ver);

            Ok(bundle_dir)
        }
        .await;

        match result {
            Ok(bundle_dir) => {
                let final_size = tarball_path
                    .metadata()
                    .map(|m| m.len())
                    .unwrap_or(release.size_bytes);
                self.update_state(|s| {
                    s.phase = UpdatePhase::ReadyToInstall;
                    s.bytes_downloaded = final_size;
                    s.total_bytes = final_size;
                    s.staged_bundle_dir = Some(bundle_dir.clone());
                    s.error = None;
                    s.error_context = None;
                });
                info!("wet update {} verified and staged at {}", release.version, bundle_dir.display());
                Ok(bundle_dir)
            }
            Err(err) => {
                let _ = fs::remove_file(&part_path);
                let msg = format!("{err}");
                let cancelled = msg.to_ascii_lowercase().contains("cancel");
                self.update_state(|s| {
                    s.bytes_downloaded = 0;
                    if cancelled {
                        s.phase = UpdatePhase::Available;
                        s.error = None;
                        s.error_context = None;
                    } else {
                        s.phase = UpdatePhase::Error;
                        s.error = Some(msg);
                        s.error_context = Some(UpdateErrorContext::Download);
                    }
                });
                Err(err)
            }
        }
    }

    /// Atomically replaces the installed `wet` binary (and ~/.local desktop assets when applicable)
    /// from the verified staged bundle. Returns the path to exec() to restart into the new version.
    pub fn install_staged(&self, target_exe: Option<PathBuf>) -> Result<PathBuf> {
        let (release, bundle_dir, prev_version) = {
            let s = self.state.read();
            let rel = s
                .release
                .clone()
                .ok_or_else(|| anyhow!("no staged update release"))?;
            let dir = s
                .staged_bundle_dir
                .clone()
                .ok_or_else(|| anyhow!("update has not been downloaded yet"))?;
            (rel, dir, s.current_version.clone())
        };

        self.update_state(|s| {
            s.phase = UpdatePhase::Installing;
            s.error = None;
            s.error_context = None;
        });

        let result: Result<PathBuf> = (|| {
            let staged_bin = bundle_dir.join("wet");
            if !staged_bin.is_file() {
                return Err(anyhow!("staged binary is missing"));
            }

            let exe_path = match target_exe {
                Some(p) => p,
                None => resolve_current_exe()?,
            };
            let exe_dir = exe_path
                .parent()
                .ok_or_else(|| anyhow!("invalid executable path"))?;
            fs::create_dir_all(exe_dir).context("ensure binary directory exists")?;

            // Write new binary into a sibling temp file in the same directory so rename() is atomic.
            let tmp_bin = exe_dir.join(format!(".wet.update.{}", std::process::id()));
            fs::copy(&staged_bin, &tmp_bin)
                .with_context(|| format!("could not write update into {}", exe_dir.display()))?;
            fs::set_permissions(&tmp_bin, fs::Permissions::from_mode(0o755))
                .context("set executable permission on updated binary")?;

            // Record marker before atomic swap so next launch can verify or report failure.
            write_install_marker(&self.cache_dir, &release.version, &prev_version);

            if let Err(err) = fs::rename(&tmp_bin, &exe_path) {
                let _ = fs::remove_file(&tmp_bin);
                return Err(err).with_context(|| {
                    format!(
                        "cannot replace {} (check write permissions)",
                        exe_path.display()
                    )
                });
            }

            // Refresh desktop entry, icons, and fonts when installed in user-local ~/.local/bin.
            refresh_user_desktop_assets(&bundle_dir, &exe_path);

            Ok(exe_path)
        })();

        if let Err(err) = &result {
            let msg = format!("{err}");
            self.update_state(|s| {
                s.phase = UpdatePhase::Error;
                s.error = Some(msg);
                s.error_context = Some(UpdateErrorContext::Install);
            });
        }
        result
    }

    fn find_verified_staged_bundle(&self, release: &LinuxRelease) -> Option<PathBuf> {
        let safe_ver = sanitize_version(&release.version);
        let tarball_path = self.cache_dir.join(format!("wet-{safe_ver}.tar.gz"));
        let staged_root = self.cache_dir.join(format!("staged-{safe_ver}"));
        let bundle_dir = find_bundle_dir(&staged_root)?;
        if !bundle_dir.join("wet").is_file() {
            return None;
        }
        if let Some(exp) = release
            .sha256
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        {
            if !tarball_path.is_file() {
                return None;
            }
            if sha256_file(&tarball_path).ok().as_deref() != Some(exp.as_str()) {
                return None;
            }
        }
        Some(bundle_dir)
    }

    async fn fetch_manifest(&self) -> Result<LinuxRelease> {
        match self.fetch_manifest_from(&self.manifest_url).await {
            Ok(rel) => Ok(rel),
            Err(primary_err) => {
                if let Some(fallback) = &self.fallback_manifest_url {
                    self.fetch_manifest_from(fallback)
                        .await
                        .map_err(|_| primary_err)
                } else {
                    Err(primary_err)
                }
            }
        }
    }

    async fn fetch_manifest_from(&self, url: &str) -> Result<LinuxRelease> {
        let resp = self
            .http
            .get(url)
            .header("Accept", "application/json")
            .header("Cache-Control", "no-cache")
            .send()
            .await
            .context("could not reach update server")?;
        let status = resp.status();
        if !status.is_success() {
            return Err(anyhow!("update check failed (http {})", status.as_u16()));
        }
        let body = resp.text().await.context("read update manifest")?;
        parse_linux_manifest(&body)
    }
}

pub fn parse_linux_manifest(raw: &str) -> Result<LinuxRelease> {
    if let Ok(direct) = serde_json::from_str::<DirectLinuxManifest>(raw) {
        let version = direct.version.trim().to_string();
        let download_url = direct.download_url.trim().to_string();
        if version.is_empty() || download_url.is_empty() {
            return Err(anyhow!("invalid release manifest"));
        }
        return Ok(LinuxRelease {
            filename: direct
                .filename
                .unwrap_or_else(|| format!("wet-{version}-linux-x86_64.tar.gz")),
            version,
            download_url,
            sha256: direct.sha256.filter(|s| !s.trim().is_empty()),
            size_bytes: direct.size_bytes.unwrap_or(0),
            published_at: direct.published_at,
            release_notes: direct.release_notes.filter(|s| !s.trim().is_empty()),
            release_url: direct.release_url.filter(|s| !s.trim().is_empty()),
        });
    }

    let combined: CombinedReleasesManifest =
        serde_json::from_str(raw).context("invalid update manifest json")?;
    let version = combined.version.trim().to_string();
    let download_url = combined.assets.linux.url.trim().to_string();
    if version.is_empty() || download_url.is_empty() {
        return Err(anyhow!("invalid release manifest"));
    }
    Ok(LinuxRelease {
        filename: combined
            .assets
            .linux
            .filename
            .unwrap_or_else(|| format!("wet-{version}-linux-x86_64.tar.gz")),
        version,
        download_url,
        sha256: combined.assets.linux.sha256.filter(|s| !s.trim().is_empty()),
        size_bytes: combined.assets.linux.size.unwrap_or(0),
        published_at: combined.published_at,
        release_notes: combined.notes.filter(|s| !s.trim().is_empty()),
        release_url: combined.release_url.filter(|s| !s.trim().is_empty()),
    })
}

pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let trimmed = v.trim().strip_prefix('v').unwrap_or(v.trim());
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (parse_semver(a), parse_semver(b)) {
        (Some(pa), Some(pb)) => pa.cmp(&pb),
        _ => a.trim().cmp(b.trim()),
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    compare_versions(candidate, current) == Ordering::Greater
}

fn sanitize_version(v: &str) -> String {
    v.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn extract_linux_bundle(tarball: &Path, staged_root: &Path) -> Result<PathBuf> {
    if staged_root.exists() {
        let _ = fs::remove_dir_all(staged_root);
    }
    fs::create_dir_all(staged_root).context("create staged update directory")?;

    let file = fs::File::open(tarball).context("open update tarball")?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);

    for entry in archive.entries().context("read tarball entries")? {
        let mut entry = entry.context("read tarball entry")?;
        let rel = entry.path().context("tarball entry path")?.into_owned();
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(anyhow!("unsafe path in update archive"));
        }
        let dest = staged_root.join(&rel);
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&dest)?;
        } else if entry.header().entry_type().is_file() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            entry.unpack(&dest).context("unpack update file")?;
        }
    }

    let bundle_dir = find_bundle_dir(staged_root)
        .ok_or_else(|| anyhow!("update archive did not contain a wet binary"))?;
    let bin = bundle_dir.join("wet");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))?;
    Ok(bundle_dir)
}

fn find_bundle_dir(staged_root: &Path) -> Option<PathBuf> {
    if staged_root.join("wet").is_file() {
        return Some(staged_root.to_path_buf());
    }
    let candidate = staged_root.join("wet-linux-x86_64");
    if candidate.join("wet").is_file() {
        return Some(candidate);
    }
    let entries = fs::read_dir(staged_root).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() && p.join("wet").is_file() {
            return Some(p);
        }
    }
    None
}

fn cleanup_old_cache(cache_dir: &Path, keep_ver: &str) {
    let keep_tar = format!("wet-{keep_ver}.tar.gz");
    let keep_stage = format!("staged-{keep_ver}");
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == keep_tar || name == keep_stage || name == "pending-install.json" {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

fn resolve_current_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locate current wet executable")?;
    // If an already-deleted binary is running (Linux appends " (deleted)"), strip it.
    let raw = exe.to_string_lossy();
    if let Some(stripped) = raw.strip_suffix(" (deleted)") {
        return Ok(PathBuf::from(stripped));
    }
    Ok(exe)
}

fn refresh_user_desktop_assets(bundle_dir: &Path, exe_path: &Path) {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let local_bin = home.join(".local").join("bin");
    if exe_path.parent() != Some(local_bin.as_path()) {
        return;
    }
    let Some(data_dir) = dirs::data_local_dir() else {
        return;
    };
    let app_dir = data_dir.join("applications");
    let icon_svg_dir = data_dir.join("icons/hicolor/scalable/apps");
    let icon_png_dir = data_dir.join("icons/hicolor/256x256/apps");
    let font_dir = data_dir.join("fonts/wet");

    let _ = fs::create_dir_all(&app_dir);
    let _ = fs::create_dir_all(&icon_svg_dir);
    let _ = fs::create_dir_all(&icon_png_dir);
    let _ = fs::create_dir_all(&font_dir);

    let copy_if_exists = |src: PathBuf, dst: PathBuf| {
        if src.is_file() {
            let _ = fs::copy(src, dst);
        }
    };
    copy_if_exists(
        bundle_dir.join("run.ntsn.wet.svg"),
        icon_svg_dir.join("run.ntsn.wet.svg"),
    );
    copy_if_exists(
        bundle_dir.join("wet-256.png"),
        icon_png_dir.join("run.ntsn.wet.png"),
    );
    copy_if_exists(
        bundle_dir.join("URWGothic-Book.otf"),
        font_dir.join("URWGothic-Book.otf"),
    );
    copy_if_exists(
        bundle_dir.join("URWGothic-Demi.otf"),
        font_dir.join("URWGothic-Demi.otf"),
    );

    let desktop_src = bundle_dir.join("run.ntsn.wet.desktop");
    if let Ok(content) = fs::read_to_string(&desktop_src) {
        let updated = content.replace(
            "\nExec=wet\n",
            &format!("\nExec={}\n", exe_path.display()),
        );
        let _ = fs::write(app_dir.join("run.ntsn.wet.desktop"), updated);
    }

    let _ = Command::new("update-desktop-database").arg(&app_dir).spawn();
    let _ = Command::new("gtk-update-icon-cache")
        .args(["-f", "-t"])
        .arg(data_dir.join("icons/hicolor"))
        .spawn();
}

fn marker_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("pending-install.json")
}

fn write_install_marker(cache_dir: &Path, target_version: &str, previous_version: &str) {
    let _ = fs::create_dir_all(cache_dir);
    let marker = PendingInstallMarker {
        target_version: target_version.to_string(),
        previous_version: previous_version.to_string(),
        written_at_ms: now_ms(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&marker) {
        let _ = fs::write(marker_path(cache_dir), json);
    }
}

fn consume_install_marker(cache_dir: &Path, current_version: &str) -> (Option<String>, Option<String>) {
    let path = marker_path(cache_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return (None, None);
    };
    let _ = fs::remove_file(&path);
    let Ok(marker) = serde_json::from_str::<PendingInstallMarker>(&raw) else {
        return (None, None);
    };
    // Ignore stale markers older than 24h.
    if now_ms().saturating_sub(marker.written_at_ms) > 24 * 60 * 60 * 1000 {
        return (None, None);
    }
    if compare_versions(current_version, &marker.target_version) != Ordering::Less {
        (Some(marker.previous_version), None)
    } else {
        (None, Some(marker.target_version))
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tempfile::TempDir;

    #[test]
    fn semver_comparison_handles_v_prefix_and_multidigit() {
        assert!(is_newer_version("2.1.0", "2.2.0"));
        assert!(is_newer_version("2.2.0", "2.10.0"));
        assert!(is_newer_version("v2.1.0", "2.1.1"));
        assert!(!is_newer_version("2.2.0", "2.2.0"));
        assert!(!is_newer_version("2.2.0", "2.1.9"));
    }

    #[test]
    fn parses_both_direct_and_combined_manifests() {
        let direct = r#"{
            "version": "2.3.0",
            "filename": "wet-2.3.0-linux-x86_64.tar.gz",
            "download_url": "https://wet.ntsn.run/download/linux?v=2.3.0",
            "sha256": "abc123",
            "size_bytes": 4200000,
            "release_notes": "in-app updater",
            "release_url": "https://github.com/notsegun/wet/releases/tag/v2.3.0"
        }"#;
        let r1 = parse_linux_manifest(direct).unwrap();
        assert_eq!(r1.version, "2.3.0");
        assert_eq!(r1.size_bytes, 4200000);

        let combined = r#"{
            "version": "2.4.0",
            "notes": "combined notes",
            "assets": {
                "linux": {
                    "filename": "wet-2.4.0-linux-x86_64.tar.gz",
                    "url": "https://wet.ntsn.run/download/linux",
                    "size": 5000000,
                    "sha256": "def456"
                }
            }
        }"#;
        let r2 = parse_linux_manifest(combined).unwrap();
        assert_eq!(r2.version, "2.4.0");
        assert_eq!(r2.release_notes.as_deref(), Some("combined notes"));
    }

    fn build_fake_bundle_tarball(binary_contents: &[u8]) -> (Vec<u8>, String) {
        let mut tar_bytes = Vec::new();
        {
            let enc = GzEncoder::new(&mut tar_bytes, Compression::default());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_size(binary_contents.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "wet-linux-x86_64/wet", binary_contents)
                .unwrap();
            builder.finish().unwrap();
        }
        let sha = hex::encode(Sha256::digest(&tar_bytes));
        (tar_bytes, sha)
    }

    #[tokio::test]
    async fn full_check_download_verify_and_atomic_install_flow() {
        let payload = b"#!/bin/sh\necho wet-v2.3.0\n";
        let (tarball, sha) = build_fake_bundle_tarball(payload);
        let size = tarball.len() as u64;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let dl_url = format!("http://{addr}/download/linux");
        let manifest_json = serde_json::json!({
            "version": "2.3.0",
            "filename": "wet-2.3.0-linux-x86_64.tar.gz",
            "download_url": dl_url,
            "sha256": sha,
            "size_bytes": size,
            "release_notes": "test update release"
        })
        .to_string();

        let tb_for_srv = tarball.clone();
        let app = Router::new()
            .route(
                "/releases/linux/latest.json",
                get(move || {
                    let body = manifest_json.clone();
                    async move { body }
                }),
            )
            .route(
                "/download/linux",
                get(move || {
                    let body = tb_for_srv.clone();
                    async move { body }
                }),
            );
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = TempDir::new().unwrap();
        let cache = tmp.path().join("cache");
        let fake_exe = tmp.path().join("bin").join("wet");
        fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
        fs::write(&fake_exe, b"#!/bin/sh\necho wet-v2.2.0\n").unwrap();

        let updater = DesktopUpdater::with_urls(
            "2.2.0",
            cache.clone(),
            format!("http://{addr}/releases/linux/latest.json"),
            None,
        );

        let checked = updater.check_now(false).await.unwrap();
        assert_eq!(checked.phase, UpdatePhase::Available);
        assert_eq!(checked.release.as_ref().unwrap().version, "2.3.0");

        let staged = updater.download_update().await.unwrap();
        assert!(staged.join("wet").is_file());
        assert_eq!(updater.state().phase, UpdatePhase::ReadyToInstall);

        let installed = updater.install_staged(Some(fake_exe.clone())).unwrap();
        assert_eq!(installed, fake_exe);
        assert_eq!(fs::read(&fake_exe).unwrap(), payload);
        assert_eq!(
            fs::metadata(&fake_exe).unwrap().permissions().mode() & 0o111,
            0o111
        );

        // Next launch at 2.3.0 should consume marker and report just_updated_from = 2.2.0.
        let restarted = DesktopUpdater::with_urls(
            "2.3.0",
            cache,
            format!("http://{addr}/releases/linux/latest.json"),
            None,
        );
        assert_eq!(restarted.take_just_updated_from().as_deref(), Some("2.2.0"));
        assert!(restarted.state().not_applied_version.is_none());

        srv.abort();
    }

    #[tokio::test]
    async fn rejects_corrupted_download_checksum() {
        let (tarball, _) = build_fake_bundle_tarball(b"fake");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let manifest_json = serde_json::json!({
            "version": "2.3.0",
            "download_url": format!("http://{addr}/download/linux"),
            "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
            "size_bytes": tarball.len()
        })
        .to_string();

        let app = Router::new()
            .route(
                "/manifest",
                get(move || {
                    let body = manifest_json.clone();
                    async move { body }
                }),
            )
            .route(
                "/download/linux",
                get(move || {
                    let body = tarball.clone();
                    async move { body }
                }),
            );
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = TempDir::new().unwrap();
        let updater = DesktopUpdater::with_urls(
            "2.2.0",
            tmp.path().join("cache"),
            format!("http://{addr}/manifest"),
            None,
        );
        updater.check_now(false).await.unwrap();
        let err = updater.download_update().await.unwrap_err();
        assert!(err.to_string().contains("checksum mismatch"));
        assert_eq!(updater.state().phase, UpdatePhase::Error);
        assert_eq!(
            updater.state().error_context,
            Some(UpdateErrorContext::Download)
        );
        srv.abort();
    }
}
