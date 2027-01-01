//! SQLite repository for Repairs & Software (`الصيانة والسوفت وير`, Plan item 2.1, `ADR-031`).

use std::collections::BTreeMap;

use sqlx::{Row, SqliteConnection};

use crate::domain::repair::{
    RepairBrandOption, RepairError, RepairFaultPreset, RepairId, RepairKindFinancialBucket,
    RepairPartLine, RepairPayMethod, RepairServiceKind, RepairStatus, RepairTechnicianSummary,
    RepairTicket, RepairsOverview, UndatedRepairCancellation,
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
    pub brand_id: Option<&'a str>,
    pub model_name: Option<&'a str>,
    pub device_condition: &'a str,
    pub due_at: Option<i64>,
    pub deposit_pay_method: Option<&'a str>,
    pub deposit_wallet_id: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairPartIssue {
    pub id: String,
    pub repair_id: String,
    pub product_id: String,
    pub product_name: String,
    pub stock_movement_id: String,
    pub unit_cost_minor: i64,
    pub refund_minor: Option<i64>,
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
    pub recorded_by: String,
    pub recorded_by_name: String,
    pub recorded_at: i64,
}

pub async fn list_repair_damaged_stock(
    conn: &mut SqliteConnection,
) -> Result<Vec<RepairDamagedStockEntry>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT pd.disposition,pd.id AS disposition_id,i.repair_id,r.ticket_no,i.product_id,p.name AS product_name,
                1 AS quantity,pd.unit_cost_minor,pd.refund_minor,pd.evidence,pd.actor_id AS recorded_by,
                COALESCE(u.display_name,pd.actor_id) AS recorded_by_name,pd.occurred_at AS recorded_at
           FROM repair_part_dispositions pd
           JOIN repair_part_issues i ON i.id=pd.issue_id
           JOIN repairs r ON r.id=i.repair_id
           JOIN products p ON p.id=i.product_id
           LEFT JOIN users u ON u.id=pd.actor_id
          ORDER BY pd.occurred_at DESC,pd.id DESC",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(|row| RepairDamagedStockEntry {
        disposition: row.get("disposition"),
        disposition_id: row.get("disposition_id"),
        repair_id: row.get("repair_id"),
        ticket_no: row.get("ticket_no"),
        product_id: row.get("product_id"),
        product_name: row.get("product_name"),
        quantity: row.get("quantity"),
        unit_cost_minor: row.get("unit_cost_minor"),
        refund_minor: row.get("refund_minor"),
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
                i.unit_cost_minor,i.issued_by,i.issued_at,d.disposition,d.evidence,d.refund_minor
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
        refund_minor: row.get("refund_minor"),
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
                i.unit_cost_minor,i.issued_by,i.issued_at,d.disposition,d.evidence,d.refund_minor
           FROM repair_part_issues i
           JOIN products p ON p.id=i.product_id
           LEFT JOIN repair_part_dispositions d ON d.issue_id=i.id
          WHERE i.repair_id=?1
          ORDER BY i.issued_at,i.id",
    ).bind(repair_id).fetch_all(&mut *conn).await?;
    Ok(rows.into_iter().map(|row| RepairPartIssue {
        id: row.get("id"), repair_id: row.get("repair_id"), product_id: row.get("product_id"),
        product_name: row.get("product_name"), stock_movement_id: row.get("stock_movement_id"),
        unit_cost_minor: row.get("unit_cost_minor"),
        refund_minor: row.get("refund_minor"), issued_by: row.get("issued_by"),
        issued_at: row.get("issued_at"), disposition: row.get("disposition"), evidence: row.get("evidence"),
    }).collect())
}

