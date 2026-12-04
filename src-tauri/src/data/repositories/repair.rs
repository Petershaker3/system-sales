//! SQLite repository for Repairs & Software (`الصيانة والسوفت وير`, Plan item 2.1, `ADR-031`).

use std::collections::BTreeMap;

use sqlx::{Row, SqliteConnection};

use crate::domain::repair::{
    RepairError, RepairId, RepairKindFinancialBucket, RepairPayMethod, RepairServiceKind,
    RepairStatus, RepairTechnicianSummary, RepairTicket, RepairsOverview,
    UndatedRepairCancellation,
};

pub struct NewRepairRow<'a> {
    pub id: &'a RepairId,
    pub ticket_no: &'a str,
    pub service_kind: RepairServiceKind,
    pub customer_name: &'a str,
    pub customer_phone: &'a str,
    pub device_name: &'a str,
    pub imei: Option<&'a str>,
    pub device_lock: &'a str,
    pub issue: &'a str,
    pub accessories: &'a str,
    pub due_label: &'a str,
    pub status: RepairStatus,
    pub estimated_price_minor: i64,
    pub final_price_minor: i64,
    pub parts_cost_minor: i64,
    pub part_name: &'a str,
    pub part_supplier: &'a str,
    pub deposit_minor: i64,
    pub pay_method: RepairPayMethod,
    pub technician_name: Option<&'a str>,
    pub warranty_days: i64,
    pub note: &'a str,
    pub created_by: &'a str,
    pub created_at: i64,
    pub delivered_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairPartIssue {
    pub id: String,
    pub repair_id: String,
    pub product_id: String,
    pub product_name: String,
    pub stock_movement_id: String,
    pub unit_cost_minor: i64,
    pub issued_by: String,
    pub issued_at: i64,
    pub disposition: Option<String>,
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairPartProduct {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairDamagedStockEntry {
    pub disposition_id: String,
    pub repair_id: String,
    pub ticket_no: String,
    pub product_id: String,
    pub product_name: String,
    pub quantity: i64,
    pub unit_cost_minor: i64,
    pub evidence: String,
    pub recorded_by: String,
    pub recorded_by_name: String,
    pub recorded_at: i64,
}

pub async fn list_repair_damaged_stock(
    conn: &mut SqliteConnection,
) -> Result<Vec<RepairDamagedStockEntry>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT d.disposition_id,i.repair_id,r.ticket_no,d.product_id,p.name AS product_name,
                d.quantity,d.unit_cost_minor,d.evidence,d.recorded_by,
                COALESCE(u.display_name,d.recorded_by) AS recorded_by_name,d.recorded_at
           FROM repair_damaged_stock d
           JOIN repair_part_dispositions pd ON pd.id=d.disposition_id
           JOIN repair_part_issues i ON i.id=pd.issue_id
           JOIN repairs r ON r.id=i.repair_id
           JOIN products p ON p.id=d.product_id
           JOIN users u ON u.id=d.recorded_by
          ORDER BY d.recorded_at DESC,d.disposition_id DESC",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(|row| RepairDamagedStockEntry {
        disposition_id: row.get("disposition_id"),
        repair_id: row.get("repair_id"),
        ticket_no: row.get("ticket_no"),
        product_id: row.get("product_id"),
        product_name: row.get("product_name"),
        quantity: row.get("quantity"),
        unit_cost_minor: row.get("unit_cost_minor"),
        evidence: row.get("evidence"),
        recorded_by: row.get("recorded_by"),
        recorded_by_name: row.get("recorded_by_name"),
        recorded_at: row.get("recorded_at"),
    }).collect())
}

pub async fn list_repair_part_products(
    conn: &mut SqliteConnection,
) -> Result<Vec<RepairPartProduct>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT p.id,p.name FROM products p
          JOIN stock_levels s ON s.product_id=p.id
         WHERE p.status='active' AND p.disposition='quantity' AND p.tracking='none'
           AND s.quantity>0
           AND NOT EXISTS (SELECT 1 FROM units u WHERE u.product_id=p.id)
         ORDER BY p.name,p.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| RepairPartProduct {
            id: row.get("id"),
            name: row.get("name"),
        })
        .collect())
}

pub async fn is_quantity_product(
    conn: &mut SqliteConnection,
    product_id: &str,
) -> Result<bool, sqlx::Error> {
    let eligible: i64 = sqlx::query_scalar(
        "SELECT CASE WHEN p.disposition='quantity' AND p.tracking='none'
                           AND NOT EXISTS (SELECT 1 FROM units u WHERE u.product_id=p.id)
                     THEN 1 ELSE 0 END
           FROM products p WHERE p.id=?1",
    )
    .bind(product_id)
    .fetch_optional(&mut *conn)
    .await?
    .unwrap_or(0);
    Ok(eligible == 1)
}

/// Resolve an already accepted request key. The same key may only represent
/// the same repair and product; callers can safely retry after a lost response.
pub async fn find_repair_part_issue_by_request_key(
    conn: &mut SqliteConnection,
    request_key: &str,
) -> Result<Option<(String, String, RepairPartIssue)>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT q.repair_id AS request_repair_id,q.product_id AS request_product_id,
                i.id,i.repair_id,i.product_id,p.name AS product_name,i.stock_movement_id,
                i.unit_cost_minor,i.issued_by,i.issued_at,d.disposition,d.evidence
           FROM repair_part_issue_requests q
           JOIN repair_part_issues i ON i.id=q.issue_id
           JOIN products p ON p.id=i.product_id
           LEFT JOIN repair_part_dispositions d ON d.issue_id=i.id
          WHERE q.request_key=?1",
    )
    .bind(request_key)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|row| {
        let repair_id = row.get("request_repair_id");
        let product_id = row.get("request_product_id");
        let issue = RepairPartIssue {
            id: row.get("id"),
            repair_id: row.get("repair_id"),
            product_id: row.get("product_id"),
            product_name: row.get("product_name"),
            stock_movement_id: row.get("stock_movement_id"),
            unit_cost_minor: row.get("unit_cost_minor"),
            issued_by: row.get("issued_by"),
            issued_at: row.get("issued_at"),
            disposition: row.get("disposition"),
            evidence: row.get("evidence"),
        };
        (repair_id, product_id, issue)
    }))
}

