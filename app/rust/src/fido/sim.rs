//! A software FIDO2 key for tests: enough of CTAP 2.1 (getInfo, clientPIN
//! with protocols 1 and 2, makeCredential and getAssertion with
//! hmac-secret) to drive the real client code end to end.
use std::future::Future;
use std::io::Cursor;

use aws_lc_rs::agreement::{self, PrivateKey, UnparsedPublicKey, ECDH_P256};
use ciborium::value::Value;

use super::*;

pub struct SimKey {
    pub protocols: Vec<u32>,
    pub pin: Option<Vec<u8>>,
    pub retries: u32,
    /// Master secret: credential ids are derived from it, so the key keeps
    /// no list (like a real non-resident credential).
    master: [u8; 32],
    token: [u8; 32],
    agreement: PrivateKey,
    agreement_pub: Vec<u8>,
    pub assertions: u32,
}

fn reply(status: u8, v: Option<Value>) -> Vec<u8> {
    let mut out = vec![status];
    if let Some(v) = v {
        ciborium::into_writer(&v, &mut out).unwrap();
    }
    out
}

impl SimKey {
    pub fn new(protocols: Vec<u32>, pin: Option<&str>) -> Self {
        let agreement = PrivateKey::generate(&ECDH_P256).unwrap();
        let agreement_pub = agreement.compute_public_key().unwrap().as_ref().to_vec();
        Self {
            protocols,
            pin: pin.map(|p| p.as_bytes().to_vec()),
            retries: 8,
            master: random_array().unwrap(),
            token: random_array().unwrap(),
            agreement,
            agreement_pub,
            assertions: 0,
        }
    }

    fn shared(&mut self, protocol: u32, platform: &Value) -> Option<Shared> {
        let peer = cose_point(platform).ok()?;
        let z = agreement::agree(
            &self.agreement,
            UnparsedPublicKey::new(&ECDH_P256, &peer),
            (),
            |z| Ok(z.to_vec()),
        )
        .ok()?;
        let z = z.as_slice();
        let (hmac_key, aes_key) = if protocol == 1 {
            let k = Zeroizing::new(sha256(&[z]));
            (k.clone(), k)
        } else {
            (
                hkdf256(z, b"CTAP2 HMAC key").ok()?,
                hkdf256(z, b"CTAP2 AES key").ok()?,
            )
        };
        Some(Shared {
            protocol,
            hmac_key,
            aes_key,
            platform_key: Value::Null,
        })
    }

    fn cred_secret(&self, cred: &[u8]) -> [u8; 32] {
        hmac256(&self.master, &[b"cred".as_slice(), cred].concat())
    }

    fn handle(&mut self, req: &[u8]) -> Vec<u8> {
        let (cmd, body) = req.split_first().unwrap();
        let params: Option<Value> = if body.is_empty() {
            None
        } else {
            Some(ciborium::from_reader(Cursor::new(body)).unwrap())
        };
        let m: Vec<(Value, Value)> = params
            .as_ref()
            .and_then(|p| p.as_map().cloned())
            .unwrap_or_default();
        match *cmd {
            CMD_GET_INFO => reply(
                0,
                Some(map(vec![
                    (
                        int(1),
                        Value::Array(vec![text("FIDO_2_0"), text("FIDO_2_1")]),
                    ),
                    (int(2), Value::Array(vec![text("hmac-secret")])),
                    (
                        int(4),
                        map(vec![
                            (text("clientPin"), Value::Bool(self.pin.is_some())),
                            (text("pinUvAuthToken"), Value::Bool(true)),
                        ]),
                    ),
                    (int(5), int(1200)),
                    (
                        int(6),
                        Value::Array(self.protocols.iter().map(|p| int(*p as i64)).collect()),
                    ),
                    (int(7), int(2)),
                ])),
            ),
            CMD_CLIENT_PIN => self.client_pin(&m),
            CMD_MAKE_CREDENTIAL => self.make_credential(&m),
            CMD_GET_ASSERTION => self.get_assertion(&m),
            _ => reply(0x01, None),
        }
    }

