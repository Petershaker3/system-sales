//! Merchant quick list and purchase invoices (`0060`), later payments and
//! idempotent receiving requests (`0061`).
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
/// Totals are sums over `purchase_invoices` plus later `supplier_payments`
/// (`0061`): `paid_minor` here is everything handed over, on the spot and
/// since. Deliveries recorded before `0060` have no invoice and no paid
/// figure, so they contribute nothing here rather than an invented balance.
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

/// The product's current name, for the owner-edit outcome toast.
pub async fn product_name(
    conn: &mut SqliteConnection,
    product_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM products WHERE id = ?1")
        .bind(product_id)
        .fetch_optional(&mut *conn)
        .await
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
                COALESCE(SUM(pi.paid_minor + COALESCE(sp.paid_minor, 0)), 0) AS paid_minor,
                MAX(COALESCE(pi.purchase_date,
                             date(pi.created_at / 1000, 'unixepoch'))) AS last_purchase_date
           FROM suppliers s
           LEFT JOIN purchase_invoices pi ON pi.supplier_id = s.id
           LEFT JOIN (
               SELECT purchase_invoice_id, SUM(amount_minor) AS paid_minor
                 FROM supplier_payments GROUP BY purchase_invoice_id
           ) sp ON sp.purchase_invoice_id = pi.id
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
    offset: i64,
) -> Result<Vec<PurchaseInvoiceRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT pi.id, pi.supplier_id, pi.supplier_name, pi.document_ref,
                pi.purchase_date, pi.total_minor,
                pi.paid_minor + COALESCE(sp.paid_minor, 0) AS paid_minor,
                pi.note, pi.created_at
           FROM purchase_invoices pi
           LEFT JOIN (
               SELECT purchase_invoice_id, SUM(amount_minor) AS paid_minor
                 FROM supplier_payments GROUP BY purchase_invoice_id
           ) sp ON sp.purchase_invoice_id = pi.id
          ORDER BY pi.created_at DESC, pi.id DESC
          LIMIT ?1 OFFSET ?2",
    )
    .bind(limit)
    .bind(offset)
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
    offset: i64,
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
                 LIMIT ?1 OFFSET ?2
          )
          ORDER BY m.occurred_at ASC, m.id ASC",
    )
    .bind(limit)
    .bind(offset)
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
    pub brand_id: Option<String>,
    pub model: Option<String>,
    pub device_type: Option<String>,
    pub storage_gb: Option<i64>,
    pub ram_gb: Option<i64>,
}

pub async fn product_stock_fields(
    conn: &mut SqliteConnection,
    product_id: &str,
) -> Result<Option<ProductStockFields>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT p.supplier_id, s.name AS supplier_name,
                p.sale_price_minor, p.default_cost_minor,
                p.brand_id, p.model, p.device_type, p.storage_gb, p.ram_gb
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
        brand_id: row.get("brand_id"),
        model: row.get("model"),
        device_type: row.get("device_type"),
        storage_gb: row.get("storage_gb"),
        ram_gb: row.get("ram_gb"),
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

/// One later payment against a purchase invoice (`0061`), append-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplierPaymentRecord {
    pub id: String,
    pub purchase_invoice_id: String,
    pub amount_minor: i64,
    pub method: Option<String>,
    pub note: Option<String>,
    pub created_at: i64,
}

