//! Tauri commands for the LAN companion server & mobile helper (`ADR-037`,
//! `ADR-042`, Plan item 3.2).
//!
//! Transport boundary only: no SQL and no session construction appears here.
//!
//! Two of these commands open a socket to another machine (`companion_connect_host`,
//! `companion_push_captures`). They hand that work to a blocking thread: a laptop
//! asleep at the other end of the shop answers nothing, and a runtime worker parked
//! for seconds on a two-and-a-half second timeout is a way to stall the app.

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::domain::companion::{
    CompanionIntakeDraft, CompanionLinkError, CompanionProbe, CompanionScanItem, CompanionStatus,
};
use crate::domain::identity::DomainError;
use crate::services::catalog::CatalogContext;
use crate::services::companion as use_cases;
use crate::services::identity::IdentityContext;

type Ctx<'a> = State<'a, IdentityContext>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionCommandError {
    pub code: String,
}

impl From<DomainError> for CompanionCommandError {
    fn from(error: DomainError) -> Self {
        Self { code: error.code().to_string() }
    }
}

impl From<CompanionLinkError> for CompanionCommandError {
    fn from(error: CompanionLinkError) -> Self {
        Self { code: error.code().to_string() }
    }
}

/// Where this phone's captures are going, and whether that machine answered.
///
/// The address is saved even when nothing answered: pairing happens in the morning
/// with the computer still switched off, and it is the push that has to wait
/// (`ADR-042`). What `detail` reports is the handshake, never a hope.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionLinkResult {
    pub ok: bool,
    pub detail: String,
    pub status: CompanionStatus,
}

/// An applied draft beside the inbox it left, so the panel can say what happened
/// to *this* capture rather than re-reading a list that no longer holds it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionIntakeApplied {
    pub status: CompanionStatus,
    pub draft: CompanionIntakeDraft,
}

/// The same local data directory the catalogue writes its thumbnails into.
fn resolve_data_dir(app: &AppHandle) -> Result<std::path::PathBuf, CompanionCommandError> {
    app.path()
        .app_local_data_dir()
        .map_err(|_| CompanionCommandError {
            code: DomainError::StorageUnavailable.code().to_string(),
        })
}

#[tauri::command]
pub async fn companion_overview(ctx: Ctx<'_>) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::overview(&ctx.pool, ctx.tokens.as_ref()).await?)
}

#[tauri::command]
pub async fn pair_companion_device(
    ctx: Ctx<'_>,
    name: String,
    model: String,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::pair_device(&ctx.pool, ctx.tokens.as_ref(), &name, &model).await?)
}

#[tauri::command]
pub async fn approve_companion_device_link(
    ctx: Ctx<'_>,
    device_id: String,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::approve_device_link(&ctx.pool, ctx.tokens.as_ref(), &device_id).await?)
}

#[tauri::command]
pub async fn unpair_companion_device(
    ctx: Ctx<'_>,
    device_id: String,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::unpair_device(&ctx.pool, ctx.tokens.as_ref(), &device_id).await?)
}

#[tauri::command]
pub async fn push_companion_scan(
    ctx: Ctx<'_>,
    target: String,
    code: String,
    product_id: Option<String>,
    product_name: Option<String>,
    device_name: String,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::push_scan(
        &ctx.pool,
        ctx.tokens.as_ref(),
        &target,
        &code,
        product_id,
        product_name,
        &device_name,
    )
    .await?)
}

#[tauri::command]
pub async fn consume_companion_scans(
    ctx: Ctx<'_>,
    target: String,
) -> Result<Vec<CompanionScanItem>, CompanionCommandError> {
    Ok(use_cases::consume_scans(&ctx.pool, ctx.tokens.as_ref(), &target).await?)
}

#[tauri::command]
pub async fn set_companion_remote(
    ctx: Ctx<'_>,
    enabled: bool,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::set_remote_follow_up(&ctx.pool, ctx.tokens.as_ref(), enabled).await?)
}

