//! Backward-compatible migration: a database an *earlier build* created must
//! still accept the current chain, with its data intact.
//!
//! # Why this file exists
//!
//! Most integration tests start with a **fresh** database and do not exercise a
//! populated prior-version ledger. The device incident described below exposed
//! that gap; this file now keeps forward-built migration fixtures as regression
//! coverage for upgrades through the current migration chain. An APK built before
//! the SP-1 baseline created a `shop.db` whose
//! recorded checksum for `0005` matches no file in the repository, and the next
//! launch refused to open it —
//!
//! ```text
//! Failed to setup app: could not open the local database:
//! migration 5 was previously applied but has been modified
//! ```
//!
//! At the time, 363 tests did not catch the incident because the suite did not
//! present a populated prior-version ledger to the migration runner.
//!
//! # The checksum is SQLx's, not merely the same algorithm
//!
//! The fixture records, for each of `0001`–`0007`, the checksum SQLx would have
//! recorded. That algorithm was read out of the **installed `sqlx-core-0.9.0`**
//! rather than assumed:
//!
//! - `migration::checksum(sql) == Sha384::digest(sql).to_vec()`
//!   (`sqlx-core-0.9.0/src/migrate/migration.rs:86`);
//! - `ResolveConfig::new()` sets `ignored_chars` to an **empty** set
//!   (`…/migrate/source.rs:96`), so `checksum_with` takes the plain-digest branch
//!   (`…/migrate/source.rs:256-259`) rather than the whitespace-stripping one;
//! - `db::open` embeds migrations with `sqlx::migrate!` and no `ignore_changes`,
//!   so it is exactly that plain path.
//!
//! `checksum_of` below therefore reproduces the SQLx checksum over the same
//! bytes, and `db::open` accepting the fixture in `test 1`, applying pending
//! migrations `0008` through `0058` without refusing the prior checksums, is the
//! empirical confirmation. Had the digests differed,
//! SQLx would have rejected the fixture exactly as it rejected the device.
//!
//! # What this file proves, and what it does not
//!
//! **Proves:** the embedded chain applies pending migrations `0008` through
//! `0058` on a populated v7 fixture without rerunning prior migrations, preserves
//! representative account, department and setting rows, passes integrity and
//! foreign-key checks, and survives a second open. Additional forward-built
//! fixtures at v38, v44, v55 and v57 upgrade to v58. The tests check that 0058
//! does not invent legacy attestations or stock movements, and that its new table
//! constraints and append-only triggers reject invalid operations. A separate
//! case detects and leaves an altered checksum unrepaired.
//!
//! **Does not prove:** compatibility with the *specific* historical build that
//! created the SM-N976N's database. That build predates the SP-1 baseline
//! (`32e7515`); its `0005` is not in the repository or its single-commit history,
//! and only its SHA-384 survives, so those bytes cannot be reproduced. The device
//! database is the sole specimen of that history. These tests are therefore a
//! standing regression guard for the general class, **not** a substitute for
//! recovering that file or designing an approved restore path — the only two
//! routes to re-verifying the real device. The forward-built fixtures use the
//! repository's embedded migration SQL; they are synthetic and are not a
//! substitute for a real historical shop database.

use sha2::{Digest, Sha384};
use sqlx::SqlitePool;

use mobile_shop_system_lib::data::db;

/// Migrations up to and including the Pattern slice, applied in order.
const PRIOR_CHAIN: [(&str, &str); 7] = [
    ("1", mobile_shop_system_lib::data::migrations::IDENTITY),
    ("2", mobile_shop_system_lib::data::migrations::CATALOG),
    ("3", mobile_shop_system_lib::data::migrations::IDENTITY_LIFECYCLE),
    ("4", mobile_shop_system_lib::data::migrations::DEPARTMENTS),
    ("5", mobile_shop_system_lib::data::migrations::PRODUCTS_INVENTORY_PROFILE),
    ("6", mobile_shop_system_lib::data::migrations::SETTINGS_AND_PRICE_HISTORY),
    ("7", mobile_shop_system_lib::data::migrations::PATTERN),
];

/// The ledger table sqlx maintains, created here because sqlx owns it rather
/// than any migration. Same shape, so the later chain reads it exactly as it
/// would a real one.
const MIGRATION_TABLE: &str = "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
        version BIGINT PRIMARY KEY,
        description TEXT NOT NULL,
        installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
        success BOOLEAN NOT NULL,
        checksum BLOB NOT NULL,
        execution_time BIGINT NOT NULL
    )";

/// The checksum SQLx 0.9.0 would have recorded for a migration.
///
/// Reproduces `migration::checksum` from `sqlx-core-0.9.0` — `Sha384::digest`
/// over the migration text with **no** characters ignored, because
/// `ResolveConfig::new()` starts with an empty ignore set and `migrate!` never
/// adds one. See the module documentation for the line references.
///
/// This matters more than it looks: a ledger carrying a placeholder digest would
/// be rejected by `db::open` for the very reason this file exists, so the test
/// would prove nothing. Computing it exactly as SQLx does is what makes the
/// fixture a faithful stand-in for a database an earlier build wrote.
fn checksum_of(sql: &str) -> Vec<u8> {
    Sha384::digest(sql.as_bytes()).to_vec()
}

async fn ledger(pool: &SqlitePool) -> Vec<i64> {
    sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
        .fetch_all(pool)
        .await
        .expect("migration ledger")
}

/// Build the database an earlier build would have left behind: the prior chain
/// applied, then real rows written through the real schema.
async fn at_prior_release(dir: &std::path::Path) -> SqlitePool {
    let path = dir.join("shop.db");

    let pool = SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&path).create_if_missing(true),
    )
    .await
    .expect("open the prior-release database");

    sqlx::raw_sql(MIGRATION_TABLE)
        .execute(&pool)
        .await
        .expect("create the ledger");

    for (version, sql) in PRIOR_CHAIN {
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("prior migration {version} must apply: {e}"));
        // Record it the way sqlx would, checksum included. `MIGRATION_TYPE` 1 is
        // "applied".
        sqlx::query(
            "INSERT INTO _sqlx_migrations
             (version, description, installed_on, success, checksum, execution_time)
             VALUES (?1, ?2, ?3, 1, ?4, 0)",
        )
        .bind(version.parse::<i64>().expect("version"))
        .bind(version)
        .bind(0i64)
        .bind(checksum_of(sql))
        .execute(&pool)
        .await
        .expect("record the prior migration");
    }

    pool
}

/// Representative rows: an account, a department and a stored setting.
///
/// Written as literals against the real post-`0007` schema. `username` and
/// `must_change_password` live in `user_credentials`, not `users` — the split
/// `0003` introduced — so the seed follows the schema rather than a guess at it.
async fn seed(pool: &SqlitePool) {
    sqlx::query(
        "INSERT INTO users
         (id, display_name, role, verifier, failed_attempts, locked_until,
          created_at, updated_at, disabled_at, disabled_by)
         VALUES ('u-1', 'Prior Manager', 'manager', '$argon2id$v=19$m=1,t=1,p=1$x$y',
                 0, NULL, 1000, 1000, NULL, NULL)",
    )
    .execute(pool)
    .await
    .expect("seed the prior account");

    sqlx::query(
        "INSERT INTO user_credentials (user_id, username, must_change_password)
         VALUES ('u-1', 'prior', 0)",
    )
    .execute(pool)
    .await
    .expect("seed the prior credential");

    sqlx::query(
        "INSERT INTO departments
         (id, name, status, cost_method, vat_enabled, vat_rate_bp, vat_inclusive,
          sort_order, created_by, updated_by, created_at, updated_at, archived_at)
         VALUES ('d-1', 'Prior Department', 'active', 'moving_average', 0, NULL, 0,
                 0, 'u-1', 'u-1', 1000, 1000, NULL)",
    )
    .execute(pool)
    .await
    .expect("seed the prior department");

    sqlx::query(
        "INSERT INTO app_settings (key, value, updated_by, updated_at)
         VALUES ('invoice_prefix', 'INV-', 'u-1', 1000)",
    )
    .execute(pool)
    .await
    .expect("seed the prior setting");
}

