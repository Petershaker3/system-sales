//! Stocktake: the counted quantity replaces the book quantity (`INV-08`).
//!
//! `spec:134`, `ADR-013`, `ADR-015`. The rule that makes this safe is that a
//! stocktake is never a direct write to the balance: it posts ONE adjustment
//! movement equal to the signed difference, so the ledger stays the authority for
//! rebuilding the position (`ADR-013`).
//!
//! Owner decisions this file is built on:
//!
//! * **D12** — the difference is valued at the CURRENT average unit cost. The
//!   average therefore does not move because of a stocktake, and the value
//!   stays consistent with the quantity.
//! * **D13** — under FIFO the difference comes off the OLDEST layer first, and a
//!   count that finds more than expected opens a new layer.

use std::sync::Arc;

use super::PASSWORD;
use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::catalog::Disposition;
use mobile_shop_system_lib::domain::identity::Sensitivity;
use mobile_shop_system_lib::domain::organisation::CostMethod;
use mobile_shop_system_lib::services::catalog::product::{self as catalogue, NewProduct};
use mobile_shop_system_lib::services::catalog::CatalogContext;
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{auth, bootstrap, session};
use mobile_shop_system_lib::services::inventory::stock as inventory;
use sqlx::SqlitePool;

struct Shop {
    pool: SqlitePool,
    tokens: Arc<InMemoryTokenStore>,
}

/// A signed-in manager and a fresh database.
async fn base_shop() -> Shop {
    let pool = db::open_in_memory().await.expect("in-memory database");
    let tokens = Arc::new(InMemoryTokenStore::new());
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");
    auth::login(&pool, tokens.as_ref(), created.user_id, PASSWORD)
        .await
        .expect("login");
    Shop { pool, tokens }
}

