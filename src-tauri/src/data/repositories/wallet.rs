//! SQLite persistence for shop wallets (`wallets`) and the wallet/services
//! ledger (`wallet_ops`) — Plan item 1.10 (`ADR-025`).

use sqlx::{Row, SqliteConnection};

use crate::domain::identity::{Timestamp, UserId};
use crate::domain::wallet::{
    ServicesWindowTotals, WalletAlertState, WalletId, WalletName, WalletOpId, WalletOpKind,
    WalletOpRecord, WalletPayMethod, WalletPeriodStats, WalletRecord, WalletSummary, WalletVia,
    OPENING_ADJUST_NOTE_PREFIX,
};

/// List all wallets ordered by `sort ASC, id ASC`.
pub async fn list_wallets(conn: &mut SqliteConnection) -> Result<Vec<WalletRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, name, company, number, color, opening_balance_minor, min_alert_minor,
                max_limit_minor, daily_limit_minor, monthly_limit_minor, pay_method, sort, hidden,
                is_custom, created_at, fee_mode, fee_fixed_minor, fee_percent_bp, fee_min_minor, fee_tiers
         FROM wallets
         ORDER BY sort ASC, id ASC",
    )
    .fetch_all(&mut *conn)
    .await?;

    rows.into_iter().map(row_to_wallet).collect()
}

/// Find a wallet by id.
pub async fn find_wallet_by_id(
    conn: &mut SqliteConnection,
    wallet_id: &str,
) -> Result<Option<WalletRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, name, company, number, color, opening_balance_minor, min_alert_minor,
                max_limit_minor, daily_limit_minor, monthly_limit_minor, pay_method, sort, hidden,
                is_custom, created_at, fee_mode, fee_fixed_minor, fee_percent_bp, fee_min_minor, fee_tiers
         FROM wallets
         WHERE id = ?1",
    )
    .bind(wallet_id)
    .fetch_optional(&mut *conn)
    .await?;

    match row {
        Some(r) => row_to_wallet(r).map(Some),
        None => Ok(None),
    }
}

/// Find a wallet by case-insensitive trimmed name.
pub async fn find_wallet_by_name(
    conn: &mut SqliteConnection,
    name: &str,
) -> Result<Option<WalletRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, name, company, number, color, opening_balance_minor, min_alert_minor,
                max_limit_minor, daily_limit_minor, monthly_limit_minor, pay_method, sort, hidden,
                is_custom, created_at, fee_mode, fee_fixed_minor, fee_percent_bp, fee_min_minor, fee_tiers
         FROM wallets
         WHERE lower(trim(name)) = lower(trim(?1))
         LIMIT 1",
    )
    .bind(name)
    .fetch_optional(&mut *conn)
    .await?;

    match row {
        Some(r) => row_to_wallet(r).map(Some),
        None => Ok(None),
    }
}

/// Return the next `sort` position for a newly created wallet.
pub async fn next_wallet_sort(conn: &mut SqliteConnection) -> Result<i64, sqlx::Error> {
    let max_sort: Option<i64> = sqlx::query_scalar("SELECT MAX(sort) FROM wallets")
        .fetch_one(&mut *conn)
        .await?;
    Ok(max_sort.unwrap_or(0).saturating_add(1))
}

/// Insert a new wallet row.
pub async fn insert_wallet(
    conn: &mut SqliteConnection,
    wallet: &WalletRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO wallets (
            id, name, company, number, color,
            opening_balance_minor, min_alert_minor, max_limit_minor, daily_limit_minor,
            monthly_limit_minor, pay_method, sort, hidden, is_custom, created_at,
            fee_mode, fee_fixed_minor, fee_percent_bp, fee_min_minor, fee_tiers
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
    )
    .bind(wallet.id.as_str())
    .bind(wallet.name.as_str())
    .bind(wallet.company.as_deref())
    .bind(&wallet.number)
    .bind(&wallet.color)
    .bind(wallet.opening_balance_minor)
    .bind(wallet.min_alert_minor)
    .bind(wallet.max_limit_minor)
    .bind(wallet.daily_limit_minor)
    .bind(wallet.monthly_limit_minor)
    .bind(wallet.pay_method.map(|m| m.as_str()))
    .bind(wallet.sort)
    .bind(i64::from(wallet.hidden))
    .bind(i64::from(wallet.is_custom))
    .bind(wallet.created_at.as_millis())
    .bind(&wallet.fee_mode).bind(wallet.fee_fixed_minor).bind(wallet.fee_percent_bp)
    .bind(wallet.fee_min_minor).bind(&wallet.fee_tiers)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The visible wallets that receive sales paid with `pay_method`, in listing order.
///
/// Several may answer. `ADR-040` retired the one-wallet-per-method rule (`0024`'s unique
/// index) so that one company can hold more than one number; the first row is where the money
/// of a sale lands when the operator does not name a wallet.
pub async fn list_payment_wallets(
    conn: &mut SqliteConnection,
    pay_method: WalletPayMethod,
) -> Result<Vec<WalletRecord>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, name, company, number, color, opening_balance_minor, min_alert_minor,
                max_limit_minor, daily_limit_minor, monthly_limit_minor, pay_method, sort, hidden,
                is_custom, created_at, fee_mode, fee_fixed_minor, fee_percent_bp, fee_min_minor, fee_tiers
         FROM wallets
         WHERE pay_method = ?1 AND hidden = 0
         ORDER BY sort ASC, id ASC",
    )
    .bind(pay_method.as_str())
    .fetch_all(&mut *conn)
    .await?;

    rows.into_iter().map(row_to_wallet).collect()
}

