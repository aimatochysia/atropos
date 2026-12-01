//! Security keys on Windows. Since Windows 10 1903, only the system's own
//! WebAuthn service may talk to FIDO keys, so Atropos asks it through
//! webauthn.dll. Windows shows its own dialog for the PIN and the touch, and
//! turns the PRF input into the hmac-secret salt the same way
//! [`super::prf_salt`] does, so a key added on Windows also opens the vault
//! on Android, Linux and macOS, and the other way round.
#![allow(unsafe_code)]

use windows::core::{BOOL, HSTRING, PCWSTR};
use windows::Win32::Networking::WindowsWebServices::*;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use zeroize::Zeroizing;

use super::RP_ID;
use crate::crypto::random_array;
use crate::error::{CoreError, CoreResult};

const TIMEOUT_MS: u32 = 60_000;

fn err(message: impl Into<String>) -> CoreError {
    CoreError::InvalidInput {
        message: message.into(),
    }
}

fn win_err(e: windows::core::Error) -> CoreError {
    let code = e.code().0 as u32;
    // NTE_USER_CANCELLED and the "operation was cancelled" DOM error.
    if code == 0x8009_0036 || code == 0x8007_04C7 {
        return err("cancelled");
    }
    let name = unsafe {
        let p = WebAuthNGetErrorName(e.code());
        if p.is_null() {
            String::new()
        } else {
            p.to_string().unwrap_or_default()
        }
    };
    match name.as_str() {
        "NotAllowedError" => err("cancelled, or the key was not touched in time"),
        "InvalidStateError" => err("this key was not added to this vault"),
        "NotSupportedError" => err("this key does not support what Atropos needs (hmac-secret)"),
        _ => err(format!(
            "Windows could not use the security key: {}",
            e.message()
        )),
    }
}

/// True when this Windows can return hmac-secret answers (Windows 11 or a
/// recent Windows 10).
pub fn available() -> bool {
    unsafe { WebAuthNGetApiVersionNumber() >= WEBAUTHN_API_VERSION_4 }
}

fn need() -> CoreResult<()> {
    if available() {
        Ok(())
    } else {
        Err(err(
            "this version of Windows cannot use security keys this way. Update Windows, or \
             unlock with the key on another device",
        ))
    }
}

fn client_data(kind: &str) -> CoreResult<Vec<u8>> {
    let challenge: [u8; 32] = random_array()?;
    let b64 = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, challenge);
    Ok(format!(
        r#"{{"type":"{kind}","challenge":"{b64}","origin":"https://{RP_ID}","crossOrigin":false}}"#
    )
    .into_bytes())
}

/// Makes a credential with hmac-secret on a key Windows asks the person to
/// use. Returns the credential id.
pub fn make_credential(label: &str) -> CoreResult<Vec<u8>> {
    need()?;
    let rp_id = HSTRING::from(RP_ID);
    let rp_name = HSTRING::from("Atropos");
    let name = HSTRING::from(if label.trim().is_empty() {
        "Atropos vault"
    } else {
        label
    });
    let mut user_id: [u8; 16] = random_array()?;
    let mut cd = client_data("webauthn.create")?;
    let mut param = WEBAUTHN_COSE_CREDENTIAL_PARAMETER {
        dwVersion: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
        pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
        lAlg: WEBAUTHN_COSE_ALGORITHM_ECDSA_P256_WITH_SHA256,
    };
    let rp = WEBAUTHN_RP_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
        pwszId: PCWSTR(rp_id.as_ptr()),
        pwszName: PCWSTR(rp_name.as_ptr()),
        pwszIcon: PCWSTR::null(),
    };
    let user = WEBAUTHN_USER_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
        cbId: user_id.len() as u32,
        pbId: user_id.as_mut_ptr(),
        pwszName: PCWSTR(name.as_ptr()),
        pwszIcon: PCWSTR::null(),
        pwszDisplayName: PCWSTR(name.as_ptr()),
    };
    let params = WEBAUTHN_COSE_CREDENTIAL_PARAMETERS {
        cCredentialParameters: 1,
        pCredentialParameters: &mut param,
    };
    let client = WEBAUTHN_CLIENT_DATA {
        dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
        cbClientDataJSON: cd.len() as u32,
        pbClientDataJSON: cd.as_mut_ptr(),
        pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
    };
    let mut hmac_on = BOOL::from(true);
    let mut ext = WEBAUTHN_EXTENSION {
        pwszExtensionIdentifier: WEBAUTHN_EXTENSIONS_IDENTIFIER_HMAC_SECRET,
        cbExtension: std::mem::size_of::<BOOL>() as u32,
        pvExtension: &mut hmac_on as *mut BOOL as *mut _,
    };
    let options = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS {
        dwVersion: WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_6,
        dwTimeoutMilliseconds: TIMEOUT_MS,
        Extensions: WEBAUTHN_EXTENSIONS {
            cExtensions: 1,
            pExtensions: &mut ext,
        },
        dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM,
        bRequireResidentKey: BOOL::from(false),
        dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
        dwAttestationConveyancePreference: 1, // none
        bEnablePrf: BOOL::from(true),
        ..Default::default()
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        let att =
            WebAuthNAuthenticatorMakeCredential(hwnd, &rp, &user, &params, &client, Some(&options))
                .map_err(win_err)?;
        let a = &*att;
        let id = std::slice::from_raw_parts(a.pbCredentialId, a.cbCredentialId as usize).to_vec();
        WebAuthNFreeCredentialAttestation(Some(att));
        if id.is_empty() {
            return Err(err("Windows did not return the new key's id"));
        }
        Ok(id)
    }
}

