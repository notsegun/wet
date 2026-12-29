use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tracing::info;
use uuid::Uuid;

use crate::client::{self, PeerClient};
use crate::config::{self, Paths, TrustedPeer};
use crate::discovery::{self, DiscoveryHandle, Packet, PeerTable, SeenPeer};
use crate::server::{self, ServerState};
use crate::stream;
use crate::tls;
use crate::transfer::{self, TransferJob, TransferRegistry};
use crate::trust::{compute_code, now_ms, random_hex, random_token, OutgoingTrust, TrustState};
use crate::types::*;

pub struct StartOptions {
    pub data_dir: PathBuf,
    pub device_name: Option<String>,
    pub platform: String,
    pub port: u16,
    pub discovery_port: Option<u16>,
    pub default_destination_dir: Option<PathBuf>,
}

pub struct Engine {
    pub state: Arc<ServerState>,
    discovery: Mutex<Option<DiscoveryHandle>>,
    server_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    data_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    client_cache: Mutex<HashMap<(String, String, u16), PeerClient>>,
    running: AtomicBool,
    rt: tokio::runtime::Handle,
}

impl Engine {
    pub async fn start(opts: StartOptions) -> Result<Arc<Self>> {
        let paths = Paths::new(&opts.data_dir);
        let name = opts
            .device_name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(config::default_device_name);
        let port = if opts.port == 0 {
            DEFAULT_PORT
        } else {
            opts.port
        };

        let is_fresh = !paths.config_file.exists();
        let mut cfg = config::load_or_create(&paths, &name, &opts.platform, port)?;
        if let Some(dir) = &opts.default_destination_dir {
            if is_fresh || !dir_is_writable(&cfg.settings.destination_dir) {
                let _ = std::fs::create_dir_all(dir);
                cfg.settings.destination_dir = dir.to_string_lossy().into_owned();
            }
        }
        config::save(&paths, &cfg)?;

        let cert = tls::load_or_create_cert(&paths)?;
        let peers = PeerTable::new();
        let trust = Arc::new(TrustState::default());
        let (events_tx, _) = broadcast::channel(128);

        let tx_for_transfers = events_tx.clone();
        let transfers = TransferRegistry::new(Arc::new(move |ev| {
            let _ = tx_for_transfers.send(ev);
        }));

        let state = ServerState::new(
            paths,
            cfg.clone(),
            cert.clone(),
            peers.clone(),
            trust,
            transfers,
            events_tx.clone(),
        );

        let tls_cfg = tls::server_config(&cert)?;
        let (bound_port, server_task) = server::start(state.clone(), tls_cfg, cfg.port).await?;
        let stream_tls = tls::server_config_stream(&cert)?;
        let (data_port, data_task) =
            stream::start_listener(state.clone(), stream_tls, bound_port.saturating_add(1)).await?;
        state.cleanup_stale_partials();

        let state_for_hello = state.clone();
        let tx_for_disc = events_tx.clone();
        let disc_port = opts.discovery_port.unwrap_or(DISCOVERY_PORT);
        let discovery = match discovery::spawn(
            peers.clone(),
            cfg.device_id.clone(),
            disc_port,
            move || {
                let c = state_for_hello.config.read();
                Packet::Hello {
                    v: PROTOCOL_VERSION,
                    id: c.device_id.clone(),
                    name: c.device_name.clone(),
                    platform: c.platform.clone(),
                    port: c.port,
                    fp: state_for_hello.cert.fingerprint.clone(),
                    version: APP_VERSION.into(),
                }
            },
            move || {
                let _ = tx_for_disc.send(EngineEvent::StateChanged);
            },
        )
        .await
        {
            Ok(h) => Some(h),
            Err(e) => {
                tracing::warn!("UDP discovery unavailable ({e}); direct connections still work");
                None
            }
        };

        let engine = Arc::new(Self {
            state,
            discovery: Mutex::new(discovery),
            server_task: Mutex::new(Some(server_task)),
            data_task: Mutex::new(Some(data_task)),
            client_cache: Mutex::new(HashMap::new()),
            running: AtomicBool::new(true),
            rt: tokio::runtime::Handle::current(),
        });

        engine.spawn_trusted_reconnect();
        info!(
            "wet {} ready on port {} (stream {}) as {}",
            APP_VERSION, bound_port, data_port, cfg.device_name
        );
        Ok(engine)
    }

