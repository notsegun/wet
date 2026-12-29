use anyhow::{anyhow, Context, Result};
use sha2::{Digest, Sha256};
use socket2::SockRef;
use std::fs::File;
use std::net::SocketAddr;
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::server::ServerState;

pub const STREAM_MAGIC: &[u8; 4] = b"WET3";
pub const EOF_FILE_INDEX: u32 = u32::MAX;
pub const ACK_OK: u8 = 0;
pub const ACK_HASH_MISMATCH: u8 = 1;
pub const ACK_ERROR: u8 = 2;
/// 512 KiB streaming slice size: stays hot in L2/L3 cache for BLAKE3 + TLS AES-GCM
/// while minimizing syscall overhead and keeping peak RAM tiny (~2-4 MiB per stream).
pub const IO_SLICE: usize = 512 * 1024;
const TCP_BUF_BYTES: usize = 4 * 1024 * 1024;

pub fn tune_tcp(stream: &TcpStream) {
    let sock = SockRef::from(stream);
    let _ = sock.set_tcp_nodelay(true);
    let _ = sock.set_send_buffer_size(TCP_BUF_BYTES);
    let _ = sock.set_recv_buffer_size(TCP_BUF_BYTES);
}

pub fn token_digest(token: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    h.finalize().into()
}

/// Start the raw binary TLS 1.3 data plane listener for Wet Stream v3.
pub async fn start_listener(
    state: Arc<ServerState>,
    tls_cfg: rustls::ServerConfig,
    preferred_port: u16,
) -> Result<(u16, tokio::task::JoinHandle<()>)> {
    let mut bound = None;
    for p in preferred_port..=preferred_port.saturating_add(40) {
        if let Ok(listener) = TcpListener::bind(("0.0.0.0", p)).await {
            bound = Some((p, listener));
            break;
        }
    }
    let (port, listener) = bound.context("could not bind Wet Stream data port")?;
    state.set_data_port(port);

    let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));
    let task = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((tcp, peer_addr)) => {
                    tune_tcp(&tcp);
                    let acceptor = acceptor.clone();
                    let state = state.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle_incoming_stream(state, acceptor, tcp, peer_addr).await
                        {
                            debug!("data stream from {peer_addr} closed: {e:#}");
                        }
                    });
                }
                Err(e) => {
                    warn!("data listener accept error: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
        }
    });

    Ok((port, task))
}

struct DiskWriteOp {
    file: Arc<File>,
    offset: u64,
    data: Vec<u8>,
}