async fn assert_intact(pool: &SqlitePool, stage: &str) {
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(pool)
        .await
        .expect("integrity_check");
    assert_eq!(integrity, "ok", "{stage}: integrity_check must be clean");

    let fk: Vec<String> = sqlx::query_scalar("PRAGMA foreign_key_check")
        .fetch_all(pool)
        .await
        .expect("foreign_key_check");
    assert!(fk.is_empty(), "{stage}: foreign_key_check must be clean, got {fk:?}");

    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await
        .expect("count users");
    assert_eq!(users, 1, "{stage}: the prior account must survive");

    let name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = 'u-1'")
        .fetch_one(pool)
        .await
        .expect("read the prior account");
    assert_eq!(name, "Prior Manager", "{stage}: the row must be unchanged");

    let dept: String = sqlx::query_scalar("SELECT name FROM departments WHERE id = 'd-1'")
        .fetch_one(pool)
        .await
        .expect("read the prior department");
    assert_eq!(dept, "Prior Department", "{stage}: the department must survive");

    let prefix: String =
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = 'invoice_prefix'")
            .fetch_one(pool)
            .await
            .expect("read the prior setting");
    assert_eq!(prefix, "INV-", "{stage}: the setting must survive");
}

#[tokio::test]
async fn the_current_chain_applies_on_top_of_a_populated_earlier_database() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pool = at_prior_release(dir.path()).await;
    seed(&pool).await;

    assert_eq!(ledger(&pool).await, vec![1, 2, 3, 4, 5, 6, 7]);
    assert_intact(&pool, "before").await;

    // The real application entry point: open the existing file and let the
    // embedded chain run through `0058`.
    let pool = db::open(&dir.path().join("shop.db")).await.expect("reopen");

    assert_eq!(
        ledger(&pool).await,
        (1..=77).collect::<Vec<i64>>(),
        "the pending migrations through 0077 must be applied, not the whole chain re-run"
    );


    assert_intact(&pool, "after").await;

    // And representative tables from earlier migrations still exist and are
    // empty rather than gaining invented rows. Use literals, not a formatted
    // table name: sqlx refuses to audit a dynamic string, following convention.
    let stock: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stock_levels")
        .fetch_one(&pool)
        .await
        .expect("stock_levels must exist after 0008");
    let layers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM fifo_layers")
        .fetch_one(&pool)
        .await
        .expect("fifo_layers must exist after 0008");
    assert_eq!(stock, 0, "stock_levels must start empty: `spec:175` invents no stock");
    assert_eq!(layers, 0, "fifo_layers must start empty: `spec:175` invents no stock");
    let approvals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM recovery_approval")
        .fetch_one(&pool)
        .await
        .expect("recovery_approval must exist after 0009");
    assert_eq!(approvals, 0, "no recovery is approved by migration alone");
    let customers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM customers")
        .fetch_one(&pool)
        .await
        .expect("customers must exist after 0012");
    assert_eq!(customers, 0, "no customer is invented by migration alone");
    // A sale line that predates 0013 keeps NULL warranties: the columns are
    // added, not backfilled, because a shop that never recorded a warranty did
    // not sell one.
    let dated: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sale_lines
          WHERE warranty_start IS NOT NULL OR warranty_end IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("the warranty columns must exist after 0013");
    assert_eq!(dated, 0, "no warranty is invented by migration alone");
}

#[tokio::test]
async fn a_prior_release_database_survives_being_opened_twice() {
    // Opening is not a one-shot: the device launches, closes, and launches
    // again. A migration that only worked once would pass the test above.
    let dir = tempfile::tempdir().expect("temp dir");
    let pool = at_prior_release(dir.path()).await;
    seed(&pool).await;
    drop(pool);

    for round in 1..=2 {
        let pool = db::open(&dir.path().join("shop.db")).await.expect("reopen");
        assert_eq!(ledger(&pool).await.len(), 77, "round {round}: ledger complete through 0077");
        assert_intact(&pool, &format!("round {round}")).await;
    }


}

