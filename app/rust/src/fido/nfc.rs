//! CTAP2 over ISO 7816 APDUs: NFC on phones and contactless readers.

use super::Link;
use crate::card::{command, Transport};
use crate::error::{CoreError, CoreResult};

const AID: [u8; 8] = [0xA0, 0x00, 0x00, 0x06, 0x47, 0x2F, 0x00, 0x01];

pub struct ApduLink<T: Transport>(pub T);

impl<T: Transport> ApduLink<T> {
    /// Selects the FIDO applet. Errors when the card has none.
    pub async fn select(mut t: T) -> CoreResult<Self> {
        let (_, sw) = command(&mut t, 0x00, 0xA4, 0x04, 0x00, &AID, true).await?;
        if sw != 0x9000 {
            return Err(CoreError::InvalidInput {
                message: "this card or key has no FIDO2 support".into(),
            });
        }
        Ok(Self(t))
    }
}

impl<T: Transport> Link for ApduLink<T> {
    async fn cbor(&mut self, request: Vec<u8>) -> CoreResult<Vec<u8>> {
        {
            let (mut body, mut sw) =
                command(&mut self.0, 0x80, 0x10, 0x00, 0x00, &request, true).await?;
            // 9100: still working (waiting for the PIN check); ask again.
            let mut rounds = 0;
            while sw == 0x9100 && rounds < 400 {
                rounds += 1;
                let (b, s) = command(&mut self.0, 0x80, 0x11, 0x00, 0x00, &[], true).await?;
                body = b;
                sw = s;
            }
            if sw != 0x9000 {
                return Err(CoreError::InvalidInput {
                    message: format!("the security key refused (status {sw:04X})"),
                });
            }
            Ok(body)
        }
    }
}
