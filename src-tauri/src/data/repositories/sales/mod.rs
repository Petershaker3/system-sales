//! Sales persistence: sale documents, their lines, the movement ledger and the
//! reversal links.
//!
//! The only layer permitted to contain SQL for these tables. Functions take
//! `&mut SqliteConnection` so the same code serves a pooled call and a call
//! inside a transaction, matching the identity and catalogue repositories.
//!
//! Nothing here recomputes a snapshot. A sale line's name, price and cost are
//! written once and read back unchanged; the repository has no update or delete
//! for `sale_lines` at all, because a sale is a document and not a mutable row.

use sqlx::{Row, SqliteConnection};

use crate::domain::identity::UserId;

/// One sale-shaped document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleRecord {
    pub id: String,
    pub reference: String,
    pub occurred_at: i64,
    pub sold_by: String,
    /// `"sale"` or `"reversal"`.
    pub kind: String,
    pub reverses_sale_id: Option<String>,
    pub total_minor: i64,
    pub cost_total_minor: i64,
    /// Total discount on this sale in piastres (`ADR-021`).
    pub discount_minor: i64,
    /// Money added above the lines' net total (`0037`) — delivery, installation,
    /// rounding. `total_minor` already includes it; the discount does not.
    pub surcharge_minor: i64,
    /// Manager who approved an above-limit discount (`ADR-021`), if any.
    pub approved_by: Option<String>,
}

/// One immutable line of a sale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleLineRecord {
    pub id: String,
    pub sale_id: String,
    pub line_no: i64,
    pub product_id: String,
    pub product_name: String,
    pub disposition: String,
    pub quantity: i64,
    pub unit_selling_price_minor: i64,
    /// Line-level discount in piastres (`ADR-021`).
    pub discount_minor: i64,
    pub line_total_minor: i64,
    /// `None` for a FIFO line spanning layers of different unit cost; the exact
    /// `line_cost_minor` is the profit authority either way.
    pub unit_cost_minor: Option<i64>,
    pub line_cost_minor: i64,
    pub department_id: Option<String>,
    pub cost_method: String,
    /// The warranty the operator typed at sale time (D4/D8/D9): ISO calendar
    /// days, never recomputed and never inferred from a period.
    pub warranty_start: Option<String>,
    pub warranty_end: Option<String>,
    /// The serialized unit (`units.id`) sold on this line (`ADR-019`), if any.
    pub unit_id: Option<String>,
}

/// One row of the append-only movement ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovementRecord {
    pub id: String,
    pub product_id: String,
    /// `"receipt"`, `"adjustment"`, `"sale"` or `"sale_reversal"`.
    pub kind: String,
    pub quantity_delta: i64,
    pub unit_cost_minor: i64,
    pub cost_delta_minor: i64,
    pub occurred_at: i64,
    pub actor_id: String,
    pub sale_id: Option<String>,
    pub sale_line_id: Option<String>,
    pub fifo_layer_id: Option<String>,
    pub fifo_received_at: Option<i64>,
    pub reverses_movement_id: Option<String>,
    /// The supplier label on a receipt (P4b, decision D1). NULL for everything
    /// that is not a purchase — a sale, a reversal, a removal, an adjustment.
    pub supplier_name: Option<String>,
    /// `"supplier"` or `"opening"` on a receipt (`ADR-019`); NULL otherwise.
    pub receipt_kind: Option<String>,
    /// The delivery this receipt belongs to (`0035`). Several movements written
    /// by one «احفظ التوريد» share it, so the batch reads back as one page.
    pub document_id: Option<String>,
    /// The supplier's own invoice/reference number, as typed (`0035`).
    pub document_ref: Option<String>,
    /// The day the goods were bought, `YYYY-MM-DD` (`0035`). NULL means the
    /// ledger only knows when they were received.
    pub purchase_date: Option<String>,
    /// One free line about the delivery (`0035`).
    pub note: Option<String>,
    /// The merchant this receipt came from (`0060`). NULL for everything that
    /// is not a supplier purchase; the `supplier_name` snapshot above keeps
    /// the spelling of the day either way.
    pub supplier_id: Option<String>,
    /// The purchase invoice this receipt line belongs to (`0060`).
    pub purchase_invoice_id: Option<String>,
}

/// One payment row on a sale document (`ADR-020` §2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalePaymentRecord {
    pub id: String,
    pub sale_id: String,
    pub payment_no: i64,
    pub method: String,
    /// The shop wallet this money was collected into (`0030`). `None` for a method no wallet
    /// receives, and for the money of a shop that had no wallet linked to the method.
    pub wallet_id: Option<String>,
    pub amount_minor: i64,
    pub reference: Option<String>,
    pub occurred_at: i64,
}

pub async fn insert_sale(conn: &mut SqliteConnection, sale: &SaleRecord) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sales
             (id, reference, occurred_at, sold_by, kind, reverses_sale_id,
              total_minor, cost_total_minor, discount_minor, approved_by,
              surcharge_minor)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )
    .bind(&sale.id)
    .bind(&sale.reference)
    .bind(sale.occurred_at)
    .bind(&sale.sold_by)
    .bind(&sale.kind)
    .bind(sale.reverses_sale_id.as_deref())
    .bind(sale.total_minor)
    .bind(sale.cost_total_minor)
    .bind(sale.discount_minor)
    .bind(sale.approved_by.as_deref())
    .bind(sale.surcharge_minor)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn insert_sale_line(
    conn: &mut SqliteConnection,
    line: &SaleLineRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sale_lines
             (id, sale_id, line_no, product_id, product_name, disposition,
              quantity, unit_selling_price_minor, discount_minor, line_total_minor,
              unit_cost_minor, line_cost_minor, department_id, cost_method,
              warranty_start, warranty_end, unit_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
    )
    .bind(&line.id)
    .bind(&line.sale_id)
    .bind(line.line_no)
    .bind(&line.product_id)
    .bind(&line.product_name)
    .bind(&line.disposition)
    .bind(line.quantity)
    .bind(line.unit_selling_price_minor)
    .bind(line.discount_minor)
    .bind(line.line_total_minor)
    .bind(line.unit_cost_minor)
    .bind(line.line_cost_minor)
    .bind(line.department_id.as_deref())
    .bind(&line.cost_method)
    .bind(line.warranty_start.as_deref())
    .bind(line.warranty_end.as_deref())
    .bind(line.unit_id.as_deref())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn insert_movement(
    conn: &mut SqliteConnection,
    movement: &MovementRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO stock_movements
             (id, product_id, kind, quantity_delta, unit_cost_minor, cost_delta_minor,
              occurred_at, actor_id, sale_id, sale_line_id,
              fifo_layer_id, fifo_received_at, reverses_movement_id, supplier_name, receipt_kind,
              document_id, document_ref, purchase_date, note,
              supplier_id, purchase_invoice_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                 ?16, ?17, ?18, ?19, ?20, ?21)",
    )
    .bind(&movement.id)
    .bind(&movement.product_id)
    .bind(&movement.kind)
    .bind(movement.quantity_delta)
    .bind(movement.unit_cost_minor)
    .bind(movement.cost_delta_minor)
    .bind(movement.occurred_at)
    .bind(&movement.actor_id)
    .bind(movement.sale_id.as_deref())
    .bind(movement.sale_line_id.as_deref())
    .bind(movement.fifo_layer_id.as_deref())
    .bind(movement.fifo_received_at)
    .bind(movement.reverses_movement_id.as_deref())
    .bind(movement.supplier_name.as_deref())
    .bind(movement.receipt_kind.as_deref())
    .bind(movement.document_id.as_deref())
    .bind(movement.document_ref.as_deref())
    .bind(movement.purchase_date.as_deref())
    .bind(movement.note.as_deref())
    .bind(movement.supplier_id.as_deref())
    .bind(movement.purchase_invoice_id.as_deref())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn find_sale(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<SaleRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, reference, occurred_at, sold_by, kind, reverses_sale_id,
                total_minor, cost_total_minor, discount_minor, approved_by,
                surcharge_minor
         FROM sales WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;

    Ok(row.map(|row| SaleRecord {
        id: row.get("id"),
        reference: row.get("reference"),
        occurred_at: row.get("occurred_at"),
        sold_by: row.get("sold_by"),
        kind: row.get("kind"),
        reverses_sale_id: row.get("reverses_sale_id"),
        total_minor: row.get("total_minor"),
        cost_total_minor: row.get("cost_total_minor"),
        discount_minor: row.get("discount_minor"),
        approved_by: row.get("approved_by"),
        surcharge_minor: row.get("surcharge_minor"),
    }))
}

/// A sale's link state: its document kind plus the linked customer, if any.
///
/// Read-only coupling to the customer slice (P4): the sales layer names a
/// customer row but owns none of its rules.
pub async fn link_state(
    conn: &mut SqliteConnection,
    sale_id: &str,
) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT kind, customer_id FROM sales WHERE id = ?1",
    )
    .bind(sale_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|row| {
        let kind: String = row.get("kind");
        let customer_id: Option<String> = row.get("customer_id");
        (kind, customer_id)
    }))
}