pub async fn insert_repair_part_issue_request(
    conn: &mut SqliteConnection,
    request_key: &str,
    repair_id: &str,
    product_id: &str,
    issue_id: &str,
    created_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO repair_part_issue_requests(request_key,repair_id,product_id,issue_id,created_at)
         VALUES(?1,?2,?3,?4,?5)",
    )
    .bind(request_key)
    .bind(repair_id)
    .bind(product_id)
    .bind(issue_id)
    .bind(created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// `None` means no inventory-backed parts have ever been issued to this repair.
pub async fn linked_repair_parts_cost(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let (count, cost): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(unit_cost_minor),0) FROM repair_part_issues WHERE repair_id=?1",
    ).bind(repair_id).fetch_one(&mut *conn).await?;
    Ok((count > 0).then_some(cost))
}

pub async fn insert_repair_part_issue(
    conn: &mut SqliteConnection,
    id: &str,
    repair_id: &str,
    product_id: &str,
    stock_movement_id: &str,
    unit_cost_minor: i64,
    issued_by: &str,
    issued_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO repair_part_issues(id,repair_id,product_id,stock_movement_id,unit_cost_minor,issued_by,issued_at) VALUES(?1,?2,?3,?4,?5,?6,?7)")
        .bind(id).bind(repair_id).bind(product_id).bind(stock_movement_id)
        .bind(unit_cost_minor).bind(issued_by).bind(issued_at)
        .execute(&mut *conn).await?;
    Ok(())
}

pub async fn list_repair_part_issues(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<Vec<RepairPartIssue>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT i.id,i.repair_id,i.product_id,p.name AS product_name,i.stock_movement_id,
                i.unit_cost_minor,i.issued_by,i.issued_at,d.disposition,d.evidence
           FROM repair_part_issues i
           JOIN products p ON p.id=i.product_id
           LEFT JOIN repair_part_dispositions d ON d.issue_id=i.id
          WHERE i.repair_id=?1
          ORDER BY i.issued_at,i.id",
    ).bind(repair_id).fetch_all(&mut *conn).await?;
    Ok(rows.into_iter().map(|row| RepairPartIssue {
        id: row.get("id"), repair_id: row.get("repair_id"), product_id: row.get("product_id"),
        product_name: row.get("product_name"), stock_movement_id: row.get("stock_movement_id"),
        unit_cost_minor: row.get("unit_cost_minor"), issued_by: row.get("issued_by"),
        issued_at: row.get("issued_at"), disposition: row.get("disposition"), evidence: row.get("evidence"),
    }).collect())
}

pub async fn find_repair_part_issue(
    conn: &mut SqliteConnection,
    issue_id: &str,
) -> Result<Option<RepairPartIssue>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT i.id,i.repair_id,i.product_id,p.name AS product_name,i.stock_movement_id,
                i.unit_cost_minor,i.issued_by,i.issued_at,d.disposition,d.evidence
           FROM repair_part_issues i
           JOIN products p ON p.id=i.product_id
           LEFT JOIN repair_part_dispositions d ON d.issue_id=i.id
          WHERE i.id=?1",
    ).bind(issue_id).fetch_optional(&mut *conn).await?;
    Ok(row.map(|row| RepairPartIssue {
        id: row.get("id"), repair_id: row.get("repair_id"), product_id: row.get("product_id"),
        product_name: row.get("product_name"), stock_movement_id: row.get("stock_movement_id"),
        unit_cost_minor: row.get("unit_cost_minor"), issued_by: row.get("issued_by"),
        issued_at: row.get("issued_at"), disposition: row.get("disposition"), evidence: row.get("evidence"),
    }))
}

pub async fn insert_repair_part_disposition(
    conn: &mut SqliteConnection,
    id: &str,
    issue_id: &str,
    disposition: &str,
    evidence: &str,
    unit_cost_minor: i64,
    stock_movement_id: Option<&str>,
    actor_id: &str,
    occurred_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO repair_part_dispositions(id,issue_id,disposition,evidence,unit_cost_minor,stock_movement_id,actor_id,occurred_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)")
        .bind(id).bind(issue_id).bind(disposition).bind(evidence).bind(unit_cost_minor)
        .bind(stock_movement_id).bind(actor_id).bind(occurred_at)
        .execute(&mut *conn).await?;
    Ok(())
}

pub async fn repair_has_part_issues(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM repair_part_issues WHERE repair_id=?1)")
        .bind(repair_id)
        .fetch_one(&mut *conn)
        .await
}

pub async fn insert_legacy_part_review(
    conn: &mut SqliteConnection,
    id: &str,
    repair_id: &str,
    evidence: &str,
    actor_id: &str,
    approved_by: &str,
    occurred_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO repair_legacy_part_reviews(id,repair_id,review_kind,evidence,actor_id,approved_by,occurred_at) VALUES(?1,?2,'used_acknowledged',?3,?4,?5,?6)")
        .bind(id).bind(repair_id).bind(evidence).bind(actor_id).bind(approved_by).bind(occurred_at)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn settle_cancelled_repair_parts_if_complete(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let (issued, pending, consumed_or_damaged, cost): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(i.id),
                SUM(CASE WHEN d.id IS NULL THEN 1 ELSE 0 END),
                SUM(CASE WHEN d.disposition IN ('damaged','consumed') THEN 1 ELSE 0 END),
                COALESCE(SUM(CASE WHEN d.disposition IN ('damaged','consumed') THEN i.unit_cost_minor ELSE 0 END),0)
           FROM repair_part_issues i
           LEFT JOIN repair_part_dispositions d ON d.issue_id=i.id
          WHERE i.repair_id=?1",
    ).bind(repair_id).fetch_one(&mut *conn).await?;
    if issued == 0 || pending != 0 { return Ok(None); }
    let result = sqlx::query("UPDATE repairs SET cancelled_parts_status=?1,cancelled_parts_cost_minor=?2 WHERE id=?3 AND status='cancelled' AND cancelled_parts_status IS NULL")
        .bind(if consumed_or_damaged == 0 { "no_parts" } else { "used" }).bind(cost).bind(repair_id)
        .execute(&mut *conn).await?;
    Ok((result.rows_affected() == 1).then_some(cost))
}

#[derive(Debug, Clone)]
pub struct RawRepairRow {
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
    pub parts_cost_minor: i64,
    pub part_name: String,
    pub part_supplier: String,
    pub deposit_minor: i64,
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
    pub verified_refund_minor: i64,
    pub refund_source_unresolved: bool,
}