pub async fn find_repair_part_issue(
    conn: &mut SqliteConnection,
    issue_id: &str,
) -> Result<Option<RepairPartIssue>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT i.id,i.repair_id,i.product_id,p.name AS product_name,i.stock_movement_id,
                i.unit_cost_minor,i.issued_by,i.issued_at,d.disposition,d.evidence,d.refund_minor
           FROM repair_part_issues i
           JOIN products p ON p.id=i.product_id
           LEFT JOIN repair_part_dispositions d ON d.issue_id=i.id
          WHERE i.id=?1",
    ).bind(issue_id).fetch_optional(&mut *conn).await?;
    Ok(row.map(|row| RepairPartIssue {
        id: row.get("id"), repair_id: row.get("repair_id"), product_id: row.get("product_id"),
        product_name: row.get("product_name"), stock_movement_id: row.get("stock_movement_id"),
        unit_cost_minor: row.get("unit_cost_minor"),
        refund_minor: row.get("refund_minor"), issued_by: row.get("issued_by"),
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
    refund_minor: Option<i64>,
    actor_id: &str,
    occurred_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO repair_part_dispositions(id,issue_id,disposition,evidence,unit_cost_minor,stock_movement_id,refund_minor,actor_id,occurred_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)")
        .bind(id).bind(issue_id).bind(disposition).bind(evidence).bind(unit_cost_minor)
        .bind(stock_movement_id).bind(refund_minor).bind(actor_id).bind(occurred_at)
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

pub async fn record_historical_part_cost_review(
    conn: &mut SqliteConnection,
    id: &str,
    repair_id: &str,
    cost_minor: i64,
    evidence_reference: &str,
    actor_id: &str,
    approved_by: &str,
    occurred_at: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query("INSERT INTO repair_historical_part_cost_reviews(id,repair_id,cost_minor,evidence_reference,actor_id,approved_by,occurred_at) VALUES(?1,?2,?3,?4,?5,?6,?7)")
        .bind(id).bind(repair_id).bind(cost_minor).bind(evidence_reference).bind(actor_id).bind(approved_by).bind(occurred_at)
        .execute(&mut *conn).await?;
    let result = sqlx::query("UPDATE repairs SET cancelled_parts_cost_minor=?1 WHERE id=?2 AND status='cancelled' AND cancelled_parts_status='used' AND cancelled_parts_cost_minor IS NULL")
        .bind(cost_minor).bind(repair_id).execute(&mut *conn).await?;
    Ok(result.rows_affected() == 1)
}

pub async fn settle_cancelled_repair_parts_if_complete(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let (issued, pending, consumed_or_damaged, cost): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(i.id),
                SUM(CASE WHEN d.id IS NULL THEN 1 ELSE 0 END),
                SUM(CASE WHEN d.disposition IN ('damaged','consumed') OR (d.disposition='merchant_return' AND d.refund_minor < i.unit_cost_minor) THEN 1 ELSE 0 END),
                COALESCE(SUM(CASE WHEN d.disposition IN ('damaged','consumed') THEN i.unit_cost_minor WHEN d.disposition='merchant_return' THEN i.unit_cost_minor - d.refund_minor ELSE 0 END),0)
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
}

impl RawRepairRow {
    pub fn into_ticket(self, include_cost: bool) -> RepairTicket {
        let is_cancelled = self.status == "cancelled";
        let collected_minor = match self.status.as_str() {
            "cancelled" => 0,
            // With an explicit refund record the shop kept exactly the final
            // price; without one (historical) the old reading stands.
            "delivered" if self.refund_minor.is_some() => self.final_price_minor,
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
            // Masked in every payload (`0062`): the code itself is only
            // readable through the audited reveal command.
            has_device_lock: !self.device_lock.is_empty(),
            device_lock: String::new(),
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
            brand_id: self.brand_id,
            model_name: self.model_name,
            device_condition: self.device_condition,
            due_at: self.due_at,
            ready_at: self.ready_at,
            waiting_reason: self.waiting_reason,
            approved_price_minor: self.approved_price_minor,
            approved_at: self.approved_at,
            approved_by: self.approved_by,
            approval_method: self.approval_method,
            original_estimated_price_minor: self.original_estimated_price_minor,
            deposit_pay_method: self.deposit_pay_method,
            deposit_wallet_id: self.deposit_wallet_id,
            refund_minor: self.refund_minor,
            refund_pay_method: self.refund_pay_method,
            refund_wallet_id: self.refund_wallet_id,
            refunded_at: self.refunded_at,
            cancellation_refund_minor: self.cancellation_refund_minor,
            cancellation_refund_pay_method: self.cancellation_refund_pay_method,
            cancellation_refund_wallet_id: self.cancellation_refund_wallet_id,
            cancellation_refunded_at: self.cancellation_refunded_at,
            cancellation_refunded_by: self.cancellation_refunded_by,
            part_lines: Vec::new(),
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
        brand_id: r.get("brand_id"),
        model_name: r.get("model_name"),
        device_condition: r.get("device_condition"),
        due_at: r.get("due_at"),
        ready_at: r.get("ready_at"),
        waiting_reason: r.get("waiting_reason"),
        approved_price_minor: r.get("approved_price_minor"),
        approved_at: r.get("approved_at"),
        approved_by: r.get("approved_by"),
        approval_method: r.get("approval_method"),
        original_estimated_price_minor: r.get("original_estimated_price_minor"),
        deposit_pay_method: r.get("deposit_pay_method"),
        deposit_wallet_id: r.get("deposit_wallet_id"),
        refund_minor: r.get("refund_minor"),
        refund_pay_method: r.get("refund_pay_method"),
        refund_wallet_id: r.get("refund_wallet_id"),
        refunded_at: r.get("refunded_at"),
        cancellation_refund_minor: r.get("cancellation_refund_minor"),
        cancellation_refund_pay_method: r.get("cancellation_refund_pay_method"),
        cancellation_refund_wallet_id: r.get("cancellation_refund_wallet_id"),
        cancellation_refunded_at: r.get("cancellation_refunded_at"),
        cancellation_refunded_by: r.get("cancellation_refunded_by"),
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
                r.brand_id, r.model_name, r.device_condition, r.due_at,
                r.ready_at, r.waiting_reason, r.approved_price_minor,
                r.approved_at, r.approved_by, r.approval_method,
                r.original_estimated_price_minor, r.deposit_pay_method,
                r.deposit_wallet_id, r.refund_minor, r.refund_pay_method,
                r.refund_wallet_id, r.refunded_at,
                r.cancellation_refund_minor, r.cancellation_refund_pay_method,
                r.cancellation_refund_wallet_id, r.cancellation_refunded_at,
                r.cancellation_refunded_by,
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
            part_name, part_supplier, brand_id, model_name,
            device_condition, due_at, original_estimated_price_minor,
            deposit_pay_method, deposit_wallet_id
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5,
            ?6, ?7, ?8, ?9, ?10,
            ?11, ?12, ?13, ?14,
            ?15, ?16, ?17, ?18,
            ?19, ?20, ?21, ?22, ?23,
            ?24, ?25, ?26, ?27,
            ?28, ?29, ?13,
            ?30, ?31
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
    .bind(row.brand_id)
    .bind(row.model_name)
    .bind(row.device_condition)
    .bind(row.due_at)
    .bind(row.deposit_pay_method)
    .bind(row.deposit_wallet_id)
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
    waiting_reason: Option<Option<&str>>,
    now_ms: i64,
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

    // `ready_at` stamps the first entry into ready and clears when the
    // ticket moves back; `waiting_reason` only lives while waiting.
    let next_waiting_reason: Option<&str> = if status == RepairStatus::Waiting {
        match waiting_reason {
            Some(reason) => reason,
            None => existing.waiting_reason.as_deref(),
        }
    } else {
        None
    };
    sqlx::query(
        "UPDATE repairs
            SET status = ?1,
                technician_name = ?2,
                estimated_price_minor = ?3,
                parts_cost_minor = ?4,
                note = ?5,
                part_name = ?6,
                part_supplier = ?7,
                ready_at = CASE WHEN ?1 = 'ready'
                                THEN COALESCE(ready_at, ?9) ELSE NULL END,
                waiting_reason = ?10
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
    .bind(now_ms)
    .bind(next_waiting_reason)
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
    /// Customer approval recorded atomically with this delivery when the
    /// final price is above the quoted/previously approved price. `None`
    /// leaves any approval already on the ticket untouched.
    pub approved_price_minor: Option<i64>,
    pub approved_at: Option<i64>,
    pub approved_by: Option<&'a str>,
    pub approval_method: Option<&'a str>,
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
                delivered_at = ?7,
                device_lock = '',
                waiting_reason = NULL,
                approved_price_minor = COALESCE(?9, approved_price_minor),
                approved_at = COALESCE(?10, approved_at),
                approved_by = COALESCE(?11, approved_by),
                approval_method = COALESCE(?12, approval_method)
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
    .bind(update.approved_price_minor)
    .bind(update.approved_at)
    .bind(update.approved_by)
    .bind(update.approval_method)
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

    sqlx::query("UPDATE repairs SET status = 'cancelled', note = ?1, cancelled_at = ?2, cancelled_parts_status = ?3, cancelled_parts_cost_minor = ?4, device_lock = '', waiting_reason = NULL WHERE id = ?5")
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
                r.brand_id, r.model_name, r.device_condition, r.due_at,
                r.ready_at, r.waiting_reason, r.approved_price_minor,
                r.approved_at, r.approved_by, r.approval_method,
                r.original_estimated_price_minor, r.deposit_pay_method,
                r.deposit_wallet_id, r.refund_minor, r.refund_pay_method,
                r.refund_wallet_id, r.refunded_at,
                r.cancellation_refund_minor, r.cancellation_refund_pay_method,
                r.cancellation_refund_wallet_id, r.cancellation_refunded_at,
                r.cancellation_refunded_by,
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
    accumulate_payment_signed(bucket, method, amount_minor);
}

/// Signed payment-method accumulation: a deposit correction or a refund
/// dated in this period moves its method's collected figure down (or up)
/// in this period, never by rewriting the intake period.
fn accumulate_payment_signed(
    bucket: &mut RepairKindFinancialBucket,
    method: &str,
    signed_minor: i64,
) {
    match method {
        "vf" => bucket.vf_collected_minor += signed_minor,
        "instapay" => bucket.instapay_collected_minor += signed_minor,
        "card" => bucket.card_collected_minor += signed_minor,
        _ => bucket.cash_collected_minor += signed_minor,
    }
}

/// One append-only deposit correction (`repair_money_adjustments`, `0062`).
#[derive(Debug, Clone)]
pub struct RepairMoneyAdjustment {
    pub repair_id: String,
    pub signed_minor: i64,
    pub pay_method: String,
    pub occurred_at: i64,
}

pub async fn list_money_adjustments(
    conn: &mut SqliteConnection,
) -> Result<Vec<RepairMoneyAdjustment>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT repair_id, signed_minor, pay_method, occurred_at \
           FROM repair_money_adjustments ORDER BY occurred_at ASC, id ASC",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| RepairMoneyAdjustment {
            repair_id: r.get("repair_id"),
            signed_minor: r.get("signed_minor"),
            pay_method: r.get("pay_method"),
            occurred_at: r.get("occurred_at"),
        })
        .collect())
}

/// The deposit allocation as it stood at intake, per method: the current
/// allocation minus every later correction for that method. The intake
/// period reports this; each correction reports signed in its own
/// `occurred_at` period, so a later edit never rewrites a historical day
/// and the periods still sum to the current deposit exactly.
fn original_deposit_allocations(
    row: &RawRepairRow,
    adjustments: &[RepairMoneyAdjustment],
) -> Vec<(String, i64)> {
    let mut by_method: BTreeMap<String, i64> = BTreeMap::new();
    if row.deposit_minor > 0 {
        let method = row.deposit_pay_method.as_deref().unwrap_or("cash");
        *by_method.entry(method.to_owned()).or_default() += row.deposit_minor;
    }
    for adjustment in adjustments {
        *by_method.entry(adjustment.pay_method.clone()).or_default() -=
            adjustment.signed_minor;
    }
    by_method.into_iter().filter(|(_, amount)| *amount != 0).collect()
}

fn add_to_bucket(
    bucket: &mut RepairKindFinancialBucket,
    row: &RawRepairRow,
    created_in_period: bool,
    delivered_in_period: bool,
    cancelled_in_period: bool,
    is_open: bool,
    original_deposit: &[(String, i64)],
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
    // Deposit collected at intake, at its original allocation: a later
    // correction is dated in its own period (see
    // `apply_period_adjustment`), so this period never rewrites.
    if created_in_period {
        for (method, amount) in original_deposit {
            bucket.deposit_collected_minor += amount;
            bucket.total_revenue_minor += amount;
            accumulate_payment_signed(bucket, method, *amount);
        }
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

fn apply_period_refund(bucket: &mut RepairKindFinancialBucket, amount: i64, method: &str) {
    bucket.verified_refund_minor += amount;
    bucket.total_revenue_minor -= amount;
    match method {
        "vf" => bucket.vf_collected_minor -= amount,
        "instapay" => bucket.instapay_collected_minor -= amount,
        "card" => bucket.card_collected_minor -= amount,
        _ => bucket.cash_collected_minor -= amount,
    }
    if let Some(profit) = &mut bucket.net_profit_minor { *profit -= amount; }
    if let Some(profit) = &mut bucket.recorded_profit_minor { *profit -= amount; }
}

/// A deposit correction dated in this period: signed into deposit
/// collected, total revenue, its payment method and profit. The intake
/// period keeps the original allocation, so the two periods sum exact.
fn apply_period_adjustment(
    bucket: &mut RepairKindFinancialBucket,
    signed_minor: i64,
    method: &str,
) {
    bucket.deposit_collected_minor += signed_minor;
    bucket.total_revenue_minor += signed_minor;
    accumulate_payment_signed(bucket, method, signed_minor);
    if let Some(profit) = &mut bucket.net_profit_minor {
        *profit += signed_minor;
    }
    if let Some(profit) = &mut bucket.recorded_profit_minor {
        *profit += signed_minor;
    }
}

/// Verified refunds in the window: proven cash cancellation refunds (the
/// posting) plus explicit delivery refunds (`0062`, the refund columns)
/// plus cancellation refunds with a recorded destination (`0063`, the
/// cancellation columns). A cash refund recorded in columns also has a
/// posting — it is counted once, from the columns, with its real method
/// and destination date.
async fn period_repair_refunds(conn: &mut SqliteConnection, from_ts: Option<i64>, to_ts: Option<i64>) -> Result<Vec<(String, i64, String)>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT source_id AS repair_id, -SUM(signed_minor) AS amount, 'cash' AS method
           FROM cash_source_postings p
          WHERE p.source_kind='repair_cash_refund'
            AND (?1 IS NULL OR p.occurred_at>=?1) AND (?2 IS NULL OR p.occurred_at<=?2)
            AND NOT EXISTS (SELECT 1 FROM repairs r
                             WHERE r.id=p.source_id
                               AND (r.refund_minor IS NOT NULL
                                    OR r.cancellation_refund_minor IS NOT NULL))
          GROUP BY p.source_id
         UNION ALL
         SELECT id, refund_minor, COALESCE(refund_pay_method,'cash')
           FROM repairs
          WHERE refund_minor IS NOT NULL AND refunded_at IS NOT NULL
            AND (?1 IS NULL OR refunded_at>=?1) AND (?2 IS NULL OR refunded_at<=?2)
         UNION ALL
         SELECT id, cancellation_refund_minor,
                COALESCE(cancellation_refund_pay_method,'cash')
           FROM repairs
          WHERE cancellation_refund_minor IS NOT NULL
            AND cancellation_refunded_at IS NOT NULL
            AND (?1 IS NULL OR cancellation_refunded_at>=?1)
            AND (?2 IS NULL OR cancellation_refunded_at<=?2)",
    )
        .bind(from_ts).bind(to_ts).fetch_all(conn).await?;
    Ok(rows.into_iter().map(|r| (r.get("repair_id"), r.get("amount"), r.get("method"))).collect())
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
    // Every deposit correction, grouped by ticket: the intake period reads
    // the original allocation (current minus corrections), and each
    // correction is signed into its own `occurred_at` period.
    let mut adjustments_by_repair: BTreeMap<String, Vec<RepairMoneyAdjustment>> =
        BTreeMap::new();
    for adjustment in list_money_adjustments(conn).await? {
        adjustments_by_repair
            .entry(adjustment.repair_id.clone())
            .or_default()
            .push(adjustment);
    }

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
        let row_refunds: Vec<&(String, i64, String)> =
            refunds.iter().filter(|(id, _, _)| id == &row.id).collect();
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
        let undated_cancellation = row.status == "cancelled" && row.cancelled_at.is_none();
        let row_adjustments: &[RepairMoneyAdjustment] = adjustments_by_repair
            .get(&row.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let original_deposit = original_deposit_allocations(&row, row_adjustments);
        let period_adjustments: Vec<&RepairMoneyAdjustment> = if undated_cancellation {
            Vec::new()
        } else {
            row_adjustments
                .iter()
                .filter(|a| in_window(a.occurred_at, from_ts, to_ts))
                .collect()
        };
        let adjustment_in_period = !period_adjustments.is_empty();

        if row.service_kind == "software" {
            add_to_bucket(
                &mut software,
                &row,
                created_in_period,
                delivered_in_period,
                cancelled_in_period,
                is_open,
                &original_deposit,
            );
        } else {
            add_to_bucket(
                &mut hardware,
                &row,
                created_in_period,
                delivered_in_period,
                cancelled_in_period,
                is_open,
                &original_deposit,
            );
        }
        add_to_bucket(
            &mut combined,
            &row,
            created_in_period,
            delivered_in_period,
            cancelled_in_period,
            is_open,
            &original_deposit,
        );
        for adjustment in &period_adjustments {
            if row.service_kind == "software" {
                apply_period_adjustment(&mut software, adjustment.signed_minor, &adjustment.pay_method);
            } else {
                apply_period_adjustment(&mut hardware, adjustment.signed_minor, &adjustment.pay_method);
            }
            apply_period_adjustment(&mut combined, adjustment.signed_minor, &adjustment.pay_method);
            if let Some(tech) = row.technician_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let entry = tech_map.entry(tech.to_owned()).or_default();
                if row.service_kind == "software" { entry.sw_rev += adjustment.signed_minor; }
                else { entry.hw_rev += adjustment.signed_minor; }
            }
        }
        for (_, period_refund, refund_method) in &row_refunds {
            if row.service_kind == "software" { apply_period_refund(&mut software, *period_refund, refund_method); }
            else { apply_period_refund(&mut hardware, *period_refund, refund_method); }
            apply_period_refund(&mut combined, *period_refund, refund_method);
            if let Some(tech) = row.technician_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let entry = tech_map.entry(tech.to_owned()).or_default();
                if row.service_kind == "software" { entry.sw_rev -= period_refund; }
                else { entry.hw_rev -= period_refund; }
            }
        }

        // Technician breakdown in period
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
                if created_in_period {
                    // Original intake allocation; corrections land signed
                    // in their own period above.
                    rev_in_period += original_deposit.iter().map(|(_, amount)| amount).sum::<i64>();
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
        if is_open || created_in_period || delivered_in_period || cancelled_in_period || pending_part_settlement || adjustment_in_period {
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

    // Part lines ride on their ticket; presets/suggestions/brands are the
    // intake pickers' data, derived from history so nothing is typed twice.
    let mut lines_by_repair: BTreeMap<String, Vec<RepairPartLine>> = BTreeMap::new();
    for line in list_all_part_lines(conn, include_cost).await? {
        lines_by_repair.entry(line.repair_id.clone()).or_default().push(line);
    }
    for ticket in &mut visible_tickets {
        if let Some(lines) = lines_by_repair.remove(&ticket.id) {
            ticket.part_lines = lines;
        }
    }
    let fault_presets = list_fault_presets(conn, false).await?;
    let model_suggestions = model_suggestions(conn).await?;
    let technician_suggestions = technician_suggestions(conn).await?;
    let brands = list_brand_options(conn).await?;

    Ok(RepairsOverview {
        tickets: visible_tickets,
        hardware,
        software,
        combined,
        technicians,
        undated_cancellations,
        fault_presets,
        model_suggestions,
        technician_suggestions,
        brands,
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
    let result = sqlx::query("INSERT INTO cash_source_postings(source_kind,source_id,shift_id,drawer_id,signed_minor,actor_id,occurred_at) SELECT 'repair_cash_refund',r.id,sh.id,sd.drawer_id,-?2,?3,?4 FROM repairs r LEFT JOIN shifts sh ON sh.status='open' AND ?4>=sh.opened_at LEFT JOIN shift_drawers sd ON sd.shift_id=sh.id WHERE r.id=?1 AND r.status='cancelled' AND r.pay_method='cash' AND NOT EXISTS (SELECT 1 FROM cash_source_postings x WHERE x.source_kind='repair_cash_refund' AND x.source_id=r.id) AND ?2>0 AND ?2=(SELECT COALESCE(SUM(p.signed_minor),0) FROM cash_source_postings p WHERE p.source_id=r.id AND p.source_kind IN ('repair_deposit','repair_delivery'))")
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


// ---------------------------------------------------------------------------
// Repairs redesign (`0062`): part lines, fault presets, pickers, patch,
// refund and lock helpers. All SQL for the redesign lives here.
// ---------------------------------------------------------------------------

fn map_part_line(r: sqlx::sqlite::SqliteRow, include_cost: bool) -> RepairPartLine {
    RepairPartLine {
        id: r.get("id"),
        repair_id: r.get("repair_id"),
        state: r.get("state"),
        part_name: r.get("part_name"),
        // Part price is cost: a seller who may not view cost gets `None`,
        // never a fabricated zero.
        price_minor: include_cost.then(|| r.get::<i64, _>("price_minor")),
        supplier_id: r.get("supplier_id"),
        supplier_name: r.get("supplier_name"),
        product_id: r.get("product_id"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
        confirmed_by: r.get("confirmed_by"),
        confirmed_at: r.get("confirmed_at"),
        removed_by: r.get("removed_by"),
        removed_at: r.get("removed_at"),
    }
}

pub async fn list_part_lines(
    conn: &mut SqliteConnection,
    repair_id: &str,
    include_cost: bool,
) -> Result<Vec<RepairPartLine>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, repair_id, state, part_name, price_minor, supplier_id, supplier_name, product_id, created_by, created_at, confirmed_by, confirmed_at, removed_by, removed_at FROM repair_part_lines WHERE repair_id = ?1 ORDER BY created_at ASC, id ASC",
    )
    .bind(repair_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(|r| map_part_line(r, include_cost)).collect())
}

pub async fn list_all_part_lines(
    conn: &mut SqliteConnection,
    include_cost: bool,
) -> Result<Vec<RepairPartLine>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, repair_id, state, part_name, price_minor, supplier_id, supplier_name, product_id, created_by, created_at, confirmed_by, confirmed_at, removed_by, removed_at FROM repair_part_lines ORDER BY repair_id ASC, created_at ASC, id ASC",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(|r| map_part_line(r, include_cost)).collect())
}

pub struct NewPartLine<'a> {
    pub id: &'a str,
    pub repair_id: &'a str,
    pub state: &'a str,
    pub part_name: &'a str,
    pub price_minor: i64,
    pub supplier_id: Option<&'a str>,
    pub supplier_name: &'a str,
    pub product_id: Option<&'a str>,
    pub created_by: &'a str,
    pub created_at: i64,
}

pub async fn insert_part_line(
    conn: &mut SqliteConnection,
    line: NewPartLine<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO repair_part_lines \
            (id, repair_id, state, part_name, price_minor, supplier_id, \
             supplier_name, product_id, created_by, created_at, \
             confirmed_by, confirmed_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
                 CASE WHEN ?3 = 'used' THEN ?9 END, \
                 CASE WHEN ?3 = 'used' THEN ?10 END)",
    )
    .bind(line.id)
    .bind(line.repair_id)
    .bind(line.state)
    .bind(line.part_name)
    .bind(line.price_minor)
    .bind(line.supplier_id)
    .bind(line.supplier_name)
    .bind(line.product_id)
    .bind(line.created_by)
    .bind(line.created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Reprice / rename / re-supplier an expected line (money/part edit).
pub async fn update_part_line(
    conn: &mut SqliteConnection,
    line_id: &str,
    part_name: &str,
    price_minor: i64,
    supplier_id: Option<&str>,
    supplier_name: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE repair_part_lines SET part_name = ?2, price_minor = ?3, \
                supplier_id = ?4, supplier_name = ?5 \
          WHERE id = ?1 AND state = 'expected'",
    )
    .bind(line_id)
    .bind(part_name)
    .bind(price_minor)
    .bind(supplier_id)
    .bind(supplier_name)
    .execute(&mut *conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_part_line_state(
    conn: &mut SqliteConnection,
    line_id: &str,
    state: &str,
    actor: &str,
    at: i64,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE repair_part_lines SET state = ?2, \
                confirmed_by = CASE WHEN ?2 = 'used' THEN ?3 ELSE confirmed_by END, \
                confirmed_at = CASE WHEN ?2 = 'used' THEN ?4 ELSE confirmed_at END, \
                removed_by = CASE WHEN ?2 = 'removed' THEN ?3 ELSE removed_by END, \
                removed_at = CASE WHEN ?2 = 'removed' THEN ?4 ELSE removed_at END \
          WHERE id = ?1 AND state = 'expected'",
    )
    .bind(line_id)
    .bind(state)
    .bind(actor)
    .bind(at)
    .execute(&mut *conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Link a stock-issued product to a line so the same part is never counted
/// twice (stock issue cost and line price are one fact).
pub async fn link_part_line_product(
    conn: &mut SqliteConnection,
    line_id: &str,
    product_id: &str,
    price_minor: i64,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE repair_part_lines SET product_id = ?2, price_minor = ?3 \
          WHERE id = ?1 AND state IN ('expected', 'used')",
    )
    .bind(line_id)
    .bind(product_id)
    .bind(price_minor)
    .execute(&mut *conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Sum of confirmed (`used`) line prices; `None` when the ticket has no
/// lines at all (legacy ticket — legacy fields are its truth).
pub async fn used_part_lines_cost(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let (count, cost): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN state = 'used' \
                    THEN price_minor ELSE 0 END), 0) \
           FROM repair_part_lines WHERE repair_id = ?1",
    )
    .bind(repair_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok((count > 0).then_some(cost))
}

pub async fn has_part_lines(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM repair_part_lines WHERE repair_id = ?1)")
        .bind(repair_id)
        .fetch_one(&mut *conn)
        .await
}

pub async fn supplier_name_by_id(
    conn: &mut SqliteConnection,
    supplier_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM suppliers WHERE id = ?1")
        .bind(supplier_id)
        .fetch_optional(&mut *conn)
        .await
}

pub async fn brand_exists(
    conn: &mut SqliteConnection,
    brand_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM brands WHERE id = ?1)")
        .bind(brand_id)
        .fetch_one(&mut *conn)
        .await
}

pub async fn list_brand_options(
    conn: &mut SqliteConnection,
) -> Result<Vec<RepairBrandOption>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, name, hidden, sort_order FROM brands \
          ORDER BY sort_order ASC, name ASC, id ASC",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| RepairBrandOption {
            id: r.get("id"),
            name: r.get("name"),
            hidden: r.get::<i64, _>("hidden") != 0,
            sort_order: r.get("sort_order"),
        })
        .collect())
}

