//! Merchant quick list and purchase invoices (`0060`).
//!
//! A merchant is who the shop buys from; a purchase invoice is one whole
//! delivery from one of them, with its total and what was paid against it.
//! The balance owed is derived in the service (`total - paid`), never stored.
//!
//! The receipt lines themselves stay in `stock_movements`, linked by
//! `purchase_invoice_id`: the ledger remains the one place a quantity or a
//! cost is recorded, and an invoice's lines are read back from it rather than
//! copied beside it.

use sqlx::{Row, SqliteConnection};

/// One merchant on the quick list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplierRecord {
    pub id: String,
    pub name: String,
    pub name_key: String,
    pub phone: Option<String>,
    pub note: Option<String>,
}

/// One merchant with what the shop's invoices say about them.
///
/// Totals are sums over `purchase_invoices` only. Deliveries recorded before
/// `0060` have no invoice and no paid figure, so they contribute nothing here
/// rather than an invented balance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplierSummaryRecord {
    pub id: String,
    pub name: String,
    pub phone: Option<String>,
    pub note: Option<String>,
    pub invoice_count: i64,
    pub total_minor: i64,
    pub paid_minor: i64,
    /// The latest purchase day on an invoice, or its recording day when the
    /// invoice carried no purchase date. `YYYY-MM-DD`, or `None` when the
    /// merchant has no invoice yet.
    pub last_purchase_date: Option<String>,
}

/// One purchase invoice header, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseInvoiceRecord {
    pub id: String,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
    pub document_ref: Option<String>,
    pub purchase_date: Option<String>,
    pub total_minor: i64,
    pub paid_minor: i64,
    pub note: Option<String>,
    pub created_at: i64,
}

/// One line of a purchase invoice, read back from its receipt movement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseInvoiceLineRecord {
    pub purchase_invoice_id: String,
    pub product_id: String,
    pub product_name: String,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub line_total_minor: i64,
}

fn row_to_supplier(row: sqlx::sqlite::SqliteRow) -> SupplierRecord {
    SupplierRecord {
        id: row.get("id"),
        name: row.get("name"),
        name_key: row.get("name_key"),
        phone: row.get("phone"),
        note: row.get("note"),
    }
}