impl RawRepairRow {
    pub fn into_ticket(self, include_cost: bool) -> RepairTicket {
        let is_cancelled = self.status == "cancelled";
        let collected_minor = match self.status.as_str() {
            "cancelled" => 0,
            "delivered" => self.final_price_minor.max(self.deposit_minor),
            _ => self.deposit_minor,
        };
        let target_price = if self.status == "delivered" || self.final_price_minor > 0 {
            self.final_price_minor
        } else {
            self.estimated_price_minor
        };
        let remaining_minor = if self.status == "delivered" || self.status == "cancelled" {
            0
        } else {
            (target_price - self.deposit_minor).max(0)
        };
        let cost_minor = match self.status.as_str() {
            "delivered" => Some(self.parts_cost_minor),
            "cancelled" => match self.cancelled_parts_status.as_deref() {
                Some("no_parts") => Some(0),
                Some("used") => self.cancelled_parts_cost_minor,
                Some("used_acknowledged") => Some(self.parts_cost_minor),
                _ => None,
            },
            _ => None,
        };
        let net_profit = cost_minor.map(|cost| collected_minor - cost);
        RepairTicket {
            id: self.id,
            ticket_no: self.ticket_no,
            service_kind: self.service_kind,
            customer_name: self.customer_name,
            customer_phone: self.customer_phone,
            device_name: self.device_name,
            imei: self.imei,
            device_lock: self.device_lock,
            issue: self.issue,
            accessories: self.accessories,
            due_label: self.due_label,
            status: self.status,
            estimated_price_minor: self.estimated_price_minor,
            final_price_minor: self.final_price_minor,
            // On an open ticket this remains the entered estimate for operational
            // visibility. It is not included in financial bucket profit.
            parts_cost_minor: include_cost.then_some(if is_cancelled {
                cost_minor
            } else {
                Some(self.parts_cost_minor)
            }).flatten(),
            part_name: self.part_name,
            part_supplier: self.part_supplier,
            net_profit_minor: if include_cost { net_profit } else { None },
            deposit_minor: self.deposit_minor,
            collected_minor,
            remaining_minor,
            pay_method: self.pay_method,
            technician_name: self.technician_name,
            warranty_days: self.warranty_days,
            note: self.note,
            created_by: self.created_by,
            created_by_name: self.created_by_name,
            created_at: self.created_at,
            delivered_at: self.delivered_at,
            cancelled_at: self.cancelled_at,
            cancelled_parts_status: self.cancelled_parts_status,
            cancelled_parts_cost_minor: if include_cost {
                self.cancelled_parts_cost_minor
            } else {
                None
            },
        }
    }
}

fn map_raw_row(r: sqlx::sqlite::SqliteRow) -> RawRepairRow {
    RawRepairRow {
        id: r.get("id"),
        ticket_no: r.get("ticket_no"),
        service_kind: r.get("service_kind"),
        customer_name: r.get("customer_name"),
        customer_phone: r.get("customer_phone"),
        device_name: r.get("device_name"),
        imei: r.get("imei"),
        device_lock: r.get("device_lock"),
        issue: r.get("issue"),
        accessories: r.get("accessories"),
        due_label: r.get("due_label"),
        status: r.get("status"),
        estimated_price_minor: r.get("estimated_price_minor"),
        final_price_minor: r.get("final_price_minor"),
        parts_cost_minor: r.get("parts_cost_minor"),
        part_name: r.get("part_name"),
        part_supplier: r.get("part_supplier"),
        deposit_minor: r.get("deposit_minor"),
        pay_method: r.get("pay_method"),
        technician_name: r.get("technician_name"),
        warranty_days: r.get("warranty_days"),
        note: r.get("note"),
        created_by: r.get("created_by"),
        created_by_name: r.get("created_by_name"),
        created_at: r.get("created_at"),
        delivered_at: r.get("delivered_at"),
        cancelled_at: r.get("cancelled_at"),
        cancelled_parts_status: r.get("cancelled_parts_status"),
        cancelled_parts_cost_minor: r.get("cancelled_parts_cost_minor"),
        verified_refund_minor: r.get("verified_refund_minor"),
        refund_source_unresolved: r.get::<i64, _>("refund_source_unresolved") != 0,
    }
}

/// Generate the next sequential ticket number (`R-1001`, `R-1002`, ...).
pub async fn next_ticket_no(conn: &mut SqliteConnection) -> Result<String, sqlx::Error> {
    let max_seq: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(CAST(SUBSTR(ticket_no, 3) AS INTEGER)) FROM repairs WHERE ticket_no LIKE 'R-%'",
    )
    .fetch_one(&mut *conn)
    .await?;
    let next_num = max_seq.unwrap_or(1000).max(1000) + 1;
    Ok(format!("R-{next_num}"))
}

pub async fn find_raw_by_id(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<RawRepairRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT r.id, r.ticket_no, r.service_kind, r.customer_name, r.customer_phone,
                r.device_name, r.imei, r.device_lock, r.issue, r.accessories,
                r.due_label, r.status, r.estimated_price_minor, r.final_price_minor,
                r.parts_cost_minor, r.part_name, r.part_supplier,
                r.deposit_minor, r.pay_method, r.technician_name,
                r.warranty_days, r.note, r.created_by,
                COALESCE(u.display_name, r.created_by) AS created_by_name,
                r.created_at, r.delivered_at, r.cancelled_at,
                COALESCE(r.cancelled_parts_status, CASE WHEN EXISTS (
                    SELECT 1 FROM repair_legacy_part_reviews l
                     WHERE l.repair_id=r.id AND l.review_kind='used_acknowledged'
                ) THEN 'used_acknowledged' END) AS cancelled_parts_status,
                CASE WHEN r.cancelled_parts_status IS NULL AND EXISTS (
                    SELECT 1 FROM repair_legacy_part_reviews l
                     WHERE l.repair_id=r.id AND l.review_kind='used_acknowledged'
                ) THEN r.parts_cost_minor ELSE r.cancelled_parts_cost_minor END AS cancelled_parts_cost_minor,
                COALESCE((SELECT -SUM(p.signed_minor) FROM cash_source_postings p
                           WHERE p.source_kind='repair_cash_refund' AND p.source_id=r.id),0) AS verified_refund_minor,
                EXISTS(SELECT 1 FROM uncertain_repair_refunds u WHERE u.repair_id=r.id AND NOT EXISTS (SELECT 1 FROM repair_cash_refund_reviews v WHERE v.repair_id=u.repair_id)) AS refund_source_unresolved
           FROM repairs r
           LEFT JOIN users u ON u.id = r.created_by
          WHERE r.id = ?1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(map_raw_row))
}

