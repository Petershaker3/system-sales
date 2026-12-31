//! Sales service (Sales V1).
//!
//! One place records a cash sale and one place cancels it. Both run inside a
//! single `BEGIN IMMEDIATE` transaction that takes the write lock up front, so a
//! second writer fails fast as [`SaleError::Busy`] rather than interleaving a
//! half-written document.
//!
//! A sale is a document, not a mutable row: it is written once with its lines,
//! its stock movements and its cost consumption, and it is never edited.
//! Cancellation is a second, mirroring document (`kind = "reversal"`) that
//! restores stock and is linked back to the original. Nothing here recomputes a
//! stored figure; every snapshot is captured as the sale is written.

use sqlx::SqlitePool;
use uuid::Uuid;

use crate::data::repositories::catalog::product as product_repo;
use crate::data::repositories::customer as customer_repo;
use crate::data::repositories::identity::audit;
use crate::data::repositories::inventory::stock as stock_repo;
use crate::data::repositories::inventory::unit as unit_repo;
use crate::data::repositories::sales as sales_repo;
use crate::data::repositories::sales::{
    MovementRecord, SaleLineRecord, SalePaymentRecord, SaleRecord,
};
use crate::data::repositories::settings::app_settings as settings_repo;
use crate::data::repositories::wallet as wallet_repo;
use crate::domain::catalog::{CatalogError, Disposition, ProductId, ProductStatus, SalePrice};
use crate::domain::costing::CostError;
use crate::domain::customer::{CustomerError, CustomerLedgerEntry, NewCustomer};
use crate::domain::identity::{
    approval_kind, ApprovalOperation, DomainError, Permission, Sensitivity, Session,
    Timestamp, UserId,
};
use crate::domain::organisation::CostMethod;
use crate::domain::sales::{
    cairo_ymd_from_millis, compute_partial_line_return,
    compute_return_refund_minor, discount_exceeds_limit, format_invoice_reference,
    validate_invoice_discount, validate_line_discount, validate_return_reason, validate_surcharge,
    validate_sale_payments, PaymentMethod, ReturnCondition, SaleError, SalePaymentInput,
    SaleReturnLineInput, WarrantyDate,
};
use crate::domain::unit::{Imei, UnitError};
use crate::services::wallet as wallet_service;
use crate::services::identity::secure_store::SecureTokenStore;
use crate::services::identity::session as identity_session;
use crate::services::identity::approval as approval_service;
use crate::services::inventory::stock as inventory;

/// Invoice-correction ownership: a manager may correct any invoice; a seller
/// only an invoice they sold themselves (`sold_by`). Enforced in the backend
/// for list / inspect / return / cancel / exchange alike — the owner PIN
/// approval that follows is approval, not a change of who is acting.
fn ensure_invoice_ownership(
    is_manager: bool,
    actor: &UserId,
    sold_by: &str,
) -> Result<(), SaleServiceError> {
    if is_manager || sold_by == actor.as_str() {
        Ok(())
    } else {
        Err(DomainError::PermissionDenied.into())
    }
}

/// The most a typed quick part/service cost may be: 1,000,000 EGP, the same
/// bound a surcharge carries. A typo that costs a million is refused, not saved.
const MAX_LINE_COST_MINOR: i64 = 100_000_000;

/// A cost typed on one sale line, validated.
///
/// Only a `one_off` line may carry one: a stocked line's cost is what the
/// shelf actually held, and letting a caller name it would rewrite profit.
/// A positive cost is a manager's figure (`ManageCatalog`) — a seller adding
/// a service could otherwise inflate its cost and shrink the shop's profit —
/// while a seller's service at zero cost needs the owner's approval at sale
/// time (see the approval gates in `record_sale_…`). `None` and `Some(0)`
/// both mean the line costs nothing, said out loud.
fn typed_line_cost_minor(
    session: &Session,
    disposition: Disposition,
    typed: Option<i64>,
) -> Result<Option<i64>, SaleServiceError> {
    match typed {
        None => Ok(None),
        Some(cost) => {
            if disposition != Disposition::OneOff || !(0..=MAX_LINE_COST_MINOR).contains(&cost) {
                return Err(SaleError::LineCostInvalid.into());
            }
            if cost > 0 {
                session.authorize(Permission::ManageCatalog)?;
            }
            Ok(Some(cost))
        }
    }
}

/// Why the wallet one payment named could not be used.
pub enum SalePayeeError {
    /// The lookup itself failed; the caller rolls the sale back rather than record money that
    /// cannot be placed.
    Storage,
    /// The number named does not receive that method, or a number was named for a method no shop
    /// wallet holds (`ADR-041`).
    NotEligible,
}

/// The shop wallet the money of one payment lands in (`ADR-040`, `ADR-041`).
///
/// `chosen` is the number the operator named at the till. When nobody named
/// one, electronic payment is rejected. Refunds copy only a source with
/// recorded provenance; older backfilled wallet identifiers remain unknown.
async fn sale_payee_wallet_id(
    conn: &mut sqlx::SqliteConnection,
    method: PaymentMethod,
    chosen: Option<&str>,
) -> Result<Option<String>, SalePayeeError> {
    wallet_service::resolve_payment_wallet_id(conn, method.as_str(), chosen)
        .await
        .map_err(|err| match err {
            wallet_service::PaymentWalletFailure::Storage(_) => SalePayeeError::Storage,
            wallet_service::PaymentWalletFailure::NotEligible(_) => SalePayeeError::NotEligible,
        })
}

/// What one line of a sale names: a product and how many of it.
///
/// The price is deliberately absent. Prices come from the catalogue, read inside
/// the transaction; a caller-supplied price would let a stale screen commit a
/// figure the catalogue no longer holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleLineInput {
    pub product_id: String,
    pub quantity: i64,
    /// The warranty the operator typed for this item, if any (D4). Already a
    /// validated [`WarrantyDate`], so the service never re-parses a string and
    /// never has to imagine a duration the operator did not state.
    pub warranty_start: Option<WarrantyDate>,
    pub warranty_end: Option<WarrantyDate>,
}

/// One line of a sale with an optional serialized device IMEI (`ADR-019`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleLineWithUnitInput {
    pub product_id: String,
    pub quantity: i64,
    pub warranty_start: Option<WarrantyDate>,
    pub warranty_end: Option<WarrantyDate>,
    pub imei: Option<String>,
}

impl From<&SaleLineInput> for SaleLineWithUnitInput {
    fn from(line: &SaleLineInput) -> Self {
        Self {
            product_id: line.product_id.clone(),
            quantity: line.quantity,
            warranty_start: line.warranty_start.clone(),
            warranty_end: line.warranty_end.clone(),
            imei: None,
        }
    }
}

/// What recording or cancelling a sale produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleOutcome {
    /// The document written: the sale's id, or the reversal's id on a cancel.
    pub sale_id: String,
    /// Its human-facing invoice reference.
    pub reference: String,
    /// Total money moved, in piastres.
    pub total_minor: i64,
    /// Total cost consumed, in piastres.
    pub cost_total_minor: i64,
}

/// Everything this service can refuse.
///
/// Four vocabularies kept apart, exactly as `StockServiceError` does: identity
/// refusals, sale refusals, the stock/catalogue refusals a sale inherits
/// because it consumes stock and reads products, and the customer refusals a
/// sale link inherits because it names a customer.
#[derive(Debug)]
pub enum SaleServiceError {
    InvalidReportPeriod,
    Identity(DomainError),
    Sale(SaleError),
    Stock(inventory::StockServiceError),
    Catalog(CatalogError),
    Customer(CustomerError),
    Unit(UnitError),
}

impl From<DomainError> for SaleServiceError {
    fn from(error: DomainError) -> Self {
        Self::Identity(error)
    }
}

impl From<SaleError> for SaleServiceError {
    fn from(error: SaleError) -> Self {
        Self::Sale(error)
    }
}

impl From<inventory::StockServiceError> for SaleServiceError {
    fn from(error: inventory::StockServiceError) -> Self {
        Self::Stock(error)
    }
}

impl From<CostError> for SaleServiceError {
    fn from(error: CostError) -> Self {
        Self::Stock(inventory::StockServiceError::from(error))
    }
}

impl From<CatalogError> for SaleServiceError {
    fn from(error: CatalogError) -> Self {
        Self::Catalog(error)
    }
}

impl From<CustomerError> for SaleServiceError {
    fn from(error: CustomerError) -> Self {
        Self::Customer(error)
    }
}

impl From<UnitError> for SaleServiceError {
    fn from(error: UnitError) -> Self {
        Self::Unit(error)
    }
}

impl SaleServiceError {
    /// Delegates to whichever domain enum produced it, so no code is invented at
    /// this layer and the drift guard keeps covering every table.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidReportPeriod => "SALES_REPORT_PERIOD_INVALID",
            Self::Identity(error) => error.code(),
            Self::Sale(error) => error.code(),
            Self::Stock(error) => error.code(),
            Self::Catalog(error) => error.code(),
            Self::Customer(error) => error.code(),
            Self::Unit(error) => error.code(),
        }
    }
}

