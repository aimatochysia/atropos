//! FIDO2 security keys (YubiKey, SoloKey, Titan, Nitrokey 3 and others) as
//! vault keys, through the CTAP2 `hmac-secret` extension.
//!
//! Adding a key makes a non-discoverable credential on it for the relying
//! party [`RP_ID`]. To unlock, Atropos sends the key a salt; after its PIN
//! and a touch, the key returns HMAC-SHA-256(credential secret, salt). Only
//! that key can compute it, and a different PIN state or another credential
//! gives a different answer. The 32-byte result opens the vault's FIDO2
//! slot. The PIN (user verification) is always required, so a stolen key on
//! its own opens nothing.
//!
//! The salt is the WebAuthn PRF salt for an input derived from the vault id,
//! so Windows (which only lets apps reach keys through its own WebAuthn
//! dialog, where it does that hashing itself) gets the same answer as the
//! direct CTAP2 path on Android, Linux and macOS.
//!
//! Transports: CTAPHID over USB ([`hid`]) and CTAP over ISO 7816 APDUs for
//! NFC and contactless readers ([`nfc`]). Every CBOR message is built and
//! checked here; the platform only moves bytes.
use std::future::Future;
use std::io::Cursor;

use aws_lc_rs::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, ECDH_P256};
use aws_lc_rs::cipher::{
    DecryptingKey, DecryptionContext, EncryptingKey, EncryptionContext, UnboundCipherKey, AES_256,
};
use aws_lc_rs::digest::{digest, SHA256};
use aws_lc_rs::hkdf::{Salt, HKDF_SHA256};
use aws_lc_rs::hmac;
use aws_lc_rs::iv::FixedLength;
use aws_lc_rs::rand::SystemRandom;
use ciborium::value::{Integer, Value};
use zeroize::Zeroizing;

use crate::crypto::random_array;
use crate::error::{CoreError, CoreResult};

pub mod hid;
#[cfg(target_os = "linux")]
pub mod hidraw;
#[cfg(target_os = "macos")]
pub mod machid;
pub mod nfc;
#[cfg(test)]
pub mod sim;
#[cfg(windows)]
pub mod webauthn;

/// The relying party every Atropos credential belongs to.
pub const RP_ID: &str = "atropos.vault";
const RP_NAME: &str = "Atropos";

const CMD_MAKE_CREDENTIAL: u8 = 0x01;
const CMD_GET_ASSERTION: u8 = 0x02;
const CMD_GET_INFO: u8 = 0x04;
const CMD_CLIENT_PIN: u8 = 0x06;

/// Sends one CTAP2 request (command byte + CBOR) and returns the reply
/// (status byte + CBOR).
pub trait Link {
    fn cbor(&mut self, request: Vec<u8>) -> impl Future<Output = CoreResult<Vec<u8>>>;
}

/// The PRF input for a vault: what Windows hashes into the hmac-secret salt.
pub fn prf_input(vault_id: &[u8]) -> [u8; 32] {
    sha256(&[b"atropos/fido2/prf/v1", vault_id])
}

/// The hmac-secret salt for a PRF input, as WebAuthn PRF defines it.
pub fn prf_salt(input: &[u8; 32]) -> [u8; 32] {
    sha256(&[b"WebAuthn PRF\0", input])
}

pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut v = Vec::new();
    for p in parts {
        v.extend_from_slice(p);
    }
    let d = digest(&SHA256, &v);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

fn hmac256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let k = hmac::Key::new(hmac::HMAC_SHA256, key);
    let mut out = [0u8; 32];
    out.copy_from_slice(hmac::sign(&k, data).as_ref());
    out
}

fn err(message: impl Into<String>) -> CoreError {
    CoreError::InvalidInput {
        message: message.into(),
    }
}