pub async fn insert(
    conn: &mut SqliteConnection,
    row: NewRepairRow<'_>,
) -> Result<RawRepairRow, sqlx::Error> {
    sqlx::query(
        "INSERT INTO repairs (
            id, ticket_no, service_kind, customer_name, customer_phone,
            device_name, imei, device_lock, issue, accessories,
            due_label, status, estimated_price_minor, final_price_minor,
            parts_cost_minor, deposit_minor, pay_method, technician_name,
            warranty_days, note, created_by, created_at, delivered_at,
            part_name, part_supplier
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5,
            ?6, ?7, ?8, ?9, ?10,
            ?11, ?12, ?13, ?14,
            ?15, ?16, ?17, ?18,
            ?19, ?20, ?21, ?22, ?23,
            ?24, ?25
         )",
    )
    .bind(row.id.as_str())
    .bind(row.ticket_no)
    .bind(row.service_kind.as_str())
    .bind(row.customer_name)
    .bind(row.customer_phone)
    .bind(row.device_name)
    .bind(row.imei)
    .bind(row.device_lock)
    .bind(row.issue)
    .bind(row.accessories)
    .bind(row.due_label)
    .bind(row.status.as_str())
    .bind(row.estimated_price_minor)
    .bind(row.final_price_minor)
    .bind(row.parts_cost_minor)
    .bind(row.deposit_minor)
    .bind(row.pay_method.as_str())
    .bind(row.technician_name)
    .bind(row.warranty_days)
    .bind(row.note)
    .bind(row.created_by)
    .bind(row.created_at)
    .bind(row.delivered_at)
    .bind(row.part_name)
    .bind(row.part_supplier)
    .execute(&mut *conn)
    .await?;

    find_raw_by_id(conn, row.id.as_str())
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