/// Attach an explicit customer link. The text snapshot, if one was typed, is
/// left untouched: it records what the operator saw, the link records whom
/// the document belongs to.
pub async fn set_sale_customer(
    conn: &mut SqliteConnection,
    sale_id: &str,
    customer_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE sales SET customer_id = ?1 WHERE id = ?2")
        .bind(customer_id)
        .bind(sale_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Keep a free-text customer name on an unlinked sale (`spec:178`).
pub async fn set_sale_customer_snapshot(
    conn: &mut SqliteConnection,
    sale_id: &str,
    name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE sales SET customer_name_snapshot = ?1 WHERE id = ?2")
        .bind(name)
        .bind(sale_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn list_lines(
    conn: &mut SqliteConnection,
    sale_id: &str,
) -> Result<Vec<SaleLineRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, sale_id, line_no, product_id, product_name, disposition,
                quantity, unit_selling_price_minor, discount_minor, line_total_minor,
                unit_cost_minor, line_cost_minor, department_id, cost_method,
                warranty_start, warranty_end, unit_id
         FROM sale_lines
         WHERE sale_id = ?1
         ORDER BY line_no",
    )
    .bind(sale_id)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| SaleLineRecord {
            id: row.get("id"),
            sale_id: row.get("sale_id"),
            line_no: row.get("line_no"),
            product_id: row.get("product_id"),
            product_name: row.get("product_name"),
            disposition: row.get("disposition"),
            quantity: row.get("quantity"),
            unit_selling_price_minor: row.get("unit_selling_price_minor"),
            discount_minor: row.get("discount_minor"),
            line_total_minor: row.get("line_total_minor"),
            unit_cost_minor: row.get("unit_cost_minor"),
            line_cost_minor: row.get("line_cost_minor"),
            department_id: row.get("department_id"),
            cost_method: row.get("cost_method"),
            warranty_start: row.get("warranty_start"),
            warranty_end: row.get("warranty_end"),
            unit_id: row.get("unit_id"),
        })
        .collect())
}

/// The movements a sale wrote, oldest first.
pub async fn list_movements_for_sale(
    conn: &mut SqliteConnection,
    sale_id: &str,
) -> Result<Vec<MovementRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, product_id, kind, quantity_delta, unit_cost_minor, cost_delta_minor,
                occurred_at, actor_id, sale_id, sale_line_id,
                fifo_layer_id, fifo_received_at, reverses_movement_id, supplier_name, receipt_kind,
                -- The delivery this line belongs to and the paper typed on it (`0035`).
                -- `row_to_movement` reads all four, so a select that named columns and
                -- left them out would fail on the missing column, not on a default.
                document_id, document_ref, purchase_date, note,
                supplier_id, purchase_invoice_id
         FROM stock_movements
         WHERE sale_id = ?1
         ORDER BY occurred_at, id",
    )
    .bind(sale_id)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows.into_iter().map(row_to_movement).collect())
}

/// The movements a sale line wrote, oldest first.
pub async fn list_movements_for_line(
    conn: &mut SqliteConnection,
    sale_line_id: &str,
) -> Result<Vec<MovementRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, product_id, kind, quantity_delta, unit_cost_minor, cost_delta_minor,
                occurred_at, actor_id, sale_id, sale_line_id,
                fifo_layer_id, fifo_received_at, reverses_movement_id, supplier_name, receipt_kind,
                -- The delivery this line belongs to and the paper typed on it (`0035`).
                -- `row_to_movement` reads all four, so a select that named columns and
                -- left them out would fail on the missing column, not on a default.
                document_id, document_ref, purchase_date, note,
                supplier_id, purchase_invoice_id
         FROM stock_movements
         WHERE sale_line_id = ?1
         ORDER BY occurred_at, id",
    )
    .bind(sale_line_id)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows.into_iter().map(row_to_movement).collect())
}

/// The reversal sale that cancelled `original_sale_id`, if any.
pub async fn find_reversal_sale_id(
    conn: &mut SqliteConnection,
    original_sale_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    let row = sqlx::query("SELECT reversal_sale_id FROM sale_reversals WHERE original_sale_id = ?1")
        .bind(original_sale_id)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(row.map(|row| row.get("reversal_sale_id")))
}

pub async fn insert_reversal(
    conn: &mut SqliteConnection,
    id: &str,
    original_sale_id: &str,
    reversal_sale_id: &str,
    occurred_at: i64,
    actor_id: &UserId,
    reason: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sale_reversals
             (id, original_sale_id, reversal_sale_id, occurred_at, actor_id, reason)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(id)
    .bind(original_sale_id)
    .bind(reversal_sale_id)
    .bind(occurred_at)
    .bind(actor_id.as_str())
    .bind(reason)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The next sequence number for a daily invoice run.
///
/// Scoped by a literal prefix match rather than `LIKE`, so a prefix that happens
/// to contain a `%` or `_` cannot widen the day. `substr(reference, -4)` reads
/// the four-digit counter the format guarantees.
pub async fn next_sequence(
    conn: &mut SqliteConnection,
    prefix_and_date: &str,
) -> Result<u32, sqlx::Error> {
    let row = sqlx::query(
        "SELECT COALESCE(MAX(CAST(substr(reference, -4) AS INTEGER)), 0) AS max_seq
         FROM sales
         WHERE substr(reference, 1, length(?1)) = ?1",
    )
    .bind(prefix_and_date)
    .fetch_one(&mut *conn)
    .await?;
    let max_seq: i64 = row.get("max_seq");
    Ok(max_seq.max(0) as u32)
}

/// The sum of every signed quantity delta for a product.
///
/// A test and audit aid: within one costing epoch it must equal the position's
/// quantity, and stating that as a query keeps the invariant checkable from
/// outside the service that maintains it.
pub async fn sum_quantity_delta(
    conn: &mut SqliteConnection,
    product_id: &str,
) -> Result<i64, sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(quantity_delta), 0) FROM stock_movements WHERE product_id = ?1",
    )
    .bind(product_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(total)
}