/// The wallet the sales of this method default to: the first visible one, falling back to a
/// hidden one so that money always has a home.
pub async fn primary_payment_wallet(
    conn: &mut SqliteConnection,
    pay_method: WalletPayMethod,
) -> Result<Option<WalletRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, name, company, number, color, opening_balance_minor, min_alert_minor,
                max_limit_minor, daily_limit_minor, monthly_limit_minor, pay_method, sort, hidden,
                is_custom, created_at, fee_mode, fee_fixed_minor, fee_percent_bp, fee_min_minor, fee_tiers
         FROM wallets
         WHERE pay_method = ?1
         ORDER BY hidden ASC, sort ASC, id ASC
         LIMIT 1",
    )
    .bind(pay_method.as_str())
    .fetch_optional(&mut *conn)
    .await?;

    match row {
        Some(r) => row_to_wallet(r).map(Some),
        None => Ok(None),
    }
}

/// Update an existing wallet row.
pub async fn update_wallet(
    conn: &mut SqliteConnection,
    wallet: &WalletRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE wallets
         SET name = ?2,
             number = ?3,
             color = ?4,
             opening_balance_minor = ?5,
             min_alert_minor = ?6,
             max_limit_minor = ?7,
             daily_limit_minor = ?8,
             monthly_limit_minor = ?9,
             pay_method = ?10,
             sort = ?11,
             hidden = ?12,
             company = ?13, fee_mode = ?14, fee_fixed_minor = ?15, fee_percent_bp = ?16, fee_min_minor = ?17, fee_tiers = ?18
         WHERE id = ?1",
    )
    .bind(wallet.id.as_str())
    .bind(wallet.name.as_str())
    .bind(&wallet.number)
    .bind(&wallet.color)
    .bind(wallet.opening_balance_minor)
    .bind(wallet.min_alert_minor)
    .bind(wallet.max_limit_minor)
    .bind(wallet.daily_limit_minor)
    .bind(wallet.monthly_limit_minor)
    .bind(wallet.pay_method.map(|m| m.as_str()))
    .bind(wallet.sort)
    .bind(i64::from(wallet.hidden))
    .bind(wallet.company.as_deref())
    .bind(&wallet.fee_mode).bind(wallet.fee_fixed_minor).bind(wallet.fee_percent_bp)
    .bind(wallet.fee_min_minor).bind(&wallet.fee_tiers)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Whether a wallet is referenced by any row in `wallet_ops`.
pub async fn wallet_has_ops(
    conn: &mut SqliteConnection,
    wallet_id: &str,
) -> Result<bool, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM wallet_ops WHERE wallet_id = ?1 OR to_wallet_id = ?1",
    )
    .bind(wallet_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(count > 0)
}

