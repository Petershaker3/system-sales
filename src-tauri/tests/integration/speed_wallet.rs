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

    // Historical payment: recorded w1, no provenance (pre-0043 shape).
    exec(&pool, "DROP TRIGGER sale_wallet_provenance_on_insert").await;
    exec(&pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                 VALUES('p2','s2',1,'vf',7000,1000,'w1')").await;
    // Unreviewed historical money still reads as the recorded wallet.
    assert_eq!(effective(&pool, "p2").await.as_deref(), Some("w1"));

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

    assert_eq!(new_sum(&pool, "w1").await, 10000 + 7000 - 4000);
    assert_eq!(new_sum(&pool, "w2").await, 0);

    // Manager review MOVES the historical payment w1 -> w2: the column
    // follows and old/new readings agree at the moved state.
    exec(&pool, "INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id)
                 VALUES('p2','w2','confirm','checked','statement','owner',2000,'r1')").await;
    assert_eq!(effective(&pool, "p2").await.as_deref(), Some("w2"));
    for wallet in ["w1", "w2"] {
        assert_eq!(old_sum(&pool, wallet).await, new_sum(&pool, wallet).await,
                   "wallet {wallet} after confirm move");
    }
    assert_eq!(new_sum(&pool, "w1").await, 10000 - 4000);
    assert_eq!(new_sum(&pool, "w2").await, 7000);

    // Revoking moves it back to the recorded w1, readings still equal.
    exec(&pool, "INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id)
                 VALUES('p2','w2','revoke','wrong','statement','owner',3000,'r2')").await;
    assert_eq!(effective(&pool, "p2").await.as_deref(), Some("w1"));
    for wallet in ["w1", "w2"] {
        assert_eq!(old_sum(&pool, wallet).await, new_sum(&pool, wallet).await,
                   "wallet {wallet} after revoke back");
    }
    assert_eq!(new_sum(&pool, "w1").await, 10000 + 7000 - 4000);
    assert_eq!(new_sum(&pool, "w2").await, 0);
}

/// Refund-allocation linked case: once a reversal payment is allocated
/// against the reviewed historical payment, the review cannot be revoked
/// (0046) and the materialised column keeps reading the reviewed wallet,
/// identical to the old view reading.
#[tokio::test]
async fn linked_refund_allocation_pins_the_reviewed_wallet() {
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
        .bind(id).bind(sort).execute(&pool).await.expect("wallet");
    }
    for (id, kind, reverses) in [("s1", "sale", None), ("s2", "reversal", Some("s1"))] {
        sqlx::query(
            "INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,
                               total_minor,cost_total_minor,discount_minor,surcharge_minor)
             VALUES(?1,?1,1000,'owner',?2,?3,7000,4000,0,0)",
        )
        .bind(id).bind(kind).bind(reverses).execute(&pool).await.expect("sale");
    }
    // Historical payment recorded w1, manager confirms it really was w2.
    exec(&pool, "DROP TRIGGER sale_wallet_provenance_on_insert").await;
    exec(&pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                 VALUES('p1','s1',1,'vf',7000,1000,'w1')").await;
    exec(&pool, "INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id)
                 VALUES('p1','w2','confirm','checked','statement','owner',2000,'r1')").await;
    assert_eq!(effective(&pool, "p1").await.as_deref(), Some("w2"));

    // Partial refund paid from w2, allocated against p1.
    exec(&pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                 VALUES('p2','s2',1,'vf',2500,3000,'w2')").await;
    exec(&pool, "INSERT INTO refund_payment_allocations(reversal_payment_id,original_payment_id,amount_minor)
                 VALUES('p2','p1',2500)").await;

    // Revoke is now refused; column and both readings stay on w2.
    let revoke = sqlx::query(
        "INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id)
         VALUES('p1','w2','revoke','wrong','statement','owner',4000,'r2')",
    )
    .execute(&pool)
    .await;
    assert!(revoke.is_err(), "linked review must not be revocable");
    assert_eq!(effective(&pool, "p1").await.as_deref(), Some("w2"));
    for wallet in ["w1", "w2"] {
        assert_eq!(old_sum(&pool, wallet).await, new_sum(&pool, wallet).await,
                   "wallet {wallet} with linked refund");
    }
    assert_eq!(new_sum(&pool, "w2").await, 7000 - 2500);
    assert_eq!(new_sum(&pool, "w1").await, 0);
    let allocated: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_minor),0) FROM refund_allocation_effective
          WHERE original_payment_id='p1'",
    )
    .fetch_one(&pool).await.expect("allocated");
    assert_eq!(allocated, 2500);
}

// ---- migration 0069 from a populated schema-68 database ----

use sha2::{Digest, Sha384};
use mobile_shop_system_lib::data::db;

fn temp_db(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("speed-0069-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir.join("shop.db")
}

/// Build the database an earlier build left: migrations 1..=68 applied and
/// recorded in the sqlx ledger exactly as sqlx records them.
async fn at_schema_68(path: &std::path::Path) -> sqlx::SqlitePool {
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(path).create_if_missing(true),
    )
    .await
    .expect("open schema-68 db");
    exec(&pool, "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
        version BIGINT PRIMARY KEY, description TEXT NOT NULL,
        installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
        success BOOLEAN NOT NULL, checksum BLOB NOT NULL,
        execution_time BIGINT NOT NULL)").await;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/data/migrations");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("migrations dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    files.sort();
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let version: i64 = name[..4].parse().expect("migration version");
        if version > 68 {
            continue;
        }
        let sql = std::fs::read_to_string(&file).expect("migration sql");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.as_str())).execute(&pool).await
            .unwrap_or_else(|e| panic!("migration {name} must apply: {e}"));
        sqlx::query(
            "INSERT INTO _sqlx_migrations(version,description,installed_on,success,checksum,execution_time)
             VALUES(?1,?2,0,1,?3,0)",
        )
        .bind(version)
        .bind(&name)
        .bind(Sha384::digest(sql.as_bytes()).to_vec())
        .execute(&pool).await.expect("ledger row");
    }
    pool
}