#[tokio::test]
async fn editing_an_applied_migration_is_detected_rather_than_tolerated() {
    // The device failure, pinned as a test.
    //
    // `0005` is applied, and then the *recorded checksum no longer matches the
    // file*. SQLx refuses, which is the correct outcome: proceeding would mean
    // running a chain whose history does not describe the data. The proof is
    // that the refusal happens — not that it is worked around, and not that the
    // recorded checksum is edited to agree.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("shop.db");

    let pool = SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&path).create_if_missing(true),
    )
    .await
    .expect("open");

    sqlx::raw_sql(MIGRATION_TABLE)
        .execute(&pool)
        .await
        .expect("create the ledger");

    for (version, sql) in PRIOR_CHAIN {
        sqlx::raw_sql(sql).execute(&pool).await.expect("apply");
        sqlx::query(
            "INSERT INTO _sqlx_migrations
             (version, description, installed_on, success, checksum, execution_time)
             VALUES (?1, ?2, ?3, 1, ?4, 0)",
        )
        .bind(version.parse::<i64>().expect("version"))
        .bind(version)
        .bind(0i64)
        .bind(checksum_of(sql))
        .execute(&pool)
        .await
        .expect("record");
    }
    drop(pool);

    // Corrupt the ledger the way an edited migration would: the recorded
    // checksum no longer describes the file that is about to run.
    let pool = SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&path))
        .await
        .expect("reopen");
    sqlx::query("UPDATE _sqlx_migrations SET checksum = ?1 WHERE version = 5")
        .bind([9u8; 48].as_slice())
        .execute(&pool)
        .await
        .expect("tamper");
    drop(pool);

    let outcome = db::open(&path).await;

    assert!(
        outcome.is_err(),
        "a database whose recorded history disagrees with the migration files must \
         be refused, not opened"
    );

    // And the refusal must not have quietly repaired the ledger, because
    // agreeing with itself is exactly what the check exists to prevent.
    let pool = SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&path))
        .await
        .expect("reopen for inspection");
    let tampered: Vec<u8> = sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version = 5")
        .fetch_one(&pool)
        .await
        .expect("row");
    assert_eq!(
        tampered,
        vec![9u8; 48],
        "the recorded checksum must be left alone: editing it to agree would hide \
         the mismatch instead of reporting it"
    );
    let applied: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(applied, 7, "a refused open must not append migration 8");
}
/// Simulate the immediately preceding schema/SQLx ledger with populated payment
/// records, then reopen through the real migration runner. The temporary test
/// database alone is rewound; production databases never run a down migration.
#[tokio::test]
async fn populated_v38_upgrades_without_inventing_refund_allocations() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("shop.db");
    let pool = db::open(&path).await.expect("current schema");
    let mut fixture_conn = pool.acquire().await.expect("fixture connection");
    sqlx::query("DROP TRIGGER sale_payments_wallet_matches_method").execute(&mut *fixture_conn).await.expect("remove v40 trigger in fixture");
    sqlx::query("CREATE TRIGGER sale_payments_wallet_matches_method BEFORE INSERT ON sale_payments WHEN NEW.wallet_id IS NOT NULL AND COALESCE((SELECT w.pay_method FROM wallets w WHERE w.id=NEW.wallet_id),'') <> NEW.method BEGIN SELECT RAISE(ABORT, 'sale_payments.wallet_id must name a wallet that receives this method'); END;")
        .execute(&mut *fixture_conn).await.expect("restore v38 trigger in fixture");
    drop(fixture_conn);
    sqlx::query("DROP TRIGGER repairs_cancelled_parts_settlement_requires_complete_evidence").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_damaged_and_loss_rows").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repairs_reject_unknown_parts_status_insert").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repairs_reject_unknown_parts_status_update").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_losses_append_only_delete").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_losses_append_only_update").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_damaged_stock_append_only_delete").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_damaged_stock_append_only_update").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_dispositions_append_only_delete").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_dispositions_append_only_update").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_disposition_evidence_and_movement").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_issue_movement_matches").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_issues_append_only_delete").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_issues_append_only_update").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_loss_matches_disposition").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_damaged_stock_matches_disposition").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER IF EXISTS repair_legacy_part_reviews_no_delete").execute(&pool).await.expect("fixture 58");
    sqlx::query("DROP TRIGGER IF EXISTS repair_legacy_part_reviews_no_update").execute(&pool).await.expect("fixture 58");
    sqlx::query("DROP TABLE IF EXISTS repair_legacy_part_reviews").execute(&pool).await.expect("fixture 58");
    sqlx::query("DROP TRIGGER repair_parts_settlement_rejects_mixed_legacy_cost").execute(&pool).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER repairs_reject_mixed_cost_after_linked_issue").execute(&pool).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER repair_part_issues_reject_unreviewed_legacy_cost").execute(&pool).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER repair_part_issue_requests_append_only_delete").execute(&pool).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER repair_part_issue_requests_append_only_update").execute(&pool).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER repair_part_issue_requests_match_issue").execute(&pool).await.expect("fixture 57");
    sqlx::query("DROP TABLE repair_part_issue_requests").execute(&pool).await.expect("fixture 57");
    sqlx::query("DROP TABLE repair_part_losses").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TABLE repair_damaged_stock").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TABLE repair_part_dispositions").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TABLE repair_part_issues").execute(&pool).await.expect("fixture 56");
    sqlx::query("DROP TABLE repair_cash_refund_reviews").execute(&pool).await.expect("fixture 54");
    sqlx::query("DROP TRIGGER repair_cost_history_no_update").execute(&pool).await.expect("fixture 55");
    sqlx::query("DROP TRIGGER repair_cost_history_no_delete").execute(&pool).await.expect("fixture 55");
    sqlx::query("DROP INDEX idx_repair_cost_history_ticket_time").execute(&pool).await.expect("fixture 55");
    sqlx::query("DROP TABLE repair_cost_history").execute(&pool).await.expect("fixture 55");
    sqlx::query("DROP INDEX idx_repairs_cancelled_at").execute(&pool).await.expect("fixture 55");
    sqlx::query("ALTER TABLE repairs DROP COLUMN cancelled_parts_cost_minor").execute(&pool).await.expect("fixture 55");
    sqlx::query("ALTER TABLE repairs DROP COLUMN cancelled_parts_status").execute(&pool).await.expect("fixture 55");
    sqlx::query("ALTER TABLE repairs DROP COLUMN cancelled_at").execute(&pool).await.expect("fixture 55");
    sqlx::query("DROP TABLE uncertain_repair_refunds").execute(&pool).await.expect("fixture 53");
    sqlx::query("DROP TABLE cash_drawer_physical_counts").execute(&pool).await.expect("fixture 52");
    sqlx::query("DROP TABLE cash_drawer_transfers").execute(&pool).await.expect("fixture 51");
    sqlx::query("DROP TRIGGER cash_repair_created_post").execute(&pool).await.expect("fixture 50");
    sqlx::query("DROP TRIGGER cash_wallet_operation_post").execute(&pool).await.expect("fixture 49");
    sqlx::query("DROP TRIGGER cash_wallet_void_post").execute(&pool).await.expect("fixture 49");
    sqlx::query("DROP TRIGGER cash_sale_payment_post").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER cash_customer_payment_post").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER cash_drawer_expense_post").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER cash_movement_post").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER shift_drawer_on_open").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TABLE cash_source_postings").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TABLE shift_drawers").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TABLE cash_drawer_default").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TABLE cash_drawer_configuration_events").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TABLE cash_drawers").execute(&pool).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER sale_wallet_review_repair_used").execute(&pool).await.expect("fixture");
    sqlx::query("DROP VIEW refund_allocation_effective").execute(&pool).await.expect("fixture");
    sqlx::query("DROP TABLE refund_allocation_repairs").execute(&pool).await.expect("fixture");
    sqlx::query("DROP TRIGGER sale_wallet_review_existing_allocations").execute(&pool).await.expect("remove v46 trigger in test fixture");
    sqlx::query("DROP VIEW sale_effective_wallet_attribution").execute(&pool).await.expect("remove v45 view in test fixture");
    sqlx::query("DROP TABLE sale_wallet_reviews").execute(&pool).await.expect("remove v44 table in test fixture");
    sqlx::query("DROP TRIGGER refund_allocation_wallet_provenance").execute(&pool).await.expect("remove v43 trigger in test fixture");
    sqlx::query("DROP TRIGGER sale_wallet_provenance_on_insert").execute(&pool).await.expect("remove v43 insert trigger in test fixture");
    sqlx::query("DROP TABLE sale_wallet_provenance").execute(&pool).await.expect("remove v43 table in test fixture");
    sqlx::query("DROP TABLE shift_opening_observations").execute(&pool).await.expect("remove v42 table in test fixture");
    sqlx::query("DROP TABLE shift_cash_counts").execute(&pool).await.expect("remove v41 table in test fixture");
    sqlx::query("DROP TABLE refund_payment_allocations").execute(&pool).await.expect("remove v39 table in test fixture");
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version IN (39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58)").execute(&pool).await.expect("rewind fixture ledger");
    sqlx::query("INSERT INTO users(id,display_name,role,verifier,created_at,updated_at) VALUES('legacy-user','Legacy','manager','fixture',0,0)")
        .execute(&pool).await.expect("user");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,cost_total_minor) VALUES('legacy-sale','legacy-sale',100,'legacy-user','sale',1000,600)")
        .execute(&pool).await.expect("sale");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,total_minor,cost_total_minor) VALUES('legacy-return','legacy-return',200,'legacy-user','reversal','legacy-sale',300,180)")
        .execute(&pool).await.expect("return");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at) VALUES('original','legacy-sale',1,'cash',1000,100),('refund','legacy-return',1,'cash',300,200)")
        .execute(&pool).await.expect("payments");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,cost_total_minor) VALUES('legacy-electronic','legacy-electronic',100,'legacy-user','sale',100,0)")
        .execute(&pool).await.expect("legacy electronic sale");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,wallet_id,occurred_at) VALUES('legacy-wallet-payment','legacy-electronic',1,'vf',100,'vf',100)")
        .execute(&pool).await.expect("legacy wallet assignment");
    pool.close().await;
    let upgraded = db::open(&path).await.expect("SQLx upgrade through v58");
    assert_eq!(ledger(&upgraded).await.last().copied(), Some(77));
    let payments: i64 = sqlx::query_scalar("SELECT SUM(amount_minor) FROM sale_payments WHERE id IN ('original','refund')").fetch_one(&upgraded).await.expect("payments preserved");
    assert_eq!(payments, 1300);
    let links: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM refund_payment_allocations").fetch_one(&upgraded).await.expect("links");
    assert_eq!(links, 0, "old sources were not guessed");
    let provenance: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sale_wallet_provenance WHERE payment_id='legacy-wallet-payment'").fetch_one(&upgraded).await.expect("provenance");
    assert_eq!(provenance, 0, "upgrade must not turn old wallet backfill into evidence");
    let check: String = sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&upgraded).await.expect("integrity");
    assert_eq!(check, "ok");
    let fk: Vec<String> = sqlx::query_scalar("PRAGMA foreign_key_check").fetch_all(&upgraded).await.expect("foreign keys");
    assert!(fk.is_empty());
}

