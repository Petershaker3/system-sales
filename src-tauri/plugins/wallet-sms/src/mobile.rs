use serde::de::DeserializeOwned;
use tauri::{
    plugin::{PluginApi, PluginHandle},
    AppHandle, Runtime,
};

use crate::{DrainResponse, SmsStatusResponse};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "app.mshop.walletsms";

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> Result<WalletSms<R>, Box<dyn std::error::Error>> {
    #[cfg(target_os = "android")]
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "WalletSmsPlugin")?;
    #[cfg(not(target_os = "android"))]
    let handle = {
        let _ = api;
        return Err("SMS_UNAVAILABLE".into());
    };
    Ok(WalletSms(handle))
}

pub struct WalletSms<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> WalletSms<R> {
    pub async fn sms_status(&self) -> Result<SmsStatusResponse, String> {
        self.0
            .run_mobile_plugin_async("smsStatus", serde_json::json!({}))
            .await
            .map_err(|e| e.to_string())
    }
    pub async fn request_sms_permission(&self) -> Result<SmsStatusResponse, String> {
        self.0
            .run_mobile_plugin_async("requestSmsPermission", serde_json::json!({}))
            .await
            .map_err(|e| e.to_string())
    }
    pub async fn set_sms_opt_in(&self, enabled: bool) -> Result<SmsStatusResponse, String> {
        self.0
            .run_mobile_plugin_async("setSmsOptIn", serde_json::json!({ "enabled": enabled }))
            .await
            .map_err(|e| e.to_string())
    }
    pub async fn ack_wallet_sms(&self, identity: String) -> Result<SmsStatusResponse, String> {
        self.0
            .run_mobile_plugin_async("ackWalletSms", serde_json::json!({ "identity": identity }))
            .await
            .map_err(|e| e.to_string())
    }
    pub async fn drain_wallet_sms(&self, since_ms: i64) -> Result<DrainResponse, String> {
        self.0
            .run_mobile_plugin_async("drainWalletSms", serde_json::json!({ "sinceMs": since_ms }))
            .await
            .map_err(|e| e.to_string())
    }
}
