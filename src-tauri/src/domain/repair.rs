//! Repairs & Software domain (`الصيانة والسوفت وير`, Plan item 2.1, `ADR-031`, `PLAN.md` §13).
//!
//! Tracks hardware maintenance tickets (`service_kind = "hardware"`) and software
//! operations (`service_kind = "software"`) across the 5-stage Kanban board
//! (`received`, `diagnosing`, `waiting`, `ready`, `delivered`, plus `cancelled`),
//! and computes separate financial buckets for hardware repairs vs software
//! operations (`ADR-016` #13-#14 & #35).

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_REPAIR_CUSTOMER_NAME_CHARS: usize = 120;
pub const MAX_REPAIR_CUSTOMER_PHONE_CHARS: usize = 64;
pub const MAX_REPAIR_DEVICE_NAME_CHARS: usize = 160;
pub const MAX_REPAIR_IMEI_CHARS: usize = 32;
pub const MAX_REPAIR_LOCK_CHARS: usize = 120;
pub const MAX_REPAIR_ISSUE_CHARS: usize = 300;
pub const MAX_REPAIR_ACCESSORIES_CHARS: usize = 240;
pub const MAX_REPAIR_DUE_CHARS: usize = 80;
pub const MAX_REPAIR_TECHNICIAN_CHARS: usize = 120;
pub const MAX_REPAIR_NOTE_CHARS: usize = 400;
/// The part the technician fitted, and who it was bought from (owner, 2026-11-09).
pub const MAX_REPAIR_PART_CHARS: usize = 120;
pub const MAX_REPAIR_MODEL_CHARS: usize = 160;
pub const MAX_REPAIR_CONDITION_CHARS: usize = 240;
pub const MAX_REPAIR_FAULT_PRESET_CHARS: usize = 120;
pub const MAX_REPAIR_PRICE_MINOR: i64 = 100_000_000; // 1,000,000 EGP

/// Stable identifier of a repair/software ticket (`UUID v7`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepairId(String);

impl RepairId {
    pub fn generate() -> Self {
        Self(Uuid::now_v7().to_string())
    }

