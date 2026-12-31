//! Sensitivity: the owner's PIN approval for sensitive operations (ADR-017 §3).
//!
//! `spec:210` requires the authorization decision to be proven at the
//! application/data layer, and inventory work is a *mix*: receiving a carton is
//! routine, opening a balance is not. So the approval is deliberately NOT
//! folded into `Permission::requires_reauthenticated` — that is a blanket
//! per-permission rule, and a blanket rule cannot express "routine for one
//! operation, sensitive for another".
//!
//! This module owns the fourth axis, and the [`Session`] type owns the first
//! three (`Session::authorize`). Services call both; neither is re-implemented
//! at a call site.
//!
//! # The rule
//!
//! A sensitive operation needs one fresh owner approval: an active manager
//! typed their PIN on this session less than [`OWNER_APPROVAL_TTL_MS`] ago, and
//! nothing has used that approval since. There is no password
//! re-authentication in it — speed at the counter is the point — and the
//! owner's own session needs the PIN too, so a signed-in session left
//! unattended is never a standing approval.
//!
//! The domain decides *freshness*. *One use* is enforced where the operation
//! commits (`session_repo::consume_owner_approval`, inside the operation's own
//! transaction), because only the database can see a second operation racing
//! for the same approval.

use crate::domain::identity::{DomainError, Session, Timestamp, UserId};

/// How much authority an operation needs, decided by the operation itself.
///
/// Passed by the service at the call site, not configured: opening a balance is
/// sensitive in every shop on every device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensitivity {
    /// Ordinary catalogue or sales work. No approval.
    Routine,
    /// Changes inventory value or money at risk. Needs a fresh owner approval.
    Sensitive,
}

/// How long an unused owner approval survives, in milliseconds.
///
/// **2 minutes** (ADR-017 §3): long enough to hand the screen back to the
/// seller and press the button, short enough that an approval nobody used does
/// not wait around for the next operation.
pub const OWNER_APPROVAL_TTL_MS: i64 = 2 * 60 * 1000;

/// The operation an approval was granted for: kind, and where the screen and
/// the service both know them exactly, the target and the amount.
///
/// Binding is the point (security review §6): an approval the owner typed for
/// a small return must not spend on a different sensitive operation inside
/// its two minutes. The descriptor travels from the screen that asked
/// (`withOwnerApproval`) through `approve_with_owner_pin` onto the session
/// row; the service that spends it declares the descriptor it expects and
/// [`ApprovalOperation::matches`] decides. Kind always binds. Amount and
/// target bind whenever the spending service declares them — cash-out
/// operations always declare the amount, invoice operations the invoice —
/// so an approval granted without them cannot spend there either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalOperation {
    kind: String,
    target: Option<String>,
    amount_minor: Option<i64>,
}

impl ApprovalOperation {
    pub fn new(kind: &str) -> Self {
        Self { kind: kind.to_string(), target: None, amount_minor: None }
    }

    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    pub fn with_amount(mut self, amount_minor: i64) -> Self {
        self.amount_minor = Some(amount_minor);
        self
    }

    pub fn from_parts(kind: String, target: Option<String>, amount_minor: Option<i64>) -> Self {
        Self { kind, target, amount_minor }
    }

    pub fn kind(&self) -> &str { &self.kind }
    pub fn target(&self) -> Option<&str> { self.target.as_deref() }
    pub fn amount_minor(&self) -> Option<i64> { self.amount_minor }

    /// Whether this granted operation may spend on `expected`.
    ///
    /// Exact, fail-closed (external review P1): kind, target and amount must
    /// all be identical, including absence. An incomplete descriptor — one
    /// side naming a target/amount the other does not — never matches
    /// loosely, so an approval granted for one invoice/amount cannot spend
    /// on a service that forgot to declare its own, and vice versa.
    pub fn matches(&self, expected: &ApprovalOperation) -> bool {
        self.kind == expected.kind
            && self.target == expected.target
            && self.amount_minor == expected.amount_minor
    }
}