#[tokio::test]
async fn populated_review_upgrade_preserves_evidence_and_original_payment() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("v44.db");
    let pool = db::open(&path).await.expect("database");
    let mut conn = pool.acquire().await.expect("fixture connection");
    sqlx::query("INSERT INTO users(id,display_name,role,verifier,created_at,updated_at) VALUES('legacy-user','Legacy','manager','fixture',0,0)").execute(&mut *conn).await.expect("user");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,cost_total_minor) VALUES('sale','sale',1,'legacy-user','sale',100,0)").execute(&mut *conn).await.expect("sale");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,wallet_id,amount_minor,occurred_at) VALUES('p','sale',1,'vf','vf',100,1)").execute(&mut *conn).await.expect("payment");
    sqlx::query("DROP TRIGGER sale_wallet_provenance_no_delete").execute(&mut *conn).await.expect("fixture");
    sqlx::query("DELETE FROM sale_wallet_provenance WHERE payment_id='p'").execute(&mut *conn).await.expect("fixture");
    sqlx::query("CREATE TRIGGER sale_wallet_provenance_no_delete BEFORE DELETE ON sale_wallet_provenance BEGIN SELECT RAISE(ABORT,'wallet provenance is immutable'); END;").execute(&mut *conn).await.expect("restore trigger");
    sqlx::query("INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id) VALUES('p','vf','confirm','review','document 123','legacy-user',2,'r1')").execute(&mut *conn).await.expect("review");
    sqlx::query("DROP TABLE repair_cash_refund_reviews").execute(&mut *conn).await.expect("fixture 54");
    sqlx::query("DROP TRIGGER IF EXISTS repair_legacy_part_reviews_no_delete").execute(&mut *conn).await.expect("fixture 58");
    sqlx::query("DROP TRIGGER IF EXISTS repair_legacy_part_reviews_no_update").execute(&mut *conn).await.expect("fixture 58");
    sqlx::query("DROP TABLE IF EXISTS repair_legacy_part_reviews").execute(&mut *conn).await.expect("fixture 58");
    sqlx::query("DROP TRIGGER IF EXISTS repair_parts_settlement_rejects_mixed_legacy_cost").execute(&mut *conn).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER IF EXISTS repairs_reject_mixed_cost_after_linked_issue").execute(&mut *conn).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER IF EXISTS repair_part_issues_reject_unreviewed_legacy_cost").execute(&mut *conn).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER IF EXISTS repair_part_issue_requests_append_only_delete").execute(&mut *conn).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER IF EXISTS repair_part_issue_requests_append_only_update").execute(&mut *conn).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER IF EXISTS repair_part_issue_requests_match_issue").execute(&mut *conn).await.expect("fixture 57");
    sqlx::query("DROP INDEX IF EXISTS idx_repair_part_issue_requests_repair").execute(&mut *conn).await.expect("fixture 57");
    sqlx::query("DROP TABLE IF EXISTS repair_part_issue_requests").execute(&mut *conn).await.expect("fixture 57");
    sqlx::query("DROP TRIGGER repairs_cancelled_parts_settlement_requires_complete_evidence").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_damaged_and_loss_rows").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repairs_reject_unknown_parts_status_insert").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repairs_reject_unknown_parts_status_update").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_losses_append_only_delete").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_losses_append_only_update").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_damaged_stock_append_only_delete").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_damaged_stock_append_only_update").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_dispositions_append_only_delete").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_dispositions_append_only_update").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_disposition_evidence_and_movement").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_issue_movement_matches").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_issues_append_only_delete").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_issues_append_only_update").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_part_loss_matches_disposition").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_damaged_stock_matches_disposition").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TABLE repair_part_losses").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TABLE repair_damaged_stock").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TABLE repair_part_dispositions").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TABLE repair_part_issues").execute(&mut *conn).await.expect("fixture 56");
    sqlx::query("DROP TRIGGER repair_cost_history_no_update").execute(&mut *conn).await.expect("fixture 55");
    sqlx::query("DROP TRIGGER repair_cost_history_no_delete").execute(&mut *conn).await.expect("fixture 55");
    sqlx::query("DROP INDEX idx_repair_cost_history_ticket_time").execute(&mut *conn).await.expect("fixture 55");
    sqlx::query("DROP TABLE repair_cost_history").execute(&mut *conn).await.expect("fixture 55");
    sqlx::query("DROP INDEX idx_repairs_cancelled_at").execute(&mut *conn).await.expect("fixture 55");
    sqlx::query("ALTER TABLE repairs DROP COLUMN cancelled_parts_cost_minor").execute(&mut *conn).await.expect("fixture 55");
    sqlx::query("ALTER TABLE repairs DROP COLUMN cancelled_parts_status").execute(&mut *conn).await.expect("fixture 55");
    sqlx::query("ALTER TABLE repairs DROP COLUMN cancelled_at").execute(&mut *conn).await.expect("fixture 55");
    sqlx::query("DROP TABLE uncertain_repair_refunds").execute(&mut *conn).await.expect("fixture 53");
    sqlx::query("DROP TABLE cash_drawer_physical_counts").execute(&mut *conn).await.expect("fixture 52");
    sqlx::query("DROP TABLE cash_drawer_transfers").execute(&mut *conn).await.expect("fixture 51");
    sqlx::query("DROP TRIGGER cash_repair_created_post").execute(&mut *conn).await.expect("fixture 50");
    sqlx::query("DROP TRIGGER cash_wallet_operation_post").execute(&mut *conn).await.expect("fixture 49");
    sqlx::query("DROP TRIGGER cash_wallet_void_post").execute(&mut *conn).await.expect("fixture 49");
    sqlx::query("DROP TRIGGER cash_sale_payment_post").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER cash_customer_payment_post").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER cash_drawer_expense_post").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER cash_movement_post").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER shift_drawer_on_open").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TABLE cash_source_postings").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TABLE shift_drawers").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TABLE cash_drawer_default").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TABLE cash_drawer_configuration_events").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TABLE cash_drawers").execute(&mut *conn).await.expect("fixture 48");
    sqlx::query("DROP TRIGGER sale_wallet_review_repair_used").execute(&mut *conn).await.expect("fixture");
    sqlx::query("DROP VIEW refund_allocation_effective").execute(&mut *conn).await.expect("fixture");
    sqlx::query("DROP TABLE refund_allocation_repairs").execute(&mut *conn).await.expect("fixture");
    sqlx::query("DROP TRIGGER sale_wallet_review_existing_allocations").execute(&mut *conn).await.expect("fixture");
    sqlx::query("DROP VIEW sale_effective_wallet_attribution").execute(&mut *conn).await.expect("fixture");
    sqlx::query("INSERT INTO repairs(id,ticket_no,customer_name,customer_phone,device_name,issue,status,final_price_minor,parts_cost_minor,created_by,created_at) VALUES('cancelled-with-audit','R-MIG-1','Synthetic A','01000000001','Synthetic phone','fixture','cancelled',900,200,'legacy-user',10)")
        .execute(&mut *conn).await.expect("cancelled repair with audit fixture");
    sqlx::query("INSERT INTO audit_events(id,user_id,event_type,occurred_at,detail) VALUES('cancel-event','legacy-user','repair_cancelled',20,'{\"repair_id\":\"cancelled-with-audit\"}')")
        .execute(&mut *conn).await.expect("cancellation audit fixture");
    sqlx::query("INSERT INTO repairs(id,ticket_no,customer_name,customer_phone,device_name,issue,status,final_price_minor,parts_cost_minor,created_by,created_at) VALUES('cancelled-without-audit','R-MIG-2','Synthetic B','01000000002','Synthetic phone','fixture','cancelled',700,100,'legacy-user',11)")
        .execute(&mut *conn).await.expect("cancelled repair without audit fixture");
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version IN (45,46,47,48,49,50,51,52,53,54,55,56,57,58)").execute(&mut *conn).await.expect("fixture");
    drop(conn);
    pool.close().await;
    let upgraded = db::open(&path).await.expect("SQLx upgrade");
    let row: (String, String, String, String) = sqlx::query_as("SELECT p.wallet_id, e.wallet_id, r.reason, r.evidence FROM sale_payments p JOIN sale_effective_wallet_attribution e ON e.payment_id=p.id JOIN sale_wallet_reviews r ON r.payment_id=p.id WHERE p.id='p'").fetch_one(&upgraded).await.expect("review retained");
    assert_eq!(row, ("vf".into(), "vf".into(), "review".into(), "document 123".into()));
    let dated: (Option<i64>, Option<String>) = sqlx::query_as("SELECT cancelled_at, cancelled_parts_status FROM repairs WHERE id='cancelled-with-audit'")
        .fetch_one(&upgraded).await.expect("dated cancellation backfilled");
    assert_eq!(dated, (Some(20), None));
    let undated: (Option<i64>, Option<String>) = sqlx::query_as("SELECT cancelled_at, cancelled_parts_status FROM repairs WHERE id='cancelled-without-audit'")
        .fetch_one(&upgraded).await.expect("cancellation without evidence remains undated");
    assert_eq!(undated, (None, None));
    assert_eq!(ledger(&upgraded).await.last().copied(), Some(77));
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&upgraded).await.expect("integrity");
    assert_eq!(integrity, "ok");
    let foreign_keys: Vec<(String, i64, String, i64)> = sqlx::query_as("PRAGMA foreign_key_check")
        .fetch_all(&upgraded).await.expect("foreign key check");
    assert!(foreign_keys.is_empty());
}