    fn protocol_of(&self, m: &[(Value, Value)]) -> Option<u32> {
        let p = as_u32(get_int(m, 1))?;
        self.protocols.contains(&p).then_some(p)
    }

    fn client_pin(&mut self, m: &[(Value, Value)]) -> Vec<u8> {
        let Some(protocol) = self.protocol_of(m) else {
            return reply(0x02, None);
        };
        match as_u32(get_int(m, 2)) {
            Some(1) => reply(0, Some(map(vec![(int(3), int(self.retries as i64))]))),
            Some(2) => reply(0, Some(map(vec![(int(1), cose_key(&self.agreement_pub))]))),
            Some(3) => {
                if self.pin.is_some() {
                    return reply(0x30, None);
                }
                let Some(s) = self.shared(protocol, get_int(m, 3).unwrap()) else {
                    return reply(0x02, None);
                };
                let enc = as_bytes(get_int(m, 5)).unwrap();
                if s.authenticate(enc) != as_bytes(get_int(m, 4)).unwrap() {
                    return reply(0x33, None);
                }
                let padded = s.decrypt(enc).unwrap();
                let pin: Vec<u8> = padded.iter().copied().take_while(|b| *b != 0).collect();
                if pin.len() < 4 {
                    return reply(0x37, None);
                }
                self.pin = Some(pin);
                reply(0, None)
            }
            Some(5) | Some(9) => {
                let Some(pin) = self.pin.clone() else {
                    return reply(0x35, None);
                };
                if self.retries == 0 {
                    return reply(0x32, None);
                }
                let Some(s) = self.shared(protocol, get_int(m, 3).unwrap()) else {
                    return reply(0x02, None);
                };
                let hash = s.decrypt(as_bytes(get_int(m, 6)).unwrap()).unwrap();
                if hash[..] != sha256(&[&pin])[..16] {
                    self.retries -= 1;
                    return reply(0x31, None);
                }
                self.retries = 8;
                self.token = random_array().unwrap();
                let enc = s.encrypt(&self.token).unwrap();
                reply(0, Some(map(vec![(int(2), bytes(&enc))])))
            }
            _ => reply(0x02, None),
        }
    }

    fn check_token(&self, m: &[(Value, Value)], cdh: &[u8], auth_key: i64, proto_key: i64) -> bool {
        let Some(protocol) = as_u32(get_int(m, proto_key)) else {
            return false;
        };
        let Ok(param) = as_bytes(get_int(m, auth_key)) else {
            return false;
        };
        authenticate(protocol, &self.token, cdh) == param
    }

    fn auth_data(&self, flags: u8, rest: &[u8]) -> Vec<u8> {
        let mut a = sha256(&[RP_ID.as_bytes()]).to_vec();
        a.push(flags);
        a.extend_from_slice(&1u32.to_be_bytes());
        a.extend_from_slice(rest);
        a
    }

    fn make_credential(&mut self, m: &[(Value, Value)]) -> Vec<u8> {
        let cdh = as_bytes(get_int(m, 1)).unwrap().to_vec();
        if !self.check_token(m, &cdh, 8, 9) {
            return reply(0x33, None);
        }
        let cred: [u8; 48] = random_array().unwrap();
        let mut att = vec![0u8; 16];
        att.extend_from_slice(&(cred.len() as u16).to_be_bytes());
        att.extend_from_slice(&cred);
        let pk = cose_key(&self.agreement_pub);
        ciborium::into_writer(&pk, &mut att).unwrap();
        ciborium::into_writer(
            &map(vec![(text("hmac-secret"), Value::Bool(true))]),
            &mut att,
        )
        .unwrap();
        let a = self.auth_data(0x01 | 0x04 | 0x40 | 0x80, &att);
        reply(
            0,
            Some(map(vec![
                (int(1), text("none")),
                (int(2), bytes(&a)),
                (int(3), map(vec![])),
            ])),
        )
    }

