//! Tauri commands for Repairs & Software (`الصيانة والسوفت وير`, Plan item 2.1, `ADR-031`).
//!
//! Transport boundary only: no SQL and no session construction appears here.

use serde::Serialize;
use tauri::State;

use crate::domain::repair::{
    RepairKindFinancialBucket, RepairTechnicianSummary, RepairTicket, RepairsOverview,
    UndatedRepairCancellation,
};
use crate::services::identity::IdentityContext;
use crate::services::repair::{
    self as use_cases, CreateRepairInput, DeliverRepairInput, RepairPartDisposition, RepairServiceError,
    UpdateRepairStatusInput,
};

type Ctx<'a> = State<'a, IdentityContext>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairCommandError {
    pub code: &'static str,
}

impl From<RepairServiceError> for RepairCommandError {
    fn from(error: RepairServiceError) -> Self {
        Self { code: error.code() }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairTicketDto {
    pub id: String,
    pub ticket_no: String,
    pub service_kind: String,
    pub customer_name: String,
    pub customer_phone: String,
    pub device_name: String,
    pub imei: Option<String>,
    pub device_lock: String,
    pub issue: String,
    pub accessories: String,
    pub due_label: String,
    pub status: String,
    pub estimated_price_minor: i64,
    pub final_price_minor: i64,
    pub parts_cost_minor: Option<i64>,
    pub part_name: String,
    pub part_supplier: String,
    pub net_profit_minor: Option<i64>,
    pub deposit_minor: i64,
    pub collected_minor: i64,
    pub remaining_minor: i64,
    pub pay_method: String,
    pub technician_name: Option<String>,
    pub warranty_days: i64,
    pub note: String,
    pub created_by: String,
    pub created_by_name: String,
    pub created_at: i64,
    pub delivered_at: Option<i64>,
    pub cancelled_at: Option<i64>,
    pub cancelled_parts_status: Option<String>,
    pub cancelled_parts_cost_minor: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairPartIssueDto {
    pub id: String,
    pub repair_id: String,
    pub product_id: String,
    pub product_name: String,
    pub stock_movement_id: String,
    pub unit_cost_minor: i64,
    pub issued_at: i64,
    pub disposition: Option<String>,
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairPartProductDto {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairDamagedStockEntryDto {
    pub disposition_id: String,
    pub repair_id: String,
    pub ticket_no: String,
    pub product_id: String,
    pub product_name: String,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub evidence: String,
    pub recorded_by_name: String,
    pub recorded_at: i64,
}

impl From<crate::data::repositories::repair::RepairDamagedStockEntry> for RepairDamagedStockEntryDto {
    fn from(entry: crate::data::repositories::repair::RepairDamagedStockEntry) -> Self {
        Self {
            disposition_id: entry.disposition_id,
            repair_id: entry.repair_id,
            ticket_no: entry.ticket_no,
            product_id: entry.product_id,
            product_name: entry.product_name,
            quantity: entry.quantity,
            unit_cost_minor: entry.unit_cost_minor,
            evidence: entry.evidence,
            recorded_by_name: entry.recorded_by_name,
            recorded_at: entry.recorded_at,
        }
    }
}

impl From<crate::data::repositories::repair::RepairPartProduct> for RepairPartProductDto {
    fn from(product: crate::data::repositories::repair::RepairPartProduct) -> Self {
        Self { id: product.id, name: product.name }
    }
}

impl From<crate::data::repositories::repair::RepairPartIssue> for RepairPartIssueDto {
    fn from(issue: crate::data::repositories::repair::RepairPartIssue) -> Self {
        Self {
            id: issue.id,
            repair_id: issue.repair_id,
            product_id: issue.product_id,
            product_name: issue.product_name,
            stock_movement_id: issue.stock_movement_id,
            unit_cost_minor: issue.unit_cost_minor,
            issued_at: issue.issued_at,
            disposition: issue.disposition,
            evidence: issue.evidence,
        }
    }
}

impl From<RepairTicket> for RepairTicketDto {
    fn from(t: RepairTicket) -> Self {
        Self {
            id: t.id,
            ticket_no: t.ticket_no,
            service_kind: t.service_kind,
            customer_name: t.customer_name,
            customer_phone: t.customer_phone,
            device_name: t.device_name,
            imei: t.imei,
            device_lock: t.device_lock,
            issue: t.issue,
            accessories: t.accessories,
            due_label: t.due_label,
            status: t.status,
            estimated_price_minor: t.estimated_price_minor,
            final_price_minor: t.final_price_minor,
            parts_cost_minor: t.parts_cost_minor,
            part_name: t.part_name,
            part_supplier: t.part_supplier,
            net_profit_minor: t.net_profit_minor,
            deposit_minor: t.deposit_minor,
            collected_minor: t.collected_minor,
            remaining_minor: t.remaining_minor,
            pay_method: t.pay_method,
            technician_name: t.technician_name,
            warranty_days: t.warranty_days,
            note: t.note,
            created_by: t.created_by,
            created_by_name: t.created_by_name,
            created_at: t.created_at,
            delivered_at: t.delivered_at,
            cancelled_at: t.cancelled_at,
            cancelled_parts_status: t.cancelled_parts_status,
            cancelled_parts_cost_minor: t.cancelled_parts_cost_minor,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairKindFinancialBucketDto {
    pub service_kind: String,
    pub tickets_count: i64,
    pub open_count: i64,
    pub ready_count: i64,
    pub delivered_count: i64,
    pub cancelled_count: i64,
    pub verified_refund_minor: i64,
    pub unresolved_refund_count: i64,
    pub deposit_collected_minor: i64,
    pub delivery_collected_minor: i64,
    pub total_revenue_minor: i64,
    pub cash_collected_minor: i64,
    pub vf_collected_minor: i64,
    pub instapay_collected_minor: i64,
    pub card_collected_minor: i64,
    pub parts_cost_minor: Option<i64>,
    pub net_profit_minor: Option<i64>,
    pub recorded_parts_cost_minor: Option<i64>,
    pub recorded_profit_minor: Option<i64>,
    pub pending_parts_count: i64,
}

impl From<RepairKindFinancialBucket> for RepairKindFinancialBucketDto {
    fn from(b: RepairKindFinancialBucket) -> Self {
        Self {
            service_kind: b.service_kind,
            tickets_count: b.tickets_count,
            open_count: b.open_count,
            ready_count: b.ready_count,
            delivered_count: b.delivered_count,
            cancelled_count: b.cancelled_count,
            verified_refund_minor: b.verified_refund_minor,
            unresolved_refund_count: b.unresolved_refund_count,
            deposit_collected_minor: b.deposit_collected_minor,
            delivery_collected_minor: b.delivery_collected_minor,
            total_revenue_minor: b.total_revenue_minor,
            cash_collected_minor: b.cash_collected_minor,
            vf_collected_minor: b.vf_collected_minor,
            instapay_collected_minor: b.instapay_collected_minor,
            card_collected_minor: b.card_collected_minor,
            parts_cost_minor: b.parts_cost_minor,
            net_profit_minor: b.net_profit_minor,
            recorded_parts_cost_minor: b.recorded_parts_cost_minor,
            recorded_profit_minor: b.recorded_profit_minor,
            pending_parts_count: b.pending_parts_count,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairTechnicianSummaryDto {
    pub technician_name: String,
    pub hardware_count: i64,
    pub software_count: i64,
    pub delivered_count: i64,
    pub hardware_revenue_minor: i64,
    pub software_revenue_minor: i64,
    pub total_revenue_minor: i64,
    pub parts_cost_minor: Option<i64>,
    pub net_profit_minor: Option<i64>,
    pub recorded_profit_minor: Option<i64>,
    pub needs_review: bool,
}

impl From<RepairTechnicianSummary> for RepairTechnicianSummaryDto {
    fn from(s: RepairTechnicianSummary) -> Self {
        Self {
            technician_name: s.technician_name,
            hardware_count: s.hardware_count,
            software_count: s.software_count,
            delivered_count: s.delivered_count,
            hardware_revenue_minor: s.hardware_revenue_minor,
            software_revenue_minor: s.software_revenue_minor,
            total_revenue_minor: s.total_revenue_minor,
            parts_cost_minor: s.parts_cost_minor,
            net_profit_minor: s.net_profit_minor,
            recorded_profit_minor: s.recorded_profit_minor,
            needs_review: s.needs_review,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairsOverviewDto {
    pub tickets: Vec<RepairTicketDto>,
    pub hardware: RepairKindFinancialBucketDto,
    pub software: RepairKindFinancialBucketDto,
    pub combined: RepairKindFinancialBucketDto,
    pub technicians: Vec<RepairTechnicianSummaryDto>,
    pub undated_cancellations: Vec<UndatedRepairCancellation>,
}

impl From<RepairsOverview> for RepairsOverviewDto {
    fn from(o: RepairsOverview) -> Self {
        Self {
            tickets: o.tickets.into_iter().map(RepairTicketDto::from).collect(),
            hardware: RepairKindFinancialBucketDto::from(o.hardware),
            software: RepairKindFinancialBucketDto::from(o.software),
            combined: RepairKindFinancialBucketDto::from(o.combined),
            technicians: o
                .technicians
                .into_iter()
                .map(RepairTechnicianSummaryDto::from)
                .collect(),
            undated_cancellations: o.undated_cancellations,
        }
    }
}

#[tauri::command]
pub async fn record_manual_repair_cancellation_date(
    ctx: Ctx<'_>,
    id: String,
    selected_date_at: i64,
    selected_local_date: String,
) -> Result<(), RepairCommandError> {
    use_cases::record_manual_cancellation_date(
        &ctx.pool,
        ctx.tokens.as_ref(),
        &id,
        selected_date_at,
        &selected_local_date,
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn repairs_overview(
    ctx: Ctx<'_>,
    from_ts: Option<i64>,
    to_ts: Option<i64>,
) -> Result<RepairsOverviewDto, RepairCommandError> {
    let overview =
        use_cases::repairs_overview(&ctx.pool, ctx.tokens.as_ref(), from_ts, to_ts).await?;
    Ok(RepairsOverviewDto::from(overview))
}

#[tauri::command]
pub async fn repair_part_issues(
    ctx: Ctx<'_>,
    repair_id: String,
) -> Result<Vec<RepairPartIssueDto>, RepairCommandError> {
    Ok(use_cases::repair_part_issues(&ctx.pool, ctx.tokens.as_ref(), &repair_id)
        .await?.into_iter().map(RepairPartIssueDto::from).collect())
}

#[tauri::command]
pub async fn repair_part_products(
    ctx: Ctx<'_>,
) -> Result<Vec<RepairPartProductDto>, RepairCommandError> {
    Ok(use_cases::repair_part_products(&ctx.pool, ctx.tokens.as_ref())
        .await?.into_iter().map(RepairPartProductDto::from).collect())
}

#[tauri::command]
pub async fn repair_damaged_stock(
    ctx: Ctx<'_>,
) -> Result<Vec<RepairDamagedStockEntryDto>, RepairCommandError> {
    Ok(use_cases::repair_damaged_stock(&ctx.pool, ctx.tokens.as_ref())
        .await?.into_iter().map(RepairDamagedStockEntryDto::from).collect())
}

#[tauri::command]
pub async fn issue_repair_part(
    ctx: Ctx<'_>,
    repair_id: String,
    product_id: String,
    request_key: String,
) -> Result<RepairPartIssueDto, RepairCommandError> {
    Ok(RepairPartIssueDto::from(use_cases::issue_repair_part(
        &ctx.pool, ctx.tokens.as_ref(), &repair_id, &product_id, &request_key,
    ).await?))
}

#[tauri::command]
pub async fn record_repair_part_disposition(
    ctx: Ctx<'_>,
    issue_id: String,
    disposition: String,
    evidence: String,
) -> Result<Vec<RepairPartIssueDto>, RepairCommandError> {
    let disposition = match disposition.as_str() {
        "sellable_return" => RepairPartDisposition::SellableReturn,
        "damaged" => RepairPartDisposition::Damaged,
        "consumed" => RepairPartDisposition::Consumed,
        _ => return Err(RepairCommandError { code: "REPAIR_AMOUNT_INVALID" }),
    };
    Ok(use_cases::record_repair_part_disposition(
        &ctx.pool, ctx.tokens.as_ref(), &issue_id, disposition, &evidence,
    ).await?.into_iter().map(RepairPartIssueDto::from).collect())
}

#[tauri::command]
pub async fn acknowledge_legacy_repair_parts_used(
    ctx: Ctx<'_>,
    repair_id: String,
) -> Result<(), RepairCommandError> {
    Ok(use_cases::acknowledge_legacy_repair_parts_used(
        &ctx.pool, ctx.tokens.as_ref(), &repair_id,
    ).await?)
}

#[tauri::command]
pub async fn record_historical_cancelled_repair_parts_cost(
    ctx: Ctx<'_>,
    repair_id: String,
    cost_minor: i64,
    evidence_reference: String,
) -> Result<(), RepairCommandError> {
    Ok(use_cases::record_historical_cancelled_repair_parts_cost(
        &ctx.pool, ctx.tokens.as_ref(), &repair_id, cost_minor, &evidence_reference,
    ).await?)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn create_repair(
    ctx: Ctx<'_>,
    service_kind: String,
    customer_name: String,
    customer_phone: String,
    device_name: String,
    imei: Option<String>,
    device_lock: Option<String>,
    issue: String,
    accessories: Option<String>,
    due_label: Option<String>,
    estimated_price_minor: i64,
    parts_cost_minor: Option<i64>,
    part_name: Option<String>,
    part_supplier: Option<String>,
    deposit_minor: i64,
    pay_method: Option<String>,
    pay_wallet_id: Option<String>,
    technician_name: Option<String>,
    warranty_days: Option<i64>,
    note: Option<String>,
    deliver_now: Option<bool>,
) -> Result<RepairTicketDto, RepairCommandError> {
    let ticket = use_cases::create_repair(
        &ctx.pool,
        ctx.tokens.as_ref(),
        CreateRepairInput {
            service_kind,
            customer_name,
            customer_phone,
            device_name,
            imei,
            device_lock,
            issue,
            accessories,
            due_label,
            estimated_price_minor,
            parts_cost_minor,
            part_name,
            part_supplier,
            deposit_minor,
            pay_method,
            pay_wallet_id,
            technician_name,
            warranty_days,
            note,
            deliver_now: deliver_now.unwrap_or(false),
        },
    )
    .await?;
    Ok(RepairTicketDto::from(ticket))
}

#[tauri::command]
pub async fn update_repair_status(
    ctx: Ctx<'_>,
    id: String,
    status: String,
    technician_name: Option<String>,
    estimated_price_minor: Option<i64>,
    parts_cost_minor: Option<i64>,
    part_name: Option<String>,
    part_supplier: Option<String>,
    note: Option<String>,
) -> Result<RepairTicketDto, RepairCommandError> {
    let ticket = use_cases::update_repair_status(
        &ctx.pool,
        ctx.tokens.as_ref(),
        UpdateRepairStatusInput {
            id,
            status,
            technician_name,
            estimated_price_minor,
            parts_cost_minor,
            part_name,
            part_supplier,
            note,
        },
    )
    .await?;
    Ok(RepairTicketDto::from(ticket))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn deliver_repair(
    ctx: Ctx<'_>,
    id: String,
    final_price_minor: i64,
    parts_cost_minor: Option<i64>,
    pay_method: String,
    pay_wallet_id: Option<String>,
    technician_name: Option<String>,
    warranty_days: Option<i64>,
    note: Option<String>,
) -> Result<RepairTicketDto, RepairCommandError> {
    let ticket = use_cases::deliver_repair(
        &ctx.pool,
        ctx.tokens.as_ref(),
        DeliverRepairInput {
            id,
            final_price_minor,
            parts_cost_minor,
            pay_method,
            pay_wallet_id,
            technician_name,
            warranty_days,
            note,
        },
    )
    .await?;
    Ok(RepairTicketDto::from(ticket))
}

/// Cancel with owner approval; a physical cash payout is never inferred.
#[tauri::command]
pub async fn cancel_repair(
    ctx: Ctx<'_>,
    id: String,
    note: Option<String>,
    cash_payout_confirmed: Option<bool>,
) -> Result<RepairTicketDto, RepairCommandError> {
    let ticket = use_cases::cancel_repair_with_cash_confirmation(
        &ctx.pool,
        ctx.tokens.as_ref(),
        &id,
        note.as_deref(),
        cash_payout_confirmed.unwrap_or(false),
    ).await?;
    Ok(RepairTicketDto::from(ticket))
}