/// Seed at schema 68: recorded, historical-reviewed and cash (NULL) money.
async fn seed_at_68(pool: &sqlx::SqlitePool) {
    exec(pool, "INSERT INTO users(id,display_name,role,verifier,failed_attempts,created_at,updated_at,provisional)
                VALUES('owner','Owner','manager','x',0,0,0,0)").await;
    for (id, sort) in [("w1", 1), ("w2", 2)] {
        sqlx::query(
            "INSERT INTO wallets(id,name,number,color,opening_balance_minor,min_alert_minor,
                                 max_limit_minor,daily_limit_minor,pay_method,sort,hidden,
                                 is_custom,created_at,monthly_limit_minor)
             VALUES(?1,?1,'01000000000','#123456',0,0,0,0,'vf',?2,0,1,0,0)",
        )
        .bind(id).bind(sort).execute(pool).await.expect("wallet");
    }
    for (id, kind, reverses) in [("s1", "sale", None), ("s2", "reversal", Some("s1"))] {
        sqlx::query(
            "INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,
                               total_minor,cost_total_minor,discount_minor,surcharge_minor)
             VALUES(?1,?1,1000,'owner',?2,?3,20000,9000,0,0)",
        )
        .bind(id).bind(kind).bind(reverses).execute(pool).await.expect("sale");
    }
    exec(pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                VALUES('p1','s1',1,'vf',10000,1000,'w1')").await;
    exec(pool, "DROP TRIGGER sale_wallet_provenance_on_insert").await;
    exec(pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                VALUES('p2','s1',2,'vf',7000,1000,'w1')").await;
    exec(pool, "INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id)
                VALUES('p2','w2','confirm','checked','statement','owner',2000,'r1')").await;
    exec(pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                VALUES('p3','s1',3,'cash',3000,1000,NULL)").await;
    exec(pool, "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                VALUES('p4','s2',1,'cash',1000,1000,NULL)").await;
}

/// Old reading per bucket, NULL (cash) included: (w1, w2, null).
async fn old_buckets(pool: &sqlx::SqlitePool) -> (i64, i64, i64) {
    let mut out = (0, 0, 0);
    for (slot, wallet) in [Some("w1"), Some("w2"), None].into_iter().enumerate() {
        let sum: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(CASE WHEN s.kind='sale' THEN sp.amount_minor
                                       ELSE -sp.amount_minor END), 0)
               FROM sale_payments sp
               INNER JOIN sales s ON s.id = sp.sale_id
               LEFT JOIN sale_effective_wallet_attribution e ON e.payment_id = sp.id
              WHERE (CASE WHEN s.kind='sale' THEN COALESCE(e.wallet_id, sp.wallet_id)
                          ELSE sp.wallet_id END) IS ?1",
        )
        .bind(wallet)
        .fetch_one(pool).await.expect("old bucket");
        match slot {
            0 => out.0 = sum,
            1 => out.1 = sum,
            _ => out.2 = sum,
        }
    }
    out
}

async fn new_buckets(pool: &sqlx::SqlitePool) -> (i64, i64, i64) {
    let mut out = (0, 0, 0);
    for (slot, wallet) in [Some("w1"), Some("w2"), None].into_iter().enumerate() {
        let sum: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(CASE WHEN s.kind='sale' THEN sp.amount_minor
                                       ELSE -sp.amount_minor END), 0)
               FROM sale_payments sp
               INNER JOIN sales s ON s.id = sp.sale_id
              WHERE sp.effective_wallet_id IS ?1",
        )
        .bind(wallet)
        .fetch_one(pool).await.expect("new bucket");
        match slot {
            0 => out.0 = sum,
            1 => out.1 = sum,
            _ => out.2 = sum,
        }
    }
    out
}