    fn get_assertion(&mut self, m: &[(Value, Value)]) -> Vec<u8> {
        let cdh = as_bytes(get_int(m, 2)).unwrap().to_vec();
        if !self.check_token(m, &cdh, 6, 7) {
            return reply(0x33, None);
        }
        // Credential ids are random here; accept any 48-byte id that a
        // previous make_credential produced is not tracked, so a "foreign"
        // id is one that is not 48 bytes long.
        let Some(Value::Array(allow)) = get_int(m, 3) else {
            return reply(0x2E, None);
        };
        let Some(cred) = allow
            .iter()
            .filter_map(|c| c.as_map())
            .filter_map(|c| as_bytes(get(c, &text("id"))).ok())
            .find(|id| id.len() == 48)
            .map(|id| id.to_vec())
        else {
            return reply(0x2E, None);
        };
        let ext = get_int(m, 4)
            .and_then(Value::as_map)
            .and_then(|e| get(e, &text("hmac-secret")))
            .and_then(Value::as_map)
            .unwrap()
            .clone();
        let protocol = as_u32(get_int(&ext, 4)).unwrap_or(1);
        let Some(s) = self.shared(protocol, get_int(&ext, 1).unwrap()) else {
            return reply(0x02, None);
        };
        let salt_enc = as_bytes(get_int(&ext, 2)).unwrap();
        if s.authenticate(salt_enc) != as_bytes(get_int(&ext, 3)).unwrap() {
            return reply(0x33, None);
        }
        let salt = s.decrypt(salt_enc).unwrap();
        let out = hmac256(&self.cred_secret(&cred), &salt);
        let mut ext_out = Vec::new();
        ciborium::into_writer(
            &map(vec![(
                text("hmac-secret"),
                bytes(&s.encrypt(&out).unwrap()),
            )]),
            &mut ext_out,
        )
        .unwrap();
        self.assertions += 1;
        let a = self.auth_data(0x01 | 0x04 | 0x80, &ext_out);
        reply(
            0,
            Some(map(vec![
                (
                    int(1),
                    map(vec![
                        (text("id"), bytes(&cred)),
                        (text("type"), text("public-key")),
                    ]),
                ),
                (int(2), bytes(&a)),
                (int(3), bytes(&[0u8; 8])),
            ])),
        )
    }
}

impl Link for &mut SimKey {
    fn cbor(&mut self, request: Vec<u8>) -> impl Future<Output = CoreResult<Vec<u8>>> {
        let r = self.handle(&request);
        async move { Ok(r) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::card::sim::block_on as block;

    #[test]
    fn make_and_use_a_credential_with_both_pin_protocols() {
        for protocols in [vec![1], vec![1, 2]] {
            let mut key = SimKey::new(protocols, Some("1234"));
            let salt = prf_salt(&prf_input(b"vault"));
            let cred = block(async {
                let mut c = Client::new(&mut key).await.unwrap();
                c.make_credential(b"1234", "My vault").await.unwrap()
            });
            let (used, out) = block(async {
                let mut c = Client::new(&mut key).await.unwrap();
                c.hmac_secret(b"1234", &[vec![9u8; 10], cred.clone()], &salt)
                    .await
                    .unwrap()
            });
            assert_eq!(used, cred);
            assert_eq!(out.len(), 32);
            // Same salt, same answer.
            let (_, again) = block(async {
                let mut c = Client::new(&mut key).await.unwrap();
                c.hmac_secret(b"1234", std::slice::from_ref(&cred), &salt)
                    .await
                    .unwrap()
            });
            assert_eq!(out, again);
        }
    }

    #[test]
    fn wrong_pin_counts_down_and_set_pin_works() {
        let mut key = SimKey::new(vec![2], None);
        let e = block(async {
            let mut c = Client::new(&mut key).await.unwrap();
            c.make_credential(b"1234", "").await.unwrap_err()
        });
        assert!(e.to_string().contains("no PIN"), "{e}");
        block(async {
            let mut c = Client::new(&mut key).await.unwrap();
            c.set_pin(b"4321").await.unwrap();
        });
        assert_eq!(key.pin.as_deref(), Some(b"4321".as_slice()));
        let e = block(async {
            let mut c = Client::new(&mut key).await.unwrap();
            c.make_credential(b"0000", "").await.unwrap_err()
        });
        assert!(e.to_string().contains("7 tries left"), "{e}");
        assert!(check_pin(b"12").is_err());
    }
}
