//! Opt-in wallet/bank SMS reader for the companion (`0073`).
//!
//! Android-only in effect. Nothing is read until the owner enables the
//! link in the app and grants the runtime SMS permission; the Kotlin
//! side only ever returns messages from the three allowlisted senders
//! (VF-Cash, et money, QNB EGYPT). Parsing happens in the frontend and
//! the raw body never leaves the phone — only the parsed operation is
//! pushed to the shop PC. On desktop every command answers
//! `SMS_UNAVAILABLE`.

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
use mobile::WalletSms;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmsStatusResponse {
    pub granted: bool,
    pub opted_in: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawWalletSms {
    pub identity: String,
    pub sender: String,
    pub body: String,
    pub date_ms: i64,
    pub subscription_id: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrainResponse {
    pub messages: Vec<RawWalletSms>,
}

macro_rules! unavailable {
    ($app:expr) => {{
        let _ = $app;
        Err("SMS_UNAVAILABLE".to_string())
    }};
}

#[tauri::command]
async fn sms_status<R: Runtime>(app: tauri::AppHandle<R>) -> Result<SmsStatusResponse, String> {
    #[cfg(mobile)]
    {
        return app.state::<WalletSms<R>>().sms_status().await;
    }
    #[cfg(not(mobile))]
    unavailable!(app)
}

#[tauri::command]
async fn request_sms_permission<R: Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<SmsStatusResponse, String> {
    #[cfg(mobile)]
    {
        return app.state::<WalletSms<R>>().request_sms_permission().await;
    }
    #[cfg(not(mobile))]
    unavailable!(app)
}

#[tauri::command]
async fn set_sms_opt_in<R: Runtime>(
    app: tauri::AppHandle<R>,
    enabled: bool,
) -> Result<SmsStatusResponse, String> {
    #[cfg(mobile)]
    {
        return app.state::<WalletSms<R>>().set_sms_opt_in(enabled).await;
    }
    #[cfg(not(mobile))]
    {
        let _ = enabled;
        unavailable!(app)
    }
}

#[tauri::command]
async fn drain_wallet_sms<R: Runtime>(
    app: tauri::AppHandle<R>,
    since_ms: i64,
) -> Result<DrainResponse, String> {
    #[cfg(mobile)]
    {
        return app.state::<WalletSms<R>>().drain_wallet_sms(since_ms).await;
    }
    #[cfg(not(mobile))]
    {
        let _ = since_ms;
        unavailable!(app)
    }
}

#[tauri::command]
async fn ack_wallet_sms<R: Runtime>(
    app: tauri::AppHandle<R>,
    identity: String,
) -> Result<SmsStatusResponse, String> {
    #[cfg(mobile)]
    {
        return app.state::<WalletSms<R>>().ack_wallet_sms(identity).await;
    }
    #[cfg(not(mobile))]
    {
        let _ = identity;
        unavailable!(app)
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("wallet-sms")
        .invoke_handler(tauri::generate_handler![
            sms_status,
            request_sms_permission,
            set_sms_opt_in,
            drain_wallet_sms,
            ack_wallet_sms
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