/// Asks a key holding one of `credentials` for its PRF answer to `input`.
/// Returns which credential answered and the 32-byte output.
pub fn hmac_secret(
    credentials: &[Vec<u8>],
    input: &[u8; 32],
) -> CoreResult<(Vec<u8>, Zeroizing<Vec<u8>>)> {
    need()?;
    if credentials.is_empty() {
        return Err(err("this key was not added to this vault"));
    }
    let rp_id = HSTRING::from(RP_ID);
    let mut ids: Vec<Vec<u8>> = credentials.to_vec();
    let mut creds: Vec<WEBAUTHN_CREDENTIAL> = ids
        .iter_mut()
        .map(|id| WEBAUTHN_CREDENTIAL {
            dwVersion: WEBAUTHN_CREDENTIAL_CURRENT_VERSION,
            cbId: id.len() as u32,
            pbId: id.as_mut_ptr(),
            pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
        })
        .collect();
    let mut cd = client_data("webauthn.get")?;
    let client = WEBAUTHN_CLIENT_DATA {
        dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
        cbClientDataJSON: cd.len() as u32,
        pbClientDataJSON: cd.as_mut_ptr(),
        pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
    };
    let mut first = *input;
    let mut salt = WEBAUTHN_HMAC_SECRET_SALT {
        cbFirst: 32,
        pbFirst: first.as_mut_ptr(),
        cbSecond: 0,
        pbSecond: std::ptr::null_mut(),
    };
    let mut salts = WEBAUTHN_HMAC_SECRET_SALT_VALUES {
        pGlobalHmacSalt: &mut salt,
        cCredWithHmacSecretSaltList: 0,
        pCredWithHmacSecretSaltList: std::ptr::null_mut(),
    };
    let options = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
        dwVersion: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_6,
        dwTimeoutMilliseconds: TIMEOUT_MS,
        CredentialList: WEBAUTHN_CREDENTIALS {
            cCredentials: creds.len() as u32,
            pCredentials: creds.as_mut_ptr(),
        },
        dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM,
        dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
        pHmacSecretSaltValues: &mut salts,
        ..Default::default()
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        let a = WebAuthNAuthenticatorGetAssertion(
            hwnd,
            PCWSTR(rp_id.as_ptr()),
            &client,
            Some(&options),
        )
        .map_err(win_err)?;
        let r = &*a;
        let used =
            std::slice::from_raw_parts(r.Credential.pbId, r.Credential.cbId as usize).to_vec();
        let out = if r.dwVersion >= WEBAUTHN_ASSERTION_VERSION_3 && !r.pHmacSecret.is_null() {
            let s = &*r.pHmacSecret;
            Zeroizing::new(std::slice::from_raw_parts(s.pbFirst, s.cbFirst as usize).to_vec())
        } else {
            Zeroizing::new(Vec::new())
        };
        WebAuthNFreeAssertion(a);
        if out.len() != 32 {
            return Err(err(
                "the key did not return its secret. It may not support hmac-secret",
            ));
        }
        Ok((used, out))
    }
}