    pub fn new(raw: impl Into<String>) -> Option<Self> {
        let s = raw.into();
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.len() > 64 {
            return None;
        }
        Some(Self(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Service track (`hardware` = صيانة هاردوير, `software` = سوفت وير).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepairServiceKind {
    Hardware,
    Software,
}

impl RepairServiceKind {
    pub fn parse(raw: &str) -> Result<Self, RepairError> {
        match raw.trim() {
            "hardware" => Ok(Self::Hardware),
            "software" => Ok(Self::Software),
            _ => Err(RepairError::StatusInvalid),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Hardware => "hardware",
            Self::Software => "software",
        }
    }
}

/// Lifecycle stage of a repair or software ticket (`docs/ui/mockup-v1/data.js`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepairStatus {
    Received,
    Diagnosing,
    Waiting,
    Ready,
    Delivered,
    Cancelled,
}

impl RepairStatus {
    pub fn parse(raw: &str) -> Result<Self, RepairError> {
        match raw.trim() {
            "received" => Ok(Self::Received),
            "diagnosing" => Ok(Self::Diagnosing),
            "waiting" => Ok(Self::Waiting),
            "ready" => Ok(Self::Ready),
            "delivered" => Ok(Self::Delivered),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(RepairError::StatusInvalid),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Received => "received",
            Self::Diagnosing => "diagnosing",
            Self::Waiting => "waiting",
            Self::Ready => "ready",
            Self::Delivered => "delivered",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Supported payment methods for repair/software collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepairPayMethod {
    Cash,
    Vf,
    Instapay,
    Card,
}

impl RepairPayMethod {
    pub fn parse(raw: &str) -> Result<Self, RepairError> {
        match raw.trim() {
            "cash" => Ok(Self::Cash),
            "vf" => Ok(Self::Vf),
            "instapay" => Ok(Self::Instapay),
            "card" => Ok(Self::Card),
            _ => Err(RepairError::PayMethodInvalid),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Cash => "cash",
            Self::Vf => "vf",
            Self::Instapay => "instapay",
            Self::Card => "card",
        }
    }
}

/// One hardware repair or software ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairTicket {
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
    /// The part's name and supplier, as the shopkeeper wrote them (`0036`).
    /// Empty means «مش مسجّل» rather than missing.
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
    // Repairs redesign (`0062`). `device_lock` above is always empty in every
    // payload; `has_device_lock` says a code exists and `reveal_repair_lock`
    // is the only way to read it (permission-gated, audited).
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
    /// Cancellation refund provenance (`0063`): where a cancelled ticket's
    /// refund actually went, when the operator stated it. `None` on
    /// historical cancellations — no destination is invented for them.
    pub cancellation_refund_minor: Option<i64>,
    pub cancellation_refund_pay_method: Option<String>,
    pub cancellation_refund_wallet_id: Option<String>,
    pub cancellation_refunded_at: Option<i64>,
    pub cancellation_refunded_by: Option<String>,
    /// Expected/used/removed part lines (`0062`); empty on legacy tickets.
    /// `price_minor` inside is `None` when the caller may not view cost.
    pub part_lines: Vec<RepairPartLine>,
}

/// One expected/used/removed part line (`0062`). An `expected` line is paper
/// only — it counts as parts cost only once confirmed `used` at completion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairPartLine {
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

/// A reusable fault chip (`0062`); hiding replaces deleting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairFaultPreset {
    pub id: String,
    pub label: String,
    pub service_kind: String,
    pub sort_order: i64,
    pub hidden: bool,
}

/// A brand choice for the intake picker (reuses `brands`, `0017`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairBrandOption {
    pub id: String,
    pub name: String,
    pub hidden: bool,
    pub sort_order: i64,
}

/// Separate financial accounting bucket (`hardware`, `software`, or `all`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairKindFinancialBucket {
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

impl RepairKindFinancialBucket {
    pub fn empty(service_kind: &str, include_cost: bool) -> Self {
        Self {
            service_kind: service_kind.to_owned(),
            tickets_count: 0,
            open_count: 0,
            ready_count: 0,
            delivered_count: 0,
            cancelled_count: 0,
            verified_refund_minor: 0,
            unresolved_refund_count: 0,
            deposit_collected_minor: 0,
            delivery_collected_minor: 0,
            total_revenue_minor: 0,
            cash_collected_minor: 0,
            vf_collected_minor: 0,
            instapay_collected_minor: 0,
            card_collected_minor: 0,
            parts_cost_minor: include_cost.then_some(0),
            net_profit_minor: include_cost.then_some(0),
            recorded_parts_cost_minor: include_cost.then_some(0),
            recorded_profit_minor: include_cost.then_some(0),
            pending_parts_count: 0,
        }
    }
}

/// Per-technician summary so the owner can see each technician's hardware or software tally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairTechnicianSummary {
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

/// A cancelled repair whose cancellation date has not been documented.
/// `suggested_at` is only a review hint and is never written without explicit confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndatedRepairCancellation {
    pub id: String,
    pub ticket_no: String,
    pub created_at: i64,
    pub suggested_at: i64,
}

/// Complete overview returned to the Repairs & Software screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairsOverview {
    pub tickets: Vec<RepairTicket>,
    pub hardware: RepairKindFinancialBucket,
    pub software: RepairKindFinancialBucket,
    pub combined: RepairKindFinancialBucket,
    pub technicians: Vec<RepairTechnicianSummary>,
    pub undated_cancellations: Vec<UndatedRepairCancellation>,
    pub fault_presets: Vec<RepairFaultPreset>,
    pub model_suggestions: Vec<String>,
    pub technician_suggestions: Vec<String>,
    pub brands: Vec<RepairBrandOption>,
}

pub fn validate_customer(
    customer_name: &str,
    customer_phone: &str,
) -> Result<(String, String), RepairError> {
    let name = customer_name.trim();
    let phone = customer_phone.trim();
    // Empty is a fact, not a missing step: a walk-in ticket is written with the
    // device and the fault, and the name is offered rather than demanded
    // (`docs/decisions/ADR-045-optional-repair-customer.md`, migration `0033`). The caps stay.
    if name.chars().count() > MAX_REPAIR_CUSTOMER_NAME_CHARS {
        return Err(RepairError::CustomerRequired);
    }
    if phone.chars().count() > MAX_REPAIR_CUSTOMER_PHONE_CHARS {
        return Err(RepairError::CustomerRequired);
    }
    Ok((name.to_owned(), phone.to_owned()))
}

pub fn validate_device_name(raw: &str) -> Result<String, RepairError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > MAX_REPAIR_DEVICE_NAME_CHARS {
        return Err(RepairError::DeviceRequired);
    }
    Ok(trimmed.to_owned())
}

