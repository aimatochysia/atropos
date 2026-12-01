//! FIDO2 security keys as vault keys (see `crate::fido`).
//!
//! `via` says how the key is reached:
//! - `Nfc`: `io` sends one APDU to a key held to the phone (or on a
//!   contactless reader) and returns the answer, like a smartcard.
//! - `UsbReports`: `io` moves raw 64-byte HID reports (Android USB). Called
//!   with a report it writes it and returns nothing; called with nothing it
//!   returns the next report, or nothing after a short wait.
//! - `Usb { path }`: a key from [`fido_devices`] (Linux and macOS); `io` is
//!   not used.
//! - `Windows`: Windows' own security-key dialog asks for the PIN and touch;
//!   `pin` and `io` are not used.
use std::future::Future;
use std::path::Path;

use flutter_rust_bridge::DartFnFuture;

use super::card::DartTransport;
use super::secure_input::SecretInput;
use super::vault::{session_of, strong_session, VaultSession};
use crate::error::{CoreError, CoreResult};
use crate::fido::hid::{HidLink, Reports, REPORT};
use crate::fido::nfc::ApduLink;
use crate::fido::{self, Client, Link};
use crate::vault::header::{FidoSlotJson, Unlock};
use crate::vault::Vault;

pub enum FidoVia {
    Nfc,
    UsbReports,
    Usb { path: String },
    Windows,
}

pub struct FidoDevice {
    pub path: String,
    pub name: String,
}

pub struct FidoKeyInfo {
    /// False when the key has no PIN yet; Atropos sets one first.
    pub has_pin: bool,
    pub pin_retries: Option<u32>,
}

pub struct FidoSlotInfo {
    /// Hex slot id, for `remove_fido_key`.
    pub id: String,
    pub label: String,
    pub added: i64,
}

/// True on Windows, where Windows' own dialog asks for the PIN.
#[flutter_rust_bridge::frb(sync)]
pub fn fido_system_dialog() -> bool {
    cfg!(windows)
}

/// USB security keys plugged in (Linux and macOS; empty elsewhere).
pub fn fido_devices() -> Vec<FidoDevice> {
    #[cfg(target_os = "linux")]
    let list = fido::hidraw::devices();
    #[cfg(target_os = "macos")]
    let list = fido::machid::devices();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let list: Vec<(String, String)> = Vec::new();
    list.into_iter()
        .map(|(path, name)| FidoDevice { path, name })
        .collect()
}

struct DartReports<F>(F);

impl<F> Reports for DartReports<F>
where
    F: Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>,
{
    fn write(&mut self, report: [u8; REPORT]) -> impl Future<Output = CoreResult<()>> {
        let f = (self.0)(report.to_vec());
        async move {
            f.await;
            Ok(())
        }
    }

    fn read(&mut self) -> impl Future<Output = CoreResult<Option<[u8; REPORT]>>> {
        let f = (self.0)(Vec::new());
        async move {
            let r = f.await;
            if r.len() < REPORT {
                return Ok(None);
            }
            let mut out = [0u8; REPORT];
            out.copy_from_slice(&r[..REPORT]);
            Ok(Some(out))
        }
    }
}

enum AnyLink<F: Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>> {
    Apdu(ApduLink<DartTransport<F>>),
    Reports(HidLink<DartReports<F>>),
    #[cfg(target_os = "linux")]
    Raw(HidLink<fido::hidraw::Hidraw>),
    #[cfg(target_os = "macos")]
    Mac(HidLink<fido::machid::MacHid>),
}

impl<F: Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>> Link for AnyLink<F> {
    async fn cbor(&mut self, request: Vec<u8>) -> CoreResult<Vec<u8>> {
        {
            match self {
                AnyLink::Apdu(l) => l.cbor(request).await,
                AnyLink::Reports(l) => l.cbor(request).await,
                #[cfg(target_os = "linux")]
                AnyLink::Raw(l) => l.cbor(request).await,
                #[cfg(target_os = "macos")]
                AnyLink::Mac(l) => l.cbor(request).await,
            }
        }
    }
}

async fn connect<F: Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>>(
    via: &FidoVia,
    io: F,
) -> CoreResult<Client<AnyLink<F>>> {
    let link = match via {
        FidoVia::Nfc => AnyLink::Apdu(ApduLink::select(DartTransport(io)).await?),
        FidoVia::UsbReports => AnyLink::Reports(HidLink::open(DartReports(io)).await?),
        #[cfg(target_os = "linux")]
        FidoVia::Usb { path } => {
            AnyLink::Raw(HidLink::open(fido::hidraw::Hidraw::open(path)?).await?)
        }
        #[cfg(target_os = "macos")]
        FidoVia::Usb { path } => {
            AnyLink::Mac(HidLink::open(fido::machid::MacHid::open(path)?).await?)
        }
        _ => {
            return Err(CoreError::InvalidInput {
                message: "this way of reaching a security key is not available here".into(),
            })
        }
    };
    let c = Client::new(link).await?;
    c.check()?;
    Ok(c)
}

