//! Windows Hello unlock for the Dart side (see `crate::hello`).
use flutter_rust_bridge::frb;
use zeroize::Zeroize;

use crate::error::CoreResult;
use crate::hello::{self, Opened};

/// How a Hello unlock ended.
pub enum HelloStatus {
    Unlocked,
    Cancelled,
    /// The Hello key or the sealed secret is gone (Hello was reset).
    Missing,
}

pub struct HelloUnlock {
    pub status: HelloStatus,
    /// The device-slot secret when `status` is `Unlocked`; empty otherwise.
    pub secret: Vec<u8>,
}

/// True on Windows with Windows Hello set up (face, fingerprint or PIN).
pub fn hello_supported() -> bool {
    hello::system().supported()
}

#[frb(sync)]
pub fn hello_has(config_dir: String, vault_id: String) -> bool {
    hello::has(&config_dir, &vault_id)
}

/// Prompts, then keeps `secret` behind Windows Hello. False when cancelled.
pub fn hello_enroll(config_dir: String, vault_id: String, mut secret: Vec<u8>) -> CoreResult<bool> {
    let r = hello::enroll(hello::system(), &config_dir, &vault_id, &secret);
    secret.zeroize();
    r
}

/// Prompts and returns the secret.
pub fn hello_unlock(config_dir: String, vault_id: String) -> CoreResult<HelloUnlock> {
    Ok(
        match hello::unlock(hello::system(), &config_dir, &vault_id)? {
            Opened::Secret(s) => HelloUnlock {
                status: HelloStatus::Unlocked,
                secret: s.to_vec(),
            },
            Opened::Cancelled => HelloUnlock {
                status: HelloStatus::Cancelled,
                secret: Vec::new(),
            },
            Opened::Missing => HelloUnlock {
                status: HelloStatus::Missing,
                secret: Vec::new(),
            },
        },
    )
}

pub fn hello_remove(config_dir: String, vault_id: String) -> CoreResult<()> {
    hello::remove(hello::system(), &config_dir, &vault_id)
}