/// Delete a custom wallet that has no operations.
pub async fn delete_wallet(
    conn: &mut SqliteConnection,
    wallet_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM wallets WHERE id = ?1 AND is_custom = 1")
        .bind(wallet_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Compute the live balance in piastres for a wallet (`walletBalance` in `analytics.js`).
pub async fn compute_wallet_balance_minor(
    conn: &mut SqliteConnection,
    wallet: &WalletRecord,
) -> Result<i64, sqlx::Error> {
    let wid = wallet.id.as_str();
    let ops_delta: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(
            CASE
                WHEN kind = 'move' AND wallet_id = ?1 THEN -amount_minor
                WHEN kind = 'move' AND to_wallet_id = ?1 THEN amount_minor
                WHEN wallet_id = ?1 AND kind IN ('deposit', 'unload') THEN -amount_minor
                WHEN wallet_id = ?1 AND kind IN ('withdraw', 'topup', 'adjust') THEN amount_minor
                ELSE 0
            END
        ), 0)
        FROM wallet_ops
        WHERE voided_at IS NULL
          AND (wallet_id = ?1 OR to_wallet_id = ?1)",
    )
    .bind(wid)
    .fetch_one(&mut *conn)
    .await?;

    // Every money stream that can name a wallet does so now: a sale payment (`0030`), a
    // customer settling a debt and a settled repair (`0031`). One predicate for all three and
    // nothing to fall back to — money a row does not name belongs to no wallet. That is why the
    // migrations named the history instead of this read re-deriving it from whoever happens to be
    // first in the listing order today (`ADR-041`). It is also why a wallet that stopped
    // receiving a method keeps the money it took while it did.
    let payments_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(
            CASE WHEN s.kind = 'sale' THEN sp.amount_minor ELSE -sp.amount_minor END
        ), 0)
        FROM sale_payments sp
        INNER JOIN sales s ON s.id = sp.sale_id
        WHERE sp.effective_wallet_id = ?1",
    )
    .bind(wid)
    .fetch_one(&mut *conn)
    .await?;

    let credit_payments_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(-amount_minor), 0)
         FROM customer_ledger
         WHERE kind = 'payment' AND wallet_id = ?1",
    )
    .bind(wid)
    .fetch_one(&mut *conn)
    .await?;

    // A delivered remainder that landed in this wallet stays in the
    // wallet's history when the ticket is later cancelled with a recorded
    // refund destination (`0063`): the cancellation outflow is subtracted
    // below only when it actually left this wallet. A legacy cancellation
    // (no recorded destination) keeps the old same-source reading and the
    // remainder drops out, exactly as before.
    let repairs_in_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(MAX(0, final_price_minor - deposit_minor)), 0)
         FROM repairs
         WHERE pay_wallet_id = ?1
           AND (status = 'delivered'
                OR (status = 'cancelled'
                    AND cancellation_refund_minor IS NOT NULL))",
    )
    .bind(wid)
    .fetch_one(&mut *conn)
    .await?;

    // Repairs redesign (`0062`): a deposit that landed in this wallet is in
    // the wallet from intake, not only the delivery remainder. Historical
    // rows have no `deposit_wallet_id`, so their balance reads as before.
    // A cancelled ticket's deposit went back, so it no longer counts —
    // unless the refund's destination is recorded (`0063`) or an explicit
    // delivery refund already returned part of it, in which case the
    // deposit stays in the history and each recorded outflow subtracts
    // exactly once: a Vodafone deposit refunded in cash stays in the
    // wallet, a refund back to this wallet leaves it.
    let repair_deposits_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(deposit_minor), 0)
         FROM repairs
         WHERE deposit_wallet_id = ?1
           AND (status <> 'cancelled'
                OR cancellation_refund_minor IS NOT NULL
                OR refund_minor IS NOT NULL)",
    )
    .bind(wid)
    .fetch_one(&mut *conn)
    .await?;
    let repair_refunds_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(refund_minor), 0)
         FROM repairs
         WHERE refund_wallet_id = ?1 AND refund_minor IS NOT NULL",
    )
    .bind(wid)
    .fetch_one(&mut *conn)
    .await?;
    let cancellation_refunds_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(cancellation_refund_minor), 0)
         FROM repairs
         WHERE cancellation_refund_wallet_id = ?1
           AND cancellation_refund_minor IS NOT NULL",
    )
    .bind(wid)
    .fetch_one(&mut *conn)
    .await?;

    Ok(
        wallet.opening_balance_minor + ops_delta + payments_minor + credit_payments_minor
            + repairs_in_minor + repair_deposits_minor - repair_refunds_minor
            - cancellation_refunds_minor,
    )
}
/// Compute statistics for one wallet in a `[from_ms, to_ms]` time window (`walletStats` in `analytics.js`).
pub async fn compute_wallet_period_stats(
    conn: &mut SqliteConnection,
    wallet: &WalletRecord,
    from_ms: i64,
    to_ms: i64,
) -> Result<WalletPeriodStats, sqlx::Error> {
    let wid = wallet.id.as_str();
    let row = sqlx::query(
        "SELECT
            COALESCE(SUM(CASE WHEN kind IN ('deposit', 'withdraw') THEN 1 ELSE 0 END), 0) AS ops_count,
            COALESCE(SUM(CASE WHEN kind = 'deposit' THEN 1 ELSE 0 END), 0) AS dep_count,
            COALESCE(SUM(CASE WHEN kind = 'deposit' THEN amount_minor ELSE 0 END), 0) AS dep_minor,
            COALESCE(SUM(CASE WHEN kind = 'withdraw' THEN 1 ELSE 0 END), 0) AS wit_count,
            COALESCE(SUM(CASE WHEN kind = 'withdraw' THEN amount_minor ELSE 0 END), 0) AS wit_minor,
            COALESCE(SUM(CASE WHEN kind IN ('deposit', 'withdraw') THEN fee_minor ELSE 0 END), 0) AS fees_minor
         FROM wallet_ops
         WHERE voided_at IS NULL
           AND wallet_id = ?1
           AND created_at >= ?2
           AND created_at <= ?3",
    )
    .bind(wid)
    .bind(from_ms)
    .bind(to_ms)
    .fetch_one(&mut *conn)
    .await?;

    let ops_count_raw: i64 = row.try_get("ops_count")?;
    let dep_count_raw: i64 = row.try_get("dep_count")?;
    let dep_minor: i64 = row.try_get("dep_minor")?;
    let wit_count_raw: i64 = row.try_get("wit_count")?;
    let wit_minor: i64 = row.try_get("wit_minor")?;
    let fees_minor: i64 = row.try_get("fees_minor")?;

    // The same three streams as `compute_wallet_balance`, inside the window and named by wallet
    // alone (`ADR-041`).
    let pos_sales_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(
            CASE WHEN s.kind = 'sale' THEN sp.amount_minor ELSE -sp.amount_minor END
        ), 0)
        FROM sale_payments sp
        INNER JOIN sales s ON s.id = sp.sale_id
        WHERE sp.effective_wallet_id = ?1
          AND s.occurred_at >= ?2
          AND s.occurred_at <= ?3",
    )
    .bind(wid)
    .bind(from_ms)
    .bind(to_ms)
    .fetch_one(&mut *conn)
    .await?;

    let credit_payments_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(-amount_minor), 0)
         FROM customer_ledger
         WHERE kind = 'payment'
           AND wallet_id = ?1
           AND occurred_at >= ?2
           AND occurred_at <= ?3",
    )
    .bind(wid)
    .bind(from_ms)
    .bind(to_ms)
    .fetch_one(&mut *conn)
    .await?;

    // Dated exactly like the balance: the delivery remainder in its
    // delivery period (kept after a recorded-destination cancellation),
    // the deposit at its original intake allocation for this wallet
    // (current allocation minus later corrections) in the creation
    // period, each deposit correction signed in its own period, and each
    // recorded refund outflow in the period it left this wallet. A legacy
    // cancellation keeps the old reading: its deposit and remainder do
    // not appear at all.
    let repairs_in_minor: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM (
            SELECT MAX(0, final_price_minor - deposit_minor) AS amount
              FROM repairs
             WHERE pay_wallet_id = ?1
               AND (status = 'delivered'
                    OR (status = 'cancelled'
                        AND cancellation_refund_minor IS NOT NULL))
               AND delivered_at IS NOT NULL
               AND delivered_at >= ?2
               AND delivered_at <= ?3
            UNION ALL
            SELECT (CASE WHEN deposit_wallet_id = ?1 THEN deposit_minor ELSE 0 END)
                   - COALESCE((SELECT SUM(a.signed_minor)
                                 FROM repair_money_adjustments a
                                WHERE a.repair_id = repairs.id
                                  AND a.wallet_id = ?1), 0)
              FROM repairs
             WHERE (status <> 'cancelled'
                    OR cancellation_refund_minor IS NOT NULL
                    OR refund_minor IS NOT NULL)
               AND (deposit_wallet_id = ?1
                    OR EXISTS (SELECT 1 FROM repair_money_adjustments a
                                WHERE a.repair_id = repairs.id
                                  AND a.wallet_id = ?1))
               AND created_at >= ?2 AND created_at <= ?3
            UNION ALL
            SELECT a.signed_minor
              FROM repair_money_adjustments a
              JOIN repairs r ON r.id = a.repair_id
             WHERE a.wallet_id = ?1
               AND (r.status <> 'cancelled'
                    OR r.cancellation_refund_minor IS NOT NULL
                    OR r.refund_minor IS NOT NULL)
               AND a.occurred_at >= ?2 AND a.occurred_at <= ?3
            UNION ALL
            SELECT -refund_minor FROM repairs
             WHERE refund_wallet_id = ?1 AND refund_minor IS NOT NULL
               AND refunded_at IS NOT NULL
               AND refunded_at >= ?2 AND refunded_at <= ?3
            UNION ALL
            SELECT -cancellation_refund_minor FROM repairs
             WHERE cancellation_refund_wallet_id = ?1
               AND cancellation_refund_minor IS NOT NULL
               AND cancellation_refunded_at IS NOT NULL
               AND cancellation_refunded_at >= ?2
               AND cancellation_refunded_at <= ?3
         )",
    )
    .bind(wid)
    .bind(from_ms)
    .bind(to_ms)
    .fetch_one(&mut *conn)
    .await?;

    let sales_in_minor = pos_sales_minor + credit_payments_minor + repairs_in_minor;

    Ok(WalletPeriodStats {
        wallet_id: wallet.id.clone(),
        ops_count: ops_count_raw.max(0) as u64,
        dep_count: dep_count_raw.max(0) as u64,
        dep_minor,
        wit_count: wit_count_raw.max(0) as u64,
        wit_minor,
        fees_minor,
        used_minor: dep_minor + wit_minor,
        sales_in_minor,
    })
}