/// Point this phone at a shop computer and complete the handshake (`ADR-042`).
///
/// The pairing QR is scanned on the phone; the desktop's list of connected handsets
/// grows from the hello sent here, which is the only reason a device appears in it.
#[tauri::command]
pub async fn companion_connect_host(
    ctx: Ctx<'_>,
    host: String,
    pair_code: String,
    device_name: String,
    device_model: String,
) -> Result<CompanionLinkResult, CompanionCommandError> {
    use_cases::save_host(&ctx.pool, ctx.tokens.as_ref(), &host).await?;
    let (probe, credential) = tauri::async_runtime::spawn_blocking(move || {
        use_cases::lan_introduce(&host, &pair_code, &device_name, &device_model)
    })
    .await
    .map_err(|_| CompanionCommandError {
        code: DomainError::StorageUnavailable.code().to_string(),
    })?;
    // The device secret the pairing issued is stored on this phone only;
    // the shared code that opened the exchange is stored nowhere (`0067`).
    if let Some((device_id, device_secret)) = credential {
        use_cases::save_device_credential(
            &ctx.pool,
            ctx.tokens.as_ref(),
            &device_id,
            &device_secret,
        )
        .await?;
    }
    let status = use_cases::overview(&ctx.pool, ctx.tokens.as_ref()).await?;
    Ok(CompanionLinkResult {
        ok: probe.ok,
        detail: probe.detail,
        status,
    })
}

/// Ask the shop computer whether this program is the one answering (`ADR-042`).
#[tauri::command]
pub async fn companion_probe_host(
    ctx: Ctx<'_>,
    host: String,
    port: u16,
) -> Result<CompanionProbe, CompanionCommandError> {
    use_cases::authorize_probe(&ctx.pool, ctx.tokens.as_ref()).await?;
    let probe = tauri::async_runtime::spawn_blocking(move || use_cases::lan_probe(&host, port))
        .await
        .map_err(|_| CompanionCommandError {
            code: DomainError::StorageUnavailable.code().to_string(),
        })?;
    Ok(probe)
}

/// Keep a capture this phone made until the shop computer takes it (`ADR-042`).
#[tauri::command]
pub async fn companion_save_capture(
    ctx: Ctx<'_>,
    draft: CompanionIntakeDraft,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::save_capture(&ctx.pool, ctx.tokens.as_ref(), &draft).await?)
}

/// Send everything waiting on this phone to the shop computer (`ADR-042`).
#[tauri::command]
pub async fn companion_push_captures(
    ctx: Ctx<'_>,
) -> Result<CompanionLinkResult, CompanionCommandError> {
    let pending = use_cases::outbox_pending(&ctx.pool, ctx.tokens.as_ref()).await?;
    let Some(pending) = pending else {
        let status = use_cases::overview(&ctx.pool, ctx.tokens.as_ref()).await?;
        return Ok(CompanionLinkResult {
            ok: true,
            detail: "مفيش حاجة مستنية على الموبايل".to_string(),
            status,
        });
    };
    let results = tauri::async_runtime::spawn_blocking(move || use_cases::push_pending(pending))
        .await
        .map_err(|_| CompanionCommandError {
            code: DomainError::StorageUnavailable.code().to_string(),
        })?;
    let failed = results.iter().filter(|(_, done)| done.is_err()).count();
    // No count is quoted here: a Rust string that reaches a shop window carries no
    // western digits, and the panel below the toast lists the rows one by one anyway.
    let detail = if failed == 0 {
        "الكمبيوتر أخد كل المسودات — هو اللي بيقرر امتى ينزّلها في الاستلام".to_string()
    } else {
        match results.iter().find_map(|(_, done)| done.as_ref().err()) {
            Some(reason) => reason.clone(),
            None => "بعض المسودات وصلت وبعضها لسه مستني".to_string(),
        }
    };
    let status = use_cases::record_push_results(&ctx.pool, ctx.tokens.as_ref(), results).await?;
    Ok(CompanionLinkResult {
        ok: failed == 0,
        detail,
        status,
    })
}

