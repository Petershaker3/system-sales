//! Native biometric prompt for owner approval (`0070`, `ADR-062`).
//!
//! One command, `authenticate`: on Android it shows the system
//! `BiometricPrompt` (fingerprint or face, biometric only — no
//! device-credential fallback, because the PIN on the PC is the fallback
//! and a phone PIN typed in front of the counter is what this feature
//! exists to avoid). On desktop it answers `BIOMETRIC_UNAVAILABLE`
//! immediately, so the same frontend code runs everywhere and the PIN
//! prompt simply stands alone.
//!
//! The prompt is a presence gate in the app flow, not a cryptographic
//! binding: the decision signature is made by the app's Rust side from
//! the paired device secret after this command succeeds. A Keystore key
//! unlocked by the biometric would bind the two cryptographically; that
//! is recorded as future hardening in `ADR-062`, not silently claimed.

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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateArgs {
    pub title: String,
    pub subtitle: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateResponse {
    pub authenticated: bool,
}

#[tauri::command]
async fn authenticate<R: Runtime>(
    app: tauri::AppHandle<R>,
    args: AuthenticateArgs,
) -> Result<AuthenticateResponse, String> {
    #[cfg(mobile)]
    {
        let plugin = app.state::<BiometricApproval<R>>();
        return plugin.authenticate(args).await;
    }
    #[cfg(not(mobile))]
    {
        let _ = (app, args);
        Err("BIOMETRIC_UNAVAILABLE".to_string())
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("biometric-approval")
        .invoke_handler(tauri::generate_handler![authenticate])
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