pub async fn find_supplier_by_id(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<SupplierRecord>, sqlx::Error> {
    let row = sqlx::query("SELECT id, name, name_key, phone, note FROM suppliers WHERE id = ?1")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(row.map(row_to_supplier))
}

pub async fn find_supplier_by_name_key(
    conn: &mut SqliteConnection,
    name_key: &str,
) -> Result<Option<SupplierRecord>, sqlx::Error> {
    let row =
        sqlx::query("SELECT id, name, name_key, phone, note FROM suppliers WHERE name_key = ?1")
            .bind(name_key)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(row.map(row_to_supplier))
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_supplier(
    conn: &mut SqliteConnection,
    id: &str,
    name: &str,
    name_key: &str,
    phone: Option<&str>,
    note: Option<&str>,
    actor_id: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO suppliers
             (id, name, name_key, phone, note, created_by, created_at, updated_by, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6, ?7)",
    )
    .bind(id)
    .bind(name)
    .bind(name_key)
    .bind(phone)
    .bind(note)
    .bind(actor_id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Every merchant, most recently bought from first, with invoice totals.
///
/// `last_purchase_date` prefers the day on the supplier's paper
/// (`purchase_date`) and falls back to the day the delivery was recorded, so
/// «آخر مرة جبت منه إمتى» always has an answer once an invoice exists.
pub async fn list_supplier_summaries(
    conn: &mut SqliteConnection,
) -> Result<Vec<SupplierSummaryRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT s.id, s.name, s.phone, s.note,
                COUNT(pi.id) AS invoice_count,
                COALESCE(SUM(pi.total_minor), 0) AS total_minor,
                COALESCE(SUM(pi.paid_minor), 0) AS paid_minor,
                MAX(COALESCE(pi.purchase_date,
                             date(pi.created_at / 1000, 'unixepoch'))) AS last_purchase_date
           FROM suppliers s
           LEFT JOIN purchase_invoices pi ON pi.supplier_id = s.id
          GROUP BY s.id, s.name, s.phone, s.note
          ORDER BY last_purchase_date DESC, s.name ASC, s.id ASC",
    )
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| SupplierSummaryRecord {
            id: row.get("id"),
            name: row.get("name"),
            phone: row.get("phone"),
            note: row.get("note"),
            invoice_count: row.get("invoice_count"),
            total_minor: row.get("total_minor"),
            paid_minor: row.get("paid_minor"),
            last_purchase_date: row.get("last_purchase_date"),
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_purchase_invoice(
    conn: &mut SqliteConnection,
    invoice: &PurchaseInvoiceRecord,
    actor_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO purchase_invoices
             (id, supplier_id, supplier_name, document_ref, purchase_date,
              total_minor, paid_minor, note, created_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .bind(&invoice.id)
    .bind(invoice.supplier_id.as_deref())
    .bind(invoice.supplier_name.as_deref())
    .bind(invoice.document_ref.as_deref())
    .bind(invoice.purchase_date.as_deref())
    .bind(invoice.total_minor)
    .bind(invoice.paid_minor)
    .bind(invoice.note.as_deref())
    .bind(actor_id)
    .bind(invoice.created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Purchase invoices, newest first.
pub async fn list_purchase_invoices(
    conn: &mut SqliteConnection,
    limit: i64,
) -> Result<Vec<PurchaseInvoiceRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, supplier_id, supplier_name, document_ref, purchase_date,
                total_minor, paid_minor, note, created_at
           FROM purchase_invoices
          ORDER BY created_at DESC, id DESC
          LIMIT ?1",
    )
    .bind(limit)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| PurchaseInvoiceRecord {
            id: row.get("id"),
            supplier_id: row.get("supplier_id"),
            supplier_name: row.get("supplier_name"),
            document_ref: row.get("document_ref"),
            purchase_date: row.get("purchase_date"),
            total_minor: row.get("total_minor"),
            paid_minor: row.get("paid_minor"),
            note: row.get("note"),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// The receipt lines of the newest `limit` invoices, in delivery order.
///
/// The same `LIMIT` subquery as [`list_purchase_invoices`], so the lines
/// returned are exactly the lines of the headers returned — one read, no
/// per-invoice round trip, and no invoice can show another's lines.
pub async fn list_purchase_invoice_lines(
    conn: &mut SqliteConnection,
    limit: i64,
) -> Result<Vec<PurchaseInvoiceLineRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT m.purchase_invoice_id, m.product_id, p.name AS product_name,
                m.quantity_delta AS quantity, m.unit_cost_minor,
                m.cost_delta_minor AS line_total_minor
           FROM stock_movements m
           JOIN products p ON p.id = m.product_id
          WHERE m.purchase_invoice_id IN (
                SELECT id FROM purchase_invoices
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?1
          )
          ORDER BY m.occurred_at ASC, m.id ASC",
    )
    .bind(limit)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| PurchaseInvoiceLineRecord {
            purchase_invoice_id: row.get("purchase_invoice_id"),
            product_id: row.get("product_id"),
            product_name: row.get("product_name"),
            quantity: row.get("quantity"),
            unit_cost_minor: row.get("unit_cost_minor"),
            line_total_minor: row.get("line_total_minor"),
        })
        .collect())
}

/// The product fields the owner's stock edit reads and writes: its default
/// merchant (id and current name), its sale price and its default cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductStockFields {
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
    pub sale_price_minor: Option<i64>,
    pub default_cost_minor: Option<i64>,
}

pub async fn product_stock_fields(
    conn: &mut SqliteConnection,
    product_id: &str,
) -> Result<Option<ProductStockFields>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT p.supplier_id, s.name AS supplier_name,
                p.sale_price_minor, p.default_cost_minor
           FROM products p
           LEFT JOIN suppliers s ON s.id = p.supplier_id
          WHERE p.id = ?1",
    )
    .bind(product_id)
    .fetch_optional(&mut *conn)
    .await?;

    Ok(row.map(|row| ProductStockFields {
        supplier_id: row.get("supplier_id"),
        supplier_name: row.get("supplier_name"),
        sale_price_minor: row.get("sale_price_minor"),
        default_cost_minor: row.get("default_cost_minor"),
    }))
}

/// Point an item at its default merchant, or clear it (`None`).
pub async fn set_product_supplier(
    conn: &mut SqliteConnection,
    product_id: &str,
    supplier_id: Option<&str>,
    actor_id: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE products
            SET supplier_id = ?2, updated_by = ?3, updated_at = ?4
          WHERE id = ?1",
    )
    .bind(product_id)
    .bind(supplier_id)
    .bind(actor_id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Set an item's sale price. The price-history row is the caller's, written
/// in the same transaction exactly as `update_product` writes it.
pub async fn set_product_sale_price(
    conn: &mut SqliteConnection,
    product_id: &str,
    sale_price_minor: Option<i64>,
    actor_id: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE products
            SET sale_price_minor = ?2, updated_by = ?3, updated_at = ?4
          WHERE id = ?1",
    )
    .bind(product_id)
    .bind(sale_price_minor)
    .bind(actor_id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Set an item's default (wholesale) cost — the figure a later receipt or a
/// surplus edit starts from when the shelf itself carries no cost yet.
pub async fn set_product_default_cost(
    conn: &mut SqliteConnection,
    product_id: &str,
    default_cost_minor: Option<i64>,
    actor_id: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE products
            SET default_cost_minor = ?2, updated_by = ?3, updated_at = ?4
          WHERE id = ?1",
    )
    .bind(product_id)
    .bind(default_cost_minor)
    .bind(actor_id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// How many pieces of a product carry a registered IMEI right now — the
/// «منهم X برقم» count, answered by the database rather than derived by a
/// screen from a unit list it may not have loaded.
pub async fn count_registered_units(
    conn: &mut SqliteConnection,
    product_id: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM units WHERE product_id = ?1 AND status = 'in_stock'",
    )
    .bind(product_id)
    .fetch_one(&mut *conn)
    .await
}