/// Forget the captures this phone already sent (`ADR-042`).
#[tauri::command]
pub async fn companion_clear_outbox(
    ctx: Ctx<'_>,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::clear_outbox(&ctx.pool, ctx.tokens.as_ref()).await?)
}

#[derive(Debug, Clone, serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct WalletSmsDecisionDto {
    pub wallet_id: String,
    pub classification: String,
    pub fee_override_minor: Option<i64>,
    pub fee_reason: String,
    pub apply_discrepancy_adjustment: bool,
}

/// Apply one captured draft, through the ordinary audited receipt (`ADR-042`).
#[tauri::command]
pub async fn companion_accept_intake(
    ctx: Ctx<'_>,
    catalog: State<'_, CatalogContext>,
    app: AppHandle,
    intake_id: String,
    wallet_decision: Option<WalletSmsDecisionDto>,
) -> Result<CompanionIntakeApplied, CompanionCommandError> {
    let data_dir = resolve_data_dir(&app)?;
    let (status, draft) = use_cases::accept_intake_decision(
        &ctx.pool,
        ctx.tokens.as_ref(),
        catalog.inner(),
        &data_dir,
        &intake_id,
        wallet_decision.map(|d| use_cases::WalletSmsDecision {
            wallet_id: d.wallet_id, classification: d.classification,
            fee_override_minor: d.fee_override_minor, fee_reason: d.fee_reason,
            apply_discrepancy_adjustment: d.apply_discrepancy_adjustment,
        }),
    )
    .await?;
    Ok(CompanionIntakeApplied { status, draft })
}

/// Refuse one captured draft without touching the ledger (`ADR-042`).
#[tauri::command]
pub async fn companion_reject_intake(
    ctx: Ctx<'_>,
    intake_id: String,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::reject_intake(&ctx.pool, ctx.tokens.as_ref(), &intake_id).await?)
}

/// A fresh pairing code, so a phone that left the shop cannot keep pushing (`ADR-042`).
#[tauri::command]
pub async fn companion_rotate_pair_code(
    ctx: Ctx<'_>,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::rotate_pair_code(&ctx.pool, ctx.tokens.as_ref()).await?)
}

/// Mark (or unmark) a paired handset as a biometric approver (`0070`).
/// Manager account required in Rust; the settings switch only asks.
#[tauri::command]
pub async fn set_companion_device_approver(
    ctx: Ctx<'_>,
    device_id: String,
    enabled: bool,
) -> Result<CompanionStatus, CompanionCommandError> {
    Ok(use_cases::set_device_approver(&ctx.pool, ctx.tokens.as_ref(), &device_id, enabled).await?)
}

/// Open a biometric approval request for one sensitive operation (`0070`).
/// `available: false` means no designated approver phone: the PIN prompt
/// stands alone and nothing here is an error.
#[tauri::command]
pub async fn request_biometric_approval(
    ctx: Ctx<'_>,
    operation: super::identity::ApprovalOperationDto,
) -> Result<crate::domain::companion::ApprovalRequestOpened, CompanionCommandError> {
    Ok(use_cases::request_biometric_approval(
        &ctx.pool,
        ctx.tokens.as_ref(),
        crate::domain::identity::ApprovalOperation::from_parts(
            operation.kind,
            operation.target,
            operation.amount_minor,
        ),
    )
    .await?)
}

/// Where this session's biometric request stands (the waiting prompt polls).
#[tauri::command]
pub async fn biometric_approval_status(
    ctx: Ctx<'_>,
    request_id: String,
) -> Result<crate::domain::companion::ApprovalRequestStatus, CompanionCommandError> {
    Ok(use_cases::biometric_approval_status(&ctx.pool, ctx.tokens.as_ref(), &request_id).await?)
}