impl std::fmt::Display for SaleServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidReportPeriod => write!(f, "invalid report period"),
            Self::Identity(error) => write!(f, "{error}"),
            Self::Sale(error) => write!(f, "{error}"),
            Self::Stock(error) => write!(f, "{error}"),
            Self::Catalog(error) => write!(f, "{error}"),
            Self::Customer(error) => write!(f, "{error}"),
            Self::Unit(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SaleServiceError {}

/// Record a cash sale, atomically.
///
/// `confirmed_total_minor` is the total the operator saw on screen, if any. When
/// it is present and differs from the authoritative total computed here, the
/// sale is refused with [`SaleError::PriceChanged`] and nothing is written: a
/// price that moved since confirmation must be seen and confirmed again, never
/// committed silently.
pub async fn record_sale(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    lines: &[SaleLineInput],
    confirmed_total_minor: Option<i64>,
) -> Result<SaleOutcome, SaleServiceError> {
    let mapped: Vec<SaleLineWithUnitInput> = lines.iter().map(SaleLineWithUnitInput::from).collect();
    record_sale_with_units(pool, tokens, &mapped, confirmed_total_minor).await
}

/// Record a cash sale with optional serialized device IMEIs (`ADR-019`).
pub async fn record_sale_with_units(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    lines: &[SaleLineWithUnitInput],
    confirmed_total_minor: Option<i64>,
) -> Result<SaleOutcome, SaleServiceError> {
    record_sale_with_payments(pool, tokens, lines, confirmed_total_minor, None, None).await
}

/// Record a sale with optional serialized device IMEIs (`ADR-019`), single or
/// split payment rows (`ADR-020` §2), and an optional linked customer (`ADR-020` §3).
pub async fn record_sale_with_payments(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    lines: &[SaleLineWithUnitInput],
    confirmed_total_minor: Option<i64>,
    payments: Option<&[SalePaymentInput]>,
    customer_id: Option<&str>,
) -> Result<SaleOutcome, SaleServiceError> {
    record_sale_with_discounts(
        pool,
        tokens,
        lines,
        confirmed_total_minor,
        payments,
        customer_id,
        0,
        &[],
    )
    .await
}

/// Record a sale with optional line/invoice discounts (`ADR-021`), single or
/// split payment rows (`ADR-020` §2), and an optional linked customer (`ADR-020` §3).
///
/// When the total discount exceeds the shop's `ui.discount_limit_pct` setting
/// (`discount_exceeds_limit`), the sale becomes [`Sensitivity::Sensitive`] and
/// spends one owner PIN approval inside the sale transaction (`ADR-017` §3,
/// `ADR-021` §2.3).
pub async fn record_sale_with_discounts(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    lines: &[SaleLineWithUnitInput],
    confirmed_total_minor: Option<i64>,
    payments: Option<&[SalePaymentInput]>,
    customer_id: Option<&str>,
    invoice_discount_minor: i64,
    line_discounts_minor: &[i64],
) -> Result<SaleOutcome, SaleServiceError> {
    record_sale_with_line_prices(
        pool,
        tokens,
        lines,
        confirmed_total_minor,
        payments,
        customer_id,
        invoice_discount_minor,
        line_discounts_minor,
        &[],
    )
    .await
}

/// The same sale, with an optional price typed for that one invoice (`0035`).
///
/// `line_price_overrides_minor` runs parallel to `lines`: `None` means «use the
/// model's price», `Some(minor)` means «this piece goes for this much, now».
///
/// An override is a **price change** in everything but name, so it is gated on
/// `Permission::ManageCatalog` — the same authority that may change the model's
/// own price. It writes nothing on the product: `sale_lines` already stores the
/// price charged as an immutable snapshot, so a one-time price is historical from
/// the moment it is recorded, and the next sale asks again.
#[allow(clippy::too_many_arguments)]
pub async fn record_sale_with_line_prices(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    lines: &[SaleLineWithUnitInput],
    confirmed_total_minor: Option<i64>,
    payments: Option<&[SalePaymentInput]>,
    customer_id: Option<&str>,
    invoice_discount_minor: i64,
    line_discounts_minor: &[i64],
    line_price_overrides_minor: &[Option<i64>],
) -> Result<SaleOutcome, SaleServiceError> {
    record_sale_with_line_prices_and_surcharge(
        pool,
        tokens,
        lines,
        confirmed_total_minor,
        payments,
        customer_id,
        invoice_discount_minor,
        line_discounts_minor,
        line_price_overrides_minor,
        0,
        &[],
    )
    .await
}

/// The same sale with an optional surcharge above the lines' net total (`0037`).
///
/// `surcharge_minor` is money added, not money taken off: delivery, a screen
/// protector fitted, a rounding the customer agreed to. It is stored on its own
/// column and added **after** the invoice discount, so `discount_minor` keeps
/// meaning «what came off the lines» and every reader of `total_minor` (the
/// drawer, the receipt, the day report) sees the money that was actually
/// collected. Its two limits are the same as a line price: non-negative and
/// bounded — a typo that adds a hundred million piastres is refused, not saved.
#[allow(clippy::too_many_arguments)]
pub async fn record_sale_with_line_prices_and_surcharge(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    lines: &[SaleLineWithUnitInput],
    confirmed_total_minor: Option<i64>,
    payments: Option<&[SalePaymentInput]>,
    customer_id: Option<&str>,
    invoice_discount_minor: i64,
    line_discounts_minor: &[i64],
    line_price_overrides_minor: &[Option<i64>],
    surcharge_minor: i64,
    line_unit_costs_minor: &[Option<i64>],
) -> Result<SaleOutcome, SaleServiceError> {
    if lines.is_empty() {
        return Err(SaleError::Empty.into());
    }
    if line_discounts_minor.len() > lines.len() {
        return Err(SaleError::DiscountInvalid.into());
    }

    // Refuse duplicate IMEIs across lines in the same sale before touching the database.
    let provided_imeis: Vec<String> = lines
        .iter()
        .filter_map(|line| {
            line.imei
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .collect();
    if !provided_imeis.is_empty() {
        Imei::parse_batch(&provided_imeis)?;
    }

    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    // Routine baseline check; if the computed discount exceeds `ui.discount_limit_pct`,
    // `Sensitivity::Sensitive` and `consume_in_tx` are enforced below inside `tx`.
    session.require_sensitivity(Sensitivity::Routine, Timestamp::now())?;
    let now = Timestamp::now();
    let actor = session.user_id();

    // The write lock is taken before the first read. Nothing about a sale's
    // price, its stock or its sequence may change between the read that computes
    // it and the write that records it.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(map_busy)?;

    let snapshot = settings_repo::load_snapshot(&mut *tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let appearance = settings_repo::load_appearance(&mut *tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let prefix = snapshot.invoice_prefix.clone();

    let clean_customer_id = customer_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(cid) = clean_customer_id {
        let live = customer_repo::find_by_id(&mut *tx, cid)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .ok_or(CustomerError::NotFound)?;
        if live.archived {
            return Err(CustomerError::IsArchived.into());
        }
    }

    struct PendingLine {
        product_id: String,
        product_name: String,
        disposition: String,
        quantity: i64,
        unit_price_minor: i64,
        discount_minor: i64,
        line_total_minor: i64,
        unit_cost_minor: Option<i64>,
        line_cost_minor: i64,
        department_id: Option<String>,
        method: CostMethod,
        segments: Vec<inventory::ConsumedSegment>,
        warranty_start: Option<String>,
        warranty_end: Option<String>,
        unit_id: Option<String>,
        retired_unit_ids: Vec<String>,
    }

    let mut pending: Vec<PendingLine> = Vec::with_capacity(lines.len());
    let mut gross_subtotal_minor: i64 = 0;
    let mut lines_net_subtotal_minor: i64 = 0;
    let mut cost_total_minor: i64 = 0;

    for (line_idx, line) in lines.iter().enumerate() {
        if line.quantity <= 0 {
            return Err(SaleError::InvalidQuantity.into());
        }

        // The warranty range is checked before anything is consumed: a backwards
        // range is an operator typo, and discovering it must not cost a stock
        // movement. `checked_end` owns the other half of the rule too — an end
        // nobody stated stays absent rather than being filled in.
        let (warranty_start, warranty_end) = match &line.warranty_start {
            Some(start) => (
                Some(start.as_str().to_owned()),
                start.checked_end(line.warranty_end.clone())?,
            ),
            // With no start there is nothing to measure an end against, so the
            // end is kept exactly as typed instead of being completed with an
            // invented beginning. The table accepts this pair too: neither layer
            // manufactures the half the operator did not give.
            None => (
                None,
                line.warranty_end.as_ref().map(|end| end.as_str().to_owned()),
            ),
        };

        let id = Uuid::parse_str(&line.product_id).map_err(|_| SaleError::InvalidProductId)?;
        let product = product_repo::find_by_id(&mut *tx, ProductId::from_uuid(id))
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .ok_or(CatalogError::NoProductWithThisId)?;

        if product.status == ProductStatus::Archived {
            return Err(SaleError::ProductArchived.into());
        }
        // Quantity-tracked products (including phones with optional or
        // required IMEIs, ADR-019) and quick parts/services (`one_off`, no
        // stock balance) sell here. Legacy `serialized` stays refused.
        if product.disposition == Disposition::Serialized {
            return Err(SaleError::DispositionNotSupported.into());
        }
        let typed_cost = typed_line_cost_minor(
            &session,
            product.disposition,
            line_unit_costs_minor.get(line_idx).copied().flatten(),
        )?;

        let tracking = unit_repo::product_tracking(&mut *tx, &line.product_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .ok_or(CatalogError::NoProductWithThisId)?;

        // A price typed on this invoice wins for this invoice only. It is still
        // a `SalePrice` — the same non-negative, bounded integer the product
        // holds — so the arithmetic below cannot tell the two apart, which is
        // exactly right: the money is the money.
        let unit_price_minor = match line_price_overrides_minor.get(line_idx).copied().flatten() {
            Some(typed) => {
                session.authorize(Permission::ManageCatalog)?;
                SalePrice::new_minor(typed)?.as_minor()
            }
            None => product.sale_price.ok_or(SaleError::PriceNotSet)?.as_minor(),
        };
        let gross_line_minor = unit_price_minor
            .checked_mul(line.quantity)
            .ok_or(CostError::Overflow)?;
        let line_discount_minor = line_discounts_minor.get(line_idx).copied().unwrap_or(0);
        let line_total_minor = validate_line_discount(gross_line_minor, line_discount_minor)?;

        let raw_imei = line
            .imei
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (method, cost_removed_minor, segments, unit_id, retired_unit_ids) =
            if product.disposition == Disposition::OneOff {
                // A quick part/service holds no balance: nothing leaves stock,
                // no IMEI names it, and its cost is the typed figure (zero
                // when nobody typed one) snapshot on the line.
                if raw_imei.is_some() {
                    return Err(UnitError::ProductNotSerialTracked.into());
                }
                let unit_cost = typed_cost.unwrap_or(0);
                let line_cost = unit_cost
                    .checked_mul(line.quantity)
                    .ok_or(CostError::Overflow)?;
                (
                    CostMethod::MovingAverage,
                    line_cost,
                    Vec::new(),
                    None,
                    Vec::new(),
                )
            } else if let Some(raw_imei) = raw_imei {
                if line.quantity != 1 {
                    return Err(UnitError::ImeiCountExceedsQuantity.into());
                }
                let unit_consumption = inventory::consume_unit_in_tx(
                    &mut tx,
                    &actor,
                    &line.product_id,
                    raw_imei,
                    now,
                )
                .await?;
                (
                    unit_consumption.method,
                    unit_consumption.cost_removed_minor,
                    unit_consumption.segments,
                    Some(unit_consumption.unit_id),
                    Vec::new(),
                )
            } else {
                if tracking.requires_imei(&appearance.imei_mode) {
                    return Err(UnitError::ImeiRequiredForAllUnits.into());
                }
                let removal = inventory::remove_in_tx(
                    &mut tx,
                    &actor,
                    &line.product_id,
                    line.quantity,
                    now,
                )
                .await?;
                (
                    removal.method,
                    removal.cost_removed_minor,
                    removal.segments,
                    None,
                    removal.retired_unit_ids,
                )
            };

        // The line's unit cost is a quoted reference: exact for a single layer,
        // and `None` when a FIFO line spans layers of different cost, because
        // there is then no single honest unit figure. `line_cost_minor` is the
        // profit authority either way.
        let unit_cost_minor = if product.disposition == Disposition::OneOff {
            Some(typed_cost.unwrap_or(0))
        } else {
            match segments.as_slice() {
                [single] => Some(single.unit_cost_minor),
                _ => None,
            }
        };

        gross_subtotal_minor = gross_subtotal_minor
            .checked_add(gross_line_minor)
            .ok_or(CostError::Overflow)?;
        lines_net_subtotal_minor = lines_net_subtotal_minor
            .checked_add(line_total_minor)
            .ok_or(CostError::Overflow)?;
        cost_total_minor = cost_total_minor
            .checked_add(cost_removed_minor)
            .ok_or(CostError::Overflow)?;

        pending.push(PendingLine {
            product_id: line.product_id.clone(),
            product_name: product.name.as_str().to_owned(),
            disposition: product.disposition.as_str().to_owned(),
            quantity: line.quantity,
            unit_price_minor,
            discount_minor: line_discount_minor,
            line_total_minor,
            unit_cost_minor,
            line_cost_minor: cost_removed_minor,
            department_id: product.department.as_ref().map(|d| d.as_str()),
            method,
            segments,
            warranty_start,
            warranty_end,
            unit_id,
            retired_unit_ids,
        });
    }

    let net_total_minor =
        validate_invoice_discount(lines_net_subtotal_minor, invoice_discount_minor)?;
    // Added after the discount, so the surcharge never cancels a discount and a
    // discount never eats into the extra the customer agreed to.
    let surcharge_minor = validate_surcharge(surcharge_minor)?;
    let total_minor = net_total_minor
        .checked_add(surcharge_minor)
        .ok_or(CostError::Overflow)?;
    let total_discount_minor = gross_subtotal_minor
        .checked_sub(net_total_minor)
        .ok_or(CostError::Overflow)?;

    // Confirmation gate. Checked after the arithmetic, before the write; an
    // early return drops the transaction and rolls the removals back.
    if let Some(confirmed) = confirmed_total_minor {
        if confirmed != total_minor {
            return Err(SaleError::PriceChanged.into());
        }
    }

    let default_cash = [SalePaymentInput {
        method: "cash".to_owned(),
        amount_minor: total_minor,
        reference: None,
        wallet_id: None,
    }];
    let validated_payments = validate_sale_payments(
        payments.unwrap_or(&default_cash),
        total_minor,
        &appearance.pay_methods,
        clean_customer_id.is_some(),
    )?;

    // Owner-approval gates, spent inside this transaction after all business
    // validations have passed so a refused sale does not burn the approval:
    //  - discount over `ui.discount_limit_pct` (`ADR-021` §2.3);
    //  - a seller (not a manager account — open-shop included) selling a
    //    quick part/service at zero cost, absent cost included: only with
    //    the owner's approval, by phone biometric or PIN, bound to the
    //    zero-cost lines' net total (Peter, 2026-12-31). A manager selling
    //    at zero cost is unchanged. Historical sales are never revisited.
    // When both ride one invoice, one approval binds both amounts: kind
    // `seller_zero_cost_service`, amount = zero-cost total, target =
    // `sale_discount:<discount_minor>`.
    let zero_cost_service_total_minor: i64 = pending
        .iter()
        .filter(|line| {
            line.disposition == Disposition::OneOff.as_str()
                && line.unit_cost_minor == Some(0)
        })
        .try_fold(0i64, |sum, line| sum.checked_add(line.line_total_minor))
        .ok_or(CostError::Overflow)?;
    let has_zero_cost_service = pending.iter().any(|line| {
        line.disposition == Disposition::OneOff.as_str() && line.unit_cost_minor == Some(0)
    });
    let discount_needs_approval = discount_exceeds_limit(
        gross_subtotal_minor,
        total_discount_minor,
        appearance.discount_limit_pct_num(),
    );
    let approval_operation = if has_zero_cost_service && !session.is_manager_account() {
        let operation = ApprovalOperation::new(approval_kind::SELLER_ZERO_COST_SERVICE)
            .with_amount(zero_cost_service_total_minor);
        Some(if discount_needs_approval {
            operation.with_target(format!("sale_discount:{total_discount_minor}"))
        } else {
            operation
        })
    } else if discount_needs_approval {
        Some(
            ApprovalOperation::new(approval_kind::SALE_DISCOUNT)
                .with_amount(total_discount_minor),
        )
    } else {
        None
    };
    let approved_by = match approval_operation {
        Some(operation) => {
            let approval = session.require_sensitivity_for(&operation, now)?;
            approval_service::consume_in_tx(&mut tx, &session, approval).await?
        }
        None => None,
    };

    let reference = next_reference(&mut tx, &prefix, now).await?;
    let sale_id = Uuid::now_v7().to_string();

    sales_repo::insert_sale(
        &mut *tx,
        &SaleRecord {
            id: sale_id.clone(),
            reference: reference.clone(),
            occurred_at: now.as_millis(),
            sold_by: actor.as_str().to_owned(),
            kind: "sale".to_owned(),
            reverses_sale_id: None,
            total_minor,
            cost_total_minor,
            discount_minor: total_discount_minor,
            approved_by: approved_by.map(|u| u.as_str().to_owned()),
            surcharge_minor,
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(cid) = clean_customer_id {
        sales_repo::set_sale_customer(&mut *tx, &sale_id, cid)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let mut credit_minor: i64 = 0;
    for (idx, p) in validated_payments.iter().enumerate() {
        // Resolved before the insert: `insert_sale_payment` borrows the connection for the
        // whole call, so the payee lookup cannot run inside its argument list.
        let payee_wallet_id = sale_payee_wallet_id(&mut *tx, p.method, p.wallet_id.as_deref())
            .await
            .map_err(|err| match err {
                SalePayeeError::Storage => SaleServiceError::from(DomainError::StorageUnavailable),
                SalePayeeError::NotEligible => SaleError::PaymentWalletInvalid.into(),
            })?;
        sales_repo::insert_sale_payment(
            &mut *tx,
            &SalePaymentRecord {
                id: Uuid::now_v7().to_string(),
                sale_id: sale_id.clone(),
                payment_no: idx as i64 + 1,
                method: p.method.as_str().to_owned(),
                wallet_id: payee_wallet_id,
                amount_minor: p.amount_minor,
                reference: p.reference.clone(),
                occurred_at: now.as_millis(),
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

        if p.method == PaymentMethod::Credit {
            credit_minor = credit_minor
                .checked_add(p.amount_minor)
                .ok_or(CostError::Overflow)?;
        }
    }

    if credit_minor > 0 {
        let cid = clean_customer_id.ok_or(SaleError::CreditRequiresCustomer)?;
        customer_repo::insert_ledger_entry(
            &mut *tx,
            &CustomerLedgerEntry {
                id: Uuid::now_v7().to_string(),
                customer_id: cid.to_owned(),
                kind: "credit_sale".to_owned(),
                amount_minor: credit_minor,
                method: None,
                wallet_id: None,
                sale_id: Some(sale_id.clone()),
                note: Some(format!("فاتورة {reference}")),
                actor_id: actor,
                occurred_at: now,
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    for (index, line) in pending.iter().enumerate() {
        let line_id = Uuid::now_v7().to_string();
        sales_repo::insert_sale_line(
            &mut *tx,
            &SaleLineRecord {
                id: line_id.clone(),
                sale_id: sale_id.clone(),
                line_no: index as i64 + 1,
                product_id: line.product_id.clone(),
                product_name: line.product_name.clone(),
                disposition: line.disposition.clone(),
                quantity: line.quantity,
                unit_selling_price_minor: line.unit_price_minor,
                discount_minor: line.discount_minor,
                line_total_minor: line.line_total_minor,
                unit_cost_minor: line.unit_cost_minor,
                line_cost_minor: line.line_cost_minor,
                department_id: line.department_id.clone(),
                cost_method: line.method.as_str().to_owned(),
                warranty_start: line.warranty_start.clone(),
                warranty_end: line.warranty_end.clone(),
                unit_id: line.unit_id.clone(),
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

        if let Some(ref uid) = line.unit_id {
            unit_repo::mark_sold(&mut *tx, uid, &line_id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
        }
        for uid in &line.retired_unit_ids {
            unit_repo::mark_retired_for_sale_line(&mut *tx, uid, &line_id, "untracked_sale_overflow")
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
        }

        // One movement per consumed layer, so the movement sums reconcile with
        // the position. A sale leaves stock, so every delta is negative.
        for segment in &line.segments {
            sales_repo::insert_movement(
                &mut *tx,
                &MovementRecord {
                    id: Uuid::now_v7().to_string(),
                    product_id: line.product_id.clone(),
                    kind: "sale".to_owned(),
                    quantity_delta: -segment.quantity,
                    unit_cost_minor: segment.unit_cost_minor,
                    cost_delta_minor: -segment.cost_minor,
                    occurred_at: now.as_millis(),
                    actor_id: actor.as_str().to_owned(),
                    sale_id: Some(sale_id.clone()),
                    sale_line_id: Some(line_id.clone()),
                    fifo_layer_id: segment.fifo_layer_id.clone(),
                    fifo_received_at: segment.fifo_received_at,
                    reverses_movement_id: None,
                    // A sale is not a purchase and names no supplier (D1).
                    supplier_name: None,
                    receipt_kind: None,
                    document_id: None,
                    document_ref: None,
                    purchase_date: None,
                    note: None,
                    supplier_id: None,
                    purchase_invoice_id: None,
                },
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        }
    }

    audit::append(
        &mut tx,
        actor,
        audit::event::SALE_RECORDED,
        now,
        Some(format!(
            r#"{{"reference":"{}","total_minor":{},"cost_total_minor":{},"lines":{}}}"#,
            reference,
            total_minor,
            cost_total_minor,
            pending.len()
        )),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit().await.map_err(map_busy)?;

    Ok(SaleOutcome {
        sale_id,
        reference,
        total_minor,
        cost_total_minor,
    })
}

/// Cancel a sale by recording a mirroring reversal document.
///
/// The original is never touched. A reversal sale is written, its lines mirror
/// the original, stock is restored, and every reversal movement points back at
/// the sale movement it undoes. A sale that is already cancelled, or has no such
/// document, is refused rather than acted on twice.
pub async fn cancel_sale(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    sale_id: &str,
    reason: &str,
) -> Result<SaleOutcome, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::CancelTransaction)?;
    // Cancellation restores inventory value, so it is Sensitive: it spends one
    // owner approval (ADR-017 §3), gated per operation rather than blanket.
    let approval = session.require_sensitivity_for(
        &ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(sale_id),
        Timestamp::now(),
    )?;
    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(map_busy)?;
    // Spent inside the cancellation's transaction: if the cancellation is
    // refused below, the rollback leaves the approval for the retry.
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval).await?;

    let original = sales_repo::find_sale(&mut *tx, sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(SaleError::NotFound)?;
    if original.kind != "sale" {
        return Err(SaleError::ReversalInconsistent.into());
    }
    ensure_invoice_ownership(session.is_manager_account(), &actor, &original.sold_by)?;
    if sales_repo::find_reversal_sale_id(&mut *tx, sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .is_some()
        || sales_repo::has_any_sale_return(&mut *tx, sale_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
    {
        return Err(SaleError::AlreadyCancelled.into());
    }

    let lines = sales_repo::list_lines(&mut *tx, sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    // A device on this invoice bought back used since (`0075` ownership
    // cycle) makes the whole-invoice cancellation unsafe: it would restore
    // stock the shop already re-bought. Refuse before any write.
    for line in &lines {
        if unit_repo::line_has_rebought_unit(&mut *tx, &line.id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
        {
            return Err(SaleError::ReturnUnitRebought.into());
        }
    }
    let (_, original_customer_id) = sales_repo::link_state(&mut *tx, sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(SaleError::NotFound)?;
    let original_payments = sales_repo::list_sale_payments(&mut *tx, sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    for payment in &original_payments {
        if (payment.method == "vf" || payment.method == "instapay") && payment.amount_minor > 0
            && !sales_repo::wallet_source_is_recorded(&mut *tx, &payment.id).await.map_err(|_| DomainError::StorageUnavailable)? {
            return Err(SaleError::RefundSourceUnverifiable.into());
        }
    }

    let snapshot = settings_repo::load_snapshot(&mut *tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let prefix = snapshot.invoice_prefix.clone();
    let reference = next_reference(&mut tx, &prefix, now).await?;
    let reversal_id = Uuid::now_v7().to_string();

    sales_repo::insert_sale(
        &mut *tx,
        &SaleRecord {
            id: reversal_id.clone(),
            reference: reference.clone(),
            occurred_at: now.as_millis(),
            sold_by: actor.as_str().to_owned(),
            kind: "reversal".to_owned(),
            reverses_sale_id: Some(sale_id.to_owned()),
            // A reversal mirrors the original's money, so a report can subtract
            // the two and land on zero for a cancelled sale.
            total_minor: original.total_minor,
            cost_total_minor: original.cost_total_minor,
            discount_minor: original.discount_minor,
            approved_by: approved_by.as_ref().map(|u| u.as_str().to_owned()),
            // A reversal mirrors the original's money, surcharge included, so the
            // pair still reads as zero in every report.
            surcharge_minor: original.surcharge_minor,
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(ref cid) = original_customer_id {
        sales_repo::set_sale_customer(&mut *tx, &reversal_id, cid)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let mut reversed_credit_minor: i64 = 0;
    for orig_p in &original_payments {
        let reversal_payment_id = Uuid::now_v7().to_string();
        sales_repo::insert_sale_payment(
            &mut *tx,
            &SalePaymentRecord {
                id: reversal_payment_id.clone(),
                sale_id: reversal_id.clone(),
                payment_no: orig_p.payment_no,
                method: orig_p.method.clone(),
                wallet_id: orig_p.wallet_id.clone(),
                amount_minor: orig_p.amount_minor,
                reference: orig_p.reference.clone(),
                occurred_at: now.as_millis(),
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
        if orig_p.amount_minor > 0 {
            sales_repo::insert_refund_payment_allocation(
                &mut *tx, &reversal_payment_id, &orig_p.id, orig_p.amount_minor,
            ).await.map_err(|_| DomainError::StorageUnavailable)?;
        }

        if orig_p.method == "credit" {
            reversed_credit_minor = reversed_credit_minor
                .checked_add(orig_p.amount_minor)
                .ok_or(CostError::Overflow)?;
        }
    }

    if reversed_credit_minor > 0 {
        let cid = original_customer_id
            .as_deref()
            .ok_or(SaleError::ReversalInconsistent)?;
        customer_repo::insert_ledger_entry(
            &mut *tx,
            &CustomerLedgerEntry {
                id: Uuid::now_v7().to_string(),
                customer_id: cid.to_owned(),
                kind: "sale_reversal".to_owned(),
                amount_minor: -reversed_credit_minor,
                method: None,
                wallet_id: None,
                sale_id: Some(reversal_id.clone()),
                note: Some(format!("إلغاء فاتورة {}", original.reference)),
                actor_id: actor,
                occurred_at: now,
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    for line in &lines {
        // The method the line was sold under must be one this build knows; the
        // restore itself is always into the moving average (ADR-016 #7), at the
        // exact cost the sale removed.
        CostMethod::parse(&line.cost_method).ok_or(SaleError::ReversalInconsistent)?;

        let movements = sales_repo::list_movements_for_line(&mut *tx, &line.id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

        let reversal_line_id = Uuid::now_v7().to_string();
        sales_repo::insert_return_sale_line(
            &mut *tx,
            &SaleLineRecord {
                id: reversal_line_id.clone(),
                sale_id: reversal_id.clone(),
                line_no: line.line_no,
                product_id: line.product_id.clone(),
                product_name: line.product_name.clone(),
                disposition: line.disposition.clone(),
                quantity: line.quantity,
                unit_selling_price_minor: line.unit_selling_price_minor,
                discount_minor: line.discount_minor,
                line_total_minor: line.line_total_minor,
                unit_cost_minor: line.unit_cost_minor,
                line_cost_minor: line.line_cost_minor,
                department_id: line.department_id.clone(),
                cost_method: line.cost_method.clone(),
                // The reversal mirrors every other snapshot on the line, and the
                // warranty is one of them: a pair of documents that disagree
                // about what was sold is worse than no reversal at all.
                warranty_start: line.warranty_start.clone(),
                warranty_end: line.warranty_end.clone(),
                unit_id: line.unit_id.clone(),
            },
            &line.id,
            "intact",
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

        // A quick part/service never left stock, so cancelling it restores
        // none: the reversal line above already mirrors its money and cost.
        if line.disposition != Disposition::OneOff.as_str() {
            restore_line(
                &mut tx,
                &actor,
                line,
                &movements,
                &reversal_id,
                &reversal_line_id,
                now,
            )
            .await?;
        }
    }

    sales_repo::insert_reversal(
        &mut tx,
        &Uuid::now_v7().to_string(),
        sale_id,
        &reversal_id,
        now.as_millis(),
        &actor,
        reason,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    audit::append(
        &mut tx,
        actor,
        audit::event::SALE_CANCELLED,
        now,
        Some(format!(
            r#"{{"reference":"{}","reverses":"{}","total_minor":{},"lines":{},"approved_by":{}}}"#,
            reference,
            original.reference,
            original.total_minor,
            lines.len(),
            approved_by.map_or("null".to_owned(), |id| format!("\"{id}\""))
        )),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit().await.map_err(map_busy)?;

    Ok(SaleOutcome {
        sale_id: reversal_id,
        reference,
        total_minor: original.total_minor,
        cost_total_minor: original.cost_total_minor,
    })
}

/// Restore one sold line's stock and write its reversal movements.
///
/// The quantity and cost restored are read from what the sale actually
/// recorded — the movement deltas — never recomputed from a current price, so a
/// return goes back at the line's own cost (`ADR-016` #7, `D7`). The stock goes
/// back into the moving average whichever method the line was sold under: a
/// line sold under FIFO before 1.3 has one movement per layer it consumed, and
/// their exact costs are summed. A legacy FIFO position on the product is
/// collapsed first, in this same transaction.
#[allow(clippy::too_many_arguments)]
async fn restore_line(
    tx: &mut sqlx::SqliteConnection,
    actor: &UserId,
    line: &SaleLineRecord,
    movements: &[MovementRecord],
    reversal_id: &str,
    reversal_line_id: &str,
    now: Timestamp,
) -> Result<(), SaleServiceError> {
    let sold: Vec<&MovementRecord> = movements
        .iter()
        .filter(|movement| movement.kind == "sale")
        .collect();
    if sold.is_empty() {
        return Err(SaleError::ReversalInconsistent.into());
    }

    inventory::collapse_legacy_in_tx(tx, actor, &line.product_id, now).await?;

    let mut restored_quantity: i64 = 0;
    let mut restored_cost: i64 = 0;
    for movement in &sold {
        let quantity = -movement.quantity_delta;
        let cost = -movement.cost_delta_minor;
        restored_quantity = restored_quantity
            .checked_add(quantity)
            .ok_or(CostError::Overflow)?;
        restored_cost = restored_cost.checked_add(cost).ok_or(CostError::Overflow)?;

        write_reversal_movement(
            tx,
            actor,
            line,
            reversal_id,
            reversal_line_id,
            quantity,
            movement.unit_cost_minor,
            cost,
            movement.id.clone(),
            now,
        )
        .await?;
    }

    let position = stock_repo::find_position(tx, &line.product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let (current_quantity, current_total) = match &position {
        Some(position) => (
            position.quantity,
            position
                .total_cost_minor
                .ok_or(SaleError::ReversalInconsistent)?,
        ),
        None => (0, 0),
    };
    let quantity_after = current_quantity
        .checked_add(restored_quantity)
        .ok_or(CostError::Overflow)?;
    let total_after = current_total
        .checked_add(restored_cost)
        .ok_or(CostError::Overflow)?;

    stock_repo::upsert_position(
        tx,
        &stock_repo::StockPosition {
            product_id: line.product_id.clone(),
            quantity: quantity_after,
            total_cost_minor: Some(total_after),
        },
        actor,
        now.as_millis(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    // Restore any serialized unit (`sold` or auto-`retired` by this line) back to `in_stock`.
    unit_repo::restore_units_for_sale_line(tx, &line.id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(())
}

/// Write one `sale_reversal` ledger row.
#[allow(clippy::too_many_arguments)]
async fn write_reversal_movement(
    tx: &mut sqlx::SqliteConnection,
    actor: &UserId,
    line: &SaleLineRecord,
    reversal_id: &str,
    reversal_line_id: &str,
    quantity: i64,
    unit_cost_minor: i64,
    cost_delta_minor: i64,
    reverses_movement_id: String,
    now: Timestamp,
) -> Result<(), SaleServiceError> {
    sales_repo::insert_movement(
        tx,
        &MovementRecord {
            id: Uuid::now_v7().to_string(),
            product_id: line.product_id.clone(),
            kind: "sale_reversal".to_owned(),
            quantity_delta: quantity,
            unit_cost_minor,
            cost_delta_minor,
            occurred_at: now.as_millis(),
            actor_id: actor.as_str().to_owned(),
            sale_id: Some(reversal_id.to_owned()),
            sale_line_id: Some(reversal_line_id.to_owned()),
            // Stock goes back into the moving average, which has no layers.
            fifo_layer_id: None,
            fifo_received_at: None,
            reverses_movement_id: Some(reverses_movement_id),
            // Undoing a sale is not a purchase, so it names no supplier (D1).
            supplier_name: None,
            receipt_kind: None,
            document_id: None,
            document_ref: None,
            purchase_date: None,
            note: None,
            supplier_id: None,
            purchase_invoice_id: None,
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

/// Build the next invoice reference for `now`, under `prefix`.
///
/// The daily counter is read from the `sales` table inside the caller's
/// transaction, so two sales racing for the same slot serialise on the write
/// lock rather than minting the same reference.
async fn next_reference(
    tx: &mut sqlx::SqliteConnection,
    prefix: &str,
    now: Timestamp,
) -> Result<String, SaleServiceError> {
    let (year, month, day) = cairo_ymd_from_millis(now.as_millis());
    let day_key = format!("{year:04}{month:02}{day:02}");
    let prefix_and_date = if prefix.is_empty() {
        format!("{day_key}-")
    } else {
        format!("{prefix}-{day_key}-")
    };

    let sequence = sales_repo::next_sequence(tx, &prefix_and_date)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        + 1;
    if sequence > 9999 {
        return Err(SaleError::ReferenceConflict.into());
    }

    Ok(format_invoice_reference(prefix, year, month, day, sequence))
}

/// Translate a SQLite failure into a sale refusal, keeping `Busy` retryable.
///
/// A locked database is the one failure a caller may simply retry, so it is not
/// flattened into a generic storage error with the rest.
fn map_busy(error: sqlx::Error) -> SaleServiceError {
    if let sqlx::Error::Database(database_error) = &error {
        if database_error.code().as_deref() == Some("5") {
            return SaleServiceError::Sale(SaleError::Busy);
        }
        let message = database_error.message().to_ascii_lowercase();
        if message.contains("locked") || message.contains("busy") {
            return SaleServiceError::Sale(SaleError::Busy);
        }
    }
    SaleServiceError::Identity(DomainError::StorageUnavailable)
}

/// Attach an explicit customer link to a sale (`spec:178`, CUST-05).
///
/// Linking is one-time and seller-gated (both roles, invoice-time): a linked
/// sale keeps its relation, and a second link is refused rather than
/// rewriting history. Only live `sale` documents link; reversals mirror
/// their original. The named customer must exist and be live — checked here
/// by read-only existence, with all customer rules staying in the customer
/// slice (P4 authorizes this coupling).
pub async fn link_sale_customer(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    sale_id: &str,
    customer_id: &str,
) -> Result<(), SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let now = Timestamp::now();

    let mut tx = pool.begin().await.map_err(map_busy)?;
    let (kind, current) = sales_repo::link_state(&mut tx, sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(SaleError::NotFound)?;
    if kind != "sale" {
        return Err(SaleError::LinkNotAllowed.into());
    }
    if current.is_some() {
        return Err(SaleError::CustomerAlreadyLinked.into());
    }
    let live = customer_repo::find_by_id(&mut tx, customer_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(CustomerError::NotFound)?;
    if live.archived {
        return Err(CustomerError::IsArchived.into());
    }
    sales_repo::set_sale_customer(&mut tx, sale_id, customer_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    audit::append(
        &mut tx,
        session.user_id(),
        audit::event::SALE_CUSTOMER_LINKED,
        now,
        Some(
            serde_json::json!({ "sale_id": sale_id, "customer_id": customer_id })
                .to_string(),
        ),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

/// Keep a free-text customer name on an unlinked sale (`spec:178`).
///
/// Only sales with no explicit link take a snapshot: once linked, the
/// relation is the record and a typed name must not shadow it. The name is
/// validated with the customer slice's own rule; an empty name is refused.
pub async fn set_sale_customer_name(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    sale_id: &str,
    name: &str,
) -> Result<(), SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let (clean, _) = NewCustomer {
        name: name.to_string(),
        contact: None,
    }
    .cleaned()?;
    let now = Timestamp::now();

    let mut tx = pool.begin().await.map_err(map_busy)?;
    let (kind, current) = sales_repo::link_state(&mut tx, sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(SaleError::NotFound)?;
    if kind != "sale" {
        return Err(SaleError::LinkNotAllowed.into());
    }
    if current.is_some() {
        return Err(SaleError::CustomerAlreadyLinked.into());
    }
    sales_repo::set_sale_customer_snapshot(&mut tx, sale_id, &clean)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    audit::append(
        &mut tx,
        session.user_id(),
        audit::event::SALE_CUSTOMER_LINKED,
        now,
        Some(serde_json::json!({ "sale_id": sale_id, "snapshot": true }).to_string()),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Plan item 1.11 — Partial returns, exchanges, and damaged stock (`ADR-026`)
// ---------------------------------------------------------------------------

/// Result of recording a partial or full return (`ADR-026`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleReturnOutcome {
    pub return_id: String,
    pub return_sale_id: String,
    pub return_reference: String,
    pub original_sale_id: String,
    pub original_reference: String,
    pub refund_minor: i64,
    pub cost_returned_minor: i64,
    pub damaged_cost_minor: i64,
}

/// Result of recording an exchange (return + new sale in one atomic operation, `ADR-026`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleExchangeOutcome {
    pub return_outcome: SaleReturnOutcome,
    pub sale_outcome: SaleOutcome,
    /// `sale_outcome.total_minor - return_outcome.refund_minor`.
    /// Positive = customer pays difference; negative = customer receives difference; 0 = even exchange.
    pub net_difference_minor: i64,
}

/// Line view for inspecting an invoice before returning or exchanging (`ADR-026`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnableSaleLineView {
    pub line_id: String,
    pub line_no: i64,
    pub product_id: String,
    pub product_name: String,
    /// `quantity` / `serialized` / `one_off` as recorded on the line, so an
    /// exchange/edit screen can name a zero-cost quick service in the
    /// approval descriptor without guessing from the catalogue.
    pub disposition: String,
    pub quantity: i64,
    pub already_returned_qty: i64,
    pub remaining_qty: i64,
    pub unit_selling_price_minor: i64,
    pub discount_minor: i64,
    pub line_total_minor: i64,
    pub unit_cost_minor: Option<i64>,
    pub line_cost_minor: Option<i64>,
    pub warranty_start: Option<String>,
    pub warranty_end: Option<String>,
    pub unit_id: Option<String>,
    pub imei: Option<String>,
}

/// Payment view for inspecting an invoice before returning or exchanging (`ADR-026`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnableSalePaymentView {
    pub method: String,
    pub amount_minor: i64,
    pub reference: Option<String>,
    /// The wallet this payment landed in, named so the correction summary can
    /// show the actual refund movement (amount / method / wallet), not a guess.
    pub wallet_id: Option<String>,
    pub wallet_name: Option<String>,
    pub wallet_number: Option<String>,
    pub already_refunded_minor: i64,
    pub remaining_minor: i64,
}

/// Full inspection of a sale for the return/exchange modal (`ADR-026`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnableSaleInspection {
    pub sale_id: String,
    pub reference: String,
    pub occurred_at: i64,
    pub sold_by: String,
    pub customer_id: Option<String>,
    pub customer_name: Option<String>,
    pub customer_phone: Option<String>,
    pub total_minor: i64,
    pub discount_minor: i64,
    pub already_refunded_minor: i64,
    pub remaining_refundable_minor: i64,
    pub is_cancelled: bool,
    pub lines: Vec<ReturnableSaleLineView>,
    pub payments: Vec<ReturnableSalePaymentView>,
    pub returns: Vec<sales_repo::SaleReturnSummaryRow>,
}

struct PreparedReturnInTx {
    return_sale_id: String,
    return_reference: String,
    original_sale_id: String,
    original_reference: String,
    original_customer_id: Option<String>,
    refund_minor: i64,
    cost_returned_minor: i64,
    damaged_cost_minor: i64,
    returned_lines_count: usize,
}

#[allow(clippy::too_many_arguments)]
async fn execute_return_core_in_tx(
    tx: &mut sqlx::SqliteConnection,
    actor: &UserId,
    actor_is_manager: bool,
    approved_by: &UserId,
    original_sale_id: &str,
    return_lines: &[SaleReturnLineInput],
    clean_reason: &str,
    refund_payments: Option<&[SalePaymentInput]>,
    enabled_pay_methods: &str,
    prefix: &str,
    now: Timestamp,
) -> Result<PreparedReturnInTx, SaleServiceError> {
    if return_lines.is_empty() {
        return Err(SaleError::ReturnEmpty.into());
    }

    let original = sales_repo::find_sale(&mut *tx, original_sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(SaleError::NotFound)?;
    if original.kind != "sale" {
        return Err(SaleError::NotFound.into());
    }
    ensure_invoice_ownership(actor_is_manager, actor, &original.sold_by)?;
    if sales_repo::find_reversal_sale_id(&mut *tx, original_sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .is_some()
    {
        return Err(SaleError::AlreadyCancelled.into());
    }

    let orig_lines = sales_repo::list_lines(&mut *tx, original_sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if orig_lines.is_empty() {
        return Err(SaleError::ReversalInconsistent.into());
    }

    let (_, original_customer_id) = sales_repo::link_state(&mut *tx, original_sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(SaleError::NotFound)?;
    let orig_payments = sales_repo::list_sale_payments(&mut *tx, original_sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let mut orig_lines_net_subtotal_minor: i64 = 0;
    let mut already_returned_lines_net_minor: i64 = 0;
    let mut progress_by_line: std::collections::HashMap<String, sales_repo::LineReturnProgress> =
        std::collections::HashMap::with_capacity(orig_lines.len());

    for ol in &orig_lines {
        CostMethod::parse(&ol.cost_method).ok_or(SaleError::ReversalInconsistent)?;
        orig_lines_net_subtotal_minor = orig_lines_net_subtotal_minor
            .checked_add(ol.line_total_minor)
            .ok_or(CostError::Overflow)?;
        let prog = sales_repo::line_return_progress(&mut *tx, &ol.id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        already_returned_lines_net_minor = already_returned_lines_net_minor
            .checked_add(prog.returned_total_minor)
            .ok_or(CostError::Overflow)?;
        progress_by_line.insert(ol.id.clone(), prog);
    }

    struct PendingReturnLine {
        orig_line: SaleLineRecord,
        condition: ReturnCondition,
        quantity: i64,
        unit_selling_price_minor: i64,
        discount_minor: i64,
        line_total_minor: i64,
        unit_cost_minor: i64,
        line_cost_minor: i64,
    }

    let mut pending_return_lines: Vec<PendingReturnLine> = Vec::with_capacity(return_lines.len());
    let mut this_return_lines_net_minor: i64 = 0;
    let mut this_return_line_discounts_minor: i64 = 0;
    let mut cost_returned_minor: i64 = 0;
    let mut damaged_cost_minor: i64 = 0;

    for req in return_lines {
        let condition = ReturnCondition::parse(&req.condition)?;
        let orig_line = orig_lines
            .iter()
            .find(|l| l.id == req.sale_line_id)
            .ok_or(SaleError::ReturnLineNotFound)?
            .clone();

        // Bought back used after this sale (`0075`): the device in the shop
        // is the new ownership cycle, so returning the old line would
        // double-count it. Refuse before any write; other lines still return.
        if unit_repo::line_has_rebought_unit(&mut *tx, &orig_line.id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
        {
            return Err(SaleError::ReturnUnitRebought.into());
        }

        let prog = progress_by_line
            .get_mut(&orig_line.id)
            .ok_or(SaleError::ReturnLineNotFound)?;

        let calc = compute_partial_line_return(
            orig_line.quantity,
            orig_line.unit_selling_price_minor,
            orig_line.discount_minor,
            orig_line.unit_cost_minor,
            orig_line.line_cost_minor,
            prog.returned_qty,
            prog.returned_discount_minor,
            prog.returned_cost_minor,
            req.quantity,
        )?;

        prog.returned_qty = prog
            .returned_qty
            .checked_add(calc.quantity)
            .ok_or(CostError::Overflow)?;
        prog.returned_discount_minor = prog
            .returned_discount_minor
            .checked_add(calc.discount_minor)
            .ok_or(CostError::Overflow)?;
        prog.returned_total_minor = prog
            .returned_total_minor
            .checked_add(calc.line_total_minor)
            .ok_or(CostError::Overflow)?;
        prog.returned_cost_minor = prog
            .returned_cost_minor
            .checked_add(calc.line_cost_minor)
            .ok_or(CostError::Overflow)?;

        this_return_lines_net_minor = this_return_lines_net_minor
            .checked_add(calc.line_total_minor)
            .ok_or(CostError::Overflow)?;
        this_return_line_discounts_minor = this_return_line_discounts_minor
            .checked_add(calc.discount_minor)
            .ok_or(CostError::Overflow)?;

        match condition {
            ReturnCondition::Intact => {
                cost_returned_minor = cost_returned_minor
                    .checked_add(calc.line_cost_minor)
                    .ok_or(CostError::Overflow)?;
            }
            ReturnCondition::Damaged => {
                damaged_cost_minor = damaged_cost_minor
                    .checked_add(calc.line_cost_minor)
                    .ok_or(CostError::Overflow)?;
            }
        }

        pending_return_lines.push(PendingReturnLine {
            orig_line,
            condition,
            quantity: calc.quantity,
            unit_selling_price_minor: calc.unit_selling_price_minor,
            discount_minor: calc.discount_minor,
            line_total_minor: calc.line_total_minor,
            unit_cost_minor: calc.unit_cost_minor,
            line_cost_minor: calc.line_cost_minor,
        });
    }

    let already_refunded_total_minor = sales_repo::sum_refunded_for_sale(&mut *tx, original_sale_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let (refund_minor, inv_discount_share_minor) = compute_return_refund_minor(
        original.total_minor,
        original.surcharge_minor,
        orig_lines_net_subtotal_minor,
        already_returned_lines_net_minor,
        already_refunded_total_minor,
        this_return_lines_net_minor,
    );
    let total_return_discount_minor = this_return_line_discounts_minor
        .checked_add(inv_discount_share_minor)
        .ok_or(CostError::Overflow)?;

    // Existing unlinked positive reversals cannot be assigned to a specific
    // original row without inventing history. Refuse rather than reuse funds.
    if sales_repo::has_unallocated_refund_payments(&mut *tx, original_sale_id)
        .await.map_err(|_| DomainError::StorageUnavailable)? {
        return Err(SaleError::RefundSourceUnverifiable.into());
    }
    let mut available = Vec::with_capacity(orig_payments.len());
    for op in &orig_payments {
        let used = sales_repo::allocated_refund_for_payment(&mut *tx, &op.id)
            .await.map_err(|_| DomainError::StorageUnavailable)?;
        let remaining = op.amount_minor.checked_sub(used)
            .filter(|v| *v >= 0).ok_or(SaleError::RefundSourceUnverifiable)?;
        available.push(remaining);
    }
    // Custom sources remain supported only when each names a recorded original
    // source with sufficient unrefunded value. Multiple rows sharing a source
    // are consumed in original payment order, and every slice gets a link.
    let requested = match refund_payments {
        Some(custom) if !custom.is_empty() => Some(validate_sale_payments(
            custom, refund_minor, enabled_pay_methods, original_customer_id.is_some(),
        )?),
        _ => None,
    };
    let mut allocations: Vec<(usize, i64, Option<String>)> = Vec::new();
    if let Some(ref rows) = requested {
        for row in rows {
            let mut left = row.amount_minor;
            for (index, op) in orig_payments.iter().enumerate() {
                if op.method != row.method.as_str() || op.wallet_id != row.wallet_id { continue; }
                let take = left.min(available[index]);
                if take > 0 {
                    allocations.push((index, take, row.reference.clone()));
                    available[index] -= take;
                    left -= take;
                }
            }
            if left != 0 { return Err(SaleError::RefundSourceUnverifiable.into()); }
        }
    } else {
        let mut left = refund_minor;
        for (index, op) in orig_payments.iter().enumerate() {
            let take = left.min(available[index]);
            if take > 0 {
                allocations.push((index, take, op.reference.clone()));
                available[index] -= take;
                left -= take;
            }
        }
        if left != 0 { return Err(SaleError::RefundSourceUnverifiable.into()); }
    }
    // A non-null wallet on old payments may have been guessed by migration
    // 0030. Require explicit provenance for each electronic allocation.
    for (i, _, _) in &allocations {
        let p = &orig_payments[*i];
        if (p.method == "vf" || p.method == "instapay") &&
            !sales_repo::wallet_source_is_recorded(&mut *tx, &p.id).await.map_err(|_| DomainError::StorageUnavailable)? {
            return Err(SaleError::RefundSourceUnverifiable.into());
        }
    }

    let return_reference = next_reference(&mut *tx, prefix, now).await?;
    let return_sale_id = Uuid::now_v7().to_string();

    sales_repo::insert_sale(
        &mut *tx,
        &SaleRecord {
            id: return_sale_id.clone(),
            reference: return_reference.clone(),
            occurred_at: now.as_millis(),
            sold_by: actor.as_str().to_owned(),
            kind: "reversal".to_owned(),
            reverses_sale_id: Some(original_sale_id.to_owned()),
            total_minor: refund_minor,
            // Only intact cost is restored to sellable stock (`ADR-026` §3.3).
            cost_total_minor: cost_returned_minor,
            discount_minor: total_return_discount_minor,
            approved_by: Some(approved_by.as_str().to_owned()),
            // A partial return refunds the lines that came back; the surcharge was
            // for a service already performed, so it stays on the original invoice.
            surcharge_minor: 0,
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(ref cid) = original_customer_id {
        sales_repo::set_sale_customer(&mut *tx, &return_sale_id, cid)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let mut reversed_credit_minor: i64 = 0;
    if refund_minor == 0 {
        let original_payment = orig_payments.first().ok_or(SaleError::RefundSourceUnverifiable)?;
        if (original_payment.method == "vf" || original_payment.method == "instapay") &&
            !sales_repo::wallet_source_is_recorded(&mut *tx, &original_payment.id).await.map_err(|_| DomainError::StorageUnavailable)? {
            return Err(SaleError::RefundSourceUnverifiable.into());
        }
        sales_repo::insert_sale_payment(&mut *tx, &SalePaymentRecord {
            id: Uuid::now_v7().to_string(), sale_id: return_sale_id.clone(), payment_no: 1,
            method: original_payment.method.clone(), wallet_id: original_payment.wallet_id.clone(),
            amount_minor: 0, reference: original_payment.reference.clone(), occurred_at: now.as_millis(),
        }).await.map_err(|_| DomainError::StorageUnavailable)?;
    }
    for (idx, (original_index, amount_minor, reference)) in allocations.iter().enumerate() {
        let original_payment = &orig_payments[*original_index];
        let payment_id = Uuid::now_v7().to_string();
        sales_repo::insert_sale_payment(
            &mut *tx,
            &SalePaymentRecord {
                id: payment_id.clone(),
                sale_id: return_sale_id.clone(),
                payment_no: idx as i64 + 1,
                method: original_payment.method.clone(),
                wallet_id: original_payment.wallet_id.clone(),
                amount_minor: *amount_minor,
                reference: reference.clone(),
                occurred_at: now.as_millis(),
            },
        ).await.map_err(|_| DomainError::StorageUnavailable)?;
        sales_repo::insert_refund_payment_allocation(
            &mut *tx, &payment_id, &original_payment.id, *amount_minor,
        ).await.map_err(|_| DomainError::StorageUnavailable)?;
        if original_payment.method == "credit" {
            reversed_credit_minor = reversed_credit_minor.checked_add(*amount_minor)
                .ok_or(CostError::Overflow)?;
        }
    }

    if reversed_credit_minor > 0 {
        let cid = original_customer_id
            .as_deref()
            .ok_or(SaleError::CreditRequiresCustomer)?;
        customer_repo::insert_ledger_entry(
            &mut *tx,
            &CustomerLedgerEntry {
                id: Uuid::now_v7().to_string(),
                customer_id: cid.to_owned(),
                kind: "sale_reversal".to_owned(),
                amount_minor: -reversed_credit_minor,
                method: None,
                wallet_id: None,
                sale_id: Some(return_sale_id.clone()),
                note: Some(format!("مرتجع فاتورة {}", original.reference)),
                actor_id: *actor,
                occurred_at: now,
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    for (idx, item) in pending_return_lines.iter().enumerate() {
        let return_line_id = Uuid::now_v7().to_string();
        sales_repo::insert_return_sale_line(
            &mut *tx,
            &SaleLineRecord {
                id: return_line_id.clone(),
                sale_id: return_sale_id.clone(),
                line_no: idx as i64 + 1,
                product_id: item.orig_line.product_id.clone(),
                product_name: item.orig_line.product_name.clone(),
                disposition: item.orig_line.disposition.clone(),
                quantity: item.quantity,
                unit_selling_price_minor: item.unit_selling_price_minor,
                discount_minor: item.discount_minor,
                line_total_minor: item.line_total_minor,
                unit_cost_minor: Some(item.unit_cost_minor),
                line_cost_minor: item.line_cost_minor,
                department_id: item.orig_line.department_id.clone(),
                cost_method: item.orig_line.cost_method.clone(),
                warranty_start: item.orig_line.warranty_start.clone(),
                warranty_end: item.orig_line.warranty_end.clone(),
                unit_id: item.orig_line.unit_id.clone(),
            },
            &item.orig_line.id,
            item.condition.as_str(),
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

        // A quick part/service return reverses money and (intact) cost on the
        // documents, but nothing re-enters stock and no damaged-stock row is
        // made: there was never a balance to restore.
        if item.orig_line.disposition == Disposition::OneOff.as_str() {
            continue;
        }
        match item.condition {
            ReturnCondition::Intact => {
                inventory::collapse_legacy_in_tx(
                    &mut *tx,
                    actor,
                    &item.orig_line.product_id,
                    now,
                )
                .await?;

                sales_repo::insert_movement(
                    &mut *tx,
                    &MovementRecord {
                        id: Uuid::now_v7().to_string(),
                        product_id: item.orig_line.product_id.clone(),
                        kind: "sale_reversal".to_owned(),
                        quantity_delta: item.quantity,
                        unit_cost_minor: item.unit_cost_minor,
                        cost_delta_minor: item.line_cost_minor,
                        occurred_at: now.as_millis(),
                        actor_id: actor.as_str().to_owned(),
                        sale_id: Some(return_sale_id.clone()),
                        sale_line_id: Some(return_line_id.clone()),
                        fifo_layer_id: None,
                        fifo_received_at: None,
                        reverses_movement_id: None,
                        supplier_name: None,
                        receipt_kind: None,
                        document_id: None,
                        document_ref: None,
                        purchase_date: None,
                        note: None,
                        supplier_id: None,
                        purchase_invoice_id: None,
                    },
                )
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;

                let position = stock_repo::find_position(&mut *tx, &item.orig_line.product_id)
                    .await
                    .map_err(|_| DomainError::StorageUnavailable)?;
                let (current_qty, current_total) = match &position {
                    Some(pos) => (
                        pos.quantity,
                        pos.total_cost_minor
                            .ok_or(SaleError::ReversalInconsistent)?,
                    ),
                    None => (0, 0),
                };
                let qty_after = current_qty
                    .checked_add(item.quantity)
                    .ok_or(CostError::Overflow)?;
                let total_after = current_total
                    .checked_add(item.line_cost_minor)
                    .ok_or(CostError::Overflow)?;

                stock_repo::upsert_position(
                    &mut *tx,
                    &stock_repo::StockPosition {
                        product_id: item.orig_line.product_id.clone(),
                        quantity: qty_after,
                        total_cost_minor: Some(total_after),
                    },
                    actor,
                    now.as_millis(),
                )
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;

                unit_repo::restore_units_for_sale_line_partial(
                    &mut *tx,
                    &item.orig_line.id,
                    item.quantity,
                )
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
            }
            ReturnCondition::Damaged => {
                let retired_note = format!("مرتجع تالف: {clean_reason}");
                unit_repo::retire_units_for_damaged_return(
                    &mut *tx,
                    &item.orig_line.id,
                    item.quantity,
                    &retired_note,
                )
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;

                let damaged_id = Uuid::now_v7().to_string();
                sales_repo::insert_damaged_stock(
                    &mut *tx,
                    &sales_repo::DamagedStockRecord {
                        id: damaged_id.clone(),
                        product_id: item.orig_line.product_id.clone(),
                        sale_id: original_sale_id.to_owned(),
                        return_sale_id: return_sale_id.clone(),
                        sale_line_id: item.orig_line.id.clone(),
                        return_line_id: return_line_id.clone(),
                        unit_id: item.orig_line.unit_id.clone(),
                        quantity: item.quantity,
                        unit_cost_minor: item.unit_cost_minor,
                        total_cost_minor: item.line_cost_minor,
                        reason: clean_reason.to_owned(),
                        actor_id: actor.as_str().to_owned(),
                        approved_by: approved_by.as_str().to_owned(),
                        occurred_at: now.as_millis(),
                    },
                )
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;

                audit::append(
                    &mut *tx,
                    *actor,
                    audit::event::DAMAGED_STOCK_RECORDED,
                    now,
                    Some(
                        serde_json::json!({
                            "damaged_id": damaged_id,
                            "product_id": item.orig_line.product_id,
                            "quantity": item.quantity,
                            "total_cost_minor": item.line_cost_minor,
                            "return_reference": return_reference,
                            "approved_by": approved_by.as_str(),
                        })
                        .to_string(),
                    ),
                )
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
            }
        }
    }

    Ok(PreparedReturnInTx {
        return_sale_id,
        return_reference,
        original_sale_id: original_sale_id.to_owned(),
        original_reference: original.reference,
        original_customer_id,
        refund_minor,
        cost_returned_minor,
        damaged_cost_minor,
        returned_lines_count: pending_return_lines.len(),
    })
}

/// Record a partial or full return of invoice lines at their original line cost (`ADR-026`, `D7`).
///
/// Requires `Permission::Sell` and spends one owner PIN approval (`Sensitivity::Sensitive`)
/// inside the transaction. Intact items return to sellable stock (`stock_levels` + `stock_movements`),
/// whereas damaged items enter `damaged_stock` at original cost and never return to sellable stock.
pub async fn record_sale_return(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    original_sale_id: &str,
    return_lines: &[SaleReturnLineInput],
    reason: &str,
    refund_payments: Option<&[SalePaymentInput]>,
) -> Result<SaleReturnOutcome, SaleServiceError> {
    if return_lines.is_empty() {
        return Err(SaleError::ReturnEmpty.into());
    }
    let clean_reason = validate_return_reason(reason)?;

    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let now = Timestamp::now();
    let approval = session.require_sensitivity_for(
        &ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(original_sale_id),
        now,
    )?;
    let actor = session.user_id();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(map_busy)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
        .await?
        .ok_or(DomainError::OwnerApprovalRequired)?;

    let snapshot = settings_repo::load_snapshot(&mut *tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let appearance = settings_repo::load_appearance(&mut *tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let prefix = snapshot.invoice_prefix.clone();

    let prepared = execute_return_core_in_tx(
        &mut tx,
        &actor,
        session.is_manager_account(),
        &approved_by,
        original_sale_id,
        return_lines,
        &clean_reason,
        refund_payments,
        &appearance.pay_methods,
        &prefix,
        now,
    )
    .await?;

    let return_id = Uuid::now_v7().to_string();
    sales_repo::insert_sale_return(
        &mut *tx,
        &sales_repo::SaleReturnRecord {
            id: return_id.clone(),
            original_sale_id: prepared.original_sale_id.clone(),
            return_sale_id: prepared.return_sale_id.clone(),
            exchange_sale_id: None,
            refund_minor: prepared.refund_minor,
            cost_returned_minor: prepared.cost_returned_minor,
            damaged_cost_minor: prepared.damaged_cost_minor,
            reason: clean_reason,
            actor_id: actor.as_str().to_owned(),
            approved_by: approved_by.as_str().to_owned(),
            occurred_at: now.as_millis(),
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    audit::append(
        &mut tx,
        actor,
        audit::event::SALE_RETURNED,
        now,
        Some(
            serde_json::json!({
                "return_id": return_id,
                "return_reference": prepared.return_reference,
                "original_reference": prepared.original_reference,
                "refund_minor": prepared.refund_minor,
                "cost_returned_minor": prepared.cost_returned_minor,
                "damaged_cost_minor": prepared.damaged_cost_minor,
                "lines": prepared.returned_lines_count,
                "approved_by": approved_by.as_str(),
            })
            .to_string(),
        ),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit().await.map_err(map_busy)?;

    Ok(SaleReturnOutcome {
        return_id,
        return_sale_id: prepared.return_sale_id,
        return_reference: prepared.return_reference,
        original_sale_id: prepared.original_sale_id,
        original_reference: prepared.original_reference,
        refund_minor: prepared.refund_minor,
        cost_returned_minor: prepared.cost_returned_minor,
        damaged_cost_minor: prepared.damaged_cost_minor,
    })
}

/// Record an exchange (partial or full return + new replacement sale) inside a single
/// atomic transaction with one owner PIN approval (`ADR-026`, `PLAN.md` §10).
#[allow(clippy::too_many_arguments)]
pub async fn record_sale_exchange(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    original_sale_id: &str,
    return_lines: &[SaleReturnLineInput],
    reason: &str,
    refund_payments: Option<&[SalePaymentInput]>,
    new_lines: &[SaleLineWithUnitInput],
    new_line_discounts_minor: &[i64],
    new_invoice_discount_minor: i64,
    new_payments: Option<&[SalePaymentInput]>,
    customer_id: Option<&str>,
) -> Result<SaleExchangeOutcome, SaleServiceError> {
    record_sale_exchange_with_extras(
        pool,
        tokens,
        original_sale_id,
        return_lines,
        reason,
        refund_payments,
        new_lines,
        new_line_discounts_minor,
        &[],
        &[],
        new_invoice_discount_minor,
        0,
        new_payments,
        customer_id,
    )
    .await
}

/// The same exchange with a typed price per replacement line and a surcharge on
/// the replacement invoice (`0037`, edit-invoice 2026-11-09).
///
/// `new_line_price_overrides_minor` runs parallel to `new_lines`: `None` means
/// «the model's price», `Some(minor)` means «this piece goes for this much on the
/// corrected invoice». It carries the same authority as a one-time price in a
/// fresh sale — `Permission::ManageCatalog` — because it is the same act: changing
/// what a piece is charged without changing the model.
#[allow(clippy::too_many_arguments)]
pub async fn record_sale_exchange_with_extras(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    original_sale_id: &str,
    return_lines: &[SaleReturnLineInput],
    reason: &str,
    refund_payments: Option<&[SalePaymentInput]>,
    new_lines: &[SaleLineWithUnitInput],
    new_line_discounts_minor: &[i64],
    new_line_price_overrides_minor: &[Option<i64>],
    new_line_unit_costs_minor: &[Option<i64>],
    new_invoice_discount_minor: i64,
    new_surcharge_minor: i64,
    new_payments: Option<&[SalePaymentInput]>,
    customer_id: Option<&str>,
) -> Result<SaleExchangeOutcome, SaleServiceError> {
    if return_lines.is_empty() {
        return Err(SaleError::ReturnEmpty.into());
    }
    if new_lines.is_empty() {
        return Err(SaleError::Empty.into());
    }
    if new_line_discounts_minor.len() > new_lines.len() {
        return Err(SaleError::DiscountInvalid.into());
    }
    let clean_reason = validate_return_reason(reason)?;

    let provided_imeis: Vec<String> = new_lines
        .iter()
        .filter_map(|line| {
            line.imei
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .collect();
    if !provided_imeis.is_empty() {
        Imei::parse_batch(&provided_imeis)?;
    }

    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(map_busy)?;

    let snapshot = settings_repo::load_snapshot(&mut *tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let appearance = settings_repo::load_appearance(&mut *tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let prefix = snapshot.invoice_prefix.clone();

    // The exchange approval binds more than the original invoice when the
    // replacement itself carries sensitive money (ChatGPT review,
    // 2026-12-31): a quick part/service at zero cost (absent cost included)
    // and/or an over-limit discount. The plain descriptor named only the
    // original sale, so an approval granted for an ordinary exchange could
    // spend on one whose replacement quietly added a zero-cost service or a
    // large discount. Compute both amounts from the catalogue inside this
    // transaction — before the return writes anything and before the
    // approval is spent — and bind them exactly: amount = the zero-cost
    // total when present, otherwise the discount; target carries the
    // original id plus `seller_zero_cost_service:<minor>` and/or
    // `sale_discount:<minor>`. An ordinary exchange keeps the plain
    // descriptor it always had.
    let mut gate_gross_minor: i64 = 0;
    let mut gate_lines_net_minor: i64 = 0;
    let mut zero_cost_service_total_minor: i64 = 0;
    let mut has_zero_cost_service = false;
    for (line_idx, line) in new_lines.iter().enumerate() {
        if line.quantity <= 0 {
            return Err(SaleError::InvalidQuantity.into());
        }
        let id = Uuid::parse_str(&line.product_id).map_err(|_| SaleError::InvalidProductId)?;
        let product = product_repo::find_by_id(&mut *tx, ProductId::from_uuid(id))
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .ok_or(CatalogError::NoProductWithThisId)?;
        if product.status == ProductStatus::Archived {
            return Err(SaleError::ProductArchived.into());
        }
        if product.disposition == Disposition::Serialized {
            return Err(SaleError::DispositionNotSupported.into());
        }
        let typed_cost = typed_line_cost_minor(
            &session,
            product.disposition,
            new_line_unit_costs_minor.get(line_idx).copied().flatten(),
        )?;
        let unit_price_minor = match new_line_price_overrides_minor
            .get(line_idx)
            .copied()
            .flatten()
        {
            Some(typed) => {
                session.authorize(Permission::ManageCatalog)?;
                SalePrice::new_minor(typed)?.as_minor()
            }
            None => product
                .sale_price
                .ok_or(SaleError::PriceNotSet)?
                .as_minor(),
        };
        let gross_line_minor = unit_price_minor
            .checked_mul(line.quantity)
            .ok_or(CostError::Overflow)?;
        let line_discount_minor = new_line_discounts_minor.get(line_idx).copied().unwrap_or(0);
        let line_total_minor = validate_line_discount(gross_line_minor, line_discount_minor)?;
        gate_gross_minor = gate_gross_minor
            .checked_add(gross_line_minor)
            .ok_or(CostError::Overflow)?;
        gate_lines_net_minor = gate_lines_net_minor
            .checked_add(line_total_minor)
            .ok_or(CostError::Overflow)?;
        if product.disposition == Disposition::OneOff && typed_cost.unwrap_or(0) == 0 {
            has_zero_cost_service = true;
            zero_cost_service_total_minor = zero_cost_service_total_minor
                .checked_add(line_total_minor)
                .ok_or(CostError::Overflow)?;
        }
    }
    let gate_net_minor =
        validate_invoice_discount(gate_lines_net_minor, new_invoice_discount_minor)?;
    let gate_total_discount_minor = gate_gross_minor
        .checked_sub(gate_net_minor)
        .ok_or(CostError::Overflow)?;
    let discount_needs_approval = discount_exceeds_limit(
        gate_gross_minor,
        gate_total_discount_minor,
        appearance.discount_limit_pct_num(),
    );
    let approval_operation = if has_zero_cost_service || discount_needs_approval {
        let mut target = original_sale_id.to_string();
        if has_zero_cost_service {
            target.push_str(&format!(
                "|seller_zero_cost_service:{zero_cost_service_total_minor}"
            ));
        }
        if discount_needs_approval {
            target.push_str(&format!("|sale_discount:{gate_total_discount_minor}"));
        }
        ApprovalOperation::new(approval_kind::SALE_EXCHANGE)
            .with_target(target)
            .with_amount(if has_zero_cost_service {
                zero_cost_service_total_minor
            } else {
                gate_total_discount_minor
            })
    } else {
        ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(original_sale_id)
    };
    let approval = session.require_sensitivity_for(&approval_operation, now)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval)
        .await?
        .ok_or(DomainError::OwnerApprovalRequired)?;

    // Step 1: Execute the return first so any intact items are restored to stock
    // before the replacement sale consumes stock.
    let prepared = execute_return_core_in_tx(
        &mut tx,
        &actor,
        session.is_manager_account(),
        &approved_by,
        original_sale_id,
        return_lines,
        &clean_reason,
        refund_payments,
        &appearance.pay_methods,
        &prefix,
        now,
    )
    .await?;

    // Step 2: Execute the replacement sale in the same transaction.
    let effective_customer_id = customer_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| prepared.original_customer_id.clone());

    if let Some(ref cid) = effective_customer_id {
        let live = customer_repo::find_by_id(&mut *tx, cid)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .ok_or(CustomerError::NotFound)?;
        if live.archived {
            return Err(CustomerError::IsArchived.into());
        }
    }

    struct PendingExchangeLine {
        product_id: String,
        product_name: String,
        disposition: String,
        quantity: i64,
        unit_price_minor: i64,
        discount_minor: i64,
        line_total_minor: i64,
        unit_cost_minor: Option<i64>,
        line_cost_minor: i64,
        department_id: Option<String>,
        method: CostMethod,
        segments: Vec<inventory::ConsumedSegment>,
        warranty_start: Option<String>,
        warranty_end: Option<String>,
        unit_id: Option<String>,
        retired_unit_ids: Vec<String>,
    }

    let mut pending_new: Vec<PendingExchangeLine> = Vec::with_capacity(new_lines.len());
    let mut gross_subtotal_minor: i64 = 0;
    let mut lines_net_subtotal_minor: i64 = 0;
    let mut cost_total_minor: i64 = 0;

    for (line_idx, line) in new_lines.iter().enumerate() {
        if line.quantity <= 0 {
            return Err(SaleError::InvalidQuantity.into());
        }

        let (warranty_start, warranty_end) = match &line.warranty_start {
            Some(start) => (
                Some(start.as_str().to_owned()),
                start.checked_end(line.warranty_end.clone())?,
            ),
            None => (
                None,
                line.warranty_end.as_ref().map(|end| end.as_str().to_owned()),
            ),
        };

        let id = Uuid::parse_str(&line.product_id).map_err(|_| SaleError::InvalidProductId)?;
        let product = product_repo::find_by_id(&mut *tx, ProductId::from_uuid(id))
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .ok_or(CatalogError::NoProductWithThisId)?;

        if product.status == ProductStatus::Archived {
            return Err(SaleError::ProductArchived.into());
        }
        if product.disposition == Disposition::Serialized {
            return Err(SaleError::DispositionNotSupported.into());
        }
        let typed_cost = typed_line_cost_minor(
            &session,
            product.disposition,
            new_line_unit_costs_minor.get(line_idx).copied().flatten(),
        )?;

        let tracking = unit_repo::product_tracking(&mut *tx, &line.product_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .ok_or(CatalogError::NoProductWithThisId)?;

        let unit_price_minor = match new_line_price_overrides_minor
            .get(line_idx)
            .copied()
            .flatten()
        {
            Some(typed) => {
                session.authorize(Permission::ManageCatalog)?;
                SalePrice::new_minor(typed)?.as_minor()
            }
            None => product
                .sale_price
                .ok_or(SaleError::PriceNotSet)?
                .as_minor(),
        };
        let gross_line_minor = unit_price_minor
            .checked_mul(line.quantity)
            .ok_or(CostError::Overflow)?;
        let line_discount_minor = new_line_discounts_minor.get(line_idx).copied().unwrap_or(0);
        let line_total_minor = validate_line_discount(gross_line_minor, line_discount_minor)?;

        let raw_imei = line
            .imei
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (method, cost_removed_minor, segments, unit_id, retired_unit_ids) =
            if product.disposition == Disposition::OneOff {
                if raw_imei.is_some() {
                    return Err(UnitError::ProductNotSerialTracked.into());
                }
                let unit_cost = typed_cost.unwrap_or(0);
                let line_cost = unit_cost
                    .checked_mul(line.quantity)
                    .ok_or(CostError::Overflow)?;
                (
                    CostMethod::MovingAverage,
                    line_cost,
                    Vec::new(),
                    None,
                    Vec::new(),
                )
            } else if let Some(raw_imei) = raw_imei {
                if line.quantity != 1 {
                    return Err(UnitError::ImeiCountExceedsQuantity.into());
                }
                let unit_consumption = inventory::consume_unit_in_tx(
                    &mut tx,
                    &actor,
                    &line.product_id,
                    raw_imei,
                    now,
                )
                .await?;
                (
                    unit_consumption.method,
                    unit_consumption.cost_removed_minor,
                    unit_consumption.segments,
                    Some(unit_consumption.unit_id),
                    Vec::new(),
                )
            } else {
                if tracking.requires_imei(&appearance.imei_mode) {
                    return Err(UnitError::ImeiRequiredForAllUnits.into());
                }
                let removal = inventory::remove_in_tx(
                    &mut tx,
                    &actor,
                    &line.product_id,
                    line.quantity,
                    now,
                )
                .await?;
                (
                    removal.method,
                    removal.cost_removed_minor,
                    removal.segments,
                    None,
                    removal.retired_unit_ids,
                )
            };

        let unit_cost_minor = if product.disposition == Disposition::OneOff {
            Some(typed_cost.unwrap_or(0))
        } else {
            match segments.as_slice() {
                [single] => Some(single.unit_cost_minor),
                _ => None,
            }
        };

        gross_subtotal_minor = gross_subtotal_minor
            .checked_add(gross_line_minor)
            .ok_or(CostError::Overflow)?;
        lines_net_subtotal_minor = lines_net_subtotal_minor
            .checked_add(line_total_minor)
            .ok_or(CostError::Overflow)?;
        cost_total_minor = cost_total_minor
            .checked_add(cost_removed_minor)
            .ok_or(CostError::Overflow)?;

        pending_new.push(PendingExchangeLine {
            product_id: line.product_id.clone(),
            product_name: product.name.as_str().to_owned(),
            disposition: product.disposition.as_str().to_owned(),
            quantity: line.quantity,
            unit_price_minor,
            discount_minor: line_discount_minor,
            line_total_minor,
            unit_cost_minor,
            line_cost_minor: cost_removed_minor,
            department_id: product.department.as_ref().map(|d| d.as_str()),
            method,
            segments,
            warranty_start,
            warranty_end,
            unit_id,
            retired_unit_ids,
        });
    }

    let new_net_total_minor =
        validate_invoice_discount(lines_net_subtotal_minor, new_invoice_discount_minor)?;
    let new_surcharge_minor = validate_surcharge(new_surcharge_minor)?;
    let new_total_minor = new_net_total_minor
        .checked_add(new_surcharge_minor)
        .ok_or(CostError::Overflow)?;
    let new_total_discount_minor = gross_subtotal_minor
        .checked_sub(new_net_total_minor)
        .ok_or(CostError::Overflow)?;

    let default_cash = [SalePaymentInput {
        method: "cash".to_owned(),
        amount_minor: new_total_minor,
        reference: None,
        wallet_id: None,
    }];
    let validated_new_payments = validate_sale_payments(
        new_payments.unwrap_or(&default_cash),
        new_total_minor,
        &appearance.pay_methods,
        effective_customer_id.is_some(),
    )?;

    let new_reference = next_reference(&mut tx, &prefix, now).await?;
    let new_sale_id = Uuid::now_v7().to_string();

    sales_repo::insert_sale(
        &mut *tx,
        &SaleRecord {
            id: new_sale_id.clone(),
            reference: new_reference.clone(),
            occurred_at: now.as_millis(),
            sold_by: actor.as_str().to_owned(),
            kind: "sale".to_owned(),
            reverses_sale_id: None,
            total_minor: new_total_minor,
            cost_total_minor,
            discount_minor: new_total_discount_minor,
            approved_by: Some(approved_by.as_str().to_owned()),
            surcharge_minor: new_surcharge_minor,
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(ref cid) = effective_customer_id {
        sales_repo::set_sale_customer(&mut *tx, &new_sale_id, cid)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let mut credit_minor: i64 = 0;
    for (idx, p) in validated_new_payments.iter().enumerate() {
        // Resolved before the insert: `insert_sale_payment` borrows the connection for the
        // whole call, so the payee lookup cannot run inside its argument list.
        let payee_wallet_id = sale_payee_wallet_id(&mut *tx, p.method, p.wallet_id.as_deref())
            .await
            .map_err(|err| match err {
                SalePayeeError::Storage => SaleServiceError::from(DomainError::StorageUnavailable),
                SalePayeeError::NotEligible => SaleError::PaymentWalletInvalid.into(),
            })?;
        sales_repo::insert_sale_payment(
            &mut *tx,
            &SalePaymentRecord {
                id: Uuid::now_v7().to_string(),
                sale_id: new_sale_id.clone(),
                payment_no: idx as i64 + 1,
                method: p.method.as_str().to_owned(),
                wallet_id: payee_wallet_id,
                amount_minor: p.amount_minor,
                reference: p.reference.clone(),
                occurred_at: now.as_millis(),
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

        if p.method == PaymentMethod::Credit {
            credit_minor = credit_minor
                .checked_add(p.amount_minor)
                .ok_or(CostError::Overflow)?;
        }
    }

    if credit_minor > 0 {
        let cid = effective_customer_id
            .as_deref()
            .ok_or(SaleError::CreditRequiresCustomer)?;
        customer_repo::insert_ledger_entry(
            &mut *tx,
            &CustomerLedgerEntry {
                id: Uuid::now_v7().to_string(),
                customer_id: cid.to_owned(),
                kind: "credit_sale".to_owned(),
                amount_minor: credit_minor,
                method: None,
                wallet_id: None,
                sale_id: Some(new_sale_id.clone()),
                note: Some(format!("فاتورة استبدال {new_reference}")),
                actor_id: actor,
                occurred_at: now,
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    for (index, line) in pending_new.iter().enumerate() {
        let line_id = Uuid::now_v7().to_string();
        sales_repo::insert_sale_line(
            &mut *tx,
            &SaleLineRecord {
                id: line_id.clone(),
                sale_id: new_sale_id.clone(),
                line_no: index as i64 + 1,
                product_id: line.product_id.clone(),
                product_name: line.product_name.clone(),
                disposition: line.disposition.clone(),
                quantity: line.quantity,
                unit_selling_price_minor: line.unit_price_minor,
                discount_minor: line.discount_minor,
                line_total_minor: line.line_total_minor,
                unit_cost_minor: line.unit_cost_minor,
                line_cost_minor: line.line_cost_minor,
                department_id: line.department_id.clone(),
                cost_method: line.method.as_str().to_owned(),
                warranty_start: line.warranty_start.clone(),
                warranty_end: line.warranty_end.clone(),
                unit_id: line.unit_id.clone(),
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

        if let Some(ref uid) = line.unit_id {
            unit_repo::mark_sold(&mut *tx, uid, &line_id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
        }
        for uid in &line.retired_unit_ids {
            unit_repo::mark_retired_for_sale_line(
                &mut *tx,
                uid,
                &line_id,
                "untracked_sale_overflow",
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        }

        for segment in &line.segments {
            sales_repo::insert_movement(
                &mut *tx,
                &MovementRecord {
                    id: Uuid::now_v7().to_string(),
                    product_id: line.product_id.clone(),
                    kind: "sale".to_owned(),
                    quantity_delta: -segment.quantity,
                    unit_cost_minor: segment.unit_cost_minor,
                    cost_delta_minor: -segment.cost_minor,
                    occurred_at: now.as_millis(),
                    actor_id: actor.as_str().to_owned(),
                    sale_id: Some(new_sale_id.clone()),
                    sale_line_id: Some(line_id.clone()),
                    fifo_layer_id: segment.fifo_layer_id.clone(),
                    fifo_received_at: segment.fifo_received_at,
                    reverses_movement_id: None,
                    supplier_name: None,
                    receipt_kind: None,
                    document_id: None,
                    document_ref: None,
                    purchase_date: None,
                    note: None,
                    supplier_id: None,
                    purchase_invoice_id: None,
                },
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        }
    }

    // Step 3: Insert `sale_returns` linking `original_sale_id`, `return_sale_id`, and `exchange_sale_id`.
    let return_id = Uuid::now_v7().to_string();
    sales_repo::insert_sale_return(
        &mut *tx,
        &sales_repo::SaleReturnRecord {
            id: return_id.clone(),
            original_sale_id: prepared.original_sale_id.clone(),
            return_sale_id: prepared.return_sale_id.clone(),
            exchange_sale_id: Some(new_sale_id.clone()),
            refund_minor: prepared.refund_minor,
            cost_returned_minor: prepared.cost_returned_minor,
            damaged_cost_minor: prepared.damaged_cost_minor,
            reason: clean_reason,
            actor_id: actor.as_str().to_owned(),
            approved_by: approved_by.as_str().to_owned(),
            occurred_at: now.as_millis(),
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    let net_difference_minor = new_total_minor
        .checked_sub(prepared.refund_minor)
        .ok_or(CostError::Overflow)?;

    audit::append(
        &mut tx,
        actor,
        audit::event::SALE_EXCHANGED,
        now,
        Some(
            serde_json::json!({
                "return_id": return_id,
                "original_reference": prepared.original_reference,
                "return_reference": prepared.return_reference,
                "exchange_reference": new_reference,
                "refund_minor": prepared.refund_minor,
                "new_total_minor": new_total_minor,
                "net_difference_minor": net_difference_minor,
                "approved_by": approved_by.as_str(),
            })
            .to_string(),
        ),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit().await.map_err(map_busy)?;

    Ok(SaleExchangeOutcome {
        return_outcome: SaleReturnOutcome {
            return_id,
            return_sale_id: prepared.return_sale_id,
            return_reference: prepared.return_reference,
            original_sale_id: prepared.original_sale_id,
            original_reference: prepared.original_reference,
            refund_minor: prepared.refund_minor,
            cost_returned_minor: prepared.cost_returned_minor,
            damaged_cost_minor: prepared.damaged_cost_minor,
        },
        sale_outcome: SaleOutcome {
            sale_id: new_sale_id,
            reference: new_reference,
            total_minor: new_total_minor,
            cost_total_minor,
        },
        net_difference_minor,
    })
}

/// Inspect a sale document by id or reference for partial/full return or exchange (`ADR-026`).
pub async fn inspect_sale_for_return(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    sale_id_or_reference: &str,
) -> Result<ReturnableSaleInspection, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let can_see_cost = session.authorize(Permission::ViewCostAndProfit).is_ok()
        || session.is_manager_account();

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let sale = sales_repo::find_sale_by_id_or_reference(&mut conn, sale_id_or_reference)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(SaleError::NotFound)?;
    ensure_invoice_ownership(
        session.is_manager_account(),
        &session.user_id(),
        &sale.sold_by,
    )?;

    let is_cancelled = sales_repo::find_reversal_sale_id(&mut conn, &sale.id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .is_some();

    let (customer_id, customer_name, customer_phone) =
        sales_repo::sale_customer_info(&mut conn, &sale.id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

    let raw_lines = sales_repo::list_lines(&mut conn, &sale.id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let mut lines = Vec::with_capacity(raw_lines.len());
    for l in raw_lines {
        let prog = sales_repo::line_return_progress(&mut conn, &l.id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        let already_returned_qty = if is_cancelled {
            l.quantity
        } else {
            prog.returned_qty.min(l.quantity)
        };
        let remaining_qty = l.quantity.saturating_sub(already_returned_qty).max(0);
        let imei = match l.unit_id.as_deref() {
            Some(uid) => unit_repo::find_imei_by_unit_id(&mut conn, uid)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?,
            None => None,
        };
        lines.push(ReturnableSaleLineView {
            line_id: l.id,
            line_no: l.line_no,
            product_id: l.product_id,
            product_name: l.product_name,
            disposition: l.disposition,
            quantity: l.quantity,
            already_returned_qty,
            remaining_qty,
            unit_selling_price_minor: l.unit_selling_price_minor,
            discount_minor: l.discount_minor,
            line_total_minor: l.line_total_minor,
            unit_cost_minor: if can_see_cost { l.unit_cost_minor } else { None },
            line_cost_minor: if can_see_cost {
                Some(l.line_cost_minor)
            } else {
                None
            },
            warranty_start: l.warranty_start,
            warranty_end: l.warranty_end,
            unit_id: l.unit_id,
            imei,
        });
    }

    let raw_payments = sales_repo::list_sale_payments(&mut conn, &sale.id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if sales_repo::has_unallocated_refund_payments(&mut conn, &sale.id)
        .await.map_err(|_| DomainError::StorageUnavailable)? {
        return Err(SaleError::RefundSourceUnverifiable.into());
    }
    let mut payments = Vec::with_capacity(raw_payments.len());
    for p in raw_payments {
        let used = sales_repo::allocated_refund_for_payment(&mut conn, &p.id)
            .await.map_err(|_| DomainError::StorageUnavailable)?;
        let remaining_minor = p.amount_minor.checked_sub(used)
            .filter(|v| *v >= 0).ok_or(SaleError::RefundSourceUnverifiable)?;
        let wallet = match p.wallet_id.as_deref() {
            Some(wallet_id) => wallet_repo::find_wallet_by_id(&mut conn, wallet_id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?,
            None => None,
        };
        payments.push(ReturnableSalePaymentView {
            method: p.method,
            amount_minor: p.amount_minor,
            reference: p.reference,
            wallet_id: p.wallet_id,
            wallet_name: wallet.as_ref().map(|w| w.name.as_str().to_owned()),
            wallet_number: wallet.as_ref().map(|w| w.number.clone()),
            already_refunded_minor: used,
            remaining_minor,
        });
    }

    let returns = sales_repo::list_sale_returns_for_sale(&mut conn, &sale.id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let already_refunded_minor = if is_cancelled {
        sale.total_minor
    } else {
        sales_repo::sum_refunded_for_sale(&mut conn, &sale.id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .min(sale.total_minor)
    };
    let remaining_refundable_minor = sale
        .total_minor
        .saturating_sub(already_refunded_minor)
        .max(0);

    Ok(ReturnableSaleInspection {
        sale_id: sale.id,
        reference: sale.reference,
        occurred_at: sale.occurred_at,
        sold_by: sale.sold_by,
        customer_id,
        customer_name,
        customer_phone,
        total_minor: sale.total_minor,
        discount_minor: sale.discount_minor,
        already_refunded_minor,
        remaining_refundable_minor,
        is_cancelled,
        lines,
        payments,
        returns,
    })
}

/// List recent sales matching an optional search query for the POS return/exchange modal (`ADR-026`).
pub async fn list_recent_sales_for_return(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    query: Option<&str>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<sales_repo::ReturnableSaleSummaryRow>, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let bounded = limit.unwrap_or(25).clamp(1, 100);
    let bounded_offset = offset.unwrap_or(0).min(1_000_000);
    // A seller's correction list holds only their own invoices; a manager's
    // holds the whole shop's (same boundary as `list_sales_history`).
    let only_seller = if session.is_manager_account() {
        None
    } else {
        Some(session.user_id().as_str().to_owned())
    };
    sales_repo::list_recent_sales_for_return(
        &mut conn,
        query,
        bounded,
        bounded_offset,
        only_seller.as_deref(),
    )
        .await
        .map_err(|_| DomainError::StorageUnavailable.into())
}

/// List rows in the damaged stock bucket (`damaged_stock`, «مخزون تالف», `ADR-026`).
///
/// Cost fields are zeroed for non-manager sessions so wholesale costs are never exposed
/// to sellers.
pub async fn list_damaged_stock(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    limit: Option<u32>,
) -> Result<Vec<sales_repo::DamagedStockViewRow>, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let can_see_cost = session.authorize(Permission::ViewCostAndProfit).is_ok()
        || session.is_manager_account();

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let bounded = limit.unwrap_or(100).clamp(1, 500);
    let mut rows = sales_repo::list_damaged_stock(&mut conn, bounded)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if !can_see_cost {
        for r in &mut rows {
            r.unit_cost_minor = 0;
            r.total_cost_minor = 0;
        }
    }

    Ok(rows)
}

/// List sales history for the Sales screen (`شاشة المبيعات`, Plan item 1.14, `ADR-029`).
///
/// - A manager (`Role::Manager`) sees all shop sales with full cost and profit.
/// - A seller (`Role::Sales`) sees only their own sales (`sold_by = session.user_id`),
///   and cost/profit fields are redacted unless `Permission::ViewCostAndProfit` is held.
pub async fn list_sales_history(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    limit: Option<u32>,
) -> Result<Vec<sales_repo::SaleHistoryRow>, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let is_manager = session.is_manager_account();
    let can_see_cost = session.authorize(Permission::ViewCostAndProfit).is_ok() || is_manager;
    let only_seller = if is_manager {
        None
    } else {
        Some(session.user_id().as_str())
    };

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let bounded = limit.unwrap_or(500).clamp(1, 25_000);
    let mut rows = sales_repo::list_sales_history(&mut conn, only_seller.as_deref(), bounded)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if !can_see_cost {
        for r in &mut rows {
            r.cost_total_minor = None;
            r.profit_minor = None;
            for l in &mut r.lines {
                l.unit_cost_minor = None;
                l.line_cost_minor = None;
                l.line_profit_minor = None;
            }
        }
    }

    Ok(rows)
}

/// Shop-wide raw event components, never a net-profit report. Only managers
/// may access shop-wide sales history; the same boundary applies here.
pub async fn financial_event_totals(
    pool: &SqlitePool, tokens: &dyn SecureTokenStore, from_ms: i64, to_ms_exclusive: i64,
) -> Result<sales_repo::FinancialEventTotals, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    session.require_manager_account()?;
    if from_ms >= to_ms_exclusive {
        return Err(SaleServiceError::InvalidReportPeriod);
    }
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    sales_repo::financial_event_totals(&mut conn, from_ms, to_ms_exclusive)
        .await.map_err(|_| DomainError::StorageUnavailable.into())
}

/// Manager-only, event-dated document, line, and payment rows for reports.
pub async fn financial_event_details(
    pool: &SqlitePool, tokens: &dyn SecureTokenStore, from_ms: i64, to_ms_exclusive: i64,
) -> Result<Vec<sales_repo::FinancialEventDetail>, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    session.require_manager_account()?;
    if from_ms >= to_ms_exclusive {
        return Err(SaleServiceError::InvalidReportPeriod);
    }
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    sales_repo::financial_event_details(&mut conn, from_ms, to_ms_exclusive)
        .await.map_err(|_| DomainError::StorageUnavailable.into())
}

/// Managers may inspect historical electronic payments and prior review events.
/// A recorded wallet without evidence is deliberately not treated as proven.
pub async fn wallet_review_cases(pool: &SqlitePool, tokens: &dyn SecureTokenStore, sale_id: &str) -> Result<Vec<sales_repo::WalletReviewCase>, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.require_manager_account()?;
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    sales_repo::wallet_review_cases(&mut conn, sale_id).await.map_err(|_| DomainError::StorageUnavailable.into())
}

/// Append a confirmation or compensating revocation, with evidence and actor.
/// A request id may be replayed only with an identical payload by the same actor.
pub async fn review_historical_wallet(
    pool: &SqlitePool, tokens: &dyn SecureTokenStore, payment_id: &str, wallet_id: &str,
    action: &str, reason: &str, evidence: &str, request_id: &str,
) -> Result<(), SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.require_manager_account()?;
    let reason = reason.trim();
    let evidence = evidence.trim();
    let request_id = request_id.trim();
    if !matches!(action, "confirm" | "revoke") || payment_id.trim().is_empty() || wallet_id.trim().is_empty()
        || reason.is_empty() || reason.chars().count() > 300 || evidence.is_empty() || evidence.chars().count() > 1000
        || request_id.is_empty() || request_id.chars().count() > 120 {
        return Err(SaleError::RefundSourceUnverifiable.into());
    }
    let actor = session.user_id();
    let now = Timestamp::now();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(map_busy)?;
    match sales_repo::wallet_review_request_matches(&mut tx, request_id, payment_id, wallet_id, action, reason, evidence, &actor.as_str()).await.map_err(|_| DomainError::StorageUnavailable)? {
        Some(true) => return Ok(()),
        Some(false) => return Err(SaleError::RefundSourceUnverifiable.into()),
        None => {}
    }
    sales_repo::append_wallet_review(&mut tx, payment_id, wallet_id, action, reason, evidence, &actor.as_str(), now.as_millis(), request_id).await
        .map_err(|error| match error {
            sqlx::Error::Database(ref db) if db.code().and_then(|c| c.parse::<i32>().ok()).is_some_and(|code| code & 255 == 19) => SaleServiceError::from(SaleError::RefundSourceUnverifiable),
            other => map_busy(other),
        })?;
    audit::append(&mut tx, actor, audit::event::SALE_WALLET_REVIEWED, now,
        Some(serde_json::json!({"payment_id": payment_id, "wallet_id": wallet_id, "action": action, "request_id": request_id}).to_string()))
        .await.map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

/// Full immutable review history, available only to the shop owner.
pub async fn wallet_review_history(pool: &SqlitePool, tokens: &dyn SecureTokenStore, payment_id: &str) -> Result<Vec<sales_repo::WalletReviewEvent>, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.require_manager_account()?;
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    sales_repo::wallet_review_history(&mut conn, payment_id).await.map_err(|_| DomainError::StorageUnavailable.into())
}


#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefundRepairCase {
    pub payments: Vec<sales_repo::RefundAllocationRepairPayment>,
    pub repairs: Vec<sales_repo::RefundAllocationRepairEvent>,
    pub unresolved: bool,
}

/// Evidence and capacity inspection is restricted to managers. An incomplete
/// reversal remains unresolved even when one wallet has been reviewed.
pub async fn refund_repair_case(pool: &SqlitePool, tokens: &dyn SecureTokenStore, sale_id: &str) -> Result<RefundRepairCase, SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.require_manager_account()?;
    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    let payments = sales_repo::refund_repair_payments(&mut tx, sale_id).await.map_err(|_| DomainError::StorageUnavailable)?;
    let repairs = sales_repo::refund_repair_history(&mut tx, sale_id).await.map_err(|_| DomainError::StorageUnavailable)?;
    let unresolved = sales_repo::has_unallocated_refund_payments(&mut tx, sale_id).await.map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;
    Ok(RefundRepairCase { payments, repairs, unresolved })
}

/// An evidence-backed link never moves funds. Serializing the capacity check,
/// repair and audit ensures a retry or concurrent manager cannot overallocate.
pub async fn repair_refund_allocation(pool: &SqlitePool, tokens: &dyn SecureTokenStore, reversal: &str, original: &str, amount: i64, reason: &str, evidence: &str, request_id: &str) -> Result<(), SaleServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.require_manager_account()?;
    let reason = reason.trim(); let evidence = evidence.trim(); let request_id = request_id.trim();
    if reversal.trim().is_empty() || original.trim().is_empty() || amount <= 0 || reason.is_empty() || reason.chars().count()>300 || evidence.is_empty() || evidence.chars().count()>1000 || request_id.is_empty() || request_id.chars().count()>120 { return Err(SaleError::RefundSourceUnverifiable.into()); }
    let actor = session.user_id(); let now = Timestamp::now();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(map_busy)?;
    match sales_repo::refund_repair_request_matches(&mut tx, request_id, reversal, original, amount, reason, evidence, &actor.as_str()).await.map_err(|_| DomainError::StorageUnavailable)? {
        Some(true) => return Ok(()), Some(false) => return Err(SaleError::RefundSourceUnverifiable.into()), None => {}
    }
    sales_repo::append_refund_repair(&mut tx, request_id, reversal, original, amount, reason, evidence, &actor.as_str(), now.as_millis()).await.map_err(|error| match error {
        sqlx::Error::Database(ref db) if db.code().and_then(|c| c.parse::<i32>().ok()).is_some_and(|code| code & 255 == 19) => SaleServiceError::from(SaleError::RefundSourceUnverifiable), other => map_busy(other),
    })?;
    audit::append(&mut tx, actor, audit::event::REFUND_ALLOCATION_REPAIRED, now, Some(serde_json::json!({"request_id":request_id,"reversal_payment_id":reversal,"original_payment_id":original,"amount_minor":amount}).to_string())).await.map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}
