//! Giving a device its real IMEI after it was registered without one.
//!
//! The owner's rule for used handsets is «خلي الايمي مش اجباري»: a device with
//! no IMEI gets the shop's own stand-in number (`000000000000018`) and every
//! screen writes it «بدون IMEI». The stand-in is a placeholder, never a fact —
//! so it has to be replaceable with the number printed on the box, and only
//! while the piece is still on the shelf (a sold phone's IMEI is part of a
//! receipt and must not move afterwards).
//!
//! Authorisation: `Permission::ManageInventory`. Correcting a registered device
//! is inventory work, not a display choice.

use sqlx::SqlitePool;

use crate::data::repositories::inventory::unit as repo;
use crate::data::repositories::identity::audit;
use crate::domain::identity::{
    approval_kind, ApprovalOperation, DomainError, Permission, Timestamp,
};
use crate::services::identity::approval as approval_service;
use crate::domain::unit::{
    validate_battery_health_pct, validate_national_id, validate_optional_bounded, ConditionGrade,
    Imei, UnitError, UNIT_ACCESSORIES_MAX_CHARS, UNIT_COLOR_MAX_CHARS,
    UNIT_INTAKE_NOTE_MAX_CHARS, UNIT_SELLER_NAME_MAX_CHARS, UNIT_SELLER_PHONE_MAX_CHARS,
};
use crate::services::identity::secure_store::SecureTokenStore;
use crate::services::identity::session as identity_session;

/// Every failure crossing the boundary as a stable code, never prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetImeiError {
    /// Not 15 digits after stripping spaces and dashes.
    LengthInvalid,
    /// The Luhn check digit does not match the first fourteen.
    CheckDigitInvalid,
    /// Another piece in the shop already carries this number.
    AlreadyRegistered,
    /// No such unit, or it has been sold or retired since it was listed.
    NotAvailable,
    /// The database refused the write.
    Storage,
    /// The operator may not change registered devices.
    PermissionDenied,
    /// The secondary IMEI duplicates the primary IMEI.
    SecondaryMatchesPrimary,
    /// A descriptive field is outside its allowed range.
    DetailsInvalid(UnitError),
}

impl SetImeiError {
    pub fn code(&self) -> &'static str {
        match self {
            SetImeiError::LengthInvalid => "IMEI_LENGTH_INVALID",
            SetImeiError::CheckDigitInvalid => "IMEI_CHECK_DIGIT_INVALID",
            SetImeiError::AlreadyRegistered => "IMEI_ALREADY_REGISTERED",
            SetImeiError::NotAvailable => "IMEI_UNIT_NOT_AVAILABLE",
            SetImeiError::Storage => "STORAGE_UNAVAILABLE",
            SetImeiError::PermissionDenied => "PERMISSION_DENIED",
            SetImeiError::SecondaryMatchesPrimary => "IMEI_SECONDARY_MATCHES_PRIMARY",
            SetImeiError::DetailsInvalid(error) => error.code(),
        }
    }

    fn from_domain(error: DomainError) -> Self {
        match error.code() {
            "PERMISSION_DENIED" => SetImeiError::PermissionDenied,
            _ => SetImeiError::Storage,
        }
    }
}

/// Editable, non-cost fields for one unit that is still on the shelf.
#[derive(Debug, Clone)]
pub struct UnitDetailsInput {
    pub imei: String,
    pub imei2: Option<String>,
    pub color: Option<String>,
    pub condition_grade: Option<String>,
    pub battery_health_pct: Option<i64>,
    pub accessories: Option<String>,
    pub seller_name: Option<String>,
    pub seller_phone: Option<String>,
    pub seller_national_id: Option<String>,
    pub intake_note: Option<String>,
    /// New acquisition cost. Absent/same = descriptive edit only; a change
    /// needs owner approval + reason and moves the shelf total by the delta.
    pub unit_cost_minor: Option<i64>,
    pub reason: Option<String>,
}

