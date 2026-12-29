//! Repairs & Software service (`الصيانة والسوفت وير`, Plan item 2.1, `ADR-031`, `PLAN.md` §13).
//!
//! Orchestrates hardware repair tickets (`service_kind = "hardware"`) and software
//! operations (`service_kind = "software"`), keeping their financial buckets
//! strictly separable while sharing the 5-stage Kanban board.

use std::fmt;

use sqlx::SqlitePool;

use crate::data::repositories::identity::audit;
use crate::data::repositories::repair::{
    self as repair_repo, DeliverRepairUpdate, NewRepairRow,
};
use crate::data::repositories::settings::app_settings;
use crate::data::repositories::sales::{self as sales_repo, MovementRecord};
use crate::domain::identity::{DomainError, Permission, Role, Sensitivity, Timestamp};
use crate::domain::repair::{
    validate_customer, validate_default_text, validate_device_name, validate_issue,
    validate_money_minor, validate_optional_text, validate_warranty_days, RepairError, RepairId,
    RepairPayMethod, RepairServiceKind, RepairStatus, RepairTicket, RepairsOverview,
    MAX_REPAIR_ACCESSORIES_CHARS, MAX_REPAIR_DUE_CHARS, MAX_REPAIR_IMEI_CHARS,
    MAX_REPAIR_LOCK_CHARS, MAX_REPAIR_NOTE_CHARS, MAX_REPAIR_PART_CHARS,
    MAX_REPAIR_TECHNICIAN_CHARS,
};
use crate::services::identity::secure_store::SecureTokenStore;
use crate::services::inventory::stock as inventory_stock;
use crate::services::identity::approval as approval_service;
use crate::services::identity::session as identity_session;
use crate::services::wallet as wallet_service;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairServiceError {
    Identity(DomainError),
    Repair(RepairError),
}

impl RepairServiceError {
    pub fn code(&self) -> &'static str {
        match self {
            RepairServiceError::Identity(e) => e.code(),
            RepairServiceError::Repair(e) => e.code(),
        }
    }
}

impl fmt::Display for RepairServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl From<DomainError> for RepairServiceError {
    fn from(value: DomainError) -> Self {
        RepairServiceError::Identity(value)
    }
}

impl From<RepairError> for RepairServiceError {
    fn from(value: RepairError) -> Self {
        RepairServiceError::Repair(value)
    }
}

#[derive(Debug, Clone)]
pub struct CreateRepairInput {
    pub service_kind: String,
    pub customer_name: String,
    pub customer_phone: String,
    pub device_name: String,
    pub imei: Option<String>,
    pub device_lock: Option<String>,
    pub issue: String,
    pub accessories: Option<String>,
    pub due_label: Option<String>,
    pub estimated_price_minor: i64,
    pub parts_cost_minor: Option<i64>,
    /// The part fitted and who it came from — paper, not stock (`0036`).
    pub part_name: Option<String>,
    pub part_supplier: Option<String>,
    pub deposit_minor: i64,
    pub pay_method: Option<String>,
    /// The shop wallet that took the deposit — or the settlement, when the ticket is delivered at
    /// intake (`ADR-041`).
    pub pay_wallet_id: Option<String>,
    pub technician_name: Option<String>,
    pub warranty_days: Option<i64>,
    pub note: Option<String>,
    pub deliver_now: bool,
}

#[derive(Debug, Clone)]
pub struct UpdateRepairStatusInput {
    pub id: String,
    pub status: String,
    pub technician_name: Option<String>,
    pub estimated_price_minor: Option<i64>,
    pub parts_cost_minor: Option<i64>,
    /// `Some("")` clears the field; `None` leaves it as it was (`0036`).
    pub part_name: Option<String>,
    pub part_supplier: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeliverRepairInput {
    pub id: String,
    pub final_price_minor: i64,
    pub parts_cost_minor: Option<i64>,
    pub pay_method: String,
    /// The shop wallet the remaining amount is collected into (`ADR-041`).
    pub pay_wallet_id: Option<String>,
    pub technician_name: Option<String>,
    pub warranty_days: Option<i64>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairPartDisposition {
    SellableReturn,
    Damaged,
    Consumed,
}

fn is_iso_calendar_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if bytes.iter().enumerate().any(|(index, byte)|
        index != 4 && index != 7 && !byte.is_ascii_digit()
    ) {
        return false;
    }
    let Ok(year) = value[0..4].parse::<i32>() else { return false; };
    let Ok(month) = value[5..7].parse::<u32>() else { return false; };
    let Ok(day) = value[8..10].parse::<u32>() else { return false; };
    if year < 1 || month < 1 || month > 12 { return false; }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    day >= 1 && day <= days
}

impl RepairPartDisposition {
    fn as_str(self) -> &'static str {
        match self {
            Self::SellableReturn => "sellable_return",
            Self::Damaged => "damaged",
            Self::Consumed => "consumed",
        }
    }
}