/// Closed vocabulary of operation kinds an approval can bind to. The frontend
/// mirrors these strings (`src/shell/approval.ts`); an unknown kind is refused
/// at the command boundary rather than stamped.
pub mod approval_kind {
    pub const SALE_DISCOUNT: &str = "sale_discount";
    /// Seller selling a quick part/service at zero cost: owner approval
    /// bound to the zero-cost lines' net total (Peter, 2026-12-31). When an
    /// over-limit discount rides the same invoice, the target carries
    /// `sale_discount:<discount_minor>` so one approval binds both amounts.
    pub const SELLER_ZERO_COST_SERVICE: &str = "seller_zero_cost_service";
    pub const SALE_CANCEL: &str = "sale_cancel";
    pub const SALE_RETURN: &str = "sale_return";
    /// Exchange: target is the original sale id. When the replacement
    /// carries a zero-cost quick service and/or an over-limit discount, the
    /// target appends `|seller_zero_cost_service:<minor>` and/or
    /// `|sale_discount:<minor>` and the amount is the zero-cost total (or
    /// the discount when there is no zero-cost line), so the one approval
    /// binds the original invoice and both amounts exactly.
    pub const SALE_EXCHANGE: &str = "sale_exchange";
    pub const STOCK_OPENING_RECEIVE: &str = "stock_opening_receive";
    pub const STOCK_COUNT_RECONCILE: &str = "stock_count_reconcile";
    pub const STOCK_OWNER_EDIT: &str = "stock_owner_edit";
    pub const USED_PHONE_OPENING: &str = "used_phone_opening";
    pub const USED_PHONE_PAYOUT: &str = "used_phone_payout";
    pub const WALLET_OPENING_EDIT: &str = "wallet_opening_edit";
    pub const BACKUP_RESTORE_SAVED: &str = "backup_restore_saved";
    pub const OWNER_DRAW: &str = "owner_draw";
    pub const DRAWER_EXPENSE: &str = "drawer_expense";
    pub const REPAIR_PART_DISPOSITION: &str = "repair_part_disposition";
    pub const REPAIR_LEGACY_PARTS_ACK: &str = "repair_legacy_parts_ack";
    pub const REPAIR_HISTORICAL_COST: &str = "repair_historical_cost";
    pub const REPAIR_MANUAL_CANCELLATION_DATE: &str = "repair_manual_cancellation_date";
    pub const REPAIR_STATUS: &str = "repair_status";
    pub const REPAIR_PART_LINES_CONFIRM: &str = "repair_part_lines_confirm";
    pub const REPAIR_DELIVER: &str = "repair_deliver";
    pub const REPAIR_UPDATE: &str = "repair_update";
    pub const REPAIR_CANCEL_REFUND: &str = "repair_cancel_refund";
    /// Designating a handset as a biometric approver (`0071`). PIN-only by
    /// construction: it is in `ALL` (so a PIN approval can bind to it) but
    /// deliberately has no `approval_description`, so a biometric request
    /// can never be opened for it — a phone cannot designate itself.
    pub const DEVICE_APPROVER_DESIGNATE: &str = "device_approver_designate";
    /// Approving a freshly paired handset's link (`0076`). PIN-only like
    /// designation: no biometric description, so a pending phone can
    /// never approve its own link.
    pub const DEVICE_LINK_APPROVE: &str = "device_link_approve";

    pub const ALL: &[&str] = &[
        SALE_DISCOUNT, SELLER_ZERO_COST_SERVICE, SALE_CANCEL, SALE_RETURN, SALE_EXCHANGE,
        STOCK_OPENING_RECEIVE, STOCK_COUNT_RECONCILE, STOCK_OWNER_EDIT,
        USED_PHONE_OPENING, USED_PHONE_PAYOUT, WALLET_OPENING_EDIT,
        BACKUP_RESTORE_SAVED, OWNER_DRAW, DRAWER_EXPENSE,
        REPAIR_PART_DISPOSITION, REPAIR_LEGACY_PARTS_ACK, REPAIR_HISTORICAL_COST,
        REPAIR_MANUAL_CANCELLATION_DATE, REPAIR_STATUS, REPAIR_PART_LINES_CONFIRM,
        REPAIR_DELIVER, REPAIR_UPDATE, REPAIR_CANCEL_REFUND,
        DEVICE_APPROVER_DESIGNATE, DEVICE_LINK_APPROVE,
    ];

    pub fn is_known(kind: &str) -> bool { ALL.contains(&kind) }
}

/// How an owner approval was granted (`0070`): the PIN typed on the till,
/// or the owner's fingerprint/face on a designated paired phone. The PIN is
/// the permanent fallback — biometric approval never replaces it, and the
/// system never depends on the phone being present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalMethod {
    Pin,
    Biometric,
}

impl ApprovalMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApprovalMethod::Pin => "pin",
            ApprovalMethod::Biometric => "biometric",
        }
    }

    pub fn parse(raw: Option<&str>) -> ApprovalMethod {
        match raw {
            Some("biometric") => ApprovalMethod::Biometric,
            // Rows written before `0070` carry NULL: they were PIN approvals.
            _ => ApprovalMethod::Pin,
        }
    }
}

/// An owner approval waiting on a session: who approved, when, and for what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerApproval {
    approved_by: UserId,
    approved_at: Timestamp,
    operation: Option<ApprovalOperation>,
    method: ApprovalMethod,
    device_name: Option<String>,
}

impl OwnerApproval {
    /// Record an approval with no operation bound. Only a row written before
    /// `0068` reads back this way; it can no longer spend on anything, because
    /// every sensitive operation now declares what it expects.
    pub fn granted(approved_by: UserId, approved_at: Timestamp) -> Self {
        Self {
            approved_by,
            approved_at,
            operation: None,
            method: ApprovalMethod::Pin,
            device_name: None,
        }
    }

