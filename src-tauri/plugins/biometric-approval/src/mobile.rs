use serde::de::DeserializeOwned;
use tauri::{
    plugin::{PluginApi, PluginHandle},
    AppHandle, Runtime,
};

use crate::{AuthenticateArgs, AuthenticateResponse};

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
    pub async fn authenticate(
        &self,
        args: AuthenticateArgs,
    ) -> Result<AuthenticateResponse, String> {
        // The Kotlin side resolves only on BiometricPrompt success and
        // rejects with a stable code (cancelled / unavailable / failed),
        // which the frontend turns into Arabic.
        self.0
            .run_mobile_plugin_async::<AuthenticateResponse>(
                "authenticate",
                serde_json::json!({
                    "title": args.title,
                    "subtitle": args.subtitle.unwrap_or_default(),
                }),
            )
            .await
            .map_err(|error| error.to_string())
    }
}