/// CTAP2 status codes as readable errors.
pub fn status_error(code: u8, retries: Option<u32>) -> CoreError {
    err(match code {
        0x31 => match retries {
            Some(0) => "wrong PIN. The key's PIN is now blocked".to_string(),
            Some(1) => "wrong PIN. 1 try left before the key's PIN is blocked".to_string(),
            Some(n) => format!("wrong PIN. {n} tries left"),
            None => "wrong PIN".to_string(),
        },
        0x32 => "the key's PIN is blocked. It has to be reset with the maker's tool, which \
                 wipes everything on it"
            .into(),
        0x34 => "too many wrong PINs in a row. Unplug the key (or take it away from the phone), \
                 then try again"
            .into(),
        0x35 => "this key has no PIN yet".into(),
        0x36 => "the key needs its PIN".into(),
        0x37 => "the key does not accept that PIN. Use at least 4 characters".into(),
        0x2E => "this key was not added to this vault".into(),
        0x27 | 0x2F => "the key was not touched in time".into(),
        0x2D => "cancelled".into(),
        0x28 => "the key is full and cannot add another account".into(),
        0x26 | 0x2B => "this key does not support what Atropos needs (hmac-secret)".into(),
        0x3E => "this key is busy. Try again".into(),
        c => format!("the security key refused (error {c:02X})"),
    })
}

// ---- CBOR helpers ----

fn int(i: i64) -> Value {
    Value::Integer(Integer::from(i))
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn bytes(b: &[u8]) -> Value {
    Value::Bytes(b.to_vec())
}

fn map(entries: Vec<(Value, Value)>) -> Value {
    Value::Map(entries)
}

fn encode(cmd: u8, params: Option<Value>) -> CoreResult<Vec<u8>> {
    let mut out = vec![cmd];
    if let Some(p) = params {
        ciborium::into_writer(&p, &mut out).map_err(|_| CoreError::Crypto)?;
    }
    Ok(out)
}

fn get<'a>(m: &'a [(Value, Value)], key: &Value) -> Option<&'a Value> {
    m.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn get_int(m: &[(Value, Value)], key: i64) -> Option<&Value> {
    get(m, &int(key))
}

fn as_map(v: &Value) -> CoreResult<&[(Value, Value)]> {
    match v {
        Value::Map(m) => Ok(m),
        _ => Err(bad_reply()),
    }
}

fn as_bytes(v: Option<&Value>) -> CoreResult<&[u8]> {
    match v {
        Some(Value::Bytes(b)) => Ok(b),
        _ => Err(bad_reply()),
    }
}

fn as_u32(v: Option<&Value>) -> Option<u32> {
    match v {
        Some(Value::Integer(i)) => u32::try_from(i128::from(*i)).ok(),
        _ => None,
    }
}

fn bad_reply() -> CoreError {
    err("the security key sent an answer Atropos does not understand")
}

/// What `authenticatorGetInfo` tells about a key.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub versions: Vec<String>,
    pub extensions: Vec<String>,
    /// `Some(true)` when a PIN is set, `Some(false)` when the key supports a
    /// PIN but has none yet.
    pub client_pin: Option<bool>,
    pub pin_uv_auth_token: bool,
    pub protocols: Vec<u32>,
    pub max_creds_in_list: Option<u32>,
}

impl Info {
    pub fn hmac_secret(&self) -> bool {
        self.extensions.iter().any(|e| e == "hmac-secret")
    }

    fn protocol(&self) -> u32 {
        if self.protocols.contains(&2) {
            2
        } else {
            1
        }
    }
}

/// A shared secret with the key for PIN protocol 1 or 2.
struct Shared {
    protocol: u32,
    /// Protocol 1: SHA-256(Z) for both. Protocol 2: HKDF keys.
    hmac_key: Zeroizing<[u8; 32]>,
    aes_key: Zeroizing<[u8; 32]>,
    /// The platform's COSE public key, sent with each use.
    platform_key: Value,
}

impl Shared {
    fn encrypt(&self, data: &[u8]) -> CoreResult<Vec<u8>> {
        let key = UnboundCipherKey::new(&AES_256, self.aes_key.as_ref())
            .map_err(|_| CoreError::Crypto)?;
        let key = EncryptingKey::cbc(key).map_err(|_| CoreError::Crypto)?;
        let iv: [u8; 16] = if self.protocol == 1 {
            [0; 16]
        } else {
            random_array()?
        };
        let mut buf = data.to_vec();
        key.less_safe_encrypt(&mut buf, EncryptionContext::Iv128(FixedLength::from(iv)))
            .map_err(|_| CoreError::Crypto)?;
        Ok(if self.protocol == 1 {
            buf
        } else {
            [iv.as_slice(), &buf].concat()
        })
    }