fn row_to_movement(row: sqlx::sqlite::SqliteRow) -> MovementRecord {
    MovementRecord {
        id: row.get("id"),
        product_id: row.get("product_id"),
        kind: row.get("kind"),
        quantity_delta: row.get("quantity_delta"),
        unit_cost_minor: row.get("unit_cost_minor"),
        cost_delta_minor: row.get("cost_delta_minor"),
        occurred_at: row.get("occurred_at"),
        actor_id: row.get("actor_id"),
        sale_id: row.get("sale_id"),
        sale_line_id: row.get("sale_line_id"),
        fifo_layer_id: row.get("fifo_layer_id"),
        fifo_received_at: row.get("fifo_received_at"),
        reverses_movement_id: row.get("reverses_movement_id"),
        supplier_name: row.get("supplier_name"),
        receipt_kind: row.get("receipt_kind"),
        document_id: row.get("document_id"),
        document_ref: row.get("document_ref"),
        purchase_date: row.get("purchase_date"),
        note: row.get("note"),
        supplier_id: row.get("supplier_id"),
        purchase_invoice_id: row.get("purchase_invoice_id"),
    }
}

pub async fn insert_sale_payment(
    conn: &mut SqliteConnection,
    payment: &SalePaymentRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sale_payments
             (id, sale_id, payment_no, method, wallet_id, amount_minor, reference, occurred_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(&payment.id)
    .bind(&payment.sale_id)
    .bind(payment.payment_no)
    .bind(&payment.method)
    .bind(payment.wallet_id.as_deref())
    .bind(payment.amount_minor)
    .bind(payment.reference.as_deref())
    .bind(payment.occurred_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn list_sale_payments(
    conn: &mut SqliteConnection,
    sale_id: &str,
) -> Result<Vec<SalePaymentRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT p.id, p.sale_id, p.payment_no, p.method,
                p.effective_wallet_id AS wallet_id,
                p.amount_minor, p.reference, p.occurred_at
         FROM sale_payments p
         WHERE p.sale_id = ?1
         ORDER BY p.payment_no",
    )
    .bind(sale_id)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| SalePaymentRecord {
            id: row.get("id"),
            sale_id: row.get("sale_id"),
            payment_no: row.get("payment_no"),
            method: row.get("method"),
            wallet_id: row.get("wallet_id"),
            amount_minor: row.get("amount_minor"),
            reference: row.get("reference"),
            occurred_at: row.get("occurred_at"),
        })
        .collect())
}

/// Net amount collected per payment method across all sales (`sale` minus `reversal`).
pub async fn net_paid_by_method(
    conn: &mut SqliteConnection,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT sp.method AS method,
                COALESCE(SUM(CASE WHEN s.kind = 'sale' THEN sp.amount_minor ELSE -sp.amount_minor END), 0) AS net_minor
         FROM sale_payments sp
         JOIN sales s ON s.id = sp.sale_id
         GROUP BY sp.method
         ORDER BY sp.method",
    )
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| (row.get("method"), row.get("net_minor")))
        .collect())
}

// ---------------------------------------------------------------------------
// Partial returns, exchanges, and damaged stock (`0025`, Plan item 1.11, ADR-026)
// ---------------------------------------------------------------------------

/// Cumulative return progress for one original `sale_line`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineReturnProgress {
    pub returned_qty: i64,
    pub returned_discount_minor: i64,
    pub returned_total_minor: i64,
    pub returned_cost_minor: i64,
}

/// One row of `sale_returns` (`0025_partial_returns_and_damaged_stock.sql`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleReturnRecord {
    pub id: String,
    pub original_sale_id: String,
    pub return_sale_id: String,
    pub exchange_sale_id: Option<String>,
    pub refund_minor: i64,
    pub cost_returned_minor: i64,
    pub damaged_cost_minor: i64,
    pub reason: String,
    pub actor_id: String,
    pub approved_by: String,
    pub occurred_at: i64,
}

/// Enriched `sale_returns` row with human-facing invoice references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleReturnSummaryRow {
    pub id: String,
    pub original_sale_id: String,
    pub return_sale_id: String,
    pub return_reference: String,
    pub exchange_sale_id: Option<String>,
    pub exchange_reference: Option<String>,
    pub refund_minor: i64,
    pub cost_returned_minor: i64,
    pub damaged_cost_minor: i64,
    pub reason: String,
    pub occurred_at: i64,
}

/// One row of `damaged_stock` (`0025_partial_returns_and_damaged_stock.sql`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamagedStockRecord {
    pub id: String,
    pub product_id: String,
    pub sale_id: String,
    pub return_sale_id: String,
    pub sale_line_id: String,
    pub return_line_id: String,
    pub unit_id: Option<String>,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub total_cost_minor: i64,
    pub reason: String,
    pub actor_id: String,
    pub approved_by: String,
    pub occurred_at: i64,
}

/// Enriched `damaged_stock` row for display in Store (`المخزن ← مخزون تالف`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamagedStockViewRow {
    pub id: String,
    pub product_id: String,
    pub product_name: String,
    pub sale_id: String,
    pub sale_reference: String,
    pub return_sale_id: String,
    pub return_reference: String,
    pub sale_line_id: String,
    pub return_line_id: String,
    pub unit_id: Option<String>,
    pub imei: Option<String>,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub total_cost_minor: i64,
    pub reason: String,
    pub occurred_at: i64,
}

/// Summary row for picking an invoice to return/exchange in POS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnableSaleSummaryRow {
    pub sale_id: String,
    pub reference: String,
    pub occurred_at: i64,
    pub customer_id: Option<String>,
    pub customer_name: Option<String>,
    pub customer_phone: Option<String>,
    pub first_product_name: String,
    pub line_count: i64,
    pub total_minor: i64,
    pub already_refunded_minor: i64,
    pub is_cancelled: bool,
}

/// One sale line with category and IMEI metadata for the Sales history screen (`ADR-029`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleHistoryLineRow {
    pub line_id: String,
    pub line_no: i64,
    pub product_id: String,
    pub product_name: String,
    pub category_id: Option<String>,
    pub category_name: Option<String>,
    pub parent_category_id: Option<String>,
    pub quantity: i64,
    pub unit_selling_price_minor: i64,
    pub discount_minor: i64,
    pub line_total_minor: i64,
    pub unit_cost_minor: Option<i64>,
    pub line_cost_minor: Option<i64>,
    pub line_profit_minor: Option<i64>,
    pub warranty_start: Option<String>,
    pub warranty_end: Option<String>,
    pub unit_id: Option<String>,
    pub imei: Option<String>,
}

/// One payment row on a sale history entry (`ADR-029`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleHistoryPaymentRow {
    pub method: String,
    pub wallet_id: Option<String>,
    pub amount_minor: i64,
    pub reference: Option<String>,
}

