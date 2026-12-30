//! Native biometric signing for owner approval (`0071`, `ADR-062`).
//!
//! Two commands, both Android-only in effect:
//!
//! * `ensure_approver_key` — the EC P-256 public key (base64 SPKI DER) of
//!   the handset's Android Keystore approver key, generating it if absent
//!   and regenerating (reported as `changed`) if a new biometric
//!   enrollment invalidated it. The private key never leaves the
//!   Keystore; this command only exports the public half for registration
//!   with the PC.
//! * `sign_challenge` — show the system `BiometricPrompt`
//!   (`BIOMETRIC_STRONG` only, no device-credential fallback: the PIN on
//!   the PC is the fallback) with the signing operation as its
//!   `CryptoObject`, and return the ECDSA signature over the challenge.
//!   Android unlocks the Keystore key for that one prompt only, so the
//!   signature cannot be produced by app code — JS or Rust — without the
//!   owner's finger/face. That is the cryptographic binding `0070`
//!   lacked: previously the prompt was a UI gate and Rust HMAC-signed the
//!   decision from the device secret afterwards.
//!
//! On desktop both answer `BIOMETRIC_UNAVAILABLE` immediately, so the
//! same frontend code runs everywhere and the PIN prompt stands alone.

use serde::{Deserialize, Serialize};
use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime,
};
#[cfg(mobile)]
use tauri::Manager;

#[cfg(mobile)]
mod mobile;
#[cfg(mobile)]
use mobile::BiometricApproval;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnsureApproverKeyResponse {
    /// Base64 SPKI DER of the Keystore approver public key.
    pub public_key: String,
    /// Hex SHA-256 of that DER — the identity settings shows the owner.
    pub fingerprint: String,
    /// The previous key was invalidated (new biometric enrollment) and
    /// this is a fresh one: re-register, and the owner re-designates.
    pub changed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignChallengeResponse {
    /// Base64 DER ECDSA signature (SHA256withECDSA) over the challenge.
    pub signature: String,
}

#[tauri::command]
async fn ensure_approver_key<R: Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<EnsureApproverKeyResponse, String> {
    #[cfg(mobile)]
    {
        let plugin = app.state::<BiometricApproval<R>>();
        return plugin.ensure_approver_key().await;
    }
    #[cfg(not(mobile))]
    {
        let _ = app;
        Err("BIOMETRIC_UNAVAILABLE".to_string())
    }
}

#[tauri::command]
async fn sign_challenge<R: Runtime>(
    app: tauri::AppHandle<R>,
    title: String,
    subtitle: Option<String>,
    challenge: String,
) -> Result<SignChallengeResponse, String> {
    #[cfg(mobile)]
    {
        let plugin = app.state::<BiometricApproval<R>>();
        return plugin.sign_challenge(title, subtitle, challenge).await;
    }
    #[cfg(not(mobile))]
    {
        let _ = (app, title, subtitle, challenge);
        Err("BIOMETRIC_UNAVAILABLE".to_string())
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("biometric-approval")
        .invoke_handler(tauri::generate_handler![
            ensure_approver_key,
            sign_challenge
        ])
        .setup(|app, api| {
            #[cfg(mobile)]
            {
                let plugin = mobile::init(app, api)?;
                app.manage(plugin);
            }
            #[cfg(not(mobile))]
            {
                let _ = (app, api);
            }
            Ok(())
        })
        .build()
}