/// Every model the shop has written before: repair models ∪ product models.
pub async fn model_suggestions(
    conn: &mut SqliteConnection,
) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT model FROM ( \
            SELECT model_name AS model FROM repairs \
             WHERE model_name IS NOT NULL AND trim(model_name) <> '' \
            UNION \
            SELECT model FROM products \
             WHERE model IS NOT NULL AND trim(model) <> '' \
         ) ORDER BY model COLLATE NOCASE ASC",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows)
}

pub async fn technician_suggestions(
    conn: &mut SqliteConnection,
) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT technician_name FROM repairs \
          WHERE technician_name IS NOT NULL AND trim(technician_name) <> '' \
          ORDER BY technician_name COLLATE NOCASE ASC",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows)
}

pub async fn list_fault_presets(
    conn: &mut SqliteConnection,
    include_hidden: bool,
) -> Result<Vec<RepairFaultPreset>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, label, service_kind, sort_order, hidden \
           FROM repair_fault_presets \
          WHERE (?1 = 1 OR hidden = 0) \
          ORDER BY service_kind ASC, sort_order ASC, label COLLATE NOCASE ASC",
    )
    .bind(i64::from(include_hidden))
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| RepairFaultPreset {
            id: r.get("id"),
            label: r.get("label"),
            service_kind: r.get("service_kind"),
            sort_order: r.get("sort_order"),
            hidden: r.get::<i64, _>("hidden") != 0,
        })
        .collect())
}