/// One full sale entry for the Sales history & analytics screen (`ADR-029`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleHistoryRow {
    pub sale_id: String,
    pub reference: String,
    pub occurred_at: i64,
    pub sold_by: String,
    pub seller_name: String,
    pub customer_id: Option<String>,
    pub customer_name: Option<String>,
    pub customer_phone: Option<String>,
    pub lines_subtotal_minor: i64,
    pub discount_minor: i64,
    /// What was added above the lines' net total (`0037`). `total_minor` includes it.
    pub surcharge_minor: i64,
    pub total_minor: i64,
    pub cost_total_minor: Option<i64>,
    pub profit_minor: Option<i64>,
    pub already_refunded_minor: i64,
    /// Count even zero-value returns: refunded money alone cannot reveal them.
    pub return_count: i64,
    pub is_cancelled: bool,
    pub lines: Vec<SaleHistoryLineRow>,
    pub payments: Vec<SaleHistoryPaymentRow>,
}

/// Insert a `sale_lines` row on a reversal/return sale with `reverses_line_id` and `return_condition`.
pub async fn insert_return_sale_line(
    conn: &mut SqliteConnection,
    line: &SaleLineRecord,
    reverses_line_id: &str,
    return_condition: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sale_lines
             (id, sale_id, line_no, product_id, product_name, disposition,
              quantity, unit_selling_price_minor, discount_minor, line_total_minor,
              unit_cost_minor, line_cost_minor, department_id, cost_method,
              warranty_start, warranty_end, unit_id, reverses_line_id, return_condition)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
    )
    .bind(&line.id)
    .bind(&line.sale_id)
    .bind(line.line_no)
    .bind(&line.product_id)
    .bind(&line.product_name)
    .bind(&line.disposition)
    .bind(line.quantity)
    .bind(line.unit_selling_price_minor)
    .bind(line.discount_minor)
    .bind(line.line_total_minor)
    .bind(line.unit_cost_minor)
    .bind(line.line_cost_minor)
    .bind(line.department_id.as_deref())
    .bind(&line.cost_method)
    .bind(line.warranty_start.as_deref())
    .bind(line.warranty_end.as_deref())
    .bind(line.unit_id.as_deref())
    .bind(reverses_line_id)
    .bind(return_condition)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Cumulative returned quantities and amounts for one original `sale_line`.
pub async fn line_return_progress(
    conn: &mut SqliteConnection,
    original_line_id: &str,
) -> Result<LineReturnProgress, sqlx::Error> {
    let row = sqlx::query(
        "SELECT COALESCE(SUM(quantity), 0) AS returned_qty,
                COALESCE(SUM(discount_minor), 0) AS returned_discount_minor,
                COALESCE(SUM(line_total_minor), 0) AS returned_total_minor,
                COALESCE(SUM(line_cost_minor), 0) AS returned_cost_minor
         FROM sale_lines
         WHERE reverses_line_id = ?1",
    )
    .bind(original_line_id)
    .fetch_one(&mut *conn)
    .await?;

    Ok(LineReturnProgress {
        returned_qty: row.get("returned_qty"),
        returned_discount_minor: row.get("returned_discount_minor"),
        returned_total_minor: row.get("returned_total_minor"),
        returned_cost_minor: row.get("returned_cost_minor"),
    })
}

/// Whether `original_sale_id` has any recorded partial/full return in `sale_returns`.
pub async fn has_any_sale_return(
    conn: &mut SqliteConnection,
    original_sale_id: &str,
) -> Result<bool, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sale_returns WHERE original_sale_id = ?1",
    )
    .bind(original_sale_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(count > 0)
}

/// Total `refund_minor` already refunded across all `sale_returns` for `original_sale_id`.
pub async fn sum_refunded_for_sale(
    conn: &mut SqliteConnection,
    original_sale_id: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(refund_minor), 0) FROM sale_returns WHERE original_sale_id = ?1",
    )
    .bind(original_sale_id)
    .fetch_one(&mut *conn)
    .await
}

/// Sum of already-refunded payment amounts per method for `original_sale_id`.
pub async fn refunded_by_method_for_sale(
    conn: &mut SqliteConnection,
    original_sale_id: &str,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT sp.method AS method,
                COALESCE(SUM(sp.amount_minor), 0) AS refunded_minor
         FROM sale_payments sp
         JOIN sales s ON s.id = sp.sale_id
         WHERE s.kind = 'reversal' AND s.reverses_sale_id = ?1
         GROUP BY sp.method",
    )
    .bind(original_sale_id)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| (row.get("method"), row.get("refunded_minor")))
        .collect())
}

/// Insert a `sale_returns` row.
pub async fn insert_sale_return(
    conn: &mut SqliteConnection,
    record: &SaleReturnRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sale_returns
             (id, original_sale_id, return_sale_id, exchange_sale_id,
              refund_minor, cost_returned_minor, damaged_cost_minor,
              reason, actor_id, approved_by, occurred_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )
    .bind(&record.id)
    .bind(&record.original_sale_id)
    .bind(&record.return_sale_id)
    .bind(record.exchange_sale_id.as_deref())
    .bind(record.refund_minor)
    .bind(record.cost_returned_minor)
    .bind(record.damaged_cost_minor)
    .bind(&record.reason)
    .bind(&record.actor_id)
    .bind(&record.approved_by)
    .bind(record.occurred_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// List recorded `sale_returns` for `original_sale_id`, oldest first.
pub async fn list_sale_returns_for_sale(
    conn: &mut SqliteConnection,
    original_sale_id: &str,
) -> Result<Vec<SaleReturnSummaryRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT sr.id, sr.original_sale_id, sr.return_sale_id, rs.reference AS return_reference,
                sr.exchange_sale_id, es.reference AS exchange_reference,
                sr.refund_minor, sr.cost_returned_minor, sr.damaged_cost_minor,
                sr.reason, sr.occurred_at
         FROM sale_returns sr
         JOIN sales rs ON rs.id = sr.return_sale_id
         LEFT JOIN sales es ON es.id = sr.exchange_sale_id
         WHERE sr.original_sale_id = ?1
         ORDER BY sr.occurred_at ASC, sr.id ASC",
    )
    .bind(original_sale_id)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| SaleReturnSummaryRow {
            id: row.get("id"),
            original_sale_id: row.get("original_sale_id"),
            return_sale_id: row.get("return_sale_id"),
            return_reference: row.get("return_reference"),
            exchange_sale_id: row.get("exchange_sale_id"),
            exchange_reference: row.get("exchange_reference"),
            refund_minor: row.get("refund_minor"),
            cost_returned_minor: row.get("cost_returned_minor"),
            damaged_cost_minor: row.get("damaged_cost_minor"),
            reason: row.get("reason"),
            occurred_at: row.get("occurred_at"),
        })
        .collect())
}

