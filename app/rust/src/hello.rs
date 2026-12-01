//! Windows Hello unlock.
//!
//! Windows Hello keeps one key pair per vault inside the PC's TPM. The
//! private key never leaves it and is only used after a face, fingerprint or
//! Hello PIN check. Atropos asks it to sign a fixed per-vault message; the
//! signature (RSA PKCS#1 v1.5, so the same every time) is turned into an
//! AES-256-GCM key that seals the vault's device-slot secret. The sealed
//! secret is kept in `<config>/hello/<vault id>.bin`, so the file alone is
//! useless on any other PC, and on this PC without a Hello check.
use std::fs;
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use crate::crypto::{self, aead::AeadKey, kdf};
use crate::error::{CoreError, CoreResult};

const MAGIC: &[u8; 8] = b"ATHELLO1";
const LABEL: &[u8] = b"atropos/hello/v1";
const NONCE: usize = 32;
const IV: usize = 12;

/// What signing the vault's message gave.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Signed {
    Signature(Zeroizing<Vec<u8>>),
    Cancelled,
    /// The key is gone: Hello was reset, or the PIN was removed.
    Missing,
}

/// What a Hello unlock gave.
pub enum Opened {
    Secret(Zeroizing<Vec<u8>>),
    Cancelled,
    Missing,
}

/// The parts that talk to Windows; tests use a fake.
pub trait Hello {
    fn supported(&self) -> bool;
    /// Makes (or replaces) the key named `name`, then signs `data` with it.
    fn create_and_sign(&self, name: &str, data: &[u8]) -> CoreResult<Signed>;
    fn sign(&self, name: &str, data: &[u8]) -> CoreResult<Signed>;
    fn delete(&self, name: &str);
}

fn check_id(vault_id: &str) -> CoreResult<()> {
    if vault_id.is_empty()
        || vault_id.len() > 128
        || !vault_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(CoreError::InvalidInput {
            message: "invalid vault id".into(),
        });
    }
    Ok(())
}

fn path(config_dir: &str, vault_id: &str) -> CoreResult<PathBuf> {
    check_id(vault_id)?;
    Ok(Path::new(config_dir)
        .join("hello")
        .join(format!("{vault_id}.bin")))
}

fn key_name(vault_id: &str) -> String {
    format!("atropos-vault-{vault_id}")
}

fn message(vault_id: &str, nonce: &[u8]) -> Vec<u8> {
    [LABEL, b"\0", vault_id.as_bytes(), b"\0", nonce].concat()
}

fn seal_key(sig: &[u8], vault_id: &str, nonce: &[u8]) -> CoreResult<Zeroizing<[u8; 32]>> {
    kdf::derive_key(nonce, sig, &[LABEL, b"/seal/", vault_id.as_bytes()])
}

pub fn has(config_dir: &str, vault_id: &str) -> bool {
    path(config_dir, vault_id)
        .map(|p| p.is_file())
        .unwrap_or(false)
}

/// Protects `secret` behind Windows Hello. False when the person cancelled.
pub fn enroll(h: &dyn Hello, config_dir: &str, vault_id: &str, secret: &[u8]) -> CoreResult<bool> {
    let file = path(config_dir, vault_id)?;
    let nonce = crypto::random_array::<NONCE>()?;
    let sig = match h.create_and_sign(&key_name(vault_id), &message(vault_id, &nonce))? {
        Signed::Signature(s) => s,
        Signed::Cancelled => return Ok(false),
        Signed::Missing => {
            return Err(CoreError::InvalidInput {
                message: "Windows Hello could not make a key for this vault.".into(),
            })
        }
    };
    let key = seal_key(&sig, vault_id, &nonce)?;
    let iv = crypto::random_array::<IV>()?;
    let sealed = AeadKey::new(&key)?.seal(&iv, vault_id.as_bytes(), secret)?;
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    crate::vault::manifest::write_atomic(&file, &[MAGIC, &nonce, &iv, &sealed])?;
    Ok(true)
}

/// Asks Windows Hello and returns the secret.
pub fn unlock(h: &dyn Hello, config_dir: &str, vault_id: &str) -> CoreResult<Opened> {
    let file = path(config_dir, vault_id)?;
    let data = match fs::read(&file) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Opened::Missing),
        Err(e) => return Err(e.into()),
    };
    if data.len() < MAGIC.len() + NONCE + IV + 16 || &data[..MAGIC.len()] != MAGIC {
        return Ok(Opened::Missing);
    }
    let nonce = &data[MAGIC.len()..MAGIC.len() + NONCE];
    let iv: [u8; IV] = data[MAGIC.len() + NONCE..MAGIC.len() + NONCE + IV]
        .try_into()
        .map_err(|_| CoreError::Crypto)?;
    let sealed = &data[MAGIC.len() + NONCE + IV..];
    let sig = match h.sign(&key_name(vault_id), &message(vault_id, nonce))? {
        Signed::Signature(s) => s,
        Signed::Cancelled => return Ok(Opened::Cancelled),
        Signed::Missing => return Ok(Opened::Missing),
    };
    let key = seal_key(&sig, vault_id, nonce)?;
    match AeadKey::new(&key)?.open(&iv, vault_id.as_bytes(), sealed) {
        Ok(secret) => Ok(Opened::Secret(secret)),
        // A different key under the same name (Hello was set up again).
        Err(CoreError::DecryptFailed) => Ok(Opened::Missing),
        Err(e) => Err(e),
    }
}