/// Compute `WalletSummary` for each wallet in `wallets`.
pub async fn compute_wallet_summaries(
    conn: &mut SqliteConnection,
    today_from_ms: i64,
    period_from_ms: i64,
    period_to_ms: i64,
) -> Result<Vec<WalletSummary>, sqlx::Error> {
    let wallets = list_wallets(&mut *conn).await?;
    let mut out = Vec::with_capacity(wallets.len());
    for wallet in wallets {
        let balance_minor = compute_wallet_balance_minor(&mut *conn, &wallet).await?;
        let state = WalletAlertState::compute(
            balance_minor,
            wallet.min_alert_minor,
            wallet.max_limit_minor,
        );
        let today =
            compute_wallet_period_stats(&mut *conn, &wallet, today_from_ms, i64::MAX).await?;
        let period =
            compute_wallet_period_stats(&mut *conn, &wallet, period_from_ms, period_to_ms).await?;
        out.push(WalletSummary {
            wallet,
            balance_minor,
            state,
            today,
            period,
        });
    }
    Ok(out)
}

/// Insert a row into `wallet_ops`.
pub async fn insert_wallet_op(
    conn: &mut SqliteConnection,
    op: &WalletOpRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO wallet_ops (
            id, wallet_id, to_wallet_id, kind, via, service_type, reference,
            customer_number, request_id,
            amount_minor, fee_minor, note, created_by, created_at,
            voided_by, voided_at, void_reason
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, NULL, NULL)",
    )
    .bind(op.id.as_str())
    .bind(op.wallet_id.as_ref().map(|w| w.as_str()))
    .bind(op.to_wallet_id.as_ref().map(|w| w.as_str()))
    .bind(op.kind.as_str())
    .bind(op.via.map(|v| v.as_str()))
    .bind(op.service_type.as_deref())
    .bind(op.reference.as_deref())
    .bind(op.customer_number.as_deref())
    .bind(op.request_id.as_deref())
    .bind(op.amount_minor)
    .bind(op.fee_minor)
    .bind(op.note.as_deref())
    .bind(op.created_by.as_str())
    .bind(op.created_at.as_millis())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Find a `wallet_ops` row by id.