/// Insert a `damaged_stock` row.
pub async fn insert_damaged_stock(
    conn: &mut SqliteConnection,
    record: &DamagedStockRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO damaged_stock
             (id, product_id, sale_id, return_sale_id, sale_line_id, return_line_id,
              unit_id, quantity, unit_cost_minor, total_cost_minor,
              reason, actor_id, approved_by, occurred_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )
    .bind(&record.id)
    .bind(&record.product_id)
    .bind(&record.sale_id)
    .bind(&record.return_sale_id)
    .bind(&record.sale_line_id)
    .bind(&record.return_line_id)
    .bind(record.unit_id.as_deref())
    .bind(record.quantity)
    .bind(record.unit_cost_minor)
    .bind(record.total_cost_minor)
    .bind(&record.reason)
    .bind(&record.actor_id)
    .bind(&record.approved_by)
    .bind(record.occurred_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// List rows from `damaged_stock` newest first.
pub async fn list_damaged_stock(
    conn: &mut SqliteConnection,
    limit: u32,
) -> Result<Vec<DamagedStockViewRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT d.id, d.product_id, p.name AS product_name,
                d.sale_id, s.reference AS sale_reference,
                d.return_sale_id, rs.reference AS return_reference,
                d.sale_line_id, d.return_line_id,
                d.unit_id, u.imei AS imei,
                d.quantity, d.unit_cost_minor, d.total_cost_minor,
                d.reason, d.occurred_at
         FROM damaged_stock d
         JOIN products p ON p.id = d.product_id
         JOIN sales s ON s.id = d.sale_id
         JOIN sales rs ON rs.id = d.return_sale_id
         LEFT JOIN units u ON u.id = d.unit_id
         ORDER BY d.occurred_at DESC, d.id DESC
         LIMIT ?1",
    )
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| DamagedStockViewRow {
            id: row.get("id"),
            product_id: row.get("product_id"),
            product_name: row.get("product_name"),
            sale_id: row.get("sale_id"),
            sale_reference: row.get("sale_reference"),
            return_sale_id: row.get("return_sale_id"),
            return_reference: row.get("return_reference"),
            sale_line_id: row.get("sale_line_id"),
            return_line_id: row.get("return_line_id"),
            unit_id: row.get("unit_id"),
            imei: row.get("imei"),
            quantity: row.get("quantity"),
            unit_cost_minor: row.get("unit_cost_minor"),
            total_cost_minor: row.get("total_cost_minor"),
            reason: row.get("reason"),
            occurred_at: row.get("occurred_at"),
        })
        .collect())
}

/// Find a live `sale` document by exact `id`, exact `reference`, or trailing reference digits.
pub async fn find_sale_by_id_or_reference(
    conn: &mut SqliteConnection,
    id_or_ref: &str,
) -> Result<Option<SaleRecord>, sqlx::Error> {
    let trimmed = id_or_ref.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT id, reference, occurred_at, sold_by, kind, reverses_sale_id,
                total_minor, cost_total_minor, discount_minor, approved_by,
                surcharge_minor
         FROM sales
         WHERE kind = 'sale'
           AND (id = ?1 OR lower(reference) = lower(?1) OR reference LIKE '%' || ?1)
         ORDER BY CASE WHEN id = ?1 OR lower(reference) = lower(?1) THEN 0 ELSE 1 END ASC,
                  occurred_at DESC
         LIMIT 1",
    )
    .bind(trimmed)
    .fetch_optional(&mut *conn)
    .await?;

    Ok(row.map(|row| SaleRecord {
        id: row.get("id"),
        reference: row.get("reference"),
        occurred_at: row.get("occurred_at"),
        sold_by: row.get("sold_by"),
        kind: row.get("kind"),
        reverses_sale_id: row.get("reverses_sale_id"),
        total_minor: row.get("total_minor"),
        cost_total_minor: row.get("cost_total_minor"),
        discount_minor: row.get("discount_minor"),
        approved_by: row.get("approved_by"),
        surcharge_minor: row.get("surcharge_minor"),
    }))
}

/// Read customer info (`customer_id`, `customer_name`, `customer_phone`) for a sale.
pub async fn sale_customer_info(
    conn: &mut SqliteConnection,
    sale_id: &str,
) -> Result<(Option<String>, Option<String>, Option<String>), sqlx::Error> {
    let row = sqlx::query(
        "SELECT s.customer_id,
                COALESCE(c.name, s.customer_name_snapshot) AS customer_name,
                c.contact AS customer_phone
         FROM sales s
         LEFT JOIN customers c ON c.id = s.customer_id
         WHERE s.id = ?1",
    )
    .bind(sale_id)
    .fetch_optional(&mut *conn)
    .await?;

    match row {
        Some(r) => Ok((
            r.get("customer_id"),
            r.get("customer_name"),
            r.get("customer_phone"),
        )),
        None => Ok((None, None, None)),
    }
}

/// List recent live `sale` documents matching an optional search query (by reference,
/// customer name/phone, product name, or IMEI) for the POS return/exchange modal.
pub async fn list_recent_sales_for_return(
    conn: &mut SqliteConnection,
    query: Option<&str>,
    limit: u32,
    offset: u32,
    only_seller_id: Option<&str>,
) -> Result<Vec<ReturnableSaleSummaryRow>, sqlx::Error> {
    let clean_q = query.map(str::trim).unwrap_or("");
    let rows = sqlx::query(
        "SELECT s.id AS sale_id,
                s.reference AS reference,
                s.occurred_at AS occurred_at,
                s.customer_id AS customer_id,
                COALESCE(c.name, s.customer_name_snapshot) AS customer_name,
                c.contact AS customer_phone,
                COALESCE((SELECT sl.product_name FROM sale_lines sl WHERE sl.sale_id = s.id ORDER BY sl.line_no LIMIT 1), '') AS first_product_name,
                (SELECT COUNT(*) FROM sale_lines sl WHERE sl.sale_id = s.id) AS line_count,
                s.total_minor AS total_minor,
                COALESCE((SELECT SUM(sr.refund_minor) FROM sale_returns sr WHERE sr.original_sale_id = s.id), 0) AS already_refunded_minor,
                CASE WHEN EXISTS (SELECT 1 FROM sale_reversals rev WHERE rev.original_sale_id = s.id) THEN 1 ELSE 0 END AS is_cancelled
         FROM sales s
         LEFT JOIN customers c ON c.id = s.customer_id
         WHERE s.kind = 'sale'
           AND (?4 IS NULL OR s.sold_by = ?4)
           AND (
               ?1 = ''
               OR lower(s.reference) LIKE '%' || lower(?1) || '%'
               OR lower(COALESCE(c.name, s.customer_name_snapshot, '')) LIKE '%' || lower(?1) || '%'
               OR COALESCE(c.contact, '') LIKE '%' || ?1 || '%'
               OR EXISTS (
                   SELECT 1 FROM sale_lines sl
                   LEFT JOIN units u ON u.id = sl.unit_id
                   WHERE sl.sale_id = s.id
                     AND (lower(sl.product_name) LIKE '%' || lower(?1) || '%' OR COALESCE(u.imei, '') LIKE '%' || ?1 || '%')
               )
           )
         ORDER BY s.occurred_at DESC, s.id DESC
          LIMIT ?2 OFFSET ?3",
    )
    .bind(clean_q)
    .bind(i64::from(limit))
    .bind(i64::from(offset))
    .bind(only_seller_id)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let is_cancelled_raw: i64 = row.get("is_cancelled");
            ReturnableSaleSummaryRow {
                sale_id: row.get("sale_id"),
                reference: row.get("reference"),
                occurred_at: row.get("occurred_at"),
                customer_id: row.get("customer_id"),
                customer_name: row.get("customer_name"),
                customer_phone: row.get("customer_phone"),
                first_product_name: row.get("first_product_name"),
                line_count: row.get("line_count"),
                total_minor: row.get("total_minor"),
                already_refunded_minor: row.get("already_refunded_minor"),
                is_cancelled: is_cancelled_raw != 0,
            }
        })
        .collect())
}