/// Save all details of an in-stock unit. A cost change is owner-approved
/// with a reason, audited old/new, and the shelf total moves by the delta —
/// quantity and history never move.
pub async fn update_unit_details(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    unit_id: &str,
    input: UnitDetailsInput,
) -> Result<(), SetImeiError> {
    let session = identity_session::resolve(pool, tokens)
        .await
        .map_err(SetImeiError::from_domain)?;
    session
        .authorize(Permission::ManageInventory)
        .map_err(SetImeiError::from_domain)?;

    let imei = Imei::parse(&input.imei).map_err(SetImeiError::DetailsInvalid)?;
    let imei2 = input
        .imei2
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(Imei::parse)
        .transpose()
        .map_err(SetImeiError::DetailsInvalid)?;
    if imei2.as_ref().is_some_and(|value| value.as_str() == imei.as_str()) {
        return Err(SetImeiError::SecondaryMatchesPrimary);
    }
    let color = validate_optional_bounded(input.color.as_deref(), UNIT_COLOR_MAX_CHARS)
        .map_err(SetImeiError::DetailsInvalid)?;
    let grade = input
        .condition_grade
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ConditionGrade::parse)
        .transpose()
        .map_err(SetImeiError::DetailsInvalid)?;
    let battery = validate_battery_health_pct(input.battery_health_pct)
        .map_err(SetImeiError::DetailsInvalid)?;
    let accessories = validate_optional_bounded(
        input.accessories.as_deref(),
        UNIT_ACCESSORIES_MAX_CHARS,
    )
    .map_err(SetImeiError::DetailsInvalid)?;
    let seller_name = validate_optional_bounded(
        input.seller_name.as_deref(),
        UNIT_SELLER_NAME_MAX_CHARS,
    )
    .map_err(SetImeiError::DetailsInvalid)?;
    let seller_phone = validate_optional_bounded(
        input.seller_phone.as_deref(),
        UNIT_SELLER_PHONE_MAX_CHARS,
    )
    .map_err(SetImeiError::DetailsInvalid)?;
    let seller_national_id =
        validate_national_id(input.seller_national_id.as_deref()).map_err(SetImeiError::DetailsInvalid)?;
    let intake_note = validate_optional_bounded(
        input.intake_note.as_deref(),
        UNIT_INTAKE_NOTE_MAX_CHARS,
    )
    .map_err(SetImeiError::DetailsInvalid)?;

    if input.unit_cost_minor.is_some_and(|cost| cost < 0) {
        return Err(SetImeiError::Storage);
    }
    let mut tx = pool.begin().await.map_err(|_| SetImeiError::Storage)?;
    let current = repo::find_by_id(&mut tx, unit_id)
        .await
        .map_err(|_| SetImeiError::Storage)?
        .filter(|unit| unit.status == "in_stock")
        .ok_or(SetImeiError::NotAvailable)?;

    for value in [Some(imei.as_str()), imei2.as_ref().map(Imei::as_str)]
        .into_iter()
        .flatten()
    {
        if let Some(existing) = repo::find_by_imei(&mut tx, value)
            .await
            .map_err(|_| SetImeiError::Storage)?
        {
            if existing.id != current.id {
                return Err(SetImeiError::AlreadyRegistered);
            }
        }
    }

    // Cost change: owner approval bound to this product + reason, spent in
    // this transaction. Descriptive-only edits stay routine.
    let cost_delta = input
        .unit_cost_minor
        .map(|cost| cost - current.unit_cost_minor)
        .filter(|delta| *delta != 0);
    let mut approved_by = None;
    if cost_delta.is_some() {
        let reason = input.reason.as_deref().map(str::trim).unwrap_or("");
        if reason.is_empty() {
            return Err(SetImeiError::Storage);
        }
        let approval = session
            .require_sensitivity_for(
                &ApprovalOperation::new(approval_kind::STOCK_OWNER_EDIT)
                    .with_target(&current.product_id),
                Timestamp::now(),
            )
            .map_err(SetImeiError::from_domain)?;
        approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
            .await
            .map_err(SetImeiError::from_domain)?;
    }

    let changed = repo::update_details(
        &mut tx,
        unit_id,
        imei.as_str(),
        imei2.as_ref().map(Imei::as_str),
        color.as_deref(),
        grade.as_ref().map(|value| value.as_str()),
        battery,
        accessories.as_deref(),
        seller_name.as_deref(),
        seller_phone.as_deref(),
        seller_national_id.as_deref(),
        intake_note.as_deref(),
    )
    .await
    .map_err(|error| {
        if crate::data::repositories::identity::user::is_unique_violation(&error) {
            SetImeiError::AlreadyRegistered
        } else {
            SetImeiError::Storage
        }
    })?;
    if changed == 0 {
        return Err(SetImeiError::NotAvailable);
    }
    if let (Some(new_cost), Some(delta)) = (input.unit_cost_minor, cost_delta) {
        sqlx::query("UPDATE units SET unit_cost_minor = ? WHERE id = ? AND status = 'in_stock'")
            .bind(new_cost)
            .bind(unit_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| SetImeiError::Storage)?;
        sqlx::query(
            "UPDATE stock_levels SET total_cost_minor = COALESCE(total_cost_minor, 0) + ?              WHERE product_id = ?",
        )
        .bind(delta)
        .bind(&current.product_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| SetImeiError::Storage)?;
    }

    let now = Timestamp::now();
    audit::append(
        &mut tx,
        session.user_id(),
        audit::event::STOCK_UNIT_DETAILS_UPDATED,
        now,
        Some(serde_json::json!({
            "unit_id": unit_id,
            "product_id": current.product_id,
            "fields": ["imei", "imei2", "color", "condition_grade", "battery_health_pct", "accessories", "seller_details", "intake_note"],
            "cost_changed": cost_delta.is_some(),
            "old_unit_cost_minor": current.unit_cost_minor,
            "new_unit_cost_minor": input.unit_cost_minor,
            "reason": input.reason,
            "approved_by": approved_by.map(|id| id.as_str().to_owned())
        }).to_string()),
    )
    .await
    .map_err(|_| SetImeiError::Storage)?;

    tx.commit().await.map_err(|_| SetImeiError::Storage)
}