pub async fn find_wallet_op_by_id(
    conn: &mut SqliteConnection,
    op_id: &str,
) -> Result<Option<WalletOpRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, wallet_id, to_wallet_id, kind, via, service_type, reference,
                customer_number, request_id,
                amount_minor, fee_minor, note, created_by, created_at,
                voided_by, voided_at, void_reason
         FROM wallet_ops
         WHERE id = ?1",
    )
    .bind(op_id)
    .fetch_optional(&mut *conn)
    .await?;

    match row {
        Some(r) => row_to_wallet_op(r).map(Some),
        None => Ok(None),
    }
}

/// Find the operation a client request already recorded (`0065`), if any.
/// The caller holds `BEGIN IMMEDIATE`, so this read and the insert that may
/// follow it cannot race another save of the same request.
pub async fn find_wallet_op_by_request_id(
    conn: &mut SqliteConnection,
    request_id: &str,
) -> Result<Option<WalletOpRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, wallet_id, to_wallet_id, kind, via, service_type, reference,
                customer_number, request_id,
                amount_minor, fee_minor, note, created_by, created_at,
                voided_by, voided_at, void_reason
         FROM wallet_ops
         WHERE request_id = ?1",
    )
    .bind(request_id)
    .fetch_optional(&mut *conn)
    .await?;

    match row {
        Some(r) => row_to_wallet_op(r).map(Some),
        None => Ok(None),
    }
}