/// List `sale` documents with their lines, category metadata, IMEIs, customer info,
/// seller name, and payment breakdown for the Sales history & analytics screen (`ADR-029`).
///
/// When `only_seller_id` is `Some(uid)`, only sales recorded by `uid` are returned.
pub async fn list_sales_history(
    conn: &mut SqliteConnection,
    only_seller_id: Option<&str>,
    limit: u32,
) -> Result<Vec<SaleHistoryRow>, sqlx::Error> {
    let sale_rows = sqlx::query(
        "SELECT s.id AS sale_id,
                s.reference AS reference,
                s.occurred_at AS occurred_at,
                s.sold_by AS sold_by,
                COALESCE(usr.display_name, s.sold_by) AS seller_name,
                s.customer_id AS customer_id,
                COALESCE(c.name, s.customer_name_snapshot) AS customer_name,
                c.contact AS customer_phone,
                s.total_minor AS total_minor,
                s.cost_total_minor AS cost_total_minor,
                s.discount_minor AS discount_minor,
                s.surcharge_minor AS surcharge_minor,
                COALESCE((SELECT SUM(sr.refund_minor) FROM sale_returns sr WHERE sr.original_sale_id = s.id), 0) AS already_refunded_minor,
                (SELECT COUNT(*) FROM sale_returns sr WHERE sr.original_sale_id = s.id) AS return_count,
                CASE WHEN EXISTS (SELECT 1 FROM sale_reversals rev WHERE rev.original_sale_id = s.id) THEN 1 ELSE 0 END AS is_cancelled
         FROM sales s
         LEFT JOIN users usr ON usr.id = s.sold_by
         LEFT JOIN customers c ON c.id = s.customer_id
         WHERE s.kind = 'sale'
           AND (?1 IS NULL OR s.sold_by = ?1)
         ORDER BY s.occurred_at ASC, s.id ASC
         LIMIT ?2",
    )
    .bind(only_seller_id)
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;

    // Batched detail reads (speed review #2): lines and payments for the
    // whole page in two queries keyed by the same sale-set subquery,
    // instead of two queries per invoice (10,001 at the 5,000 limit).
    // Grouping in memory preserves line/payment order per invoice.
    let line_rows = sqlx::query(
        "SELECT sl.sale_id AS sale_id,
                sl.id AS line_id,
                sl.line_no AS line_no,
                sl.product_id AS product_id,
                sl.product_name AS product_name,
                COALESCE(sl.department_id, p.department_id) AS category_id,
                d.name AS category_name,
                d.parent_id AS parent_category_id,
                sl.quantity AS quantity,
                sl.unit_selling_price_minor AS unit_selling_price_minor,
                sl.discount_minor AS discount_minor,
                sl.line_total_minor AS line_total_minor,
                sl.unit_cost_minor AS unit_cost_minor,
                sl.line_cost_minor AS line_cost_minor,
                sl.warranty_start AS warranty_start,
                sl.warranty_end AS warranty_end,
                sl.unit_id AS unit_id,
                u.imei AS imei
         FROM sale_lines sl
         LEFT JOIN products p ON p.id = sl.product_id
         LEFT JOIN departments d ON d.id = COALESCE(sl.department_id, p.department_id)
         LEFT JOIN units u ON u.id = sl.unit_id
         WHERE sl.sale_id IN (SELECT s.id FROM sales s
                               WHERE s.kind = 'sale'
                                 AND (?1 IS NULL OR s.sold_by = ?1)
                               ORDER BY s.occurred_at ASC, s.id ASC
                               LIMIT ?2)
         ORDER BY sl.sale_id ASC, sl.line_no ASC",
    )
    .bind(only_seller_id)
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;
    let mut lines_by_sale: std::collections::HashMap<String, Vec<SaleHistoryLineRow>> =
        std::collections::HashMap::new();
    let mut subtotal_by_sale: std::collections::HashMap<String, i64> =
        std::collections::HashMap::new();
    for lrow in line_rows {
        let sale_id: String = lrow.get("sale_id");
        let line_total_minor: i64 = lrow.get("line_total_minor");
        let line_cost_minor: i64 = lrow.get("line_cost_minor");
        let subtotal = subtotal_by_sale.entry(sale_id.clone()).or_insert(0);
        *subtotal = subtotal.saturating_add(line_total_minor);
        lines_by_sale.entry(sale_id).or_default().push(SaleHistoryLineRow {
            line_id: lrow.get("line_id"),
            line_no: lrow.get("line_no"),
            product_id: lrow.get("product_id"),
            product_name: lrow.get("product_name"),
            category_id: lrow.get("category_id"),
            category_name: lrow.get("category_name"),
            parent_category_id: lrow.get("parent_category_id"),
            quantity: lrow.get("quantity"),
            unit_selling_price_minor: lrow.get("unit_selling_price_minor"),
            discount_minor: lrow.get("discount_minor"),
            line_total_minor,
            unit_cost_minor: lrow.get("unit_cost_minor"),
            line_cost_minor: Some(line_cost_minor),
            line_profit_minor: Some(line_total_minor - line_cost_minor),
            warranty_start: lrow.get("warranty_start"),
            warranty_end: lrow.get("warranty_end"),
            unit_id: lrow.get("unit_id"),
            imei: lrow.get("imei"),
        });
    }
    let payment_rows = sqlx::query(
        "SELECT p.sale_id AS sale_id, p.method AS method,
                p.effective_wallet_id AS wallet_id,
                p.amount_minor AS amount_minor, p.reference AS reference
         FROM sale_payments p
         WHERE p.sale_id IN (SELECT s.id FROM sales s
                              WHERE s.kind = 'sale'
                                AND (?1 IS NULL OR s.sold_by = ?1)
                              ORDER BY s.occurred_at ASC, s.id ASC
                              LIMIT ?2)
         ORDER BY p.sale_id ASC, p.payment_no ASC",
    )
    .bind(only_seller_id)
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;
    let mut payments_by_sale: std::collections::HashMap<String, Vec<SaleHistoryPaymentRow>> =
        std::collections::HashMap::new();
    for prow in payment_rows {
        let sale_id: String = prow.get("sale_id");
        payments_by_sale.entry(sale_id).or_default().push(SaleHistoryPaymentRow {
            method: prow.get("method"),
            wallet_id: prow.get("wallet_id"),
            amount_minor: prow.get("amount_minor"),
            reference: prow.get("reference"),
        });
    }

    let mut out = Vec::with_capacity(sale_rows.len());
    for srow in sale_rows {
        let sale_id: String = srow.get("sale_id");
        let total_minor: i64 = srow.get("total_minor");
        let cost_total_minor: i64 = srow.get("cost_total_minor");
        let discount_minor: i64 = srow.get("discount_minor");
        let raw_refunded: i64 = srow.get("already_refunded_minor");
        let is_cancelled_raw: i64 = srow.get("is_cancelled");
        let is_cancelled = is_cancelled_raw != 0;
        let lines = lines_by_sale.remove(&sale_id).unwrap_or_default();
        let lines_subtotal_minor = subtotal_by_sale.remove(&sale_id).unwrap_or(0);
        let payments = match payments_by_sale.remove(&sale_id) {
            Some(payments) if !payments.is_empty() => payments,
            _ => vec![SaleHistoryPaymentRow {
                method: "cash".to_owned(),
                wallet_id: None,
                amount_minor: total_minor,
                reference: None,
            }],
        };

        let already_refunded_minor = if is_cancelled {
            total_minor
        } else {
            raw_refunded.min(total_minor)
        };

        out.push(SaleHistoryRow {
            sale_id,
            reference: srow.get("reference"),
            occurred_at: srow.get("occurred_at"),
            sold_by: srow.get("sold_by"),
            seller_name: srow.get("seller_name"),
            customer_id: srow.get("customer_id"),
            customer_name: srow.get("customer_name"),
            customer_phone: srow.get("customer_phone"),
            lines_subtotal_minor,
            discount_minor,
            surcharge_minor: srow.get("surcharge_minor"),
            total_minor,
            cost_total_minor: Some(cost_total_minor),
            profit_minor: Some(total_minor - cost_total_minor),
            already_refunded_minor,
            return_count: srow.get("return_count"),
            is_cancelled,
            lines,
            payments,
        });
    }

    Ok(out)
}

