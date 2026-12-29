use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::ring::default_provider;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, ServerConfig, SignatureScheme};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufReader, Write};
use std::sync::{Arc, Once};

use crate::config::{open_private, secure_file, Paths};

static CRYPTO_INIT: Once = Once::new();

pub fn init_crypto() {
    CRYPTO_INIT.call_once(|| {
        let _ = default_provider().install_default();
    });
}

#[derive(Clone)]
pub struct CertMaterial {
    pub cert_pem: String,
    pub key_pem: String,
    pub cert_der: Vec<u8>,
    pub fingerprint: String,
}

pub fn fingerprint_der(der: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(der);
    hex::encode(hasher.finalize())
}

pub fn load_or_create_cert(paths: &Paths) -> Result<CertMaterial> {
    init_crypto();
    paths.ensure()?;
    if paths.cert_file.exists() && paths.key_file.exists() {
        let cert_pem = fs::read_to_string(&paths.cert_file)?;
        let key_pem = fs::read_to_string(&paths.key_file)?;
        if let Ok(der) = first_cert_der(&cert_pem) {
            secure_file(&paths.key_file);
            return Ok(CertMaterial {
                fingerprint: fingerprint_der(&der),
                cert_der: der,
                cert_pem,
                key_pem,
            });
        }
    }
    let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let mut params = CertificateParams::new(vec!["wet.local".to_string()])?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "wet");
    params.distinguished_name = dn;
    let cert = params.self_signed(&key_pair)?;
    let cert_pem = cert.pem();
    let key_pem = key_pair.serialize_pem();
    let cert_der = cert.der().to_vec();

    let mut cf = open_private(&paths.cert_file)?;
    cf.write_all(cert_pem.as_bytes())?;
    cf.sync_all()?;
    let mut kf = open_private(&paths.key_file)?;
    kf.write_all(key_pem.as_bytes())?;
    kf.sync_all()?;

    Ok(CertMaterial {
        fingerprint: fingerprint_der(&cert_der),
        cert_der,
        cert_pem,
        key_pem,
    })
}

fn first_cert_der(pem: &str) -> Result<Vec<u8>> {
    let mut reader = BufReader::new(pem.as_bytes());
    let certs: Vec<CertificateDer<'static>> =
        rustls_pemfile::certs(&mut reader).collect::<std::result::Result<_, _>>()?;
    certs
        .into_iter()
        .next()
        .map(|c| c.to_vec())
        .ok_or_else(|| anyhow!("no certificate found in PEM"))
}

fn private_key_der(pem: &str) -> Result<PrivateKeyDer<'static>> {
    let mut reader = BufReader::new(pem.as_bytes());
    rustls_pemfile::private_key(&mut reader)?
        .ok_or_else(|| anyhow!("no private key found in PEM"))
}

pub fn server_config_with_alpn(mat: &CertMaterial, alpn: Vec<Vec<u8>>) -> Result<ServerConfig> {
    init_crypto();
    let certs = vec![CertificateDer::from(mat.cert_der.clone())];
    let key = private_key_der(&mat.key_pem).context("parse server private key")?;
    let mut cfg = ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    cfg.alpn_protocols = alpn;
    Ok(cfg)
}

pub fn server_config(mat: &CertMaterial) -> Result<ServerConfig> {
    server_config_with_alpn(mat, vec![b"http/1.1".to_vec()])
}

pub fn server_config_stream(mat: &CertMaterial) -> Result<ServerConfig> {
    server_config_with_alpn(mat, vec![b"wet-stream-v3".to_vec()])
}

#[derive(Debug)]
struct PinnedVerifier {
    expected_fp: Option<String>,
    captured: Option<Arc<Mutex<Option<String>>>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsError> {
        let actual = fingerprint_der(end_entity.as_ref());
        if let Some(expected) = &self.expected_fp {
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(TlsError::General(format!(
                    "certificate fingerprint mismatch: expected {expected}, got {actual}"
                )));
            }
        }
        if let Some(cap) = &self.captured {
            *cap.lock() = Some(actual);
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn client_config_pinned_with_alpn(expected_fp: &str, alpn: Vec<Vec<u8>>) -> Result<ClientConfig> {
    init_crypto();
    let provider = Arc::new(default_provider());
    let verifier = Arc::new(PinnedVerifier {
        expected_fp: Some(expected_fp.to_string()),
        captured: None,
        provider: provider.clone(),
    });
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    cfg.alpn_protocols = alpn;
    Ok(cfg)
}

pub fn client_config_pinned(expected_fp: &str) -> Result<ClientConfig> {
    client_config_pinned_with_alpn(expected_fp, vec![b"http/1.1".to_vec()])
}

pub fn client_config_pinned_stream(expected_fp: &str) -> Result<ClientConfig> {
    client_config_pinned_with_alpn(expected_fp, vec![b"wet-stream-v3".to_vec()])
}

pub fn client_config_capturing() -> Result<(ClientConfig, Arc<Mutex<Option<String>>>)> {
    init_crypto();
    let provider = Arc::new(default_provider());
    let cap = Arc::new(Mutex::new(None));
    let verifier = Arc::new(PinnedVerifier {
        expected_fp: None,
        captured: Some(cap.clone()),
        provider: provider.clone(),
    });
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((cfg, cap))
}