    fn decrypt(&self, data: &[u8]) -> CoreResult<Zeroizing<Vec<u8>>> {
        let (iv, body) = if self.protocol == 1 {
            ([0u8; 16], data)
        } else {
            if data.len() < 16 {
                return Err(bad_reply());
            }
            let mut iv = [0u8; 16];
            iv.copy_from_slice(&data[..16]);
            (iv, &data[16..])
        };
        if body.is_empty() || body.len() % 16 != 0 {
            return Err(bad_reply());
        }
        let key = UnboundCipherKey::new(&AES_256, self.aes_key.as_ref())
            .map_err(|_| CoreError::Crypto)?;
        let key = DecryptingKey::cbc(key).map_err(|_| CoreError::Crypto)?;
        let mut buf = Zeroizing::new(body.to_vec());
        key.decrypt(&mut buf, DecryptionContext::Iv128(FixedLength::from(iv)))
            .map_err(|_| CoreError::Crypto)?;
        Ok(buf)
    }

    fn authenticate(&self, data: &[u8]) -> Vec<u8> {
        authenticate(self.protocol, self.hmac_key.as_ref(), data)
    }
}

/// pinUvAuthParam: HMAC-SHA-256, cut to 16 bytes for protocol 1.
fn authenticate(protocol: u32, key: &[u8], data: &[u8]) -> Vec<u8> {
    let mac = hmac256(key, data);
    if protocol == 1 {
        mac[..16].to_vec()
    } else {
        mac.to_vec()
    }
}

fn hkdf256(ikm: &[u8], info: &[u8]) -> CoreResult<Zeroizing<[u8; 32]>> {
    struct Len;
    impl aws_lc_rs::hkdf::KeyType for Len {
        fn len(&self) -> usize {
            32
        }
    }
    let prk = Salt::new(HKDF_SHA256, &[0u8; 32]).extract(ikm);
    let info = [info];
    let okm = prk.expand(&info, Len).map_err(|_| CoreError::Crypto)?;
    let mut out = Zeroizing::new([0u8; 32]);
    okm.fill(out.as_mut()).map_err(|_| CoreError::Crypto)?;
    Ok(out)
}

/// A COSE EC2 P-256 key (x, y) as CTAP sends it.
fn cose_point(v: &Value) -> CoreResult<Vec<u8>> {
    let m = as_map(v)?;
    let x = as_bytes(get_int(m, -2))?;
    let y = as_bytes(get_int(m, -3))?;
    if x.len() != 32 || y.len() != 32 {
        return Err(bad_reply());
    }
    Ok([&[0x04u8][..], x, y].concat())
}

fn cose_key(point: &[u8]) -> Value {
    map(vec![
        (int(1), int(2)),
        (int(3), int(-25)),
        (int(-1), int(1)),
        (int(-2), bytes(&point[1..33])),
        (int(-3), bytes(&point[33..65])),
    ])
}

/// A CTAP2 client on one key.
pub struct Client<L: Link> {
    pub link: L,
    pub info: Info,
}

impl<L: Link> Client<L> {
    async fn call(&mut self, cmd: u8, params: Option<Value>) -> CoreResult<Value> {
        let reply = self.link.cbor(encode(cmd, params)?).await?;
        let Some((&status, body)) = reply.split_first() else {
            return Err(err("the security key stopped answering"));
        };
        if status != 0 {
            let retries = if status == 0x31 {
                self.pin_retries().await.ok().flatten()
            } else {
                None
            };
            return Err(status_error(status, retries));
        }
        if body.is_empty() {
            return Ok(Value::Map(Vec::new()));
        }
        ciborium::from_reader(Cursor::new(body)).map_err(|_| bad_reply())
    }

