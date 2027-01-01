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
use crate::domain::identity::{
    approval_kind, ApprovalOperation, DomainError, Permission, Session, Timestamp,
};
use crate::domain::repair::{
    validate_customer, validate_default_text, validate_device_name, validate_issue,
    validate_money_minor, validate_optional_text, validate_warranty_days, RepairError,
    RepairFaultPreset, RepairId, RepairPartLine, RepairPayMethod, RepairServiceKind,
    RepairStatus, RepairTicket, RepairsOverview, MAX_REPAIR_ACCESSORIES_CHARS,
    MAX_REPAIR_CONDITION_CHARS, MAX_REPAIR_DUE_CHARS, MAX_REPAIR_FAULT_PRESET_CHARS,
    MAX_REPAIR_IMEI_CHARS, MAX_REPAIR_LOCK_CHARS, MAX_REPAIR_MODEL_CHARS, MAX_REPAIR_NOTE_CHARS,
    MAX_REPAIR_PART_CHARS, MAX_REPAIR_TECHNICIAN_CHARS,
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
    pub brand_id: Option<String>,
    pub model_name: Option<String>,
    pub device_condition: Option<String>,
    pub due_at: Option<i64>,
    /// Expected part (`0062`): paper only until confirmed at completion.
    pub expected_part: Option<ExpectedPartInput>,
}

#[derive(Debug, Clone)]
pub struct ExpectedPartInput {
    pub part_name: String,
    pub price_minor: i64,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PartLineConfirmation {
    pub line_id: String,
    /// `used` or `removed`.
    pub state: String,
}

#[derive(Debug, Clone)]
pub struct CustomerApprovalInput {
    pub approved_price_minor: i64,
    /// `whatsapp`, `call`, or `in_shop`.
    pub approval_method: String,
}

#[derive(Debug, Clone)]
pub struct PartLinePatch {
    /// `None` adds a new expected line.
    pub id: Option<String>,
    pub part_name: String,
    pub price_minor: i64,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
}

/// Server-classified edit (`0062`). `None` leaves a field as it was;
/// `Some(None)` clears a nullable field. Money/part fields are classified
/// by diff against the stored ticket, never by what the caller claims.
#[derive(Debug, Clone, Default)]
pub struct UpdateRepairInput {
    pub id: String,
    pub customer_name: Option<String>,
    pub customer_phone: Option<String>,
    pub device_name: Option<String>,
    pub brand_id: Option<Option<String>>,
    pub model_name: Option<Option<String>>,
    pub issue: Option<String>,
    pub accessories: Option<String>,
    pub device_condition: Option<String>,
    pub due_label: Option<String>,
    pub due_at: Option<Option<i64>>,
    pub technician_name: Option<Option<String>>,
    pub note: Option<String>,
    pub waiting_reason: Option<Option<String>>,
    pub estimated_price_minor: Option<i64>,
    pub final_price_minor: Option<i64>,
    pub parts_cost_minor: Option<i64>,
    pub deposit_minor: Option<i64>,
    pub deposit_pay_method: Option<String>,
    pub deposit_wallet_id: Option<Option<String>>,
    /// Full desired set of expected lines; omitted expected lines are
    /// removed (kept as `removed` rows).
    pub part_lines: Option<Vec<PartLinePatch>>,
    pub customer_approval: Option<CustomerApprovalInput>,
    /// Simple field: `None` leaves it, `Some(None)` clears it,
    /// `Some(Some(imei))` sets it (validated like intake).
    pub imei: Option<Option<String>>,
    /// Separately protected: changing the lock code (set or clear)
    /// requires the owner's PIN, like a money/part edit. The value is
    /// never returned or audited — only that it changed.
    pub device_lock: Option<Option<String>>,
    pub warranty_days: Option<i64>,
    /// Legacy part name / software source-server and its supplier.
    pub part_name: Option<String>,
    pub part_supplier: Option<String>,
    /// Track correction (hardware <-> software): moves the ticket between
    /// the two accounts, so a change is sensitive (owner PIN).
    pub service_kind: Option<String>,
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
    /// `Some("part"|"approval")` sets it while waiting; `Some("")` clears.
    pub waiting_reason: Option<String>,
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
    /// How a refund (final below deposit) goes back; defaults to the
    /// deposit's own method/wallet when known.
    pub refund_pay_method: Option<String>,
    pub refund_wallet_id: Option<String>,
    /// Confirm expected lines inside the delivery flow. Money/part
    /// sensitive: a non-empty confirmation requires the owner's PIN,
    /// exactly like the standalone `confirm_repair_part_lines`.
    pub confirm_part_lines: Option<Vec<PartLineConfirmation>>,
    /// The customer's approval for a final price above the originally
    /// quoted estimate (and above any previously approved price).
    /// Required then, and recorded atomically with the delivery.
    pub customer_approval: Option<CustomerApprovalInput>,
}

/// Cancel/undo input. `refund_pay_method` / `refund_wallet_id` state where
/// the cancellation refund actually went; when stated, that destination is
/// recorded (`0063`) and wallet/drawer/period figures follow it. When
/// omitted, the legacy behaviour stands: only a confirmed, proven wholly
/// cash payout posts to the drawer and anything else stays an explicit
/// unresolved gap.
#[derive(Debug, Clone, Default)]
pub struct CancelRepairInput {
    pub id: String,
    pub note: Option<String>,
    pub cash_payout_confirmed: bool,
    pub refund_pay_method: Option<String>,
    pub refund_wallet_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairPartDisposition {
    SellableReturn,
    Damaged,
    Consumed,
    MerchantReturn,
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
            Self::MerchantReturn => "merchant_return",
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
    // Legacy typed part blocks stock issue (it would double-count). A line
    // ticket (`0062`) is different: its expected line is paper, so issuing
    // from stock links that line instead of being blocked by it.
    let line_ticket = repair_repo::has_part_lines(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if !line_ticket && (!repair.part_name.trim().is_empty() || repair.parts_cost_minor != 0) {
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
    if line_ticket {
        // Link the first expected line to the issued product at its real
        // cost and confirm it used; with no expected line left, record a
        // used line. Either way the part counts exactly once.
        let linked = match repair_repo::first_expected_part_line_id(&mut tx, rid.as_str())
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
        {
            Some(line_id) => {
                repair_repo::link_part_line_product(&mut tx, &line_id, product_id, cost)
                    .await
                    .map_err(|_| DomainError::StorageUnavailable)?;
                repair_repo::set_part_line_state(
                    &mut tx, &line_id, "used", &actor.as_str(), now.as_millis(),
                )
                .await
                .map_err(|_| DomainError::StorageUnavailable)?
            }
            None => {
                let product_name = repair_repo::find_repair_part_issue(&mut tx, &issue_id)
                    .await
                    .map_err(|_| DomainError::StorageUnavailable)?
                    .map(|issue| issue.product_name)
                    .unwrap_or_default();
                repair_repo::insert_part_line(
                    &mut tx,
                    repair_repo::NewPartLine {
                        id: &uuid::Uuid::now_v7().to_string(),
                        repair_id: rid.as_str(),
                        state: "used",
                        part_name: &product_name,
                        price_minor: cost,
                        supplier_id: None,
                        supplier_name: "",
                        product_id: Some(product_id),
                        created_by: &actor.as_str(),
                        created_at: now.as_millis(),
                    },
                )
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
                true
            }
        };
        if linked {
            let used_cost = repair_repo::used_part_lines_cost(&mut tx, rid.as_str())
                .await
                .map_err(|_| DomainError::StorageUnavailable)?
                .unwrap_or(0);
            repair_repo::set_parts_cost(&mut tx, rid.as_str(), used_cost)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
        }
    }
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
    session.require_manager_account()?;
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
    refund_minor: Option<i64>,
) -> Result<Vec<repair_repo::RepairPartIssue>, RepairServiceError> {
    let evidence = evidence.trim();
    if evidence.is_empty() || evidence.chars().count() > 1000 {
        return Err(RepairError::AmountInvalid.into());
    }
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let now = Timestamp::now();
    let approval = session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::REPAIR_PART_DISPOSITION).with_target(issue_id),
            now,
        )?;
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
    if disposition == RepairPartDisposition::MerchantReturn {
        match refund_minor {
            Some(amount) if (0..=issue.unit_cost_minor).contains(&amount) => {}
            _ => return Err(RepairError::AmountInvalid.into()),
        }
    } else if refund_minor.is_some() {
        return Err(RepairError::AmountInvalid.into());
    }
    let returned_movement = if disposition == RepairPartDisposition::SellableReturn {
        Some(inventory_stock::restore_repair_part_in_tx(&mut tx, &actor, &issue.product_id,
            &issue.stock_movement_id, issue.unit_cost_minor, now).await
            .map_err(|_| DomainError::StorageUnavailable)?)
    } else { None };
    let disposition_id = uuid::Uuid::now_v7().to_string();
    repair_repo::insert_repair_part_disposition(&mut tx, &disposition_id, issue_id,
        disposition.as_str(), evidence, issue.unit_cost_minor, returned_movement.as_deref(), refund_minor,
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
    session.require_manager_account()?;
    let rid = RepairId::new(repair_id).ok_or(RepairError::NotFound)?;
    let now = Timestamp::now();
    let approval = session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::REPAIR_LEGACY_PARTS_ACK).with_target(repair_id),
            now,
        )?;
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
    session.require_manager_account()?;
    let rid = RepairId::new(repair_id).ok_or(RepairError::NotFound)?;
    let now = Timestamp::now();
    let approval = session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::REPAIR_HISTORICAL_COST).with_target(repair_id).with_amount(cost_minor),
            now,
        )?;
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
    session: &Session,
) -> Result<bool, DomainError> {
    if session.is_manager_account() {
        return Ok(true);
    }
    // The open till is not a seller the owner chose to trust with cost; it
    // is nobody yet. The seller setting below never applies to it.
    if session.is_open_mode() {
        return Ok(false);
    }
    let val = app_settings::get(conn, "ui.seller_can_view_cost")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(val.as_deref() == Some("on") || val.as_deref() == Some("true"))
}