/// Forgets this vault's Hello key and sealed secret.
pub fn remove(h: &dyn Hello, config_dir: &str, vault_id: &str) -> CoreResult<()> {
    let file = path(config_dir, vault_id)?;
    match fs::remove_file(&file) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    h.delete(&key_name(vault_id));
    Ok(())
}

/// The real Windows Hello on Windows; elsewhere it reports "unsupported".
pub fn system() -> &'static dyn Hello {
    &sys::System
}

#[cfg(not(windows))]
mod sys {
    use super::*;

    pub struct System;

    fn unavailable() -> CoreError {
        CoreError::InvalidInput {
            message: "Windows Hello is only on Windows.".into(),
        }
    }

    impl Hello for System {
        fn supported(&self) -> bool {
            false
        }
        fn create_and_sign(&self, _: &str, _: &[u8]) -> CoreResult<Signed> {
            Err(unavailable())
        }
        fn sign(&self, _: &str, _: &[u8]) -> CoreResult<Signed> {
            Err(unavailable())
        }
        fn delete(&self, _: &str) {}
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod sys {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use windows::core::{Array, HSTRING};
    use windows::Security::Credentials::{
        KeyCredential, KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus,
    };
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow};

    use super::*;

    pub struct System;

    /// One Hello prompt at a time.
    static PROMPT: Mutex<()> = Mutex::new(());

    fn err(e: windows::core::Error) -> CoreError {
        CoreError::InvalidInput {
            message: format!("Windows Hello failed: {}", e.message()),
        }
    }

    fn status_err(s: KeyCredentialStatus) -> CoreError {
        let message = match s {
            KeyCredentialStatus::SecurityDeviceLocked => {
                "The security chip is locked after too many wrong tries. Try again later."
            }
            KeyCredentialStatus::CredentialAlreadyExists => {
                "A Hello key for this vault already exists."
            }
            _ => "Windows Hello failed.",
        };
        CoreError::InvalidInput {
            message: message.into(),
        }
    }

    fn init() {
        // Each frb worker thread joins the multithreaded apartment once;
        // a second call just reports that it already has.
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
    }

    /// The Hello prompt of a desktop app can open behind the app window.
    /// Watches for it for a few seconds and brings it to the front.
    struct Focus(Arc<AtomicBool>);

