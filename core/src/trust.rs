use parking_lot::Mutex;
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::types::TrustPromptView;

pub const TRUST_TTL_MS: u64 = 180_000;

#[derive(Debug, Clone)]
pub struct IncomingTrust {
    pub request_id: String,
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub addr: String,
    pub port: u16,
    pub cert_fp: String,
    pub reverse_token: String,
    pub code: String,
    pub created_ms: u64,
    /// "pending" | "approved" | "declined"
    pub state: String,
    pub issued_token: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OutgoingTrust {
    pub request_id: String,
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub addr: String,
    pub port: u16,
    pub cert_fp: String,
    pub reverse_token: String,
    pub code: String,
    pub created_ms: u64,
    pub approved: bool,
}

#[derive(Default)]
pub struct TrustState {
    pub incoming: Mutex<HashMap<String, IncomingTrust>>,
    pub outgoing: Mutex<HashMap<String, OutgoingTrust>>,
}

impl TrustState {
    pub fn cleanup(&self) {
        let now = now_ms();
        self.incoming
            .lock()
            .retain(|_, p| now.saturating_sub(p.created_ms) < TRUST_TTL_MS);
        self.outgoing
            .lock()
            .retain(|_, p| now.saturating_sub(p.created_ms) < TRUST_TTL_MS);
    }

    pub fn prompt_views(&self) -> Vec<TrustPromptView> {
        self.cleanup();
        let mut out: Vec<TrustPromptView> = self
            .incoming
            .lock()
            .values()
            .filter(|p| p.state == "pending")
            .map(|p| TrustPromptView {
                request_id: p.request_id.clone(),
                device_id: p.device_id.clone(),
                name: p.name.clone(),
                platform: p.platform.clone(),
                code: p.code.clone(),
                incoming: true,
                approved: false,
                created_ms: p.created_ms,
            })
            .collect();
        out.extend(self.outgoing.lock().values().map(|p| TrustPromptView {
            request_id: p.request_id.clone(),
            device_id: p.device_id.clone(),
            name: p.name.clone(),
            platform: p.platform.clone(),
            code: p.code.clone(),
            incoming: false,
            approved: p.approved,
            created_ms: p.created_ms,
        }));
        out.sort_by_key(|p| p.created_ms);
        out
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn random_token() -> String {
    random_hex(32)
}

pub fn valid_hex(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Deterministic 6-digit verification code formatted as "XXX XXX" from both
/// certificates and both fresh nonces.
pub fn compute_code(cert_a: &str, cert_b: &str, nonce_a: &str, nonce_b: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"wet-trust-v2");
    h.update(cert_a.to_ascii_lowercase().as_bytes());
    h.update(cert_b.to_ascii_lowercase().as_bytes());
    h.update(nonce_a.as_bytes());
    h.update(nonce_b.as_bytes());
    let d = h.finalize();
    let v = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) % 1_000_000;
    format!("{:03} {:03}", v / 1000, v % 1000)
}
