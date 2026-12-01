//! USB security keys on Linux through /dev/hidraw. Most distributions let
//! the signed-in person open FIDO keys (systemd tags them with uaccess).
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use super::hid::{Reports, REPORT};
use crate::error::{CoreError, CoreResult};

const O_NONBLOCK: i32 = 0o4000;

/// (device path, name) of every FIDO key plugged in.
pub fn devices() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(dir) = fs::read_dir("/sys/class/hidraw") else {
        return out;
    };
    for e in dir.flatten() {
        let base = e.path();
        let Ok(desc) = fs::read(base.join("device/report_descriptor")) else {
            continue;
        };
        if !is_fido(&desc) {
            continue;
        }
        let name = fs::read_to_string(base.join("device/uevent"))
            .ok()
            .and_then(|u| {
                u.lines()
                    .find_map(|l| l.strip_prefix("HID_NAME=").map(str::to_string))
            })
            .unwrap_or_else(|| "Security key".into());
        let node = Path::new("/dev").join(e.file_name());
        out.push((node.to_string_lossy().into_owned(), name));
    }
    out.sort();
    out
}

/// The FIDO usage page (0xF1D0) in a HID report descriptor.
pub fn is_fido(desc: &[u8]) -> bool {
    desc.windows(3).any(|w| w == [0x06, 0xD0, 0xF1])
}

pub struct Hidraw(File);

impl Hidraw {
    pub fn open(path: &str) -> CoreResult<Self> {
        if !path.starts_with("/dev/hidraw") {
            return Err(CoreError::InvalidInput {
                message: "not a security key".into(),
            });
        }
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(O_NONBLOCK)
            .open(path)
            .map_err(|e| CoreError::InvalidInput {
                message: if e.kind() == ErrorKind::PermissionDenied {
                    "Linux does not let Atropos open this security key. Install your \
                     distribution's udev rules for FIDO keys (often the libfido2 or \
                     u2f-udev package), then plug it in again"
                        .into()
                } else {
                    format!("could not open the security key: {e}")
                },
            })?;
        Ok(Self(f))
    }
}

impl Reports for Hidraw {
    fn write(&mut self, report: [u8; REPORT]) -> impl Future<Output = CoreResult<()>> {
        let mut buf = [0u8; REPORT + 1];
        buf[1..].copy_from_slice(&report);
        let r = self.0.write_all(&buf).map_err(CoreError::from);
        async move { r }
    }

    fn read(&mut self) -> impl Future<Output = CoreResult<Option<[u8; REPORT]>>> {
        let started = Instant::now();
        let mut buf = [0u8; REPORT];
        let r = loop {
            match self.0.read(&mut buf) {
                Ok(n) if n >= REPORT => break Ok(Some(buf)),
                Ok(_) => break Ok(None),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if started.elapsed() > Duration::from_millis(200) {
                        break Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => break Err(e.into()),
            }
        };
        async move { r }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_fido_usage_page() {
        // YubiKey FIDO interface descriptor start.
        assert!(super::is_fido(&[0x06, 0xD0, 0xF1, 0x09, 0x01, 0xA1, 0x01]));
        assert!(!super::is_fido(&[0x05, 0x01, 0x09, 0x06]));
    }
}