/// A shop with one department under `method` and one product classified into it.
///
/// The department column is written straight through SQL, the same way
/// `stock_costing.rs` does it: the classification command is not part of the
/// stocktake contract under test, and raw SQL keeps the test honest about what it
/// depends on.
async fn shop(method: CostMethod) -> (Shop, String) {
    let shop = base_shop().await;

    let department = mobile_shop_system_lib::services::organisation::departments::create(
        &shop.pool,
        shop.tokens.as_ref(),
        mobile_shop_system_lib::services::organisation::departments::DepartmentInput {
            name: "Counted".to_string(),
            cost_method: method,
            vat: mobile_shop_system_lib::services::organisation::departments::VatInput {
                enabled: false,
                rate_bp: None,
                inclusive: false,
            },
            sort_order: 0,
        },
    )
    .await
    .expect("create department");

    let ctx = CatalogContext::new(shop.pool.clone(), shop.tokens.clone());
    let open = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("session");
    let created = catalogue::create(
        &ctx,
        &open,
        NewProduct {
            name: "Test Widget".to_string(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(150),
        },
    )
    .await
    .expect("product");

    sqlx::query("UPDATE products SET department_id = ?1 WHERE id = ?2")
        .bind(department.id.as_str())
        .bind(created.id.as_str())
        .execute(&shop.pool)
        .await
        .expect("classify the product");

    let id: String = created.id.as_str().to_string();
    (shop, id)
}

/// Receive `units` at `unit_cost` so the position has something to count.
async fn stock(shop: &Shop, product: &str, units: i64, unit_cost: i64) {
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        product,
        units,
        unit_cost,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receipt");
}

/// Count the shelf, re-authenticating first.
///
/// A stocktake is `Sensitive` — it changes stock value with no document behind
/// it — so the session must have proven its password recently. Every test here
/// goes through this rather than calling the service directly, so the gate is
/// exercised on the way in rather than bypassed.
async fn count(shop: &Shop, product: &str, counted: i64) -> Result<inventory::StockOutcome, inventory::StockServiceError> {
    session::reauthenticate(&shop.pool, shop.tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate for a sensitive stocktake");
    inventory::stocktake(
        &shop.pool,
        shop.tokens.as_ref(),
        product,
        counted,
        Sensitivity::Sensitive,
    )
    .await
}

async fn on_hand(pool: &SqlitePool, product: &str) -> i64 {
    sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id = ?1")
        .bind(product)
        .fetch_one(pool)
        .await
        .expect("the position")
}

async fn total_cost(pool: &SqlitePool, product: &str) -> Option<i64> {
    sqlx::query_scalar("SELECT total_cost_minor FROM stock_levels WHERE product_id = ?1")
        .bind(product)
        .fetch_one(pool)
        .await
        .expect("the position value")
}

async fn adjustment_rows(pool: &SqlitePool, product: &str) -> Vec<(i64, i64, i64)> {
    sqlx::query_as(
        "SELECT quantity_delta, unit_cost_minor, cost_delta_minor FROM stock_movements
          WHERE product_id = ?1 AND kind = 'adjustment' ORDER BY occurred_at, id",
    )
    .bind(product)
    .fetch_all(pool)
    .await
    .expect("adjustment movements")
}

// ---------------------------------------------------------------------------
// Moving average — the department default, and the common case
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_count_that_agrees_with_the_book_records_nothing() {
    let (shop, product) = shop(CostMethod::MovingAverage).await;
    stock(&shop, &product, 10, 100).await;

    let refused = count(&shop, &product, 10)
    .await;
    assert!(
        refused.is_err(),
        "a count that matches the book is not a correction; it must not \
         manufacture a zero-value movement row"
    );
    assert!(
        adjustment_rows(&shop.pool, &product).await.is_empty(),
        "nothing was adjusted, so nothing was posted"
    );
    assert_eq!(on_hand(&shop.pool, &product).await, 10);
}

#[tokio::test]
async fn a_count_below_the_book_posts_one_negative_adjustment_at_the_current_average() {
    let (shop, product) = shop(CostMethod::MovingAverage).await;
    stock(&shop, &product, 10, 100).await;

    let outcome = count(&shop, &product, 7)
    .await
    .expect("count 7");

    assert_eq!(outcome.quantity, 7, "the counted quantity is now the position");
    assert_eq!(on_hand(&shop.pool, &product).await, 7);

    // D12: valued at the current average (100 here), so the difference carries
    // the same unit value the rest of the stock does.
    let rows = adjustment_rows(&shop.pool, &product).await;
    assert_eq!(rows.len(), 1, "one adjustment, not one per unit and not two");
    assert_eq!(rows[0].0, -3, "three units went missing");
    assert_eq!(rows[0].1, 100, "valued at the current average");
    assert_eq!(rows[0].2, -300, "and the value moved with the quantity");

    // The average must NOT move because of a stocktake: 10@100 counted as 7 is
    // still 100 per unit, so the remaining value is 700.
    assert_eq!(
        total_cost(&shop.pool, &product).await,
        Some(700),
        "the average unit cost must not drift because of a count"
    );
}

#[tokio::test]
async fn a_count_above_the_book_posts_a_positive_adjustment_at_the_current_average() {
    let (shop, product) = shop(CostMethod::MovingAverage).await;
    stock(&shop, &product, 10, 100).await;

    count(&shop, &product, 13)
    .await
    .expect("count 13");

    let rows = adjustment_rows(&shop.pool, &product).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, 3, "three units were found");
    assert_eq!(rows[0].2, 300);
    assert_eq!(on_hand(&shop.pool, &product).await, 13);
    assert_eq!(total_cost(&shop.pool, &product).await, Some(1300));
}

#[tokio::test]
async fn a_stocktake_to_zero_is_allowed_and_zeroes_the_value() {
    let (shop, product) = shop(CostMethod::MovingAverage).await;
    stock(&shop, &product, 10, 100).await;

    count(&shop, &product, 0)
        .await
        .expect("the shelf is empty");

    assert_eq!(on_hand(&shop.pool, &product).await, 0);
    assert_eq!(
        total_cost(&shop.pool, &product).await,
        Some(0),
        "no units left means no value left; a stocktake must not strand value"
    );
    let rows = adjustment_rows(&shop.pool, &product).await;
    assert_eq!(rows[0].0, -10);
    assert_eq!(rows[0].2, -1000);
}

#[tokio::test]
async fn a_negative_count_is_refused_rather_than_stored() {
    let (shop, product) = shop(CostMethod::MovingAverage).await;
    stock(&shop, &product, 10, 100).await;

    let refused = count(&shop, &product, -1)
    .await;
    assert!(
        refused.is_err(),
        "a count cannot be negative; that is not a correction, it is a typo"
    );
    assert_eq!(on_hand(&shop.pool, &product).await, 10, "nothing moved");
}

#[tokio::test]
async fn a_stocktake_is_audited_and_attributed_to_its_operator() {
    let (shop, product) = shop(CostMethod::MovingAverage).await;
    stock(&shop, &product, 10, 100).await;
    let manager: String = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&shop.pool)
        .await
        .expect("the manager");

    count(&shop, &product, 8)
        .await
        .expect("count 8");

    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events
          WHERE event_type = 'stock_counted' AND user_id = ?1",
    )
    .bind(&manager)
    .fetch_one(&shop.pool)
    .await
    .expect("audit rows");
    assert_eq!(audited, 1, "a stocktake is attributed like every other change");
}