static EMBEDDED_MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./src/data/migrations");

const ALL_MIGRATIONS: [(i64, &str, &str); 77] = [
    (1, "identity", mobile_shop_system_lib::data::migrations::IDENTITY),
    (2, "catalog", mobile_shop_system_lib::data::migrations::CATALOG),
    (3, "identity lifecycle", mobile_shop_system_lib::data::migrations::IDENTITY_LIFECYCLE),
    (4, "departments", mobile_shop_system_lib::data::migrations::DEPARTMENTS),
    (5, "products inventory profile", mobile_shop_system_lib::data::migrations::PRODUCTS_INVENTORY_PROFILE),
    (6, "settings and price history", mobile_shop_system_lib::data::migrations::SETTINGS_AND_PRICE_HISTORY),
    (7, "pattern", mobile_shop_system_lib::data::migrations::PATTERN),
    (8, "stock and cost layers", mobile_shop_system_lib::data::migrations::STOCK_AND_COST_LAYERS),
    (9, "recovery approval", mobile_shop_system_lib::data::migrations::RECOVERY_APPROVAL),
    (10, "recovery attempt", mobile_shop_system_lib::data::migrations::RECOVERY_ATTEMPT),
    (11, "sales", mobile_shop_system_lib::data::migrations::SALES),
    (12, "customers", mobile_shop_system_lib::data::migrations::CUSTOMERS),
    (13, "warranty", mobile_shop_system_lib::data::migrations::WARRANTY),
    (14, "receiving supplier", mobile_shop_system_lib::data::migrations::RECEIVING_SUPPLIER),
    (15, "pin approval recovery", mobile_shop_system_lib::data::migrations::PIN_APPROVAL_RECOVERY),
    (16, "category tree", mobile_shop_system_lib::data::migrations::CATEGORY_TREE),
    (17, "brands and phone details", mobile_shop_system_lib::data::migrations::BRANDS_AND_PHONE_DETAILS),
    (18, "product variants", mobile_shop_system_lib::data::migrations::PRODUCT_VARIANTS),
    (19, "product images", mobile_shop_system_lib::data::migrations::PRODUCT_IMAGES),
    (20, "imei units and receiving", mobile_shop_system_lib::data::migrations::IMEI_UNITS_AND_RECEIVING),
    (21, "sale payments and customer ledger", mobile_shop_system_lib::data::migrations::SALE_PAYMENTS_AND_CUSTOMER_LEDGER),
    (22, "sale discounts", mobile_shop_system_lib::data::migrations::SALE_DISCOUNTS),
    (23, "shifts and expenses", mobile_shop_system_lib::data::migrations::SHIFTS_AND_EXPENSES),
    (24, "wallets and services", mobile_shop_system_lib::data::migrations::WALLETS_AND_SERVICES),
    (25, "partial returns and damaged stock", mobile_shop_system_lib::data::migrations::PARTIAL_RETURNS_AND_DAMAGED_STOCK),
    (26, "shortages", mobile_shop_system_lib::data::migrations::SHORTAGES),
    (27, "repairs and software", mobile_shop_system_lib::data::migrations::REPAIRS_AND_SOFTWARE),
    (28, "used phone details", mobile_shop_system_lib::data::migrations::USED_PHONE_DETAILS),
    (29, "open owner account", mobile_shop_system_lib::data::migrations::OPEN_OWNER_ACCOUNT),
    (30, "wallet groups and payment attribution", mobile_shop_system_lib::data::migrations::WALLET_GROUPS_AND_PAYMENT_ATTRIBUTION),
    (31, "wallet in every money flow", mobile_shop_system_lib::data::migrations::WALLET_IN_EVERY_MONEY_FLOW),
    (32, "expenses outside the drawer", mobile_shop_system_lib::data::migrations::EXPENSES_OUTSIDE_THE_DRAWER),
    (33, "optional repair customer", mobile_shop_system_lib::data::migrations::OPTIONAL_REPAIR_CUSTOMER),
    (34, "wallet monthly limit", mobile_shop_system_lib::data::migrations::WALLET_MONTHLY_LIMIT),
    (35, "receiving document", mobile_shop_system_lib::data::migrations::RECEIVING_DOCUMENT),
    (36, "repair parts", mobile_shop_system_lib::data::migrations::REPAIR_PARTS),
    (37, "sale surcharge", mobile_shop_system_lib::data::migrations::SALE_SURCHARGE),
    (38, "sale reversal period index", mobile_shop_system_lib::data::migrations::SALE_REVERSAL_PERIOD_INDEX),
    (39, "refund payment allocations", mobile_shop_system_lib::data::migrations::REFUND_PAYMENT_ALLOCATIONS),
    (40, "preserve refund wallet", mobile_shop_system_lib::data::migrations::PRESERVE_REFUND_WALLET),
    (41, "shift cash counts", mobile_shop_system_lib::data::migrations::SHIFT_CASH_COUNTS),
    (42, "shift handover", mobile_shop_system_lib::data::migrations::SHIFT_HANDOVER),
    (43, "wallet payment provenance", mobile_shop_system_lib::data::migrations::SALE_WALLET_PROVENANCE),
    (44, "wallet evidence review", mobile_shop_system_lib::data::migrations::SALE_WALLET_EVIDENCE_REVIEW),
    (45, "effective wallet attribution", mobile_shop_system_lib::data::migrations::EFFECTIVE_WALLET_ATTRIBUTION),
    (46, "review existing allocations", mobile_shop_system_lib::data::migrations::REVIEW_EXISTING_ALLOCATIONS),
    (47, "refund allocation repairs", mobile_shop_system_lib::data::migrations::REFUND_ALLOCATION_REPAIRS),
    (48, "cash posting foundation", mobile_shop_system_lib::data::migrations::CASH_POSTING_FOUNDATION),
    (49, "wallet cash events", mobile_shop_system_lib::data::migrations::WALLET_CASH_EVENTS),
    (50, "repair cash events", mobile_shop_system_lib::data::migrations::REPAIR_CASH_EVENTS),
    (51, "drawer transfers", mobile_shop_system_lib::data::migrations::DRAWER_TRANSFERS),
    (52, "drawer physical counts", mobile_shop_system_lib::data::migrations::DRAWER_PHYSICAL_COUNTS),
    (53, "uncertain repair refunds", mobile_shop_system_lib::data::migrations::UNCERTAIN_REPAIR_REFUNDS),
    (54, "repair cash refund reviews", mobile_shop_system_lib::data::migrations::REPAIR_CASH_REFUND_REVIEWS),
    (55, "repair cost accounting", mobile_shop_system_lib::data::migrations::REPAIR_COST_ACCOUNTING),
    (56, "repair part dispositions", mobile_shop_system_lib::data::migrations::REPAIR_PART_DISPOSITIONS),
    (57, "repair part issue idempotency", mobile_shop_system_lib::data::migrations::REPAIR_PART_ISSUE_IDEMPOTENCY),
    (58, "repair legacy part attestations", mobile_shop_system_lib::data::migrations::REPAIR_LEGACY_PART_ATTESTATIONS),
    (59, "repair historical part cost review", mobile_shop_system_lib::data::migrations::REPAIR_HISTORICAL_PART_COST_REVIEW),
    (60, "suppliers purchase invoices", mobile_shop_system_lib::data::migrations::SUPPLIERS_PURCHASE_INVOICES),
    (61, "supplier payments receiving requests", mobile_shop_system_lib::data::migrations::SUPPLIER_PAYMENTS_RECEIVING_REQUESTS),
    (62, "repairs redesign", mobile_shop_system_lib::data::migrations::REPAIRS_REDESIGN),
    (63, "repair cancellation refund provenance", mobile_shop_system_lib::data::migrations::REPAIR_CANCELLATION_REFUND_PROVENANCE),
    (64, "stock count session movements", mobile_shop_system_lib::data::migrations::STOCK_COUNT_SESSION_MOVEMENTS),
    (65, "wallets customer request", mobile_shop_system_lib::data::migrations::WALLETS_CUSTOMER_REQUEST),
    (66, "whatsapp open log", mobile_shop_system_lib::data::migrations::WHATSAPP_OPEN_LOG),
    (67, "companion security durability", mobile_shop_system_lib::data::migrations::COMPANION_SECURITY_DURABILITY),
    (68, "approval operation binding", mobile_shop_system_lib::data::migrations::APPROVAL_OPERATION_BINDING),
    (69, "effective wallet materialized", mobile_shop_system_lib::data::migrations::EFFECTIVE_WALLET_MATERIALIZED),
    (70, "biometric approval", mobile_shop_system_lib::data::migrations::BIOMETRIC_APPROVAL),
    (71, "biometric approver key", mobile_shop_system_lib::data::migrations::BIOMETRIC_APPROVER_KEY),
    (72, "invoice ocr intake", mobile_shop_system_lib::data::migrations::INVOICE_OCR_INTAKE),
    (73, "wallet sms link", mobile_shop_system_lib::data::migrations::WALLET_SMS_LINK),
    (74, "payment methods expansion", mobile_shop_system_lib::data::migrations::PAYMENT_METHODS_EXPANSION),
    (75, "unit ownership cycles", mobile_shop_system_lib::data::migrations::UNIT_OWNERSHIP_CYCLES),
    (76, "companion link approval", mobile_shop_system_lib::data::migrations::COMPANION_LINK_APPROVAL),
    (77, "repair part merchant return", mobile_shop_system_lib::data::migrations::REPAIR_PART_MERCHANT_RETURN),
];