/// The signed sum of a wallet's documented opening-balance adjustments: the
/// unvoided `adjust` rows `update_wallet` posted with
/// [`OPENING_ADJUST_NOTE_PREFIX`]. Added to the stored opening figure it is
/// the effective opening balance the screens read.
pub async fn opening_adjustments_sum_minor(
    conn: &mut SqliteConnection,
    wallet_id: &str,
) -> Result<i64, sqlx::Error> {
    let pattern = format!("{OPENING_ADJUST_NOTE_PREFIX}%");
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_minor), 0)
         FROM wallet_ops
         WHERE wallet_id = ?1 AND kind = 'adjust' AND voided_at IS NULL
           AND note LIKE ?2",
    )
    .bind(wallet_id)
    .bind(pattern)
    .fetch_one(&mut *conn)
    .await
}

/// Mark an unvoided `wallet_ops` row as voided with a reason.
pub async fn void_wallet_op(
    conn: &mut SqliteConnection,
    op_id: &str,
    voided_by: &UserId,
    voided_at: Timestamp,
    void_reason: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE wallet_ops
         SET voided_by = ?2,
             voided_at = ?3,
             void_reason = ?4
         WHERE id = ?1 AND voided_at IS NULL",
    )
    .bind(op_id)
    .bind(voided_by.as_str())
    .bind(voided_at.as_millis())
    .bind(void_reason)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// List operations in `wallet_ops` filtered by optional wallet id and time window, newest first.
pub async fn list_wallet_ops(
    conn: &mut SqliteConnection,
    wallet_id: Option<&str>,
    from_ms: i64,
    to_ms: i64,
    limit: u32,
) -> Result<Vec<WalletOpRecord>, sqlx::Error> {
    let rows = match wallet_id {
        Some(wid) => {
            sqlx::query(
                "SELECT id, wallet_id, to_wallet_id, kind, via, service_type, reference,
                        customer_number, request_id,
                        amount_minor, fee_minor, note, created_by, created_at,
                        voided_by, voided_at, void_reason
                 FROM wallet_ops
                 WHERE (wallet_id = ?1 OR to_wallet_id = ?1)
                   AND created_at >= ?2
                   AND created_at <= ?3
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?4",
            )
            .bind(wid)
            .bind(from_ms)
            .bind(to_ms)
            .bind(i64::from(limit))
            .fetch_all(&mut *conn)
            .await?
        }
        None => {
            sqlx::query(
                "SELECT id, wallet_id, to_wallet_id, kind, via, service_type, reference,
                        customer_number, request_id,
                        amount_minor, fee_minor, note, created_by, created_at,
                        voided_by, voided_at, void_reason
                 FROM wallet_ops
                 WHERE created_at >= ?1
                   AND created_at <= ?2
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?3",
            )
            .bind(from_ms)
            .bind(to_ms)
            .bind(i64::from(limit))
            .fetch_all(&mut *conn)
            .await?
        }
    };

    rows.into_iter().map(row_to_wallet_op).collect()
}

/// Compute aggregated service and wallet-drawer numbers for a time range (`servicesOf` in `analytics.js`).
pub async fn compute_services_window_totals(
    conn: &mut SqliteConnection,
    from_ms: i64,
    to_ms: i64,
) -> Result<ServicesWindowTotals, sqlx::Error> {
    let row = sqlx::query(
        "SELECT
            COALESCE(SUM(CASE WHEN kind IN ('deposit', 'withdraw', 'bill', 'card', 'software') THEN 1 ELSE 0 END), 0) AS services_count,
            COALESCE(SUM(CASE WHEN kind IN ('deposit', 'withdraw', 'bill', 'card', 'software') THEN fee_minor ELSE 0 END), 0) AS services_fee_minor,
            COALESCE(SUM(
                CASE
                    WHEN kind IN ('deposit', 'bill', 'card') THEN amount_minor + fee_minor
                    WHEN kind = 'software' THEN fee_minor
                    ELSE 0
                END
            ), 0) AS services_cash_in_minor,
            COALESCE(SUM(
                CASE
                    WHEN kind = 'withdraw' THEN amount_minor - fee_minor
                    ELSE 0
                END
            ), 0) AS services_cash_out_minor,
            COALESCE(SUM(
                CASE
                    WHEN kind = 'topup' AND via = 'drawer' THEN -amount_minor
                    WHEN kind = 'unload' AND via = 'drawer' THEN amount_minor
                    ELSE 0
                END
            ), 0) AS wallet_drawer_net_minor
         FROM wallet_ops
         WHERE voided_at IS NULL
           AND created_at >= ?1
           AND created_at <= ?2",
    )
    .bind(from_ms)
    .bind(to_ms)
    .fetch_one(&mut *conn)
    .await?;

    let services_count_raw: i64 = row.try_get("services_count")?;
    Ok(ServicesWindowTotals {
        services_count: services_count_raw.max(0) as u64,
        services_fee_minor: row.try_get("services_fee_minor")?,
        services_cash_in_minor: row.try_get("services_cash_in_minor")?,
        services_cash_out_minor: row.try_get("services_cash_out_minor")?,
        wallet_drawer_net_minor: row.try_get("wallet_drawer_net_minor")?,
    })
}