    /// Connects: asks the key what it supports.
    pub async fn new(mut link: L) -> CoreResult<Self> {
        let reply = link.cbor(vec![CMD_GET_INFO]).await?;
        match reply.split_first() {
            Some((0, body)) if !body.is_empty() => {}
            Some((0x01, _)) | Some((0x6D, _)) | Some((0x6E, _)) => {
                return Err(err(
                    "this is an older U2F-only key. Atropos needs a FIDO2 key",
                ))
            }
            Some((&s, _)) => return Err(status_error(s, None)),
            None => return Err(err("the security key stopped answering")),
        }
        let v: Value = ciborium::from_reader(Cursor::new(&reply[1..])).map_err(|_| bad_reply())?;
        let m = as_map(&v)?;
        let strings = |k: i64| -> Vec<String> {
            match get_int(m, k) {
                Some(Value::Array(a)) => a
                    .iter()
                    .filter_map(|x| x.as_text().map(str::to_string))
                    .collect(),
                _ => Vec::new(),
            }
        };
        let opt = |name: &str| -> Option<bool> {
            let o = get_int(m, 4)?.as_map()?;
            get(o, &text(name))?.as_bool()
        };
        let protocols = match get_int(m, 6) {
            Some(Value::Array(a)) => a.iter().filter_map(|x| as_u32(Some(x))).collect(),
            _ => vec![1],
        };
        let info = Info {
            versions: strings(1),
            extensions: strings(2),
            client_pin: opt("clientPin"),
            pin_uv_auth_token: opt("pinUvAuthToken").unwrap_or(false),
            protocols,
            max_creds_in_list: as_u32(get_int(m, 7)),
        };
        Ok(Self { link, info })
    }

    /// Checks the key can be used: hmac-secret and a PIN (or that one can
    /// be set).
    pub fn check(&self) -> CoreResult<()> {
        if !self.info.versions.iter().any(|v| v.starts_with("FIDO_2")) {
            return Err(err(
                "this is an older U2F-only key. Atropos needs a FIDO2 key",
            ));
        }
        if !self.info.hmac_secret() {
            return Err(status_error(0x2B, None));
        }
        if self.info.client_pin.is_none() {
            return Err(err(
                "this key does not support a PIN, which Atropos requires",
            ));
        }
        Ok(())
    }