pub async fn issue_repair_part(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    repair_id: &str,
    product_id: &str,
    request_key: &str,
) -> Result<repair_repo::RepairPartIssue, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let rid = RepairId::new(repair_id).ok_or(RepairError::NotFound)?;
    let request_key = uuid::Uuid::parse_str(request_key)
        .map_err(|_| RepairError::AmountInvalid)?
        .to_string();
    let now = Timestamp::now();
    let actor = session.user_id();
    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    if let Some((requested_repair, requested_product, existing_issue)) =
        repair_repo::find_repair_part_issue_by_request_key(&mut tx, &request_key)
            .await.map_err(|_| DomainError::StorageUnavailable)?
    {
        if requested_repair != rid.as_str() || requested_product != product_id {
            return Err(RepairError::AmountInvalid.into());
        }
        tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;
        return Ok(existing_issue);
    }
    let repair = repair_repo::find_raw_by_id(&mut tx, rid.as_str()).await
        .map_err(|_| DomainError::StorageUnavailable)?.ok_or(RepairError::NotFound)?;
    if matches!(repair.status.as_str(), "cancelled" | "delivered") {
        return Err(RepairError::AmountInvalid.into());
    }
    if !repair.part_name.trim().is_empty() || repair.parts_cost_minor != 0 {
        return Err(RepairError::AmountInvalid.into());
    }
    if !repair_repo::is_quantity_product(&mut tx, product_id).await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        return Err(RepairError::AmountInvalid.into());
    }
    let removed = inventory_stock::remove_in_tx(&mut tx, &actor, product_id, 1, now)
        .await.map_err(|_| DomainError::StorageUnavailable)?;
    let cost = removed.segments.first().ok_or(DomainError::StorageUnavailable)?.cost_minor;
    let movement_id = uuid::Uuid::now_v7().to_string();
    let issue_id = uuid::Uuid::now_v7().to_string();
    sales_repo::insert_movement(&mut tx, &MovementRecord {
        id: movement_id.clone(), product_id: product_id.to_owned(), kind: "adjustment".to_owned(),
        quantity_delta: -1, unit_cost_minor: cost, cost_delta_minor: -cost,
        occurred_at: now.as_millis(), actor_id: actor.as_str().to_owned(), sale_id: None,
        sale_line_id: None, fifo_layer_id: None, fifo_received_at: None,
        reverses_movement_id: None, supplier_name: None, receipt_kind: None,
        document_id: None, document_ref: None, purchase_date: None,
        note: None,
        supplier_id: None,
        purchase_invoice_id: None,
    }).await.map_err(|_| DomainError::StorageUnavailable)?;
    repair_repo::insert_repair_part_issue(&mut tx, &issue_id, rid.as_str(), product_id,
        &movement_id, cost, &actor.as_str(), now.as_millis()).await
        .map_err(|_| DomainError::StorageUnavailable)?;
    repair_repo::insert_repair_part_issue_request(
        &mut tx, &request_key, rid.as_str(), product_id, &issue_id, now.as_millis(),
    ).await.map_err(|_| DomainError::StorageUnavailable)?;
    audit::append(&mut tx, actor, audit::event::REPAIR_PART_ISSUED, now, Some(serde_json::json!({
        "repair_id": rid.as_str(), "issue_id": issue_id, "product_id": product_id,
        "stock_movement_id": movement_id, "quantity": 1, "unit_cost_minor": cost,
        "request_key": request_key,
    }).to_string())).await.map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    repair_repo::find_repair_part_issue(&mut conn, &issue_id).await
        .map_err(|_| DomainError::StorageUnavailable)?.ok_or(DomainError::StorageUnavailable.into())
}

pub async fn repair_part_issues(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    repair_id: &str,
) -> Result<Vec<repair_repo::RepairPartIssue>, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let rid = RepairId::new(repair_id).ok_or(RepairError::NotFound)?;
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    repair_repo::list_repair_part_issues(&mut conn, rid.as_str()).await
        .map_err(|_| DomainError::StorageUnavailable).map_err(Into::into)
}

pub async fn repair_part_products(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<Vec<repair_repo::RepairPartProduct>, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    repair_repo::list_repair_part_products(&mut conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)
        .map_err(Into::into)
}