async fn at_real_migration_version(dir: &std::path::Path, max_version: i64) -> SqlitePool {
    let path = dir.join("shop.db");
    let pool = SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .foreign_keys(true),
    )
    .await
    .expect("open historical version database");

    EMBEDDED_MIGRATOR
        .run_to(max_version, &pool)
        .await
        .unwrap_or_else(|e| panic!("SQLx historical build to v{max_version} failed: {e}"));

    pool
}

#[tokio::test]
async fn forward_built_v38_v44_v55_v57_databases_upgrade_cleanly_to_v58() {
    // 1. Forward-built v38 -> v58 with a historical cancelled repair + audit event.
    let v38_dir = tempfile::tempdir().expect("v38 temp dir");
    let v38_pool = at_real_migration_version(v38_dir.path(), 38).await;
    seed(&v38_pool).await;
    sqlx::query(
        "INSERT INTO repairs
         (id, ticket_no, customer_name, customer_phone, device_name, issue, status,
          estimated_price_minor, final_price_minor, parts_cost_minor, part_name,
          created_by, created_at)
         VALUES ('rep-v38', 'R-3801', 'Legacy Customer', '01000000038', 'Phone 38',
                 'screen', 'cancelled', 12000, 0, 3500, 'Old Screen', 'u-1', 1000000)",
    )
    .execute(&v38_pool)
    .await
    .expect("seed v38 repair");
    sqlx::query(
        "INSERT INTO audit_events (id, user_id, event_type, occurred_at, detail)
         VALUES ('ev-v38-cancel', 'u-1', 'repair_cancelled', 2000000, '{\"repair_id\":\"rep-v38\"}')",
    )
    .execute(&v38_pool)
    .await
    .expect("seed v38 cancellation audit");
    assert_eq!(ledger(&v38_pool).await, (1..=38).collect::<Vec<i64>>());
    v38_pool.close().await;

    let v38_upgraded = db::open(&v38_dir.path().join("shop.db"))
        .await
        .expect("v38 upgrades through 0077");
    assert_eq!(ledger(&v38_upgraded).await, (1..=77).collect::<Vec<i64>>());
    assert_intact(&v38_upgraded, "v38->v58").await;
    let v38_row: (i64, String, Option<i64>, Option<String>, Option<i64>) = sqlx::query_as(
        "SELECT parts_cost_minor, part_name, cancelled_at, cancelled_parts_status, cancelled_parts_cost_minor
         FROM repairs WHERE id = 'rep-v38'",
    )
    .fetch_one(&v38_upgraded)
    .await
    .expect("read migrated v38 repair");
    assert_eq!(v38_row, (3500, "Old Screen".into(), Some(2_000_000), None, None));
    let reviews_v38: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM repair_legacy_part_reviews")
        .fetch_one(&v38_upgraded)
        .await
        .expect("count v38 legacy reviews");
    assert_eq!(reviews_v38, 0, "0058 must not invent legacy attestations");
    v38_upgraded.close().await;
    let v38_reopened = db::open(&v38_dir.path().join("shop.db"))
        .await
        .expect("v38->v58 survives second open");
    assert_eq!(ledger(&v38_reopened).await, (1..=77).collect::<Vec<i64>>());
    assert_intact(&v38_reopened, "v38->v58 second open").await;
    v38_reopened.close().await;

    // 2. Forward-built v44 -> v58.
    let v44_dir = tempfile::tempdir().expect("v44 temp dir");
    let v44_pool = at_real_migration_version(v44_dir.path(), 44).await;
    seed(&v44_pool).await;
    assert_eq!(ledger(&v44_pool).await, (1..=44).collect::<Vec<i64>>());
    v44_pool.close().await;

    let v44_upgraded = db::open(&v44_dir.path().join("shop.db"))
        .await
        .expect("v44 upgrades through 0077");
    assert_eq!(ledger(&v44_upgraded).await, (1..=77).collect::<Vec<i64>>());
    assert_intact(&v44_upgraded, "v44->v58").await;
    v44_upgraded.close().await;
    let v44_reopened = db::open(&v44_dir.path().join("shop.db"))
        .await
        .expect("v44->v58 survives second open");
    assert_eq!(ledger(&v44_reopened).await, (1..=77).collect::<Vec<i64>>());
    assert_intact(&v44_reopened, "v44->v58 second open").await;
    v44_reopened.close().await;

    // 3. Forward-built v55 -> v58 clears temporary 'unknown' status to NULL and leaves costs intact.
    let v55_dir = tempfile::tempdir().expect("v55 temp dir");
    let v55_pool = at_real_migration_version(v55_dir.path(), 55).await;
    seed(&v55_pool).await;
    sqlx::query(
        "INSERT INTO repairs
         (id, ticket_no, customer_name, customer_phone, device_name, issue, status,
          estimated_price_minor, final_price_minor, parts_cost_minor, part_name,
          cancelled_at, cancelled_parts_status, created_by, created_at)
         VALUES ('rep-v55', 'R-5501', 'Legacy 55', '01000000055', 'Phone 55',
                 'ic', 'cancelled', 8000, 0, 1200, 'Charging IC',
                 2500000, 'unknown', 'u-1', 1500000)",
    )
    .execute(&v55_pool)
    .await
    .expect("seed v55 repair");
    assert_eq!(ledger(&v55_pool).await, (1..=55).collect::<Vec<i64>>());
    v55_pool.close().await;

    let v55_upgraded = db::open(&v55_dir.path().join("shop.db"))
        .await
        .expect("v55 upgrades through 0077");
    assert_eq!(ledger(&v55_upgraded).await, (1..=77).collect::<Vec<i64>>());
    assert_intact(&v55_upgraded, "v55->v58").await;
    let v55_row: (i64, Option<String>) = sqlx::query_as(
        "SELECT parts_cost_minor, cancelled_parts_status FROM repairs WHERE id = 'rep-v55'",
    )
    .fetch_one(&v55_upgraded)
    .await
    .expect("read migrated v55 repair");
    assert_eq!(v55_row, (1200, None));
    v55_upgraded.close().await;
    let v55_reopened = db::open(&v55_dir.path().join("shop.db"))
        .await
        .expect("v55->v58 survives second open");
    assert_eq!(ledger(&v55_reopened).await, (1..=77).collect::<Vec<i64>>());
    assert_intact(&v55_reopened, "v55->v58 second open").await;
    let v55_row_reopened: (i64, Option<String>) = sqlx::query_as(
        "SELECT parts_cost_minor, cancelled_parts_status FROM repairs WHERE id = 'rep-v55'",
    )
    .fetch_one(&v55_reopened)
    .await
    .expect("re-read migrated v55 repair");
    assert_eq!(v55_row_reopened, (1200, None));
    v55_reopened.close().await;

    // 4. Forward-built v57 -> v58 applies only 0058 and mutates zero historical rows or stock.
    let v57_dir = tempfile::tempdir().expect("v57 temp dir");
    let v57_pool = at_real_migration_version(v57_dir.path(), 57).await;
    seed(&v57_pool).await;
    sqlx::query(
        "INSERT INTO repairs
         (id, ticket_no, customer_name, customer_phone, device_name, issue, status,
          estimated_price_minor, final_price_minor, parts_cost_minor, part_name,
          cancelled_at, cancelled_parts_status, created_by, created_at)
         VALUES ('rep-v57', 'R-5701', 'Legacy 57', '01000000057', 'Phone 57',
                 'flex', 'cancelled', 9500, 0, 4800, 'Legacy Flex',
                 5000000, NULL, 'u-1', 3000000)",
    )
    .execute(&v57_pool)
    .await
    .expect("seed v57 repair");
    let movements_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements")
        .fetch_one(&v57_pool)
        .await
        .expect("count v57 movements");
    assert_eq!(ledger(&v57_pool).await, (1..=57).collect::<Vec<i64>>());
    v57_pool.close().await;

    let v57_upgraded = db::open(&v57_dir.path().join("shop.db"))
        .await
        .expect("v57 applies 0058 cleanly");
    assert_eq!(ledger(&v57_upgraded).await, (1..=77).collect::<Vec<i64>>());
    assert_intact(&v57_upgraded, "v57->v58").await;
    let v57_row: (i64, String, Option<i64>, Option<String>, Option<i64>) = sqlx::query_as(
        "SELECT parts_cost_minor, part_name, cancelled_at, cancelled_parts_status, cancelled_parts_cost_minor
         FROM repairs WHERE id = 'rep-v57'",
    )
    .fetch_one(&v57_upgraded)
    .await
    .expect("read migrated v57 repair");
    assert_eq!(v57_row, (4800, "Legacy Flex".into(), Some(5_000_000), None, None));
    let movements_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements")
        .fetch_one(&v57_upgraded)
        .await
        .expect("count v58 movements");
    assert_eq!(movements_after, movements_before, "0058 must never touch stock_movements");
    let reviews_v57: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM repair_legacy_part_reviews")
        .fetch_one(&v57_upgraded)
        .await
        .expect("count v58 legacy reviews");
    assert_eq!(reviews_v57, 0);
    v57_upgraded.close().await;
    let v57_reopened = db::open(&v57_dir.path().join("shop.db"))
        .await
        .expect("v57->v58 survives second open");
    assert_eq!(ledger(&v57_reopened).await, (1..=77).collect::<Vec<i64>>());
    assert_intact(&v57_reopened, "v57->v58 second open").await;
}