/// Replace a unit's IMEI with the real one, returning it as stored.
pub async fn set_imei(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    unit_id: &str,
    raw: &str,
) -> Result<String, SetImeiError> {
    let session = identity_session::resolve(pool, tokens)
        .await
        .map_err(SetImeiError::from_domain)?;
    session
        .authorize(Permission::ManageInventory)
        .map_err(SetImeiError::from_domain)?;

    let imei = Imei::parse(raw).map_err(|error| match error {
        UnitError::ImeiLengthInvalid => SetImeiError::LengthInvalid,
        UnitError::ImeiCheckDigitInvalid => SetImeiError::CheckDigitInvalid,
        _ => SetImeiError::LengthInvalid,
    })?;

    let mut tx = pool.begin().await.map_err(|_| SetImeiError::Storage)?;
    let unit = repo::find_by_id(&mut *tx, unit_id)
        .await
        .map_err(|_| SetImeiError::Storage)?
        .ok_or(SetImeiError::NotAvailable)?;

    if unit.status != "in_stock" {
        return Err(SetImeiError::NotAvailable);
    }
    if unit.imei == imei.as_str() {
        return Ok(imei.as_str().to_string());
    }
    if repo::find_by_imei(&mut *tx, imei.as_str())
        .await
        .map_err(|_| SetImeiError::Storage)?
        .is_some()
    {
        return Err(SetImeiError::AlreadyRegistered);
    }

    let changed = repo::update_imei(&mut *tx, unit_id, imei.as_str())
        .await
        .map_err(|_| SetImeiError::Storage)?;
    if changed == 0 {
        return Err(SetImeiError::NotAvailable);
    }
    tx.commit().await.map_err(|_| SetImeiError::Storage)?;
    Ok(imei.as_str().to_string())
}
