use serde::de::DeserializeOwned;
use tauri::{
    plugin::{PluginApi, PluginHandle},
    AppHandle, Runtime,
};

use crate::{EnsureApproverKeyResponse, SignChallengeResponse};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "app.mshop.biometricapproval";

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> Result<BiometricApproval<R>, Box<dyn std::error::Error>> {
    #[cfg(target_os = "android")]
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "BiometricApprovalPlugin")?;
    #[cfg(not(target_os = "android"))]
    let handle = {
        let _ = api;
        return Err("BIOMETRIC_UNAVAILABLE".into());
    };
    Ok(BiometricApproval(handle))
}

pub struct BiometricApproval<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> BiometricApproval<R> {
    pub async fn ensure_approver_key(&self) -> Result<EnsureApproverKeyResponse, String> {
        // The Kotlin side generates the Keystore key if absent (or
        // regenerates an enrollment-invalidated one, reported as
        // `changed`) and resolves with the public half only.
        self.0
            .run_mobile_plugin_async::<EnsureApproverKeyResponse>(
                "ensureApproverKey",
                serde_json::json!({}),
            )
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn sign_challenge(
        &self,
        title: String,
        subtitle: Option<String>,
        challenge: String,
    ) -> Result<SignChallengeResponse, String> {
        // The Kotlin side resolves only after BiometricPrompt success,
        // with the CryptoObject signature over the challenge; every
        // other outcome rejects with a stable code (cancelled /
        // unavailable / failed / key-invalidated) for the frontend.
        self.0
            .run_mobile_plugin_async::<SignChallengeResponse>(
                "signChallenge",
                serde_json::json!({
                    "title": title,
                    "subtitle": subtitle.unwrap_or_default(),
                    "challenge": challenge,
                }),
            )
            .await
            .map_err(|error| error.to_string())
    }
}