fn storage_err() -> RepairServiceError {
    DomainError::StorageUnavailable.into()
}

/// Attach the ticket's part lines (masked by cost visibility) to a ticket
/// about to leave the service layer.
async fn with_part_lines(
    conn: &mut sqlx::SqliteConnection,
    mut ticket: RepairTicket,
    include_cost: bool,
) -> Result<RepairTicket, RepairServiceError> {
    ticket.part_lines = repair_repo::list_part_lines(conn, &ticket.id, include_cost)
        .await
        .map_err(|_| storage_err())?;
    Ok(ticket)
}

fn validate_waiting_reason(raw: Option<&str>) -> Result<Option<String>, RepairError> {
    match raw.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some("part") => Ok(Some("part".to_owned())),
        Some("approval") => Ok(Some("approval".to_owned())),
        Some(_) => Err(RepairError::StatusInvalid),
    }
}

fn validate_approval_method(raw: &str) -> Result<String, RepairError> {
    match raw.trim() {
        "whatsapp" | "call" | "in_shop" => Ok(raw.trim().to_owned()),
        _ => Err(RepairError::AmountInvalid),
    }
}

/// Resolve a part line's supplier snapshot: a named supplier's current name
/// is the snapshot; free text stays as written. Unknown supplier id refuses.
async fn resolve_supplier_snapshot(
    conn: &mut sqlx::SqliteConnection,
    supplier_id: Option<&str>,
    supplier_name: Option<&str>,
) -> Result<(Option<String>, String), RepairServiceError> {
    let supplier_id = supplier_id.map(str::trim).filter(|v| !v.is_empty());
    if let Some(id) = supplier_id {
        let name = repair_repo::supplier_name_by_id(conn, id)
            .await
            .map_err(|_| storage_err())?
            .ok_or(RepairError::NotFound)?;
        return Ok((Some(id.to_owned()), name));
    }
    let name = validate_default_text(supplier_name, "", MAX_REPAIR_PART_CHARS)?;
    Ok((None, name))
}

const DEFAULT_FAULT_PRESETS: &[(&str, &str)] = &[
    ("hardware", "شاشة"),
    ("hardware", "بطارية"),
    ("hardware", "سوكت شحن"),
    ("hardware", "فلاتة شحن"),
    ("hardware", "فلاتة باور"),
    ("hardware", "كاميرا"),
    ("hardware", "بصمة"),
    ("hardware", "سماعة / مايك"),
    ("hardware", "مياه"),
    ("software", "فورمات وتحديث"),
    ("software", "تخطي حساب جوجل FRP"),
    ("software", "فك رمز / باسورد"),
    ("software", "تفليش كامل / روم"),
    ("software", "نقل بيانات ونسخ احتياطي"),
    ("software", "تعريب وتطبيقات"),
    ("software", "حساب آي كلاود / أبل ID"),
];

/// Seed the shop's fault chips and sync in any default added since the
/// table was first seeded (e.g. «تعريب وتطبيقات»). Insert-or-ignore only:
/// a chip the shop hid stays hidden, and their own chips are untouched.
async fn ensure_fault_presets_seeded(
    conn: &mut sqlx::SqliteConnection,
    actor: &str,
    now_ms: i64,
) -> Result<(), RepairServiceError> {
    for (index, (kind, label)) in DEFAULT_FAULT_PRESETS.iter().enumerate() {
        repair_repo::insert_fault_preset_if_missing(
            conn,
            &uuid::Uuid::now_v7().to_string(),
            label,
            kind,
            index as i64,
            actor,
            now_ms,
        )
        .await
        .map_err(|_| storage_err())?;
    }
    Ok(())
}

pub async fn list_repair_fault_presets(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    include_hidden: bool,
) -> Result<Vec<RepairFaultPreset>, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let mut tx = pool.begin().await.map_err(|_| storage_err())?;
    ensure_fault_presets_seeded(&mut tx, &session.user_id().as_str(), Timestamp::now().as_millis())
        .await?;
    let presets = repair_repo::list_fault_presets(&mut tx, include_hidden)
        .await
        .map_err(|_| storage_err())?;
    tx.commit().await.map_err(|_| storage_err())?;
    Ok(presets)
}

pub async fn add_repair_fault_preset(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    label: &str,
    service_kind: &str,
) -> Result<RepairFaultPreset, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let kind = RepairServiceKind::parse(service_kind)?;
    let label = label.trim();
    if label.is_empty() || label.chars().count() > MAX_REPAIR_FAULT_PRESET_CHARS {
        return Err(RepairError::IssueRequired.into());
    }
    let now = Timestamp::now();
    let actor = session.user_id();
    let mut tx = pool.begin().await.map_err(|_| storage_err())?;
    ensure_fault_presets_seeded(&mut tx, &actor.as_str(), now.as_millis()).await?;
    let preset = repair_repo::upsert_fault_preset(
        &mut tx,
        &uuid::Uuid::now_v7().to_string(),
        label,
        kind.as_str(),
        1000,
        &actor.as_str(),
        now.as_millis(),
    )
    .await
    .map_err(|_| storage_err())?;
    audit::append(
        &mut tx,
        actor,
        audit::event::REPAIR_FAULT_PRESET_ADDED,
        now,
        Some(
            serde_json::json!({
                "preset_id": preset.id, "label": preset.label,
                "service_kind": preset.service_kind,
            })
            .to_string(),
        ),
    )
    .await
    .map_err(|_| storage_err())?;
    tx.commit().await.map_err(|_| storage_err())?;
    Ok(preset)
}

pub async fn hide_repair_fault_preset(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    preset_id: &str,
) -> Result<(), RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let now = Timestamp::now();
    let actor = session.user_id();
    let mut tx = pool.begin().await.map_err(|_| storage_err())?;
    if !repair_repo::hide_fault_preset(&mut tx, preset_id)
        .await
        .map_err(|_| storage_err())?
    {
        return Err(RepairError::NotFound.into());
    }
    audit::append(
        &mut tx,
        actor,
        audit::event::REPAIR_FAULT_PRESET_HIDDEN,
        now,
        Some(serde_json::json!({ "preset_id": preset_id }).to_string()),
    )
    .await
    .map_err(|_| storage_err())?;
    tx.commit().await.map_err(|_| storage_err())?;
    Ok(())
}

