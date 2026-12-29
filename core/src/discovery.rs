use anyhow::{Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::types::{DISCOVERY_PORT, PROTOCOL_VERSION};

pub const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 79, 79);
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(4);
const PEER_TTL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Packet {
    Hello {
        v: u8,
        id: String,
        name: String,
        platform: String,
        port: u16,
        fp: String,
        #[serde(default)]
        version: String,
    },
    Probe {
        v: u8,
        id: String,
    },
    Bye {
        v: u8,
        id: String,
    },
}

#[derive(Debug, Clone)]
pub struct SeenPeer {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub port: u16,
    pub addr: String,
    pub cert_fp: String,
    pub version: String,
    pub last_seen: Instant,
}

#[derive(Default)]
pub struct PeerTable {
    peers: Mutex<HashMap<String, SeenPeer>>,
}

impl PeerTable {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Upsert a peer; returns true if anything user-visible changed (new peer,
    /// came back online, or changed name/address/port).
    pub fn upsert(&self, peer: SeenPeer) -> bool {
        let mut map = self.peers.lock();
        if let Some(existing) = map.get_mut(&peer.device_id) {
            let was_offline = existing.last_seen.elapsed() >= PEER_TTL;
            let changed = was_offline
                || existing.name != peer.name
                || existing.platform != peer.platform
                || existing.port != peer.port
                || existing.addr != peer.addr
                || existing.cert_fp != peer.cert_fp;
            existing.name = peer.name;
            existing.platform = peer.platform;
            existing.port = peer.port;
            existing.addr = peer.addr;
            existing.cert_fp = peer.cert_fp;
            existing.version = peer.version;
            existing.last_seen = Instant::now();
            changed
        } else {
            map.insert(peer.device_id.clone(), peer);
            true
        }
    }

    pub fn remove(&self, device_id: &str) -> bool {
        self.peers.lock().remove(device_id).is_some()
    }

    pub fn prune_expired(&self) -> bool {
        let mut map = self.peers.lock();
        let before = map.len();
        map.retain(|_, p| p.last_seen.elapsed() < PEER_TTL);
        map.len() != before
    }

    pub fn get(&self, device_id: &str) -> Option<SeenPeer> {
        self.peers.lock().get(device_id).cloned()
    }

    pub fn online(&self) -> Vec<SeenPeer> {
        let now = Instant::now();
        let mut out: Vec<SeenPeer> = self
            .peers
            .lock()
            .values()
            .filter(|p| now.duration_since(p.last_seen) < PEER_TTL)
            .cloned()
            .collect();
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out
    }

    pub fn is_online(&self, device_id: &str) -> bool {
        self.peers
            .lock()
            .get(device_id)
            .map(|p| p.last_seen.elapsed() < PEER_TTL)
            .unwrap_or(false)
    }
}

pub fn local_ipv4() -> Option<Ipv4Addr> {
    if let Ok(probe) = std::net::UdpSocket::bind("0.0.0.0:0") {
        // UDP connect chooses the active route without transmitting any packet.
        if probe.connect("192.0.2.1:53").is_ok() {
            if let Ok(addr) = probe.local_addr() {
                if let std::net::IpAddr::V4(ip) = addr.ip() {
                    if !ip.is_loopback() && !ip.is_unspecified() {
                        return Some(ip);
                    }
                }
            }
        }
    }
    if_addrs::get_if_addrs().ok().and_then(|ifs| {
        ifs.into_iter()
            .filter(|i| !i.is_loopback())
            .find_map(|i| match i.addr {
                if_addrs::IfAddr::V4(v4) => Some(v4.ip),
                _ => None,
            })
    })
}

fn ipv4_interfaces() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    if_addrs::get_if_addrs()
        .map(|ifs| {
            ifs.into_iter()
                .filter(|i| !i.is_loopback())
                .filter_map(|i| match i.addr {
                    if_addrs::IfAddr::V4(v4) => Some((v4.ip, v4.broadcast)),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn bind_multicast_udp(port: u16) -> Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    #[cfg(unix)]
    {
        let _ = sock.set_reuse_port(true);
    }
    sock.set_nonblocking(true)?;
    let addr: SocketAddr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into();
    sock.bind(&addr.into())?;
    let std_sock: std::net::UdpSocket = sock.into();
    for (ip, _) in ipv4_interfaces() {
        let _ = std_sock.join_multicast_v4(&MULTICAST_ADDR, &ip);
    }
    let _ = std_sock.join_multicast_v4(&MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED);
    UdpSocket::from_std(std_sock).context("wrap discovery recv socket")
}

async fn bind_sender_udp() -> Result<UdpSocket> {
    let sock = UdpSocket::bind("0.0.0.0:0").await?;
    let _ = sock.set_broadcast(true);
    let _ = sock.set_multicast_ttl_v4(2);
    Ok(sock)
}

async fn send_packet(sock: &UdpSocket, packet: &Packet, port: u16) {
    let Ok(data) = serde_json::to_vec(packet) else {
        return;
    };
    let mcast = SocketAddrV4::new(MULTICAST_ADDR, port);
    let _ = sock.send_to(&data, mcast).await;
    let _ = sock
        .send_to(&data, SocketAddrV4::new(Ipv4Addr::BROADCAST, port))
        .await;
    for (_, bcast) in ipv4_interfaces() {
        if let Some(b) = bcast {
            if b != Ipv4Addr::BROADCAST {
                let _ = sock.send_to(&data, SocketAddrV4::new(b, port)).await;
            }
        }
    }
}

pub enum DiscoveryCommand {
    ProbeNow,
    AnnounceNow,
    Shutdown,
}

pub struct DiscoveryHandle {
    tx: mpsc::UnboundedSender<DiscoveryCommand>,
}

impl DiscoveryHandle {
    pub fn probe_now(&self) {
        let _ = self.tx.send(DiscoveryCommand::ProbeNow);
    }

    pub fn announce_now(&self) {
        let _ = self.tx.send(DiscoveryCommand::AnnounceNow);
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(DiscoveryCommand::Shutdown);
    }
}

/// Spawn fully event-driven async UDP discovery. Uses zero busy-wait loops.
pub async fn spawn(
    table: Arc<PeerTable>,
    self_id: String,
    discovery_port: u16,
    build_hello: impl Fn() -> Packet + Send + Sync + 'static,
    on_change: impl Fn() + Send + Sync + 'static,
) -> Result<DiscoveryHandle> {
    let recv = bind_multicast_udp(discovery_port)
        .with_context(|| format!("bind discovery UDP port {discovery_port}"))?;
    let send = bind_sender_udp().await?;
    let (tx, mut rx) = mpsc::unbounded_channel();

    let build_hello = Arc::new(build_hello);
    let on_change = Arc::new(on_change);

    tokio::spawn(async move {
        // Immediately announce & probe on startup for instant peer discovery.
        send_packet(&send, &build_hello(), discovery_port).await;
        send_packet(
            &send,
            &Packet::Probe {
                v: PROTOCOL_VERSION,
                id: self_id.clone(),
            },
            discovery_port,
        )
        .await;

        let mut buf = [0u8; 4096];
        let mut announce_tick = tokio::time::interval(ANNOUNCE_INTERVAL);
        announce_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                res = recv.recv_from(&mut buf) => {
                    match res {
                        Ok((len, from)) => {
                            if let Ok(pkt) = serde_json::from_slice::<Packet>(&buf[..len]) {
                                match pkt {
                                    Packet::Hello { v, id, name, platform, port, fp, version } => {
                                        if v != PROTOCOL_VERSION || id == self_id || port == 0 {
                                            continue;
                                        }
                                        let changed = table.upsert(SeenPeer {
                                            device_id: id,
                                            name: if name.trim().is_empty() {
                                                "wet device".into()
                                            } else {
                                                name
                                            },
                                            platform,
                                            port,
                                            addr: from.ip().to_string(),
                                            cert_fp: fp,
                                            version,
                                            last_seen: Instant::now(),
                                        });
                                        if changed {
                                            on_change();
                                        }
                                    }
                                    Packet::Probe { v, id } => {
                                        if v == PROTOCOL_VERSION && id != self_id {
                                            // Reply directly (unicast) and multicast so requester sees us immediately
                                            let hello = build_hello();
                                            if let Ok(data) = serde_json::to_vec(&hello) {
                                                let _ = send.send_to(&data, SocketAddrV4::new(
                                                    match from.ip() {
                                                        std::net::IpAddr::V4(v4) => v4,
                                                        _ => MULTICAST_ADDR,
                                                    },
                                                    discovery_port,
                                                )).await;
                                            }
                                            send_packet(&send, &hello, discovery_port).await;
                                        }
                                    }
                                    Packet::Bye { v, id } => {
                                        if v == PROTOCOL_VERSION && id != self_id && table.remove(&id) {
                                            on_change();
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            warn!("discovery recv error: {e}");
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    }
                }
                _ = announce_tick.tick() => {
                    send_packet(&send, &build_hello(), discovery_port).await;
                    if table.prune_expired() {
                        on_change();
                    }
                    debug!("discovery tick complete");
                }
                cmd = rx.recv() => {
                    match cmd {
                        Some(DiscoveryCommand::ProbeNow) => {
                            send_packet(&send, &build_hello(), discovery_port).await;
                            send_packet(
                                &send,
                                &Packet::Probe {
                                    v: PROTOCOL_VERSION,
                                    id: self_id.clone(),
                                },
                                discovery_port,
                            )
                            .await;
                        }
                        Some(DiscoveryCommand::AnnounceNow) => {
                            send_packet(&send, &build_hello(), discovery_port).await;
                        }
                        Some(DiscoveryCommand::Shutdown) | None => {
                            send_packet(
                                &send,
                                &Packet::Bye {
                                    v: PROTOCOL_VERSION,
                                    id: self_id.clone(),
                                },
                                discovery_port,
                            )
                            .await;
                            break;
                        }
                    }
                }
            }
        }
    });

    Ok(DiscoveryHandle { tx })
}

pub fn default_discovery_port() -> u16 {
    DISCOVERY_PORT
}