/// Name the shop wallet that took this ticket's money (`ADR-041`).
///
/// Its own write rather than a column on the insert or the delivery update, because the wallet
/// is a fact about the money and the ticket row keeps being edited for other reasons after the
/// money is in. A ticket whose method no wallet receives is named nothing, which is what leaves
/// the drawer money out of every wallet's balance.
pub async fn set_pay_wallet(
    conn: &mut SqliteConnection,
    id: &str,
    wallet_id: Option<&str>,
) -> Result<(), sqlx::Error> {
    let Some(wallet_id) = wallet_id else {
        return Ok(());
    };
    sqlx::query("UPDATE repairs SET pay_wallet_id = ?2 WHERE id = ?1")
        .bind(id)
        .bind(wallet_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn update_status_and_details(
    conn: &mut SqliteConnection,
    id: &str,
    status: RepairStatus,
    technician_name: Option<&str>,
    estimated_price_minor: Option<i64>,
    parts_cost_minor: Option<i64>,
    part_name: Option<&str>,
    part_supplier: Option<&str>,
    note: Option<&str>,
) -> Result<RawRepairRow, sqlx::Error> {
    let existing = find_raw_by_id(conn, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    let next_tech = technician_name.or(existing.technician_name.as_deref());
    let next_est = estimated_price_minor.unwrap_or(existing.estimated_price_minor);
    let next_parts = parts_cost_minor.unwrap_or(existing.parts_cost_minor);
    let next_part_name = part_name.unwrap_or(&existing.part_name);
    let next_part_supplier = part_supplier.unwrap_or(&existing.part_supplier);
    let next_note = note.unwrap_or(&existing.note);

    sqlx::query(
        "UPDATE repairs
            SET status = ?1,
                technician_name = ?2,
                estimated_price_minor = ?3,
                parts_cost_minor = ?4,
                note = ?5,
                part_name = ?6,
                part_supplier = ?7
          WHERE id = ?8",
    )
    .bind(status.as_str())
    .bind(next_tech)
    .bind(next_est)
    .bind(next_parts)
    .bind(next_note)
    .bind(next_part_name)
    .bind(next_part_supplier)
    .bind(id)
    .execute(&mut *conn)
    .await?;

    find_raw_by_id(conn, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub struct DeliverRepairUpdate<'a> {
    pub id: &'a str,
    pub final_price_minor: i64,
    pub parts_cost_minor: i64,
    pub pay_method: RepairPayMethod,
    pub technician_name: Option<&'a str>,
    pub warranty_days: i64,
    pub note: Option<&'a str>,
    pub delivered_at: i64,
}

pub async fn mark_delivered(
    conn: &mut SqliteConnection,
    update: DeliverRepairUpdate<'_>,
) -> Result<RawRepairRow, sqlx::Error> {
    let existing = find_raw_by_id(conn, update.id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    let next_tech = update
        .technician_name
        .or(existing.technician_name.as_deref());
    let next_note = update.note.unwrap_or(&existing.note);
    let effective_delivered_at = update.delivered_at.max(existing.created_at);

    sqlx::query(
        "UPDATE repairs
            SET status = 'delivered',
                final_price_minor = ?1,
                parts_cost_minor = ?2,
                pay_method = ?3,
                technician_name = ?4,
                warranty_days = ?5,
                note = ?6,
                delivered_at = ?7
          WHERE id = ?8",
    )
    .bind(update.final_price_minor)
    .bind(update.parts_cost_minor)
    .bind(update.pay_method.as_str())
    .bind(next_tech)
    .bind(update.warranty_days)
    .bind(next_note)
    .bind(effective_delivered_at)
    .bind(update.id)
    .execute(&mut *conn)
    .await?;

    find_raw_by_id(conn, update.id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn mark_cancelled(
    conn: &mut SqliteConnection,
    id: &str,
    note: Option<&str>,
    cancelled_at: i64,
    parts_status: Option<&str>,
    parts_cost_minor: Option<i64>,
) -> Result<RawRepairRow, sqlx::Error> {
    let existing = find_raw_by_id(conn, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    let next_note = note.unwrap_or(&existing.note);

    sqlx::query("UPDATE repairs SET status = 'cancelled', note = ?1, cancelled_at = ?2, cancelled_parts_status = ?3, cancelled_parts_cost_minor = ?4 WHERE id = ?5")
        .bind(next_note)
        .bind(cancelled_at)
        .bind(parts_status)
        .bind(parts_cost_minor)
        .bind(id)
        .execute(&mut *conn)
        .await?;

    find_raw_by_id(conn, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn list_undated_cancellations(
    conn: &mut SqliteConnection,
) -> Result<Vec<UndatedRepairCancellation>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT r.id, r.ticket_no, r.created_at,
                COALESCE((
                    SELECT MAX(e.occurred_at)
                      FROM audit_events e
                     WHERE e.event_type IN ('repair_created', 'repair_updated')
                       AND json_valid(e.detail)
                       AND json_extract(e.detail, '$.repair_id') = r.id
                ), r.created_at) AS suggested_at
           FROM repairs r
          WHERE r.status = 'cancelled' AND r.cancelled_at IS NULL
          ORDER BY r.created_at, r.id",
    )
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| UndatedRepairCancellation {
            id: row.get("id"),
            ticket_no: row.get("ticket_no"),
            created_at: row.get("created_at"),
            suggested_at: row.get("suggested_at"),
        })
        .collect())
}

pub async fn set_manual_cancellation_date(
    conn: &mut SqliteConnection,
    id: &str,
    cancelled_at: i64,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE repairs SET cancelled_at = ?1
          WHERE id = ?2 AND status = 'cancelled' AND cancelled_at IS NULL",
    )
    .bind(cancelled_at)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn manual_cancellation_date_is_valid(
    conn: &mut SqliteConnection,
    repair_id: &str,
    selected_date_at: i64,
    selected_local_date: &str,
) -> Result<bool, sqlx::Error> {
    let valid: Option<i64> = sqlx::query_scalar(
        "SELECT CASE WHEN r.status='cancelled' AND r.cancelled_at IS NULL
                           AND date(?2/1000,'unixepoch','localtime')=?3
                           AND time(?2/1000,'unixepoch','localtime')='12:00:00'
                           AND ?3<=date('now','localtime')
                           AND ?3>=date(r.created_at/1000,'unixepoch','localtime')
                           AND (r.delivered_at IS NULL OR ?3>=date(r.delivered_at/1000,'unixepoch','localtime'))
                     THEN 1 ELSE 0 END
           FROM repairs r WHERE r.id=?1",
    )
    .bind(repair_id)
    .bind(selected_date_at)
    .bind(selected_local_date)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(valid == Some(1))
}

pub async fn append_cost_history(
    conn: &mut SqliteConnection,
    repair_id: &str,
    actor_id: &str,
    occurred_at: i64,
    cost_basis: &str,
    old_cost_minor: Option<i64>,
    new_cost_minor: Option<i64>,
    note: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO repair_cost_history(id, repair_id, actor_id, occurred_at, cost_basis, old_cost_minor, new_cost_minor, note) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(repair_id)
        .bind(actor_id)
        .bind(occurred_at)
        .bind(cost_basis)
        .bind(old_cost_minor)
        .bind(new_cost_minor)
        .bind(note)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn list_all_raw(conn: &mut SqliteConnection) -> Result<Vec<RawRepairRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT r.id, r.ticket_no, r.service_kind, r.customer_name, r.customer_phone,
                r.device_name, r.imei, r.device_lock, r.issue, r.accessories,
                r.due_label, r.status, r.estimated_price_minor, r.final_price_minor,
                r.parts_cost_minor, r.part_name, r.part_supplier,
                r.deposit_minor, r.pay_method, r.technician_name,
                r.warranty_days, r.note, r.created_by,
                COALESCE(u.display_name, r.created_by) AS created_by_name,
                r.created_at, r.delivered_at, r.cancelled_at,
                COALESCE(r.cancelled_parts_status, CASE WHEN EXISTS (
                    SELECT 1 FROM repair_legacy_part_reviews l
                     WHERE l.repair_id=r.id AND l.review_kind='used_acknowledged'
                ) THEN 'used_acknowledged' END) AS cancelled_parts_status,
                CASE WHEN r.cancelled_parts_status IS NULL AND EXISTS (
                    SELECT 1 FROM repair_legacy_part_reviews l
                     WHERE l.repair_id=r.id AND l.review_kind='used_acknowledged'
                ) THEN r.parts_cost_minor ELSE r.cancelled_parts_cost_minor END AS cancelled_parts_cost_minor,
                COALESCE((SELECT -SUM(p.signed_minor) FROM cash_source_postings p
                           WHERE p.source_kind='repair_cash_refund' AND p.source_id=r.id),0) AS verified_refund_minor,
                EXISTS(SELECT 1 FROM uncertain_repair_refunds u WHERE u.repair_id=r.id AND NOT EXISTS (SELECT 1 FROM repair_cash_refund_reviews v WHERE v.repair_id=u.repair_id)) AS refund_source_unresolved
           FROM repairs r
           LEFT JOIN users u ON u.id = r.created_by
          ORDER BY
            CASE r.status
              WHEN 'received' THEN 1
              WHEN 'diagnosing' THEN 2
              WHEN 'waiting' THEN 3
              WHEN 'ready' THEN 4
              WHEN 'delivered' THEN 5
              ELSE 6
            END ASC,
            COALESCE(r.delivered_at, r.created_at) DESC,
            r.id DESC",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(map_raw_row).collect())
}

fn in_window(ts: i64, from_ts: Option<i64>, to_ts: Option<i64>) -> bool {
    if let Some(f) = from_ts {
        if ts < f {
            return false;
        }
    }
    if let Some(t) = to_ts {
        if ts > t {
            return false;
        }
    }
    true
}

fn accumulate_payment(bucket: &mut RepairKindFinancialBucket, method: &str, amount_minor: i64) {
    if amount_minor <= 0 {
        return;
    }
    match method {
        "vf" => bucket.vf_collected_minor += amount_minor,
        "instapay" => bucket.instapay_collected_minor += amount_minor,
        "card" => bucket.card_collected_minor += amount_minor,
        _ => bucket.cash_collected_minor += amount_minor,
    }
}

fn add_to_bucket(
    bucket: &mut RepairKindFinancialBucket,
    row: &RawRepairRow,
    created_in_period: bool,
    delivered_in_period: bool,
    cancelled_in_period: bool,
    is_open: bool,
) {
    // An undated cancellation has no report period. Keep the entire ticket out
    // of financial buckets until its owner records a local calendar date; the
    // review list reports it separately without suppressing unrelated rows.
    if row.status == "cancelled" && row.cancelled_at.is_none() {
        return;
    }
    if let Some(recorded) = &mut bucket.recorded_parts_cost_minor {
        if delivered_in_period && row.delivered_at.is_some() { *recorded += row.parts_cost_minor; }
        if row.status == "cancelled" && cancelled_in_period {
            match row.cancelled_parts_status.as_deref() {
                Some("no_parts") => {},
                Some("used") => if let Some(cost) = row.cancelled_parts_cost_minor {
                    *recorded += if row.delivered_at.is_some() { cost - row.parts_cost_minor } else { cost };
                } else { bucket.pending_parts_count += 1; },
                Some("used_acknowledged") => if row.delivered_at.is_none() { *recorded += row.parts_cost_minor; },
                _ => bucket.pending_parts_count += 1,
            }
        }
    }
    if is_open {
        bucket.open_count += 1;
        if row.status == "ready" {
            bucket.ready_count += 1;
        }
    }
    if created_in_period || delivered_in_period || cancelled_in_period || is_open {
        bucket.tickets_count += 1;
    }
    // Deposit collected at intake (cash)
    if created_in_period && row.deposit_minor > 0 {
        bucket.deposit_collected_minor += row.deposit_minor;
        bucket.total_revenue_minor += row.deposit_minor;
        accumulate_payment(bucket, "cash", row.deposit_minor);
    }
    // Remaining amount collected on delivery (`pay_method`)
    if row.delivered_at.is_some() && delivered_in_period {
        bucket.delivered_count += 1;
        let delivery_slice = (row.final_price_minor - row.deposit_minor).max(0);
        bucket.delivery_collected_minor += delivery_slice;
        bucket.total_revenue_minor += delivery_slice;
        accumulate_payment(bucket, &row.pay_method, delivery_slice);
        if let Some(ref mut parts) = bucket.parts_cost_minor {
            *parts += row.parts_cost_minor;
        }
    }
    if row.status == "cancelled" && cancelled_in_period {
        bucket.cancelled_count += 1;
        if row.refund_source_unresolved {
            bucket.unresolved_refund_count += 1;
            bucket.net_profit_minor = None;
        }
        match row.cancelled_parts_status.as_deref() {
            Some("no_parts") => {}
            Some("used") => {
                if row.cancelled_parts_cost_minor.is_none() {
                    bucket.parts_cost_minor = None;
                    bucket.net_profit_minor = None;
                }
                if let (Some(parts), Some(cost)) =
                    (&mut bucket.parts_cost_minor, row.cancelled_parts_cost_minor)
                {
                    // A delivered ticket already recorded its original part
                    // cost in that delivery period. The cancellation period
                    // credits only the amount returned to sellable stock.
                    *parts += if row.delivered_at.is_some() {
                        cost - row.parts_cost_minor
                    } else {
                        cost
                    };
                }
            }
            Some("used_acknowledged") => {
                if let Some(parts) = &mut bucket.parts_cost_minor {
                    // The manager attested historical use. Keep the recorded
                    // legacy cost; no stock movement is created or changed.
                    if row.delivered_at.is_none() {
                        *parts += row.parts_cost_minor;
                    }
                }
            }
            _ => {
                bucket.parts_cost_minor = None;
                bucket.net_profit_minor = None;
            }
        }
    }
    if bucket.unresolved_refund_count == 0 {
      if let (Some(parts), Some(ref mut profit)) =
        (bucket.parts_cost_minor, &mut bucket.net_profit_minor)
      {
          *profit = bucket.total_revenue_minor - parts;
      }
    }
    bucket.recorded_profit_minor = bucket.recorded_parts_cost_minor.map(|cost| bucket.total_revenue_minor - cost);
}

fn apply_period_refund(bucket: &mut RepairKindFinancialBucket, amount: i64) {
    bucket.verified_refund_minor += amount;
    bucket.total_revenue_minor -= amount;
    bucket.cash_collected_minor -= amount;
    if let Some(profit) = &mut bucket.net_profit_minor { *profit -= amount; }
    if let Some(profit) = &mut bucket.recorded_profit_minor { *profit -= amount; }
}

async fn period_repair_refunds(conn: &mut SqliteConnection, from_ts: Option<i64>, to_ts: Option<i64>) -> Result<BTreeMap<String, i64>, sqlx::Error> {
    let rows = sqlx::query("SELECT source_id, -SUM(signed_minor) AS amount FROM cash_source_postings WHERE source_kind='repair_cash_refund' AND (?1 IS NULL OR occurred_at>=?1) AND (?2 IS NULL OR occurred_at<=?2) GROUP BY source_id")
        .bind(from_ts).bind(to_ts).fetch_all(conn).await?;
    Ok(rows.into_iter().map(|r| (r.get("source_id"), r.get("amount"))).collect())
}

pub async fn build_overview(
    conn: &mut SqliteConnection,
    from_ts: Option<i64>,
    to_ts: Option<i64>,
    include_cost: bool,
) -> Result<RepairsOverview, sqlx::Error> {
    let undated_cancellations = list_undated_cancellations(conn).await?;
    let raw_rows = list_all_raw(conn).await?;
    let refunds = period_repair_refunds(conn, from_ts, to_ts).await?;

    let mut hardware = RepairKindFinancialBucket::empty("hardware", include_cost);
    let mut software = RepairKindFinancialBucket::empty("software", include_cost);
    let mut combined = RepairKindFinancialBucket::empty("all", include_cost);

    #[derive(Default)]
    struct TechAcc {
        hw_count: i64,
        sw_count: i64,
        delivered_count: i64,
        hw_rev: i64,
        sw_rev: i64,
        parts_cost: i64,
        cost_unknown: bool,
    }
    let mut tech_map: BTreeMap<String, TechAcc> = BTreeMap::new();
    let mut visible_tickets = Vec::new();

    for row in raw_rows {
        let period_refund = refunds.get(&row.id).copied().unwrap_or(0);
        let is_open = matches!(
            row.status.as_str(),
            "received" | "diagnosing" | "waiting" | "ready"
        );
        let created_in_period = in_window(row.created_at, from_ts, to_ts);
        let delivered_in_period = row
            .delivered_at
            .map(|d| in_window(d, from_ts, to_ts))
            .unwrap_or(false);
        let cancelled_in_period = row.cancelled_at
            .map(|at| in_window(at, from_ts, to_ts))
            .unwrap_or(false);

        if row.service_kind == "software" {
            add_to_bucket(
                &mut software,
                &row,
                created_in_period,
                delivered_in_period,
                cancelled_in_period,
                is_open,
            );
        } else {
            add_to_bucket(
                &mut hardware,
                &row,
                created_in_period,
                delivered_in_period,
                cancelled_in_period,
                is_open,
            );
        }
        add_to_bucket(
            &mut combined,
            &row,
            created_in_period,
            delivered_in_period,
            cancelled_in_period,
            is_open,
        );
        if period_refund != 0 {
            if row.service_kind == "software" { apply_period_refund(&mut software, period_refund); }
            else { apply_period_refund(&mut hardware, period_refund); }
            apply_period_refund(&mut combined, period_refund);
            if let Some(tech) = row.technician_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let entry = tech_map.entry(tech.to_owned()).or_default();
                if row.service_kind == "software" { entry.sw_rev -= period_refund; }
                else { entry.hw_rev -= period_refund; }
            }
        }

        // Technician breakdown in period
        let undated_cancellation = row.status == "cancelled" && row.cancelled_at.is_none();
        if !undated_cancellation && (created_in_period || delivered_in_period || is_open) {
            if let Some(tech) = row
                .technician_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let entry = tech_map.entry(tech.to_owned()).or_default();
                if row.service_kind == "software" {
                    entry.sw_count += 1;
                } else {
                    entry.hw_count += 1;
                }
                let mut rev_in_period = 0;
                if created_in_period && row.deposit_minor > 0 {
                    rev_in_period += row.deposit_minor;
                }
                if row.delivered_at.is_some() && delivered_in_period {
                    entry.delivered_count += 1;
                    rev_in_period += (row.final_price_minor - row.deposit_minor).max(0);
                    entry.parts_cost += row.parts_cost_minor;
                }
                if row.service_kind == "software" {
                    entry.sw_rev += rev_in_period;
                } else {
                    entry.hw_rev += rev_in_period;
                }
            }
        }

        if row.status == "cancelled" && cancelled_in_period {
            if let Some(tech) = row
                .technician_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let entry = tech_map.entry(tech.to_owned()).or_default();
                if row.refund_source_unresolved {
                    entry.cost_unknown = true;
                }
                match row.cancelled_parts_status.as_deref() {
                    Some("no_parts") => {}
                    Some("used") => {
                        if let Some(cost) = row.cancelled_parts_cost_minor {
                            entry.parts_cost += if row.delivered_at.is_some() { cost - row.parts_cost_minor } else { cost };
                        } else { entry.cost_unknown = true; }
                    }
                    Some("used_acknowledged") => {
                        if row.delivered_at.is_none() {
                            entry.parts_cost += row.parts_cost_minor;
                        }
                    }
                    _ => entry.cost_unknown = true,
                }
            }
        }

        let pending_part_settlement =
            row.status == "cancelled" && row.cancelled_parts_status.is_none();
        if is_open || created_in_period || delivered_in_period || cancelled_in_period || pending_part_settlement {
            visible_tickets.push(row.into_ticket(include_cost));
        }
    }

    let mut technicians: Vec<RepairTechnicianSummary> = tech_map
        .into_iter()
        .map(|(technician_name, acc)| {
            let total_revenue_minor = acc.hw_rev + acc.sw_rev;
            let net = total_revenue_minor - acc.parts_cost;
            RepairTechnicianSummary {
                technician_name,
                hardware_count: acc.hw_count,
                software_count: acc.sw_count,
                delivered_count: acc.delivered_count,
                hardware_revenue_minor: acc.hw_rev,
                software_revenue_minor: acc.sw_rev,
                total_revenue_minor,
                parts_cost_minor: if include_cost && !acc.cost_unknown { Some(acc.parts_cost) } else { None },
                net_profit_minor: if include_cost && !acc.cost_unknown { Some(net) } else { None },
                recorded_profit_minor: if include_cost { Some(net) } else { None },
                needs_review: acc.cost_unknown,
            }
        })
        .collect();
    technicians.sort_by(|a, b| {
        b.total_revenue_minor
            .cmp(&a.total_revenue_minor)
            .then_with(|| a.technician_name.cmp(&b.technician_name))
    });

    Ok(RepairsOverview {
        tickets: visible_tickets,
        hardware,
        software,
        combined,
        technicians,
        undated_cancellations,
    })
}

impl From<sqlx::Error> for RepairError {
    fn from(_: sqlx::Error) -> Self {
        RepairError::NotFound
    }
}

/// Append a cash settlement at delivery time using the existing repair row.
/// The actor is the delivering session, not the creator of the ticket.
pub async fn capture_cash_delivery(conn: &mut SqliteConnection, id: &str, actor: &str) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO cash_source_postings(source_kind,source_id,shift_id,drawer_id,signed_minor,actor_id,occurred_at) SELECT 'repair_delivery',r.id,sh.id,sd.drawer_id,r.final_price_minor-r.deposit_minor,?2,r.delivered_at FROM repairs r LEFT JOIN shifts sh ON sh.status='open' AND r.delivered_at>=sh.opened_at LEFT JOIN shift_drawers sd ON sd.shift_id=sh.id WHERE r.id=?1 AND r.status='delivered' AND r.pay_method='cash' AND r.final_price_minor>r.deposit_minor")
        .bind(id).bind(actor).execute(&mut *conn).await?;
    Ok(())
}

/// Capture a refund only when every collected piastre is already represented
/// by known cash receipt postings. Mixed or historical sources remain outside
/// this partial projection rather than being falsely identified as cash.
pub async fn capture_proven_cash_refund(conn: &mut SqliteConnection, id: &str, refund_minor: i64, actor: &str, occurred_at: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("INSERT INTO cash_source_postings(source_kind,source_id,shift_id,drawer_id,signed_minor,actor_id,occurred_at) SELECT 'repair_cash_refund',r.id,sh.id,sd.drawer_id,-?2,?3,?4 FROM repairs r LEFT JOIN shifts sh ON sh.status='open' AND ?4>=sh.opened_at LEFT JOIN shift_drawers sd ON sd.shift_id=sh.id WHERE r.id=?1 AND r.status='cancelled' AND r.pay_method='cash' AND ?2>0 AND ?2=(SELECT COALESCE(SUM(p.signed_minor),0) FROM cash_source_postings p WHERE p.source_id=r.id AND p.source_kind IN ('repair_deposit','repair_delivery'))")
        .bind(id).bind(refund_minor).bind(actor).bind(occurred_at).execute(&mut *conn).await?;
    Ok(result.rows_affected() == 1)
}

/// Explicitly retain an unresolved payout instead of silently dropping it or
/// inventing a method/drawer. This is a gap record, not a money movement.
pub async fn record_uncertain_repair_refund(conn: &mut SqliteConnection, id: &str, amount: i64, actor: &str, at: i64) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO uncertain_repair_refunds(repair_id,shift_id,amount_minor,actor_id,occurred_at) SELECT ?1,s.id,?2,?3,?4 FROM (SELECT 1) x LEFT JOIN shifts s ON s.status='open' AND ?4>=s.opened_at")
        .bind(id).bind(amount).bind(actor).bind(at).execute(&mut *conn).await?;
    Ok(())
}

#[cfg(test)]
mod accounting_tests {
    use super::*;

    #[tokio::test]
    async fn refund_is_selected_by_payment_date_not_cancellation_date() {
        use sqlx::Connection;
        let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE cash_source_postings (source_kind TEXT, source_id TEXT, signed_minor INTEGER, occurred_at INTEGER)").execute(&mut conn).await.unwrap();
        sqlx::query("INSERT INTO cash_source_postings VALUES ('repair_cash_refund','r1',-200,2000),('repair_deposit','r1',200,1000)").execute(&mut conn).await.unwrap();
        assert!(period_repair_refunds(&mut conn, Some(1000), Some(1999)).await.unwrap().is_empty());
        let payout = period_repair_refunds(&mut conn, Some(2000), Some(2999)).await.unwrap();
        assert_eq!(payout.get("r1"), Some(&200));
        let mut bucket = RepairKindFinancialBucket::empty("hardware", true);
        apply_period_refund(&mut bucket, *payout.get("r1").unwrap());
        assert_eq!(bucket.total_revenue_minor, -200);
        assert_eq!(bucket.recorded_profit_minor, Some(-200));
        assert_eq!(bucket.cash_collected_minor, -200);
    }

    fn row(status: &str, parts_status: Option<&str>, cancel_cost: Option<i64>) -> RawRepairRow {
        RawRepairRow {
            id: "repair".into(), ticket_no: "R-1".into(), service_kind: "hardware".into(),
            customer_name: String::new(), customer_phone: String::new(), device_name: "device".into(),
            imei: None, device_lock: String::new(), issue: "issue".into(), accessories: String::new(),
            due_label: String::new(), status: status.into(), estimated_price_minor: 1000,
            final_price_minor: if status == "delivered" { 1000 } else { 0 }, parts_cost_minor: 500,
            part_name: String::new(), part_supplier: String::new(), deposit_minor: 100,
            pay_method: "cash".into(), technician_name: None, warranty_days: 0, note: String::new(),
            created_by: "user".into(), created_by_name: "user".into(), created_at: 1,
            delivered_at: (status == "delivered").then_some(2), cancelled_at: (status == "cancelled").then_some(3),
            cancelled_parts_status: parts_status.map(str::to_owned), cancelled_parts_cost_minor: cancel_cost,
            verified_refund_minor: 0, refund_source_unresolved: false,
        }
    }

    #[test]
    fn open_estimate_does_not_enter_actual_cost_or_profit() {
        let mut bucket = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut bucket, &row("received", None, None), true, false, false, true);
        assert_eq!(bucket.parts_cost_minor, Some(0));
        assert_eq!(bucket.net_profit_minor, Some(100));
    }

    #[test]
    fn delivery_recognizes_final_cost_in_delivery_period() {
        let mut bucket = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut bucket, &row("delivered", None, None), true, true, false, false);
        assert_eq!(bucket.parts_cost_minor, Some(500));
        assert_eq!(bucket.net_profit_minor, Some(500));
    }

    #[test]
    fn cancellation_cost_requires_explicit_disposition() {
        let mut no_parts = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut no_parts, &row("cancelled", Some("no_parts"), None), false, false, true, false);
        assert_eq!(no_parts.parts_cost_minor, Some(0));
        assert_eq!(no_parts.net_profit_minor, Some(0));

        let mut used = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut used, &row("cancelled", Some("used"), Some(250)), false, false, true, false);
        assert_eq!(used.parts_cost_minor, Some(250));
        assert_eq!(used.net_profit_minor, Some(-250));

        let mut pending = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut pending, &row("cancelled", None, None), false, false, true, false);
        assert_eq!(pending.parts_cost_minor, None);
        assert_eq!(pending.net_profit_minor, None);

        let mut missing_used_cost = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut missing_used_cost, &row("cancelled", Some("used"), None), false, false, true, false);
        assert_eq!(missing_used_cost.parts_cost_minor, None);
        assert_eq!(missing_used_cost.net_profit_minor, None);
        assert_eq!(missing_used_cost.pending_parts_count, 1);
        assert_eq!(missing_used_cost.recorded_parts_cost_minor, Some(0));
    }

    #[test]
    fn pending_cancellation_preserves_recorded_totals() {
        let mut bucket = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut bucket, &row("delivered", None, None), true, true, false, false);
        add_to_bucket(&mut bucket, &row("cancelled", None, None), false, false, true, false);
        assert_eq!(bucket.parts_cost_minor, None);
        assert_eq!(bucket.recorded_parts_cost_minor, Some(500));
        assert_eq!(bucket.recorded_profit_minor, Some(500));
        assert_eq!(bucket.pending_parts_count, 1);
    }

    #[test]
    fn cancelled_part_cost_is_redacted_when_cost_visibility_is_disabled() {
        let ticket = row("cancelled", Some("used"), Some(250)).into_ticket(false);
        assert_eq!(ticket.parts_cost_minor, None);
        assert_eq!(ticket.cancelled_parts_cost_minor, None);
    }

    #[test]
    fn cancellation_preserves_original_period_and_posts_verified_refund_in_cancel_period() {
        let mut cancelled = row("cancelled", Some("used"), Some(30));
        cancelled.created_at = 10;
        cancelled.deposit_minor = 50;
        cancelled.final_price_minor = 200;
        cancelled.parts_cost_minor = 80;
        cancelled.delivered_at = Some(20);
        cancelled.cancelled_at = Some(40);
        cancelled.verified_refund_minor = 200;

        let mut original = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut original, &cancelled, true, true, false, false);
        assert_eq!(original.tickets_count, 1);
        assert_eq!(original.delivered_count, 1);
        assert_eq!(original.cancelled_count, 0);
        assert_eq!(original.total_revenue_minor, 200);
        assert_eq!(original.parts_cost_minor, Some(80));

        let mut correction = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut correction, &cancelled, false, false, true, false);
        apply_period_refund(&mut correction, 200);
        assert_eq!(correction.cancelled_count, 1);
        assert_eq!(correction.verified_refund_minor, 200);
        assert_eq!(correction.total_revenue_minor, -200);
        assert_eq!(correction.cash_collected_minor, -200);
        assert_eq!(correction.parts_cost_minor, Some(-50), "returned stock credits its cost in the cancellation period");
        assert_eq!(correction.net_profit_minor, Some(-150));

        let mut unresolved = cancelled;
        unresolved.verified_refund_minor = 0;
        unresolved.refund_source_unresolved = true;
        let mut pending_refund = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut pending_refund, &unresolved, false, false, true, false);
        assert_eq!(pending_refund.unresolved_refund_count, 1);
        assert_eq!(pending_refund.net_profit_minor, None, "an unverified payout cannot be shown as a confirmed net");
    }
}
