//! Tauri commands for Repairs & Software (`الصيانة والسوفت وير`, Plan item 2.1, `ADR-031`).
//!
//! Transport boundary only: no SQL and no session construction appears here.

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::domain::repair::{
    RepairBrandOption, RepairFaultPreset, RepairKindFinancialBucket, RepairPartLine,
    RepairTechnicianSummary, RepairTicket, RepairsOverview, UndatedRepairCancellation,
};
use crate::services::identity::IdentityContext;
use crate::services::repair::{
    self as use_cases, CancelRepairInput, CreateRepairInput, CustomerApprovalInput,
    DeliverRepairInput,
    ExpectedPartInput, PartLineConfirmation, PartLinePatch, RepairPartDisposition,
    RepairServiceError, UpdateRepairInput, UpdateRepairStatusInput,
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
    pub has_device_lock: bool,
    pub brand_id: Option<String>,
    pub model_name: Option<String>,
    pub device_condition: String,
    pub due_at: Option<i64>,
    pub ready_at: Option<i64>,
    pub waiting_reason: Option<String>,
    pub approved_price_minor: Option<i64>,
    pub approved_at: Option<i64>,
    pub approved_by: Option<String>,
    pub approval_method: Option<String>,
    pub original_estimated_price_minor: Option<i64>,
    pub deposit_pay_method: Option<String>,
    pub deposit_wallet_id: Option<String>,
    pub refund_minor: Option<i64>,
    pub refund_pay_method: Option<String>,
    pub refund_wallet_id: Option<String>,
    pub refunded_at: Option<i64>,
    pub cancellation_refund_minor: Option<i64>,
    pub cancellation_refund_pay_method: Option<String>,
    pub cancellation_refund_wallet_id: Option<String>,
    pub cancellation_refunded_at: Option<i64>,
    pub cancellation_refunded_by: Option<String>,
    pub part_lines: Vec<RepairPartLineDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairPartLineDto {
    pub id: String,
    pub repair_id: String,
    pub state: String,
    pub part_name: String,
    pub price_minor: Option<i64>,
    pub supplier_id: Option<String>,
    pub supplier_name: String,
    pub product_id: Option<String>,
    pub created_by: String,
    pub created_at: i64,
    pub confirmed_by: Option<String>,
    pub confirmed_at: Option<i64>,
    pub removed_by: Option<String>,
    pub removed_at: Option<i64>,
}

impl From<RepairPartLine> for RepairPartLineDto {
    fn from(l: RepairPartLine) -> Self {
        Self {
            id: l.id,
            repair_id: l.repair_id,
            state: l.state,
            part_name: l.part_name,
            price_minor: l.price_minor,
            supplier_id: l.supplier_id,
            supplier_name: l.supplier_name,
            product_id: l.product_id,
            created_by: l.created_by,
            created_at: l.created_at,
            confirmed_by: l.confirmed_by,
            confirmed_at: l.confirmed_at,
            removed_by: l.removed_by,
            removed_at: l.removed_at,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairFaultPresetDto {
    pub id: String,
    pub label: String,
    pub service_kind: String,
    pub sort_order: i64,
    pub hidden: bool,
}

impl From<RepairFaultPreset> for RepairFaultPresetDto {
    fn from(p: RepairFaultPreset) -> Self {
        Self {
            id: p.id,
            label: p.label,
            service_kind: p.service_kind,
            sort_order: p.sort_order,
            hidden: p.hidden,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairBrandOptionDto {
    pub id: String,
    pub name: String,
    pub hidden: bool,
    pub sort_order: i64,
}

impl From<RepairBrandOption> for RepairBrandOptionDto {
    fn from(b: RepairBrandOption) -> Self {
        Self {
            id: b.id,
            name: b.name,
            hidden: b.hidden,
            sort_order: b.sort_order,
        }
    }
}

/// Expected part at intake (`0062`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectedPartDto {
    pub part_name: String,
    pub price_minor: i64,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartLineConfirmationDto {
    pub line_id: String,
    pub state: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartLinePatchDto {
    pub id: Option<String>,
    pub part_name: String,
    pub price_minor: i64,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerApprovalDto {
    pub approved_price_minor: i64,
    pub approval_method: String,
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
    pub refund_minor: Option<i64>,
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
    pub disposition: String,
    pub disposition_id: String,
    pub repair_id: String,
    pub ticket_no: String,
    pub product_id: String,
    pub product_name: String,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub refund_minor: Option<i64>,
    pub evidence: String,
    pub recorded_by_name: String,
    pub recorded_at: i64,
}

impl From<crate::data::repositories::repair::RepairDamagedStockEntry> for RepairDamagedStockEntryDto {
    fn from(entry: crate::data::repositories::repair::RepairDamagedStockEntry) -> Self {
        Self {
            disposition: entry.disposition,
            refund_minor: entry.refund_minor,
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
            refund_minor: issue.refund_minor,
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
            has_device_lock: t.has_device_lock,
            brand_id: t.brand_id,
            model_name: t.model_name,
            device_condition: t.device_condition,
            due_at: t.due_at,
            ready_at: t.ready_at,
            waiting_reason: t.waiting_reason,
            approved_price_minor: t.approved_price_minor,
            approved_at: t.approved_at,
            approved_by: t.approved_by,
            approval_method: t.approval_method,
            original_estimated_price_minor: t.original_estimated_price_minor,
            deposit_pay_method: t.deposit_pay_method,
            deposit_wallet_id: t.deposit_wallet_id,
            refund_minor: t.refund_minor,
            refund_pay_method: t.refund_pay_method,
            refund_wallet_id: t.refund_wallet_id,
            refunded_at: t.refunded_at,
            cancellation_refund_minor: t.cancellation_refund_minor,
            cancellation_refund_pay_method: t.cancellation_refund_pay_method,
            cancellation_refund_wallet_id: t.cancellation_refund_wallet_id,
            cancellation_refunded_at: t.cancellation_refunded_at,
            cancellation_refunded_by: t.cancellation_refunded_by,
            part_lines: t.part_lines.into_iter().map(RepairPartLineDto::from).collect(),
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
    pub fault_presets: Vec<RepairFaultPresetDto>,
    pub model_suggestions: Vec<String>,
    pub technician_suggestions: Vec<String>,
    pub brands: Vec<RepairBrandOptionDto>,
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
            fault_presets: o
                .fault_presets
                .into_iter()
                .map(RepairFaultPresetDto::from)
                .collect(),
            model_suggestions: o.model_suggestions,
            technician_suggestions: o.technician_suggestions,
            brands: o.brands.into_iter().map(RepairBrandOptionDto::from).collect(),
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
    refund_minor: Option<i64>,
) -> Result<Vec<RepairPartIssueDto>, RepairCommandError> {
    let disposition = match disposition.as_str() {
        "sellable_return" => RepairPartDisposition::SellableReturn,
        "damaged" => RepairPartDisposition::Damaged,
        "consumed" => RepairPartDisposition::Consumed,
        "merchant_return" => RepairPartDisposition::MerchantReturn,
        _ => return Err(RepairCommandError { code: "REPAIR_AMOUNT_INVALID" }),
    };
    Ok(use_cases::record_repair_part_disposition(
        &ctx.pool, ctx.tokens.as_ref(), &issue_id, disposition, &evidence, refund_minor,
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
    brand_id: Option<String>,
    model_name: Option<String>,
    device_condition: Option<String>,
    due_at: Option<i64>,
    expected_part: Option<ExpectedPartDto>,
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
            brand_id,
            model_name,
            device_condition,
            due_at,
            expected_part: expected_part.map(|part| ExpectedPartInput {
                part_name: part.part_name,
                price_minor: part.price_minor,
                supplier_id: part.supplier_id,
                supplier_name: part.supplier_name,
            }),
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
    waiting_reason: Option<String>,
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
            waiting_reason,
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
    refund_pay_method: Option<String>,
    refund_wallet_id: Option<String>,
    confirm_part_lines: Option<Vec<PartLineConfirmationDto>>,
    customer_approval: Option<CustomerApprovalDto>,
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
            refund_pay_method,
            refund_wallet_id,
            confirm_part_lines: confirm_part_lines.map(|lines| {
                lines
                    .into_iter()
                    .map(|line| PartLineConfirmation {
                        line_id: line.line_id,
                        state: line.state,
                    })
                    .collect()
            }),
            customer_approval: customer_approval.map(|approval| CustomerApprovalInput {
                approved_price_minor: approval.approved_price_minor,
                approval_method: approval.approval_method,
            }),
        },
    )
    .await?;
    Ok(RepairTicketDto::from(ticket))
}

/// Cancel with owner approval; a physical cash payout is never inferred.
/// `refund_pay_method` / `refund_wallet_id` state where the cancellation
/// refund actually went and are recorded as its provenance (`0063`);
/// omitted, the destination stays unknown exactly as before.
#[tauri::command]
pub async fn cancel_repair(
    ctx: Ctx<'_>,
    id: String,
    note: Option<String>,
    cash_payout_confirmed: Option<bool>,
    refund_pay_method: Option<String>,
    refund_wallet_id: Option<String>,
) -> Result<RepairTicketDto, RepairCommandError> {
    let ticket = use_cases::cancel_repair_with_refund_destination(
        &ctx.pool,
        ctx.tokens.as_ref(),
        CancelRepairInput {
            id,
            note,
            cash_payout_confirmed: cash_payout_confirmed.unwrap_or(false),
            refund_pay_method,
            refund_wallet_id,
        },
    )
    .await?;
    Ok(RepairTicketDto::from(ticket))
}

/// Server-classified edit (`0062`): simple fields free, money/part fields
/// require the owner's PIN approval (consumed in the service transaction).
/// `clear_*` flags clear a nullable field; absent fields stay as they were.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_repair(
    ctx: Ctx<'_>,
    id: String,
    customer_name: Option<String>,
    customer_phone: Option<String>,
    device_name: Option<String>,
    brand_id: Option<String>,
    clear_brand: Option<bool>,
    model_name: Option<String>,
    clear_model: Option<bool>,
    issue: Option<String>,
    accessories: Option<String>,
    device_condition: Option<String>,
    due_label: Option<String>,
    due_at: Option<i64>,
    clear_due_at: Option<bool>,
    technician_name: Option<String>,
    clear_technician: Option<bool>,
    note: Option<String>,
    waiting_reason: Option<String>,
    clear_waiting_reason: Option<bool>,
    estimated_price_minor: Option<i64>,
    final_price_minor: Option<i64>,
    parts_cost_minor: Option<i64>,
    deposit_minor: Option<i64>,
    deposit_pay_method: Option<String>,
    deposit_wallet_id: Option<String>,
    clear_deposit_wallet: Option<bool>,
    part_lines: Option<Vec<PartLinePatchDto>>,
    customer_approval: Option<CustomerApprovalDto>,
    imei: Option<String>,
    clear_imei: Option<bool>,
    device_lock: Option<String>,
    clear_device_lock: Option<bool>,
    warranty_days: Option<i64>,
    service_kind: Option<String>,
    part_name: Option<String>,
    part_supplier: Option<String>,
) -> Result<RepairTicketDto, RepairCommandError> {
    fn nullable<T>(value: Option<T>, clear: Option<bool>) -> Option<Option<T>> {
        if clear.unwrap_or(false) {
            Some(None)
        } else {
            value.map(Some)
        }
    }
    let ticket = use_cases::update_repair(
        &ctx.pool,
        ctx.tokens.as_ref(),
        UpdateRepairInput {
            id,
            customer_name,
            customer_phone,
            device_name,
            brand_id: nullable(brand_id, clear_brand),
            model_name: nullable(model_name, clear_model),
            issue,
            accessories,
            device_condition,
            due_label,
            due_at: nullable(due_at, clear_due_at),
            technician_name: nullable(technician_name, clear_technician),
            note,
            waiting_reason: nullable(waiting_reason, clear_waiting_reason),
            estimated_price_minor,
            final_price_minor,
            parts_cost_minor,
            deposit_minor,
            deposit_pay_method,
            deposit_wallet_id: nullable(deposit_wallet_id, clear_deposit_wallet),
            part_lines: part_lines.map(|lines| {
                lines
                    .into_iter()
                    .map(|line| PartLinePatch {
                        id: line.id,
                        part_name: line.part_name,
                        price_minor: line.price_minor,
                        supplier_id: line.supplier_id,
                        supplier_name: line.supplier_name,
                    })
                    .collect()
            }),
            customer_approval: customer_approval.map(|approval| CustomerApprovalInput {
                approved_price_minor: approval.approved_price_minor,
                approval_method: approval.approval_method,
            }),
            imei: nullable(imei, clear_imei),
            device_lock: nullable(device_lock, clear_device_lock),
            warranty_days,
            service_kind,
            part_name,
            part_supplier,
        },
    )
    .await?;
    Ok(RepairTicketDto::from(ticket))
}

/// Confirm expected part lines at completion (owner PIN required).
#[tauri::command]
pub async fn confirm_repair_part_lines(
    ctx: Ctx<'_>,
    repair_id: String,
    confirmations: Vec<PartLineConfirmationDto>,
) -> Result<RepairTicketDto, RepairCommandError> {
    let ticket = use_cases::confirm_repair_part_lines(
        &ctx.pool,
        ctx.tokens.as_ref(),
        &repair_id,
        confirmations
            .into_iter()
            .map(|line| PartLineConfirmation {
                line_id: line.line_id,
                state: line.state,
            })
            .collect(),
    )
    .await?;
    Ok(RepairTicketDto::from(ticket))
}

/// Reveal a lock code (manager-only, audited without the value).
#[tauri::command]
pub async fn reveal_repair_lock(
    ctx: Ctx<'_>,
    repair_id: String,
) -> Result<String, RepairCommandError> {
    Ok(use_cases::reveal_repair_lock(&ctx.pool, ctx.tokens.as_ref(), &repair_id).await?)
}

#[tauri::command]
pub async fn list_repair_fault_presets(
    ctx: Ctx<'_>,
    include_hidden: Option<bool>,
) -> Result<Vec<RepairFaultPresetDto>, RepairCommandError> {
    Ok(use_cases::list_repair_fault_presets(
        &ctx.pool,
        ctx.tokens.as_ref(),
        include_hidden.unwrap_or(false),
    )
    .await?
    .into_iter()
    .map(RepairFaultPresetDto::from)
    .collect())
}

#[tauri::command]
pub async fn add_repair_fault_preset(
    ctx: Ctx<'_>,
    label: String,
    service_kind: String,
) -> Result<RepairFaultPresetDto, RepairCommandError> {
    Ok(RepairFaultPresetDto::from(
        use_cases::add_repair_fault_preset(&ctx.pool, ctx.tokens.as_ref(), &label, &service_kind)
            .await?,
    ))
}

#[tauri::command]
pub async fn hide_repair_fault_preset(
    ctx: Ctx<'_>,
    preset_id: String,
) -> Result<(), RepairCommandError> {
    Ok(use_cases::hide_repair_fault_preset(&ctx.pool, ctx.tokens.as_ref(), &preset_id).await?)
}