    async fn shared(&mut self) -> CoreResult<Shared> {
        let protocol = self.info.protocol();
        let r = self
            .call(
                CMD_CLIENT_PIN,
                Some(map(vec![(int(1), int(protocol as i64)), (int(2), int(2))])),
            )
            .await?;
        let peer = cose_point(get_int(as_map(&r)?, 1).ok_or_else(bad_reply)?)?;
        let rng = SystemRandom::new();
        let eph = EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| CoreError::Crypto)?;
        let mine = eph
            .compute_public_key()
            .map_err(|_| CoreError::Crypto)?
            .as_ref()
            .to_vec();
        let z = agreement::agree_ephemeral(
            eph,
            UnparsedPublicKey::new(&ECDH_P256, &peer),
            CoreError::Crypto,
            |z| Ok(Zeroizing::new(z.to_vec())),
        )?;
        let (hmac_key, aes_key) = if protocol == 1 {
            let k = Zeroizing::new(sha256(&[&z]));
            (k.clone(), k)
        } else {
            (
                hkdf256(&z, b"CTAP2 HMAC key")?,
                hkdf256(&z, b"CTAP2 AES key")?,
            )
        };
        Ok(Shared {
            protocol,
            hmac_key,
            aes_key,
            platform_key: cose_key(&mine),
        })
    }

    pub async fn pin_retries(&mut self) -> CoreResult<Option<u32>> {
        let protocol = self.info.protocol();
        let reply = self
            .link
            .cbor(encode(
                CMD_CLIENT_PIN,
                Some(map(vec![(int(1), int(protocol as i64)), (int(2), int(1))])),
            )?)
            .await?;
        if reply.first() != Some(&0) || reply.len() < 2 {
            return Ok(None);
        }
        let v: Value = ciborium::from_reader(Cursor::new(&reply[1..])).map_err(|_| bad_reply())?;
        Ok(as_u32(get_int(as_map(&v)?, 3)))
    }

    /// Sets the first PIN on a key that has none.
    pub async fn set_pin(&mut self, pin: &[u8]) -> CoreResult<()> {
        check_pin(pin)?;
        let s = self.shared().await?;
        let mut padded = Zeroizing::new(vec![0u8; 64]);
        padded[..pin.len()].copy_from_slice(pin);
        let enc = s.encrypt(&padded)?;
        let auth = s.authenticate(&enc);
        self.call(
            CMD_CLIENT_PIN,
            Some(map(vec![
                (int(1), int(s.protocol as i64)),
                (int(2), int(3)),
                (int(3), s.platform_key.clone()),
                (int(4), bytes(&auth)),
                (int(5), bytes(&enc)),
            ])),
        )
        .await?;
        self.info.client_pin = Some(true);
        Ok(())
    }

    /// Verifies `pin` and returns a PIN token for making and using
    /// credentials of [`RP_ID`], with the shared secret it came with.
    async fn pin_token(&mut self, pin: &[u8]) -> CoreResult<(Zeroizing<Vec<u8>>, Shared)> {
        if self.info.client_pin == Some(false) {
            return Err(status_error(0x35, None));
        }
        let s = self.shared().await?;
        let hash = sha256(&[pin]);
        let enc = s.encrypt(&hash[..16])?;
        let mut params = vec![
            (int(1), int(s.protocol as i64)),
            (int(2), int(if self.info.pin_uv_auth_token { 9 } else { 5 })),
            (int(3), s.platform_key.clone()),
            (int(6), bytes(&enc)),
        ];
        if self.info.pin_uv_auth_token {
            // makeCredential (1) and getAssertion (2), for our RP only.
            params.push((int(9), int(0x03)));
            params.push((int(10), text(RP_ID)));
        }
        let r = self.call(CMD_CLIENT_PIN, Some(map(params))).await?;
        let token = s.decrypt(as_bytes(get_int(as_map(&r)?, 2))?)?;
        Ok((token, s))
    }

    /// Makes a credential with hmac-secret and returns its id.
    pub async fn make_credential(&mut self, pin: &[u8], label: &str) -> CoreResult<Vec<u8>> {
        self.check()?;
        let (token, s) = self.pin_token(pin).await?;
        let cdh: [u8; 32] = random_array()?;
        let user: [u8; 16] = random_array()?;
        let name: String = if label.trim().is_empty() {
            "Atropos vault".into()
        } else {
            label.chars().take(60).collect()
        };
        let r = self
            .call(
                CMD_MAKE_CREDENTIAL,
                Some(map(vec![
                    (int(1), bytes(&cdh)),
                    (
                        int(2),
                        map(vec![
                            (text("id"), text(RP_ID)),
                            (text("name"), text(RP_NAME)),
                        ]),
                    ),
                    (
                        int(3),
                        map(vec![
                            (text("id"), bytes(&user)),
                            (text("name"), text(&name)),
                            (text("displayName"), text(&name)),
                        ]),
                    ),
                    (
                        int(4),
                        Value::Array(vec![map(vec![
                            (text("alg"), int(-7)),
                            (text("type"), text("public-key")),
                        ])]),
                    ),
                    (int(6), map(vec![(text("hmac-secret"), Value::Bool(true))])),
                    (int(7), map(vec![(text("rk"), Value::Bool(false))])),
                    (int(8), bytes(&authenticate(s.protocol, &token, &cdh))),
                    (int(9), int(s.protocol as i64)),
                ])),
            )
            .await?;
        let auth_data = as_bytes(get_int(as_map(&r)?, 2))?;
        parse_attested(auth_data)
    }

    /// Asks the key for hmac-secret(`salt`) with one of `credentials`. Returns
    /// which credential answered and the 32-byte output.
    pub async fn hmac_secret(
        &mut self,
        pin: &[u8],
        credentials: &[Vec<u8>],
        salt: &[u8; 32],
    ) -> CoreResult<(Vec<u8>, Zeroizing<Vec<u8>>)> {
        self.check()?;
        if credentials.is_empty() {
            return Err(status_error(0x2E, None));
        }
        let (token, s) = self.pin_token(pin).await?;
        let limit = self.info.max_creds_in_list.unwrap_or(1).max(1) as usize;
        let mut last = status_error(0x2E, None);
        for group in credentials.chunks(limit) {
            let cdh: [u8; 32] = random_array()?;
            let salt_enc = s.encrypt(salt)?;
            let mut ext = vec![
                (int(1), s.platform_key.clone()),
                (int(2), bytes(&salt_enc)),
                (int(3), bytes(&s.authenticate(&salt_enc))),
            ];
            if s.protocol != 1 {
                ext.push((int(4), int(s.protocol as i64)));
            }
            let allow = group
                .iter()
                .map(|c| {
                    map(vec![
                        (text("id"), bytes(c)),
                        (text("type"), text("public-key")),
                    ])
                })
                .collect();
            let r = match self
                .call(
                    CMD_GET_ASSERTION,
                    Some(map(vec![
                        (int(1), text(RP_ID)),
                        (int(2), bytes(&cdh)),
                        (int(3), Value::Array(allow)),
                        (int(4), map(vec![(text("hmac-secret"), map(ext))])),
                        (int(6), bytes(&authenticate(s.protocol, &token, &cdh))),
                        (int(7), int(s.protocol as i64)),
                    ])),
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    if is_no_credentials(&e) {
                        last = e;
                        continue;
                    }
                    return Err(e);
                }
            };
            let m = as_map(&r)?;
            let used = match get_int(m, 1) {
                Some(Value::Map(c)) => as_bytes(get(c, &text("id")))?.to_vec(),
                _ if group.len() == 1 => group[0].clone(),
                _ => return Err(bad_reply()),
            };
            let auth_data = as_bytes(get_int(m, 2))?;
            let enc = parse_assertion_ext(auth_data)?;
            let out = s.decrypt(&enc)?;
            if out.len() != 32 {
                return Err(bad_reply());
            }
            return Ok((used, out));
        }
        Err(last)
    }
}