/// Reveal a ticket's lock code. Manager-only (no finer permission exists),
/// audited without the value. Sellers are refused in the backend.
pub async fn reveal_repair_lock(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    repair_id: &str,
) -> Result<String, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    session.require_manager_account()?;
    let rid = RepairId::new(repair_id).ok_or(RepairError::NotFound)?;
    let now = Timestamp::now();
    let actor = session.user_id();
    let mut tx = pool.begin().await.map_err(|_| storage_err())?;
    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| storage_err())?
        .ok_or(RepairError::NotFound)?;
    let lock = repair_repo::device_lock_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| storage_err())?
        .unwrap_or_default();
    audit::append(
        &mut tx,
        actor,
        audit::event::REPAIR_LOCK_REVEALED,
        now,
        Some(
            serde_json::json!({
                "repair_id": rid.as_str(), "ticket_no": existing.ticket_no,
                "had_lock": !lock.is_empty(),
            })
            .to_string(),
        ),
    )
    .await
    .map_err(|_| storage_err())?;
    tx.commit().await.map_err(|_| storage_err())?;
    Ok(lock)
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
    let include_cost = can_view_cost(&mut conn, &session).await?;
    ensure_fault_presets_seeded(
        &mut conn,
        &session.user_id().as_str(),
        Timestamp::now().as_millis(),
    )
    .await?;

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

    let approval = session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::REPAIR_MANUAL_CANCELLATION_DATE).with_target(id),
            now,
        )?;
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
    let mut parts_cost_minor = validate_money_minor(input.parts_cost_minor.unwrap_or(0))?;
    let mut part_name = validate_default_text(input.part_name.as_deref(), "", MAX_REPAIR_PART_CHARS)?;
    let part_supplier =
        validate_default_text(input.part_supplier.as_deref(), "", MAX_REPAIR_PART_CHARS)?;
    let deposit_minor = validate_money_minor(input.deposit_minor)?;
    let pay_method = RepairPayMethod::parse(input.pay_method.as_deref().unwrap_or("cash"))?;
    let technician_name =
        validate_optional_text(input.technician_name.as_deref(), MAX_REPAIR_TECHNICIAN_CHARS)?;
    let warranty_days = validate_warranty_days(input.warranty_days.unwrap_or(0))?;
    let note = validate_default_text(input.note.as_deref(), "", MAX_REPAIR_NOTE_CHARS)?;
    let brand_id = validate_optional_text(input.brand_id.as_deref(), 64)?;
    let model_name = validate_optional_text(input.model_name.as_deref(), MAX_REPAIR_MODEL_CHARS)?;
    let device_condition = validate_default_text(
        input.device_condition.as_deref(),
        "",
        MAX_REPAIR_CONDITION_CHARS,
    )?;
    if input.due_at.is_some_and(|due| due < 0) {
        return Err(RepairError::AmountInvalid.into());
    }
    // Software has no part lines: an expected part sent for a software
    // ticket is the credit/share source, folded into the legacy fields
    // («المصدر/السيرفر» + «تكلفة كريدت/شير») instead of creating a line
    // nobody will ever confirm.
    let software_expected = if service_kind.as_str() == "software" {
        input.expected_part.as_ref()
    } else {
        None
    };
    if let Some(part) = software_expected {
        if part_name.is_empty() {
            part_name = validate_default_text(
                Some(part.part_name.as_str()),
                "",
                MAX_REPAIR_PART_CHARS,
            )?;
        }
        if parts_cost_minor == 0 {
            parts_cost_minor = validate_money_minor(part.price_minor)?;
        }
    }
    // An expected part line and legacy part fields are two truths for one
    // part; refuse the mixture instead of double-counting later.
    let expected_part = match &input.expected_part {
        Some(_) if software_expected.is_some() => None,
        Some(part) => {
            if parts_cost_minor != 0 || !part_name.is_empty() || !part_supplier.is_empty() {
                return Err(RepairError::AmountInvalid.into());
            }
            let name = part.part_name.trim();
            if name.is_empty() || name.chars().count() > MAX_REPAIR_PART_CHARS {
                return Err(RepairError::AmountInvalid.into());
            }
            Some((
                name.to_owned(),
                validate_money_minor(part.price_minor)?,
                part.supplier_id.clone(),
                part.supplier_name.clone(),
            ))
        }
        None => None,
    };

    let now = Timestamp::now();
    let actor = session.user_id();
    let id = RepairId::generate();

    // Delivered at intake with an expected part: the part was fitted, so
    // the line is born `used` and its price is the parts cost. Otherwise
    // an expected line costs nothing until completion confirms it.
    let effective_parts_cost_minor = if input.deliver_now {
        expected_part
            .as_ref()
            .map(|(_, price, _, _)| *price)
            .unwrap_or(parts_cost_minor)
    } else if expected_part.is_some() {
        0
    } else {
        parts_cost_minor
    };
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
    let include_cost = can_view_cost(&mut tx, &session).await?;
    // A seller who may not view cost cannot set it either: typed cost is
    // ignored (never stored), so the counter flow still works and the
    // owner records the real cost later.
    let (parts_cost_minor, expected_part) = if include_cost {
        (parts_cost_minor, expected_part)
    } else {
        (
            0,
            expected_part.map(|(name, _price, supplier_id, supplier_name)| {
                (name, 0, supplier_id, supplier_name)
            }),
        )
    };
    let effective_parts_cost_minor = if include_cost {
        effective_parts_cost_minor
    } else {
        0
    };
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

    if let Some(brand) = brand_id.as_deref() {
        if !repair_repo::brand_exists(&mut tx, brand)
            .await
            .map_err(|_| storage_err())?
        {
            return Err(RepairError::NotFound.into());
        }
    }
    let expected_supplier = match &expected_part {
        Some((_, _, supplier_id, supplier_name)) => Some(
            resolve_supplier_snapshot(&mut tx, supplier_id.as_deref(), supplier_name.as_deref())
                .await?,
        ),
        None => None,
    };
    // Deposit provenance (`0062`): where the deposit landed is recorded on
    // the ticket, separate from the delivery settlement wallet.
    let (deposit_pay_method, deposit_wallet_id) = if input.deliver_now || effective_deposit == 0 {
        (None, None)
    } else {
        (
            Some(pay_method.as_str().to_owned()),
            pay_wallet_id.clone(),
        )
    };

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
            parts_cost_minor: effective_parts_cost_minor,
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
            brand_id: brand_id.as_deref(),
            model_name: model_name.as_deref(),
            device_condition: &device_condition,
            due_at: input.due_at,
            deposit_pay_method: deposit_pay_method.as_deref(),
            deposit_wallet_id: deposit_wallet_id.as_deref(),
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
        Some(effective_parts_cost_minor),
        "ticket_created",
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    if let (Some((name, price, _, _)), Some((supplier_id, supplier_name))) =
        (&expected_part, &expected_supplier)
    {
        repair_repo::insert_part_line(
            &mut tx,
            repair_repo::NewPartLine {
                id: &uuid::Uuid::now_v7().to_string(),
                repair_id: id.as_str(),
                state: if input.deliver_now { "used" } else { "expected" },
                part_name: name,
                price_minor: *price,
                supplier_id: supplier_id.as_deref(),
                supplier_name,
                product_id: None,
                created_by: &actor.as_str(),
                created_at: now.as_millis(),
            },
        )
        .await
        .map_err(|_| storage_err())?;
    }

    // `pay_wallet_id` is the delivery settlement wallet only; a deposit's
    // wallet lives in `deposit_wallet_id` so the two never overwrite.
    if input.deliver_now {
        repair_repo::set_pay_wallet(&mut tx, id.as_str(), pay_wallet_id.as_deref())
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
        "deposit_pay_method": deposit_pay_method,
        "has_expected_part": expected_part.is_some(),
    })
    .to_string();
    audit::append(&mut tx, actor, audit::event::REPAIR_CREATED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let ticket = with_part_lines(&mut tx, raw.into_ticket(include_cost), include_cost).await?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(ticket)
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
    let waiting_reason = match input.waiting_reason.as_deref() {
        Some(raw) => Some(validate_waiting_reason(Some(raw))?),
        None => None,
    };

    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let include_cost = can_view_cost(&mut tx, &session).await?;

    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(RepairError::NotFound)?;
    if matches!(existing.status.as_str(), "delivered" | "cancelled") {
        return Err(RepairError::AlreadyDelivered.into());
    }

    // A seller who may not view cost cannot set it on a status move either.
    let parts_cost_minor = if include_cost { parts_cost_minor } else { None };
    // Money/part fields riding on a status move are still money/part edits
    // (`0062`): classified by diff, owner PIN required, and an estimate
    // above the original quote needs the customer's approval recorded via
    // `update_repair` — this command cannot record it.
    let money_changed = estimated_price_minor
        .is_some_and(|v| v != existing.estimated_price_minor)
        || parts_cost_minor.is_some_and(|v| v != existing.parts_cost_minor)
        || part_name.as_deref().is_some_and(|v| v != existing.part_name)
        || part_supplier
            .as_deref()
            .is_some_and(|v| v != existing.part_supplier);
    let mut approved_by = None;
    if money_changed {
        if let Some(new_estimate) = estimated_price_minor {
            let original = existing
                .original_estimated_price_minor
                .unwrap_or(existing.estimated_price_minor);
            let approved = existing.approved_price_minor.unwrap_or(original);
            if new_estimate > original.max(approved) {
                return Err(RepairError::CustomerApprovalRequired.into());
            }
        }
        let approval = session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::REPAIR_STATUS).with_target(rid.as_str()),
            now,
        )?;
        approved_by = Some(
            approval_service::consume_in_tx(&mut tx, &session, approval)
                .await?
                .ok_or(DomainError::OwnerApprovalRequired)?,
        );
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
        waiting_reason.as_ref().map(|r| r.as_deref()),
        now.as_millis(),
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
        "waiting_reason": updated.waiting_reason,
        "money_changed": money_changed,
        "approved_by": approved_by.as_ref().map(|u| u.as_str()),
    })
    .to_string();
    audit::append(&mut tx, actor, audit::event::REPAIR_UPDATED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let ticket = with_part_lines(&mut tx, updated.into_ticket(include_cost), include_cost).await?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(ticket)
}


