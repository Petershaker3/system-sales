//! Speed review #1 (`0069`): the materialised effective wallet must read
//! exactly like the old view-based expression, for recorded payments,
//! historical payments under manager review (confirm and revoke), and
//! reversals — and the triggers must keep it in sync on new writes.

use super::fresh;

async fn exec(pool: &sqlx::SqlitePool, sql: &'static str) {
    sqlx::query(sql).execute(pool).await.expect(sql);
}

async fn effective(pool: &sqlx::SqlitePool, payment_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT effective_wallet_id FROM sale_payments WHERE id = ?1")
        .bind(payment_id)
        .fetch_one(pool)
        .await
        .expect("effective wallet")
}

/// Old reading: view attribution with recorded fallback, per wallet.
async fn old_sum(pool: &sqlx::SqlitePool, wallet_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(CASE WHEN s.kind='sale' THEN sp.amount_minor
                                   ELSE -sp.amount_minor END), 0)
           FROM sale_payments sp
           INNER JOIN sales s ON s.id = sp.sale_id
           LEFT JOIN sale_effective_wallet_attribution e ON e.payment_id = sp.id
          WHERE (CASE WHEN s.kind='sale' THEN COALESCE(e.wallet_id, sp.wallet_id)
                      ELSE sp.wallet_id END) = ?1",
    )
    .bind(wallet_id)
    .fetch_one(pool)
    .await
    .expect("old sum")
}

async fn new_sum(pool: &sqlx::SqlitePool, wallet_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(CASE WHEN s.kind='sale' THEN sp.amount_minor
                                   ELSE -sp.amount_minor END), 0)
           FROM sale_payments sp
           INNER JOIN sales s ON s.id = sp.sale_id
          WHERE sp.effective_wallet_id = ?1",
    )
    .bind(wallet_id)
    .fetch_one(pool)
    .await
    .expect("new sum")
}

#[tokio::test]
async fn materialised_effective_wallet_matches_the_old_reading() {
    let (pool, _tokens) = fresh().await;
    exec(&pool, "INSERT INTO users(id,display_name,role,verifier,failed_attempts,created_at,updated_at,provisional)
                 VALUES('owner','Owner','manager','x',0,0,0,0)").await;
    for (id, sort) in [("w1", 1), ("w2", 2)] {
        sqlx::query(
            "INSERT INTO wallets(id,name,number,color,opening_balance_minor,min_alert_minor,
                                 max_limit_minor,daily_limit_minor,pay_method,sort,hidden,
                                 is_custom,created_at,monthly_limit_minor)
             VALUES(?1,?1,'01000000000','#123456',0,0,0,0,'vf',?2,0,1,0,0)",
        )
        .bind(id)
        .bind(sort)
        .execute(&pool)
        .await
        .expect("wallet");
    }
    for (id, kind, reverses) in [
        ("s1", "sale", None),
        ("s2", "sale", None),
        ("s3", "reversal", Some("s1")),
    ] {
        sqlx::query(
            "INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,
                               total_minor,cost_total_minor,discount_minor,surcharge_minor)
             VALUES(?1,?1,1000,'owner',?2,?3,10000,6000,0,0)",
        )
        .bind(id)
        .bind(kind)
        .bind(reverses)
        .execute(&pool)
        .await
        .expect("sale");
    }

    // Recorded payment: provenance trigger names w1.
    exec(&pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                 VALUES('p1','s1',1,'vf',10000,1000,'w1')").await;
    assert_eq!(effective(&pool, "p1").await.as_deref(), Some("w1"));

    // Historical payment: recorded w2, no provenance (pre-0043 shape).
    exec(&pool, "DROP TRIGGER sale_wallet_provenance_on_insert").await;
    exec(&pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                 VALUES('p2','s2',1,'vf',7000,1000,'w2')").await;
    // Unreviewed historical money still reads as the recorded wallet.
    assert_eq!(effective(&pool, "p2").await.as_deref(), Some("w2"));

    // Reversal payment and a cash payment.
    exec(&pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                 VALUES('p3','s3',1,'vf',4000,1000,'w1')").await;
    exec(&pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                 VALUES('p4','s2',2,'cash',3000,1000,NULL)").await;
    assert_eq!(effective(&pool, "p3").await.as_deref(), Some("w1"));
    assert_eq!(effective(&pool, "p4").await, None);

    for wallet in ["w1", "w2"] {
        assert_eq!(old_sum(&pool, wallet).await, new_sum(&pool, wallet).await,
                   "wallet {wallet} before review");
    }

    // Manager confirms the historical attribution, then revokes it: the
    // column follows both ways and the sums never drift from the old read.
    exec(&pool, "INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id)
                 VALUES('p2','w2','confirm','checked','statement','owner',2000,'r1')").await;
    assert_eq!(effective(&pool, "p2").await.as_deref(), Some("w2"));
    exec(&pool, "INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id)
                 VALUES('p2','w2','revoke','wrong','statement','owner',3000,'r2')").await;
    assert_eq!(effective(&pool, "p2").await.as_deref(), Some("w2"));
    for wallet in ["w1", "w2"] {
        assert_eq!(old_sum(&pool, wallet).await, new_sum(&pool, wallet).await,
                   "wallet {wallet} after review cycle");
    }
    assert_eq!(new_sum(&pool, "w1").await, 10000 - 4000);
    assert_eq!(new_sum(&pool, "w2").await, 7000);
}