/// Whether the key has a PIN, before anything else is asked.
pub async fn fido_check(
    via: FidoVia,
    io: impl Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>,
) -> CoreResult<FidoKeyInfo> {
    if matches!(via, FidoVia::Windows) {
        return Ok(FidoKeyInfo {
            has_pin: true,
            pin_retries: None,
        });
    }
    let mut c = connect(&via, io).await?;
    let has_pin = c.info.client_pin == Some(true);
    let pin_retries = if has_pin {
        c.pin_retries().await?
    } else {
        None
    };
    Ok(FidoKeyInfo {
        has_pin,
        pin_retries,
    })
}

/// Sets the first PIN on a key that has none.
pub async fn fido_set_pin(
    via: FidoVia,
    pin: &SecretInput,
    io: impl Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>,
) -> CoreResult<()> {
    let pin = pin.bytes();
    let mut c = connect(&via, io).await?;
    c.set_pin(&pin).await
}

/// Runs make-credential (when `make`) and then hmac-secret on the key.
async fn on_key<F: Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>>(
    via: &FidoVia,
    pin: &[u8],
    io: F,
    make: Option<&str>,
    credentials: &[Vec<u8>],
    prf: &[u8; 32],
) -> CoreResult<(Vec<u8>, zeroize::Zeroizing<Vec<u8>>)> {
    if matches!(via, FidoVia::Windows) {
        #[cfg(windows)]
        {
            let creds = match make {
                Some(label) => vec![fido::webauthn::make_credential(label)?],
                None => credentials.to_vec(),
            };
            return fido::webauthn::hmac_secret(&creds, prf);
        }
        #[cfg(not(windows))]
        {
            let _ = (make, credentials, prf);
            return Err(CoreError::InvalidInput {
                message: "Windows' security-key dialog is only on Windows".into(),
            });
        }
    }
    let mut c = connect(via, io).await?;
    let salt = fido::prf_salt(prf);
    match make {
        Some(label) => {
            let cred = c.make_credential(pin, label).await?;
            c.hmac_secret(pin, &[cred], &salt).await
        }
        None => c.hmac_secret(pin, credentials, &salt).await,
    }
}

/// Unlocks with a security key and its PIN. Counts as a strong unlock.
pub async fn unlock_with_fido(
    path: String,
    pin: &SecretInput,
    device_id: Option<String>,
    via: FidoVia,
    io: impl Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>,
) -> CoreResult<VaultSession> {
    let pin = pin.bytes();
    let slots = Vault::fido_slots(Path::new(&path))?;
    let slots: Vec<FidoSlotJson> = slots.into_iter().filter(|s| s.rp == fido::RP_ID).collect();
    let Some(first) = slots.first() else {
        return Err(CoreError::InvalidInput {
            message: "no security key has been added to this vault".into(),
        });
    };
    let prf: [u8; 32] = first
        .prf
        .as_slice()
        .try_into()
        .map_err(|_| CoreError::DecryptFailed)?;
    let creds: Vec<Vec<u8>> = slots
        .iter()
        .filter(|s| s.prf == first.prf)
        .map(|s| s.credential.clone())
        .collect();
    let (used, output) = on_key(&via, &pin, io, None, &creds, &prf).await?;
    let slot = slots
        .iter()
        .find(|s| s.credential == used)
        .ok_or(CoreError::InvalidInput {
            message: "this key was not added to this vault".into(),
        })?;
    let v = Vault::unlock(
        Path::new(&path),
        &Unlock::Fido {
            fido: slot,
            output: &output,
        },
    )
    .map_err(|e| match e {
        CoreError::DecryptFailed => CoreError::InvalidInput {
            message: "the key's answer did not open the vault".into(),
        },
        e => e,
    })?;
    Ok(strong_session(v, device_id))
}

/// How many security keys a locked vault accepts (to show the button).
pub fn vault_fido_count(path: String) -> CoreResult<u32> {
    Ok(Vault::fido_slots(Path::new(&path))?.len() as u32)
}

impl VaultSession {
    /// Adds the key `via` reaches: makes a credential on it, asks it for its
    /// answer and saves the slot. The key is touched twice.
    pub async fn add_fido_key(
        &self,
        pin: &SecretInput,
        name: String,
        via: FidoVia,
        io: impl Fn(Vec<u8>) -> DartFnFuture<Vec<u8>>,
    ) -> CoreResult<String> {
        let pin = pin.bytes();
        let vault_id = hex::decode(self.vault_id()).map_err(|_| CoreError::Crypto)?;
        let prf = fido::prf_input(&vault_id);
        let label = if name.trim().is_empty() {
            "Security key".to_string()
        } else {
            name.trim().chars().take(64).collect()
        };
        let (credential, output) = on_key(&via, &pin, io, Some(&label), &[], &prf).await?;
        let slot = FidoSlotJson {
            rp: fido::RP_ID.into(),
            credential,
            prf: prf.to_vec(),
        };
        session_of(self, |v| v.add_fido(slot, &output, &label))?;
        Ok(label)
    }

    pub fn fido_keys(&self) -> CoreResult<Vec<FidoSlotInfo>> {
        session_of(self, |v| {
            Ok(v.fido_keys()
                .into_iter()
                .map(|(id, label, added)| FidoSlotInfo {
                    id: hex::encode(id),
                    label,
                    added,
                })
                .collect())
        })
    }

    pub fn remove_fido_key(&self, id: String) -> CoreResult<()> {
        let id = hex::decode(id).map_err(|_| CoreError::InvalidInput {
            message: "bad key id".into(),
        })?;
        session_of(self, |v| v.remove_fido(&id))
    }
}
