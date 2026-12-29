use anyhow::{anyhow, Context, Result};
use bytes::Bytes;
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH};
use reqwest::Client;
use std::time::Duration;

use crate::tls;
use crate::types::*;

pub fn base_url(addr: &str, port: u16) -> String {
    if addr.contains(':') && !addr.starts_with('[') {
        format!("https://[{addr}]:{port}")
    } else {
        format!("https://{addr}:{port}")
    }
}

pub struct ProbeResult {
    pub info: DeviceInfo,
    pub cert_fp: String,
    pub addr: String,
    pub port: u16,
}

/// Probe a peer over TLS capturing its presented certificate fingerprint.
pub async fn probe(addr: &str, port: u16) -> Result<ProbeResult> {
    let (tls_cfg, captured) = tls::client_config_capturing()?;
    let http = Client::builder()
        .use_preconfigured_tls(tls_cfg)
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .tcp_nodelay(true)
        .no_proxy()
        .build()?;

    let url = format!("{}/v1/info", base_url(addr, port));
    let resp = http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("could not reach {addr}:{port}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!("device returned HTTP {}", resp.status()));
    }
    let info: DeviceInfo = resp.json().await?;
    let cert_fp = captured
        .lock()
        .clone()
        .ok_or_else(|| anyhow!("missing peer TLS certificate"))?;
    if !info.cert_fp.is_empty() && !info.cert_fp.eq_ignore_ascii_case(&cert_fp) {
        return Err(anyhow!("certificate fingerprint mismatch"));
    }
    Ok(ProbeResult {
        info,
        cert_fp,
        addr: addr.to_string(),
        port,
    })
}

pub async fn trust_request(
    addr: &str,
    port: u16,
    expected_fp: &str,
    req: &TrustRequest,
) -> Result<TrustResponse> {
    let client = PeerClient::new(expected_fp, addr, port, "")?;
    let resp = client
        .http
        .post(format!("{}/v1/trust/request", client.base))
        .json(req)
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(read_err(resp).await);
    }
    Ok(resp.json().await?)
}

pub async fn trust_status(
    addr: &str,
    port: u16,
    expected_fp: &str,
    request_id: &str,
) -> Result<TrustStatusResponse> {
    let client = PeerClient::new(expected_fp, addr, port, "")?;
    let resp = client
        .http
        .get(format!("{}/v1/trust/status/{request_id}", client.base))
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(read_err(resp).await);
    }
    Ok(resp.json().await?)
}

#[derive(Clone)]
pub struct PeerClient {
    pub http: Client,
    pub base: String,
    pub token: String,
}

impl PeerClient {
    pub fn new(cert_fp: &str, addr: &str, port: u16, token: &str) -> Result<Self> {
        let tls_cfg = tls::client_config_pinned(cert_fp)?;
        let http = Client::builder()
            .use_preconfigured_tls(tls_cfg)
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(60))
            .tcp_nodelay(true)
            .no_proxy()
            .build()?;
        Ok(Self {
            http,
            base: base_url(addr, port),
            token: token.to_string(),
        })
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.token)
    }

    pub async fn info(&self) -> Result<DeviceInfo> {
        let resp = self
            .http
            .get(format!("{}/v1/info", self.base))
            .timeout(Duration::from_secs(4))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(read_err(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn offer(&self, req: &OfferRequest) -> Result<OfferResponse> {
        let resp = self
            .http
            .post(format!("{}/v1/transfer/offer", self.base))
            .header(AUTHORIZATION, self.auth_header())
            .json(req)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(read_err(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn upload_single(
        &self,
        batch_id: &str,
        index: usize,
        blake3: &str,
        data: Bytes,
    ) -> Result<CommitResponse> {
        let len = data.len();
        let resp = self
            .http
            .put(format!("{}/v1/transfer/{batch_id}/file/{index}", self.base))
            .header(AUTHORIZATION, self.auth_header())
            .header("X-Wet-Blake3", blake3)
            .header(CONTENT_LENGTH, len.to_string())
            .body(data)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(read_err(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn upload_chunk(
        &self,
        batch_id: &str,
        index: usize,
        chunk_idx: u64,
        chunk_blake3: &str,
        data: Bytes,
    ) -> Result<()> {
        let len = data.len();
        let resp = self
            .http
            .put(format!(
                "{}/v1/transfer/{batch_id}/file/{index}/chunk/{chunk_idx}",
                self.base
            ))
            .header(AUTHORIZATION, self.auth_header())
            .header("X-Wet-Chunk-Blake3", chunk_blake3)
            .header(CONTENT_LENGTH, len.to_string())
            .body(data)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(read_err(resp).await);
        }
        Ok(())
    }

    pub async fn commit_file(
        &self,
        batch_id: &str,
        index: usize,
        blake3: &str,
    ) -> Result<CommitResponse> {
        let resp = self
            .http
            .post(format!(
                "{}/v1/transfer/{batch_id}/file/{index}/commit",
                self.base
            ))
            .header(AUTHORIZATION, self.auth_header())
            .json(&CommitRequest {
                blake3: blake3.to_string(),
            })
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(read_err(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn complete_batch(&self, batch_id: &str) -> Result<()> {
        let resp = self
            .http
            .post(format!("{}/v1/transfer/{batch_id}/complete", self.base))
            .header(AUTHORIZATION, self.auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(read_err(resp).await);
        }
        Ok(())
    }

    pub async fn cancel_batch(&self, batch_id: &str) -> Result<()> {
        let _ = self
            .http
            .post(format!("{}/v1/transfer/{batch_id}/cancel", self.base))
            .header(AUTHORIZATION, self.auth_header())
            .timeout(Duration::from_secs(3))
            .send()
            .await;
        Ok(())
    }
}

async fn read_err(resp: reqwest::Response) -> anyhow::Error {
    let status = resp.status();
    if let Ok(err) = resp.json::<ErrorResponse>().await {
        return anyhow!("{}", err.error);
    }
    anyhow!("request failed (HTTP {status})")
}