/// Return commission inputs whose creation or void event falls within [from, to).
/// The caller assigns each signed event to the shop-local reporting window.
pub async fn report_fee_events(
    conn: &mut SqliteConnection,
    from_ms: i64,
    to_ms_exclusive: i64,
) -> Result<Vec<ReportWalletFeeEvent>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT fee_minor, created_at, voided_at FROM wallet_ops
         WHERE kind IN ('deposit','withdraw','bill','card','software')
           AND ( (created_at >= ?1 AND created_at < ?2)
              OR (voided_at >= ?1 AND voided_at < ?2) )
         ORDER BY created_at, id",
    )
    .bind(from_ms)
    .bind(to_ms_exclusive)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(ReportWalletFeeEvent {
                fee_minor: row.try_get("fee_minor")?,
                created_at: row.try_get("created_at")?,
                voided_at: row.try_get("voided_at")?,
            })
        })
        .collect()
}

/// One commission value's aggregate over a period, before the service layer
/// derives its effective percentage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletFeeAggregate {
    pub fee_minor: i64,
    pub count: u64,
    pub total_fee_minor: i64,
    pub total_amount_minor: i64,
}

/// The most-used commission values in `[from_ms, to_ms]` — the same inclusive
/// period the overview reads (`list_wallet_ops`, period stats, services
/// window), so the screen's bounds mean one thing everywhere. Non-voided
/// operations that actually charged a fee, grouped by that fee, most-used
/// first (ties: larger total fee, then smaller fee, so the order is stable).
/// `wallet_id` narrows to one wallet's operations; without it the services
/// ledger (bill/card/software, no wallet) counts too.
pub async fn wallet_fee_aggregates(
    conn: &mut SqliteConnection,
    from_ms: i64,
    to_ms: i64,
    wallet_id: Option<&str>,
    limit: u32,
) -> Result<Vec<WalletFeeAggregate>, sqlx::Error> {
    let rows = match wallet_id {
        Some(wid) => {
            sqlx::query(
                "SELECT fee_minor,
                        COUNT(*) AS op_count,
                        COALESCE(SUM(fee_minor), 0) AS total_fee_minor,
                        COALESCE(SUM(amount_minor), 0) AS total_amount_minor
                 FROM wallet_ops
                 WHERE voided_at IS NULL
                   AND fee_minor > 0
                   AND wallet_id = ?1
                   AND created_at >= ?2
                   AND created_at <= ?3
                 GROUP BY fee_minor
                 ORDER BY op_count DESC, total_fee_minor DESC, fee_minor ASC
                 LIMIT ?4",
            )
            .bind(wid)
            .bind(from_ms)
            .bind(to_ms)
            .bind(i64::from(limit))
            .fetch_all(&mut *conn)
            .await?
        }
        None => {
            sqlx::query(
                "SELECT fee_minor,
                        COUNT(*) AS op_count,
                        COALESCE(SUM(fee_minor), 0) AS total_fee_minor,
                        COALESCE(SUM(amount_minor), 0) AS total_amount_minor
                 FROM wallet_ops
                 WHERE voided_at IS NULL
                   AND fee_minor > 0
                   AND created_at >= ?1
                   AND created_at <= ?2
                 GROUP BY fee_minor
                 ORDER BY op_count DESC, total_fee_minor DESC, fee_minor ASC
                 LIMIT ?3",
            )
            .bind(from_ms)
            .bind(to_ms)
            .bind(i64::from(limit))
            .fetch_all(&mut *conn)
            .await?
        }
    };

    rows.into_iter()
        .map(|row| {
            let count_raw: i64 = row.try_get("op_count")?;
            Ok(WalletFeeAggregate {
                fee_minor: row.try_get("fee_minor")?,
                count: count_raw.max(0) as u64,
                total_fee_minor: row.try_get("total_fee_minor")?,
                total_amount_minor: row.try_get("total_amount_minor")?,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportWalletFeeEvent {
    pub fee_minor: i64,
    pub created_at: i64,
    pub voided_at: Option<i64>,
}

fn parse_user_id(raw: &str) -> Result<UserId, sqlx::Error> {
    raw.parse()
        .map(UserId::from_uuid)
        .map_err(|_| sqlx::Error::RowNotFound)
}

fn row_to_wallet(row: sqlx::sqlite::SqliteRow) -> Result<WalletRecord, sqlx::Error> {
    let id_raw: String = row.try_get("id")?;
    let name_raw: String = row.try_get("name")?;
    let company: Option<String> = row.try_get("company")?;
    let number: String = row.try_get("number")?;
    let color: String = row.try_get("color")?;
    let opening_balance_minor: i64 = row.try_get("opening_balance_minor")?;
    let min_alert_minor: i64 = row.try_get("min_alert_minor")?;
    let max_limit_minor: i64 = row.try_get("max_limit_minor")?;
    let daily_limit_minor: i64 = row.try_get("daily_limit_minor")?;
    let monthly_limit_minor: i64 = row.try_get("monthly_limit_minor")?;
    let pay_method_raw: Option<String> = row.try_get("pay_method")?;
    let sort: i64 = row.try_get("sort")?;
    let hidden_raw: i64 = row.try_get("hidden")?;
    let is_custom_raw: i64 = row.try_get("is_custom")?;
    let created_at_raw: i64 = row.try_get("created_at")?;

    Ok(WalletRecord {
        id: WalletId::new(id_raw).ok_or(sqlx::Error::RowNotFound)?,
        name: WalletName::new(name_raw).map_err(|_| sqlx::Error::RowNotFound)?,
        company,
        number,
        color,
        opening_balance_minor,
        min_alert_minor,
        max_limit_minor,
        daily_limit_minor,
        monthly_limit_minor,
        pay_method: WalletPayMethod::parse_optional(pay_method_raw.as_deref())
            .map_err(|_| sqlx::Error::RowNotFound)?,
        sort,
        hidden: hidden_raw != 0,
        is_custom: is_custom_raw != 0,
        created_at: Timestamp::from_millis(created_at_raw),
        fee_mode: row.try_get("fee_mode")?,
        fee_fixed_minor: row.try_get("fee_fixed_minor")?,
        fee_percent_bp: row.try_get("fee_percent_bp")?,
        fee_min_minor: row.try_get("fee_min_minor")?,
        fee_tiers: row.try_get("fee_tiers")?,
    })
}

fn row_to_wallet_op(row: sqlx::sqlite::SqliteRow) -> Result<WalletOpRecord, sqlx::Error> {
    let id_raw: String = row.try_get("id")?;
    let wallet_id_raw: Option<String> = row.try_get("wallet_id")?;
    let to_wallet_id_raw: Option<String> = row.try_get("to_wallet_id")?;
    let kind_raw: String = row.try_get("kind")?;
    let via_raw: Option<String> = row.try_get("via")?;
    let service_type: Option<String> = row.try_get("service_type")?;
    let reference: Option<String> = row.try_get("reference")?;
    let customer_number: Option<String> = row.try_get("customer_number")?;
    let request_id: Option<String> = row.try_get("request_id")?;
    let amount_minor: i64 = row.try_get("amount_minor")?;
    let fee_minor: i64 = row.try_get("fee_minor")?;
    let note: Option<String> = row.try_get("note")?;
    let created_by_raw: String = row.try_get("created_by")?;
    let created_at_raw: i64 = row.try_get("created_at")?;
    let voided_by_raw: Option<String> = row.try_get("voided_by")?;
    let voided_at_raw: Option<i64> = row.try_get("voided_at")?;
    let void_reason: Option<String> = row.try_get("void_reason")?;

    Ok(WalletOpRecord {
        id: WalletOpId::new(id_raw).ok_or(sqlx::Error::RowNotFound)?,
        wallet_id: match wallet_id_raw {
            Some(w) => Some(WalletId::new(w).ok_or(sqlx::Error::RowNotFound)?),
            None => None,
        },
        to_wallet_id: match to_wallet_id_raw {
            Some(w) => Some(WalletId::new(w).ok_or(sqlx::Error::RowNotFound)?),
            None => None,
        },
        kind: WalletOpKind::parse(&kind_raw).map_err(|_| sqlx::Error::RowNotFound)?,
        via: match via_raw {
            Some(v) => Some(WalletVia::parse(&v).map_err(|_| sqlx::Error::RowNotFound)?),
            None => None,
        },
        service_type,
        reference,
        customer_number,
        request_id,
        amount_minor,
        fee_minor,
        note,
        created_by: parse_user_id(&created_by_raw)?,
        created_at: Timestamp::from_millis(created_at_raw),
        voided_by: match voided_by_raw {
            Some(u) => Some(parse_user_id(&u)?),
            None => None,
        },
        voided_at: voided_at_raw.map(Timestamp::from_millis),
        void_reason,
    })
}