pub async fn repair_damaged_stock(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<Vec<repair_repo::RepairDamagedStockEntry>, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    if session.role() != Role::Manager {
        return Err(DomainError::PermissionDenied.into());
    }
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    repair_repo::list_repair_damaged_stock(&mut conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)
        .map_err(Into::into)
}

pub async fn record_repair_part_disposition(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    issue_id: &str,
    disposition: RepairPartDisposition,
    evidence: &str,
) -> Result<Vec<repair_repo::RepairPartIssue>, RepairServiceError> {
    let evidence = evidence.trim();
    if evidence.is_empty() || evidence.chars().count() > 1000 {
        return Err(RepairError::AmountInvalid.into());
    }
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let now = Timestamp::now();
    let approval = session.require_sensitivity(Sensitivity::Sensitive, now)?;
    let actor = session.user_id();
    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval).await?
        .ok_or(DomainError::OwnerApprovalRequired)?;
    let issue = repair_repo::find_repair_part_issue(&mut tx, issue_id).await
        .map_err(|_| DomainError::StorageUnavailable)?.ok_or(RepairError::NotFound)?;
    if issue.disposition.is_some() {
        return Err(RepairError::AlreadyCancelled.into());
    }
    let repair = repair_repo::find_raw_by_id(&mut tx, &issue.repair_id).await
        .map_err(|_| DomainError::StorageUnavailable)?.ok_or(RepairError::NotFound)?;
    if repair.status.as_str() != "cancelled" {
        return Err(RepairError::AmountInvalid.into());
    }
    let returned_movement = if disposition == RepairPartDisposition::SellableReturn {
        Some(inventory_stock::restore_repair_part_in_tx(&mut tx, &actor, &issue.product_id,
            &issue.stock_movement_id, issue.unit_cost_minor, now).await
            .map_err(|_| DomainError::StorageUnavailable)?)
    } else { None };
    let disposition_id = uuid::Uuid::now_v7().to_string();
    repair_repo::insert_repair_part_disposition(&mut tx, &disposition_id, issue_id,
        disposition.as_str(), evidence, issue.unit_cost_minor, returned_movement.as_deref(),
        &actor.as_str(), now.as_millis()).await.map_err(|_| DomainError::StorageUnavailable)?;
    let settled_cost = repair_repo::settle_cancelled_repair_parts_if_complete(&mut tx, &issue.repair_id)
        .await.map_err(|_| DomainError::StorageUnavailable)?;
    if let Some(cost) = settled_cost {
        repair_repo::append_cost_history(&mut tx, &issue.repair_id, &actor.as_str(), now.as_millis(),
            "cancelled_actual", Some(repair.parts_cost_minor), Some(cost),
            "parts_dispositions_completed_with_owner_evidence").await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }
    audit::append(&mut tx, actor, audit::event::REPAIR_PART_DISPOSITION_RECORDED, now,
        Some(serde_json::json!({ "repair_id": issue.repair_id, "issue_id": issue_id,
            "disposition_id": disposition_id, "disposition": disposition.as_str(),
            "unit_cost_minor": issue.unit_cost_minor, "stock_movement_id": returned_movement,
            "evidence": evidence, "settlement_completed": settled_cost.is_some(),
            "approved_by": approved_by.as_str() }).to_string()))
        .await.map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    repair_repo::list_repair_part_issues(&mut conn, &issue.repair_id).await
        .map_err(|_| DomainError::StorageUnavailable).map_err(Into::into)
}

