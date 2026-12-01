//! CTAPHID: CTAP2 over USB HID, in 64-byte reports.
use std::future::Future;
use std::time::{Duration, Instant};

use super::Link;
use crate::crypto::random_array;
use crate::error::{CoreError, CoreResult};

pub const REPORT: usize = 64;
const BROADCAST: [u8; 4] = [0xFF; 4];
const INIT: u8 = 0x86;
const CBOR: u8 = 0x90;
const ERROR: u8 = 0xBF;
const KEEPALIVE: u8 = 0xBB;
/// How long to wait for the person to enter the PIN and touch the key.
const TIMEOUT: Duration = Duration::from_secs(40);

/// Raw HID reports to and from one key.
pub trait Reports {
    fn write(&mut self, report: [u8; REPORT]) -> impl Future<Output = CoreResult<()>>;
    /// The next report, or `None` after a short wait with nothing.
    fn read(&mut self) -> impl Future<Output = CoreResult<Option<[u8; REPORT]>>>;
}

fn gone() -> CoreError {
    CoreError::InvalidInput {
        message: "the security key stopped answering. Plug it in again and retry".into(),
    }
}

pub struct HidLink<R: Reports> {
    reports: R,
    cid: [u8; 4],
}

impl<R: Reports> HidLink<R> {
    /// Opens a channel on the key.
    pub async fn open(mut reports: R) -> CoreResult<Self> {
        let nonce: [u8; 8] = random_array()?;
        let reply = exchange(&mut reports, BROADCAST, INIT, &nonce).await?;
        if reply.len() < 17 || reply[..8] != nonce {
            return Err(gone());
        }
        let mut cid = [0u8; 4];
        cid.copy_from_slice(&reply[8..12]);
        Ok(Self { reports, cid })
    }
}

impl<R: Reports> Link for HidLink<R> {
    fn cbor(&mut self, request: Vec<u8>) -> impl Future<Output = CoreResult<Vec<u8>>> {
        let cid = self.cid;
        async move { exchange(&mut self.reports, cid, CBOR, &request).await }
    }
}

/// Splits a message into reports.
pub fn frames(cid: [u8; 4], cmd: u8, data: &[u8]) -> CoreResult<Vec<[u8; REPORT]>> {
    if data.len() > 7609 {
        return Err(CoreError::InvalidInput {
            message: "message too long for the security key".into(),
        });
    }
    let mut out = Vec::new();
    let mut r = [0u8; REPORT];
    r[..4].copy_from_slice(&cid);
    r[4] = cmd;
    r[5] = (data.len() >> 8) as u8;
    r[6] = data.len() as u8;
    let first = data.len().min(REPORT - 7);
    r[7..7 + first].copy_from_slice(&data[..first]);
    out.push(r);
    for (seq, chunk) in data[first..].chunks(REPORT - 5).enumerate() {
        let mut r = [0u8; REPORT];
        r[..4].copy_from_slice(&cid);
        r[4] = seq as u8;
        r[5..5 + chunk.len()].copy_from_slice(chunk);
        out.push(r);
    }
    Ok(out)
}

async fn exchange<R: Reports>(
    reports: &mut R,
    cid: [u8; 4],
    cmd: u8,
    data: &[u8],
) -> CoreResult<Vec<u8>> {
    for f in frames(cid, cmd, data)? {
        reports.write(f).await?;
    }
    let started = Instant::now();
    // First packet of the answer, skipping keep-alives and other channels.
    let (len, mut body) = loop {
        if started.elapsed() > TIMEOUT {
            return Err(super::status_error(0x2F, None));
        }
        let Some(r) = reports.read().await? else {
            continue;
        };
        if r[..4] != cid {
            continue;
        }
        match r[4] {
            KEEPALIVE => continue,
            ERROR => return Err(super::status_error(r[7], None)),
            c if c == cmd => {
                let len = ((r[5] as usize) << 8) | r[6] as usize;
                let take = len.min(REPORT - 7);
                break (len, r[7..7 + take].to_vec());
            }
            _ => return Err(gone()),
        }
    };
    let mut seq = 0u8;
    while body.len() < len {
        if started.elapsed() > TIMEOUT {
            return Err(gone());
        }
        let Some(r) = reports.read().await? else {
            continue;
        };
        if r[..4] != cid {
            continue;
        }
        if r[4] != seq {
            return Err(gone());
        }
        seq = seq.wrapping_add(1);
        let take = (len - body.len()).min(REPORT - 5);
        body.extend_from_slice(&r[5..5 + take]);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_and_number() {
        let data: Vec<u8> = (0..200u8).collect();
        let f = frames([1, 2, 3, 4], CBOR, &data).unwrap();
        assert_eq!(f.len(), 1 + (200usize - 57).div_ceil(59));
        assert_eq!(f[0][4], CBOR);
        assert_eq!(f[0][6], 200);
        assert_eq!(f[1][4], 0);
        assert_eq!(f[2][4], 1);
        assert_eq!(f[1][5], 57);
    }
}