/// Apply expected-line confirmations inside an open transaction and return
/// the resulting parts cost (used lines + stock issues no line represents).
async fn apply_part_line_confirmations(
    conn: &mut sqlx::SqliteConnection,
    repair_id: &str,
    confirmations: &[PartLineConfirmation],
    actor: &str,
    now_ms: i64,
) -> Result<i64, RepairServiceError> {
    let lines = repair_repo::list_part_lines(conn, repair_id, true)
        .await
        .map_err(|_| storage_err())?;
    for confirmation in confirmations {
        if !matches!(confirmation.state.as_str(), "used" | "removed") {
            return Err(RepairError::AmountInvalid.into());
        }
        let line = lines
            .iter()
            .find(|l| l.id == confirmation.line_id)
            .ok_or(RepairError::NotFound)?;
        if line.state != "expected" {
            return Err(RepairError::AmountInvalid.into());
        }
        if !repair_repo::set_part_line_state(
            conn,
            &confirmation.line_id,
            &confirmation.state,
            actor,
            now_ms,
        )
        .await
        .map_err(|_| storage_err())?
        {
            return Err(RepairError::AmountInvalid.into());
        }
    }
    let used = repair_repo::used_part_lines_cost(conn, repair_id)
        .await
        .map_err(|_| storage_err())?
        .unwrap_or(0);
    let unlinked = repair_repo::unlinked_stock_parts_cost(conn, repair_id)
        .await
        .map_err(|_| storage_err())?;
    Ok(used.checked_add(unlinked).ok_or(RepairError::AmountInvalid)?)
}

/// Confirm expected part lines at completion (standalone). Money/part
/// sensitive: owner PIN required — the same gate `deliver_repair` applies
/// when confirmations ride inside the delivery flow.
pub async fn confirm_repair_part_lines(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    repair_id: &str,
    confirmations: Vec<PartLineConfirmation>,
) -> Result<RepairTicket, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let rid = RepairId::new(repair_id).ok_or(RepairError::NotFound)?;
    let now = Timestamp::now();
    let approval = session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::REPAIR_PART_LINES_CONFIRM).with_target(repair_id),
            now,
        )?;
    let actor = session.user_id();
    let mut tx = pool.begin().await.map_err(|_| storage_err())?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
        .await?
        .ok_or(DomainError::OwnerApprovalRequired)?;
    let include_cost = can_view_cost(&mut tx, &session).await?;
    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| storage_err())?
        .ok_or(RepairError::NotFound)?;
    if matches!(existing.status.as_str(), "delivered" | "cancelled") {
        return Err(RepairError::TicketClosedForMoneyEdit.into());
    }
    let parts_cost = apply_part_line_confirmations(
        &mut tx,
        rid.as_str(),
        &confirmations,
        &actor.as_str(),
        now.as_millis(),
    )
    .await?;
    repair_repo::set_parts_cost(&mut tx, rid.as_str(), parts_cost)
        .await
        .map_err(|_| storage_err())?;
    if existing.parts_cost_minor != parts_cost {
        repair_repo::append_cost_history(
            &mut tx,
            rid.as_str(),
            &actor.as_str(),
            now.as_millis(),
            "estimate",
            Some(existing.parts_cost_minor),
            Some(parts_cost),
            "part_lines_confirmed",
        )
        .await
        .map_err(|_| storage_err())?;
    }
    audit::append(
        &mut tx,
        actor,
        audit::event::REPAIR_PART_LINES_CONFIRMED,
        now,
        Some(
            serde_json::json!({
                "repair_id": rid.as_str(), "ticket_no": existing.ticket_no,
                "confirmations": confirmations.iter().map(|c| serde_json::json!({
                    "line_id": c.line_id, "state": c.state,
                })).collect::<Vec<_>>(),
                "parts_cost_minor": parts_cost,
                "approved_by": approved_by.as_str(),
            })
            .to_string(),
        ),
    )
    .await
    .map_err(|_| storage_err())?;
    let raw = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| storage_err())?
        .ok_or(RepairError::NotFound)?;
    let ticket = with_part_lines(&mut tx, raw.into_ticket(include_cost), include_cost).await?;
    tx.commit().await.map_err(|_| storage_err())?;
    Ok(ticket)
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
    let include_cost = can_view_cost(&mut tx, &session).await?;

    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(RepairError::NotFound)?;
    if matches!(existing.status.as_str(), "delivered" | "cancelled") {
        return Err(RepairError::AlreadyDelivered.into());
    }

    // A final price above the originally quoted estimate (and above any
    // price the customer already approved) needs the customer's recorded
    // approval in this same command — a seller alone cannot raise the
    // price at the counter. The approval is written atomically with the
    // delivery below.
    let original_estimate = existing
        .original_estimated_price_minor
        .unwrap_or(existing.estimated_price_minor);
    let previously_approved = existing.approved_price_minor.unwrap_or(original_estimate);
    let approval_required = final_price_minor > original_estimate.max(previously_approved);
    let customer_approval = match &input.customer_approval {
        Some(approval) => {
            let approved_price = validate_money_minor(approval.approved_price_minor)?;
            let method = validate_approval_method(&approval.approval_method)?;
            if approval_required && approved_price < final_price_minor {
                return Err(RepairError::CustomerApprovalRequired.into());
            }
            // Only an approval that actually covers this final price is
            // recorded; a stale lower approval never overwrites history.
            (approved_price >= final_price_minor).then_some((approved_price, method))
        }
        None if approval_required => {
            return Err(RepairError::CustomerApprovalRequired.into());
        }
        None => None,
    };

    // Confirming expected part lines is money/part work wherever it
    // happens: inside delivery it needs the same fresh owner-PIN approval
    // as the standalone command, consumed in this transaction so a refused
    // delivery does not burn it.
    let parts_cost_opt = if include_cost { parts_cost_opt } else { None };
    // Software tickets have no part lines to confirm (historical expected
    // lines on a software ticket stay paper; the credit/share cost is the
    // typed/existing cost, never a line sum).
    let is_software = existing.service_kind == "software";
    let mut part_confirmation_approved_by = None;
    if !is_software
        && input
            .confirm_part_lines
            .as_ref()
            .is_some_and(|confirmations| !confirmations.is_empty())
    {
        let approval = session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::REPAIR_DELIVER).with_target(rid.as_str()).with_amount(final_price_minor),
            now,
        )?;
        part_confirmation_approved_by = Some(
            approval_service::consume_in_tx(&mut tx, &session, approval)
                .await?
                .ok_or(DomainError::OwnerApprovalRequired)?,
        );
    }
    let confirmed_cost = match &input.confirm_part_lines {
        Some(confirmations) if !is_software && !confirmations.is_empty() => Some(
            apply_part_line_confirmations(
                &mut tx,
                rid.as_str(),
                confirmations,
                &actor.as_str(),
                now.as_millis(),
            )
            .await?,
        ),
        _ => None,
    };
    let line_cost = if !is_software && repair_repo::has_part_lines(&mut tx, rid.as_str())
        .await
        .map_err(|_| storage_err())?
    {
        // Lines are the truth; legacy fields are ignored, never added.
        let used = repair_repo::used_part_lines_cost(&mut tx, rid.as_str())
            .await
            .map_err(|_| storage_err())?
            .unwrap_or(0);
        let unlinked = repair_repo::unlinked_stock_parts_cost(&mut tx, rid.as_str())
            .await
            .map_err(|_| storage_err())?;
        Some(used.checked_add(unlinked).ok_or(RepairError::AmountInvalid)?)
    } else {
        None
    };
    let linked_parts_cost = repair_repo::linked_repair_parts_cost(&mut tx, rid.as_str())
        .await.map_err(|_| DomainError::StorageUnavailable)?;
    let effective_parts_cost = if let Some(cost) = confirmed_cost.or(line_cost) {
        if parts_cost_opt.is_some_and(|entered| entered != cost) {
            return Err(RepairError::AmountInvalid.into());
        }
        cost
    } else if let Some(linked_cost) = linked_parts_cost {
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
    let actor_id = actor.as_str();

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
            approved_price_minor: customer_approval.as_ref().map(|(price, _)| *price),
            approved_at: customer_approval.as_ref().map(|_| now.as_millis()),
            approved_by: customer_approval.as_ref().map(|_| actor_id.as_str()),
            approval_method: customer_approval
                .as_ref()
                .map(|(_, method)| method.as_str()),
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

    // Settlement wallet is exactly what this delivery resolved — clearing
    // it for cash keeps a deposit wallet from absorbing the remainder.
    repair_repo::set_pay_wallet(&mut tx, rid.as_str(), pay_wallet_id.as_deref())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    // Final below deposit: the difference goes back as an explicit refund
    // record with its own method/wallet posting — never a silent clamp.
    let refund_minor = existing
        .deposit_minor
        .checked_sub(final_price_minor)
        .filter(|amount| *amount > 0);
    let mut refund_method: Option<String> = None;
    if let Some(refund) = refund_minor {
        let method = RepairPayMethod::parse(
            input
                .refund_pay_method
                .as_deref()
                .or(existing.deposit_pay_method.as_deref())
                .unwrap_or(pay_method.as_str()),
        )?;
        let chosen_wallet = input.refund_wallet_id.as_deref().or_else(|| {
            if existing.deposit_pay_method.as_deref() == Some(method.as_str()) {
                existing.deposit_wallet_id.as_deref()
            } else {
                None
            }
        });
        let refund_wallet_id = wallet_service::resolve_payment_wallet_id(
            &mut tx,
            method.as_str(),
            chosen_wallet,
        )
        .await
        .map_err(|err| match err {
            wallet_service::PaymentWalletFailure::Storage(_) => storage_err(),
            wallet_service::PaymentWalletFailure::NotEligible(_) => {
                RepairError::PayWalletInvalid.into()
            }
        })?;
        repair_repo::record_delivery_refund(
            &mut tx,
            rid.as_str(),
            refund,
            method.as_str(),
            refund_wallet_id.as_deref(),
            &actor.as_str(),
            now.as_millis(),
        )
        .await
        .map_err(|_| storage_err())?;
        if method == RepairPayMethod::Cash {
            repair_repo::capture_cash_delivery_refund(
                &mut tx,
                rid.as_str(),
                refund,
                &actor.as_str(),
                now.as_millis(),
            )
            .await
            .map_err(|_| storage_err())?;
        }
        refund_method = Some(method.as_str().to_owned());
    }

    let detail = serde_json::json!({
        "repair_id": rid.as_str(),
        "ticket_no": delivered.ticket_no,
        "service_kind": delivered.service_kind,
        "final_price_minor": final_price_minor,
        "parts_cost_minor": effective_parts_cost,
        "pay_method": pay_method.as_str(),
        "refund_minor": refund_minor,
        "refund_pay_method": refund_method,
        "lock_cleared": !existing.device_lock.is_empty(),
        "confirmed_part_lines": input.confirm_part_lines.as_ref().map(|c| c.len()),
        "part_confirmation_approved_by":
            part_confirmation_approved_by.as_ref().map(|u| u.as_str()),
        "customer_approval": customer_approval.as_ref().map(|(price, method)| {
            serde_json::json!({
                "approved_price_minor": price,
                "approval_method": method,
            })
        }),
    })
    .to_string();
    audit::append(&mut tx, actor, audit::event::REPAIR_DELIVERED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let raw = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| storage_err())?
        .ok_or(RepairError::NotFound)?;
    let ticket = with_part_lines(&mut tx, raw.into_ticket(include_cost), include_cost).await?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(ticket)
}

