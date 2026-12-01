//! USB security keys on macOS through IOKit (hidapi).
use std::future::Future;
use std::sync::Mutex;

use hidapi::{HidApi, HidDevice};

use super::hid::{Reports, REPORT};
use crate::error::{CoreError, CoreResult};

static API: Mutex<Option<HidApi>> = Mutex::new(None);

fn with_api<T>(f: impl FnOnce(&mut HidApi) -> CoreResult<T>) -> CoreResult<T> {
    let mut g = API.lock().unwrap_or_else(|p| p.into_inner());
    if g.is_none() {
        *g = Some(HidApi::new().map_err(hid_err)?);
    }
    let api = g.as_mut().ok_or(CoreError::Crypto)?;
    api.refresh_devices().map_err(hid_err)?;
    f(api)
}

fn hid_err(e: hidapi::HidError) -> CoreError {
    CoreError::InvalidInput {
        message: format!("could not reach the security key: {e}"),
    }
}

/// (device path, name) of every FIDO key plugged in.
pub fn devices() -> Vec<(String, String)> {
    with_api(|api| {
        let mut out: Vec<(String, String)> = api
            .device_list()
            .filter(|d| d.usage_page() == 0xF1D0)
            .map(|d| {
                (
                    d.path().to_string_lossy().into_owned(),
                    d.product_string().unwrap_or("Security key").to_string(),
                )
            })
            .collect();
        out.sort();
        out.dedup_by(|a, b| a.0 == b.0);
        Ok(out)
    })
    .unwrap_or_default()
}

pub struct MacHid(HidDevice);

impl MacHid {
    pub fn open(path: &str) -> CoreResult<Self> {
        let c = std::ffi::CString::new(path).map_err(|_| CoreError::InvalidInput {
            message: "not a security key".into(),
        })?;
        with_api(|api| Ok(MacHid(api.open_path(&c).map_err(hid_err)?)))
    }
}

impl Reports for MacHid {
    fn write(&mut self, report: [u8; REPORT]) -> impl Future<Output = CoreResult<()>> {
        let mut buf = [0u8; REPORT + 1];
        buf[1..].copy_from_slice(&report);
        let r = self.0.write(&buf).map(|_| ()).map_err(hid_err);
        async move { r }
    }

    fn read(&mut self) -> impl Future<Output = CoreResult<Option<[u8; REPORT]>>> {
        let mut buf = [0u8; REPORT];
        let r = match self.0.read_timeout(&mut buf, 200) {
            Ok(n) if n >= REPORT => Ok(Some(buf)),
            Ok(_) => Ok(None),
            Err(e) => Err(hid_err(e)),
        };
        async move { r }
    }
}