    pub fn granted_for(
        approved_by: UserId,
        approved_at: Timestamp,
        operation: ApprovalOperation,
    ) -> Self {
        Self {
            approved_by,
            approved_at,
            operation: Some(operation),
            method: ApprovalMethod::Pin,
            device_name: None,
        }
    }

    /// Granted by fingerprint/face on the owner's designated phone (`0070`).
    /// `approved_by` is the manager account that phone was designated for —
    /// the same approver a PIN approval would name, so spending, freshness
    /// and the audit trail treat the two methods identically.
    pub fn granted_biometric(
        approved_by: UserId,
        approved_at: Timestamp,
        operation: ApprovalOperation,
        device_name: String,
    ) -> Self {
        Self {
            approved_by,
            approved_at,
            operation: Some(operation),
            method: ApprovalMethod::Biometric,
            device_name: Some(device_name),
        }
    }

    /// Read back from a session row, method and handset included.
    pub fn from_row(
        approved_by: UserId,
        approved_at: Timestamp,
        operation: Option<ApprovalOperation>,
        method: ApprovalMethod,
        device_name: Option<String>,
    ) -> Self {
        Self { approved_by, approved_at, operation, method, device_name }
    }

    pub fn method(&self) -> ApprovalMethod {
        self.method
    }

    /// The handset a biometric approval came from; `None` for a PIN.
    pub fn device_name(&self) -> Option<&str> {
        self.device_name.as_deref()
    }

    pub fn operation(&self) -> Option<&ApprovalOperation> {
        self.operation.as_ref()
    }

    /// The manager whose PIN was entered.
    pub fn approved_by(&self) -> UserId {
        self.approved_by
    }

    /// When the PIN was entered.
    pub fn approved_at(&self) -> Timestamp {
        self.approved_at
    }

    /// Fresh means: granted no later than `now`, and less than `ttl_ms` before it.
    ///
    /// An approval stamped in the future — the clock moved backwards since — is
    /// *not* fresh. Failing closed costs one more PIN entry; trusting it would
    /// stretch the window by however far the clock jumped.
    pub fn is_fresh(&self, now: Timestamp, ttl_ms: i64) -> bool {
        self.approved_at <= now && now.millis_since(self.approved_at) < ttl_ms
    }
}

impl Session {
    /// The fourth authorization axis: the owner's approval for sensitive work.
    ///
    /// Consulted after `Session::authorize` has already approved role and
    /// assurance. Routine work returns `Ok(None)`. Sensitive work must declare
    /// its operation through [`Session::require_sensitivity_for`]; this entry
    /// point refuses it, so a call site that forgot to bind its operation
    /// fails closed instead of spending an approval granted for something
    /// else.
    pub fn require_sensitivity(
        &self,
        sensitivity: Sensitivity,
        _now: Timestamp,
    ) -> Result<Option<OwnerApproval>, DomainError> {
        match sensitivity {
            Sensitivity::Routine => Ok(None),
            Sensitivity::Sensitive if self.is_open_mode() => {
                Err(DomainError::OwnerAccountSetupRequired)
            }
            Sensitivity::Sensitive => Err(DomainError::OwnerApprovalRequired),
        }
    }

    /// Sensitive work, bound to the operation it is about to perform.
    ///
    /// Returns the approval it will spend, so the service can consume exactly
    /// that one inside its transaction and name the approver in its audit
    /// row. The approval must be fresh *and* granted for this operation
    /// ([`ApprovalOperation::matches`]); anything else is
    /// [`DomainError::OwnerApprovalRequired`], whose remedy is always the
    /// same — the owner enters the PIN for this operation.
    ///
    /// The open shop (`ADR-039`) no longer approves itself. Routine selling
    /// stays free without an account, but a sensitive operation is exactly
    /// where "anyone at the till" stops being the owner: with no account and
    /// no PIN there is nobody to approve, so the answer is
    /// [`DomainError::OwnerAccountSetupRequired`] and the screen offers the
    /// one-time claim (name, password, PIN) before retrying.
    pub fn require_sensitivity_for(
        &self,
        operation: &ApprovalOperation,
        now: Timestamp,
    ) -> Result<Option<OwnerApproval>, DomainError> {
        if self.is_open_mode() {
            return Err(DomainError::OwnerAccountSetupRequired);
        }
        match self.owner_approval() {
            Some(approval)
                if approval.is_fresh(now, OWNER_APPROVAL_TTL_MS)
                    && approval
                        .operation()
                        .map_or(false, |granted| granted.matches(operation)) =>
            {
                Ok(Some(approval.clone()))
            }
            _ => Err(DomainError::OwnerApprovalRequired),
        }
    }

}