/// Server-classified edit (`0062`). Simple fields are free; money/part
/// fields — classified here by diff against the stored ticket — require a
/// fresh owner-PIN approval consumed in the same transaction. A seller
/// alone is refused in the backend; a seller with the owner's approval is
/// the designed till flow (`ADR-017`). Mixed patches are atomic: a refusal
/// saves nothing. A price above the originally quoted estimate additionally
/// requires the customer's recorded approval in the same command.
pub async fn update_repair(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    input: UpdateRepairInput,
) -> Result<RepairTicket, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let rid = RepairId::new(&input.id).ok_or(RepairError::NotFound)?;
    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool.begin().await.map_err(|_| storage_err())?;
    let include_cost = can_view_cost(&mut tx, &session).await?;
    let existing = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| storage_err())?
        .ok_or(RepairError::NotFound)?;
    let existing_lines = repair_repo::list_part_lines(&mut tx, rid.as_str(), true)
        .await
        .map_err(|_| storage_err())?;

    // ---- merged simple values -------------------------------------------
    let (customer_name, customer_phone) = validate_customer(
        input.customer_name.as_deref().unwrap_or(&existing.customer_name),
        input.customer_phone.as_deref().unwrap_or(&existing.customer_phone),
    )?;
    let device_name = validate_device_name(
        input.device_name.as_deref().unwrap_or(&existing.device_name),
    )?;
    let brand_id = match &input.brand_id {
        Some(value) => validate_optional_text(value.as_deref(), 64)?,
        None => existing.brand_id.clone(),
    };
    if let Some(brand) = brand_id.as_deref() {
        if !repair_repo::brand_exists(&mut tx, brand)
            .await
            .map_err(|_| storage_err())?
        {
            return Err(RepairError::NotFound.into());
        }
    }
    let model_name = match &input.model_name {
        Some(value) => validate_optional_text(value.as_deref(), MAX_REPAIR_MODEL_CHARS)?,
        None => existing.model_name.clone(),
    };
    let issue = validate_issue(input.issue.as_deref().unwrap_or(&existing.issue))?;
    let accessories = validate_default_text(
        Some(input.accessories.as_deref().unwrap_or(&existing.accessories)),
        "",
        MAX_REPAIR_ACCESSORIES_CHARS,
    )?;
    let device_condition = validate_default_text(
        Some(
            input
                .device_condition
                .as_deref()
                .unwrap_or(&existing.device_condition),
        ),
        "",
        MAX_REPAIR_CONDITION_CHARS,
    )?;
    let due_label = validate_default_text(
        Some(input.due_label.as_deref().unwrap_or(&existing.due_label)),
        "",
        MAX_REPAIR_DUE_CHARS,
    )?;
    let due_at = match input.due_at {
        Some(value) => value,
        None => existing.due_at,
    };
    if due_at.is_some_and(|due| due < 0) {
        return Err(RepairError::AmountInvalid.into());
    }
    let technician_name = match &input.technician_name {
        Some(value) => validate_optional_text(value.as_deref(), MAX_REPAIR_TECHNICIAN_CHARS)?,
        None => existing.technician_name.clone(),
    };
    let note = validate_default_text(
        Some(input.note.as_deref().unwrap_or(&existing.note)),
        "",
        MAX_REPAIR_NOTE_CHARS,
    )?;
    let waiting_reason = match &input.waiting_reason {
        Some(value) => validate_waiting_reason(value.as_deref())?,
        None => existing.waiting_reason.clone(),
    };
    let warranty_days = match input.warranty_days {
        Some(days) => validate_warranty_days(days)?,
        None => existing.warranty_days,
    };
    let service_kind = match &input.service_kind {
        Some(raw) => RepairServiceKind::parse(raw)?.as_str().to_owned(),
        None => existing.service_kind.clone(),
    };
    let kind_changed = service_kind != existing.service_kind;
    let part_name = validate_default_text(
        Some(input.part_name.as_deref().unwrap_or(&existing.part_name)),
        "",
        MAX_REPAIR_PART_CHARS,
    )?;
    let part_supplier = validate_default_text(
        Some(
            input
                .part_supplier
                .as_deref()
                .unwrap_or(&existing.part_supplier),
        ),
        "",
        MAX_REPAIR_PART_CHARS,
    )?;
    // IMEI is a simple field, validated exactly like intake.
    let imei = match &input.imei {
        Some(value) => validate_optional_text(value.as_deref(), MAX_REPAIR_IMEI_CHARS)?,
        None => existing.imei.clone(),
    };
    // The lock code is separately protected: any change (set or clear)
    // needs the owner's PIN below, and the value itself is never returned
    // or audited.
    let device_lock = match &input.device_lock {
        Some(value) => {
            validate_default_text(value.as_deref(), "", MAX_REPAIR_LOCK_CHARS)?
        }
        None => existing.device_lock.clone(),
    };
    let lock_changed = device_lock != existing.device_lock;

    // ---- merged money values --------------------------------------------
    let estimated_price_minor = match input.estimated_price_minor {
        Some(v) => validate_money_minor(v)?,
        None => existing.estimated_price_minor,
    };
    let final_price_minor = match input.final_price_minor {
        Some(v) => validate_money_minor(v)?,
        None => existing.final_price_minor,
    };
    let deposit_minor = match input.deposit_minor {
        Some(v) => validate_money_minor(v)?,
        None => existing.deposit_minor,
    };
    // Effective deposit source: new tickets recorded it; a legacy open
    // ticket's `pay_method` still names its deposit method.
    let old_deposit_method = existing
        .deposit_pay_method
        .clone()
        .unwrap_or_else(|| existing.pay_method.clone());
    let old_deposit_wallet = existing.deposit_wallet_id.clone();
    let deposit_method = match &input.deposit_pay_method {
        Some(raw) => RepairPayMethod::parse(raw)?.as_str().to_owned(),
        None => old_deposit_method.clone(),
    };
    let deposit_wallet_input = match &input.deposit_wallet_id {
        Some(value) => value.clone(),
        // Moving the deposit to a method no wallet receives clears the
        // wallet unless the caller explicitly named one (which then
        // refuses in resolution, as a wallet cannot take cash).
        None if matches!(deposit_method.as_str(), "vf" | "instapay") => {
            old_deposit_wallet.clone()
        }
        None => None,
    };
    let deposit_wallet_id = if deposit_minor > 0 {
        wallet_service::resolve_payment_wallet_id(
            &mut tx,
            &deposit_method,
            deposit_wallet_input.as_deref(),
        )
        .await
        .map_err(|err| match err {
            wallet_service::PaymentWalletFailure::Storage(_) => storage_err(),
            wallet_service::PaymentWalletFailure::NotEligible(_) => {
                RepairError::PayWalletInvalid.into()
            }
        })?
    } else {
        None
    };
    let deposit_pay_method = (deposit_minor > 0).then(|| deposit_method.clone());

    // ---- part lines diff --------------------------------------------------
    // Desired expected set, resolved with supplier snapshots. `None` patch
    // leaves lines untouched.
    struct DesiredLine {
        id: Option<String>,
        part_name: String,
        price_minor: i64,
        supplier_id: Option<String>,
        supplier_name: String,
    }
    let mut desired_lines: Option<Vec<DesiredLine>> = None;
    let mut lines_changed = false;
    if let Some(patch_lines) = &input.part_lines.filter(|_| service_kind != "software") {
        let mut desired = Vec::new();
        for patch in patch_lines {
            let name = patch.part_name.trim();
            if name.is_empty() || name.chars().count() > MAX_REPAIR_PART_CHARS {
                return Err(RepairError::AmountInvalid.into());
            }
            let (supplier_id, supplier_name) = resolve_supplier_snapshot(
                &mut tx,
                patch.supplier_id.as_deref(),
                patch.supplier_name.as_deref(),
            )
            .await?;
            // A seller who may not view cost keeps the stored line price
            // (their masked copy reads 0); a new line from them costs 0
            // until the owner prices it.
            let price_minor = if include_cost {
                validate_money_minor(patch.price_minor)?
            } else {
                patch
                    .id
                    .as_ref()
                    .and_then(|id| existing_lines.iter().find(|l| &l.id == id))
                    .and_then(|l| l.price_minor)
                    .unwrap_or(0)
            };
            desired.push(DesiredLine {
                id: patch.id.clone(),
                part_name: name.to_owned(),
                price_minor,
                supplier_id,
                supplier_name,
            });
        }
        let current_expected: Vec<&RepairPartLine> = existing_lines
            .iter()
            .filter(|l| l.state == "expected")
            .collect();
        lines_changed = desired.len() != current_expected.len()
            || desired.iter().any(|d| match &d.id {
                None => true,
                Some(id) => !current_expected.iter().any(|l| {
                    &l.id == id
                        && l.part_name == d.part_name
                        && l.price_minor == Some(d.price_minor)
                        && l.supplier_id == d.supplier_id
                        && l.supplier_name == d.supplier_name
                }),
            });
        let mut seen_ids = std::collections::HashSet::new();
        for d in &desired {
            if let Some(id) = &d.id {
                if !seen_ids.insert(id.clone()) {
                    return Err(RepairError::AmountInvalid.into());
                }
            }
        }
        // A patch naming a used/removed/foreign line is refused, not
        // silently reinterpreted.
        for d in &desired {
            if let Some(id) = &d.id {
                if !existing_lines
                    .iter()
                    .any(|l| &l.id == id && l.state == "expected")
                {
                    return Err(RepairError::AmountInvalid.into());
                }
            }
        }
        desired_lines = Some(desired);
    }
    let has_lines_after = service_kind != "software"
        && (desired_lines
            .as_ref()
            .map(|d| !d.is_empty())
            .unwrap_or(!existing_lines.is_empty())
            || existing_lines.iter().any(|l| l.state != "expected"));
    // A seller who may not view cost cannot set it: their typed value is
    // ignored and the stored cost stands.
    let typed_parts_cost = if include_cost {
        input.parts_cost_minor
    } else {
        None
    };
    let parts_cost_minor = if has_lines_after {
        // Lines are the truth: expected lines cost nothing, used lines and
        // unrepresented stock issues count once. A typed override that
        // disagrees is refused rather than silently replacing the lines.
        let used: i64 = existing_lines
            .iter()
            .filter(|l| l.state == "used")
            .filter_map(|l| l.price_minor)
            .sum();
        let unlinked = repair_repo::unlinked_stock_parts_cost(&mut tx, rid.as_str())
            .await
            .map_err(|_| storage_err())?;
        let line_cost = used
            .checked_add(unlinked)
            .ok_or(RepairError::AmountInvalid)?;
        if typed_parts_cost.is_some_and(|entered| entered != line_cost) {
            return Err(RepairError::AmountInvalid.into());
        }
        line_cost
    } else {
        match typed_parts_cost {
            Some(v) => validate_money_minor(v)?,
            None => existing.parts_cost_minor,
        }
    };

    // ---- classification ---------------------------------------------------
    let money_changed = estimated_price_minor != existing.estimated_price_minor
        || final_price_minor != existing.final_price_minor
        || parts_cost_minor != existing.parts_cost_minor
        || deposit_minor != existing.deposit_minor
        || (deposit_minor > 0
            && (deposit_method != old_deposit_method
                || deposit_wallet_id != old_deposit_wallet))
        || lines_changed
        || (!has_lines_after
            && (part_name != existing.part_name
                || part_supplier != existing.part_supplier));
    let closed = matches!(existing.status.as_str(), "delivered" | "cancelled");
    if closed && (money_changed || lock_changed) {
        return Err(RepairError::TicketClosedForMoneyEdit.into());
    }
    // Money/part edits, lock-code changes and track corrections share the
    // owner-PIN gate. A track correction is allowed on a closed ticket
    // (that is when the wrong account shows), still only with the PIN.
    let sensitive_changed = money_changed || lock_changed || kind_changed;

    // Customer approval for a price above the original quote.
    let original_estimate = existing
        .original_estimated_price_minor
        .unwrap_or(existing.estimated_price_minor);
    let previously_approved = existing.approved_price_minor.unwrap_or(original_estimate);
    let new_price = estimated_price_minor.max(final_price_minor);
    let price_increased = (estimated_price_minor != existing.estimated_price_minor
        || final_price_minor != existing.final_price_minor)
        && new_price > original_estimate.max(previously_approved);
    let mut approved_price_minor = existing.approved_price_minor;
    let mut approved_at = existing.approved_at;
    let mut approved_by_customer = existing.approved_by.clone();
    let mut approval_method = existing.approval_method.clone();
    if let Some(approval) = &input.customer_approval {
        let approved_price = validate_money_minor(approval.approved_price_minor)?;
        let method = validate_approval_method(&approval.approval_method)?;
        if price_increased && approved_price < new_price {
            return Err(RepairError::CustomerApprovalRequired.into());
        }
        approved_price_minor = Some(approved_price);
        approved_at = Some(now.as_millis());
        approved_by_customer = Some(actor.as_str().to_owned());
        approval_method = Some(method);
    } else if price_increased {
        return Err(RepairError::CustomerApprovalRequired.into());
    }

    // Owner PIN for money/part edits and lock-code changes, consumed in
    // this transaction. A refusal is audited and saves nothing (mixed
    // patches stay atomic).
    let mut approved_by = None;
    if sensitive_changed {
        match session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(rid.as_str()),
            now,
        ) {
            Ok(approval) => {
                approved_by = Some(
                    approval_service::consume_in_tx(&mut tx, &session, approval)
                        .await?
                        .ok_or(DomainError::OwnerApprovalRequired)?,
                );
            }
            Err(err) => {
                let _ = audit::append(
                    &mut tx,
                    actor.clone(),
                    audit::event::REPAIR_EDITED,
                    now,
                    Some(
                        serde_json::json!({
                            "repair_id": rid.as_str(),
                            "ticket_no": existing.ticket_no,
                            "refused": true,
                            "reason": "owner_approval_required",
                            "sensitive": true,
                        })
                        .to_string(),
                    ),
                )
                .await;
                let _ = tx.commit().await;
                return Err(err.into());
            }
        }
    }

    // ---- write ------------------------------------------------------------
    let (legacy_part_name, legacy_part_supplier) = if has_lines_after {
        (String::new(), String::new())
    } else {
        (part_name.clone(), part_supplier.clone())
    };
    let updated = repair_repo::apply_repair_patch(
        &mut tx,
        repair_repo::RepairPatchRow {
            id: rid.as_str(),
            customer_name: &customer_name,
            customer_phone: &customer_phone,
            brand_id: brand_id.as_deref(),
            model_name: model_name.as_deref(),
            device_name: &device_name,
            issue: &issue,
            accessories: &accessories,
            device_condition: &device_condition,
            due_label: &due_label,
            due_at,
            technician_name: technician_name.as_deref(),
            note: &note,
            estimated_price_minor,
            final_price_minor,
            parts_cost_minor,
            deposit_minor,
            deposit_pay_method: deposit_pay_method.as_deref(),
            deposit_wallet_id: deposit_wallet_id.as_deref(),
            approved_price_minor,
            approved_at,
            approved_by: approved_by_customer.as_deref(),
            approval_method: approval_method.as_deref(),
            waiting_reason: waiting_reason.as_deref(),
            part_name: &legacy_part_name,
            part_supplier: &legacy_part_supplier,
            imei: imei.as_deref(),
            device_lock: &device_lock,
            warranty_days,
            service_kind: &service_kind,
        },
    )
    .await
    .map_err(|_| storage_err())?;

    if let Some(desired) = &desired_lines {
        let kept: Vec<&str> = desired.iter().filter_map(|d| d.id.as_deref()).collect();
        for line in existing_lines.iter().filter(|l| l.state == "expected") {
            if !kept.contains(&line.id.as_str()) {
                repair_repo::set_part_line_state(
                    &mut tx,
                    &line.id,
                    "removed",
                    &actor.as_str(),
                    now.as_millis(),
                )
                .await
                .map_err(|_| storage_err())?;
            }
        }
        for d in desired {
            match &d.id {
                Some(id) => {
                    repair_repo::update_part_line(
                        &mut tx,
                        id,
                        &d.part_name,
                        d.price_minor,
                        d.supplier_id.as_deref(),
                        &d.supplier_name,
                    )
                    .await
                    .map_err(|_| storage_err())?;
                }
                None => {
                    repair_repo::insert_part_line(
                        &mut tx,
                        repair_repo::NewPartLine {
                            id: &uuid::Uuid::now_v7().to_string(),
                            repair_id: rid.as_str(),
                            state: "expected",
                            part_name: &d.part_name,
                            price_minor: d.price_minor,
                            supplier_id: d.supplier_id.as_deref(),
                            supplier_name: &d.supplier_name,
                            product_id: None,
                            created_by: &actor.as_str(),
                            created_at: now.as_millis(),
                        },
                    )
                    .await
                    .map_err(|_| storage_err())?;
                }
            }
        }
    }

    // Deposit correction legs: the original posting is immutable, so the
    // delta (or the move between sources) is its own append-only record.
    if deposit_minor != existing.deposit_minor
        || deposit_method != old_deposit_method
        || deposit_wallet_id != old_deposit_wallet
    {
        if deposit_method == old_deposit_method && deposit_wallet_id == old_deposit_wallet {
            let delta = deposit_minor - existing.deposit_minor;
            if delta != 0 {
                repair_repo::insert_money_adjustment(
                    &mut tx,
                    &uuid::Uuid::now_v7().to_string(),
                    rid.as_str(),
                    delta,
                    &deposit_method,
                    deposit_wallet_id.as_deref(),
                    &actor.as_str(),
                    now.as_millis(),
                )
                .await
                .map_err(|_| storage_err())?;
            }
        } else {
            if existing.deposit_minor > 0 {
                repair_repo::insert_money_adjustment(
                    &mut tx,
                    &uuid::Uuid::now_v7().to_string(),
                    rid.as_str(),
                    -existing.deposit_minor,
                    &old_deposit_method,
                    old_deposit_wallet.as_deref(),
                    &actor.as_str(),
                    now.as_millis(),
                )
                .await
                .map_err(|_| storage_err())?;
            }
            if deposit_minor > 0 {
                repair_repo::insert_money_adjustment(
                    &mut tx,
                    &uuid::Uuid::now_v7().to_string(),
                    rid.as_str(),
                    deposit_minor,
                    &deposit_method,
                    deposit_wallet_id.as_deref(),
                    &actor.as_str(),
                    now.as_millis(),
                )
                .await
                .map_err(|_| storage_err())?;
            }
        }
    }

    if existing.parts_cost_minor != parts_cost_minor {
        repair_repo::append_cost_history(
            &mut tx,
            rid.as_str(),
            &actor.as_str(),
            now.as_millis(),
            "estimate",
            Some(existing.parts_cost_minor),
            Some(parts_cost_minor),
            "repair_edited",
        )
        .await
        .map_err(|_| storage_err())?;
    }

    let mut changes = serde_json::Map::new();
    let mut record = |field: &str, old: serde_json::Value, new: serde_json::Value| {
        if old != new {
            changes.insert(field.to_owned(), serde_json::json!({ "old": old, "new": new }));
        }
    };
    record("customer_name", existing.customer_name.clone().into(), customer_name.clone().into());
    record("customer_phone", existing.customer_phone.clone().into(), customer_phone.clone().into());
    record("device_name", existing.device_name.clone().into(), device_name.clone().into());
    record("brand_id", existing.brand_id.clone().into(), brand_id.clone().into());
    record("model_name", existing.model_name.clone().into(), model_name.clone().into());
    record("issue", existing.issue.clone().into(), issue.clone().into());
    record("accessories", existing.accessories.clone().into(), accessories.clone().into());
    record("device_condition", existing.device_condition.clone().into(), device_condition.clone().into());
    record("due_label", existing.due_label.clone().into(), due_label.clone().into());
    record("due_at", existing.due_at.into(), due_at.into());
    record("technician_name", existing.technician_name.clone().into(), technician_name.clone().into());
    record("note", existing.note.clone().into(), note.clone().into());
    record("waiting_reason", existing.waiting_reason.clone().into(), waiting_reason.clone().into());
    record("estimated_price_minor", existing.estimated_price_minor.into(), estimated_price_minor.into());
    record("final_price_minor", existing.final_price_minor.into(), final_price_minor.into());
    record("parts_cost_minor", existing.parts_cost_minor.into(), parts_cost_minor.into());
    record("deposit_minor", existing.deposit_minor.into(), deposit_minor.into());
    record("deposit_pay_method", existing.deposit_pay_method.clone().into(), deposit_pay_method.clone().into());
    record("imei", existing.imei.clone().into(), imei.clone().into());
    record("warranty_days", existing.warranty_days.into(), warranty_days.into());
    record("service_kind", existing.service_kind.clone().into(), service_kind.clone().into());
    record("part_name", existing.part_name.clone().into(), legacy_part_name.clone().into());
    record("part_supplier", existing.part_supplier.clone().into(), legacy_part_supplier.clone().into());
    if lock_changed {
        // Only that it changed — never the old or new value.
        changes.insert("device_lock_changed".to_owned(), serde_json::json!(true));
    }
    if lines_changed {
        changes.insert(
            "part_lines".to_owned(),
            serde_json::json!({
                "old": existing_lines.iter().filter(|l| l.state == "expected").map(|l| serde_json::json!({
                    "id": l.id, "part_name": l.part_name, "price_minor": l.price_minor,
                    "supplier_id": l.supplier_id, "supplier_name": l.supplier_name,
                })).collect::<Vec<_>>(),
                "new": desired_lines.as_ref().map(|desired| desired.iter().map(|d| serde_json::json!({
                    "id": d.id, "part_name": d.part_name, "price_minor": d.price_minor,
                    "supplier_id": d.supplier_id, "supplier_name": d.supplier_name,
                })).collect::<Vec<_>>()),
            }),
        );
    }
    audit::append(
        &mut tx,
        actor,
        audit::event::REPAIR_EDITED,
        now,
        Some(
            serde_json::json!({
                "repair_id": rid.as_str(),
                "ticket_no": existing.ticket_no,
                "changes": changes,
                "sensitive": sensitive_changed,
                "device_lock_changed": lock_changed,
                "approved_by": approved_by.as_ref().map(|u| u.as_str()),
                "customer_approval": input.customer_approval.as_ref().map(|a| serde_json::json!({
                    "approved_price_minor": a.approved_price_minor,
                    "approval_method": a.approval_method,
                })),
            })
            .to_string(),
        ),
    )
    .await
    .map_err(|_| storage_err())?;

    let ticket = with_part_lines(&mut tx, updated.into_ticket(include_cost), include_cost).await?;
    tx.commit().await.map_err(|_| storage_err())?;
    Ok(ticket)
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
    cancel_repair_with_refund_destination(
        pool,
        tokens,
        CancelRepairInput {
            id: id.to_owned(),
            note: note.map(str::to_owned),
            cash_payout_confirmed,
            refund_pay_method: None,
            refund_wallet_id: None,
        },
    )
    .await
}

