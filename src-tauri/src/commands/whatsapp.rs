//! WhatsApp open-conversation log commands (`0066`).
//!
//! Transport boundaries only: record an opening the frontend just made, and
//! list recent openings for the settings card. The log says a chat was
//! opened with the message ready — never that a message was sent.

use serde::Serialize;
use tauri::State;

use crate::services::identity::IdentityContext;
use crate::services::whatsapp::{self as use_cases, WhatsAppOpenEntry, WhatsAppServiceError};

type Ctx<'a> = State<'a, IdentityContext>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsAppCommandError {
    pub code: &'static str,
}

impl From<WhatsAppServiceError> for WhatsAppCommandError {
    fn from(error: WhatsAppServiceError) -> Self {
        Self { code: error.code() }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsAppOpenEntryDto {
    pub id: String,
    pub occurred_at: i64,
    pub actor_name: Option<String>,
    pub phone: String,
    pub kind: String,
    pub reference: Option<String>,
}

impl From<WhatsAppOpenEntry> for WhatsAppOpenEntryDto {
    fn from(entry: WhatsAppOpenEntry) -> Self {
        Self {
            id: entry.id,
            occurred_at: entry.occurred_at,
            actor_name: entry.actor_name,
            phone: entry.phone,
            kind: entry.kind,
            reference: entry.reference,
        }
    }
}

/// Record one conversation the app just opened.
#[tauri::command]
pub async fn record_whatsapp_open(
    ctx: Ctx<'_>,
    phone: String,
    kind: String,
    reference: Option<String>,
) -> Result<WhatsAppOpenEntryDto, WhatsAppCommandError> {
    let entry = use_cases::record_open(
        &ctx.pool,
        ctx.tokens.as_ref(),
        &phone,
        &kind,
        reference.as_deref(),
    )
    .await?;
    Ok(entry.into())
}

/// Recent openings, newest first, for «سجل فتح محادثات واتساب» in settings.
#[tauri::command]
pub async fn list_whatsapp_open_log(
    ctx: Ctx<'_>,
    limit: Option<i64>,
) -> Result<Vec<WhatsAppOpenEntryDto>, WhatsAppCommandError> {
    let entries =
        use_cases::list_recent(&ctx.pool, ctx.tokens.as_ref(), limit.unwrap_or(30)).await?;
    Ok(entries.into_iter().map(WhatsAppOpenEntryDto::from).collect())
}