// ---------------------------------------------------------------------------
// FIFO — D13
// ---------------------------------------------------------------------------

#[tokio::test]
async fn under_fifo_a_short_count_comes_off_the_oldest_layer_first() {
    let (shop, product) = shop(CostMethod::Fifo).await;
    stock(&shop, &product, 10, 100).await; // oldest layer
    stock(&shop, &product, 10, 200).await; // newer layer

    count(&shop, &product, 15)
        .await
        .expect("count 15");

    let layers: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT quantity, unit_cost_minor, received_at FROM fifo_layers
          WHERE product_id = ?1 ORDER BY received_at, id",
    )
    .bind(&product)
    .fetch_all(&shop.pool)
    .await
    .expect("the layers");

    // Five units went missing, and they came off the 100 layer first (D13).
    assert_eq!(layers[0].0, 5, "the oldest layer absorbed the whole difference");
    assert_eq!(layers[0].1, 100);
    assert_eq!(layers[1].0, 10, "the newer layer is untouched");
    assert_eq!(layers[1].1, 200);
    assert_eq!(on_hand(&shop.pool, &product).await, 15);
}

#[tokio::test]
async fn under_fifo_a_short_count_spills_into_the_next_layer_when_one_is_not_enough() {
    let (shop, product) = shop(CostMethod::Fifo).await;
    stock(&shop, &product, 4, 100).await;
    stock(&shop, &product, 10, 200).await;

    count(&shop, &product, 9)
        .await
        .expect("count 9");

    let layers: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT quantity, unit_cost_minor FROM fifo_layers
          WHERE product_id = ?1 ORDER BY received_at, id",
    )
    .bind(&product)
    .fetch_all(&shop.pool)
    .await
    .expect("the layers");

    assert_eq!(layers[0].0, 0, "the oldest layer was emptied first");
    assert_eq!(layers[1].0, 9, "the difference came off the newer layer");
    assert_eq!(on_hand(&shop.pool, &product).await, 9);
}

#[tokio::test]
async fn under_fifo_finding_more_than_expected_opens_a_new_layer() {
    let (shop, product) = shop(CostMethod::Fifo).await;
    stock(&shop, &product, 10, 100).await;

    count(&shop, &product, 12)
        .await
        .expect("count 12");

    let layers: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT quantity, unit_cost_minor FROM fifo_layers
          WHERE product_id = ?1 ORDER BY received_at, id",
    )
    .bind(&product)
    .fetch_all(&shop.pool)
    .await
    .expect("the layers");

    assert_eq!(layers.len(), 2, "the surplus opened its own layer");
    assert_eq!(layers[0].0, 10, "the original layer is untouched");
    assert_eq!(layers[1].0, 2, "the surplus sits in the new layer");
    assert_eq!(
        layers[1].1, 100,
        "the surplus is valued at the oldest known cost, because a count has no \
         cost of its own"
    );
    assert_eq!(on_hand(&shop.pool, &product).await, 12);
}