/// Cancel with the refund's actual destination stated (`0063`): the
/// destination is recorded atomically with the cancellation and the
/// wallet, drawer and period figures follow it — a Vodafone deposit
/// refunded in cash stays in the wallet and leaves the drawer, a refund
/// back to a wallet leaves that wallet. Without a stated destination the
/// legacy behaviour stands (proven wholly-cash payout, else an explicit
/// unresolved gap); the destination is never invented.
pub async fn cancel_repair_with_refund_destination(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    input: CancelRepairInput,
) -> Result<RepairTicket, RepairServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let rid = RepairId::new(&input.id).ok_or(RepairError::NotFound)?;
    let clean_note = match input.note.as_deref() {
        Some(raw) => Some(validate_default_text(Some(raw), "", MAX_REPAIR_NOTE_CHARS)?),
        None => None,
    };
    let cash_payout_confirmed = input.cash_payout_confirmed;
    // A stated destination must name its method; a wallet alone does not
    // say how the money moved.
    let refund_destination = match input.refund_pay_method.as_deref() {
        Some(raw) => Some(RepairPayMethod::parse(raw)?),
        None if input
            .refund_wallet_id
            .as_deref()
            .is_some_and(|wallet| !wallet.trim().is_empty()) =>
        {
            return Err(RepairError::PayMethodInvalid.into());
        }
        None => None,
    };

    // Giving money back is sensitive work (`ADR-017` §3): the owner's PIN is what
    // keeps a seller alone at an unattended till from refunding a repair. The
    // approval is spent inside the transaction, so a refused undo leaves it for
    // the retry instead of burning it.
    let now = Timestamp::now();
    let approval = session.require_sensitivity_for(
        &ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(rid.as_str()),
        now,
    )?;
    let actor = session.user_id();

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
        .await?
        .ok_or(DomainError::OwnerApprovalRequired)?;
    let include_cost = can_view_cost(&mut tx, &session).await?;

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
    // With an explicit delivery refund already recorded (`0062`) the shop
    // kept exactly the final price, so that is what a cancellation returns;
    // without one the legacy reading (deposit overpayment kept) stands.
    let was_delivered = existing.status.as_str() == "delivered";
    let refunded_minor = if was_delivered && existing.refund_minor.is_some() {
        existing.final_price_minor.max(0)
    } else {
        refund_amount_minor(
            was_delivered,
            existing.deposit_minor,
            existing.final_price_minor,
        )
    };

    // Resolve a stated destination before anything is written: a wallet
    // that cannot take the method refuses the cancellation rather than
    // recording money in the wrong place.
    let refund_wallet_id = match refund_destination {
        Some(method) if refunded_minor > 0 => wallet_service::resolve_payment_wallet_id(
            &mut tx,
            method.as_str(),
            input.refund_wallet_id.as_deref(),
        )
        .await
        .map_err(|err| match err {
            wallet_service::PaymentWalletFailure::Storage(_) => storage_err(),
            wallet_service::PaymentWalletFailure::NotEligible(_) => {
                RepairError::PayWalletInvalid.into()
            }
        })?,
        _ => None,
    };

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

    // A stated destination is recorded as the refund's provenance and is
    // never an unresolved gap: cash posts out of the drawer, a wallet
    // destination is subtracted from that wallet by the derived balance.
    // Only when the destination is unknown does the legacy rule apply —
    // known, wholly cash collections with an affirmative cash statement
    // may be reflected as a cash refund, and mixed or legacy sources
    // remain explicit gaps in the partial projection.
    let destination_recorded = refund_destination.is_some() && refunded_minor > 0;
    let mut captured_cash = false;
    if destination_recorded {
        let method = refund_destination.expect("destination checked above");
        repair_repo::record_cancellation_refund(
            &mut tx,
            rid.as_str(),
            refunded_minor,
            method.as_str(),
            refund_wallet_id.as_deref(),
            &actor.as_str(),
            now.as_millis(),
        )
        .await
        .map_err(|_| storage_err())?;
        if method == RepairPayMethod::Cash {
            captured_cash = repair_repo::capture_cash_cancellation_refund(
                &mut tx,
                rid.as_str(),
                refunded_minor,
                &actor.as_str(),
                now.as_millis(),
            )
            .await
            .map_err(|_| storage_err())?;
        }
    } else {
        captured_cash = if cash_payout_confirmed {
            repair_repo::capture_proven_cash_refund(&mut tx, rid.as_str(), refunded_minor, &actor.as_str(), now.as_millis())
                .await.map_err(|_| DomainError::StorageUnavailable)?
        } else { false };
        if refunded_minor > 0 && !captured_cash {
            repair_repo::record_uncertain_repair_refund(&mut tx, rid.as_str(), refunded_minor, &actor.as_str(), now.as_millis())
                .await.map_err(|_| DomainError::StorageUnavailable)?;
        }
    }
    let payout_unresolved = refunded_minor > 0 && !destination_recorded && !captured_cash;

    let detail = serde_json::json!({
        "repair_id": rid.as_str(),
        "ticket_no": cancelled.ticket_no,
        "service_kind": cancelled.service_kind,
        "was_status": existing.status.as_str(),
        "refunded_minor": refunded_minor,
        "cash_payout_confirmed": cash_payout_confirmed,
        "cash_payout_attributed": captured_cash,
        "payout_source_unresolved": payout_unresolved,
        "cancellation_refund_minor": destination_recorded.then_some(refunded_minor),
        "cancellation_refund_pay_method":
            refund_destination.filter(|_| destination_recorded).map(|m| m.as_str()),
        "cancellation_refund_wallet_id": refund_wallet_id,
        "lock_cleared": !existing.device_lock.is_empty(),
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

    // Re-read so the returned ticket carries the recorded destination.
    let raw = repair_repo::find_raw_by_id(&mut tx, rid.as_str())
        .await
        .map_err(|_| storage_err())?
        .ok_or(RepairError::NotFound)?;
    let ticket = with_part_lines(&mut tx, raw.into_ticket(include_cost), include_cost).await?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(ticket)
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