/// Insert a default preset only when missing: seeding/syncing defaults must
/// never un-hide a chip the shop deliberately hid.
pub async fn insert_fault_preset_if_missing(
    conn: &mut SqliteConnection,
    id: &str,
    label: &str,
    service_kind: &str,
    sort_order: i64,
    created_by: &str,
    created_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO repair_fault_presets \
            (id, label, service_kind, sort_order, hidden, created_by, created_at) \
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6) \
         ON CONFLICT(label, service_kind) DO NOTHING",
    )
    .bind(id)
    .bind(label)
    .bind(service_kind)
    .bind(sort_order)
    .bind(created_by)
    .bind(created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Insert a preset, or un-hide the existing one with the same label/kind
/// (adding a chip the shop hid before brings it back instead of erroring).
pub async fn upsert_fault_preset(
    conn: &mut SqliteConnection,
    id: &str,
    label: &str,
    service_kind: &str,
    sort_order: i64,
    created_by: &str,
    created_at: i64,
) -> Result<RepairFaultPreset, sqlx::Error> {
    sqlx::query(
        "INSERT INTO repair_fault_presets \
            (id, label, service_kind, sort_order, hidden, created_by, created_at) \
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6) \
         ON CONFLICT(label, service_kind) DO UPDATE SET hidden = 0",
    )
    .bind(id)
    .bind(label)
    .bind(service_kind)
    .bind(sort_order)
    .bind(created_by)
    .bind(created_at)
    .execute(&mut *conn)
    .await?;
    let row = sqlx::query(
        "SELECT id, label, service_kind, sort_order, hidden \
           FROM repair_fault_presets \
          WHERE label = ?1 COLLATE NOCASE AND service_kind = ?2",
    )
    .bind(label)
    .bind(service_kind)
    .fetch_one(&mut *conn)
    .await?;
    Ok(RepairFaultPreset {
        id: row.get("id"),
        label: row.get("label"),
        service_kind: row.get("service_kind"),
        sort_order: row.get("sort_order"),
        hidden: row.get::<i64, _>("hidden") != 0,
    })
}

pub async fn hide_fault_preset(
    conn: &mut SqliteConnection,
    preset_id: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE repair_fault_presets SET hidden = 1 WHERE id = ?1 AND hidden = 0",
    )
    .bind(preset_id)
    .execute(&mut *conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn fault_preset_count(conn: &mut SqliteConnection) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM repair_fault_presets")
        .fetch_one(&mut *conn)
        .await
}

/// The merged ticket row the classified edit command writes in one UPDATE.
/// The service computes every value; this only persists them.
pub struct RepairPatchRow<'a> {
    pub id: &'a str,
    pub customer_name: &'a str,
    pub customer_phone: &'a str,
    pub brand_id: Option<&'a str>,
    pub model_name: Option<&'a str>,
    pub device_name: &'a str,
    pub issue: &'a str,
    pub accessories: &'a str,
    pub device_condition: &'a str,
    pub due_label: &'a str,
    pub due_at: Option<i64>,
    pub technician_name: Option<&'a str>,
    pub note: &'a str,
    pub estimated_price_minor: i64,
    pub final_price_minor: i64,
    pub parts_cost_minor: i64,
    pub deposit_minor: i64,
    pub deposit_pay_method: Option<&'a str>,
    pub deposit_wallet_id: Option<&'a str>,
    pub approved_price_minor: Option<i64>,
    pub approved_at: Option<i64>,
    pub approved_by: Option<&'a str>,
    pub approval_method: Option<&'a str>,
    pub waiting_reason: Option<&'a str>,
    pub part_name: &'a str,
    pub part_supplier: &'a str,
    pub imei: Option<&'a str>,
    pub device_lock: &'a str,
    pub warranty_days: i64,
    pub service_kind: &'a str,
}