#[tokio::test]
async fn migration_0058_enforces_attestation_constraints_and_append_only_triggers() {
    let dir = tempfile::tempdir().expect("0058 temp dir");
    let pool = db::open(&dir.path().join("shop.db"))
        .await
        .expect("open fresh v58 database");
    assert_eq!(ledger(&pool).await, (1..=77).collect::<Vec<i64>>());

    sqlx::query(
        "INSERT INTO users
         (id, display_name, role, verifier, failed_attempts, locked_until,
          created_at, updated_at, disabled_at, disabled_by)
         VALUES ('u-1', 'Acting Manager', 'manager', '$argon2id$v=19$m=1,t=1,p=1$x$y',
                 0, NULL, 1000, 1000, NULL, NULL),
                ('u-2', 'Approving Owner', 'manager', '$argon2id$v=19$m=1,t=1,p=1$x$y',
                 0, NULL, 1000, 1000, NULL, NULL)",
    )
    .execute(&pool)
    .await
    .expect("seed distinct users");
    sqlx::query(
        "INSERT INTO repairs
         (id, ticket_no, customer_name, customer_phone, device_name, issue, status,
          estimated_price_minor, final_price_minor, parts_cost_minor, part_name,
          cancelled_at, created_by, created_at)
         VALUES ('rep-0058', 'R-5801', 'Customer', '01000000058', 'Device', 'board', 'cancelled',
                 5000, 0, 1500, 'Board Part', 2000, 'u-1', 1000)",
    )
    .execute(&pool)
    .await
    .expect("seed repair");

    let cols: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT name, type, \"notnull\", pk FROM pragma_table_info('repair_legacy_part_reviews') ORDER BY cid",
    )
    .fetch_all(&pool)
    .await
    .expect("inspect 0058 columns and NOT NULL metadata");
    assert_eq!(
        cols,
        vec![
            ("id".into(), "TEXT".into(), 1, 1),
            ("repair_id".into(), "TEXT".into(), 1, 0),
            ("review_kind".into(), "TEXT".into(), 1, 0),
            ("evidence".into(), "TEXT".into(), 1, 0),
            ("actor_id".into(), "TEXT".into(), 1, 0),
            ("approved_by".into(), "TEXT".into(), 1, 0),
            ("occurred_at".into(), "INTEGER".into(), 1, 0),
        ]
    );

    let fks: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT \"table\", \"from\", \"to\", on_delete FROM pragma_foreign_key_list('repair_legacy_part_reviews') ORDER BY \"from\"",
    )
    .fetch_all(&pool)
    .await
    .expect("inspect 0058 foreign keys");
    assert_eq!(
        fks,
        vec![
            ("users".into(), "actor_id".into(), "id".into(), "RESTRICT".into()),
            ("users".into(), "approved_by".into(), "id".into(), "RESTRICT".into()),
            ("repairs".into(), "repair_id".into(), "id".into(), "RESTRICT".into()),
        ]
    );

    let indexes: Vec<(String, i64)> = sqlx::query_as(
        "SELECT name, \"unique\" FROM pragma_index_list('repair_legacy_part_reviews') ORDER BY name",
    )
    .fetch_all(&pool)
    .await
    .expect("inspect 0058 unique indexes");
    assert_eq!(indexes.len(), 2, "expected PK and UNIQUE(repair_id) autoindexes");
    assert!(indexes.iter().all(|(_, is_unique)| *is_unique == 1));

    for null_case in [
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES (NULL, 'rep-0058', 'used_acknowledged', 'evidence', 'u-1', 'u-2', 3000)",
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-null-repair', NULL, 'used_acknowledged', 'evidence', 'u-1', 'u-2', 3000)",
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-null-kind', 'rep-0058', NULL, 'evidence', 'u-1', 'u-2', 3000)",
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-null-ev', 'rep-0058', 'used_acknowledged', NULL, 'u-1', 'u-2', 3000)",
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-null-actor', 'rep-0058', 'used_acknowledged', 'evidence', NULL, 'u-2', 3000)",
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-null-approver', 'rep-0058', 'used_acknowledged', 'evidence', 'u-1', NULL, 3000)",
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-null-ts', 'rep-0058', 'used_acknowledged', 'evidence', 'u-1', 'u-2', NULL)",
    ] {
        assert!(
            sqlx::query(null_case).execute(&pool).await.is_err(),
            "NOT NULL constraint must reject query: {null_case}"
        );
    }

    for bad_fk_case in [
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-bad-repair', 'missing-repair', 'used_acknowledged', 'evidence', 'u-1', 'u-2', 3000)",
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-bad-actor', 'rep-0058', 'used_acknowledged', 'evidence', 'missing-actor', 'u-2', 3000)",
        "INSERT INTO repair_legacy_part_reviews (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at) VALUES ('rev-bad-approver', 'rep-0058', 'used_acknowledged', 'evidence', 'u-1', 'missing-approver', 3000)",
    ] {
        assert!(
            sqlx::query(bad_fk_case).execute(&pool).await.is_err(),
            "FOREIGN KEY constraint must reject invalid reference: {bad_fk_case}"
        );
    }

    assert!(
        sqlx::query(
            "INSERT INTO repair_legacy_part_reviews
             (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at)
             VALUES ('rev-bad-kind', 'rep-0058', 'no_parts', 'valid text', 'u-1', 'u-2', 3000)",
        )
        .execute(&pool)
        .await
        .is_err(),
        "review_kind CHECK must reject anything other than 'used_acknowledged'"
    );

    assert!(
        sqlx::query(
            "INSERT INTO repair_legacy_part_reviews
             (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at)
             VALUES ('rev-blank-evidence', 'rep-0058', 'used_acknowledged', '   ', 'u-1', 'u-2', 3000)",
        )
        .execute(&pool)
        .await
        .is_err(),
        "evidence CHECK must reject whitespace-only strings"
    );

    sqlx::query(
        "INSERT INTO repair_legacy_part_reviews
         (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at)
         VALUES ('rev-ok', 'rep-0058', 'used_acknowledged', 'Manager confirmed historical part usage', 'u-1', 'u-2', 3000)",
    )
    .execute(&pool)
    .await
    .expect("valid attestation inserts cleanly");

    assert!(
        sqlx::query(
            "INSERT INTO repair_legacy_part_reviews
             (id, repair_id, review_kind, evidence, actor_id, approved_by, occurred_at)
             VALUES ('rev-dup', 'rep-0058', 'used_acknowledged', 'Duplicate', 'u-1', 'u-2', 4000)",
        )
        .execute(&pool)
        .await
        .is_err(),
        "UNIQUE(repair_id) must reject a second attestation for the same repair"
    );

    assert!(
        sqlx::query("DELETE FROM repairs WHERE id = 'rep-0058'")
            .execute(&pool)
            .await
            .is_err(),
        "ON DELETE RESTRICT must protect attested repairs"
    );
    assert!(
        sqlx::query("DELETE FROM users WHERE id = 'u-1'")
            .execute(&pool)
            .await
            .is_err(),
        "ON DELETE RESTRICT must protect actor_id user"
    );
    assert!(
        sqlx::query("DELETE FROM users WHERE id = 'u-2'")
            .execute(&pool)
            .await
            .is_err(),
        "ON DELETE RESTRICT must protect approved_by user"
    );

    let update_err = sqlx::query(
        "UPDATE repair_legacy_part_reviews SET evidence = 'tampered' WHERE id = 'rev-ok'",
    )
    .execute(&pool)
    .await
    .expect_err("update trigger must abort");
    assert!(
        update_err.to_string().contains("repair legacy part reviews are append-only"),
        "unexpected update trigger error: {update_err}"
    );

    let delete_err = sqlx::query("DELETE FROM repair_legacy_part_reviews WHERE id = 'rev-ok'")
        .execute(&pool)
        .await
        .expect_err("delete trigger must abort");
    assert!(
        delete_err.to_string().contains("repair legacy part reviews are append-only"),
        "unexpected delete trigger error: {delete_err}"
    );
}