/// One purchase invoice by id, with `paid_minor` already including every
/// later payment — the figure the balance is derived from.
pub async fn find_purchase_invoice(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<PurchaseInvoiceRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT pi.id, pi.supplier_id, pi.supplier_name, pi.document_ref,
                pi.purchase_date, pi.total_minor,
                pi.paid_minor + COALESCE(sp.paid_minor, 0) AS paid_minor,
                pi.note, pi.created_at
           FROM purchase_invoices pi
           LEFT JOIN (
               SELECT purchase_invoice_id, SUM(amount_minor) AS paid_minor
                 FROM supplier_payments GROUP BY purchase_invoice_id
           ) sp ON sp.purchase_invoice_id = pi.id
          WHERE pi.id = ?1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|row| PurchaseInvoiceRecord {
        id: row.get("id"),
        supplier_id: row.get("supplier_id"),
        supplier_name: row.get("supplier_name"),
        document_ref: row.get("document_ref"),
        purchase_date: row.get("purchase_date"),
        total_minor: row.get("total_minor"),
        paid_minor: row.get("paid_minor"),
        note: row.get("note"),
        created_at: row.get("created_at"),
    }))
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_supplier_payment(
    conn: &mut SqliteConnection,
    payment: &SupplierPaymentRecord,
    actor_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO supplier_payments
             (id, purchase_invoice_id, amount_minor, method, note, created_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(&payment.id)
    .bind(&payment.purchase_invoice_id)
    .bind(payment.amount_minor)
    .bind(payment.method.as_deref())
    .bind(payment.note.as_deref())
    .bind(actor_id)
    .bind(payment.created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The later payments of the newest `limit` invoices from `offset`, oldest
/// first — the same window as the headers, so a payment never shows under
/// another invoice.
pub async fn list_supplier_payments(
    conn: &mut SqliteConnection,
    limit: i64,
    offset: i64,
) -> Result<Vec<SupplierPaymentRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, purchase_invoice_id, amount_minor, method, note, created_at
           FROM supplier_payments
          WHERE purchase_invoice_id IN (
                SELECT id FROM purchase_invoices
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?1 OFFSET ?2
          )
          ORDER BY created_at ASC, id ASC",
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| SupplierPaymentRecord {
            id: row.get("id"),
            purchase_invoice_id: row.get("purchase_invoice_id"),
            amount_minor: row.get("amount_minor"),
            method: row.get("method"),
            note: row.get("note"),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// What one receiving draft already saved (`0061`): the replay answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivingRequestRecord {
    pub request_id: String,
    pub receipt_kind: String,
    pub document_id: String,
    pub purchase_invoice_id: Option<String>,
    pub supplier_id: Option<String>,
    pub total_minor: i64,
    pub paid_minor: i64,
    pub balance_minor: i64,
    /// `(product_id, balance after the line)` in saved order.
    pub lines: Vec<(String, i64)>,
}

pub async fn find_receiving_request(
    conn: &mut SqliteConnection,
    request_id: &str,
) -> Result<Option<ReceivingRequestRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT request_id, receipt_kind, document_id, purchase_invoice_id,
                supplier_id, total_minor, paid_minor, balance_minor
           FROM receiving_requests WHERE request_id = ?1",
    )
    .bind(request_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let lines = sqlx::query(
        "SELECT product_id, quantity FROM receiving_request_lines
          WHERE request_id = ?1 ORDER BY line_order ASC",
    )
    .bind(request_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|line| (line.get("product_id"), line.get("quantity")))
    .collect();
    Ok(Some(ReceivingRequestRecord {
        request_id: row.get("request_id"),
        receipt_kind: row.get("receipt_kind"),
        document_id: row.get("document_id"),
        purchase_invoice_id: row.get("purchase_invoice_id"),
        supplier_id: row.get("supplier_id"),
        total_minor: row.get("total_minor"),
        paid_minor: row.get("paid_minor"),
        balance_minor: row.get("balance_minor"),
        lines,
    }))
}

pub async fn insert_receiving_request(
    conn: &mut SqliteConnection,
    record: &ReceivingRequestRecord,
    actor_id: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO receiving_requests
             (request_id, receipt_kind, document_id, purchase_invoice_id,
              supplier_id, total_minor, paid_minor, balance_minor,
              created_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .bind(&record.request_id)
    .bind(&record.receipt_kind)
    .bind(&record.document_id)
    .bind(record.purchase_invoice_id.as_deref())
    .bind(record.supplier_id.as_deref())
    .bind(record.total_minor)
    .bind(record.paid_minor)
    .bind(record.balance_minor)
    .bind(actor_id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    for (order, (product_id, quantity)) in record.lines.iter().enumerate() {
        sqlx::query(
            "INSERT INTO receiving_request_lines
                 (request_id, line_order, product_id, quantity)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(&record.request_id)
        .bind(order as i64)
        .bind(product_id)
        .bind(quantity)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}


/// Canonical supplier-invoice number for duplicate detection: trimmed,
/// inner whitespace collapsed, Latin lower-cased, Arabic-Indic and Eastern
/// digits folded to Latin — «٤٤٢» and «442» are the same paper invoice.
pub fn normalize_document_ref(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .map(|c| match c {
            '\u{0660}'..='\u{0669}' => char::from_digit(c as u32 - 0x0660, 10).unwrap_or(c),
            '\u{06f0}'..='\u{06f9}' => char::from_digit(c as u32 - 0x06f0, 10).unwrap_or(c),
            _ => c,
        })
        .collect::<String>()
        .to_lowercase()
}

/// An earlier purchase invoice from the same merchant carrying the same
/// supplier number, if any. Compared normalized in Rust so historical
/// spellings (Arabic digits, spacing, case) still collide.
pub async fn find_purchase_invoice_by_supplier_ref(
    conn: &mut SqliteConnection,
    supplier_id: &str,
    document_ref: &str,
) -> Result<Option<String>, sqlx::Error> {
    let wanted = normalize_document_ref(document_ref);
    if wanted.is_empty() {
        return Ok(None);
    }
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT id, document_ref FROM purchase_invoices \
         WHERE supplier_id = ?1 AND document_ref IS NOT NULL",
    )
    .bind(supplier_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().find_map(|(id, existing)| {
        existing
            .filter(|value| normalize_document_ref(value) == wanted)
            .map(|_| id)
    }))
}