pub async fn apply_repair_patch(
    conn: &mut SqliteConnection,
    row: RepairPatchRow<'_>,
) -> Result<RawRepairRow, sqlx::Error> {
    sqlx::query(
        "UPDATE repairs SET \
            customer_name = ?2, customer_phone = ?3, brand_id = ?4, \
            model_name = ?5, device_name = ?6, issue = ?7, accessories = ?8, \
            device_condition = ?9, due_label = ?10, due_at = ?11, \
            technician_name = ?12, note = ?13, estimated_price_minor = ?14, \
            final_price_minor = ?15, parts_cost_minor = ?16, \
            deposit_minor = ?17, deposit_pay_method = ?18, \
            deposit_wallet_id = ?19, approved_price_minor = ?20, \
            approved_at = ?21, approved_by = ?22, approval_method = ?23, \
            waiting_reason = CASE WHEN status = 'waiting' THEN ?24 \
                                  ELSE waiting_reason END, \
            part_name = ?25, part_supplier = ?26, \
            imei = ?27, device_lock = ?28, warranty_days = ?29, \
            service_kind = ?30 \
          WHERE id = ?1",
    )
    .bind(row.id)
    .bind(row.customer_name)
    .bind(row.customer_phone)
    .bind(row.brand_id)
    .bind(row.model_name)
    .bind(row.device_name)
    .bind(row.issue)
    .bind(row.accessories)
    .bind(row.device_condition)
    .bind(row.due_label)
    .bind(row.due_at)
    .bind(row.technician_name)
    .bind(row.note)
    .bind(row.estimated_price_minor)
    .bind(row.final_price_minor)
    .bind(row.parts_cost_minor)
    .bind(row.deposit_minor)
    .bind(row.deposit_pay_method)
    .bind(row.deposit_wallet_id)
    .bind(row.approved_price_minor)
    .bind(row.approved_at)
    .bind(row.approved_by)
    .bind(row.approval_method)
    .bind(row.waiting_reason)
    .bind(row.part_name)
    .bind(row.part_supplier)
    .bind(row.imei)
    .bind(row.device_lock)
    .bind(row.warranty_days)
    .bind(row.service_kind)
    .execute(&mut *conn)
    .await?;
    find_raw_by_id(conn, row.id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

/// Record the explicit delivery refund (final below deposit) on the ticket.
#[allow(clippy::too_many_arguments)]
pub async fn record_delivery_refund(
    conn: &mut SqliteConnection,
    id: &str,
    refund_minor: i64,
    refund_pay_method: &str,
    refund_wallet_id: Option<&str>,
    refunded_by: &str,
    refunded_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE repairs SET refund_minor = ?2, refund_pay_method = ?3, \
                refund_wallet_id = ?4, refunded_by = ?5, refunded_at = ?6 \
          WHERE id = ?1 AND refund_minor IS NULL",
    )
    .bind(id)
    .bind(refund_minor)
    .bind(refund_pay_method)
    .bind(refund_wallet_id)
    .bind(refunded_by)
    .bind(refunded_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Record a cancellation refund's actual destination (`0063`) on the
/// ticket, in the same transaction as the cancellation itself.
#[allow(clippy::too_many_arguments)]
pub async fn record_cancellation_refund(
    conn: &mut SqliteConnection,
    id: &str,
    refund_minor: i64,
    refund_pay_method: &str,
    refund_wallet_id: Option<&str>,
    refunded_by: &str,
    refunded_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE repairs SET cancellation_refund_minor = ?2, \
                cancellation_refund_pay_method = ?3, \
                cancellation_refund_wallet_id = ?4, \
                cancellation_refunded_by = ?5, \
                cancellation_refunded_at = ?6 \
          WHERE id = ?1 AND cancellation_refund_minor IS NULL",
    )
    .bind(id)
    .bind(refund_minor)
    .bind(refund_pay_method)
    .bind(refund_wallet_id)
    .bind(refunded_by)
    .bind(refunded_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Cash posting for a cancellation refund the operator stated went out in
/// cash, attributed to the open shift when there is one (shifts stay
/// optional). The posting table holds one `repair_cash_refund` per ticket;
/// when an earlier cash delivery refund already holds it, the columns are
/// the record and shift totals add this outflow from them (see
/// `compute_shift_totals`).
pub async fn capture_cash_cancellation_refund(
    conn: &mut SqliteConnection,
    id: &str,
    refund_minor: i64,
    actor: &str,
    occurred_at: i64,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "INSERT INTO cash_source_postings \
            (source_kind, source_id, shift_id, drawer_id, signed_minor, actor_id, occurred_at) \
         SELECT 'repair_cash_refund', ?1, sh.id, sd.drawer_id, -?2, ?3, ?4 \
           FROM (SELECT 1) x \
           LEFT JOIN shifts sh ON sh.status = 'open' AND ?4 >= sh.opened_at \
           LEFT JOIN shift_drawers sd ON sd.shift_id = sh.id \
          WHERE NOT EXISTS (SELECT 1 FROM cash_source_postings p \
                             WHERE p.source_kind = 'repair_cash_refund' \
                               AND p.source_id = ?1)",
    )
    .bind(id)
    .bind(refund_minor)
    .bind(actor)
    .bind(occurred_at)
    .execute(&mut *conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Cash posting for a cash delivery refund, attributed to the open shift
/// when there is one (shifts stay optional).
pub async fn capture_cash_delivery_refund(
    conn: &mut SqliteConnection,
    id: &str,
    refund_minor: i64,
    actor: &str,
    occurred_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO cash_source_postings \
            (source_kind, source_id, shift_id, drawer_id, signed_minor, actor_id, occurred_at) \
         SELECT 'repair_cash_refund', ?1, sh.id, sd.drawer_id, -?2, ?3, ?4 \
           FROM (SELECT 1) x \
           LEFT JOIN shifts sh ON sh.status = 'open' AND ?4 >= sh.opened_at \
           LEFT JOIN shift_drawers sd ON sd.shift_id = sh.id \
          WHERE NOT EXISTS (SELECT 1 FROM cash_source_postings p \
                             WHERE p.source_kind = 'repair_cash_refund' \
                               AND p.source_id = ?1)",
    )
    .bind(id)
    .bind(refund_minor)
    .bind(actor)
    .bind(occurred_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Append-only deposit-delta record for a classified money edit.
#[allow(clippy::too_many_arguments)]
pub async fn insert_money_adjustment(
    conn: &mut SqliteConnection,
    id: &str,
    repair_id: &str,
    signed_minor: i64,
    pay_method: &str,
    wallet_id: Option<&str>,
    actor: &str,
    occurred_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO repair_money_adjustments \
            (id, repair_id, kind, signed_minor, pay_method, wallet_id, \
             shift_id, drawer_id, actor_id, occurred_at) \
         SELECT ?1, ?2, 'deposit_delta', ?3, ?4, ?5, sh.id, sd.drawer_id, ?6, ?7 \
           FROM (SELECT 1) x \
           LEFT JOIN shifts sh ON sh.status = 'open' AND ?7 >= sh.opened_at \
           LEFT JOIN shift_drawers sd ON sd.shift_id = sh.id",
    )
    .bind(id)
    .bind(repair_id)
    .bind(signed_minor)
    .bind(pay_method)
    .bind(wallet_id)
    .bind(actor)
    .bind(occurred_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The stored lock code, for the audited reveal command only.
pub async fn device_lock_by_id(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT device_lock FROM repairs WHERE id = ?1")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
}

pub async fn first_expected_part_line_id(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM repair_part_lines           WHERE repair_id = ?1 AND state = 'expected'           ORDER BY created_at ASC, id ASC LIMIT 1",
    )
    .bind(repair_id)
    .fetch_optional(&mut *conn)
    .await
}

/// Stock-issued part cost not yet represented by a used line, so delivery
/// can add it exactly once alongside the lines' truth.
pub async fn unlinked_stock_parts_cost(
    conn: &mut SqliteConnection,
    repair_id: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(i.unit_cost_minor), 0) FROM repair_part_issues i           WHERE i.repair_id = ?1 AND NOT EXISTS (               SELECT 1 FROM repair_part_lines l                WHERE l.repair_id = i.repair_id AND l.state = 'used'                  AND l.product_id = i.product_id)",
    )
    .bind(repair_id)
    .fetch_one(&mut *conn)
    .await
}

pub async fn set_parts_cost(
    conn: &mut SqliteConnection,
    id: &str,
    parts_cost_minor: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE repairs SET parts_cost_minor = ?2 WHERE id = ?1")
        .bind(id)
        .bind(parts_cost_minor)
        .execute(&mut *conn)
        .await?;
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
        sqlx::query("CREATE TABLE repairs (id TEXT, refund_minor INTEGER, refund_pay_method TEXT, refunded_at INTEGER, cancellation_refund_minor INTEGER, cancellation_refund_pay_method TEXT, cancellation_refunded_at INTEGER)").execute(&mut conn).await.unwrap();
        sqlx::query("INSERT INTO cash_source_postings VALUES ('repair_cash_refund','r1',-200,2000),('repair_deposit','r1',200,1000)").execute(&mut conn).await.unwrap();
        assert!(period_repair_refunds(&mut conn, Some(1000), Some(1999)).await.unwrap().is_empty());
        let payout = period_repair_refunds(&mut conn, Some(2000), Some(2999)).await.unwrap();
        assert_eq!(payout, vec![("r1".to_string(), 200, "cash".to_string())]);
        let mut bucket = RepairKindFinancialBucket::empty("hardware", true);
        apply_period_refund(&mut bucket, payout[0].1, &payout[0].2);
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
            brand_id: None, model_name: None, device_condition: String::new(),
            due_at: None, ready_at: None, waiting_reason: None,
            approved_price_minor: None, approved_at: None, approved_by: None,
            approval_method: None, original_estimated_price_minor: None,
            deposit_pay_method: None, deposit_wallet_id: None,
            refund_minor: None, refund_pay_method: None, refund_wallet_id: None,
            refunded_at: None,
            cancellation_refund_minor: None, cancellation_refund_pay_method: None,
            cancellation_refund_wallet_id: None, cancellation_refunded_at: None,
            cancellation_refunded_by: None,
        }
    }

    #[test]
    fn open_estimate_does_not_enter_actual_cost_or_profit() {
        let mut bucket = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut bucket, &row("received", None, None), true, false, false, true, &original_deposit_allocations(&row("received", None, None), &[]));
        assert_eq!(bucket.parts_cost_minor, Some(0));
        assert_eq!(bucket.net_profit_minor, Some(100));
    }

    #[test]
    fn delivery_recognizes_final_cost_in_delivery_period() {
        let mut bucket = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut bucket, &row("delivered", None, None), true, true, false, false, &original_deposit_allocations(&row("delivered", None, None), &[]));
        assert_eq!(bucket.parts_cost_minor, Some(500));
        assert_eq!(bucket.net_profit_minor, Some(500));
    }

    #[test]
    fn cancellation_cost_requires_explicit_disposition() {
        let mut no_parts = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut no_parts, &row("cancelled", Some("no_parts"), None), false, false, true, false, &original_deposit_allocations(&row("cancelled", Some("no_parts"), None), &[]));
        assert_eq!(no_parts.parts_cost_minor, Some(0));
        assert_eq!(no_parts.net_profit_minor, Some(0));

        let mut used = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut used, &row("cancelled", Some("used"), Some(250)), false, false, true, false, &original_deposit_allocations(&row("cancelled", Some("used"), Some(250)), &[]));
        assert_eq!(used.parts_cost_minor, Some(250));
        assert_eq!(used.net_profit_minor, Some(-250));

        let mut pending = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut pending, &row("cancelled", None, None), false, false, true, false, &original_deposit_allocations(&row("cancelled", None, None), &[]));
        assert_eq!(pending.parts_cost_minor, None);
        assert_eq!(pending.net_profit_minor, None);

        let mut missing_used_cost = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut missing_used_cost, &row("cancelled", Some("used"), None), false, false, true, false, &original_deposit_allocations(&row("cancelled", Some("used"), None), &[]));
        assert_eq!(missing_used_cost.parts_cost_minor, None);
        assert_eq!(missing_used_cost.net_profit_minor, None);
        assert_eq!(missing_used_cost.pending_parts_count, 1);
        assert_eq!(missing_used_cost.recorded_parts_cost_minor, Some(0));
    }

    #[test]
    fn pending_cancellation_preserves_recorded_totals() {
        let mut bucket = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut bucket, &row("delivered", None, None), true, true, false, false, &original_deposit_allocations(&row("delivered", None, None), &[]));
        add_to_bucket(&mut bucket, &row("cancelled", None, None), false, false, true, false, &original_deposit_allocations(&row("cancelled", None, None), &[]));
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
        add_to_bucket(&mut original, &cancelled, true, true, false, false, &original_deposit_allocations(&cancelled, &[]));
        assert_eq!(original.tickets_count, 1);
        assert_eq!(original.delivered_count, 1);
        assert_eq!(original.cancelled_count, 0);
        assert_eq!(original.total_revenue_minor, 200);
        assert_eq!(original.parts_cost_minor, Some(80));

        let mut correction = RepairKindFinancialBucket::empty("hardware", true);
        add_to_bucket(&mut correction, &cancelled, false, false, true, false, &original_deposit_allocations(&cancelled, &[]));
        apply_period_refund(&mut correction, 200, "cash");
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
        add_to_bucket(&mut pending_refund, &unresolved, false, false, true, false, &original_deposit_allocations(&unresolved, &[]));
        assert_eq!(pending_refund.unresolved_refund_count, 1);
        assert_eq!(pending_refund.net_profit_minor, None, "an unverified payout cannot be shown as a confirmed net");
    }
}