/// Record a manager's explicit acknowledgement for a historical cancelled
/// repair whose legacy part cost has no inventory-linked issue records.
/// This resolves report uncertainty using the value already on the ticket and
/// deliberately does not create or modify stock movements.
pub async fn acknowledge_legacy_repair_parts_used(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    repair_id: &str,
) -> Result<(), RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    if session.role() != Role::Manager {
        return Err(DomainError::PermissionDenied.into());
    }
    let rid = RepairId::new(repair_id).ok_or(RepairError::NotFound)?;
    let now = Timestamp::now();
    let approval = session.require_sensitivity(Sensitivity::Sensitive, now)?;
    let actor = session.user_id();
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
        .await?
        .ok_or(DomainError::OwnerApprovalRequired)?;
    let repair = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(RepairError::NotFound)?;
    if repair.status != "cancelled" || repair.cancelled_parts_status.is_some() {
        return Err(RepairError::AmountInvalid.into());
    }
    if repair_repo::repair_has_part_issues(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        return Err(RepairError::AmountInvalid.into());
    }

    let review_id = uuid::Uuid::now_v7().to_string();
    let evidence = "إقرار المدير: القطع المسجلة تاريخيًا تم استخدامها ولا توجد مشكلة. لم يتم إنشاء حركة مخزون أو تغيير كميته.";
    repair_repo::insert_legacy_part_review(
        &mut tx,
        &review_id,
        rid.as_str(),
        evidence,
        &actor.as_str(),
        &approved_by.as_str(),
        now.as_millis(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    audit::append(
        &mut tx,
        actor,
        audit::event::REPAIR_LEGACY_PARTS_USED_ACKNOWLEDGED,
        now,
        Some(serde_json::json!({
            "repair_id": rid.as_str(),
            "review_id": review_id,
            "recorded_parts_cost_minor": repair.parts_cost_minor,
            "inventory_changed": false,
            "approved_by": approved_by.as_str(),
            "evidence": evidence
        }).to_string()),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

/// Record an owner-approved source-backed cost for a legacy cancelled repair.
/// This updates only the repair's historical cost field and never stock.
pub async fn record_historical_cancelled_repair_parts_cost(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    repair_id: &str,
    cost_minor: i64,
    evidence_reference: &str,
) -> Result<(), RepairServiceError> {
    let evidence = evidence_reference.trim();
    if cost_minor < 0 || evidence.is_empty() || evidence.len() > 1000 {
        return Err(RepairError::AmountInvalid.into());
    }
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    if session.role() != Role::Manager {
        return Err(DomainError::PermissionDenied.into());
    }
    let rid = RepairId::new(repair_id).ok_or(RepairError::NotFound)?;
    let now = Timestamp::now();
    let approval = session.require_sensitivity(Sensitivity::Sensitive, now)?;
    let actor = session.user_id();
    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
        .await?.ok_or(DomainError::OwnerApprovalRequired)?;
    let repair = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await.map_err(|_| DomainError::StorageUnavailable)?.ok_or(RepairError::NotFound)?;
    if repair.status != "cancelled" || repair.cancelled_parts_status.as_deref() != Some("used")
        || repair.cancelled_parts_cost_minor.is_some()
        || repair_repo::repair_has_part_issues(&mut tx, rid.as_str()).await.map_err(|_| DomainError::StorageUnavailable)?
    {
        return Err(RepairError::AmountInvalid.into());
    }
    let review_id = uuid::Uuid::now_v7().to_string();
    let updated = repair_repo::record_historical_part_cost_review(
        &mut tx, &review_id, rid.as_str(), cost_minor, evidence,
        &actor.as_str(), &approved_by.as_str(), now.as_millis(),
    ).await.map_err(|_| DomainError::StorageUnavailable)?;
    if !updated { return Err(RepairError::AmountInvalid.into()); }
    audit::append(
        &mut tx, actor, audit::event::REPAIR_HISTORICAL_PART_COST_RECORDED, now,
        Some(serde_json::json!({
            "repair_id": rid.as_str(), "review_id": review_id,
            "old_cost_minor": repair.cancelled_parts_cost_minor,
            "new_cost_minor": cost_minor, "evidence_reference": evidence,
            "approved_by": approved_by.as_str(), "inventory_changed": false
        }).to_string()),
    ).await.map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

async fn can_view_cost(
    conn: &mut sqlx::SqliteConnection,
    role: Role,
) -> Result<bool, DomainError> {
    if role == Role::Manager {
        return Ok(true);
    }
    let val = app_settings::get(conn, "ui.seller_can_view_cost")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(val.as_deref() == Some("on") || val.as_deref() == Some("true"))
}

pub async fn repairs_overview(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    from_ts: Option<i64>,
    to_ts: Option<i64>,
) -> Result<RepairsOverview, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let include_cost = can_view_cost(&mut conn, session.role()).await?;

    let overview = repair_repo::build_overview(&mut conn, from_ts, to_ts, include_cost)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(overview)
}

/// Record a manager-confirmed calendar date for a legacy cancellation whose
/// event time is undocumented. The suggestion is display-only; the caller must
/// supply the date the operator selected.
pub async fn record_manual_cancellation_date(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    id: &str,
    selected_date_at: i64,
    selected_local_date: &str,
) -> Result<(), RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let rid = RepairId::new(id).ok_or(RepairError::NotFound)?;
    if !is_iso_calendar_date(selected_local_date) {
        return Err(RepairError::AmountInvalid.into());
    }
    let now = Timestamp::now();
    if selected_date_at <= 0 {
        return Err(RepairError::AmountInvalid.into());
    }

    let approval = session.require_sensitivity(Sensitivity::Sensitive, now)?;
    let actor = session.user_id();
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
        .await?
        .ok_or(DomainError::OwnerApprovalRequired)?;

    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(RepairError::NotFound)?;
    if existing.status != "cancelled"
        || existing.cancelled_at.is_some()
        || !repair_repo::manual_cancellation_date_is_valid(
            &mut tx, rid.as_str(), selected_date_at, selected_local_date,
        ).await.map_err(|_| DomainError::StorageUnavailable)?
    {
        return Err(RepairError::AmountInvalid.into());
    }

    let suggested_at = repair_repo::list_undated_cancellations(&mut tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .into_iter()
        .find(|item| item.id == rid.as_str())
        .ok_or(RepairError::NotFound)?
        .suggested_at;

    if !repair_repo::set_manual_cancellation_date(&mut tx, rid.as_str(), selected_date_at)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        return Err(RepairError::NotFound.into());
    }

    let detail = serde_json::json!({
        "repair_id": rid.as_str(),
        "ticket_no": existing.ticket_no,
        "previous_cancelled_at": existing.cancelled_at,
        "selected_date_at": selected_date_at,
        "selected_local_date": selected_local_date,
        "date_precision": "calendar_day",
        "suggested_at": suggested_at,
        "approved_by": approved_by.as_str(),
    })
    .to_string();
    audit::append(
        &mut tx,
        actor,
        audit::event::REPAIR_CANCELLATION_DATE_CORRECTED,
        now,
        Some(detail),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

pub async fn create_repair(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    input: CreateRepairInput,
) -> Result<RepairTicket, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let service_kind = RepairServiceKind::parse(&input.service_kind)?;
    let (customer_name, customer_phone) =
        validate_customer(&input.customer_name, &input.customer_phone)?;
    let device_name = validate_device_name(&input.device_name)?;
    let imei = validate_optional_text(input.imei.as_deref(), MAX_REPAIR_IMEI_CHARS)?;
    let device_lock = validate_default_text(input.device_lock.as_deref(), "", MAX_REPAIR_LOCK_CHARS)?;
    let issue = validate_issue(&input.issue)?;
    let accessories =
        validate_default_text(input.accessories.as_deref(), "", MAX_REPAIR_ACCESSORIES_CHARS)?;
    let due_label =
        validate_default_text(input.due_label.as_deref(), "بكره", MAX_REPAIR_DUE_CHARS)?;
    let estimated_price_minor = validate_money_minor(input.estimated_price_minor)?;
    let parts_cost_minor = validate_money_minor(input.parts_cost_minor.unwrap_or(0))?;
    let part_name = validate_default_text(input.part_name.as_deref(), "", MAX_REPAIR_PART_CHARS)?;
    let part_supplier =
        validate_default_text(input.part_supplier.as_deref(), "", MAX_REPAIR_PART_CHARS)?;
    let deposit_minor = validate_money_minor(input.deposit_minor)?;
    let pay_method = RepairPayMethod::parse(input.pay_method.as_deref().unwrap_or("cash"))?;
    let technician_name =
        validate_optional_text(input.technician_name.as_deref(), MAX_REPAIR_TECHNICIAN_CHARS)?;
    let warranty_days = validate_warranty_days(input.warranty_days.unwrap_or(0))?;
    let note = validate_default_text(input.note.as_deref(), "", MAX_REPAIR_NOTE_CHARS)?;

    let now = Timestamp::now();
    let actor = session.user_id();
    let id = RepairId::generate();

    let (status, final_price_minor, effective_deposit, delivered_at) = if input.deliver_now {
        (
            RepairStatus::Delivered,
            estimated_price_minor,
            0,
            Some(now.as_millis()),
        )
    } else {
        (RepairStatus::Received, 0, deposit_minor, None)
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let include_cost = can_view_cost(&mut tx, session.role()).await?;
    let ticket_no = repair_repo::next_ticket_no(&mut tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    // Resolved inside the transaction, before anything is written: a number that does not take
    // this method aborts the ticket rather than moving its money somewhere else (`ADR-041`).
    let pay_wallet_id = wallet_service::resolve_payment_wallet_id(
        &mut tx,
        pay_method.as_str(),
        input.pay_wallet_id.as_deref(),
    )
    .await
    .map_err(|err| match err {
        wallet_service::PaymentWalletFailure::Storage(_) => {
            RepairServiceError::from(DomainError::StorageUnavailable)
        }
        wallet_service::PaymentWalletFailure::NotEligible(_) => {
            RepairError::PayWalletInvalid.into()
        }
    })?;

    let raw = repair_repo::insert(
        &mut tx,
        NewRepairRow {
            id: &id,
            ticket_no: &ticket_no,
            service_kind,
            customer_name: &customer_name,
            customer_phone: &customer_phone,
            device_name: &device_name,
            imei: imei.as_deref(),
            device_lock: &device_lock,
            issue: &issue,
            accessories: &accessories,
            due_label: &due_label,
            status,
            estimated_price_minor,
            final_price_minor,
            parts_cost_minor,
            part_name: &part_name,
            part_supplier: &part_supplier,
            deposit_minor: effective_deposit,
            pay_method,
            technician_name: technician_name.as_deref(),
            warranty_days,
            note: &note,
            created_by: &actor.as_str(),
            created_at: now.as_millis(),
            delivered_at,
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    repair_repo::append_cost_history(
        &mut tx,
        id.as_str(),
        &actor.as_str(),
        now.as_millis(),
        if input.deliver_now { "delivered_final" } else { "estimate" },
        None,
        Some(parts_cost_minor),
        "ticket_created",
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(wallet_id) = pay_wallet_id.as_deref() {
        repair_repo::set_pay_wallet(&mut tx, id.as_str(), Some(wallet_id))
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let detail = serde_json::json!({
        "repair_id": id.as_str(),
        "ticket_no": ticket_no,
        "service_kind": service_kind.as_str(),
        "status": status.as_str(),
        "estimated_price_minor": estimated_price_minor,
        "deposit_minor": effective_deposit,
    })
    .to_string();
    audit::append(&mut tx, actor, audit::event::REPAIR_CREATED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(raw.into_ticket(include_cost))
}

pub async fn update_repair_status(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    input: UpdateRepairStatusInput,
) -> Result<RepairTicket, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let rid = RepairId::new(&input.id).ok_or(RepairError::NotFound)?;
    let status = RepairStatus::parse(&input.status)?;
    if matches!(status, RepairStatus::Delivered | RepairStatus::Cancelled) {
        return Err(RepairError::StatusInvalid.into());
    }
    let technician_name =
        validate_optional_text(input.technician_name.as_deref(), MAX_REPAIR_TECHNICIAN_CHARS)?;
    let estimated_price_minor = match input.estimated_price_minor {
        Some(v) => Some(validate_money_minor(v)?),
        None => None,
    };
    let parts_cost_minor = match input.parts_cost_minor {
        Some(v) => Some(validate_money_minor(v)?),
        None => None,
    };
    let part_name = match input.part_name.as_deref() {
        Some(raw) => Some(validate_default_text(Some(raw), "", MAX_REPAIR_PART_CHARS)?),
        None => None,
    };
    let part_supplier = match input.part_supplier.as_deref() {
        Some(raw) => Some(validate_default_text(Some(raw), "", MAX_REPAIR_PART_CHARS)?),
        None => None,
    };
    let note = match input.note.as_deref() {
        Some(raw) => Some(validate_default_text(Some(raw), "", MAX_REPAIR_NOTE_CHARS)?),
        None => None,
    };

    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let include_cost = can_view_cost(&mut tx, session.role()).await?;

    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(RepairError::NotFound)?;
    if matches!(existing.status.as_str(), "delivered" | "cancelled") {
        return Err(RepairError::AlreadyDelivered.into());
    }

    let updated = repair_repo::update_status_and_details(
        &mut tx,
        rid.as_str(),
        status,
        technician_name.as_deref(),
        estimated_price_minor,
        parts_cost_minor,
        part_name.as_deref(),
        part_supplier.as_deref(),
        note.as_deref(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    if existing.parts_cost_minor != updated.parts_cost_minor {
        repair_repo::append_cost_history(
            &mut tx,
            rid.as_str(),
            &actor.as_str(),
            now.as_millis(),
            "estimate",
            Some(existing.parts_cost_minor),
            Some(updated.parts_cost_minor),
            "estimate_updated",
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let detail = serde_json::json!({
        "repair_id": rid.as_str(),
        "ticket_no": updated.ticket_no,
        "status": status.as_str(),
    })
    .to_string();
    audit::append(&mut tx, actor, audit::event::REPAIR_UPDATED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(updated.into_ticket(include_cost))
}

pub async fn deliver_repair(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    input: DeliverRepairInput,
) -> Result<RepairTicket, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let rid = RepairId::new(&input.id).ok_or(RepairError::NotFound)?;
    let final_price_minor = validate_money_minor(input.final_price_minor)?;
    let parts_cost_opt = match input.parts_cost_minor {
        Some(v) => Some(validate_money_minor(v)?),
        None => None,
    };
    let pay_method = RepairPayMethod::parse(&input.pay_method)?;
    let technician_name =
        validate_optional_text(input.technician_name.as_deref(), MAX_REPAIR_TECHNICIAN_CHARS)?;
    let warranty_days = match input.warranty_days {
        Some(d) => Some(validate_warranty_days(d)?),
        None => None,
    };
    let note = match input.note.as_deref() {
        Some(raw) => Some(validate_default_text(Some(raw), "", MAX_REPAIR_NOTE_CHARS)?),
        None => None,
    };

    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let include_cost = can_view_cost(&mut tx, session.role()).await?;

    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(RepairError::NotFound)?;
    if matches!(existing.status.as_str(), "delivered" | "cancelled") {
        return Err(RepairError::AlreadyDelivered.into());
    }

    let linked_parts_cost = repair_repo::linked_repair_parts_cost(&mut tx, rid.as_str())
        .await.map_err(|_| DomainError::StorageUnavailable)?;
    let effective_parts_cost = if let Some(linked_cost) = linked_parts_cost {
        if parts_cost_opt.is_some_and(|entered| entered != linked_cost) {
            return Err(RepairError::AmountInvalid.into());
        }
        linked_cost
    } else {
        parts_cost_opt.unwrap_or(existing.parts_cost_minor)
    };
    let pay_wallet_id = wallet_service::resolve_payment_wallet_id(
        &mut tx,
        pay_method.as_str(),
        input.pay_wallet_id.as_deref(),
    )
    .await
    .map_err(|err| match err {
        wallet_service::PaymentWalletFailure::Storage(_) => {
            RepairServiceError::from(DomainError::StorageUnavailable)
        }
        wallet_service::PaymentWalletFailure::NotEligible(_) => {
            RepairError::PayWalletInvalid.into()
        }
    })?;
    let effective_warranty = warranty_days.unwrap_or(existing.warranty_days);

    let delivered = repair_repo::mark_delivered(
        &mut tx,
        DeliverRepairUpdate {
            id: rid.as_str(),
            final_price_minor,
            parts_cost_minor: effective_parts_cost,
            pay_method,
            technician_name: technician_name.as_deref(),
            warranty_days: effective_warranty,
            note: note.as_deref(),
            delivered_at: now.as_millis(),
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    repair_repo::append_cost_history(
        &mut tx,
        rid.as_str(),
        &actor.as_str(),
        now.as_millis(),
        "delivered_final",
        Some(existing.parts_cost_minor),
        Some(effective_parts_cost),
        "delivery_final_cost",
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    // Recorded in the same transaction as delivery; no historic source is inferred.
    repair_repo::capture_cash_delivery(&mut tx, rid.as_str(), &actor.as_str())
        .await.map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(wallet_id) = pay_wallet_id.as_deref() {
        repair_repo::set_pay_wallet(&mut tx, rid.as_str(), Some(wallet_id))
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let detail = serde_json::json!({
        "repair_id": rid.as_str(),
        "ticket_no": delivered.ticket_no,
        "service_kind": delivered.service_kind,
        "final_price_minor": final_price_minor,
        "parts_cost_minor": effective_parts_cost,
        "pay_method": pay_method.as_str(),
    })
    .to_string();
    audit::append(&mut tx, actor, audit::event::REPAIR_DELIVERED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(delivered.into_ticket(include_cost))
}

/// Undo a repair or software ticket and give back the money it collected (`ADR-046`).
///
/// Works on every stage, delivered included. Status changes alone do not prove
/// a physical refund. This compatibility entry point leaves the payout source
/// unresolved; a second undo is refused so nobody refunds twice.
pub async fn cancel_repair(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    id: &str,
    note: Option<&str>,
) -> Result<RepairTicket, RepairServiceError> {
    cancel_repair_with_cash_confirmation(pool, tokens, id, note, false).await
}

/// An affirmative operator statement that the entire refund was physically paid
/// in cash is required in addition to evidence of wholly cash receipts. Without
/// both, retain an unresolved payout instead of inventing a cash outflow.
pub async fn cancel_repair_with_cash_confirmation(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    id: &str,
    note: Option<&str>,
    cash_payout_confirmed: bool,
) -> Result<RepairTicket, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let rid = RepairId::new(id).ok_or(RepairError::NotFound)?;
    let clean_note = match note {
        Some(raw) => Some(validate_default_text(Some(raw), "", MAX_REPAIR_NOTE_CHARS)?),
        None => None,
    };

    // Giving money back is sensitive work (`ADR-017` §3): the owner's PIN is what
    // keeps a seller alone at an unattended till from refunding a repair. The
    // approval is spent inside the transaction, so a refused undo leaves it for
    // the retry instead of burning it.
    let now = Timestamp::now();
    let approval = session.require_sensitivity(Sensitivity::Sensitive, now)?;
    let actor = session.user_id();

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
        .await?
        .ok_or(DomainError::OwnerApprovalRequired)?;
    let include_cost = can_view_cost(&mut tx, session.role()).await?;

    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(RepairError::NotFound)?;
    if existing.status.as_str() == "cancelled" {
        return Err(RepairError::AlreadyCancelled.into());
    }

    // Undo, not just a cancelled column (`ADR-046`). Every repair number in the
    // app — the drawer, the wallet balance, the revenue of the day — is summed
    // from this row, so leaving `delivered` is what gives the money back:
    //   - a delivered ticket returns what the customer paid at delivery and its
    //     deposit, to the same method and wallet it came in through;
    //   - a ticket still in the shop returns the deposit it took;
    //   - a ticket with nothing collected returns nothing.
    let was_delivered = existing.status.as_str() == "delivered";
    let refunded_minor = refund_amount_minor(
        was_delivered,
        existing.deposit_minor,
        existing.final_price_minor,
    );

    let issued_parts_cost = repair_repo::linked_repair_parts_cost(&mut tx, rid.as_str())
        .await.map_err(|_| DomainError::StorageUnavailable)?;
    let parts_status = (issued_parts_cost.is_none()
        && existing.parts_cost_minor == 0
        && existing.part_name.trim().is_empty())
        .then_some("no_parts");

    let cancelled = repair_repo::mark_cancelled(
        &mut tx,
        rid.as_str(),
        clean_note.as_deref(),
        now.as_millis(),
        parts_status,
        parts_status.map(|_| 0),
    )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    repair_repo::append_cost_history(
        &mut tx,
        rid.as_str(),
        &actor.as_str(),
        now.as_millis(),
        "cancelled_actual",
        None,
        None,
        "cancelled_parts_pending_evidence_review",
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    // Only known, wholly cash collections may be reflected as a cash refund.
    // Mixed or legacy sources remain explicit gaps in the partial projection.
    let captured_cash = if cash_payout_confirmed {
        repair_repo::capture_proven_cash_refund(&mut tx, rid.as_str(), refunded_minor, &actor.as_str(), now.as_millis())
            .await.map_err(|_| DomainError::StorageUnavailable)?
    } else { false };
    if refunded_minor > 0 && !captured_cash {
        repair_repo::record_uncertain_repair_refund(&mut tx, rid.as_str(), refunded_minor, &actor.as_str(), now.as_millis())
            .await.map_err(|_| DomainError::StorageUnavailable)?;
    }

    let detail = serde_json::json!({
        "repair_id": rid.as_str(),
        "ticket_no": cancelled.ticket_no,
        "service_kind": cancelled.service_kind,
        "was_status": existing.status.as_str(),
        "refunded_minor": refunded_minor,
        "cash_payout_confirmed": cash_payout_confirmed,
        "cash_payout_attributed": captured_cash,
        "payout_source_unresolved": refunded_minor > 0 && !captured_cash,
        "parts_settlement": "pending_owner_review",
        "pay_method": existing.pay_method.as_str(),
        "approved_by": approved_by.as_str(),
        "reverses": if was_delivered {
            "delivery_and_deposit"
        } else if existing.deposit_minor > 0 {
            "deposit"
        } else {
            "ticket_only"
        },
    })
    .to_string();
    audit::append(&mut tx, actor, audit::event::REPAIR_CANCELLED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(cancelled.into_ticket(include_cost))
}

fn refund_amount_minor(was_delivered: bool, deposit_minor: i64, final_price_minor: i64) -> i64 {
    if was_delivered {
        deposit_minor.max(final_price_minor).max(0)
    } else {
        deposit_minor.max(0)
    }
}

#[cfg(test)]
mod repair_date_tests {
    use super::{is_iso_calendar_date, refund_amount_minor};

    #[test]
    fn manual_cancellation_date_requires_a_real_iso_calendar_day() {
        assert!(is_iso_calendar_date("2024-02-29"));
        assert!(is_iso_calendar_date("2026-11-28"));
        assert!(!is_iso_calendar_date("2026-02-29"));
        assert!(!is_iso_calendar_date("2026-02-30"));
        assert!(!is_iso_calendar_date("26-11-28"));
        assert!(!is_iso_calendar_date("٢٠٢٦-١١-٢٨"));
    }

    #[test]
    fn delivered_repair_refund_includes_deposit_overpayment() {
        assert_eq!(refund_amount_minor(true, 15_000, 10_000), 15_000);
        assert_eq!(refund_amount_minor(true, 5_000, 10_000), 10_000);
        assert_eq!(refund_amount_minor(false, 5_000, 10_000), 5_000);
        assert_eq!(refund_amount_minor(true, -1, -1), 0);
    }
}
