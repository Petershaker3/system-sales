//! Stock and costing use cases: `receive`, `remove`, `position`.
//!
//! # One costing method for stock counted by quantity
//!
//! Every quantity product is costed by **moving average** (`ADR-016` #7, plan
//! item 1.3). The authority is `stock_levels.total_cost_minor`; the ceiling
//! rounding, the `i128` intermediates and the per-line cost snapshot of
//! `ADR-013` all stay. Units tracked one by one by IMEI carry their own actual
//! cost and arrive with plan item 1.4.
//!
//! # FIFO is retired, its data is not rewritten up front
//!
//! FIFO and switching the method per department were removed from the
//! services and the screens. Migrations are never edited, so a database written
//! before this change can still hold FIFO rows: `fifo_layers` with a `NULL`
//! total on the position. Such a position is **collapsed on first touch** —
//! inside the transaction of the receipt, removal, sale or reversal that touches
//! it, attributed to that operator and audited as `cost_layers_collapsed`. The
//! layers' summed cost becomes the moving-average total, so what the stock is
//! worth does not change. A read never writes: `position` reports the summed
//! total without collapsing anything.
//!
//! A position that contradicts itself — layers *and* a total, layers that do
//! not add up to the quantity on hand, or units on hand with no cost at all —
//! is refused, never repaired: quietly picking one side would pick a cost.
//!
//! `departments.cost_method` and the `default_cost_method` setting are no
//! longer read by costing. The columns stay because applied migrations are
//! never changed.
//!
//! # Authorization
//!
//! `Permission::ManageInventory` for every operation, and never more than the
//! operation needs. Inventory is money rather than identity, so it is not
//! `ManageCatalog`; and it is deliberately *not* a blanket re-authenticated
//! permission, because receiving a carton is routine while opening a balance
//! declares what the shop is worth. The fourth axis is applied per operation
//! through [`Sensitivity`]:
//!
//! - receiving a delivery — `Routine`
//! - declaring an opening balance — `Sensitive`

use std::fmt;

use sqlx::SqlitePool;

use crate::data::repositories::catalog::brand as brand_repo;
use crate::data::repositories::catalog::product as product_repo;
use crate::data::repositories::identity::audit;
use crate::data::repositories::inventory::stock as repo;
use crate::data::repositories::inventory::supplier as supplier_repo;
use crate::data::repositories::inventory::unit::{self as unit_repo, UnitRecord};
use crate::data::repositories::sales::{self as sales_repo, MovementRecord};
use crate::data::repositories::settings::app_settings as settings_repo;
use crate::data::repositories::shortage as shortage_repo;
use crate::domain::catalog::{BrandId, CatalogError, DeviceType, Disposition, ProductId};
use crate::domain::costing::fifo::{FifoLayer, FifoPosition};
use crate::domain::costing::moving_average::AveragePosition;
use crate::domain::costing::CostError;
use crate::domain::identity::{
    approval_kind, ApprovalOperation, DomainError, OwnerApproval, Permission, Sensitivity,
    Session, Timestamp, UserId,
};
use crate::domain::organisation::{CostMethod, DepartmentError, DepartmentId};
use crate::domain::supplier::{SupplierError, SupplierName};
use crate::domain::unit::{
    is_damaged_retired, validate_optional_bounded, Imei, ReceiptKind, UnitError,
    UNIT_COLOR_MAX_CHARS,
};
use crate::services::catalog::brands::BrandServiceError;
use crate::services::catalog::phone as phone_use_cases;
use crate::services::catalog::product as catalog_product;
use crate::services::identity::secure_store::SecureTokenStore;
use crate::services::identity::approval as approval_service;
use crate::services::identity::session as identity_session;

/// The costing method of every product counted by quantity (`ADR-016` #7).
///
/// Recorded on each sale line as its cost snapshot, so a report can tell these
/// lines from the ones a pre-1.3 database sold under FIFO.
pub(crate) const QUANTITY_COST_METHOD: CostMethod = CostMethod::MovingAverage;

/// No product matches the id a caller named.
///
/// Its own variant rather than a collapsed generic failure, matching
/// `NoProductWithThisId` in the catalogue: a missing product and a forbidden
/// action send an operator to different places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StockError {
    /// No product carries this id.
    ProductNotFound,
    /// The stored position contradicts itself.
    ///
    /// Raised rather than repaired: legacy layers beside a moving-average total,
    /// layers that do not add up to the quantity on hand, or units on hand with
    /// no cost at all. Each means something wrote outside this module, and
    /// quietly picking one side would pick a cost.
    CostAuthorityConflict {
        /// The product whose position is inconsistent.
        product_id: String,
    },
    /// A costing refusal from the arithmetic itself.
    Cost(CostError),
    /// A delivery document arrived with no lines (`0035`).
    ReceiptEmpty,
    /// A delivery line names neither an existing product nor a new one, or names
    /// both (`0035`).
    ReceiptLineEmpty,
    /// A line asked for zero or a negative number of pieces (`0035`).
    ReceiptQuantityInvalid,
    /// The supplier's invoice reference is blank or longer than the column allows.
    ReceiptReferenceInvalid,
    /// The purchase day is not a real `YYYY-MM-DD` calendar day.
    ReceiptDateInvalid,
    /// The delivery note is blank or longer than the column allows.
    ReceiptNoteInvalid,
    /// A stock-count adjustment reason is longer than the movement ledger allows.
    AdjustmentReasonInvalid,
    /// A stock count found surplus units without a positive cost to value them.
    CountUnitCostRequired,
    /// The live balance moved after counting started (a sale or receipt
    /// during the count), so approving the counted figure would book that
    /// movement as a false shortage/surplus. The whole approval is refused
    /// and nothing is written; the operator recounts the named products.
    CountChangedDuringCount {
        /// Names of the products whose balance changed since the count began.
        product_names: Vec<String>,
    },
    /// The manual counted quantity contradicts the missing IMEI units:
    /// counted more than can be on the shelf while those registered devices
    /// are missing (counted 9 of 10 with 5 registered unscanned). The old
    /// settlement silently clamped to `on_hand - missing`, recording a
    /// different shortage than the summary showed. Refused whole, before
    /// the owner approval is spent, until the operator scans/marks the
    /// devices or corrects the manual count.
    CountManualImeiConflict {
        /// Names of the conflicting products.
        product_names: Vec<String>,
    },
    /// Every piece on the shelf already carries a serial number, so registering
    /// one more would claim a device the shop does not have (`0035`).
    NoUntrackedPieces,
    /// No merchant on the quick list carries this id (`0060`).
    SupplierNotFound,
    /// A delivery named a merchant by id and by a different typed name, so
    /// which merchant it came from is genuinely ambiguous (`0060`).
    SupplierConflict,
    /// A merchant's phone or note is longer than the column allows (`0060`).
    SupplierContactInvalid,
    /// What was paid against a purchase invoice is negative, more than the
    /// invoice total, or anything at all on opening stock (`0060`).
    PurchasePaidInvalid,
    /// No purchase invoice carries this id (`0061`).
    PurchaseInvoiceNotFound,
    /// Same merchant + same supplier invoice number already received: the
    /// same paper invoice must never land in stock twice, however new the
    /// draft/request id presenting it is.
    DuplicateSupplierInvoice,
}

impl StockError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ProductNotFound => "STOCK_PRODUCT_NOT_FOUND",
            Self::CostAuthorityConflict { .. } => "STOCK_COST_AUTHORITY_CONFLICT",
            Self::Cost(error) => error.code(),
            Self::ReceiptEmpty => "RECEIPT_EMPTY",
            Self::ReceiptLineEmpty => "RECEIPT_LINE_EMPTY",
            Self::ReceiptQuantityInvalid => "RECEIPT_QUANTITY_INVALID",
            Self::ReceiptReferenceInvalid => "RECEIPT_REFERENCE_INVALID",
            Self::ReceiptDateInvalid => "RECEIPT_DATE_INVALID",
            Self::ReceiptNoteInvalid => "RECEIPT_NOTE_INVALID",
            Self::AdjustmentReasonInvalid => "STOCK_ADJUSTMENT_REASON_INVALID",
            Self::CountUnitCostRequired => "STOCK_COUNT_UNIT_COST_REQUIRED",
            Self::CountChangedDuringCount { .. } => "STOCK_COUNT_CHANGED_DURING_COUNT",
            Self::CountManualImeiConflict { .. } => "STOCK_COUNT_MANUAL_IMEI_CONFLICT",
            Self::NoUntrackedPieces => "RECEIPT_NO_UNTRACKED_PIECES",
            Self::SupplierNotFound => "SUPPLIER_NOT_FOUND",
            Self::SupplierConflict => "SUPPLIER_CONFLICT",
            Self::SupplierContactInvalid => "SUPPLIER_CONTACT_INVALID",
            Self::PurchasePaidInvalid => "PURCHASE_PAID_INVALID",
            Self::PurchaseInvoiceNotFound => "PURCHASE_INVOICE_NOT_FOUND",
            Self::DuplicateSupplierInvoice => "PURCHASE_INVOICE_DUPLICATE",
        }
    }
}

impl fmt::Display for StockError {
    /// Developer-facing only; the operator reads the Arabic message the frontend
    /// holds, indexed by `code()`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProductNotFound => write!(f, "no product with this id"),
            Self::CostAuthorityConflict { product_id } => write!(
                f,
                "product {product_id} stores a stock position that contradicts itself"
            ),
            Self::Cost(error) => write!(f, "{error}"),
            Self::ReceiptEmpty => write!(f, "a delivery document needs at least one line"),
            Self::ReceiptLineEmpty => {
                write!(f, "a delivery line names neither an existing product nor a new one")
            }
            Self::ReceiptQuantityInvalid => write!(f, "a delivery line must hold at least 1 piece"),
            Self::ReceiptReferenceInvalid => write!(f, "the supplier reference is not valid"),
            Self::ReceiptDateInvalid => write!(f, "the purchase day is not a calendar day"),
            Self::ReceiptNoteInvalid => write!(f, "the delivery note is not valid"),
            Self::AdjustmentReasonInvalid => write!(f, "the stock adjustment reason is not valid"),
            Self::CountUnitCostRequired => {
                write!(f, "a positive unit cost is required for a surplus on zero stock")
            }
            Self::CountChangedDuringCount { product_names } => write!(
                f,
                "stock changed during the count for: {}",
                product_names.join(", ")
            ),
            Self::CountManualImeiConflict { product_names } => write!(
                f,
                "manual count conflicts with missing IMEI units for: {}",
                product_names.join(", ")
            ),
            Self::NoUntrackedPieces => {
                write!(f, "every piece on hand already carries a serial number")
            }
            Self::SupplierNotFound => write!(f, "no supplier with this id"),
            Self::SupplierConflict => {
                write!(f, "the supplier id and the typed supplier name disagree")
            }
            Self::SupplierContactInvalid => {
                write!(f, "the supplier phone or note is not valid")
            }
            Self::PurchasePaidInvalid => {
                write!(f, "the amount paid against the purchase invoice is not valid")
            }
            Self::PurchaseInvoiceNotFound => {
                write!(f, "no purchase invoice with this id")
            }
            Self::DuplicateSupplierInvoice => {
                write!(f, "this supplier invoice number was already received from this merchant")
            }
        }
    }
}

impl std::error::Error for StockError {}

impl From<CostError> for StockError {
    fn from(error: CostError) -> Self {
        Self::Cost(error)
    }
}

/// Everything this service can refuse.
///
/// Two vocabularies kept apart on purpose, exactly as `DepartmentServiceError`
/// does: identity refusals (no session, no permission, stale approval) and
/// stock refusals (no such product, contradictory position, bad arithmetic).
#[derive(Debug)]
pub enum StockServiceError {
    Identity(DomainError),
    Stock(StockError),
    Department(DepartmentError),
    Unit(UnitError),
    /// A product the receiving document had to create was refused by the
    /// catalogue (`0035`), so the whole delivery is refused with it.
    Catalog(CatalogError),
    /// The same for a phone model: its company, type or duplicate check failed.
    Brand(BrandServiceError),
    /// A merchant name the domain refused (`0060`).
    Supplier(SupplierError),
}

impl From<DomainError> for StockServiceError {
    fn from(error: DomainError) -> Self {
        Self::Identity(error)
    }
}

impl From<StockError> for StockServiceError {
    fn from(error: StockError) -> Self {
        Self::Stock(error)
    }
}

impl From<CostError> for StockServiceError {
    fn from(error: CostError) -> Self {
        Self::Stock(StockError::Cost(error))
    }
}

impl From<DepartmentError> for StockServiceError {
    fn from(error: DepartmentError) -> Self {
        Self::Department(error)
    }
}

impl From<UnitError> for StockServiceError {
    fn from(error: UnitError) -> Self {
        Self::Unit(error)
    }
}

impl From<CatalogError> for StockServiceError {
    fn from(error: CatalogError) -> Self {
        Self::Catalog(error)
    }
}

impl From<SupplierError> for StockServiceError {
    fn from(error: SupplierError) -> Self {
        Self::Supplier(error)
    }
}

impl From<BrandServiceError> for StockServiceError {
    fn from(error: BrandServiceError) -> Self {
        Self::Brand(error)
    }
}

impl StockServiceError {
    /// Extra operator-facing detail that a bare code cannot carry — today
    /// only the names of the products that changed during a stock count, so
    /// the screen can say exactly what to recount.
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Stock(StockError::CountChangedDuringCount { product_names })
            | Self::Stock(StockError::CountManualImeiConflict { product_names }) => {
                Some(product_names.join("، "))
            }
            _ => None,
        }
    }

    /// Delegates to whichever domain enum produced it, so no code is invented at
    /// this layer and the drift guard keeps covering every table.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Identity(error) => error.code(),
            Self::Stock(error) => error.code(),
            Self::Department(error) => error.code(),
            Self::Unit(error) => error.code(),
            Self::Catalog(error) => error.code(),
            Self::Brand(error) => error.code(),
            Self::Supplier(error) => error.code(),
        }
    }
}

impl fmt::Display for StockServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity(error) => write!(f, "{error}"),
            Self::Stock(error) => write!(f, "{error}"),
            Self::Department(error) => write!(f, "{error}"),
            Self::Unit(error) => write!(f, "{error}"),
            Self::Catalog(error) => write!(f, "{error}"),
            Self::Brand(error) => write!(f, "{error}"),
            Self::Supplier(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for StockServiceError {}

/// What one stock operation changed, reported back rather than logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOutcome {
    /// Units on hand afterwards.
    pub quantity: i64,
    /// Cost removed by this operation, in piastres. Zero for a receipt.
    ///
    /// Integer piastres because that is what `ADR-010` stores and what
    /// `ADR-013` returns; the ceiling happens inside the arithmetic, never here.
    pub cost_minor: i64,
}

/// Resolve the session, require inventory management, then apply the operation's
/// own sensitivity — returning the owner approval a sensitive operation will
/// spend, or `None` for routine work.
///
/// The order matters and is the same one every other service uses: role and
/// permission first, so a session that may not touch inventory is refused
/// before anything asks whether it holds the owner's approval.
async fn authorize(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    operation: Option<ApprovalOperation>,
) -> Result<(Session, Option<OwnerApproval>), StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let approval = match &operation {
        Some(operation) => session.require_sensitivity_for(operation, Timestamp::now())?,
        None => None,
    };
    Ok((session, approval))
}

/// The approval a receipt needs: opening stock is sensitive and binds to
/// `stock_opening_receive`; a supplier delivery is routine.
fn receipt_operation(sensitivity: Sensitivity, amount_minor: i64) -> Option<ApprovalOperation> {
    match sensitivity {
        Sensitivity::Sensitive => Some(
            ApprovalOperation::new(approval_kind::STOCK_OPENING_RECEIVE)
                .with_amount(amount_minor),
        ),
        Sensitivity::Routine => None,
    }
}