    impl Focus {
        fn start() -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            std::thread::spawn(move || {
                let started = Instant::now();
                while !flag.load(Ordering::Relaxed) && started.elapsed() < Duration::from_secs(5) {
                    let found = unsafe {
                        FindWindowW(windows::core::w!("Credential Dialog Xaml Host"), None)
                    };
                    if let Ok(hwnd) = found {
                        if !hwnd.is_invalid() {
                            unsafe {
                                let _ = SetForegroundWindow(hwnd);
                            }
                            return;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            Focus(stop)
        }
    }

    impl Drop for Focus {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    fn sign_with(cred: &KeyCredential, data: &[u8]) -> CoreResult<Signed> {
        let buf = CryptographicBuffer::CreateFromByteArray(data).map_err(err)?;
        let res = cred
            .RequestSignAsync(&buf)
            .map_err(err)?
            .join()
            .map_err(err)?;
        match res.Status().map_err(err)? {
            KeyCredentialStatus::Success => {}
            KeyCredentialStatus::UserCanceled | KeyCredentialStatus::UserPrefersPassword => {
                return Ok(Signed::Cancelled)
            }
            KeyCredentialStatus::NotFound => return Ok(Signed::Missing),
            s => return Err(status_err(s)),
        }
        let out = res.Result().map_err(err)?;
        let mut bytes = Array::<u8>::new();
        CryptographicBuffer::CopyToByteArray(&out, &mut bytes).map_err(err)?;
        let sig = Zeroizing::new(bytes.to_vec());
        if sig.is_empty() {
            return Err(status_err(KeyCredentialStatus::UnknownError));
        }
        Ok(Signed::Signature(sig))
    }

    impl Hello for System {
        fn supported(&self) -> bool {
            init();
            KeyCredentialManager::IsSupportedAsync()
                .and_then(|op| op.join())
                .unwrap_or(false)
        }

        fn create_and_sign(&self, name: &str, data: &[u8]) -> CoreResult<Signed> {
            init();
            let _one = PROMPT.lock().unwrap_or_else(|p| p.into_inner());
            let _focus = Focus::start();
            let res = KeyCredentialManager::RequestCreateAsync(
                &HSTRING::from(name),
                KeyCredentialCreationOption::ReplaceExisting,
            )
            .map_err(err)?
            .join()
            .map_err(err)?;
            match res.Status().map_err(err)? {
                KeyCredentialStatus::Success => {}
                KeyCredentialStatus::UserCanceled | KeyCredentialStatus::UserPrefersPassword => {
                    return Ok(Signed::Cancelled)
                }
                s => return Err(status_err(s)),
            }
            let cred = res.Credential().map_err(err)?;
            sign_with(&cred, data)
        }

        fn sign(&self, name: &str, data: &[u8]) -> CoreResult<Signed> {
            init();
            let _one = PROMPT.lock().unwrap_or_else(|p| p.into_inner());
            let res = KeyCredentialManager::OpenAsync(&HSTRING::from(name))
                .map_err(err)?
                .join()
                .map_err(err)?;
            match res.Status().map_err(err)? {
                KeyCredentialStatus::Success => {}
                KeyCredentialStatus::NotFound => return Ok(Signed::Missing),
                s => return Err(status_err(s)),
            }
            let cred = res.Credential().map_err(err)?;
            let _focus = Focus::start();
            sign_with(&cred, data)
        }

        fn delete(&self, name: &str) {
            init();
            if let Ok(op) = KeyCredentialManager::DeleteAsync(&HSTRING::from(name)) {
                let _ = op.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    /// Signs with an HMAC under a per-name random key, like a TPM key.
    #[derive(Default)]
    struct Fake {
        keys: RefCell<HashMap<String, [u8; 32]>>,
        cancel: RefCell<bool>,
    }

    impl Hello for Fake {
        fn supported(&self) -> bool {
            true
        }
        fn create_and_sign(&self, name: &str, data: &[u8]) -> CoreResult<Signed> {
            if *self.cancel.borrow() {
                return Ok(Signed::Cancelled);
            }
            self.keys
                .borrow_mut()
                .insert(name.into(), crypto::random_array()?);
            self.sign(name, data)
        }
        fn sign(&self, name: &str, data: &[u8]) -> CoreResult<Signed> {
            if *self.cancel.borrow() {
                return Ok(Signed::Cancelled);
            }
            Ok(match self.keys.borrow().get(name) {
                Some(k) => Signed::Signature(Zeroizing::new(crypto::hmac_sha384(k, &[data]))),
                None => Signed::Missing,
            })
        }
        fn delete(&self, name: &str) {
            self.keys.borrow_mut().remove(name);
        }
    }

    #[test]
    fn enroll_unlock_remove() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().to_str().unwrap();
        let h = Fake::default();
        assert!(!has(cfg, "abc123"));
        assert!(matches!(
            unlock(&h, cfg, "abc123").unwrap(),
            Opened::Missing
        ));
        assert!(enroll(&h, cfg, "abc123", b"device secret").unwrap());
        assert!(has(cfg, "abc123"));
        match unlock(&h, cfg, "abc123").unwrap() {
            Opened::Secret(s) => assert_eq!(&s[..], b"device secret"),
            _ => panic!("expected the secret"),
        }
        // The file holds no plain secret.
        let raw = fs::read(path(cfg, "abc123").unwrap()).unwrap();
        assert!(!raw.windows(13).any(|w| w == b"device secret"));

        *h.cancel.borrow_mut() = true;
        assert!(matches!(
            unlock(&h, cfg, "abc123").unwrap(),
            Opened::Cancelled
        ));
        assert!(!enroll(&h, cfg, "other", b"x").unwrap());
        *h.cancel.borrow_mut() = false;

        remove(&h, cfg, "abc123").unwrap();
        assert!(!has(cfg, "abc123"));
        assert!(matches!(
            unlock(&h, cfg, "abc123").unwrap(),
            Opened::Missing
        ));
    }

    #[test]
    fn a_new_hello_key_does_not_open_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().to_str().unwrap();
        let h = Fake::default();
        assert!(enroll(&h, cfg, "v1", b"secret").unwrap());
        // Hello reset: same name, new key.
        h.keys
            .borrow_mut()
            .insert(key_name("v1"), crypto::random_array().unwrap());
        assert!(matches!(unlock(&h, cfg, "v1").unwrap(), Opened::Missing));
        // Hello key deleted outside the app.
        h.delete(&key_name("v1"));
        assert!(matches!(unlock(&h, cfg, "v1").unwrap(), Opened::Missing));
    }

    #[test]
    fn rejects_odd_vault_ids() {
        assert!(path("/tmp", "../x").is_err());
        assert!(path("/tmp", "").is_err());
        assert!(path("/tmp", "a/b").is_err());
    }
}