/// Back out of this session's pending biometric request (PIN chosen instead).
#[tauri::command]
pub async fn cancel_biometric_approval(
    ctx: Ctx<'_>,
    request_id: String,
) -> Result<(), CompanionCommandError> {
    Ok(use_cases::cancel_biometric_approval(&ctx.pool, ctx.tokens.as_ref(), &request_id).await?)
}

/// The handset side: is an approval request waiting for this phone?
/// `null` when none is, or when this phone is not a designated approver.
#[tauri::command]
pub async fn companion_poll_biometric_approval(
    ctx: Ctx<'_>,
) -> Result<Option<crate::domain::companion::PendingApprovalForPhone>, CompanionCommandError> {
    let Some(target) =
        use_cases::approval_phone_target(&ctx.pool, ctx.tokens.as_ref()).await?
    else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || use_cases::lan_poll_approval(&target))
        .await
        .map_err(|_| CompanionCommandError {
            code: DomainError::StorageUnavailable.code().to_string(),
        })?
        // The refusal text is Arabic for the phone's screen (the same
        // precedent as the link result's `detail`); it rides in `code`
        // and the frontend shows it as-is for this command.
        .map_err(|detail| CompanionCommandError { code: detail })
}

/// The handset side: this phone's own link state read back from the
/// computer (shop/account, owner approval, key) for the setup wizard.
#[tauri::command]
pub async fn companion_approver_status(
    ctx: Ctx<'_>,
) -> Result<Option<crate::domain::companion::ApproverStatusForPhone>, CompanionCommandError> {
    let Some(target) =
        use_cases::approval_phone_target(&ctx.pool, ctx.tokens.as_ref()).await?
    else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || use_cases::lan_approver_status(&target))
        .await
        .map_err(|_| CompanionCommandError {
            code: DomainError::StorageUnavailable.code().to_string(),
        })?
        .map(Some)
        .map_err(|detail| CompanionCommandError { code: detail })
}

/// The handset side: register this phone's Keystore approver public key
/// with the computer (`0071`). The key itself is made by the native
/// plugin; this only carries the public half over the signed envelope
/// and returns the fingerprint the computer stored.
#[tauri::command]
pub async fn companion_register_approver_key(
    ctx: Ctx<'_>,
    public_key: String,
) -> Result<String, CompanionCommandError> {
    let Some(target) =
        use_cases::approval_phone_target(&ctx.pool, ctx.tokens.as_ref()).await?
    else {
        return Err(CompanionCommandError {
            code: DomainError::PermissionDenied.code().to_string(),
        });
    };
    tauri::async_runtime::spawn_blocking(move || {
        use_cases::lan_register_approver_key(&target, &public_key)
    })
    .await
    .map_err(|_| CompanionCommandError {
        code: DomainError::StorageUnavailable.code().to_string(),
    })?
    .map_err(|detail| CompanionCommandError { code: detail })
}

/// The handset side: send the decision. For an approval the frontend
/// passes the ECDSA signature the native plugin produced inside the
/// BiometricPrompt (`0071`); Rust only carries it — nothing on this side
/// can sign a decision. A rejection passes no signature.
#[tauri::command]
pub async fn companion_decide_biometric_approval(
    ctx: Ctx<'_>,
    request_id: String,
    decision: String,
    operation_hash: String,
    biometric_signature: Option<String>,
) -> Result<(), CompanionCommandError> {
    let Some(target) =
        use_cases::approval_phone_target(&ctx.pool, ctx.tokens.as_ref()).await?
    else {
        return Err(CompanionCommandError {
            code: DomainError::PermissionDenied.code().to_string(),
        });
    };
    tauri::async_runtime::spawn_blocking(move || {
        use_cases::lan_decide_approval(
            &target,
            &request_id,
            &decision,
            &operation_hash,
            biometric_signature.as_deref(),
        )
    })
    .await
    .map_err(|_| CompanionCommandError {
        code: DomainError::StorageUnavailable.code().to_string(),
    })?
    .map_err(|detail| CompanionCommandError { code: detail })
}