async fn handle_incoming_stream(
    state: Arc<ServerState>,
    acceptor: TlsAcceptor,
    tcp: TcpStream,
    _peer_addr: SocketAddr,
) -> Result<()> {
    let tls = acceptor.accept(tcp).await.context("TLS accept failed")?;
    let (mut reader, mut writer) = tokio::io::split(tls);

    // 1. Read 52-byte handshake: [4B magic | 32B sha256(token) | 16B batch_uuid]
    let mut hs = [0u8; 52];
    reader.read_exact(&mut hs).await?;
    if &hs[0..4] != STREAM_MAGIC {
        let _ = writer.write_all(&[0x03]).await;
        return Err(anyhow!("invalid stream magic"));
    }
    let mut tok_hash = [0u8; 32];
    tok_hash.copy_from_slice(&hs[4..36]);
    let mut uuid_bytes = [0u8; 16];
    uuid_bytes.copy_from_slice(&hs[36..52]);
    let batch_id = Uuid::from_bytes(uuid_bytes).to_string();

    let Some(peer) = state.authenticate_token_digest(&tok_hash) else {
        let _ = writer.write_all(&[0x01]).await;
        let _ = writer.flush().await;
        return Err(anyhow!("unauthorized stream"));
    };

    let Some(batch) = state.get_batch(&batch_id) else {
        let _ = writer.write_all(&[0x02]).await;
        let _ = writer.flush().await;
        return Err(anyhow!("unknown batch {batch_id}"));
    };
    if batch.peer_id != peer.device_id {
        let _ = writer.write_all(&[0x01]).await;
        let _ = writer.flush().await;
        return Err(anyhow!("batch peer mismatch"));
    }

    writer.write_all(&[0x00]).await?;
    writer.flush().await?;

    // Dedicated blocking disk writer task overlapped with TLS decryption!
    let (disk_tx, mut disk_rx) = mpsc::channel::<DiskWriteOp>(8);
    let disk_task = tokio::task::spawn_blocking(move || -> Result<()> {
        while let Some(op) = disk_rx.blocking_recv() {
            op.file.write_all_at(&op.data, op.offset)?;
        }
        Ok(())
    });

    // Dedicated async ACK writer task so reader never stalls waiting on outbound ACKs
    let (ack_tx, mut ack_rx) = mpsc::unbounded_channel::<[u8; 13]>();
    let ack_task = tokio::spawn(async move {
        while let Some(ack) = ack_rx.recv().await {
            if writer.write_all(&ack).await.is_err() {
                break;
            }
            if ack_rx.is_empty() {
                let _ = writer.flush().await;
            }
        }
        let _ = writer.flush().await;
    });

    let mut hdr = [0u8; 16];
    let mut trailer = [0u8; 32];
    let mut loop_err: Option<anyhow::Error> = None;

    loop {
        if batch.job.cancelled() {
            break;
        }
        if let Err(e) = reader.read_exact(&mut hdr).await {
            loop_err = Some(e.into());
            break;
        }
        let file_index = u32::from_le_bytes(hdr[0..4].try_into().unwrap());
        let chunk_idx = u64::from_le_bytes(hdr[4..12].try_into().unwrap());
        let chunk_len = u32::from_le_bytes(hdr[12..16].try_into().unwrap()) as usize;

        if file_index == EOF_FILE_INDEX {
            break;
        }

        let Some(fstate) = batch.files.get(&(file_index as usize)).cloned() else {
            send_ack(&ack_tx, file_index, chunk_idx, ACK_ERROR);
            loop_err = Some(anyhow!("unknown file index {file_index}"));
            break;
        };
        if chunk_idx >= fstate.chunk_count {
            send_ack(&ack_tx, file_index, chunk_idx, ACK_ERROR);
            loop_err = Some(anyhow!("chunk index out of range"));
            break;
        }
        let chunk_offset = chunk_idx * fstate.chunk_size;
        let expected_len =
            std::cmp::min(fstate.chunk_size, fstate.size.saturating_sub(chunk_offset)) as usize;
        if chunk_len != expected_len {
            send_ack(&ack_tx, file_index, chunk_idx, ACK_ERROR);
            loop_err = Some(anyhow!("chunk length mismatch"));
            break;
        }

        let Some(file_handle) = fstate.open_part_handle()? else {
            send_ack(&ack_tx, file_index, chunk_idx, ACK_ERROR);
            loop_err = Some(anyhow!("part file closed"));
            break;
        };

        batch.job.set_current(&fstate.rel_path);

        let mut hasher = blake3::Hasher::new();
        let mut remaining = chunk_len;
        let mut cur_offset = chunk_offset;

        while remaining > 0 {
            let to_read = std::cmp::min(remaining, IO_SLICE);
            let mut buf = vec![0u8; to_read];
            if let Err(e) = reader.read_exact(&mut buf).await {
                loop_err = Some(e.into());
                break;
            }
            hasher.update(&buf);
            batch.job.add_bytes(to_read as u64);
            if disk_tx
                .send(DiskWriteOp {
                    file: file_handle.clone(),
                    offset: cur_offset,
                    data: buf,
                })
                .await
                .is_err()
            {
                loop_err = Some(anyhow!("disk writer failed"));
                break;
            }
            cur_offset += to_read as u64;
            remaining -= to_read;
        }
        if loop_err.is_some() {
            break;
        }

        if let Err(e) = reader.read_exact(&mut trailer).await {
            loop_err = Some(e.into());
            break;
        }

        let computed: [u8; 32] = *hasher.finalize().as_bytes();
        if computed != trailer {
            send_ack(&ack_tx, file_index, chunk_idx, ACK_HASH_MISMATCH);
            continue;
        }

        fstate.mark_chunk_received(chunk_idx as usize, computed);
        send_ack(&ack_tx, file_index, chunk_idx, ACK_OK);
    }

    // Drain all queued pwrite operations before acknowledging EOF!
    drop(disk_tx);
    let disk_res = disk_task.await.map_err(|e| anyhow!(e))?;
    if loop_err.is_none() {
        disk_res?;
        send_ack(&ack_tx, EOF_FILE_INDEX, 0, ACK_OK);
    }
    drop(ack_tx);
    let _ = ack_task.await;

    if let Some(e) = loop_err {
        return Err(e);
    }
    Ok(())
}

fn send_ack(tx: &mpsc::UnboundedSender<[u8; 13]>, file_idx: u32, chunk_idx: u64, status: u8) {
    let mut ack = [0u8; 13];
    ack[0..4].copy_from_slice(&file_idx.to_le_bytes());
    ack[4..12].copy_from_slice(&chunk_idx.to_le_bytes());
    ack[12] = status;
    let _ = tx.send(ack);
}

/// Open a tuned, authenticated Wet Stream v3 TLS 1.3 connection to a peer's data port.
pub async fn connect_stream(
    addr: &str,
    data_port: u16,
    cert_fp: &str,
    token: &str,
    batch_id: &str,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let target = if addr.contains(':') && !addr.starts_with('[') {
        format!("[{addr}]:{data_port}")
    } else {
        format!("{addr}:{data_port}")
    };
    let tcp = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        TcpStream::connect(&target),
    )
    .await
    .context("data stream connect timeout")?
    .with_context(|| format!("could not connect to data port {target}"))?;
    tune_tcp(&tcp);

    let tls_cfg = Arc::new(crate::tls::client_config_pinned_stream(cert_fp)?);
    let connector = TlsConnector::from(tls_cfg);
    let server_name = rustls_pki_types::ServerName::try_from("wet.local")
        .map_err(|_| anyhow!("invalid SNI"))?;
    let mut tls = connector
        .connect(server_name, tcp)
        .await
        .context("data stream TLS handshake failed")?;

    let uuid = Uuid::parse_str(batch_id).context("invalid batch UUID")?;
    let mut hs = [0u8; 52];
    hs[0..4].copy_from_slice(STREAM_MAGIC);
    hs[4..36].copy_from_slice(&token_digest(token));
    hs[36..52].copy_from_slice(uuid.as_bytes());
    tls.write_all(&hs).await?;
    tls.flush().await?;

    let mut resp = [0u8; 1];
    tls.read_exact(&mut resp).await?;
    match resp[0] {
        0x00 => Ok(tls),
        0x01 => Err(anyhow!("unauthorized data stream")),
        0x02 => Err(anyhow!("transfer session not found on receiver")),
        other => Err(anyhow!("unexpected stream handshake code {other}")),
    }
}