fn is_no_credentials(e: &CoreError) -> bool {
    matches!(e, CoreError::InvalidInput { message } if message == "this key was not added to this vault")
}

pub fn check_pin(pin: &[u8]) -> CoreResult<()> {
    let chars = std::str::from_utf8(pin)
        .map_err(|_| err("the PIN has characters the key cannot take"))?
        .chars()
        .count();
    if chars < 4 {
        return Err(err("the key's PIN needs at least 4 characters"));
    }
    if pin.len() > 63 {
        return Err(err("the key's PIN can be at most 63 bytes"));
    }
    Ok(())
}

/// Reads the credential id from makeCredential's authData and checks the
/// key turned hmac-secret on and verified the PIN.
fn parse_attested(a: &[u8]) -> CoreResult<Vec<u8>> {
    if a.len() < 37 + 18 {
        return Err(bad_reply());
    }
    if a[..32] != sha256(&[RP_ID.as_bytes()]) {
        return Err(bad_reply());
    }
    let flags = a[32];
    if flags & 0x40 == 0 {
        return Err(bad_reply());
    }
    if flags & 0x04 == 0 {
        return Err(err("the key did not check its PIN"));
    }
    let len = u16::from_be_bytes([a[53], a[54]]) as usize;
    let start = 55;
    let cred = a.get(start..start + len).ok_or_else(bad_reply)?.to_vec();
    let mut rest = Cursor::new(&a[start + len..]);
    let _pk: Value = ciborium::from_reader(&mut rest).map_err(|_| bad_reply())?;
    let hmac = if flags & 0x80 != 0 {
        let ext: Value = ciborium::from_reader(&mut rest).map_err(|_| bad_reply())?;
        ext.as_map()
            .and_then(|m| get(m, &text("hmac-secret")))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    } else {
        false
    };
    if !hmac {
        return Err(status_error(0x2B, None));
    }
    Ok(cred)
}

/// Reads the encrypted hmac-secret output from getAssertion's authData.
fn parse_assertion_ext(a: &[u8]) -> CoreResult<Vec<u8>> {
    if a.len() < 37 || a[..32] != sha256(&[RP_ID.as_bytes()]) {
        return Err(bad_reply());
    }
    let flags = a[32];
    if flags & 0x04 == 0 {
        return Err(err("the key did not check its PIN"));
    }
    if flags & 0x80 == 0 {
        return Err(status_error(0x2B, None));
    }
    let ext: Value = ciborium::from_reader(Cursor::new(&a[37..])).map_err(|_| bad_reply())?;
    let m = as_map(&ext)?;
    Ok(as_bytes(get(m, &text("hmac-secret")))?.to_vec())
}
