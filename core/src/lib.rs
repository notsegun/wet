pub mod client;
pub mod config;
pub mod discovery;
pub mod engine;
pub mod hash;
#[cfg(target_os = "android")]
pub mod jni;
pub mod server;
pub mod stream;
pub mod tls;
pub mod transfer;
pub mod trust;
pub mod types;

pub use engine::{Engine, StartOptions};
pub use types::*;

use std::sync::Once;

static LOG_INIT: Once = Once::new();

pub fn init_logging() {
    LOG_INIT.call_once(|| {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("wet_core=info,warn"));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false)
            .try_init();
    });
}