pub fn validate_issue(raw: &str) -> Result<String, RepairError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > MAX_REPAIR_ISSUE_CHARS {
        return Err(RepairError::IssueRequired);
    }
    Ok(trimmed.to_owned())
}

pub fn validate_optional_text(
    raw: Option<&str>,
    max_chars: usize,
) -> Result<Option<String>, RepairError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => {
            if text.chars().count() > max_chars {
                return Err(RepairError::AmountInvalid);
            }
            Ok(Some(text.to_owned()))
        }
        None => Ok(None),
    }
}

pub fn validate_default_text(
    raw: Option<&str>,
    default_val: &str,
    max_chars: usize,
) -> Result<String, RepairError> {
    let text = raw.unwrap_or(default_val).trim();
    if text.chars().count() > max_chars {
        return Err(RepairError::AmountInvalid);
    }
    Ok(text.to_owned())
}

pub fn validate_money_minor(amount_minor: i64) -> Result<i64, RepairError> {
    if !(0..=MAX_REPAIR_PRICE_MINOR).contains(&amount_minor) {
        return Err(RepairError::AmountInvalid);
    }
    Ok(amount_minor)
}

pub fn validate_warranty_days(days: i64) -> Result<i64, RepairError> {
    if !(0..=3650).contains(&days) {
        return Err(RepairError::AmountInvalid);
    }
    Ok(days)
}

/// Domain errors for Repairs & Software (`ADR-031`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairError {
    CustomerRequired,
    DeviceRequired,
    IssueRequired,
    AmountInvalid,
    StatusInvalid,
    PayMethodInvalid,
    /// The named wallet does not receive that method (`ADR-041`).
    PayWalletInvalid,
    NotFound,
    AlreadyDelivered,
    /// The ticket was already undone; a second undo would refund twice (`ADR-046`).
    AlreadyCancelled,
    /// A price above the originally quoted estimate needs the customer's
    /// recorded approval (amount/time/by/method) in the same command.
    CustomerApprovalRequired,
    /// Money/part edits on a delivered or cancelled ticket are refused;
    /// the undo/cancel paths are the way back.
    TicketClosedForMoneyEdit,
}

impl RepairError {
    pub fn code(&self) -> &'static str {
        match self {
            RepairError::CustomerRequired => "REPAIR_CUSTOMER_REQUIRED",
            RepairError::DeviceRequired => "REPAIR_DEVICE_REQUIRED",
            RepairError::IssueRequired => "REPAIR_ISSUE_REQUIRED",
            RepairError::AmountInvalid => "REPAIR_AMOUNT_INVALID",
            RepairError::StatusInvalid => "REPAIR_STATUS_INVALID",
            RepairError::PayMethodInvalid => "REPAIR_PAY_METHOD_INVALID",
            RepairError::PayWalletInvalid => "REPAIR_PAY_WALLET_INVALID",
            RepairError::NotFound => "REPAIR_NOT_FOUND",
            RepairError::AlreadyDelivered => "REPAIR_ALREADY_DELIVERED",
            RepairError::AlreadyCancelled => "REPAIR_ALREADY_CANCELLED",
            RepairError::CustomerApprovalRequired => "REPAIR_CUSTOMER_APPROVAL_REQUIRED",
            RepairError::TicketClosedForMoneyEdit => "REPAIR_TICKET_CLOSED_FOR_MONEY_EDIT",
        }
    }
}

impl fmt::Display for RepairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for RepairError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_kind_parses_hardware_and_software() {
        assert_eq!(
            RepairServiceKind::parse("hardware"),
            Ok(RepairServiceKind::Hardware)
        );
        assert_eq!(
            RepairServiceKind::parse("software"),
            Ok(RepairServiceKind::Software)
        );
        assert_eq!(
            RepairServiceKind::parse("unknown"),
            Err(RepairError::StatusInvalid)
        );
    }

    #[test]
    fn status_parses_all_kanban_stages() {
        for (raw, expected) in [
            ("received", RepairStatus::Received),
            ("diagnosing", RepairStatus::Diagnosing),
            ("waiting", RepairStatus::Waiting),
            ("ready", RepairStatus::Ready),
            ("delivered", RepairStatus::Delivered),
            ("cancelled", RepairStatus::Cancelled),
        ] {
            assert_eq!(RepairStatus::parse(raw), Ok(expected));
            assert_eq!(expected.as_str(), raw);
        }
    }
}