/// Refuse an unknown product before anything is read or written for it.
///
/// Its own query rather than a side effect of another one, so a missing product
/// is always `STOCK_PRODUCT_NOT_FOUND` and never a confusing empty position.
async fn ensure_product(
    conn: &mut sqlx::SqliteConnection,
    product_id: &str,
) -> Result<(), StockServiceError> {
    sqlx::query("SELECT 1 FROM products WHERE id = ?1")
        .bind(product_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(StockError::ProductNotFound)?;
    Ok(())
}

/// Load a position, or `None` if the product has never been stocked.
async fn load_position(
    conn: &mut sqlx::SqliteConnection,
    product_id: &str,
) -> Result<Option<repo::StockPosition>, StockServiceError> {
    Ok(repo::find_position(conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?)
}

/// What a position left behind by the retired FIFO method is worth under the
/// moving average, or `None` when the position is not a legacy one.
///
/// Pure: it decides, the caller writes (or, for a read, does not). Two legacy
/// shapes exist, both written only by the FIFO code that 1.3 removed:
///
/// * layers on disk, with a position whose quantity they add up to and whose
///   total is `NULL` — collapsed into the layers' summed cost;
/// * no layers and an emptied position with a `NULL` total — FIFO wrote that
///   when its last layer was consumed, and it is worth exactly zero.
///
/// Everything else that mixes the two representations is a contradiction and
/// is refused, so a collapse can never invent or lose a piastre.
fn legacy_average(
    product_id: &str,
    position: Option<&repo::StockPosition>,
    layers: Vec<FifoLayer>,
) -> Result<Option<AveragePosition>, StockServiceError> {
    let conflict = || -> StockServiceError {
        StockError::CostAuthorityConflict {
            product_id: product_id.to_owned(),
        }
        .into()
    };

    if layers.is_empty() {
        return match position {
            Some(position) if position.total_cost_minor.is_none() && position.quantity == 0 => {
                Ok(Some(AveragePosition::EMPTY))
            }
            _ => Ok(None),
        };
    }

    // Layers exist, so the position must be FIFO's: present, with no total, and
    // holding exactly the units the layers hold.
    let Some(position) = position else {
        return Err(conflict());
    };
    if position.total_cost_minor.is_some() {
        return Err(conflict());
    }
    let fifo = FifoPosition::new(layers);
    if fifo.on_hand() != position.quantity {
        return Err(conflict());
    }
    let total = fifo.total_cost_minor()?;
    Ok(Some(AveragePosition::new(total, position.quantity)?))
}

/// Collapse a legacy FIFO position into the moving average, inside the
/// caller's transaction. A no-op for every position written since 1.3.
///
/// Run first by every operation that writes stock, so the arithmetic after it
/// only ever sees one representation. The layers' summed cost becomes the
/// total, the layers are deleted, and the change is audited once, attributed to
/// the operator whose operation touched the product.
pub(crate) async fn collapse_legacy_in_tx(
    conn: &mut sqlx::SqliteConnection,
    acting_user: &UserId,
    product_id: &str,
    now: Timestamp,
) -> Result<(), StockServiceError> {
    let position = load_position(conn, product_id).await?;
    let layers = repo::list_layers(conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let layer_count = layers.len();

    let Some(average) = legacy_average(product_id, position.as_ref(), layers)? else {
        return Ok(());
    };

    if layer_count > 0 {
        repo::delete_layers(conn, product_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }
    repo::upsert_position(
        conn,
        &repo::StockPosition {
            product_id: product_id.to_owned(),
            quantity: average.on_hand,
            total_cost_minor: Some(average.total_cost_minor),
        },
        acting_user,
        now.as_millis(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    audit::append(
        conn,
        acting_user.clone(),
        audit::event::COST_LAYERS_COLLAPSED,
        now,
        Some(format!(
            r#"{{"product":"{}","layers":{},"on_hand":{},"total_cost_minor":{}}}"#,
            product_id, layer_count, average.on_hand, average.total_cost_minor
        )),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

/// The moving-average position for a product, refusing a position with no cost.
///
/// Called after [`collapse_legacy_in_tx`], so a `NULL` total here is never a
/// legacy FIFO row: it means units are on hand with no cost recorded anywhere,
/// and the cost is genuinely unknown rather than zero.
fn average_position(
    product_id: &str,
    position: Option<&repo::StockPosition>,
) -> Result<AveragePosition, StockServiceError> {
    let Some(position) = position else {
        return Ok(AveragePosition::EMPTY);
    };
    let Some(total) = position.total_cost_minor else {
        return Err(StockError::CostAuthorityConflict {
            product_id: product_id.to_owned(),
        }
        .into());
    };
    AveragePosition::new(total, position.quantity).map_err(StockServiceError::from)
}

/// One consumption, as the movement ledger records it.
///
/// Under the moving average there is exactly one segment per removal and the
/// layer fields are `None`: there are no layers to name. The fields stay
/// because the ledger columns do, and sales recorded before 1.3 under FIFO
/// still carry them.
///
/// `cost_minor` is the *exact* cost this segment removed, which is deliberately
/// not always `quantity × unit_cost_minor`: the removal is `ceil(U·T/Q)` while
/// the quoted unit cost is `ceil(T/Q)`, and the two need not agree. Summing
/// `cost_minor` is what reconciles the ledger with the position; the unit cost
/// is a quoted reference only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumedSegment {
    pub fifo_layer_id: Option<String>,
    pub fifo_received_at: Option<i64>,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub cost_minor: i64,
}

/// What consuming stock inside a transaction returned, before any ledger rows
/// are written.
///
/// Returned rather than only applied so a caller — a sale — can attach its own
/// sale and line ids to the movement rows it writes from these segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalInTx {
    pub method: CostMethod,
    pub cost_removed_minor: i64,
    pub remaining_quantity: i64,
    pub segments: Vec<ConsumedSegment>,
    /// Oldest `in_stock` units retired because an unlinked removal reduced
    /// `remaining_quantity` below the number of registered IMEIs (`PLAN.md` §7.3).
    pub retired_unit_ids: Vec<String>,
}

/// Consume stock inside the caller's transaction, returning what it cost.
///
/// The arithmetic, the authority check and the position/layer rewrite all live
/// here so a sale and a manual removal consume stock by exactly the same rules.
/// This function changes no ledger and writes no audit row: the caller owns the
/// transaction and supplies the surrounding facts.
pub(crate) async fn remove_in_tx(
    conn: &mut sqlx::SqliteConnection,
    acting_user: &UserId,
    product_id: &str,
    quantity: i64,
    now: Timestamp,
) -> Result<RemovalInTx, StockServiceError> {
    ensure_product(conn, product_id).await?;
    // A position left by the retired FIFO method becomes a moving-average one
    // first, in this same transaction, so the arithmetic below sees only one
    // representation.
    collapse_legacy_in_tx(conn, acting_user, product_id, now).await?;
    let position = load_position(conn, product_id).await?;

    let current = average_position(product_id, position.as_ref())?;
    let in_stock_units = unit_repo::list_in_stock_for_product(conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let (cost_removed_minor, remaining_on_hand, remaining_total_cost, quoted, retired_unit_ids) =
        if in_stock_units.is_empty() {
            // The quoted average, read before the removal, is the per-unit figure a
            // screen shows for this line. The exact `cost_removed_minor` stays the
            // authority; this is a reference, not a base for totals.
            let quoted = current.unit_cost_minor().unwrap_or(0);
            let removal = current.remove(quantity)?;
            (
                removal.cost_removed_minor,
                removal.remaining.on_hand,
                removal.remaining.total_cost_minor,
                quoted,
                Vec::new(),
            )
        } else {
            // Ensure overall quantity is sufficient (`CostError::InsufficientStock`
            // or `ZeroUnits` / `NegativeQuantity` is produced by `current.remove`).
            let _ = current.remove(quantity)?;

            let registered_count = in_stock_units.len() as i64;
            let registered_cost: i64 = in_stock_units.iter().map(|u| u.unit_cost_minor).sum();
            let unregistered_qty = (current.on_hand - registered_count).max(0);
            let unregistered_cost = (current.total_cost_minor - registered_cost).max(0);

            if quantity <= unregistered_qty {
                let unreg_pos = AveragePosition::new(unregistered_cost, unregistered_qty)?;
                let quoted = unreg_pos.unit_cost_minor().unwrap_or(0);
                let unreg_removal = unreg_pos.remove(quantity)?;
                let remaining_on_hand = current.on_hand - quantity;
                let remaining_total = registered_cost
                    .checked_add(unreg_removal.remaining.total_cost_minor)
                    .ok_or(CostError::Overflow)?;
                (
                    unreg_removal.cost_removed_minor,
                    remaining_on_hand,
                    remaining_total,
                    quoted,
                    Vec::new(),
                )
            } else {
                // `quantity > unregistered_qty`: consume all `unregistered_qty`
                // plus the `overflow` oldest registered units (`PLAN.md` §7.3).
                let overflow = (quantity - unregistered_qty) as usize;
                let retired_slice = &in_stock_units[..overflow];
                let retired_cost: i64 = retired_slice.iter().map(|u| u.unit_cost_minor).sum();
                let cost_removed = unregistered_cost
                    .checked_add(retired_cost)
                    .ok_or(CostError::Overflow)?;
                let remaining_on_hand = current.on_hand - quantity;
                let remaining_total = (current.total_cost_minor - cost_removed).max(0);
                let quoted = AveragePosition::new(cost_removed, quantity)?
                    .unit_cost_minor()
                    .unwrap_or(0);
                let retired_ids = retired_slice.iter().map(|u| u.id.clone()).collect();
                (
                    cost_removed,
                    remaining_on_hand,
                    remaining_total,
                    quoted,
                    retired_ids,
                )
            }
        };

    repo::upsert_position(
        conn,
        &repo::StockPosition {
            product_id: product_id.to_owned(),
            quantity: remaining_on_hand,
            total_cost_minor: Some(remaining_total_cost),
        },
        acting_user,
        now.as_millis(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(RemovalInTx {
        method: QUANTITY_COST_METHOD,
        cost_removed_minor,
        remaining_quantity: remaining_on_hand,
        segments: vec![ConsumedSegment {
            fifo_layer_id: None,
            fifo_received_at: None,
            quantity,
            unit_cost_minor: quoted,
            // The exact removal, not `quantity × quoted`: `ceil` makes the two
            // differ, and the ledger must carry the exact one.
            cost_minor: cost_removed_minor,
        }],
        retired_unit_ids,
    })
}

/// Restore one documented repair part at the exact cost removed when it was issued.
/// The caller owns the transaction and records the disposition that authorizes this move.
pub(crate) async fn restore_repair_part_in_tx(
    conn: &mut sqlx::SqliteConnection,
    acting_user: &UserId,
    product_id: &str,
    issue_movement_id: &str,
    unit_cost_minor: i64,
    now: Timestamp,
) -> Result<String, StockServiceError> {
    ensure_product(conn, product_id).await?;
    collapse_legacy_in_tx(conn, acting_user, product_id, now).await?;
    let position = load_position(conn, product_id).await?;
    let current = average_position(product_id, position.as_ref())?;
    let updated = current.receive(1, unit_cost_minor)?;
    repo::upsert_position(
        conn,
        &repo::StockPosition {
            product_id: product_id.to_owned(),
            quantity: updated.on_hand,
            total_cost_minor: Some(updated.total_cost_minor),
        },
        acting_user,
        now.as_millis(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    let movement_id = uuid::Uuid::now_v7().to_string();
    sales_repo::insert_movement(
        conn,
        &MovementRecord {
            id: movement_id.clone(),
            product_id: product_id.to_owned(),
            kind: "adjustment".to_owned(),
            quantity_delta: 1,
            unit_cost_minor,
            cost_delta_minor: unit_cost_minor,
            occurred_at: now.as_millis(),
            actor_id: acting_user.as_str().to_owned(),
            sale_id: None,
            sale_line_id: None,
            fifo_layer_id: None,
            fifo_received_at: None,
            reverses_movement_id: Some(issue_movement_id.to_owned()),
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
    Ok(movement_id)
}

/// What consuming a single IMEI unit inside a sale transaction returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitSaleConsumption {
    pub unit_id: String,
    pub method: CostMethod,
    pub cost_removed_minor: i64,
    pub remaining_quantity: i64,
    pub segments: Vec<ConsumedSegment>,
}

/// Consume one specific device by IMEI inside the caller's sale transaction (`ADR-019`).
///
/// - If the IMEI is already registered (`status = 'in_stock'`) for this product,
///   consumes that unit at its exact `unit_cost_minor`.
/// - If the IMEI is not yet registered, and the product has unregistered stock
///   on hand (`on_hand > in_stock_units.len()`), late-registers the unit at the
///   unregistered pool's moving average and consumes it (`PLAN.md` §7.2).
/// - The returned `unit_id` is still `status = 'in_stock'` so the caller can
///   insert `sale_lines` referencing `unit_id` first and then call
///   `unit_repo::mark_sold`.
pub(crate) async fn consume_unit_in_tx(
    conn: &mut sqlx::SqliteConnection,
    acting_user: &UserId,
    product_id: &str,
    raw_imei: &str,
    now: Timestamp,
) -> Result<UnitSaleConsumption, StockServiceError> {
    ensure_product(conn, product_id).await?;
    let tracking = unit_repo::product_tracking(conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(StockError::ProductNotFound)?;
    if !tracking.allows_imei() {
        return Err(UnitError::ProductNotSerialTracked.into());
    }

    let imei = Imei::parse(raw_imei)?;

    collapse_legacy_in_tx(conn, acting_user, product_id, now).await?;
    let position = load_position(conn, product_id).await?;
    let current = average_position(product_id, position.as_ref())?;
    // Ensure at least 1 unit is on hand.
    let _ = current.remove(1)?;

    let existing = unit_repo::find_by_imei(conn, imei.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let (unit_id, cost_removed) = match existing {
        Some(unit) => {
            if unit.product_id != product_id {
                return Err(UnitError::UnitProductMismatch.into());
            }
            if unit.status != "in_stock" {
                if is_damaged_retired(&unit.status, unit.retired_reason.as_deref()) {
                    return Err(UnitError::InspectionRequired.into());
                }
                return Err(UnitError::UnitNotAvailable.into());
            }
            let cost = unit.unit_cost_minor.min(current.total_cost_minor);
            (unit.id, cost)
        }
        None => {
            // Late registration from an unrecorded box on the shelf (`PLAN.md` §7.2).
            let in_stock_units = unit_repo::list_in_stock_for_product(conn, product_id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
            let registered_count = in_stock_units.len() as i64;
            if current.on_hand <= registered_count {
                return Err(UnitError::NoUnregisteredStockForLateImei.into());
            }
            let registered_cost: i64 = in_stock_units.iter().map(|u| u.unit_cost_minor).sum();
            let unregistered_qty = current.on_hand - registered_count;
            let unregistered_cost = (current.total_cost_minor - registered_cost).max(0);
            let unreg_pos = AveragePosition::new(unregistered_cost, unregistered_qty)?;
            let removal = unreg_pos.remove(1)?;
            let cost = removal.cost_removed_minor;
            let new_unit_id = uuid::Uuid::now_v7().to_string();
            unit_repo::insert_unit(
                conn,
                &UnitRecord {
                    id: new_unit_id.clone(),
                    product_id: product_id.to_owned(),
                    imei: imei.as_str().to_owned(),
                    imei2: None,
                    color: None,
                    unit_cost_minor: cost,
                    status: "in_stock".to_owned(),
                    received_movement_id: None,
                    sale_line_id: None,
                    retired_reason: None,
                    created_by: acting_user.as_str().to_owned(),
                    created_at: now.as_millis(),
                    condition_grade: None,
                    battery_health_pct: None,
                    accessories: None,
                    seller_name: None,
                    seller_phone: None,
                    seller_national_id: None,
                    intake_note: None,
                    cycle_no: 1,
                    previous_unit_id: None,
                },
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
            (new_unit_id, cost)
        }
    };

    let remaining_on_hand = current.on_hand - 1;
    let remaining_total_cost = (current.total_cost_minor - cost_removed).max(0);

    repo::upsert_position(
        conn,
        &repo::StockPosition {
            product_id: product_id.to_owned(),
            quantity: remaining_on_hand,
            total_cost_minor: Some(remaining_total_cost),
        },
        acting_user,
        now.as_millis(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(UnitSaleConsumption {
        unit_id,
        method: QUANTITY_COST_METHOD,
        cost_removed_minor: cost_removed,
        remaining_quantity: remaining_on_hand,
        segments: vec![ConsumedSegment {
            fifo_layer_id: None,
            fifo_received_at: None,
            quantity: 1,
            unit_cost_minor: cost_removed,
            cost_minor: cost_removed,
        }],
    })
}

/// Receive stock: add units at a known unit cost.
///
/// `Routine` by default. An opening balance is the same arithmetic with a
/// different `Sensitivity`, so the caller chooses rather than this function
/// guessing what a receipt means. A `Sensitive` receipt spends the session's
/// owner approval in its own transaction and names the approver in its audit
/// row (ADR-017 §3).
///
/// `supplier` is the label the operator typed on the delivery (D1). It is
/// recorded on the receipt movement and nowhere else: a sale, a reversal, a
/// removal and an adjustment never carry one, and the table enforces that too.
/// `None` means nobody named a supplier, which the column stores as NULL so the
/// derived supplier list never shows a blank.
pub async fn receive(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
    quantity: i64,
    unit_cost_minor: i64,
    sensitivity: Sensitivity,
    supplier: Option<SupplierName>,
) -> Result<StockOutcome, StockServiceError> {
    let receipt_kind = match sensitivity {
        Sensitivity::Routine => ReceiptKind::Supplier,
        Sensitivity::Sensitive => ReceiptKind::Opening,
    };
    receive_with_units(
        pool,
        tokens,
        product_id,
        quantity,
        unit_cost_minor,
        receipt_kind,
        sensitivity,
        supplier,
        &[],
    )
    .await
}

/// Read a category id that arrived as text.
///
/// The receiving document takes ids from the WebView, so they are parsed here
/// rather than trusted: a bad id is «no such category», which is what the
/// operator would see if the category had been archived under them.
fn parse_department(raw: &str) -> Result<DepartmentId, CatalogError> {
    uuid::Uuid::parse_str(raw)
        .map(DepartmentId::from_uuid)
        .map_err(|_| CatalogError::CategoryNotFound)
}

/// Read a company id that arrived as text.
fn parse_brand(raw: &str) -> Result<BrandId, BrandServiceError> {
    uuid::Uuid::parse_str(raw)
        .map(BrandId::from_uuid)
        .map_err(|_| crate::domain::catalog::BrandError::NotFound.into())
}

/// Receive stock with optional IMEI units and an explicit receipt kind (`ADR-019`).
///
/// The signature every existing caller uses: a receipt with no paperwork. It is
/// the same transaction as [`receive_with_paperwork`], which is where the work
/// happens now that a delivery can carry a supplier invoice and a note.
#[allow(clippy::too_many_arguments)]
pub async fn receive_with_units(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
    quantity: i64,
    unit_cost_minor: i64,
    receipt_kind: ReceiptKind,
    sensitivity: Sensitivity,
    supplier: Option<SupplierName>,
    imeis: &[String],
) -> Result<StockOutcome, StockServiceError> {
    receive_with_paperwork(
        pool,
        tokens,
        product_id,
        quantity,
        unit_cost_minor,
        receipt_kind,
        sensitivity,
        supplier,
        &ReceiptPaperwork::default(),
        imeis,
    )
    .await
}

/// Receive stock with the paperwork of a delivery (`0035`).
///
/// The same arithmetic as `receive_with_units`, plus the supplier invoice
/// reference, the purchase day and the note. A receipt is still one transaction:
/// the paperwork commits with the stock or not at all.
#[allow(clippy::too_many_arguments)]
pub async fn receive_with_paperwork(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
    quantity: i64,
    unit_cost_minor: i64,
    receipt_kind: ReceiptKind,
    sensitivity: Sensitivity,
    supplier: Option<SupplierName>,
    paperwork: &ReceiptPaperwork,
    imeis: &[String],
) -> Result<StockOutcome, StockServiceError> {
    if receipt_kind == ReceiptKind::Opening && supplier.is_some() {
        return Err(UnitError::OpeningReceiptHasSupplier.into());
    }
    paperwork.validate(receipt_kind)?;
    let parsed_imeis = Imei::parse_batch(imeis)?;
    let paperwork = paperwork.trimmed();

    let amount_minor = quantity
        .checked_mul(unit_cost_minor)
        .ok_or(CostError::Overflow)?;
    let (session, approval) =
        authorize(pool, tokens, receipt_operation(sensitivity, amount_minor)).await?;
    let now = Timestamp::now();

    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    // Spent inside the receipt's transaction, so the approval and the receipt
    // commit together or not at all. `None` for a routine receipt.
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval).await?;

    let outcome = receive_in_tx(
        &mut tx,
        &session,
        now,
        product_id,
        quantity,
        unit_cost_minor,
        receipt_kind,
        supplier.as_ref(),
        None,
        None,
        &paperwork,
        &parsed_imeis,
        approved_by.as_ref(),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(outcome)
}

/// One line of a delivery document (`0035`).
///
/// A line is EITHER an existing product (`product_id`) OR a new one described
/// inline (`new_item` / `new_phone`). The new-product variant exists because the
/// shopkeeper registering «Samsung A16 256GB — وصلت ٥» is doing one thing, and
/// splitting it into «create the model» then «receive the pieces» is how a
/// product can be left behind with no stock after a failed second step.
pub struct DocumentLine {
    pub product_id: Option<String>,
    pub new_item: Option<NewCountedProduct>,
    pub new_phone: Option<NewPhoneProduct>,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub imeis: Vec<String>,
}

/// A counted product (accessory or part) created by the receiving document.
pub struct NewCountedProduct {
    pub name: String,
    pub category_id: Option<String>,
    pub sale_price_minor: Option<i64>,
}

/// A phone model created by the receiving document.
pub struct NewPhoneProduct {
    pub category_id: String,
    pub brand_id: String,
    pub model: String,
    pub device_type: String,
    pub storage_gb: Option<i64>,
    pub ram_gb: Option<i64>,
    pub sale_price_minor: Option<i64>,
}

/// What one saved delivery wrote.
#[derive(Debug, Clone)]
pub struct ReceivedDocument {
    pub document_id: String,
    pub lines: Vec<(String, StockOutcome)>,
    /// The purchase invoice the delivery was saved as (`0060`). `None` for
    /// opening stock, which is not a purchase and owes nobody anything.
    pub purchase_invoice_id: Option<String>,
    /// Sum of `quantity * unit_cost_minor` over the lines.
    pub total_minor: i64,
    /// What was paid against the invoice on the spot. Zero for opening stock.
    pub paid_minor: i64,
    /// `total_minor - paid_minor` for a purchase; zero for opening stock,
    /// whose total is a valuation of the shelf, not a debt.
    pub balance_minor: i64,
    /// The merchant the delivery was linked to, when one was named or typed.
    pub supplier_id: Option<String>,
}

impl ReceivedDocument {
    /// Pieces on the whole delivery, in the shop's own word for it.
    pub fn total_quantity(&self) -> i64 {
        self.lines.iter().map(|(_, outcome)| outcome.quantity).sum()
    }
}

/// The identity of a merchant on the quick list: trimmed, inner whitespace
/// collapsed and lower-cased, so the same merchant typed with different
/// spacing or case is one row (`0060`, spacing tightened in the pre-merge
/// fixes). Historical rows keep the key `0060` backfilled; a name typed with
/// double spaces from now on finds the merchant instead of splitting him.
fn supplier_name_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The spelling stored for a merchant first typed with ragged spacing: the
/// operator's words, one space between them.
fn supplier_display_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Resolve the merchant a delivery names, inside its transaction.
///
/// By id when the operator picked from the quick list; by typed name
/// otherwise, creating the merchant on the spot so the list grows from real
/// deliveries instead of a separate registration step. A typed name that
/// disagrees with the picked id is refused rather than silently dropped:
/// which merchant delivered is a fact, not a guess. `None` only when the
/// delivery named nobody at all.
async fn resolve_supplier_in_tx(
    conn: &mut sqlx::SqliteConnection,
    acting_user: &UserId,
    now: Timestamp,
    supplier_id: Option<&str>,
    supplier_name: Option<&SupplierName>,
) -> Result<Option<supplier_repo::SupplierRecord>, StockServiceError> {
    if let Some(id) = supplier_id {
        let found = supplier_repo::find_supplier_by_id(conn, id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .ok_or(StockError::SupplierNotFound)?;
        if let Some(typed) = supplier_name {
            if supplier_name_key(typed.as_str()) != found.name_key {
                return Err(StockError::SupplierConflict.into());
            }
        }
        return Ok(Some(found));
    }
    let Some(typed) = supplier_name else {
        return Ok(None);
    };
    let name_key = supplier_name_key(typed.as_str());
    if let Some(existing) = supplier_repo::find_supplier_by_name_key(conn, &name_key)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        return Ok(Some(existing));
    }
    let record = supplier_repo::SupplierRecord {
        id: uuid::Uuid::now_v7().to_string(),
        name: supplier_display_name(typed.as_str()),
        name_key,
        phone: None,
        note: None,
    };
    supplier_repo::insert_supplier(
        conn,
        &record.id,
        &record.name,
        &record.name_key,
        None,
        None,
        &acting_user.as_str(),
        now.as_millis(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    audit::append(
        conn,
        acting_user.clone(),
        audit::event::SUPPLIER_CREATED,
        now,
        Some(format!(r#"{{"supplier":"{}"}}"#, record.id)),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(Some(record))
}

/// Receive a whole delivery as ONE transaction (`0035`).
///
/// All lines commit or none do: a carton of five items is one page of paper, and
/// a program that saves four of them has told the shopkeeper something untrue
/// about their own delivery. A line may name an existing product or describe a
/// brand-new one; in the second case the product, its details, its stock, its
/// receipt and its IMEI units are all written inside this same transaction.
///
/// A supplier delivery is also saved as ONE purchase invoice (`0060`) in the
/// same transaction: its total is the lines' sum, `paid_minor` is what was
/// handed over on the spot, and the balance owed is the difference. The
/// merchant is picked by `supplier_id` or typed as `supplier`, in which case
/// the quick list grows by that name. Every line's item takes the merchant as
/// its default. Opening stock is not a purchase: it names no merchant, takes
/// no payment and writes no invoice.
#[allow(clippy::too_many_arguments)]
pub async fn receive_document(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    receipt_kind: ReceiptKind,
    supplier: Option<SupplierName>,
    supplier_id: Option<&str>,
    paid_minor: Option<i64>,
    paperwork: &ReceiptPaperwork,
    lines: &[DocumentLine],
) -> Result<ReceivedDocument, StockServiceError> {
    if lines.is_empty() {
        return Err(StockError::ReceiptEmpty.into());
    }
    if receipt_kind == ReceiptKind::Opening && (supplier.is_some() || supplier_id.is_some()) {
        return Err(UnitError::OpeningReceiptHasSupplier.into());
    }
    if receipt_kind == ReceiptKind::Opening && paid_minor.is_some_and(|paid| paid != 0) {
        return Err(StockError::PurchasePaidInvalid.into());
    }
    paperwork.validate(receipt_kind)?;
    let paperwork = paperwork.trimmed();

    // Every IMEI in the whole document is parsed before the transaction opens, so
    // a typo in line five costs nothing. The invoice total is summed here too,
    // so an impossible payment is refused before anything is written.
    let mut parsed_by_line: Vec<Vec<Imei>> = Vec::with_capacity(lines.len());
    let mut total_minor: i64 = 0;
    for line in lines {
        if line.quantity < 1 {
            return Err(StockError::ReceiptQuantityInvalid.into());
        }
        if line.unit_cost_minor < 0 {
            return Err(CostError::NegativeTotal.into());
        }
        total_minor = total_minor
            .checked_add(
                line.quantity
                    .checked_mul(line.unit_cost_minor)
                    .ok_or(CostError::Overflow)?,
            )
            .ok_or(CostError::Overflow)?;
        parsed_by_line.push(Imei::parse_batch(&line.imeis)?);
    }
    let paid_minor = paid_minor.unwrap_or(0);
    if receipt_kind == ReceiptKind::Supplier && !(0..=total_minor).contains(&paid_minor) {
        return Err(StockError::PurchasePaidInvalid.into());
    }

    let sensitivity = match receipt_kind {
        ReceiptKind::Opening => Sensitivity::Sensitive,
        ReceiptKind::Supplier => Sensitivity::Routine,
    };
    let (session, approval) = authorize(pool, tokens, receipt_operation(sensitivity, total_minor)).await?;
    let now = Timestamp::now();
    let actor = session.user_id();

    // BEGIN IMMEDIATE serializes receiving writers, so the duplicate
    // supplier-invoice check below and the insert it guards cannot race
    // two concurrent accepts of the same paper invoice past each other.
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    // Idempotent retry (`0061`): this draft already landed — the program
    // died after the commit, before the draft was cleared. Answer with the
    // document that exists; receive nothing twice. Checked before the
    // approval is spent, so a replay never costs the owner a second PIN.
    if let Some(request_id) = paperwork.request_id.as_deref() {
        if let Some(saved) = supplier_repo::find_receiving_request(&mut tx, request_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
        {
            return Ok(ReceivedDocument {
                document_id: saved.document_id,
                lines: saved
                    .lines
                    .into_iter()
                    .map(|(product_id, quantity)| {
                        (product_id, StockOutcome { quantity, cost_minor: 0 })
                    })
                    .collect(),
                purchase_invoice_id: saved.purchase_invoice_id,
                total_minor: saved.total_minor,
                paid_minor: saved.paid_minor,
                balance_minor: saved.balance_minor,
                supplier_id: saved.supplier_id,
            });
        }
    }

    let document_id = paperwork
        .document_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    let mut paperwork = paperwork;
    paperwork.document_id = Some(document_id.clone());

    // The merchant and the invoice are written first, in this same
    // transaction, so a line that fails later takes both back with it: no
    // invoice for a delivery that never landed, no merchant created by one.
    let merchant = match receipt_kind {
        ReceiptKind::Supplier => {
            resolve_supplier_in_tx(&mut tx, &actor, now, supplier_id, supplier.as_ref()).await?
        }
        ReceiptKind::Opening => None,
    };
    // The name snapshot on each movement is the merchant's stored spelling,
    // so the ledger and the quick list never disagree about who delivered.
    let supplier_snapshot = merchant
        .as_ref()
        .map(|record| SupplierName::parse(&record.name))
        .transpose()?;
    // Same merchant + same supplier number = same paper invoice, even
    // under a brand-new draft id. Refused whole, before any stock moves
    // and before an owner approval is spent. The idempotent-retry replay
    // above already returned for the original request, so this only
    // catches a genuinely second receiving.
    if let (Some(record), Some(document_ref)) =
        (merchant.as_ref(), paperwork.document_ref.as_deref())
    {
        if supplier_repo::find_purchase_invoice_by_supplier_ref(
            &mut tx,
            &record.id,
            document_ref,
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .is_some()
        {
            return Err(StockError::DuplicateSupplierInvoice.into());
        }
    }
    // One approval for the whole document, spent inside its transaction,
    // after every refusal that must not cost the owner a PIN.
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval).await?;
    let purchase_invoice_id = match receipt_kind {
        ReceiptKind::Supplier => {
            let invoice = supplier_repo::PurchaseInvoiceRecord {
                id: uuid::Uuid::now_v7().to_string(),
                supplier_id: merchant.as_ref().map(|record| record.id.clone()),
                supplier_name: merchant.as_ref().map(|record| record.name.clone()),
                document_ref: paperwork.document_ref.clone(),
                purchase_date: paperwork.purchase_date.clone(),
                total_minor,
                paid_minor,
                note: paperwork.note.clone(),
                created_at: now.as_millis(),
            };
            supplier_repo::insert_purchase_invoice(&mut tx, &invoice, &actor.as_str())
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
            Some(invoice.id)
        }
        ReceiptKind::Opening => None,
    };

    let mut written: Vec<(String, StockOutcome)> = Vec::with_capacity(lines.len());
    // A brand-new product named twice on one invoice is one product: the
    // second line reuses the row the first line just created in this same
    // transaction, instead of failing the whole save (phone) or splitting
    // the shelf into two identical items (accessory).
    let mut created_in_document: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        let new_identity = match (&line.new_item, &line.new_phone) {
            (Some(item), None) => Some(format!(
                "item|{}|{}",
                item.category_id.as_deref().unwrap_or(""),
                supplier_name_key(&item.name)
            )),
            (None, Some(phone)) => Some(format!(
                "phone|{}|{}|{}|{}|{}|{}",
                phone.category_id,
                phone.brand_id,
                supplier_name_key(&phone.model),
                phone.device_type,
                phone.storage_gb.map(|v| v.to_string()).unwrap_or_default(),
                phone.ram_gb.map(|v| v.to_string()).unwrap_or_default()
            )),
            _ => None,
        };
        let reused = new_identity
            .as_ref()
            .and_then(|identity| created_in_document.get(identity).cloned());
        let product_id = if let Some(existing) = reused {
            existing
        } else {
            match (&line.new_item, &line.new_phone) {
            (Some(item), None) => {
                let product = catalog_product::create_in_tx(
                    &mut tx,
                    &session,
                    catalog_product::NewProduct {
                        name: item.name.clone(),
                        disposition: Disposition::Quantity,
                        barcode: None,
                        sale_price_minor: item.sale_price_minor,
                        category: item
                            .category_id
                            .as_deref()
                            .map(parse_department)
                            .transpose()?,
                    },
                )
                .await?;
                product.id.as_str()
            }
            (None, Some(phone)) => {
                let product = phone_use_cases::create_phone_in_tx(
                    &mut tx,
                    &session,
                    now,
                    phone_use_cases::NewPhone {
                        category: parse_department(&phone.category_id)?,
                        brand: parse_brand(&phone.brand_id)?,
                        model: phone.model.clone(),
                        device_type: DeviceType::parse(&phone.device_type)
                            .ok_or(CatalogError::InvalidDeviceType)?,
                        storage_gb: phone.storage_gb,
                        ram_gb: phone.ram_gb,
                        sale_price_minor: phone.sale_price_minor,
                    },
                )
                .await?;
                product.product.id.as_str()
            }
            (None, None) => match line.product_id.as_deref() {
                Some(id) => id.to_owned(),
                None => return Err(StockError::ReceiptLineEmpty.into()),
            },
            (Some(_), Some(_)) => return Err(StockError::ReceiptLineEmpty.into()),
            }
        };
        if let Some(identity) = new_identity {
            created_in_document
                .entry(identity)
                .or_insert_with(|| product_id.clone());
        }

        let outcome = receive_in_tx(
            &mut tx,
            &session,
            now,
            &product_id,
            line.quantity,
            line.unit_cost_minor,
            receipt_kind,
            supplier_snapshot.as_ref(),
            merchant.as_ref().map(|record| record.id.as_str()),
            purchase_invoice_id.as_deref(),
            &paperwork,
            &parsed_by_line[index],
            approved_by.as_ref(),
        )
        .await?;
        // The item now defaults to the merchant it just came from (`0060`).
        if let Some(record) = &merchant {
            supplier_repo::set_product_supplier(
                &mut tx,
                &product_id,
                Some(&record.id),
                &actor.as_str(),
                now.as_millis(),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        }
        written.push((product_id, outcome));
    }

    let balance_minor = match receipt_kind {
        ReceiptKind::Supplier => total_minor - paid_minor,
        ReceiptKind::Opening => 0,
    };
    let paid_recorded = match receipt_kind {
        ReceiptKind::Supplier => paid_minor,
        ReceiptKind::Opening => 0,
    };
    // The draft's identity lands in the same commit as the stock (`0061`):
    // either both exist and a retry replays, or neither does and a retry
    // is simply the first save.
    if let Some(request_id) = paperwork.request_id.as_deref() {
        supplier_repo::insert_receiving_request(
            &mut tx,
            &supplier_repo::ReceivingRequestRecord {
                request_id: request_id.to_owned(),
                receipt_kind: receipt_kind.as_str().to_owned(),
                document_id: document_id.clone(),
                purchase_invoice_id: purchase_invoice_id.clone(),
                supplier_id: merchant.as_ref().map(|record| record.id.clone()),
                total_minor,
                paid_minor: paid_recorded,
                balance_minor,
                lines: written
                    .iter()
                    .map(|(product_id, outcome)| (product_id.clone(), outcome.quantity))
                    .collect(),
            },
            &actor.as_str(),
            now.as_millis(),
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(ReceivedDocument {
        document_id,
        lines: written,
        supplier_id: merchant.map(|record| record.id),
        balance_minor,
        purchase_invoice_id,
        total_minor,
        paid_minor: paid_recorded,
    })
}

/// Give one piece already on the shelf its real IMEI (`0035`).
///
/// A quantity product can hold pieces nobody wrote a serial for — the owner's
/// choice is «الـIMEI مش إجباري». This registers one of those pieces as a unit at
/// the product's current moving average, and changes neither the balance nor the
/// total cost: the piece was already counted, only its identity is new.
pub async fn register_stock_unit(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
    imei: &str,
    color: Option<&str>,
) -> Result<UnitRecord, StockServiceError> {
    let (session, _) = authorize(pool, tokens, None).await?;
    let now = Timestamp::now();
    let actor = session.user_id();
    let imei = Imei::parse(imei)?;
    let color = validate_optional_bounded(color, UNIT_COLOR_MAX_CHARS)?;

    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    ensure_product(&mut tx, product_id).await?;
    let tracking = unit_repo::product_tracking(&mut tx, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(StockError::ProductNotFound)?;
    if !tracking.allows_imei() {
        return Err(UnitError::ProductNotSerialTracked.into());
    }
    if let Some(existing) = unit_repo::find_by_imei(&mut tx, imei.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        // A damaged retirement is never made sellable by shelf registration:
        // it needs the used-phone inspection decision (grade + note).
        if is_damaged_retired(&existing.status, existing.retired_reason.as_deref()) {
            return Err(UnitError::InspectionRequired.into());
        }
        return Err(UnitError::ImeiAlreadyRegistered.into());
    }

    let position = load_position(&mut tx, product_id).await?;
    let current = average_position(product_id, position.as_ref())?;
    let registered = unit_repo::list_in_stock_for_product(&mut tx, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .len() as i64;
    if registered >= current.on_hand {
        // Every piece on the shelf already has a serial: a new one would claim a
        // device the shop does not have.
        return Err(StockError::NoUntrackedPieces.into());
    }
    let unit_cost = if current.on_hand > 0 {
        current.total_cost_minor / current.on_hand
    } else {
        0
    };

    let record = UnitRecord {
        id: uuid::Uuid::now_v7().to_string(),
        product_id: product_id.to_owned(),
        imei: imei.as_str().to_owned(),
        imei2: None,
        color,
        unit_cost_minor: unit_cost,
        status: "in_stock".to_owned(),
        received_movement_id: None,
        sale_line_id: None,
        retired_reason: None,
        created_by: actor.as_str().to_owned(),
        created_at: now.as_millis(),
        condition_grade: None,
        battery_health_pct: None,
        accessories: None,
        seller_name: None,
        seller_phone: None,
        seller_national_id: None,
        intake_note: None,
        cycle_no: 1,
        previous_unit_id: None,
    };
    // Two operators can register the same number at the same moment: the check
    // above is a read, and the write is where the race is lost. The table's
    // UNIQUE constraint is the real guarantee, so a violation is reported as the
    // duplicate it is rather than as a storage failure.
    unit_repo::insert_unit(&mut tx, &record)
        .await
        .map_err(|error| {
            if crate::data::repositories::identity::user::is_unique_violation(&error) {
                StockServiceError::Unit(UnitError::ImeiAlreadyRegistered)
            } else {
                StockServiceError::Identity(DomainError::StorageUnavailable)
            }
        })?;

    audit::append(
        &mut tx,
        actor,
        audit::event::STOCK_RECEIVED,
        now,
        Some(format!(
            r#"{{"product":"{}","registered_imei":true,"unit_cost_minor":{}}}"#,
            product_id, unit_cost
        )),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(record)
}

/// The longest supplier reference the column holds (`0035`).
pub const RECEIPT_REFERENCE_MAX_CHARS: usize = 60;

/// The longest delivery note the column holds (`0035`).
pub const RECEIPT_NOTE_MAX_CHARS: usize = 300;

/// The paperwork that belongs to one delivery (`0035`).
///
/// Every field is optional and every field is a label the operator typed on the
/// paper that came with the goods. `None` is «not written down», which is a
/// different fact from an empty string — the columns say so too.
#[derive(Debug, Clone, Default)]
pub struct ReceiptPaperwork {
    /// Groups the lines of one delivery. Assigned by `receive_document`, which is
    /// the only writer of a multi-line receipt; a one-line receipt from
    /// `receive_with_paperwork` gets its own id when the caller supplies none.
    pub document_id: Option<String>,
    /// The receiving draft's own identity (`0061`). When present, saving the
    /// same draft twice returns the document that already landed instead of
    /// receiving it again. `None` keeps the old behaviour for callers with
    /// no draft to retry.
    pub request_id: Option<String>,
    /// The supplier's own invoice/reference number.
    pub document_ref: Option<String>,
    /// The day the goods were bought, `YYYY-MM-DD`.
    pub purchase_date: Option<String>,
    /// One free line about the delivery.
    pub note: Option<String>,
}

impl ReceiptPaperwork {
    /// Refuse paperwork the ledger cannot honestly hold.
    ///
    /// The bounds mirror the columns in `0035`; the date is checked as a real
    /// calendar day rather than just a shape, because «2026-02-31» would pass a
    /// regex and lie. Opening stock is not a purchase, so it may carry a note
    /// («الرف اللي ورا») and nothing else.
    pub fn validate(&self, receipt_kind: ReceiptKind) -> Result<(), StockServiceError> {
        let reference = self.document_ref.as_deref().map(str::trim).unwrap_or("");
        if self.document_ref.is_some()
            && (reference.is_empty() || reference.chars().count() > RECEIPT_REFERENCE_MAX_CHARS)
        {
            return Err(StockError::ReceiptReferenceInvalid.into());
        }
        let note = self.note.as_deref().map(str::trim).unwrap_or("");
        if self.note.is_some() && (note.is_empty() || note.chars().count() > RECEIPT_NOTE_MAX_CHARS)
        {
            return Err(StockError::ReceiptNoteInvalid.into());
        }
        if let Some(date) = self.purchase_date.as_deref() {
            if !is_calendar_day(date) {
                return Err(StockError::ReceiptDateInvalid.into());
            }
        }
        if receipt_kind == ReceiptKind::Opening
            && (self.document_ref.is_some() || self.purchase_date.is_some())
        {
            return Err(UnitError::OpeningReceiptHasSupplier.into());
        }
        Ok(())
    }

    fn trimmed(&self) -> ReceiptPaperwork {
        ReceiptPaperwork {
            document_id: self.document_id.clone(),
            request_id: self
                .request_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
            document_ref: self
                .document_ref
                .as_deref()
                .map(str::trim)
                .map(str::to_owned),
            purchase_date: self.purchase_date.clone(),
            note: self.note.as_deref().map(str::trim).map(str::to_owned),
        }
    }
}

/// `YYYY-MM-DD`, and a day that exists.
fn is_calendar_day(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |from: usize, to: usize| -> Option<i64> {
        let slice = raw.get(from..to)?;
        if !slice.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        slice.parse::<i64>().ok()
    };
    let (Some(year), Some(month), Some(day)) = (digits(0, 4), digits(5, 7), digits(8, 10)) else {
        return false;
    };
    if !(1900..=2999).contains(&year) || !(1..=12).contains(&month) {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if leap {
                29
            } else {
                28
            }
        }
    };
    (1..=last).contains(&day)
}

/// The receiving arithmetic, inside a transaction the caller owns.
///
/// This is what `receive_with_units`, `receive_document` and the inline-creation
/// path all call: one product, one quantity, one unit cost, one receipt row, its
/// IMEI units, its audit row and the shortages it resolves. Nothing here begins
/// or commits a transaction, so a delivery of five lines commits as one page or
/// not at all.
#[allow(clippy::too_many_arguments)]
async fn receive_in_tx(
    conn: &mut sqlx::SqliteConnection,
    // The session, not an actor id: the identity that writes a receipt is resolved
    // once, by the service, and a helper that took an id could be called with any.
    session: &Session,
    now: Timestamp,
    product_id: &str,
    quantity: i64,
    unit_cost_minor: i64,
    receipt_kind: ReceiptKind,
    supplier: Option<&SupplierName>,
    supplier_id: Option<&str>,
    purchase_invoice_id: Option<&str>,
    paperwork: &ReceiptPaperwork,
    parsed_imeis: &[Imei],
    approved_by: Option<&UserId>,
) -> Result<StockOutcome, StockServiceError> {
    let actor = session.user_id();
    // Every receipt belongs to a document, even a delivery of one line: that is
    // what lets the history read a batch back as one page (`0035`).
    let document_id = paperwork
        .document_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    ensure_product(&mut *conn, product_id).await?;
    let tracking = unit_repo::product_tracking(&mut *conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(StockError::ProductNotFound)?;
    let appearance = settings_repo::load_appearance(&mut *conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if !parsed_imeis.is_empty() && !tracking.allows_imei() {
        return Err(UnitError::ProductNotSerialTracked.into());
    }
    if (parsed_imeis.len() as i64) > quantity {
        return Err(UnitError::ImeiCountExceedsQuantity.into());
    }
    if tracking.requires_imei(&appearance.imei_mode) && (parsed_imeis.len() as i64) != quantity {
        return Err(UnitError::ImeiRequiredForAllUnits.into());
    }
    for imei in parsed_imeis {
        if let Some(existing) = unit_repo::find_by_imei(&mut *conn, imei.as_str())
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
        {
            if existing.status == "in_stock" {
                return Err(UnitError::ImeiAlreadyRegistered.into());
            }
            // Sold/retired rebuy is a new ownership cycle (`0075`), except a
            // damaged retirement: ordinary receiving must not make it
            // sellable again without the used-phone inspection decision.
            if is_damaged_retired(&existing.status, existing.retired_reason.as_deref()) {
                return Err(UnitError::InspectionRequired.into());
            }
        }
    }

    collapse_legacy_in_tx(&mut *conn, &actor, product_id, now).await?;
    let position = load_position(&mut *conn, product_id).await?;

    let current = average_position(product_id, position.as_ref())?;
    let updated = current.receive(quantity, unit_cost_minor)?;
    repo::upsert_position(
        conn,
        &repo::StockPosition {
            product_id: product_id.to_owned(),
            quantity: updated.on_hand,
            total_cost_minor: Some(updated.total_cost_minor),
        },
        &actor,
        now.as_millis(),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    let outcome = StockOutcome {
        quantity: updated.on_hand,
        cost_minor: 0,
    };

    // The ledger row for this receipt. A receipt is a movement in, at the stated
    // unit cost; the same integers the position received are recorded here, so
    // the position and the ledger cannot disagrees about what arrived.
    let receipt_cost = quantity
        .checked_mul(unit_cost_minor)
        .ok_or(CostError::Overflow)?;
    let movement_id = uuid::Uuid::now_v7().to_string();
    sales_repo::insert_movement(
        conn,
        &MovementRecord {
            id: movement_id.clone(),
            product_id: product_id.to_owned(),
            kind: "receipt".to_owned(),
            quantity_delta: quantity,
            unit_cost_minor,
            cost_delta_minor: receipt_cost,
            occurred_at: now.as_millis(),
            actor_id: actor.as_str().to_owned(),
            sale_id: None,
            sale_line_id: None,
            fifo_layer_id: None,
            fifo_received_at: None,
            reverses_movement_id: None,
            // The one movement that is a purchase, so the one that may name a
            // supplier (D1). Trimmed once here; the column stores it verbatim.
            supplier_name: supplier.map(|name| name.as_str().to_owned()),
            receipt_kind: Some(receipt_kind.as_str().to_owned()),
            // The delivery this line belongs to, and the paperwork typed on it
            // (`0035`). Every line of one «احفظ التوريد» shares the document id.
            document_id: Some(document_id),
            document_ref: paperwork.document_ref.clone(),
            purchase_date: paperwork.purchase_date.clone(),
            note: paperwork.note.clone(),
            // The merchant and invoice this line belongs to (`0060`), beside
            // the name snapshot above rather than instead of it.
            supplier_id: supplier_id.map(str::to_owned),
            purchase_invoice_id: purchase_invoice_id.map(str::to_owned),
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    for imei in parsed_imeis {
        unit_repo::insert_unit(
            conn,
            &UnitRecord {
                id: uuid::Uuid::now_v7().to_string(),
                product_id: product_id.to_owned(),
                imei: imei.as_str().to_owned(),
                imei2: None,
                color: None,
                unit_cost_minor,
                status: "in_stock".to_owned(),
                received_movement_id: Some(movement_id.clone()),
                sale_line_id: None,
                retired_reason: None,
                created_by: actor.as_str().to_owned(),
                created_at: now.as_millis(),
                condition_grade: None,
                battery_health_pct: None,
                accessories: None,
                seller_name: None,
                seller_phone: None,
                seller_national_id: None,
                intake_note: None,
                cycle_no: 1,
                previous_unit_id: None,
            },
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    audit::append(
        conn,
        actor,
        audit::event::STOCK_RECEIVED,
        now,
        Some(format!(
            r#"{{"product":"{}","quantity":{},"unit_cost_minor":{},"method":"{}","on_hand":{},"supplier":{}{}}}"#,
            product_id,
            quantity,
            unit_cost_minor,
            QUANTITY_COST_METHOD,
            outcome.quantity,
            // `null` rather than `""`, so the audit row distinguishes "nobody
            // named a supplier" from an empty label.
            supplier.map_or("null".to_owned(), |name| {
                format!("\"{}\"", name.as_str().replace('"', "\\\""))
            }),
            // Only a sensitive receipt carries an approver, so a routine
            // receipt's detail is exactly what it always was.
            approved_by.map_or(String::new(), |id| format!(r#","approved_by":"{id}""#))
        )),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    // Plan item 1.15 (`ADR-030`): receiving stock for a product automatically
    // resolves any active shortage for that product inside the same transaction.
    shortage_repo::resolve_shortages_for_product(conn, product_id, now.as_millis())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(outcome)
}


/// Remove stock: consume units and report what they cost at the average.
///
/// The whole operation is refused when there is not enough on hand — no partial
/// consumption, no clamped result. `CostError::InsufficientStock` carries both
/// counts so the operator is told what is actually available.
pub async fn remove(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
    quantity: i64,
) -> Result<StockOutcome, StockServiceError> {
    remove_with_reason(pool, tokens, product_id, quantity, None).await
}

/// Take stock out and write **why** (`0035`).
///
/// A removal is not a sale and not a delivery: it is the shop saying «الناقص ده
/// تالف» or «الجهاز ضاع» or «العدّ غلط». Without the reason those three read the
/// same in the ledger a month later, so the reason is required here and recorded
/// twice — in the audit row and as the retired unit's own reason.
#[allow(clippy::too_many_arguments)]
pub async fn remove_with_reason(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
    quantity: i64,
    reason: Option<&str>,
) -> Result<StockOutcome, StockServiceError> {
    let reason = reason.map(str::trim).filter(|text| !text.is_empty());
    if let Some(text) = reason {
        if text.chars().count() > RECEIPT_NOTE_MAX_CHARS {
            return Err(StockError::ReceiptNoteInvalid.into());
        }
    }
    let (session, _) = authorize(pool, tokens, None).await?;
    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;

    let removal = remove_in_tx(&mut tx, &actor, product_id, quantity, now).await?;
    // The operator's own words when they gave any; otherwise the ledger's old
    // name for a manual removal, so a piece never retires without a reason.
    let unit_reason = reason.unwrap_or("manual_stock_removal");
    for uid in &removal.retired_unit_ids {
        unit_repo::mark_retired_manual(&mut tx, uid, unit_reason)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    // Manual removal is a stock adjustment, not a sale: one ledger row per
    // segment, so the movement sums still reconcile with the position.
    for segment in &removal.segments {
        sales_repo::insert_movement(
            &mut tx,
            &MovementRecord {
                id: uuid::Uuid::now_v7().to_string(),
                product_id: product_id.to_owned(),
                kind: "adjustment".to_owned(),
                quantity_delta: -segment.quantity,
                unit_cost_minor: segment.unit_cost_minor,
                cost_delta_minor: -segment.cost_minor,
                occurred_at: now.as_millis(),
                actor_id: actor.as_str().to_owned(),
                sale_id: None,
                sale_line_id: None,
                fifo_layer_id: segment.fifo_layer_id.clone(),
                fifo_received_at: segment.fifo_received_at,
                reverses_movement_id: None,
                // A manual removal corrects stock; it is not a purchase and names
                // no supplier. The table refuses one here, and rightly so.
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

    audit::append(
        &mut tx,
        actor,
        audit::event::STOCK_REMOVED,
        now,
        Some(format!(
            r#"{{"product":"{}","quantity":{},"cost_minor":{},"method":"{}","on_hand":{},"reason":{}}}"#,
            product_id,
            quantity,
            removal.cost_removed_minor,
            removal.method,
            removal.remaining_quantity,
            // `null` rather than `""`: «no reason given» and «an empty reason»
            // must not be the same row.
            reason.map_or("null".to_owned(), |text| format!("\"{}\"", text.replace('"', "\\\"")))
        )),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(StockOutcome {
        quantity: removal.remaining_quantity,
        cost_minor: removal.cost_removed_minor,
    })
}

/// What a read-only position looks like to a caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockPositionView {
    /// Units on hand.
    pub quantity: i64,
    /// The moving-average total, or `None` when the product was never stocked.
    ///
    /// A legacy FIFO position reads as its summed layers here, without being
    /// collapsed: a read never writes.
    pub total_cost_minor: Option<i64>,
    /// Whether a `stock_levels` row exists for this product at all.
    ///
    /// This is what separates **"never stocked"** from **"stocked, but the cost
    /// is missing"**, and the two must never be collapsed:
    ///
    /// - no row — the ordinary state of a product nobody has received yet. Zero
    ///   balance, zero cost, no error.
    /// - a row holding units with `total_cost_minor = NULL` and no legacy layers
    ///   — nothing in this module writes that, so it means a write came from
    ///   outside and the cost is genuinely unknown. Refused.
    ///
    /// The device found this: `get_position` reported
    /// `STOCK_COST_AUTHORITY_CONFLICT` for a brand-new product simply because it
    /// had never been received, which blocked the natural path for any new item.
    pub row_exists: bool,
    /// The item's default merchant (`0060`), id and current name.
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
    /// The item's sale price, `None` when nobody priced it yet.
    pub sale_price_minor: Option<i64>,
    /// Pieces on hand that carry a registered IMEI — «منهم X برقم» (`0060`).
    /// Counted by the database, so a screen never derives it from a unit
    /// list it may not have loaded.
    pub registered_unit_count: i64,
    pub brand_id: Option<String>,
    pub model: Option<String>,
    pub device_type: Option<String>,
    pub storage_gb: Option<i64>,
    pub ram_gb: Option<i64>,
}

impl StockPositionView {
    /// The cost the operator should think of: the moving-average total, or zero
    /// for a product that was never stocked.
    pub fn effective_cost_minor(&self) -> Result<i64, StockError> {
        match self.total_cost_minor {
            Some(total) => Ok(total),
            // A product that has never been received holds nothing, so it costs
            // nothing. That is a fact about the world, not a defect.
            None if !self.row_exists => Ok(0),
            // A row exists but carries no cost. Nothing writes this, so
            // reporting it as free stock would invent a value; it is refused
            // and surfaced instead.
            None => Err(StockError::CostAuthorityConflict {
                product_id: String::from("<position>"),
            }),
        }
    }
}

/// Read a product's stock position. No mutation, no transaction.
///
/// `ManageInventory` for the stock itself, plus `ViewCostAndProfit` because this
/// returns money: `role.rs` gates cost figures by role *and* assurance, so a
/// manager who has only just signed in is refused until the password is proven
/// again. Reading stock and reading its cost are deliberately not the same
/// permission.
///
/// One scoped exception: a pending owner approval for editing *this* product
/// also opens its position, without spending the approval. The owner proves
/// himself once with PIN/biometric, sees quantity/cost/merchant, edits, and
/// the same approval is spent by the save — no password wall hiding the
/// fields, and no second PIN for one edit.
pub async fn position(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
) -> Result<StockPositionView, StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    if let Err(refused) = session.authorize(Permission::ViewCostAndProfit) {
        // The scoped exception above: a pending approval for editing this
        // product opens the read. Without one, the original refusal stands
        // (reauthentication for a plain manager login, permission for a
        // seller) — the approval check must not mask it with
        // OWNER_APPROVAL_REQUIRED, or the screen prompts for a PIN where a
        // password was asked for.
        session
            .require_sensitivity_for(
                &ApprovalOperation::new(approval_kind::STOCK_OWNER_EDIT)
                    .with_target(product_id),
                Timestamp::now(),
            )
            .map_err(|_| refused)?;
    }

    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;

    ensure_product(&mut conn, product_id).await?;
    let stored = load_position(&mut conn, product_id).await?;
    let layers = repo::list_layers(&mut conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let fields = supplier_repo::product_stock_fields(&mut conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(StockError::ProductNotFound)?;
    let registered_unit_count = supplier_repo::count_registered_units(&mut conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    // A legacy FIFO position is reported at its summed layers — the value a
    // collapse would write — while the rows themselves stay untouched.
    let (quantity, total_cost_minor, row_exists) =
        match legacy_average(product_id, stored.as_ref(), layers)? {
            Some(average) => (average.on_hand, Some(average.total_cost_minor), true),
            None => (
                stored.as_ref().map(|position| position.quantity).unwrap_or(0),
                stored.as_ref().and_then(|position| position.total_cost_minor),
                stored.is_some(),
            ),
        };
    let view = StockPositionView {
        quantity,
        total_cost_minor,
        row_exists,
        supplier_id: fields.supplier_id,
        supplier_name: fields.supplier_name,
        sale_price_minor: fields.sale_price_minor,
        registered_unit_count,
        brand_id: fields.brand_id,
        model: fields.model,
        device_type: fields.device_type,
        storage_gb: fields.storage_gb,
        ram_gb: fields.ram_gb,
    };

    // Validate before returning, so a contradiction is reported by the read
    // itself rather than surfacing later as a bad number.
    view.effective_cost_minor()?;

    Ok(view)
}

/// Read the registered `in_stock` units for a product, oldest first (`ADR-019`).
///
/// Requires `Permission::ManageInventory`.
pub async fn list_units_in_stock(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
) -> Result<Vec<UnitRecord>, StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;

    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    ensure_product(&mut conn, product_id).await?;
    let units = unit_repo::list_in_stock_for_product(&mut conn, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(units)
}

/// Read all `in_stock` units across all active products (`ADR-034`, Plan item 2.4).
///
/// Requires `Permission::ManageInventory`. Cost and seller fields are redacted
/// unless the operator also holds `Permission::ViewCostAndProfit`.
pub async fn list_all_units_in_stock(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<Vec<UnitRecord>, StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let can_view_cost = session.is_manager_account();

    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    let mut units = unit_repo::list_all_in_stock_for_active_products(&mut conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if !can_view_cost {
        for u in &mut units {
            u.unit_cost_minor = 0;
            u.seller_name = None;
            u.seller_phone = None;
            u.seller_national_id = None;
        }
    }
    Ok(units)
}

/// Authoritative shelf cost per active product (`stock_levels.total_cost_minor`,
/// legacy FIFO summed), for screens that value a shelf — phones included,
/// where summing registered IMEI costs alone misses handsets received by
/// quantity. Manager cost role only, like the unit costs beside it; a
/// seller is refused rather than handed zeros that look like free stock.
pub struct StockTotalView {
    pub product_id: String,
    pub quantity: i64,
    pub total_cost_minor: Option<i64>,
}

pub async fn list_stock_totals(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<Vec<StockTotalView>, StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    session.require_manager_account()?;
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    let ids = repo::list_active_product_ids(&mut conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let stored = load_position(&mut conn, &id).await?;
        let layers = repo::list_layers(&mut conn, &id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        let (quantity, total_cost_minor) = match legacy_average(&id, stored.as_ref(), layers)? {
            Some(average) => (average.on_hand, Some(average.total_cost_minor)),
            None => (
                stored.as_ref().map(|position| position.quantity).unwrap_or(0),
                stored.and_then(|position| position.total_cost_minor),
            ),
        };
        out.push(StockTotalView {
            product_id: id,
            quantity,
            total_cost_minor,
        });
    }
    Ok(out)
}

/// What the whole stock is worth at cost, and how many pieces it holds.
///
/// The owner measures his stock at the wholesale price, never at the sale price
/// (`2026-10-23`). Reading that one product at a time needed a request per product
/// and left the screen with a total it could not trust; this answers it once, from
/// the same authority `position` reads (`stock_levels.total_cost_minor`, with a
/// legacy FIFO position reported at its summed layers).
///
/// Requires `Permission::ManageInventory` **and** `Permission::ViewCostAndProfit`:
/// it is a cost figure, not a quantity.
pub struct StockValueView {
    /// Cost of everything on hand, in piastres.
    pub value_minor: i64,
    /// Pieces on hand across every product that has any.
    pub quantity: i64,
    /// How many products those pieces belong to.
    pub products: i64,
}

pub async fn stock_value(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<StockValueView, StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    session.authorize(Permission::ViewCostAndProfit)?;

    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    let ids = repo::list_active_product_ids(&mut conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let mut value_minor = 0i64;
    let mut quantity = 0i64;
    let mut products = 0i64;
    for id in ids {
        let stored = load_position(&mut conn, &id).await?;
        let layers = repo::list_layers(&mut conn, &id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        // Same reading as `position()`, so the total and the per-product figure
        // can never disagree.
        let (on_hand, total_cost_minor) = match legacy_average(&id, stored.as_ref(), layers)? {
            Some(average) => (average.on_hand, average.total_cost_minor),
            None => (
                stored.as_ref().map(|position| position.quantity).unwrap_or(0),
                stored
                    .as_ref()
                    .and_then(|position| position.total_cost_minor)
                    .unwrap_or(0),
            ),
        };
        if on_hand > 0 {
            products += 1;
            quantity += on_hand;
            value_minor += total_cost_minor;
        }
    }

    Ok(StockValueView {
        value_minor,
        quantity,
        products,
    })
}

/// One delivery that came in: what, how many, at what cost, from whom.
pub struct ReceiptRow {
    pub id: String,
    pub product_id: String,
    pub product_name: String,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub supplier_name: Option<String>,
    pub occurred_at: i64,
    /// `'supplier'` for a purchase, `'opening'` for stock already on the shelf.
    pub receipt_kind: Option<String>,
    /// The delivery this line belongs to — several lines share one (`0035`).
    pub document_id: Option<String>,
    /// The supplier's invoice/reference number, as typed (`0035`).
    pub document_ref: Option<String>,
    /// The day the goods were bought, `YYYY-MM-DD` (`0035`).
    pub purchase_date: Option<String>,
    /// The note typed on the delivery (`0035`).
    pub note: Option<String>,
}

/// The receiving log, newest first — the deliveries, not the sales (`2026-11-02`).
///
/// Requires `Permission::ManageInventory`. The cost is zeroed for an operator who
/// may not see cost, exactly as `list_all_units_in_stock` does.
pub async fn list_receipts(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    limit: i64,
    product_id: Option<&str>,
) -> Result<Vec<ReceiptRow>, StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let can_view_cost = session.is_manager_account();
    let limit = limit.clamp(1, 500);

    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    let rows = repo::list_receipts(&mut conn, limit, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let mut out: Vec<ReceiptRow> = rows
        .into_iter()
        .map(|r| ReceiptRow {
            id: r.id,
            product_id: r.product_id,
            product_name: r.product_name,
            quantity: r.quantity,
            unit_cost_minor: r.unit_cost_minor,
            supplier_name: r.supplier_name,
            occurred_at: r.occurred_at,
            receipt_kind: r.receipt_kind,
            document_id: r.document_id,
            document_ref: r.document_ref,
            purchase_date: r.purchase_date,
            note: r.note,
        })
        .collect();
    if !can_view_cost {
        for r in &mut out {
            r.unit_cost_minor = 0;
        }
    }
    Ok(out)
}

/// One product's physical count input during a Stock Count reconciliation (`ADR-034`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountItemInput {
    pub product_id: String,
    pub counted_quantity: i64,
    /// Specific `in_stock` unit IDs confirmed missing during the IMEI scan count.
    pub missing_unit_ids: Vec<String>,
    /// Optional fallback unit cost in piastres when a surplus is found on a 0-stock item.
    pub unit_cost_minor: Option<i64>,
}

/// Summary of what a Stock Count reconciliation changed (`ADR-034`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountReconcileOutcome {
    pub adjusted_products: usize,
    pub retired_units: usize,
    pub net_quantity_delta: i64,
    pub net_cost_delta_minor: i64,
    /// The count session the movements were linked to, when one was given.
    pub session_id: Option<String>,
}

/// One counted product inside a count session: the count itself plus the
/// balance frozen when counting started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountSessionItem {
    pub item: StockCountItemInput,
    /// Balance at count start. `Some` makes approval refuse the whole count
    /// when the live balance moved since — a sale or receipt during counting
    /// must never be booked as a false shortage or surplus, and the counted
    /// figure is an absolute shelf reading, so there is no safe arithmetic
    /// adjustment: the changed products are named for a recount instead.
    /// `None` keeps the old absolute behaviour (single-item corrections).
    pub expected_quantity: Option<i64>,
    /// Stock movements recorded for this product when counting started.
    /// `Some` makes approval refuse when the movement count changed even
    /// if the balance returned to the same figure (sale + return during
    /// counting — ABA), which a quantity comparison cannot see.
    pub expected_movement_count: Option<i64>,
}

/// Did this product move under the count? Pure, so the rule is testable
/// without a database.
fn changed_during_count(
    expected_quantity: Option<i64>,
    current_quantity: i64,
    every_missing_unit_still_in_stock: bool,
) -> bool {
    match expected_quantity {
        None => false,
        Some(expected) => expected != current_quantity || !every_missing_unit_still_in_stock,
    }
}

/// ABA guard: any new movement since the snapshot is a change, even when
/// sale + return brought the quantity back to the frozen figure.
fn movements_changed(expected: Option<i64>, current: i64) -> bool {
    matches!(expected, Some(expected) if expected != current)
}

/// Manual/IMEI conflict: counted more than can physically be there while
/// the missing registered devices are absent.
fn manual_imei_conflict(counted_quantity: i64, on_hand: i64, missing_count: i64) -> bool {
    missing_count > 0 && counted_quantity > on_hand - missing_count
}

/// A session id is a short label (`SC-20261229-AB12`), never free prose: it
/// lands in `document_id`, the movement note and the audit JSON.
fn clean_session_id(session_id: Option<&str>) -> Result<Option<String>, StockServiceError> {
    match session_id {
        None => Ok(None),
        Some(raw) => {
            let clean = raw.trim();
            let valid = !clean.is_empty()
                && clean.chars().count() <= 64
                && clean
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if valid {
                Ok(Some(clean.to_owned()))
            } else {
                Err(StockError::AdjustmentReasonInvalid.into())
            }
        }
    }
}

/// The note written on every movement of one count approval, capped at the
/// column's 300 characters on a char boundary.
fn count_movement_note(session_id: &str, reason: &str, note: Option<&str>) -> String {
    let extra = note.map(str::trim).filter(|n| !n.is_empty());
    let full = match extra {
        Some(extra) => format!("جرد {session_id}: {reason} — {extra}"),
        None => format!("جرد {session_id}: {reason}"),
    };
    full.chars().take(300).collect::<String>().trim_end().to_owned()
}

/// Reconcile physical stock count discrepancies and missing IMEI units (`ADR-034`, Plan item 2.4).
///
/// `Sensitive`: requires `Permission::ManageInventory` and spends one Owner PIN
/// approval inside the transaction (`PLAN.md` §11: «الرصيد الافتتاحي والتسويات: بـPIN المالك، مع سبب»).
pub async fn reconcile_stock_count(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    reason: &str,
    items: &[StockCountItemInput],
) -> Result<StockCountReconcileOutcome, StockServiceError> {
    let session_items: Vec<StockCountSessionItem> = items
        .iter()
        .cloned()
        .map(|item| StockCountSessionItem {
            item,
            expected_quantity: None,
            expected_movement_count: None,
        })
        .collect();
    reconcile_stock_count_session(pool, tokens, reason, None, None, &session_items).await
}

/// One count session's approval: every movement it writes carries the
/// session id as `document_id` and the reason/note as `note` (`0064`), so
/// «جرد يوم كذا طلع إيه؟» is one ledger query. Atomic: the changed-during-
/// count check runs before the owner approval is spent and before any
/// write, and the whole batch commits or rolls back together.
pub async fn reconcile_stock_count_session(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    reason: &str,
    session_id: Option<&str>,
    note: Option<&str>,
    session_items: &[StockCountSessionItem],
) -> Result<StockCountReconcileOutcome, StockServiceError> {
    // Bound to the count session when there is one (the UI's main path);
    // a session-less single adjustment binds kind only, exactly.
    let count_operation = match session_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => {
            ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE).with_target(id)
        }
        None => ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE),
    };
    let (session, approval) = authorize(pool, tokens, Some(count_operation)).await?;
    let now = Timestamp::now();
    let actor = session.user_id();

    let clean_reason = reason.trim();
    if clean_reason.is_empty() || clean_reason.chars().count() > 300 {
        return Err(StockError::AdjustmentReasonInvalid.into());
    }
    let clean_session_id = clean_session_id(session_id)?;
    let movement_note = clean_session_id
        .as_deref()
        .map(|id| count_movement_note(id, clean_reason, note));
    let retired_note = match &clean_session_id {
        Some(id) => format!("جرد {id}: {clean_reason}"),
        None => format!("جرد: {clean_reason}"),
    };
    let items: Vec<&StockCountItemInput> =
        session_items.iter().map(|entry| &entry.item).collect();

    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;

    // Sale/receipt during counting: compare every frozen expectation with
    // the live balance BEFORE spending the owner approval or writing
    // anything. Any movement refuses the whole approval and names the
    // products to recount; the draft on the device is untouched.
    let mut changed_names: Vec<String> = Vec::new();
    let mut conflict_names: Vec<String> = Vec::new();
    for entry in session_items {
        let item = &entry.item;
        ensure_product(&mut tx, &item.product_id).await?;
        let current_quantity = load_position(&mut tx, &item.product_id)
            .await?
            .map(|position| position.quantity)
            .unwrap_or(0);
        // Conflict is checked for every item, session or not, before the
        // approval is spent: settlement must never clamp silently.
        if !item.missing_unit_ids.is_empty() {
            let in_stock = unit_repo::list_in_stock_for_product(&mut tx, &item.product_id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
            let missing_count = in_stock
                .iter()
                .filter(|unit| item.missing_unit_ids.iter().any(|id| id == &unit.id))
                .count() as i64;
            if manual_imei_conflict(item.counted_quantity, current_quantity, missing_count) {
                let name = supplier_repo::product_name(&mut tx, &item.product_id)
                    .await
                    .map_err(|_| DomainError::StorageUnavailable)?
                    .unwrap_or_else(|| item.product_id.clone());
                if !conflict_names.contains(&name) {
                    conflict_names.push(name);
                }
            }
        }
        if entry.expected_quantity.is_none() && entry.expected_movement_count.is_none() {
            continue;
        }
        let every_missing_still_in_stock = if item.missing_unit_ids.is_empty() {
            true
        } else {
            let in_stock = unit_repo::list_in_stock_for_product(&mut tx, &item.product_id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
            item.missing_unit_ids
                .iter()
                .all(|id| in_stock.iter().any(|unit| &unit.id == id))
        };
        let current_movement_count = repo::count_movements(&mut tx, &item.product_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        if changed_during_count(
            entry.expected_quantity,
            current_quantity,
            every_missing_still_in_stock,
        ) || movements_changed(entry.expected_movement_count, current_movement_count)
        {
            let name = supplier_repo::product_name(&mut tx, &item.product_id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?
                .unwrap_or_else(|| item.product_id.clone());
            if !changed_names.contains(&name) {
                changed_names.push(name);
            }
        }
    }
    if !conflict_names.is_empty() {
        return Err(StockError::CountManualImeiConflict {
            product_names: conflict_names,
        }
        .into());
    }
    if !changed_names.is_empty() {
        return Err(StockError::CountChangedDuringCount {
            product_names: changed_names,
        }
        .into());
    }

    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval).await?;

    let audit_session = clean_session_id
        .as_ref()
        .map_or(String::new(), |id| format!(r#","stock_count_session":"{id}""#));
    let mut adjusted_products = 0usize;
    let mut retired_units_total = 0usize;
    let mut net_quantity_delta = 0i64;
    let mut net_cost_delta_minor = 0i64;

    for item in &items {
        if item.counted_quantity < 0 {
            return Err(StockError::Cost(CostError::NegativeQuantity).into());
        }
        ensure_product(&mut tx, &item.product_id).await?;
        collapse_legacy_in_tx(&mut tx, &actor, &item.product_id, now).await?;
        let position = load_position(&mut tx, &item.product_id).await?;
        let current = average_position(&item.product_id, position.as_ref())?;
        let in_stock_units = unit_repo::list_in_stock_for_product(&mut tx, &item.product_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

        // Identify explicitly missing IMEI units that belong to this product and are in_stock.
        let explicit_missing: Vec<&UnitRecord> = in_stock_units
            .iter()
            .filter(|u| item.missing_unit_ids.iter().any(|mid| mid == &u.id))
            .collect();
        let explicit_missing_count = explicit_missing.len() as i64;

        // A counted quantity above `on_hand - explicit_missing` was already
        // refused as a manual/IMEI conflict above; never clamp it here into
        // a different shortage than the summary showed.
        let effective_counted = item.counted_quantity;

        let qty_delta = effective_counted - current.on_hand;
        if qty_delta == 0 && explicit_missing.is_empty() {
            continue;
        }

        if qty_delta < 0 {
            let remove_qty = -qty_delta;
            // Validate overall stock sufficiency.
            let _ = current.remove(remove_qty)?;

            // Retire explicitly missing IMEI units first.
            let mut explicit_cost: i64 = 0;
            for u in &explicit_missing {
                unit_repo::mark_retired_manual(&mut tx, &u.id, &retired_note)
                    .await
                    .map_err(|_| DomainError::StorageUnavailable)?;
                explicit_cost = explicit_cost
                    .checked_add(u.unit_cost_minor)
                    .ok_or(CostError::Overflow)?;
                retired_units_total += 1;
            }

            // Remaining units still in stock after explicit retirements:
            let remaining_units: Vec<&UnitRecord> = in_stock_units
                .iter()
                .filter(|u| !item.missing_unit_ids.iter().any(|mid| mid == &u.id))
                .collect();
            let remaining_reg_count = remaining_units.len() as i64;
            let remaining_reg_cost: i64 = remaining_units.iter().map(|u| u.unit_cost_minor).sum();

            let on_hand_after_explicit = current.on_hand - explicit_missing_count;
            let total_cost_after_explicit = (current.total_cost_minor - explicit_cost).max(0);
            let rem_remove = remove_qty - explicit_missing_count;

            let mut extra_cost_removed: i64 = 0;
            if rem_remove > 0 {
                if remaining_units.is_empty() {
                    let pos = AveragePosition::new(total_cost_after_explicit, on_hand_after_explicit)?;
                    let rem = pos.remove(rem_remove)?;
                    extra_cost_removed = rem.cost_removed_minor;
                } else {
                    let unreg_qty = (on_hand_after_explicit - remaining_reg_count).max(0);
                    let unreg_cost = (total_cost_after_explicit - remaining_reg_cost).max(0);
                    if rem_remove <= unreg_qty {
                        let unreg_pos = AveragePosition::new(unreg_cost, unreg_qty)?;
                        let rem = unreg_pos.remove(rem_remove)?;
                        extra_cost_removed = rem.cost_removed_minor;
                    } else {
                        let overflow = (rem_remove - unreg_qty) as usize;
                        let overflow_slice = &remaining_units[..overflow];
                        let overflow_cost: i64 =
                            overflow_slice.iter().map(|u| u.unit_cost_minor).sum();
                        for u in overflow_slice {
                            unit_repo::mark_retired_manual(&mut tx, &u.id, &retired_note)
                                .await
                                .map_err(|_| DomainError::StorageUnavailable)?;
                            retired_units_total += 1;
                        }
                        extra_cost_removed = unreg_cost
                            .checked_add(overflow_cost)
                            .ok_or(CostError::Overflow)?;
                    }
                }
            }

            let total_cost_removed = explicit_cost
                .checked_add(extra_cost_removed)
                .ok_or(CostError::Overflow)?
                .min(current.total_cost_minor);
            let final_total_cost = (current.total_cost_minor - total_cost_removed).max(0);
            let quoted_unit_cost = AveragePosition::new(total_cost_removed, remove_qty)?
                .unit_cost_minor()
                .unwrap_or(0);

            repo::upsert_position(
                &mut tx,
                &repo::StockPosition {
                    product_id: item.product_id.clone(),
                    quantity: effective_counted,
                    total_cost_minor: Some(final_total_cost),
                },
                &actor,
                now.as_millis(),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

            sales_repo::insert_movement(
                &mut tx,
                &MovementRecord {
                    id: uuid::Uuid::now_v7().to_string(),
                    product_id: item.product_id.clone(),
                    kind: "adjustment".to_owned(),
                    quantity_delta: -remove_qty,
                    unit_cost_minor: quoted_unit_cost,
                    cost_delta_minor: -total_cost_removed,
                    occurred_at: now.as_millis(),
                    actor_id: actor.as_str().to_owned(),
                    sale_id: None,
                    sale_line_id: None,
                    fifo_layer_id: None,
                    fifo_received_at: None,
                    reverses_movement_id: None,
                    supplier_name: None,
                    receipt_kind: None,
                    document_id: clean_session_id.clone(),
                    document_ref: None,
                    purchase_date: None,
                    note: movement_note.clone(),
                    supplier_id: None,
                    purchase_invoice_id: None,
                },
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

            audit::append(
                &mut tx,
                actor.clone(),
                audit::event::STOCK_REMOVED,
                now,
                Some(format!(
                    r#"{{"product":"{}","quantity":{},"cost_minor":{},"method":"{}","on_hand":{},"reason":"{}"{}{}}}"#,
                    item.product_id,
                    remove_qty,
                    total_cost_removed,
                    QUANTITY_COST_METHOD,
                    effective_counted,
                    clean_reason.replace('"', "\\\""),
                    approved_by
                        .as_ref()
                        .map_or(String::new(), |id| format!(r#","approved_by":"{id}""#)),
                    audit_session.clone()
                )),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

            adjusted_products += 1;
            net_quantity_delta -= remove_qty;
            net_cost_delta_minor -= total_cost_removed;
        } else if qty_delta > 0 {
            let add_qty = qty_delta;
            let unit_cost = match current.unit_cost_minor() {
                Some(unit_cost) => unit_cost,
                None => match item.unit_cost_minor {
                    Some(unit_cost) if unit_cost > 0 => unit_cost,
                    _ => return Err(StockError::CountUnitCostRequired.into()),
                },
            };
            let updated = current.receive(add_qty, unit_cost)?;
            let cost_added = updated
                .total_cost_minor
                .checked_sub(current.total_cost_minor)
                .ok_or(CostError::Overflow)?;

            repo::upsert_position(
                &mut tx,
                &repo::StockPosition {
                    product_id: item.product_id.clone(),
                    quantity: updated.on_hand,
                    total_cost_minor: Some(updated.total_cost_minor),
                },
                &actor,
                now.as_millis(),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

            sales_repo::insert_movement(
                &mut tx,
                &MovementRecord {
                    id: uuid::Uuid::now_v7().to_string(),
                    product_id: item.product_id.clone(),
                    kind: "adjustment".to_owned(),
                    quantity_delta: add_qty,
                    unit_cost_minor: unit_cost,
                    cost_delta_minor: cost_added,
                    occurred_at: now.as_millis(),
                    actor_id: actor.as_str().to_owned(),
                    sale_id: None,
                    sale_line_id: None,
                    fifo_layer_id: None,
                    fifo_received_at: None,
                    reverses_movement_id: None,
                    supplier_name: None,
                    receipt_kind: None,
                    document_id: clean_session_id.clone(),
                    document_ref: None,
                    purchase_date: None,
                    note: movement_note.clone(),
                    supplier_id: None,
                    purchase_invoice_id: None,
                },
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

            shortage_repo::resolve_shortages_for_product(&mut tx, &item.product_id, now.as_millis())
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;

            audit::append(
                &mut tx,
                actor.clone(),
                audit::event::STOCK_RECEIVED,
                now,
                Some(format!(
                    r#"{{"product":"{}","quantity":{},"unit_cost_minor":{},"method":"{}","on_hand":{},"supplier":null,"reason":"{}"{}{}}}"#,
                    item.product_id,
                    add_qty,
                    unit_cost,
                    QUANTITY_COST_METHOD,
                    updated.on_hand,
                    clean_reason.replace('"', "\\\""),
                    approved_by
                        .as_ref()
                        .map_or(String::new(), |id| format!(r#","approved_by":"{id}""#)),
                    audit_session.clone()
                )),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;

            adjusted_products += 1;
            net_quantity_delta += add_qty;
            net_cost_delta_minor += cost_added;
        }
    }

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(StockCountReconcileOutcome {
        adjusted_products,
        retired_units: retired_units_total,
        net_quantity_delta,
        net_cost_delta_minor,
        session_id: clean_session_id,
    })
}



/// One merchant on the quick list, with what is owed to them (`0060`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplierView {
    pub id: String,
    pub name: String,
    pub phone: Option<String>,
    pub note: Option<String>,
    pub invoice_count: i64,
    pub total_minor: i64,
    pub paid_minor: i64,
    /// Derived, never stored: `total_minor - paid_minor`.
    pub balance_minor: i64,
    pub last_purchase_date: Option<String>,
}

impl From<supplier_repo::SupplierSummaryRecord> for SupplierView {
    fn from(record: supplier_repo::SupplierSummaryRecord) -> Self {
        Self {
            balance_minor: record.total_minor - record.paid_minor,
            id: record.id,
            name: record.name,
            phone: record.phone,
            note: record.note,
            invoice_count: record.invoice_count,
            total_minor: record.total_minor,
            paid_minor: record.paid_minor,
            last_purchase_date: record.last_purchase_date,
        }
    }
}

/// The merchant quick list, most recently bought from first (`0060`).
///
/// Requires `Permission::ManageInventory`. The money figures are zeroed for
/// an operator who may not see cost, exactly as `list_receipts` does.
pub async fn list_suppliers(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<Vec<SupplierView>, StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let can_view_cost = session.is_manager_account();

    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    let rows = supplier_repo::list_supplier_summaries(&mut conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let mut out: Vec<SupplierView> = rows.into_iter().map(SupplierView::from).collect();
    if !can_view_cost {
        for supplier in &mut out {
            supplier.total_minor = 0;
            supplier.paid_minor = 0;
            supplier.balance_minor = 0;
        }
    }
    Ok(out)
}

/// Add a merchant to the quick list, or return the one already there (`0060`).
///
/// Idempotent by normalised name: adding «النور» twice — in any spacing or
/// case — returns the existing merchant unchanged rather than a duplicate the
/// operator would have to tell apart at the shelf. `Routine`:
/// `ManageInventory` only, no owner PIN for writing a name down.
pub async fn create_supplier(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    name: &str,
    phone: Option<&str>,
    note: Option<&str>,
) -> Result<SupplierView, StockServiceError> {
    let name = SupplierName::parse(name)?;
    let phone = clean_supplier_text(phone, 40)?;
    let note = clean_supplier_text(note, 300)?;

    let (session, _) = authorize(pool, tokens, None).await?;
    let now = Timestamp::now();
    let actor = session.user_id();
    let name_key = supplier_name_key(name.as_str());

    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    let existing = supplier_repo::find_supplier_by_name_key(&mut tx, &name_key)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let supplier_id = match existing {
        Some(record) => record.id,
        None => {
            let id = uuid::Uuid::now_v7().to_string();
            supplier_repo::insert_supplier(
                &mut tx,
                &id,
                &supplier_display_name(name.as_str()),
                &name_key,
                phone.as_deref(),
                note.as_deref(),
                &actor.as_str(),
                now.as_millis(),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
            audit::append(
                &mut tx,
                actor,
                audit::event::SUPPLIER_CREATED,
                now,
                Some(format!(r#"{{"supplier":"{id}"}}"#)),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
            id
        }
    };
    // Read back through the summary query, inside the transaction, so the
    // caller gets exactly the row `list_suppliers` would show — including an
    // existing merchant's invoices and balance.
    let summaries = supplier_repo::list_supplier_summaries(&mut tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let view = summaries
        .into_iter()
        .find(|record| record.id == supplier_id)
        .map(SupplierView::from)
        .ok_or(DomainError::StorageUnavailable)?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(view)
}

/// An optional merchant label: blank means none, over-long is refused.
fn clean_supplier_text(
    raw: Option<&str>,
    max_chars: usize,
) -> Result<Option<String>, StockServiceError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars {
        return Err(StockError::SupplierContactInvalid.into());
    }
    Ok(Some(trimmed.to_owned()))
}

/// One purchase invoice with its lines, as the history reads it (`0060`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseInvoiceView {
    pub id: String,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
    pub document_ref: Option<String>,
    pub purchase_date: Option<String>,
    pub total_minor: i64,
    pub paid_minor: i64,
    /// Derived, never stored: `total_minor - paid_minor`.
    pub balance_minor: i64,
    pub note: Option<String>,
    pub created_at: i64,
    pub line_count: i64,
    pub total_quantity: i64,
    pub lines: Vec<PurchaseInvoiceLineView>,
    /// Later payments against this invoice (`0061`), oldest first.
    /// `paid_minor` above already includes them.
    pub payments: Vec<SupplierPaymentView>,
}

/// One later payment against a purchase invoice (`0061`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplierPaymentView {
    pub id: String,
    pub amount_minor: i64,
    pub method: Option<String>,
    pub note: Option<String>,
    pub created_at: i64,
}

/// One line of a purchase invoice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseInvoiceLineView {
    pub product_id: String,
    pub product_name: String,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub line_total_minor: i64,
}

/// Purchase invoices, newest first, each with its lines (`0060`).
///
/// Requires `Permission::ManageInventory`. Money is zeroed for an operator
/// who may not see cost, exactly as `list_receipts` does; quantities and
/// names stay, because «جالي إيه من مين» is not a cost figure.
pub async fn list_purchase_invoices(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    limit: i64,
    offset: i64,
) -> Result<Vec<PurchaseInvoiceView>, StockServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageInventory)?;
    let can_view_cost = session.is_manager_account();
    let limit = limit.clamp(1, 500);
    let offset = offset.clamp(0, 1_000_000);

    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    let invoices = supplier_repo::list_purchase_invoices(&mut conn, limit, offset)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let lines = supplier_repo::list_purchase_invoice_lines(&mut conn, limit, offset)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let payments = supplier_repo::list_supplier_payments(&mut conn, limit, offset)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let mut out: Vec<PurchaseInvoiceView> = invoices
        .into_iter()
        .map(|invoice| PurchaseInvoiceView {
            balance_minor: invoice.total_minor - invoice.paid_minor,
            id: invoice.id,
            supplier_id: invoice.supplier_id,
            supplier_name: invoice.supplier_name,
            document_ref: invoice.document_ref,
            purchase_date: invoice.purchase_date,
            total_minor: invoice.total_minor,
            paid_minor: invoice.paid_minor,
            note: invoice.note,
            created_at: invoice.created_at,
            line_count: 0,
            total_quantity: 0,
            lines: Vec::new(),
            payments: Vec::new(),
        })
        .collect();
    for line in lines {
        if let Some(invoice) = out.iter_mut().find(|view| view.id == line.purchase_invoice_id) {
            invoice.line_count += 1;
            invoice.total_quantity += line.quantity;
            invoice.lines.push(PurchaseInvoiceLineView {
                product_id: line.product_id,
                product_name: line.product_name,
                quantity: line.quantity,
                unit_cost_minor: line.unit_cost_minor,
                line_total_minor: line.line_total_minor,
            });
        }
    }
    for payment in payments {
        if let Some(invoice) = out
            .iter_mut()
            .find(|view| view.id == payment.purchase_invoice_id)
        {
            invoice.payments.push(SupplierPaymentView {
                id: payment.id,
                amount_minor: payment.amount_minor,
                method: payment.method,
                note: payment.note,
                created_at: payment.created_at,
            });
        }
    }
    if !can_view_cost {
        for invoice in &mut out {
            invoice.total_minor = 0;
            invoice.paid_minor = 0;
            invoice.balance_minor = 0;
            for line in &mut invoice.lines {
                line.unit_cost_minor = 0;
                line.line_total_minor = 0;
            }
            for payment in &mut invoice.payments {
                payment.amount_minor = 0;
            }
        }
    }
    Ok(out)
}

/// Record a later payment against a purchase invoice (`0061`): the merchant
/// was owed, now he is owed less. Append-only, overpayment refused, and no
/// drawer or shift is asked for — settling a merchant is a fact about the
/// invoice, not about whether the till was counted. `Routine` like receiving:
/// `ManageInventory` only, a seller is refused by permission.
pub async fn record_supplier_payment(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    purchase_invoice_id: &str,
    amount_minor: i64,
    method: Option<&str>,
    note: Option<&str>,
) -> Result<PurchaseInvoiceView, StockServiceError> {
    if amount_minor <= 0 {
        return Err(StockError::PurchasePaidInvalid.into());
    }
    let method = match method.map(str::trim).filter(|raw| !raw.is_empty()) {
        None => None,
        Some(raw @ ("cash" | "vodafone_cash" | "instapay" | "card" | "bank" | "other")) => {
            Some(raw.to_owned())
        }
        Some(_) => return Err(StockError::PurchasePaidInvalid.into()),
    };
    let note = clean_supplier_text(note, RECEIPT_NOTE_MAX_CHARS)?;

    let (session, _) = authorize(pool, tokens, None).await?;
    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    let invoice = supplier_repo::find_purchase_invoice(&mut tx, purchase_invoice_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(StockError::PurchaseInvoiceNotFound)?;
    let balance_before = invoice.total_minor - invoice.paid_minor;
    if amount_minor > balance_before {
        return Err(StockError::PurchasePaidInvalid.into());
    }
    let payment = supplier_repo::SupplierPaymentRecord {
        id: uuid::Uuid::now_v7().to_string(),
        purchase_invoice_id: invoice.id.clone(),
        amount_minor,
        method,
        note,
        created_at: now.as_millis(),
    };
    supplier_repo::insert_supplier_payment(&mut tx, &payment, &actor.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    audit::append(
        &mut tx,
        actor.clone(),
        audit::event::SUPPLIER_PAYMENT_RECORDED,
        now,
        Some(
            serde_json::json!({
                "purchase_invoice": invoice.id,
                "supplier": invoice.supplier_id,
                "amount_minor": amount_minor,
                "method": payment.method,
                "balance_minor": balance_before - amount_minor,
            })
            .to_string(),
        ),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    // Read back through the list's own window shape: the caller gets the
    // invoice exactly as «فواتير الشراء» will show it, payments included.
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    let updated = supplier_repo::find_purchase_invoice(&mut conn, purchase_invoice_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(StockError::PurchaseInvoiceNotFound)?;
    let payments = supplier_repo::list_supplier_payments(&mut conn, 500, 0)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .into_iter()
        .filter(|row| row.purchase_invoice_id == purchase_invoice_id)
        .map(|row| SupplierPaymentView {
            id: row.id,
            amount_minor: row.amount_minor,
            method: row.method,
            note: row.note,
            created_at: row.created_at,
        })
        .collect();
    let lines = supplier_repo::list_purchase_invoice_lines(&mut conn, 500, 0)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .into_iter()
        .filter(|row| row.purchase_invoice_id == purchase_invoice_id)
        .map(|row| PurchaseInvoiceLineView {
            product_id: row.product_id,
            product_name: row.product_name,
            quantity: row.quantity,
            unit_cost_minor: row.unit_cost_minor,
            line_total_minor: row.line_total_minor,
        })
        .collect::<Vec<_>>();
    Ok(PurchaseInvoiceView {
        balance_minor: updated.total_minor - updated.paid_minor,
        line_count: lines.len() as i64,
        total_quantity: lines.iter().map(|line| line.quantity).sum(),
        id: updated.id,
        supplier_id: updated.supplier_id,
        supplier_name: updated.supplier_name,
        document_ref: updated.document_ref,
        purchase_date: updated.purchase_date,
        total_minor: updated.total_minor,
        paid_minor: updated.paid_minor,
        note: updated.note,
        created_at: updated.created_at,
        lines,
        payments,
    })
}

/// What the owner is changing about one item's stock (`0060`).
///
/// Every field is optional and means «leave it» when absent. Clearing a sale
/// price or a merchant is its own flag rather than a nested `Option`, so the
/// wire shape stays unambiguous: `sale_price_minor: Some(0)` is «free»,
/// `clear_sale_price: true` is «no price yet», and both together is refused.
#[derive(Debug, Clone, Default)]
pub struct OwnerEditInput {
    /// The quantity that should be on hand afterwards.
    pub quantity: Option<i64>,
    /// The wholesale unit cost. With a surplus it prices the added pieces;
    /// with no quantity change it revalues the shelf
    /// (`total = quantity * unit_cost`); on an empty shelf it becomes the
    /// item's default cost. Either way it is remembered as the default cost.
    pub unit_cost_minor: Option<i64>,
    pub sale_price_minor: Option<i64>,
    pub clear_sale_price: bool,
    pub supplier_id: Option<String>,
    pub clear_supplier: bool,
    /// Why, in the owner's words. Required: a figure changed by hand without
    /// a delivery or a sale must say why, in the audit trail.
    pub reason: String,
    /// The descriptive half of the same form — name, disposition, barcode,
    /// category — applied in this same transaction, so one save is one
    /// commit. Absent means «leave it»; `barcode: Some(None)` clears it and
    /// `category_id: Some(None)` takes the item out of its category.
    pub name: Option<String>,
    pub disposition: Option<Disposition>,
    pub barcode: Option<Option<String>>,
    pub category_id: Option<Option<String>>,
    /// A phone model's own details, edited in the same save. Absent leaves
    /// them; present replaces all five (nulls clear), triggers validate.
    pub phone: Option<PhoneEdit>,
}

/// Brand/model/type/storage/RAM of a phone product, as the owner typed them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneEdit {
    pub brand_id: Option<String>,
    pub model: Option<String>,
    pub device_type: Option<String>,
    pub storage_gb: Option<i64>,
    pub ram_gb: Option<i64>,
}

/// The item's position after an owner edit (`0060`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerEditOutcome {
    pub product_id: String,
    /// The name after the edit, so the screen's confirmation names the item
    /// as it now reads.
    pub name: String,
    pub quantity: i64,
    pub total_cost_minor: Option<i64>,
    pub effective_cost_minor: i64,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
    pub sale_price_minor: Option<i64>,
    pub registered_unit_count: i64,
}

/// The owner edits one item directly: quantity, wholesale cost, sale price,
/// merchant (`0060`).
///
/// `Sensitive`: `ManageInventory` plus one owner PIN approval, spent inside
/// the transaction. A seller is refused by the permission before the PIN is
/// ever asked for. Everything commits together or not at all, and one
/// `stock_owner_edited` audit row carries the reason and the old/new figures.
///
/// A quantity change is an adjustment movement, so the ledger still sums to
/// the shelf: a surplus is priced at the supplied unit cost or the current
/// average, a deficit removes cost proportionally and retires the oldest
/// registered units past the new quantity, exactly as a stock count does.
/// A cost change with no quantity change revalues the shelf; it writes no
/// movement (the ledger refuses a zero-quantity row), so the audit row is
/// its record.
pub async fn owner_edit_stock(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    product_id: &str,
    input: &OwnerEditInput,
) -> Result<OwnerEditOutcome, StockServiceError> {
    let reason = input.reason.trim();
    if reason.is_empty() || reason.chars().count() > RECEIPT_NOTE_MAX_CHARS {
        return Err(StockError::AdjustmentReasonInvalid.into());
    }
    if let Some(quantity) = input.quantity {
        if quantity < 0 {
            return Err(CostError::NegativeQuantity.into());
        }
    }
    if let Some(unit_cost) = input.unit_cost_minor {
        if unit_cost < 0 {
            return Err(CostError::NegativeTotal.into());
        }
    }
    if input.clear_sale_price && input.sale_price_minor.is_some() {
        return Err(CatalogError::PriceNegative.into());
    }
    if let Some(price) = input.sale_price_minor {
        if price < 0 {
            return Err(CatalogError::PriceNegative.into());
        }
    }
    if input.clear_supplier && input.supplier_id.is_some() {
        return Err(StockError::SupplierConflict.into());
    }
    if let Some(phone) = &input.phone {
        if let Some(kind) = &phone.device_type {
            if kind != "touch" && kind != "keypad" {
                return Err(CatalogError::PriceNegative.into());
            }
        }
        if phone.storage_gb.is_some_and(|v| v <= 0) || phone.ram_gb.is_some_and(|v| v <= 0) {
            return Err(CatalogError::PriceNegative.into());
        }
    }

    let (session, approval) = authorize(
        pool,
        tokens,
        Some(
            ApprovalOperation::new(approval_kind::STOCK_OWNER_EDIT).with_target(product_id),
        ),
    )
    .await?;
    let now = Timestamp::now();
    let actor = session.user_id();

    let mut tx = pool.begin().await.map_err(|_| DomainError::StorageUnavailable)?;
    let approved_by = approval_service::consume_in_tx(&mut tx, &session, approval).await?;

    ensure_product(&mut tx, product_id).await?;
    // The descriptive half first, in this transaction: a barcode that
    // belongs to another item refuses the whole edit — quantity, cost,
    // price, merchant and the PIN approval all roll back with it, instead
    // of the money moving and the name failing behind it.
    let edited_name = if input.name.is_some()
        || input.disposition.is_some()
        || input.barcode.is_some()
        || input.category_id.is_some()
    {
        let product_uuid =
            uuid::Uuid::parse_str(product_id).map_err(|_| StockError::ProductNotFound)?;
        let updated = catalog_product::update_in_tx(
            &mut tx,
            &session,
            ProductId::from_uuid(product_uuid),
            catalog_product::ProductPatch {
                name: input.name.clone(),
                disposition: input.disposition,
                barcode: input.barcode.clone(),
                // The price is this edit's own field, with its history row
                // below; the catalogue patch must not write it twice.
                sale_price_minor: None,
                category: match &input.category_id {
                    None => None,
                    Some(None) => Some(None),
                    Some(Some(raw)) => Some(Some(parse_department(raw)?)),
                },
            },
        )
        .await?;
        Some(updated.name.as_str().to_owned())
    } else {
        None
    };
    if let Some(phone) = &input.phone {
        // Same transaction: a bad brand/type rolls the whole edit back.
        brand_repo::replace_phone_details(
            &mut tx,
            product_id,
            phone.brand_id.as_deref(),
            phone.model.as_deref().map(str::trim).filter(|m| !m.is_empty()),
            phone.device_type.as_deref(),
            phone.storage_gb,
            phone.ram_gb,
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }
    collapse_legacy_in_tx(&mut tx, &actor, product_id, now).await?;
    let stored = load_position(&mut tx, product_id).await?;
    let row_existed = stored.is_some();
    let current = average_position(product_id, stored.as_ref())?;
    let fields = supplier_repo::product_stock_fields(&mut tx, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(StockError::ProductNotFound)?;

    // The merchant the edit names, resolved before anything is written.
    let new_supplier: Option<Option<supplier_repo::SupplierRecord>> =
        if input.clear_supplier {
            Some(None)
        } else if let Some(id) = &input.supplier_id {
            let record = supplier_repo::find_supplier_by_id(&mut tx, id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?
                .ok_or(StockError::SupplierNotFound)?;
            Some(Some(record))
        } else {
            None
        };

    let target_quantity = input.quantity.unwrap_or(current.on_hand);
    let delta = target_quantity - current.on_hand;
    let mut final_total = current.total_cost_minor;
    let mut position_written = false;

    if delta > 0 {
        // A surplus is priced at the cost the owner stated, else the shelf's
        // own average, else the item's remembered default cost. With none of
        // the three the pieces would enter at an invented value, so refuse.
        let unit_cost = match input.unit_cost_minor {
            Some(unit_cost) => unit_cost,
            None => current
                .unit_cost_minor()
                .or(fields.default_cost_minor)
                .ok_or(StockError::CountUnitCostRequired)?,
        };
        let updated = current.receive(delta, unit_cost)?;
        final_total = updated.total_cost_minor;
        repo::upsert_position(
            &mut tx,
            &repo::StockPosition {
                product_id: product_id.to_owned(),
                quantity: target_quantity,
                total_cost_minor: Some(final_total),
            },
            &actor,
            now.as_millis(),
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
        position_written = true;
        sales_repo::insert_movement(
            &mut tx,
            &MovementRecord {
                id: uuid::Uuid::now_v7().to_string(),
                product_id: product_id.to_owned(),
                kind: "adjustment".to_owned(),
                quantity_delta: delta,
                unit_cost_minor: unit_cost,
                cost_delta_minor: final_total - current.total_cost_minor,
                occurred_at: now.as_millis(),
                actor_id: actor.as_str().to_owned(),
                sale_id: None,
                sale_line_id: None,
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
        shortage_repo::resolve_shortages_for_product(&mut tx, product_id, now.as_millis())
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    } else if delta < 0 {
        // The same consumption a stock count uses: proportional cost, and
        // the oldest registered units past the new quantity are retired.
        let removal = remove_in_tx(&mut tx, &actor, product_id, -delta, now).await?;
        for unit_id in &removal.retired_unit_ids {
            unit_repo::mark_retired_manual(&mut tx, unit_id, reason)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
        }
        // A stated wholesale cost revalues what remains; without one the
        // proportional remainder stands.
        final_total = match input.unit_cost_minor {
            Some(unit_cost) => target_quantity
                .checked_mul(unit_cost)
                .ok_or(CostError::Overflow)?,
            None => current.total_cost_minor - removal.cost_removed_minor,
        };
        if input.unit_cost_minor.is_some() {
            repo::upsert_position(
                &mut tx,
                &repo::StockPosition {
                    product_id: product_id.to_owned(),
                    quantity: target_quantity,
                    total_cost_minor: Some(final_total),
                },
                &actor,
                now.as_millis(),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        }
        position_written = true;
        let quoted = removal
            .segments
            .first()
            .map(|segment| segment.unit_cost_minor)
            .unwrap_or(0);
        sales_repo::insert_movement(
            &mut tx,
            &MovementRecord {
                id: uuid::Uuid::now_v7().to_string(),
                product_id: product_id.to_owned(),
                kind: "adjustment".to_owned(),
                quantity_delta: delta,
                unit_cost_minor: quoted,
                // The whole cost change, so the ledger still sums to the
                // shelf even when the remainder was revalued in the same edit.
                cost_delta_minor: final_total - current.total_cost_minor,
                occurred_at: now.as_millis(),
                actor_id: actor.as_str().to_owned(),
                sale_id: None,
                sale_line_id: None,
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
    } else if let Some(unit_cost) = input.unit_cost_minor {
        // No quantity change: the stated wholesale cost revalues the shelf.
        // On an empty shelf there is nothing to revalue, so the figure is
        // remembered as the default cost below instead.
        if target_quantity > 0 {
            final_total = target_quantity
                .checked_mul(unit_cost)
                .ok_or(CostError::Overflow)?;
            repo::upsert_position(
                &mut tx,
                &repo::StockPosition {
                    product_id: product_id.to_owned(),
                    quantity: target_quantity,
                    total_cost_minor: Some(final_total),
                },
                &actor,
                now.as_millis(),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
            position_written = true;
        }
    }

    // The stated wholesale cost is also the item's remembered default, so a
    // later surplus on an empty shelf starts from the owner's figure.
    if let Some(unit_cost) = input.unit_cost_minor {
        supplier_repo::set_product_default_cost(
            &mut tx,
            product_id,
            Some(unit_cost),
            &actor.as_str(),
            now.as_millis(),
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    // Sale price, with its history row in this transaction exactly as
    // `update_product` writes it — and only when the price actually moved.
    let old_price = fields.sale_price_minor;
    let new_price = if input.clear_sale_price {
        Some(None)
    } else {
        input.sale_price_minor.map(Some)
    };
    if let Some(new_price) = new_price {
        if new_price != old_price {
            supplier_repo::set_product_sale_price(
                &mut tx,
                product_id,
                new_price,
                &actor.as_str(),
                now.as_millis(),
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
            let product_uuid = uuid::Uuid::parse_str(product_id)
                .map_err(|_| StockError::ProductNotFound)?;
            product_repo::insert_price_history(
                &mut tx,
                ProductId::from_uuid(product_uuid),
                old_price,
                new_price,
                actor.clone(),
                now,
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        }
    }

    if let Some(supplier) = &new_supplier {
        supplier_repo::set_product_supplier(
            &mut tx,
            product_id,
            supplier.as_ref().map(|record| record.id.as_str()),
            &actor.as_str(),
            now.as_millis(),
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let (final_supplier_id, final_supplier_name) = match &new_supplier {
        Some(Some(record)) => (Some(record.id.clone()), Some(record.name.clone())),
        Some(None) => (None, None),
        None => (fields.supplier_id.clone(), fields.supplier_name.clone()),
    };
    let final_price = new_price.unwrap_or(old_price);
    let total_cost_minor = if position_written || row_existed {
        Some(final_total)
    } else {
        None
    };

    audit::append(
        &mut tx,
        actor.clone(),
        audit::event::STOCK_OWNER_EDITED,
        now,
        Some(
            serde_json::json!({
                "product": product_id,
                "reason": reason,
                "approved_by": approved_by.as_ref().map(|id| id.as_str()),
                "old": {
                    "quantity": current.on_hand,
                    "total_cost_minor": if row_existed { Some(current.total_cost_minor) } else { None },
                    "unit_cost_minor": current.unit_cost_minor(),
                    "sale_price_minor": old_price,
                    "supplier_id": fields.supplier_id,
                },
                "new": {
                    "quantity": target_quantity,
                    "total_cost_minor": total_cost_minor,
                    "unit_cost_minor": input.unit_cost_minor,
                    "sale_price_minor": final_price,
                    "supplier_id": final_supplier_id,
                },
            })
            .to_string(),
        ),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    let registered_unit_count = supplier_repo::count_registered_units(&mut tx, product_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let final_name = match edited_name {
        Some(name) => name,
        None => {
            let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
            supplier_repo::product_name(&mut conn, product_id)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?
                .ok_or(StockError::ProductNotFound)?
        }
    };
    Ok(OwnerEditOutcome {
        product_id: product_id.to_owned(),
        name: final_name,
        quantity: target_quantity,
        effective_cost_minor: total_cost_minor.unwrap_or(0),
        total_cost_minor,
        supplier_id: final_supplier_id,
        supplier_name: final_supplier_name,
        sale_price_minor: final_price,
        registered_unit_count,
    })
}

#[cfg(test)]
mod stock_count_session_tests {
    use super::{
        changed_during_count, clean_session_id, count_movement_note, manual_imei_conflict,
        movements_changed,
    };

    #[test]
    fn a_sale_during_counting_is_a_change_not_a_shortage() {
        // Counted against 5 on hand; a sale took the live balance to 4.
        assert!(changed_during_count(Some(5), 4, true));
        // A receipt during counting is equally a change.
        assert!(changed_during_count(Some(5), 6, true));
        // Nothing moved: approval may proceed.
        assert!(!changed_during_count(Some(5), 5, true));
        // A missing IMEI unit that is no longer in stock (sold mid-count)
        // is a change even when the quantity happens to match.
        assert!(changed_during_count(Some(5), 5, false));
        // No frozen expectation (single-item correction): old behaviour.
        assert!(!changed_during_count(None, 4, false));
    }

    #[test]
    fn aba_and_manual_imei_conflict_are_changes_not_clamps() {
        // Sale + return during counting: quantity back to 5, movements moved.
        assert!(!changed_during_count(Some(5), 5, true));
        assert!(movements_changed(Some(3), 5));
        assert!(!movements_changed(Some(3), 3));
        assert!(!movements_changed(None, 9));
        // Counted 9 of 10, 5 registered missing: conflict, not shortage 1 or 5.
        assert!(manual_imei_conflict(9, 10, 5));
        assert!(manual_imei_conflict(12, 10, 5));
        assert!(!manual_imei_conflict(5, 10, 5));
        assert!(!manual_imei_conflict(3, 10, 5));
        assert!(!manual_imei_conflict(12, 10, 0));
    }

    #[test]
    fn session_ids_are_short_labels_and_notes_fit_the_column() {
        assert_eq!(
            clean_session_id(Some(" SC-20261229-AB12 ")).expect("valid"),
            Some("SC-20261229-AB12".to_owned())
        );
        assert_eq!(clean_session_id(None).expect("none"), None);
        assert!(clean_session_id(Some("")).is_err());
        assert!(clean_session_id(Some("جرد النهاردة")).is_err());
        assert!(clean_session_id(Some(&"x".repeat(65))).is_err());

        let note = count_movement_note("SC-20261229-AB12", "جرد دوري", Some("رف المستعمل"));
        assert_eq!(note, "جرد SC-20261229-AB12: جرد دوري — رف المستعمل");
        let long = count_movement_note("SC-1", &"س".repeat(400), None);
        assert!(long.chars().count() <= 300);
    }
}