#[tokio::test]
async fn migration_0069_upgrades_schema_68_with_zero_difference_including_null() {
    let path = temp_db("upgrade");
    let pool = at_schema_68(&path).await;
    seed_at_68(&pool).await;
    let before = old_buckets(&pool).await;
    assert_eq!(before, (10000, 7000, 3000 - 1000));
    pool.close().await;

    // Upgrade through the real runner, then reopen: idempotent, no drift.
    for round in 0..2 {
        let pool = db::open(&path).await.expect("upgrade open");
        assert_eq!(new_buckets(&pool).await, before, "round {round}");
        assert_eq!(old_buckets(&pool).await, before, "round {round} old read");
        let version: i64 = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
            .fetch_one(&pool).await.expect("version");
        assert_eq!(version, 74);
        let ledger_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(&pool).await.expect("ledger rows");
        assert_eq!(ledger_rows, 74, "rerun must not re-apply");
        assert_eq!(effective(&pool, "p2").await.as_deref(), Some("w2"));
        assert_eq!(effective(&pool, "p3").await, None);
        pool.close().await;
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[tokio::test]
async fn failed_migration_0069_leaves_no_half_state_and_retries_clean() {
    let path = temp_db("failed");
    let pool = at_schema_68(&path).await;
    seed_at_68(&pool).await;
    // Force 0069 to fail midway: one of its index names already exists.
    exec(&pool, "CREATE INDEX idx_customer_ledger_wallet ON customer_ledger(wallet_id)").await;
    pool.close().await;

    assert!(db::open(&path).await.is_err(), "conflicting index must fail 0069");

    // No half state: column absent, ledger still 68, append-only guard and
    // data intact (the migration ran in one transaction and rolled back).
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
    )
    .await
    .expect("reopen raw");
    let column: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('sale_payments')
          WHERE name='effective_wallet_id'",
    )
    .fetch_one(&pool).await.expect("column check");
    assert_eq!(column, 0, "failed migration must not leave the column");
    let version: i64 = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(&pool).await.expect("version");
    assert_eq!(version, 68);
    let guard: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master
          WHERE type='trigger' AND name='sale_payments_no_update'",
    )
    .fetch_one(&pool).await.expect("guard check");
    assert_eq!(guard, 1, "append-only guard must survive the rollback");
    let payments: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sale_payments")
        .fetch_one(&pool).await.expect("payments");
    assert_eq!(payments, 4);
    exec(&pool, "DROP INDEX idx_customer_ledger_wallet").await;
    pool.close().await;

    // Retry after removing the blocker: upgrades clean, zero difference.
    let pool = db::open(&path).await.expect("retry upgrade");
    assert_eq!(new_buckets(&pool).await, (10000, 7000, 2000));
    pool.close().await;
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// Sales log batching must not change order, seller filter or per-invoice
/// line/payment order (the batched queries group in memory).
#[tokio::test]
async fn sales_history_order_filter_and_detail_order_unchanged() {
    use mobile_shop_system_lib::data::repositories::sales as sales_repo;
    let (pool, _tokens) = fresh().await;
    for (id, name, role) in [("owner", "Owner", "manager"), ("seller2", "Seller", "sales")] {
        sqlx::query(
            "INSERT INTO users(id,display_name,role,verifier,failed_attempts,created_at,updated_at,provisional)
             VALUES(?1,?2,?3,'x',0,0,0,0)",
        )
        .bind(id).bind(name).bind(role).execute(&pool).await.expect("user");
    }
    exec(&pool, "INSERT INTO products(id,name,disposition,status,created_by,updated_by,created_at,updated_at)
                 VALUES('prod','Widget','quantity','active','owner','owner',0,0)").await;
    // Same occurred_at for a/b (id breaks the tie), c later, other seller.
    for (id, at, by) in [("sb", 1000, "owner"), ("sa", 1000, "owner"), ("sc", 2000, "seller2")] {
        sqlx::query(
            "INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,
                               cost_total_minor,discount_minor,surcharge_minor)
             VALUES(?1,?1,?2,?3,'sale',3000,1200,0,0)",
        )
        .bind(id).bind(at).bind(by).execute(&pool).await.expect("sale");
        // Lines and payments inserted out of order on purpose.
        for line_no in [2i64, 1] {
            sqlx::query(
                "INSERT INTO sale_lines(id,sale_id,line_no,product_id,product_name,disposition,
                                        quantity,unit_selling_price_minor,line_total_minor,
                                        line_cost_minor,cost_method)
                 VALUES(?1,?2,?3,'prod',?4,'quantity',1,?5,?5,400,'moving_average')",
            )
            .bind(format!("{id}-l{line_no}")).bind(id).bind(line_no)
            .bind(format!("Line {line_no}")).bind(line_no * 1000)
            .execute(&pool).await.expect("line");
        }
        for payment_no in [2i64, 1] {
            sqlx::query(
                "INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at,wallet_id)
                 VALUES(?1,?2,?3,'cash',?4,?5,NULL)",
            )
            .bind(format!("{id}-p{payment_no}")).bind(id).bind(payment_no)
            .bind(payment_no * 1000).bind(at)
            .execute(&pool).await.expect("payment");
        }
    }

    let mut conn = pool.acquire().await.expect("conn");
    let all = sales_repo::list_sales_history(&mut conn, None, 10).await.expect("all");
    assert_eq!(
        all.iter().map(|r| r.sale_id.as_str()).collect::<Vec<_>>(),
        ["sa", "sb", "sc"],
        "occurred_at then id order"
    );
    for row in &all {
        assert_eq!(
            row.lines.iter().map(|l| l.product_name.as_str()).collect::<Vec<_>>(),
            ["Line 1", "Line 2"],
            "line order for {}",
            row.sale_id
        );
        assert_eq!(
            row.payments.iter().map(|p| p.amount_minor).collect::<Vec<_>>(),
            [1000, 2000],
            "payment order for {}",
            row.sale_id
        );
        assert_eq!(row.lines_subtotal_minor, 3000);
    }
    let limited = sales_repo::list_sales_history(&mut conn, None, 2).await.expect("limited");
    assert_eq!(
        limited.iter().map(|r| r.sale_id.as_str()).collect::<Vec<_>>(),
        ["sa", "sb"]
    );
    assert_eq!(limited[0].lines.len(), 2, "limit page keeps its details");
    let seller = sales_repo::list_sales_history(&mut conn, Some("seller2"), 10)
        .await
        .expect("seller");
    assert_eq!(seller.len(), 1);
    assert_eq!(seller[0].sale_id, "sc");
    assert_eq!(seller[0].lines.len(), 2);
    assert_eq!(seller[0].payments.len(), 2);
}