/// Raw sales events in a half-open UTC millisecond interval. This deliberately
/// does not calculate profit or identify payment sources: returns, damaged
/// stock, expenses, wallets, and repairs must first be reconciled across their
/// own ledgers. Caller must enforce permission and validate the interval.
/// A single SQLite statement reads a single snapshot and keeps the separate
/// event streams from multiplying one another. SQLite reports integer SUM
/// overflow as an error rather than returning an approximate floating amount.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinancialEventTotals {
    pub sale_count: i64,
    pub sale_total_minor: i64,
    pub sale_cost_minor: i64,
    pub return_count: i64,
    pub refund_minor: i64,
    pub intact_cost_minor: i64,
    pub damaged_cost_minor: i64,
    pub cancellation_count: i64,
    pub cancelled_total_minor: i64,
    pub cancelled_cost_minor: i64,
    pub inconsistent_cancellation_count: i64,
}

/// Traceable, non-fanout rows for exports of sales and reversal activity.
/// `document`, `line`, `payment`, and `payment_allocation` rows are separate;
/// consumers must not sum document totals together with their detail rows.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinancialEventDetail {
    pub event_kind: String,
    pub detail_kind: String,
    pub occurred_at: i64,
    pub event_reference: Option<String>,
    pub original_reference: Option<String>,
    pub product_name: Option<String>,
    pub quantity: Option<i64>,
    pub amount_minor: Option<i64>,
    pub cost_minor: Option<i64>,
    pub damaged_cost_minor: Option<i64>,
    pub return_condition: Option<String>,
    pub payment_method: Option<String>,
    pub payment_amount_minor: Option<i64>,
    pub linked_product_name: Option<String>,
    pub product_kind: Option<String>,
}

pub async fn financial_event_details(
    conn: &mut SqliteConnection,
    from_ms: i64,
    to_ms_exclusive: i64,
) -> Result<Vec<FinancialEventDetail>, sqlx::Error> {
    let rows = sqlx::query(include_str!("financial_event_details.sql"))
        .bind(from_ms)
        .bind(to_ms_exclusive)
        .fetch_all(&mut *conn)
        .await?;
    rows.into_iter().map(|row| Ok(FinancialEventDetail {
        event_kind: row.try_get("event_kind")?,
        detail_kind: row.try_get("detail_kind")?,
        occurred_at: row.try_get("occurred_at")?,
        event_reference: row.try_get("event_reference")?,
        original_reference: row.try_get("original_reference")?,
        product_name: row.try_get("product_name")?,
        quantity: row.try_get("quantity")?,
        amount_minor: row.try_get("amount_minor")?,
        cost_minor: row.try_get("cost_minor")?,
        damaged_cost_minor: row.try_get("damaged_cost_minor")?,
        return_condition: row.try_get("return_condition")?,
        payment_method: row.try_get("payment_method")?,
        payment_amount_minor: row.try_get("payment_amount_minor")?,
        linked_product_name: row.try_get("linked_product_name")?,
        product_kind: row.try_get("product_kind")?,
    })).collect()
}

pub async fn financial_event_totals(
    conn: &mut SqliteConnection,
    from_ms: i64,
    to_ms_exclusive: i64,
) -> Result<FinancialEventTotals, sqlx::Error> {
    let row = sqlx::query(include_str!("financial_events.sql"))
        .bind(from_ms)
        .bind(to_ms_exclusive)
        .fetch_one(&mut *conn)
        .await?;
    Ok(FinancialEventTotals {
        sale_count: row.try_get("sale_count")?,
        sale_total_minor: row.try_get("sale_total_minor")?,
        sale_cost_minor: row.try_get("sale_cost_minor")?,
        return_count: row.try_get("return_count")?,
        refund_minor: row.try_get("refund_minor")?,
        intact_cost_minor: row.try_get("intact_cost_minor")?,
        damaged_cost_minor: row.try_get("damaged_cost_minor")?,
        cancellation_count: row.try_get("cancellation_count")?,
        cancelled_total_minor: row.try_get("cancelled_total_minor")?,
        cancelled_cost_minor: row.try_get("cancelled_cost_minor")?,
        inconsistent_cancellation_count: row.try_get("inconsistent_cancellation_count")?,
    })
}

/// True when a previous positive reversal payment lacks complete explicit
/// allocation links. Never guess how an old refund was split across payments.
pub async fn has_unallocated_refund_payments(
    conn: &mut SqliteConnection,
    original_sale_id: &str,
) -> Result<bool, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sales s WHERE s.kind='reversal' AND s.reverses_sale_id=?1
         AND (s.total_minor <> COALESCE((SELECT SUM(p.amount_minor) FROM sale_payments p WHERE p.sale_id=s.id),0)
           OR EXISTS (SELECT 1 FROM sale_payments p WHERE p.sale_id=s.id AND p.amount_minor <>
             COALESCE((SELECT SUM(a.amount_minor) FROM refund_allocation_effective a WHERE a.reversal_payment_id=p.id),0)))",
    ).bind(original_sale_id).fetch_one(&mut *conn).await?;
    Ok(count != 0)
}

pub async fn allocated_refund_for_payment(
    conn: &mut SqliteConnection,
    original_payment_id: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(SUM(amount_minor),0) FROM refund_allocation_effective WHERE original_payment_id=?1")
        .bind(original_payment_id).fetch_one(&mut *conn).await
}

pub async fn insert_refund_payment_allocation(
    conn: &mut SqliteConnection,
    reversal_payment_id: &str,
    original_payment_id: &str,
    amount_minor: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO refund_payment_allocations(reversal_payment_id,original_payment_id,amount_minor) VALUES(?1,?2,?3)")
        .bind(reversal_payment_id).bind(original_payment_id).bind(amount_minor)
        .execute(&mut *conn).await?;
    Ok(())
}

/// Only a recorded post-provenance wallet may be used as a refund source.
/// Existing rows are intentionally not inferred or backfilled.
pub async fn wallet_source_is_recorded(conn: &mut SqliteConnection, payment_id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sale_effective_wallet_attribution WHERE payment_id=?1 AND wallet_id IS NOT NULL)")
        .bind(payment_id).fetch_one(&mut *conn).await
}

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct WalletReviewCase {
    pub payment_id: String,
    pub sale_id: String,
    pub sale_reference: String,
    pub method: String,
    pub amount_minor: i64,
    pub recorded_wallet_id: Option<String>,
    pub recorded_wallet_name: Option<String>,
    pub occurred_at: i64,
    pub review_action: Option<String>,
    pub review_wallet_id: Option<String>,
    pub review_reason: Option<String>,
    pub review_evidence: Option<String>,
    pub review_actor_id: Option<String>,
    pub review_occurred_at: Option<i64>,
}