#[tokio::test]
async fn sqlx_ledger_metadata_matches_migration_source_and_accepts_reconstructed_ledger() {
    let runtime_migrator = sqlx::migrate::Migrator::new(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/data/migrations"
    )))
    .await
    .expect("resolve migration files from disk");

    let resolved: Vec<(i64, String, Vec<u8>)> = runtime_migrator
        .iter()
        .map(|m| (m.version, m.description.to_string(), m.checksum.to_vec()))
        .collect();
    assert_eq!(resolved.len(), ALL_MIGRATIONS.len());

    // 1. Fresh db::open writes exact descriptions and checksums matching both runtime source and ALL_MIGRATIONS.
    let fresh_dir = tempfile::tempdir().expect("fresh sqlx ledger dir");
    let fresh_pool = db::open(&fresh_dir.path().join("shop.db"))
        .await
        .expect("open fresh database");
    let rows: Vec<(i64, String, bool, Vec<u8>)> = sqlx::query_as(
        "SELECT version, description, success, checksum FROM _sqlx_migrations ORDER BY version",
    )
    .fetch_all(&fresh_pool)
    .await
    .expect("read _sqlx_migrations from db::open");
    assert_eq!(rows.len(), 77);

    for (idx, (version, description, success, checksum)) in rows.iter().enumerate() {
        let (expected_v, expected_desc, expected_sql) = ALL_MIGRATIONS[idx];
        assert_eq!(*version, expected_v);
        assert_eq!(description, expected_desc);
        assert!(*success);
        assert_eq!(checksum.as_slice(), checksum_of(expected_sql).as_slice());

        let (resolved_v, resolved_desc, resolved_checksum) = &resolved[idx];
        assert_eq!(version, resolved_v);
        assert_eq!(description, resolved_desc);
        assert_eq!(checksum, resolved_checksum);
    }
    fresh_pool.close().await;

    // 2. Reconstructed v57 ledger using authentic descriptions + checksums is accepted cleanly by db::open.
    let manual_dir = tempfile::tempdir().expect("manual sqlx ledger dir");
    let manual_path = manual_dir.path().join("shop.db");
    let manual_pool = SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&manual_path)
            .create_if_missing(true)
            .foreign_keys(true),
    )
    .await
    .expect("open manual v57 database");
    sqlx::raw_sql(MIGRATION_TABLE)
        .execute(&manual_pool)
        .await
        .expect("create manual migration ledger");
    for (version, description, sql) in ALL_MIGRATIONS.into_iter().filter(|(v, _, _)| *v <= 57) {
        sqlx::raw_sql(sql)
            .execute(&manual_pool)
            .await
            .unwrap_or_else(|e| panic!("manual migration {version} failed: {e}"));
        sqlx::query(
            "INSERT INTO _sqlx_migrations
             (version, description, installed_on, success, checksum, execution_time)
             VALUES (?1, ?2, ?3, 1, ?4, 0)",
        )
        .bind(version)
        .bind(description)
        .bind(0i64)
        .bind(checksum_of(sql))
        .execute(&manual_pool)
        .await
        .unwrap_or_else(|e| panic!("insert manual ledger row {version}: {e}"));
    }
    manual_pool.close().await;

    let upgraded = db::open(&manual_path)
        .await
        .expect("SQLx db::open accepts reconstructed v57 ledger with real descriptions and checksums");
    let upgraded_rows: Vec<(i64, String, bool, Vec<u8>)> = sqlx::query_as(
        "SELECT version, description, success, checksum FROM _sqlx_migrations ORDER BY version",
    )
    .fetch_all(&upgraded)
    .await
    .expect("read upgraded _sqlx_migrations");
    assert_eq!(upgraded_rows, rows);
}