    /// Quietly probes known offline trusted peers at their last IP every 12s
    /// so devices still reconnect even on networks that filter UDP multicast.
    fn spawn_trusted_reconnect(self: &Arc<Self>) {
        let state = self.state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(12)).await;
                let offline_peers: Vec<TrustedPeer> = {
                    let cfg = state.config.read();
                    cfg.peers
                        .iter()
                        .filter(|p| !p.last_addr.is_empty() && !state.peers.is_online(&p.device_id))
                        .cloned()
                        .collect()
                };
                for peer in offline_peers {
                    let port = if peer.last_port == 0 {
                        DEFAULT_PORT
                    } else {
                        peer.last_port
                    };
                    if let Ok(client) =
                        PeerClient::new(&peer.cert_fp, &peer.last_addr, port, &peer.outgoing_token)
                    {
                        if let Ok(info) = client.info().await {
                            if info.device_id == peer.device_id {
                                let changed = state.peers.upsert(SeenPeer {
                                    device_id: peer.device_id.clone(),
                                    name: info.device_name,
                                    platform: info.platform,
                                    port: info.port,
                                    addr: peer.last_addr.clone(),
                                    cert_fp: peer.cert_fp.clone(),
                                    version: info.version,
                                    last_seen: std::time::Instant::now(),
                                });
                                if changed {
                                    state.emit(EngineEvent::StateChanged);
                                }
                            }
                        }
                    }
                }
            }
        });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.state.events.subscribe()
    }

    pub fn probe_now(&self) {
        if let Some(d) = self.discovery.lock().as_ref() {
            d.probe_now();
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub async fn shutdown(&self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(d) = self.discovery.lock().take() {
            d.shutdown();
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        if let Some(task) = self.server_task.lock().take() {
            task.abort();
        }
        if let Some(task) = self.data_task.lock().take() {
            task.abort();
        }
    }

    pub fn snapshot(&self) -> EngineSnapshot {
        let cfg = self.state.config.read().clone();
        EngineSnapshot {
            running: self.is_running(),
            version: APP_VERSION.into(),
            device_id: cfg.device_id.clone(),
            device_name: cfg.device_name.clone(),
            platform: cfg.platform.clone(),
            port: cfg.port,
            address: self.state.address(),
            fingerprint: self.state.cert.fingerprint.clone(),
            destination_dir: self.state.destination_dir().to_string_lossy().into_owned(),
            preferred_device_id: cfg.preferred_device_id.clone(),
            devices: self.devices(),
            trust_prompts: self.state.trust.prompt_views(),
            transfers: self.state.transfers.views(),
            settings: cfg.settings,
            active_transfers: self.state.transfers.active_count(),
        }
    }

    pub fn devices(&self) -> Vec<DeviceView> {
        let cfg = self.state.config.read().clone();
        let now = std::time::Instant::now();
        let online = self.state.peers.online();
        let mut out = Vec::new();
        let mut seen_ids = HashSet::new();

        for s in online {
            if s.device_id == cfg.device_id {
                continue;
            }
            seen_ids.insert(s.device_id.clone());
            let trusted = cfg.peer(&s.device_id).is_some();
            let preferred = cfg.preferred_device_id.as_deref() == Some(s.device_id.as_str());
            out.push(DeviceView {
                id: s.device_id,
                name: s.name,
                platform: s.platform,
                version: s.version,
                addr: s.addr,
                port: s.port,
                trusted,
                preferred,
                online: true,
                last_seen_ms: now.duration_since(s.last_seen).as_millis() as u64,
                fingerprint: s.cert_fp,
            });
        }

        for p in &cfg.peers {
            if p.device_id == cfg.device_id || seen_ids.contains(&p.device_id) {
                continue;
            }
            let preferred = cfg.preferred_device_id.as_deref() == Some(p.device_id.as_str());
            out.push(DeviceView {
                id: p.device_id.clone(),
                name: p.name.clone(),
                platform: p.platform.clone(),
                version: String::new(),
                addr: p.last_addr.clone(),
                port: p.last_port,
                trusted: true,
                preferred,
                online: false,
                last_seen_ms: 0,
                fingerprint: p.cert_fp.clone(),
            });
        }

        out.sort_by(|a, b| {
            b.preferred
                .cmp(&a.preferred)
                .then_with(|| b.online.cmp(&a.online))
                .then_with(|| b.trusted.cmp(&a.trusted))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    /// Resolve the best automatic target device for instant drop-to-send:
    /// 1. Preferred device if online
    /// 2. Sole online trusted device if there is exactly one
    pub fn quick_target_device(&self) -> Option<DeviceView> {
        let devs = self.devices();
        if let Some(pref) = devs.iter().find(|d| d.preferred && d.online) {
            return Some(pref.clone());
        }
        let online_trusted: Vec<DeviceView> = devs
            .into_iter()
            .filter(|d| d.trusted && d.online)
            .collect();
        if online_trusted.len() == 1 {
            return online_trusted.into_iter().next();
        }
        None
    }

    /// Directly register/probe a peer by IP & port (useful for automated tests
    /// or networks blocking multicast).
    pub async fn probe_address(&self, addr: &str, port: u16) -> Result<DeviceView> {
        let probe = client::probe(addr, port).await?;
        let cfg = self.state.config.read().clone();
        if probe.info.device_id == cfg.device_id {
            return Err(anyhow!("cannot add this device"));
        }
        self.state.peers.upsert(SeenPeer {
            device_id: probe.info.device_id.clone(),
            name: probe.info.device_name.clone(),
            platform: probe.info.platform.clone(),
            port: probe.port,
            addr: probe.addr.clone(),
            cert_fp: probe.cert_fp.clone(),
            version: probe.info.version.clone(),
            last_seen: std::time::Instant::now(),
        });
        self.state.emit(EngineEvent::StateChanged);
        Ok(DeviceView {
            id: probe.info.device_id.clone(),
            name: probe.info.device_name,
            platform: probe.info.platform,
            version: probe.info.version,
            addr: probe.addr,
            port: probe.port,
            trusted: cfg.peer(&probe.info.device_id).is_some(),
            preferred: cfg.preferred_device_id.as_deref() == Some(probe.info.device_id.as_str()),
            online: true,
            last_seen_ms: 0,
            fingerprint: probe.cert_fp,
        })
    }

    /// Start one-time mutual trust handshake with a discovered device.
    pub async fn request_trust(&self, device_id: &str) -> Result<TrustPromptView> {
        let cfg = self.state.config.read().clone();
        if cfg.peer(device_id).is_some() {
            return Err(anyhow!("device is already trusted"));
        }
        let seen = self
            .state
            .peers
            .get(device_id)
            .ok_or_else(|| anyhow!("device is offline"))?;
        let nonce_a = random_hex(16);
        let reverse_token = random_token();
        let req = TrustRequest {
            device_id: cfg.device_id.clone(),
            name: cfg.device_name.clone(),
            platform: cfg.platform.clone(),
            port: cfg.port,
            cert_fp: self.state.cert.fingerprint.clone(),
            nonce_a: nonce_a.clone(),
            reverse_token: reverse_token.clone(),
        };
        let resp = client::trust_request(&seen.addr, seen.port, &seen.cert_fp, &req).await?;
        let expected_code = compute_code(
            &self.state.cert.fingerprint,
            &seen.cert_fp,
            &nonce_a,
            &resp.nonce_b,
        );
        if expected_code != resp.code {
            return Err(anyhow!("verification code mismatch"));
        }
        let created_ms = now_ms();
        let out = OutgoingTrust {
            request_id: resp.request_id.clone(),
            device_id: seen.device_id.clone(),
            name: seen.name.clone(),
            platform: seen.platform.clone(),
            addr: seen.addr.clone(),
            port: seen.port,
            cert_fp: seen.cert_fp.clone(),
            reverse_token,
            code: expected_code.clone(),
            created_ms,
            approved: false,
        };
        self.state
            .trust
            .outgoing
            .lock()
            .insert(resp.request_id.clone(), out);
        self.state.emit(EngineEvent::StateChanged);

        // Spawn background poller so UI gets notified the instant the peer approves!
        let state = self.state.clone();
        let req_id = resp.request_id.clone();
        tokio::spawn(async move {
            let _ = poll_trust_until_done(state, &req_id).await;
        });

        Ok(TrustPromptView {
            request_id: resp.request_id,
            device_id: seen.device_id,
            name: seen.name,
            platform: seen.platform,
            code: expected_code,
            incoming: false,
            approved: false,
            created_ms,
        })
    }

    /// Approve or decline an incoming one-time trust request.
    /// Approving establishes MUTUAL trust in both directions immediately.
    pub fn respond_trust(&self, request_id: &str, approve: bool) -> Result<()> {
        let incoming = {
            let mut map = self.state.trust.incoming.lock();
            let entry = map
                .get_mut(request_id)
                .ok_or_else(|| anyhow!("trust request expired"))?;
            if !approve {
                entry.state = "declined".into();
                self.state.emit(EngineEvent::StateChanged);
                return Ok(());
            }
            let issued = random_token();
            entry.issued_token = Some(issued);
            entry.state = "approved".into();
            entry.clone()
        };

        let incoming_token = incoming.issued_token.unwrap_or_default();
        save_mutual_peer(
            &self.state,
            TrustedPeer {
                device_id: incoming.device_id.clone(),
                name: incoming.name.clone(),
                platform: incoming.platform.clone(),
                cert_fp: incoming.cert_fp.clone(),
                outgoing_token: incoming.reverse_token,
                incoming_token,
                last_addr: incoming.addr.clone(),
                last_port: incoming.port,
                trusted_ms: now_ms(),
            },
        )?;
        self.state.peers.upsert(SeenPeer {
            device_id: incoming.device_id,
            name: incoming.name,
            platform: incoming.platform,
            port: incoming.port,
            addr: incoming.addr,
            cert_fp: incoming.cert_fp,
            version: String::new(),
            last_seen: std::time::Instant::now(),
        });
        self.state.emit(EngineEvent::StateChanged);
        Ok(())
    }

    pub fn forget_device(&self, device_id: &str) -> Result<()> {
        {
            let mut cfg = self.state.config.write();
            cfg.peers.retain(|p| p.device_id != device_id);
            if cfg.preferred_device_id.as_deref() == Some(device_id) {
                cfg.preferred_device_id = None;
            }
        }
        self.client_cache.lock().clear();
        self.state.save_config()?;
        self.state.emit(EngineEvent::StateChanged);
        Ok(())
    }

    pub fn set_preferred_device(&self, device_id: Option<String>) -> Result<()> {
        {
            let mut cfg = self.state.config.write();
            cfg.preferred_device_id = device_id.filter(|s| !s.trim().is_empty());
        }
        self.state.save_config()?;
        self.state.emit(EngineEvent::StateChanged);
        Ok(())
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> Result<Settings> {
        let mut name_changed = false;
        {
            let mut cfg = self.state.config.write();
            if let Some(name) = patch.device_name {
                let clean = name.trim();
                if !clean.is_empty() {
                    cfg.device_name = clean.chars().take(64).collect();
                    name_changed = true;
                }
            }
            if let Some(dir) = patch.destination_dir {
                if !dir.trim().is_empty() {
                    let _ = std::fs::create_dir_all(&dir);
                    cfg.settings.destination_dir = dir;
                }
            }
            if patch.clear_preferred_device.unwrap_or(false) {
                cfg.preferred_device_id = None;
            } else if let Some(pref) = patch.preferred_device_id {
                cfg.preferred_device_id = if pref.trim().is_empty() {
                    None
                } else {
                    Some(pref)
                };
            }
            if let Some(v) = patch.close_to_background {
                cfg.settings.close_to_background = v;
            }
            if let Some(v) = patch.launch_at_login {
                cfg.settings.launch_at_login = v;
            }
            if let Some(v) = patch.notify_transfers {
                cfg.settings.notify_transfers = v;
            }
            if let Some(v) = patch.auto_check_updates {
                cfg.settings.auto_check_updates = v;
            }
            if let Some(v) = patch.onboarding_done {
                cfg.settings.onboarding_done = v;
            }
            if let Some(theme) = patch.theme {
                if matches!(theme.as_str(), "system" | "light" | "dark") {
                    cfg.settings.theme = theme;
                }
            }
        }
        self.state.save_config()?;
        if name_changed {
            if let Some(d) = self.discovery.lock().as_ref() {
                d.announce_now();
            }
        }
        self.state.emit(EngineEvent::StateChanged);
        Ok(self.state.config.read().settings.clone())
    }

    /// Push local files and/or folders directly to a peer.
    /// If the peer is not yet trusted, automatically runs the one-time trust
    /// handshake first and starts transferring the instant the peer taps Trust!
    pub fn send_paths(self: &Arc<Self>, device_id: &str, local_paths: Vec<String>) -> Result<String> {
        if local_paths.is_empty() {
            return Err(anyhow!("choose files or folders to send"));
        }
        let peer_name = self
            .state
            .peers
            .get(device_id)
            .map(|s| s.name)
            .or_else(|| self.state.config.read().peer(device_id).map(|p| p.name.clone()))
            .ok_or_else(|| anyhow!("device not found"))?;

        let batch_id = Uuid::new_v4().to_string();
        let job = TransferJob::new(
            batch_id.clone(),
            "send",
            device_id,
            &peer_name,
            String::new(),
        );
        self.state.transfers.insert(job.clone());

        let engine = self.clone();
        let dev_id = device_id.to_string();
        self.rt.spawn(async move {
            // If not yet trusted, initiate one-time trust and wait for approval.
            let is_trusted = engine.state.config.read().peer(&dev_id).is_some();
            if !is_trusted {
                job.set_status("waiting_trust");
                engine.state.transfers.notify_update();
                match engine.request_trust(&dev_id).await {
                    Ok(prompt) => {
                        if let Err(e) =
                            wait_until_trusted(engine.state.clone(), &dev_id, &prompt.request_id, &job)
                                .await
                        {
                            if job.cancelled() {
                                job.finish("cancelled", "");
                            } else {
                                job.finish("error", format!("{e:#}"));
                            }
                            engine.state.transfers.notify_finished(&job);
                            return;
                        }
                    }
                    Err(e) => {
                        job.finish("error", format!("{e:#}"));
                        engine.state.transfers.notify_finished(&job);
                        return;
                    }
                }
            }

            let (client, peer_addr, cert_fp) = match engine.peer_route(&dev_id) {
                Ok(v) => v,
                Err(e) => {
                    job.finish("error", format!("{e:#}"));
                    engine.state.transfers.notify_finished(&job);
                    return;
                }
            };

            let res = transfer::run_send_batch(
                engine.state.transfers.clone(),
                job.clone(),
                client,
                peer_addr,
                cert_fp,
                local_paths,
            )
            .await;

            match res {
                Ok(()) => engine.state.transfers.notify_finished(&job),
                Err(e) => {
                    if job.cancelled() {
                        job.finish("cancelled", "");
                    } else {
                        job.finish("error", format!("{e:#}"));
                    }
                    engine.state.transfers.notify_finished(&job);
                }
            }
        });

        Ok(batch_id)
    }

    pub fn cancel_transfer(&self, transfer_id: &str) {
        self.state.transfers.cancel(transfer_id);
    }

    pub fn clear_finished_transfers(&self) {
        self.state.transfers.clear_finished();
    }

    fn peer_route(&self, device_id: &str) -> Result<(PeerClient, String, String)> {
        let peer = self
            .state
            .config
            .read()
            .peer(device_id)
            .cloned()
            .ok_or_else(|| anyhow!("device is not trusted"))?;
        let seen = self.state.peers.get(device_id);
        let addr = seen
            .as_ref()
            .map(|s| s.addr.clone())
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| peer.last_addr.clone());
        let port = seen
            .as_ref()
            .map(|s| s.port)
            .filter(|&p| p > 0)
            .unwrap_or(peer.last_port);
        if addr.is_empty() || port == 0 {
            return Err(anyhow!("device is offline"));
        }
        let key = (peer.cert_fp.clone(), addr.clone(), port);
        if let Some(cached) = self.client_cache.lock().get(&key).cloned() {
            if cached.token == peer.outgoing_token {
                return Ok((cached, addr, peer.cert_fp));
            }
        }
        let client = PeerClient::new(&peer.cert_fp, &addr, port, &peer.outgoing_token)?;
        self.client_cache.lock().insert(key, client.clone());
        Ok((client, addr, peer.cert_fp))
    }
}

async fn poll_trust_until_done(state: Arc<ServerState>, request_id: &str) -> Result<()> {
    loop {
        let outgoing = state.trust.outgoing.lock().get(request_id).cloned();
        let Some(out) = outgoing else {
            return Err(anyhow!("trust request cancelled"));
        };
        if now_ms().saturating_sub(out.created_ms) >= crate::trust::TRUST_TTL_MS {
            state.trust.outgoing.lock().remove(request_id);
            state.emit(EngineEvent::StateChanged);
            return Err(anyhow!("trust request expired"));
        }
        match client::trust_status(&out.addr, out.port, &out.cert_fp, request_id).await {
            Ok(status) => match status.state.as_str() {
                "approved" => {
                    let token = status
                        .token
                        .ok_or_else(|| anyhow!("missing peer token"))?;
                    if let Some(fp) = status.cert_fp {
                        if !fp.eq_ignore_ascii_case(&out.cert_fp) {
                            return Err(anyhow!("peer certificate changed"));
                        }
                    }
                    let peer_name = status.device_name.unwrap_or_else(|| out.name.clone());
                    save_mutual_peer(
                        &state,
                        TrustedPeer {
                            device_id: out.device_id.clone(),
                            name: peer_name,
                            platform: out.platform.clone(),
                            cert_fp: out.cert_fp.clone(),
                            outgoing_token: token,
                            incoming_token: out.reverse_token.clone(),
                            last_addr: out.addr.clone(),
                            last_port: out.port,
                            trusted_ms: now_ms(),
                        },
                    )?;
                    state.trust.outgoing.lock().remove(request_id);
                    state.emit(EngineEvent::StateChanged);
                    return Ok(());
                }
                "declined" => {
                    state.trust.outgoing.lock().remove(request_id);
                    state.emit(EngineEvent::StateChanged);
                    return Err(anyhow!("trust request was declined"));
                }
                "expired" => {
                    state.trust.outgoing.lock().remove(request_id);
                    state.emit(EngineEvent::StateChanged);
                    return Err(anyhow!("trust request expired"));
                }
                _ => {}
            },
            Err(_) => {}
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

async fn wait_until_trusted(
    state: Arc<ServerState>,
    device_id: &str,
    request_id: &str,
    job: &TransferJob,
) -> Result<()> {
    let deadline = now_ms() + crate::trust::TRUST_TTL_MS;
    loop {
        if job.cancelled() {
            state.trust.outgoing.lock().remove(request_id);
            return Err(anyhow!("cancelled"));
        }
        if state.config.read().peer(device_id).is_some() {
            return Ok(());
        }
        if !state.trust.outgoing.lock().contains_key(request_id) {
            return Err(anyhow!("trust request was not approved"));
        }
        if now_ms() >= deadline {
            return Err(anyhow!("timed out waiting for device approval"));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn save_mutual_peer(state: &ServerState, peer: TrustedPeer) -> Result<()> {
    {
        let mut cfg = state.config.write();
        let is_first = cfg.peers.is_empty();
        if let Some(existing) = cfg.peer_mut(&peer.device_id) {
            *existing = peer.clone();
        } else {
            cfg.peers.push(peer.clone());
        }
        // Automatically make your first trusted device your preferred device!
        if is_first && cfg.preferred_device_id.is_none() {
            cfg.preferred_device_id = Some(peer.device_id.clone());
        }
    }
    state.save_config()?;
    Ok(())
}

fn dir_is_writable(dir: &str) -> bool {
    let trimmed = dir.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return false;
    }
    let p = PathBuf::from(trimmed);
    if !p.exists() && std::fs::create_dir_all(&p).is_err() {
        return false;
    }
    let probe = p.join(format!(".wet-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}