pub async fn wallet_review_cases(conn: &mut SqliteConnection, sale_id: &str) -> Result<Vec<WalletReviewCase>, sqlx::Error> {
    sqlx::query_as::<_, WalletReviewCase>("SELECT p.id payment_id,p.sale_id,s.reference sale_reference,p.method,p.amount_minor,p.wallet_id recorded_wallet_id,w.name recorded_wallet_name,p.occurred_at,r.action review_action,r.wallet_id review_wallet_id,r.reason review_reason,r.evidence review_evidence,r.actor_id review_actor_id,r.occurred_at review_occurred_at FROM sale_payments p JOIN sales s ON s.id=p.sale_id LEFT JOIN wallets w ON w.id=p.wallet_id LEFT JOIN sale_wallet_reviews r ON r.sequence=(SELECT MAX(r2.sequence) FROM sale_wallet_reviews r2 WHERE r2.payment_id=p.id) WHERE p.sale_id=?1 AND s.kind='sale' AND p.method IN ('vf','instapay') AND NOT EXISTS(SELECT 1 FROM sale_wallet_provenance v WHERE v.payment_id=p.id) ORDER BY p.payment_no")
        .bind(sale_id).fetch_all(&mut *conn).await
}

pub async fn append_wallet_review(conn: &mut SqliteConnection, payment_id: &str, wallet_id: &str, action: &str, reason: &str, evidence: &str, actor: &str, now: i64, request_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)")
        .bind(payment_id).bind(wallet_id).bind(action).bind(reason).bind(evidence).bind(actor).bind(now).bind(request_id).execute(&mut *conn).await?;
    Ok(())
}

pub async fn wallet_review_request_matches(conn: &mut SqliteConnection, request_id: &str, payment_id: &str, wallet_id: &str, action: &str, reason: &str, evidence: &str, actor: &str) -> Result<Option<bool>, sqlx::Error> {
    let row = sqlx::query("SELECT payment_id,wallet_id,action,reason,evidence,actor_id FROM sale_wallet_reviews WHERE request_id=?1").bind(request_id).fetch_optional(&mut *conn).await?;
    Ok(row.map(|r| r.get::<String,_>("payment_id") == payment_id && r.get::<String,_>("wallet_id") == wallet_id && r.get::<String,_>("action") == action && r.get::<String,_>("reason") == reason && r.get::<String,_>("evidence") == evidence && r.get::<String,_>("actor_id") == actor))
}

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct WalletReviewEvent {
    pub sequence: i64,
    pub payment_id: String,
    pub wallet_id: String,
    pub action: String,
    pub reason: String,
    pub evidence: String,
    pub actor_id: String,
    pub occurred_at: i64,
    pub request_id: String,
    /// Historical payment field is not necessarily verified and is never rewritten.
    pub recorded_wallet_id: Option<String>,
    /// Effective proven attribution immediately before and after this event.
    pub previous_wallet_id: Option<String>,
    pub resulting_wallet_id: Option<String>,
}
pub async fn wallet_review_history(conn: &mut SqliteConnection, payment_id: &str) -> Result<Vec<WalletReviewEvent>, sqlx::Error> {
    sqlx::query_as::<_, WalletReviewEvent>("SELECT r.sequence,r.payment_id,r.wallet_id,r.action,r.reason,r.evidence,r.actor_id,r.occurred_at,r.request_id,
      p.wallet_id recorded_wallet_id,
      (SELECT CASE WHEN previous.action='confirm' THEN previous.wallet_id ELSE NULL END
       FROM sale_wallet_reviews previous WHERE previous.payment_id=r.payment_id AND previous.sequence<r.sequence
       ORDER BY previous.sequence DESC LIMIT 1) previous_wallet_id,
      CASE WHEN r.action='confirm' THEN r.wallet_id ELSE NULL END resulting_wallet_id
      FROM sale_wallet_reviews r JOIN sale_payments p ON p.id=r.payment_id
      WHERE r.payment_id=?1 ORDER BY r.sequence")
        .bind(payment_id).fetch_all(&mut *conn).await
}


#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct RefundAllocationRepairPayment {
    pub payment_id: String,
    pub sale_id: String,
    pub kind: String,
    pub method: String,
    pub recorded_wallet_id: Option<String>,
    pub effective_wallet_id: Option<String>,
    pub amount_minor: i64,
    pub allocated_minor: i64,
    pub occurred_at: i64,
}

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct RefundAllocationRepairEvent {
    pub request_id: String,
    pub reversal_payment_id: String,
    pub original_payment_id: String,
    pub amount_minor: i64,
    pub reason: String,
    pub evidence: String,
    pub actor_id: String,
    pub occurred_at: i64,
}

pub async fn refund_repair_payments(conn: &mut SqliteConnection, sale_id: &str) -> Result<Vec<RefundAllocationRepairPayment>, sqlx::Error> {
    sqlx::query_as("SELECT p.id payment_id,p.sale_id,s.kind,p.method,p.wallet_id recorded_wallet_id, e.wallet_id effective_wallet_id,p.amount_minor,p.occurred_at, COALESCE((SELECT SUM(a.amount_minor) FROM refund_allocation_effective a WHERE (s.kind='sale' AND a.original_payment_id=p.id) OR (s.kind='reversal' AND a.reversal_payment_id=p.id)),0) allocated_minor FROM sale_payments p JOIN sales s ON s.id=p.sale_id LEFT JOIN sale_effective_wallet_attribution e ON e.payment_id=p.id WHERE (s.id=?1 AND s.kind='sale') OR (s.reverses_sale_id=?1 AND s.kind='reversal') ORDER BY s.occurred_at,s.id,p.payment_no")
        .bind(sale_id).fetch_all(&mut *conn).await
}

pub async fn refund_repair_history(conn: &mut SqliteConnection, sale_id: &str) -> Result<Vec<RefundAllocationRepairEvent>, sqlx::Error> {
    sqlx::query_as("SELECT r.request_id,r.reversal_payment_id,r.original_payment_id,r.amount_minor,r.reason,r.evidence,r.actor_id,r.occurred_at FROM refund_allocation_repairs r JOIN sale_payments p ON p.id=r.original_payment_id WHERE p.sale_id=?1 ORDER BY r.occurred_at,r.request_id")
        .bind(sale_id).fetch_all(&mut *conn).await
}

pub async fn refund_repair_request_matches(conn: &mut SqliteConnection, request_id: &str, reversal: &str, original: &str, amount: i64, reason: &str, evidence: &str, actor: &str) -> Result<Option<bool>, sqlx::Error> {
    let row = sqlx::query("SELECT reversal_payment_id,original_payment_id,amount_minor,reason,evidence,actor_id FROM refund_allocation_repairs WHERE request_id=?1").bind(request_id).fetch_optional(&mut *conn).await?;
    Ok(row.map(|r| r.get::<String,_>("reversal_payment_id") == reversal && r.get::<String,_>("original_payment_id") == original && r.get::<i64,_>("amount_minor") == amount && r.get::<String,_>("reason") == reason && r.get::<String,_>("evidence") == evidence && r.get::<String,_>("actor_id") == actor))
}

pub async fn append_refund_repair(conn: &mut SqliteConnection, request_id: &str, reversal: &str, original: &str, amount: i64, reason: &str, evidence: &str, actor: &str, now: i64) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO refund_allocation_repairs(request_id,reversal_payment_id,original_payment_id,amount_minor,reason,evidence,actor_id,occurred_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)").bind(request_id).bind(reversal).bind(original).bind(amount).bind(reason).bind(evidence).bind(actor).bind(now).execute(&mut *conn).await?;
    Ok(())
}
