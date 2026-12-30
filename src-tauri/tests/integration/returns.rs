//! Plan item 1.11 (`ADR-026`): partial & full line returns at original line cost,
//! damaged stock bucket (`damaged_stock`), exchanges (`record_sale_exchange`),
//! and default refund allocation across drawer, wallets, and customer credit.

use std::sync::Arc;

use super::{fresh, PASSWORD};
use mobile_shop_system_lib::data::repositories::inventory::stock as stock_repo;
use mobile_shop_system_lib::data::repositories::sales as sales_repo;
use mobile_shop_system_lib::domain::catalog::Disposition;
use mobile_shop_system_lib::domain::identity::{approval_kind, ApprovalOperation, DomainError, Role, Sensitivity, UserId};
use mobile_shop_system_lib::domain::sales::{SalePaymentInput, SaleReturnLineInput};
use mobile_shop_system_lib::services::catalog::product::{self as catalog, NewProduct};
use mobile_shop_system_lib::services::catalog::CatalogContext;
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{
    approval, auth, bootstrap, pin, session, users,
};
use mobile_shop_system_lib::services::inventory::stock as inventory;
use mobile_shop_system_lib::services::sales::{
    self as sales, SaleLineWithUnitInput, SaleServiceError,
};
use mobile_shop_system_lib::services::shift;
use sqlx::SqlitePool;

const OWNER_PIN: &str = "2580";

async fn setup_shop_for_returns() -> (
    SqlitePool,
    Arc<InMemoryTokenStore>,
    UserId,
    UserId,
    String,
    String,
) {
    let (pool, tokens) = fresh().await;
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("bootstrap manager");
    let manager_uid = created.user_id;
    auth::login(&pool, tokens.as_ref(), manager_uid, PASSWORD)
        .await
        .expect("manager login");
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate");
    let manager_session = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("resolve manager");
    pin::set_own_pin(&pool, &manager_session, None, OWNER_PIN)
        .await
        .expect("set owner pin");

    let seller_uid = users::create_user(
        &pool,
        &manager_session,
        "Youssef",
        "youssef",
        Role::Sales,
        PASSWORD,
    )
    .await
    .expect("create seller");

    let ctx = CatalogContext::new(pool.clone(), tokens.clone());
    let cable = catalog::create(
        &ctx,
        &manager_session,
        NewProduct {
            name: "Anker Type-C Cable".to_owned(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(20_000), // 200 EGP
            category: None,
        },
    )
    .await
    .expect("create cable");
    let cable_id = cable.id.as_str().to_string();

    let charger = catalog::create(
        &ctx,
        &manager_session,
        NewProduct {
            name: "Samsung 25W Charger".to_owned(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(35_000), // 350 EGP
            category: None,
        },
    )
    .await
    .expect("create charger");
    let charger_id = charger.id.as_str().to_string();

    inventory::receive(
        &pool,
        tokens.as_ref(),
        &cable_id,
        10,
        12_000, // 120 EGP cost
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive cable stock");

    inventory::receive(
        &pool,
        tokens.as_ref(),
        &charger_id,
        10,
        22_000, // 220 EGP cost
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive charger stock");

    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("login as seller");

    (pool, tokens, manager_uid, seller_uid, cable_id, charger_id)
}

#[tokio::test]
async fn partial_return_requires_owner_pin_and_restores_intact_stock_at_original_cost() {
    let (pool, tokens, manager_uid, _seller_uid, cable_id, _charger_id) =
        setup_shop_for_returns().await;

    shift::open_shift(&pool, tokens.as_ref(), 100_000)
        .await
        .expect("open shift");

    let sale_lines = [SaleLineWithUnitInput {
        product_id: cable_id.clone(),
        quantity: 3,
        warranty_start: None,
        warranty_end: None,
        imei: None,
    }];
    let sale = sales::record_sale_with_discounts(
        &pool,
        tokens.as_ref(),
        &sale_lines,
        Some(60_000),
        None,
        None,
        0,
        &[0],
    )
    .await
    .expect("record sale of 3 cables");

    let info = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.reference)
        .await
        .expect("inspect sale");
    assert_eq!(info.lines.len(), 1);
    assert_eq!(info.lines[0].remaining_qty, 3);
    // Seller must not see wholesale cost in inspection!
    assert_eq!(info.lines[0].unit_cost_minor, None);
    let line_id = info.lines[0].line_id.clone();

    // Without owner PIN approval, return is refused with OwnerApprovalRequired.
    let err = sales::record_sale_return(
        &pool,
        tokens.as_ref(),
        &sale.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: line_id.clone(),
            quantity: 1,
            condition: "intact".to_owned(),
        }],
        "رغبة العميل",
        None,
    )
    .await
    .expect_err("must require owner approval");
    assert!(matches!(
        err,
        SaleServiceError::Identity(DomainError::OwnerApprovalRequired)
    ));

    // Grant owner PIN approval and return 1 intact cable.
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id))
        .await
        .expect("owner approves return");

    let ret1 = sales::record_sale_return(
        &pool,
        tokens.as_ref(),
        &sale.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: line_id.clone(),
            quantity: 1,
            condition: "intact".to_owned(),
        }],
        "رغبة العميل",
        None,
    )
    .await
    .expect("record partial return of 1 cable");

    assert_eq!(ret1.refund_minor, 20_000);
    assert_eq!(ret1.cost_returned_minor, 12_000);
    assert_eq!(ret1.damaged_cost_minor, 0);
    // Return count must be separate from refunded money, including zero-refund
    // events; consumers must not infer event presence from the monetary sum.
    let history = sales::list_sales_history(&pool, tokens.as_ref(), None)
        .await
        .expect("history after return");
    let returned = history.iter().find(|row| row.sale_id == sale.sale_id).unwrap();
    assert_eq!(returned.return_count, 1);
    assert_eq!(returned.already_refunded_minor, ret1.refund_minor);

    // Check stock position: 10 received - 3 sold + 1 returned intact = 8 in stock @ 96,000 minor.
    let mut conn = pool.acquire().await.expect("conn");
    let pos = stock_repo::find_position(&mut conn, &cable_id)
        .await
        .expect("find pos")
        .expect("pos exists");
    assert_eq!(pos.quantity, 8);
    assert_eq!(pos.total_cost_minor, Some(96_000));
    let sum_delta = sales_repo::sum_quantity_delta(&mut conn, &cable_id)
        .await
        .expect("sum delta");
    assert_eq!(sum_delta, 8);
    drop(conn);

    // Check shift drawer cash: 1,000 opening + 600 sale - 200 refund = 1,400 EGP (140_000 minor).
    let shift_summary = shift::current_shift_summary(&pool, tokens.as_ref())
        .await
        .expect("shift summary");
    let open = shift_summary.open_shift.expect("open shift");
    assert_eq!(open.totals.cash_sales_minor, 40_000);
    // Seller session: expected cash is owner-only and redacted in the payload.
    assert_eq!(open.totals.expected_cash_minor, 0);
}

#[tokio::test]
async fn damaged_return_routes_to_damaged_stock_and_does_not_restore_sellable_stock() {
    let (pool, tokens, manager_uid, _seller_uid, cable_id, _charger_id) =
        setup_shop_for_returns().await;

    let sale_lines = [SaleLineWithUnitInput {
        product_id: cable_id.clone(),
        quantity: 2,
        warranty_start: None,
        warranty_end: None,
        imei: None,
    }];
    let sale = sales::record_sale_with_discounts(
        &pool,
        tokens.as_ref(),
        &sale_lines,
        Some(40_000),
        None,
        None,
        0,
        &[0],
    )
    .await
    .expect("record sale of 2 cables");

    let info = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id)
        .await
        .expect("inspect sale");
    let line_id = info.lines[0].line_id.clone();

    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id))
        .await
        .expect("owner approves damaged return");

    let ret = sales::record_sale_return(
        &pool,
        tokens.as_ref(),
        &sale.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: line_id.clone(),
            quantity: 1,
            condition: "damaged".to_owned(),
        }],
        "سلك مقطوع - عيب صناعة",
        None,
    )
    .await
    .expect("record damaged return");

    assert_eq!(ret.refund_minor, 20_000);
    assert_eq!(ret.cost_returned_minor, 0);
    assert_eq!(ret.damaged_cost_minor, 12_000);

    // Sellable stock must remain at 8 (10 received - 2 sold; damaged item does NOT return to stock_levels).
    let mut conn = pool.acquire().await.expect("conn");
    let pos = stock_repo::find_position(&mut conn, &cable_id)
        .await
        .expect("find pos")
        .expect("pos exists");
    assert_eq!(pos.quantity, 8);
    assert_eq!(pos.total_cost_minor, Some(96_000));
    drop(conn);

    // Seller calling list_damaged_stock sees quantity & reason, but cost is masked to 0.
    let seller_damaged = sales::list_damaged_stock(&pool, tokens.as_ref(), None)
        .await
        .expect("seller list damaged");
    assert_eq!(seller_damaged.len(), 1);
    assert_eq!(seller_damaged[0].quantity, 1);
    assert_eq!(seller_damaged[0].total_cost_minor, 0);

    // Owner sees actual original cost in damaged_stock.
    auth::login(&pool, tokens.as_ref(), manager_uid, PASSWORD)
        .await
        .expect("login as manager");
    let owner_damaged = sales::list_damaged_stock(&pool, tokens.as_ref(), None)
        .await
        .expect("owner list damaged");
    assert_eq!(owner_damaged.len(), 1);
    assert_eq!(owner_damaged[0].total_cost_minor, 12_000);
}

#[tokio::test]
async fn exchange_executes_return_and_replacement_sale_in_one_atomic_operation() {
    let (pool, tokens, manager_uid, _seller_uid, cable_id, charger_id) =
        setup_shop_for_returns().await;

    let sale_lines = [SaleLineWithUnitInput {
        product_id: cable_id.clone(),
        quantity: 1,
        warranty_start: None,
        warranty_end: None,
        imei: None,
    }];
    let sale = sales::record_sale_with_discounts(
        &pool,
        tokens.as_ref(),
        &sale_lines,
        Some(20_000),
        None,
        None,
        0,
        &[0],
    )
    .await
    .expect("record sale of 1 cable");

    let info = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id)
        .await
        .expect("inspect sale");
    let line_id = info.lines[0].line_id.clone();

    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(&sale.sale_id))
        .await
        .expect("owner approves exchange");

    let new_lines = [SaleLineWithUnitInput {
        product_id: charger_id.clone(),
        quantity: 1,
        warranty_start: None,
        warranty_end: None,
        imei: None,
    }];
    let exchange = sales::record_sale_exchange(
        &pool,
        tokens.as_ref(),
        &sale.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: line_id,
            quantity: 1,
            condition: "intact".to_owned(),
        }],
        "استبدال بشاحن 25W",
        None,
        &new_lines,
        &[0],
        0,
        Some(&[SalePaymentInput {
            method: "cash".to_owned(),
            amount_minor: 35_000,
            reference: None,
            wallet_id: None,
        }]),
        None,
    )
    .await
    .expect("record exchange");

    assert_eq!(exchange.return_outcome.refund_minor, 20_000);
    assert_eq!(exchange.sale_outcome.total_minor, 35_000);
    // Customer pays 150 EGP difference (350 - 200).
    assert_eq!(exchange.net_difference_minor, 15_000);

    // Cable stock restored to 10; Charger stock reduced to 9.
    let mut conn = pool.acquire().await.expect("conn");
    let cable_pos = stock_repo::find_position(&mut conn, &cable_id)
        .await
        .expect("cable pos")
        .expect("exists");
    let charger_pos = stock_repo::find_position(&mut conn, &charger_id)
        .await
        .expect("charger pos")
        .expect("exists");
    assert_eq!(cable_pos.quantity, 10);
    assert_eq!(charger_pos.quantity, 9);
}

#[tokio::test]
async fn sales_history_filters_seller_to_own_sales_without_cost_and_shows_all_to_manager() {
    let (pool, tokens, manager_uid, seller_uid, cable_id, charger_id) =
        setup_shop_for_returns().await;

    // 1. Seller Youssef records a sale of 2 cables (400 EGP sale, 240 EGP cost, 160 EGP profit).
    let seller_lines = [SaleLineWithUnitInput {
        product_id: cable_id.clone(),
        quantity: 2,
        warranty_start: None,
        warranty_end: None,
        imei: None,
    }];
    let seller_sale = sales::record_sale_with_discounts(
        &pool,
        tokens.as_ref(),
        &seller_lines,
        Some(40_000),
        None,
        None,
        0,
        &[0],
    )
    .await
    .expect("seller records cable sale");

    // 2. Manager Peter logs in and records a sale of 1 charger (350 EGP sale, 220 EGP cost, 130 EGP profit).
    auth::login(&pool, tokens.as_ref(), manager_uid, PASSWORD)
        .await
        .expect("login as manager");
    let manager_lines = [SaleLineWithUnitInput {
        product_id: charger_id.clone(),
        quantity: 1,
        warranty_start: None,
        warranty_end: None,
        imei: None,
    }];
    let manager_sale = sales::record_sale_with_discounts(
        &pool,
        tokens.as_ref(),
        &manager_lines,
        Some(35_000),
        None,
        None,
        0,
        &[0],
    )
    .await
    .expect("manager records charger sale");

    // 3. Manager sees both sales with full cost and profit.
    let manager_history = sales::list_sales_history(&pool, tokens.as_ref(), None)
        .await
        .expect("manager list_sales_history");
    assert_eq!(manager_history.len(), 2);

    let m_seller_row = manager_history
        .iter()
        .find(|r| r.sale_id == seller_sale.sale_id)
        .expect("seller sale in manager history");
    assert_eq!(m_seller_row.seller_name, "Youssef");
    assert_eq!(m_seller_row.total_minor, 40_000);
    assert_eq!(m_seller_row.return_count, 0);
    assert_eq!(m_seller_row.cost_total_minor, Some(24_000));
    assert_eq!(m_seller_row.profit_minor, Some(16_000));
    assert_eq!(m_seller_row.lines[0].line_cost_minor, Some(24_000));
    assert_eq!(m_seller_row.lines[0].line_profit_minor, Some(16_000));

    let m_manager_row = manager_history
        .iter()
        .find(|r| r.sale_id == manager_sale.sale_id)
        .expect("manager sale in manager history");
    assert_eq!(m_manager_row.seller_name, "Peter");
    assert_eq!(m_manager_row.total_minor, 35_000);
    assert_eq!(m_manager_row.cost_total_minor, Some(22_000));
    assert_eq!(m_manager_row.profit_minor, Some(13_000));

    // 4. Seller logs back in: sees ONLY their own sale, with cost and profit redacted (`None`).
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("login as seller");
    let seller_history = sales::list_sales_history(&pool, tokens.as_ref(), None)
        .await
        .expect("seller list_sales_history");
    assert_eq!(seller_history.len(), 1);
    let s_row = &seller_history[0];
    assert_eq!(s_row.sale_id, seller_sale.sale_id);
    assert_eq!(s_row.sold_by, seller_uid.as_str());
    assert_eq!(s_row.total_minor, 40_000);
    assert_eq!(s_row.cost_total_minor, None);
    assert_eq!(s_row.profit_minor, None);
    assert_eq!(s_row.lines[0].unit_cost_minor, None);
    assert_eq!(s_row.lines[0].line_cost_minor, None);
    assert_eq!(s_row.lines[0].line_profit_minor, None);
}

/// Raw event aggregation preserves sale and reversal periods without joining a
/// many-return sale into the sales sum. It is not a full profit report.
#[tokio::test]
async fn financial_event_totals_include_over_5000_sales_without_multiplying_returns() {
    let (pool, _) = fresh().await;
    let created = bootstrap::create_first_manager(&pool, "Fixture", PASSWORD)
        .await
        .expect("manager");
    let actor = created.user_id.as_str();
    let mut conn = pool.acquire().await.expect("connection");
    for i in 0..5002 {
        let id = format!("fixture-sale-{i}");
        sqlx::query("INSERT INTO sales (id, reference, occurred_at, sold_by, kind, total_minor, cost_total_minor) VALUES (?1, ?1, 100, ?2, 'sale', 10000, 6000)")
            .bind(&id).bind(&actor).execute(&mut *conn).await.expect("fixture sale");
    }
    for (id, amount, cost) in [("fixture-return-1", 1000_i64, 600_i64), ("fixture-return-0", 0_i64, 0_i64)] {
        sqlx::query("INSERT INTO sales (id, reference, occurred_at, sold_by, kind, reverses_sale_id, total_minor, cost_total_minor) VALUES (?1, ?1, 200, ?2, 'reversal', 'fixture-sale-0', ?3, ?4)")
            .bind(id).bind(&actor).bind(amount).bind(cost).execute(&mut *conn).await.expect("return document");
        sqlx::query("INSERT INTO sale_returns (id, original_sale_id, return_sale_id, refund_minor, cost_returned_minor, damaged_cost_minor, reason, actor_id, approved_by, occurred_at) VALUES (?1, 'fixture-sale-0', ?1, ?2, ?3, 0, 'fixture', ?4, ?4, 200)")
            .bind(id).bind(amount).bind(cost).bind(&actor).execute(&mut *conn).await.expect("return event");
    }
    let first = sales_repo::financial_event_totals(&mut conn, 0, 150).await.expect("first period");
    assert_eq!((first.sale_count, first.sale_total_minor, first.sale_cost_minor), (5002, 50_020_000, 30_012_000));
    assert_eq!(first.return_count, 0);
    let second = sales_repo::financial_event_totals(&mut conn, 150, 250).await.expect("second period");
    assert_eq!((second.return_count, second.refund_minor, second.intact_cost_minor), (2, 1000, 600));
    assert_eq!(second.sale_count, 0);
    let detail_rows = sales_repo::financial_event_details(&mut conn, 0, 250)
        .await.expect("event-date details");
    let document_rows = detail_rows.iter().filter(|row| row.detail_kind == "document").collect::<Vec<_>>();
    assert_eq!(document_rows.iter().filter(|row| row.event_kind == "sale").count(), 5002);
    assert_eq!(document_rows.iter().filter(|row| row.event_kind == "return").count(), 2);
    assert_eq!(document_rows.iter().filter(|row| row.event_kind == "cancellation").count(), 0);
    assert_eq!(document_rows.iter().filter(|row| row.event_kind == "sale").map(|row| row.amount_minor.unwrap()).sum::<i64>(), 50_020_000);
    assert_eq!(document_rows.iter().filter(|row| row.event_kind == "return").map(|row| row.amount_minor.unwrap()).sum::<i64>(), 1000);
}

#[tokio::test]
async fn event_reporting_requires_manager_and_valid_period() {
    let (pool, tokens, manager, seller, _, _) = setup_shop_for_returns().await;
    // setup_shop_for_returns leaves the seller signed in.
    let denied = sales::financial_event_totals(&pool, tokens.as_ref(), 0, 1).await
        .expect_err("seller cannot inspect shop-wide costs");
    assert_eq!(denied.code(), "PERMISSION_DENIED");
    let denied_details = sales::financial_event_details(&pool, tokens.as_ref(), 0, 1).await
        .expect_err("seller cannot inspect shop-wide event details");
    assert_eq!(denied_details.code(), "PERMISSION_DENIED");
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager login");
    let invalid = sales::financial_event_totals(&pool, tokens.as_ref(), 1, 1).await
        .expect_err("empty period is invalid");
    assert_eq!(invalid.code(), "SALES_REPORT_PERIOD_INVALID");
    let empty = sales::financial_event_totals(&pool, tokens.as_ref(), 0, 1).await
        .expect("manager can read valid period");
    assert_eq!((empty.sale_count, empty.return_count, empty.cancellation_count), (0, 0, 0));
    let empty_details = sales::financial_event_details(&pool, tokens.as_ref(), 0, 1).await
        .expect("manager can read valid event details");
    assert!(empty_details.is_empty());
    let _ = seller;
}

#[tokio::test]
async fn repeated_returns_allocate_each_original_payment_even_with_same_method_wallets() {
    let (pool, tokens, manager, _, product, _) = setup_shop_for_returns().await;
    sqlx::query("INSERT INTO wallets(id,name,pay_method,created_at) VALUES('vf-second','Second VF','vf',0)")
        .execute(&pool).await.expect("second wallet");
    let lines = [SaleLineWithUnitInput { product_id: product, quantity: 3, warranty_start: None, warranty_end: None, imei: None }];
    let pay = [
        SalePaymentInput { method: "vf".into(), amount_minor: 10_000, reference: None, wallet_id: Some("vf".into()) },
        SalePaymentInput { method: "vf".into(), amount_minor: 30_000, reference: None, wallet_id: Some("vf-second".into()) },
        SalePaymentInput { method: "cash".into(), amount_minor: 20_000, reference: None, wallet_id: None },
    ];
    let sale = sales::record_sale_with_discounts(&pool, tokens.as_ref(), &lines, Some(60_000), Some(&pay), None, 0, &[0]).await.expect("split sale");
    let info = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.expect("inspect");
    let line = info.lines[0].line_id.clone();
    for _ in 0..3 {
        approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id)).await.expect("approve");
        sales::record_sale_return(&pool, tokens.as_ref(), &sale.sale_id, &[SaleReturnLineInput {
            sale_line_id: line.clone(), quantity: 1, condition: "intact".into(),
        }], "fixture", None).await.expect("return");
    }
    let sums: Vec<(String, Option<String>, i64)> = sqlx::query_as(
        "SELECT op.method,op.wallet_id,SUM(a.amount_minor) FROM refund_payment_allocations a JOIN sale_payments op ON op.id=a.original_payment_id WHERE op.sale_id=?1 GROUP BY op.id ORDER BY op.payment_no"
    ).bind(&sale.sale_id).fetch_all(&pool).await.expect("allocation totals");
    assert_eq!(sums, vec![("vf".into(), Some("vf".into()), 10_000), ("vf".into(), Some("vf-second".into()), 30_000), ("cash".into(), None, 20_000)]);
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id)).await.expect("approve");
    let duplicate = sales::record_sale_return(&pool, tokens.as_ref(), &sale.sale_id, &[SaleReturnLineInput {
        sale_line_id: line, quantity: 1, condition: "intact".into(),
    }], "duplicate", None).await.expect_err("cannot return more than sold");
    assert_eq!(duplicate.code(), "SALE_RETURN_QUANTITY_EXCEEDS_REMAINING");
}

#[tokio::test]
async fn unlinked_legacy_refund_is_not_attributed_to_an_original_payment() {
    let (pool, tokens, _, _, product, _) = setup_shop_for_returns().await;
    let lines = [SaleLineWithUnitInput { product_id: product, quantity: 1, warranty_start: None, warranty_end: None, imei: None }];
    let sale = sales::record_sale_with_discounts(&pool, tokens.as_ref(), &lines, Some(20_000), None, None, 0, &[0]).await.expect("sale");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,total_minor,cost_total_minor) SELECT 'legacy-reversal','legacy-reversal',occurred_at,sold_by,'reversal',id,1000,0 FROM sales WHERE id=?1")
        .bind(&sale.sale_id).execute(&pool).await.expect("legacy reversal");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at) VALUES('legacy-payment','legacy-reversal',1,'cash',1000,1)")
        .execute(&pool).await.expect("legacy payment");
    let error = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.expect_err("unknown historical allocation must fail closed");
    assert_eq!(error.code(), "SALE_REFUND_SOURCE_UNVERIFIABLE");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM refund_payment_allocations").fetch_one(&pool).await.expect("links");
    assert_eq!(count, 0, "never manufacture historical links");
}

/// Two independent writers compete for the same original payment. This is a
/// database-level concurrency guard; it does not claim to exercise two POS
/// sessions or the owner-approval flow.
#[tokio::test]
async fn concurrent_allocation_writers_cannot_refund_one_payment_twice() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pool = mobile_shop_system_lib::data::db::open(&dir.path().join("concurrent.db")).await.expect("database");
    sqlx::query("INSERT INTO users(id,display_name,role,verifier,created_at,updated_at) VALUES('u','Fixture','manager','fixture',0,0)").execute(&pool).await.expect("user");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,total_minor,cost_total_minor) VALUES('s','s',1,'u','sale',NULL,100,0),('r1','r1',2,'u','reversal','s',100,0),('r2','r2',2,'u','reversal','s',100,0)").execute(&pool).await.expect("documents");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at) VALUES('p','s',1,'cash',100,1),('p1','r1',1,'cash',100,2),('p2','r2',1,'cash',100,2)").execute(&pool).await.expect("payments");
    async fn allocate(pool: &SqlitePool, refund: &str) -> Result<(), sqlx::Error> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("INSERT INTO refund_payment_allocations(reversal_payment_id,original_payment_id,amount_minor) VALUES(?1,'p',100)")
            .bind(refund).execute(&mut *tx).await?;
        tx.commit().await
    }
    let (a, b) = tokio::join!(allocate(&pool, "p1"), allocate(&pool, "p2"));
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1, "only one writer may consume the original payment");
    let (count, total): (i64, i64) = sqlx::query_as("SELECT COUNT(*),COALESCE(SUM(amount_minor),0) FROM refund_payment_allocations WHERE original_payment_id='p'")
        .fetch_one(&pool).await.expect("allocation totals");
    assert_eq!((count, total), (1, 100));
}

#[tokio::test]
async fn refund_retains_original_wallet_after_its_payment_method_changes() {
    let (pool, tokens, manager, _, product, _) = setup_shop_for_returns().await;
    let lines = [SaleLineWithUnitInput { product_id: product, quantity: 1, warranty_start: None, warranty_end: None, imei: None }];
    let payments = [SalePaymentInput { method: "vf".into(), amount_minor: 20_000, reference: None, wallet_id: Some("vf".into()) }];
    let sale = sales::record_sale_with_discounts(&pool, tokens.as_ref(), &lines, Some(20_000), Some(&payments), None, 0, &[0]).await.expect("sale");
    let line = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.expect("inspect").lines[0].line_id.clone();
    sqlx::query("UPDATE wallets SET pay_method=NULL WHERE id='vf'").execute(&pool).await.expect("wallet no longer receives new vf sales");
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id)).await.expect("approve");
    let returned = sales::record_sale_return(&pool, tokens.as_ref(), &sale.sale_id, &[SaleReturnLineInput { sale_line_id: line, quantity: 1, condition: "intact".into() }], "fixture", None).await.expect("refund retains original wallet");
    let wallet: Option<String> = sqlx::query_scalar("SELECT wallet_id FROM sale_payments WHERE sale_id=?1").bind(&returned.return_sale_id).fetch_one(&pool).await.expect("refund wallet");
    assert_eq!(wallet.as_deref(), Some("vf"));
}

#[tokio::test]
async fn historical_wallet_id_without_provenance_cannot_fund_return_or_cancel() {
    let (pool, tokens, manager, seller, product, _) = setup_shop_for_returns().await;
    let lines = [SaleLineWithUnitInput { product_id: product, quantity: 1, warranty_start: None, warranty_end: None, imei: None }];
    let payment = [SalePaymentInput { method: "vf".into(), amount_minor: 20_000, reference: None, wallet_id: Some("vf".into()) }];
    let sale = sales::record_sale_with_discounts(&pool, tokens.as_ref(), &lines, Some(20_000), Some(&payment), None, 0, &[0]).await.expect("new sale");
    let line = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.expect("inspect").lines[0].line_id.clone();
    // Simulate pre-0043 history, where wallet_id could have been backfilled.
    sqlx::query("DROP TRIGGER sale_wallet_provenance_no_delete").execute(&pool).await.expect("fixture only");
    sqlx::query("DELETE FROM sale_wallet_provenance").execute(&pool).await.expect("fixture only");
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager login");
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id)).await.expect("approve");
    let err = sales::record_sale_return(&pool, tokens.as_ref(), &sale.sale_id, &[SaleReturnLineInput { sale_line_id: line.clone(), quantity: 1, condition: "intact".into() }], "unknown wallet", None).await.expect_err("do not guess refund wallet");
    assert_eq!(err.code(), "SALE_REFUND_SOURCE_UNVERIFIABLE");
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(&sale.sale_id)).await.expect("approve cancel");
    let err = sales::cancel_sale(&pool, tokens.as_ref(), &sale.sale_id, "unknown wallet").await.expect_err("do not guess cancellation wallet");
    assert_eq!(err.code(), "SALE_REFUND_SOURCE_UNVERIFIABLE");
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sales WHERE reverses_sale_id=?1").bind(&sale.sale_id).fetch_one(&pool).await.expect("reversals");
    assert_eq!(n, 0, "both failures roll back the reversal");
    let cases = sales::wallet_review_cases(&pool, tokens.as_ref(), &sale.sale_id).await.expect("manager review cases");
    assert_eq!(cases.len(), 1);
    let pid = &cases[0].payment_id;
    assert!(sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "confirm", "", "evidence", "invalid").await.is_err());
    assert!(sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "missing-wallet", "confirm", "reason", "evidence", "wrong-wallet").await.is_err());
    auth::login(&pool, tokens.as_ref(), seller, PASSWORD).await.expect("seller login");
    assert_eq!(sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "confirm", "reason", "statement", "seller").await.expect_err("seller denied").code(), "PERMISSION_DENIED");
    assert_eq!(sales::wallet_review_history(&pool, tokens.as_ref(), pid).await.expect_err("seller cannot read evidence").code(), "PERMISSION_DENIED");
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager login");
    sqlx::raw_sql("CREATE TRIGGER fail_review_audit BEFORE INSERT ON audit_events WHEN NEW.event_type='sale_wallet_reviewed' BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;").execute(&pool).await.expect("inject audit failure");
    assert!(sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "confirm", "bank statement", "statement reference 123", "failed").await.is_err());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sale_wallet_reviews").fetch_one(&pool).await.expect("review count");
    assert_eq!(n, 0, "audit failure rolls back review");
    sqlx::query("DROP TRIGGER fail_review_audit").execute(&pool).await.expect("remove failure");
    sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "confirm", "bank statement", "statement reference 123", "request-a").await.expect("confirm");
    sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "confirm", "bank statement", "statement reference 123", "request-a").await.expect("identical retry");
    assert!(sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "confirm", "changed", "statement reference 123", "request-a").await.is_err());
    let review_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sale_wallet_reviews").fetch_one(&pool).await.expect("reviews");
    assert_eq!(review_count, 1);
    sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "revoke", "wrong statement", "reference corrected", "request-b").await.expect("revoke");
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(&sale.sale_id)).await.expect("approve cancellation");
    assert_eq!(sales::cancel_sale(&pool, tokens.as_ref(), &sale.sale_id, "not yet proven").await.expect_err("revoked is unresolved").code(), "SALE_REFUND_SOURCE_UNVERIFIABLE");
    sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "confirm", "reviewed again", "statement reference 456", "request-c").await.expect("confirm again");
    let history = sales::wallet_review_history(&pool, tokens.as_ref(), pid).await.expect("review history");
    assert_eq!(history.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(), vec!["confirm", "revoke", "confirm"]);
    assert_eq!(history.iter().map(|e| (e.previous_wallet_id.as_deref(), e.resulting_wallet_id.as_deref())).collect::<Vec<_>>(), vec![(None, Some("vf")), (Some("vf"), None), (None, Some("vf"))]);
    assert!(history.iter().all(|e| e.recorded_wallet_id.as_deref() == Some("vf")));
    let original: Option<String> = sqlx::query_scalar("SELECT wallet_id FROM sale_payments WHERE id=?1").bind(pid).fetch_one(&pool).await.expect("original payment");
    assert_eq!(original.as_deref(), Some("vf"));
    let reversed = sales::cancel_sale(&pool, tokens.as_ref(), &sale.sale_id, "cancel with reviewed source").await.expect("cancel");
    let wallet: Option<String> = sqlx::query_scalar("SELECT wallet_id FROM sale_payments WHERE sale_id=?1").bind(reversed.sale_id).fetch_one(&pool).await.expect("refund wallet");
    assert_eq!(wallet.as_deref(), Some("vf"));
    assert!(sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "vf", "revoke", "reason", "evidence", "request-d").await.is_err(), "used attribution cannot be silently undone");
}

#[tokio::test]
async fn electronic_sale_rejects_missing_wallet_without_writes() {
    let (pool, tokens, _, _, product, _) = setup_shop_for_returns().await;
    let lines = [SaleLineWithUnitInput { product_id: product, quantity: 1, warranty_start: None, warranty_end: None, imei: None }];
    let payment = [SalePaymentInput { method: "vf".into(), amount_minor: 20_000, reference: None, wallet_id: None }];
    let error = sales::record_sale_with_discounts(&pool, tokens.as_ref(), &lines, Some(20_000), Some(&payment), None, 0, &[0]).await.expect_err("wallet must be selected");
    assert_eq!(error.code(), "SALE_PAYMENT_WALLET_INVALID");
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sales").fetch_one(&pool).await.expect("sales");
    assert_eq!(n, 0);
}

#[tokio::test]
async fn reviewed_wallet_can_differ_from_legacy_value_without_rewriting_original() {
    let (pool, tokens, manager, _, product, _) = setup_shop_for_returns().await;
    let lines = [SaleLineWithUnitInput { product_id: product, quantity: 1, warranty_start: None, warranty_end: None, imei: None }];
    let payment = [SalePaymentInput { method: "vf".into(), amount_minor: 20_000, reference: None, wallet_id: Some("vf".into()) }];
    let sale = sales::record_sale_with_discounts(&pool, tokens.as_ref(), &lines, Some(20_000), Some(&payment), None, 0, &[0]).await.expect("sale");
    let line = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.expect("inspect").lines[0].line_id.clone();
    // Simulate old unproven data without modifying the original sale payment.
    sqlx::query("DROP TRIGGER sale_wallet_provenance_no_delete").execute(&pool).await.expect("fixture");
    sqlx::query("DELETE FROM sale_wallet_provenance").execute(&pool).await.expect("fixture");
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager");
    let cases = sales::wallet_review_cases(&pool, tokens.as_ref(), &sale.sale_id).await.expect("cases");
    let pid = &cases[0].payment_id;
    // The current method on ip differs; an independently evidenced historical
    // destination must not be rewritten or rejected by today's wallet settings.
    sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "ip", "confirm", "verified statement", "bank statement ref 456", "different-wallet").await.expect("review");
    let raw: Option<String> = sqlx::query_scalar("SELECT wallet_id FROM sale_payments WHERE id=?1").bind(pid).fetch_one(&pool).await.expect("original");
    assert_eq!(raw.as_deref(), Some("vf"));
    let effective: Option<String> = sqlx::query_scalar("SELECT wallet_id FROM sale_effective_wallet_attribution WHERE payment_id=?1").bind(pid).fetch_one(&pool).await.expect("effective");
    assert_eq!(effective.as_deref(), Some("ip"));
    // Both lifetime and period views move the original event, not the review date.
    let event_time: i64 = sqlx::query_scalar("SELECT occurred_at FROM sales WHERE id=?1").bind(&sale.sale_id).fetch_one(&pool).await.expect("sale time");
    let mut conn = pool.acquire().await.expect("connection");
    let vf = mobile_shop_system_lib::data::repositories::wallet::find_wallet_by_id(&mut conn, "vf").await.expect("wallet").expect("vf");
    let ip = mobile_shop_system_lib::data::repositories::wallet::find_wallet_by_id(&mut conn, "ip").await.expect("wallet").expect("ip");
    let vf_period = mobile_shop_system_lib::data::repositories::wallet::compute_wallet_period_stats(&mut conn, &vf, event_time, event_time).await.expect("vf stats");
    let ip_period = mobile_shop_system_lib::data::repositories::wallet::compute_wallet_period_stats(&mut conn, &ip, event_time, event_time).await.expect("ip stats");
    assert_eq!((vf_period.sales_in_minor, ip_period.sales_in_minor), (0, 20_000));
    let vf_balance = mobile_shop_system_lib::data::repositories::wallet::compute_wallet_balance_minor(&mut conn, &vf).await.expect("vf balance");
    let ip_balance = mobile_shop_system_lib::data::repositories::wallet::compute_wallet_balance_minor(&mut conn, &ip).await.expect("ip balance");
    assert_eq!(vf_balance, vf.opening_balance_minor);
    assert_eq!(ip_balance, ip.opening_balance_minor + 20_000);
    drop(conn);
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id)).await.expect("approve");
    let returned = sales::record_sale_return(&pool, tokens.as_ref(), &sale.sale_id, &[SaleReturnLineInput { sale_line_id: line, quantity: 1, condition: "intact".into() }], "refund", None).await.expect("return against reviewed wallet");
    let wallet: Option<String> = sqlx::query_scalar("SELECT wallet_id FROM sale_payments WHERE sale_id=?1").bind(returned.return_sale_id).fetch_one(&pool).await.expect("refund wallet");
    assert_eq!(wallet.as_deref(), Some("ip"));
    let links: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM refund_payment_allocations WHERE original_payment_id=?1").bind(pid).fetch_one(&pool).await.expect("links");
    assert_eq!(links, 1);
    assert!(sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "ip", "revoke", "change", "evidence", "after-use").await.is_err());
}

#[tokio::test]
async fn reviewed_missing_historical_wallet_can_be_cancelled_without_rewriting_source() {
    let (pool, tokens, manager, _, product, _) = setup_shop_for_returns().await;
    let lines = [SaleLineWithUnitInput { product_id: product, quantity: 1, warranty_start: None, warranty_end: None, imei: None }];
    let payment = [SalePaymentInput { method: "vf".into(), amount_minor: 20_000, reference: None, wallet_id: Some("vf".into()) }];
    let sale = sales::record_sale_with_discounts(&pool, tokens.as_ref(), &lines, Some(20_000), Some(&payment), None, 0, &[0]).await.expect("sale");
    // This test-only fixture emulates an old payment with no wallet id.
    sqlx::query("DROP TRIGGER sale_wallet_provenance_no_delete").execute(&pool).await.expect("fixture");
    sqlx::query("DELETE FROM sale_wallet_provenance").execute(&pool).await.expect("fixture");
    sqlx::query("DROP TRIGGER sale_payments_no_update").execute(&pool).await.expect("fixture");
    sqlx::query("UPDATE sale_payments SET wallet_id=NULL WHERE sale_id=?1").bind(&sale.sale_id).execute(&pool).await.expect("fixture");
    // Restore the 0069 guard: recorded columns immutable, effective wallet may move.
    sqlx::query("CREATE TRIGGER sale_payments_no_update BEFORE UPDATE ON sale_payments WHEN NEW.id IS NOT OLD.id OR NEW.sale_id IS NOT OLD.sale_id OR NEW.payment_no IS NOT OLD.payment_no OR NEW.method IS NOT OLD.method OR NEW.amount_minor IS NOT OLD.amount_minor OR NEW.reference IS NOT OLD.reference OR NEW.occurred_at IS NOT OLD.occurred_at OR NEW.wallet_id IS NOT OLD.wallet_id BEGIN SELECT RAISE(ABORT, 'sale_payments is append-only'); END;").execute(&pool).await.expect("restore trigger");
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager");
    let cases = sales::wallet_review_cases(&pool, tokens.as_ref(), &sale.sale_id).await.expect("cases");
    assert!(cases[0].recorded_wallet_id.is_none());
    let pid = &cases[0].payment_id;
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(&sale.sale_id)).await.expect("approve");
    assert_eq!(sales::cancel_sale(&pool, tokens.as_ref(), &sale.sale_id, "source unknown").await.expect_err("refused").code(), "SALE_REFUND_SOURCE_UNVERIFIABLE");
    sales::review_historical_wallet(&pool, tokens.as_ref(), pid, "ip", "confirm", "reviewed", "bank evidence", "missing-wallet-review").await.expect("review");
    let reversal = sales::cancel_sale(&pool, tokens.as_ref(), &sale.sale_id, "resolved source").await.expect("cancel");
    let original: Option<String> = sqlx::query_scalar("SELECT wallet_id FROM sale_payments WHERE id=?1").bind(pid).fetch_one(&pool).await.expect("original");
    assert!(original.is_none(), "the original source stays unknown in the original row");
    let refund: Option<String> = sqlx::query_scalar("SELECT wallet_id FROM sale_payments WHERE sale_id=?1").bind(reversal.sale_id).fetch_one(&pool).await.expect("refund");
    assert_eq!(refund.as_deref(), Some("ip"));
}

#[tokio::test]
async fn simultaneous_conflicting_reviews_and_identical_retries_are_serialized() {
    let dir = tempfile::tempdir().expect("temp directory");
    let pool = mobile_shop_system_lib::data::db::open(&dir.path().join("reviews.db")).await.expect("file database");
    let tokens = InMemoryTokenStore::new();
    let manager = bootstrap::create_first_manager(&pool, "Owner", PASSWORD).await.expect("owner").user_id;
    auth::login(&pool, &tokens, manager, PASSWORD).await.expect("login");
    let mut conn = pool.acquire().await.expect("connection");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,cost_total_minor) VALUES('old','old',100,?1,'sale',100,0)").bind(manager.as_str()).execute(&mut *conn).await.expect("old sale");
    sqlx::query("DROP TRIGGER sale_wallet_provenance_on_insert").execute(&mut *conn).await.expect("fixture");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,wallet_id,amount_minor,occurred_at) VALUES('old-payment','old',1,'vf','vf',100,100)").execute(&mut *conn).await.expect("old payment");
    sqlx::query("CREATE TRIGGER sale_wallet_provenance_on_insert AFTER INSERT ON sale_payments WHEN NEW.wallet_id IS NOT NULL AND NEW.method IN ('vf','instapay') AND (SELECT kind FROM sales WHERE id=NEW.sale_id) = 'sale' BEGIN INSERT INTO sale_wallet_provenance(payment_id,wallet_id,kind) VALUES(NEW.id,NEW.wallet_id,'recorded_on_sale'); END;").execute(&mut *conn).await.expect("restore trigger");
    drop(conn);
    let (a, b) = tokio::join!(
        sales::review_historical_wallet(&pool, &tokens, "old-payment", "vf", "confirm", "reason", "evidence", "request-a"),
        sales::review_historical_wallet(&pool, &tokens, "old-payment", "ip", "confirm", "reason", "evidence", "request-b")
    );
    assert_ne!(a.is_ok(), b.is_ok(), "exactly one conflicting confirmation wins");
    let (wallet, request) = if a.is_ok() { ("vf", "request-a") } else { ("ip", "request-b") };
    let (retry_a, retry_b) = tokio::join!(
        sales::review_historical_wallet(&pool, &tokens, "old-payment", wallet, "confirm", "reason", "evidence", request),
        sales::review_historical_wallet(&pool, &tokens, "old-payment", wallet, "confirm", "reason", "evidence", request)
    );
    assert!(retry_a.is_ok() && retry_b.is_ok());
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sale_wallet_reviews WHERE payment_id='old-payment'").fetch_one(&pool).await.expect("count");
    assert_eq!(count, 1);
    assert!(sales::review_historical_wallet(&pool, &tokens, "old-payment", wallet, "confirm", "changed", "evidence", request).await.is_err());
}

#[tokio::test]
async fn historical_refund_repair_is_evidenced_bounded_and_preserves_payments() {
    let (pool, tokens, manager, seller, _, _) = setup_shop_for_returns().await;
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager");
    let mut conn = pool.acquire().await.expect("fixture");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,cost_total_minor) VALUES('old-sale','old-sale',1,?1,'sale',1000,0)").bind(manager.as_str()).execute(&mut *conn).await.expect("sale");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,total_minor,cost_total_minor) VALUES('old-return','old-return',2,?1,'reversal','old-sale',600,0)").bind(manager.as_str()).execute(&mut *conn).await.expect("return");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at) VALUES('original-a','old-sale',1,'cash',500,1),('original-b','old-sale',2,'cash',500,1),('old-refund','old-return',1,'cash',600,2)").execute(&mut *conn).await.expect("payments");
    sqlx::query("INSERT INTO refund_payment_allocations VALUES('old-refund','original-a',100)").execute(&mut *conn).await.expect("partial allocation");
    drop(conn);
    let before = sales::refund_repair_case(&pool, tokens.as_ref(), "old-sale").await.expect("inspect");
    assert!(before.unresolved);
    assert_eq!(before.payments.iter().find(|p| p.payment_id=="old-refund").expect("refund").allocated_minor, 100);
    assert!(sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-a", 500, "reason", "evidence", "too-much").await.is_err());
    assert!(sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-a", 200, "reason", "", "no-evidence").await.is_err());
    auth::login(&pool, tokens.as_ref(), seller, PASSWORD).await.expect("seller");
    assert_eq!(sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-a", 200, "reason", "evidence", "unauthorized").await.expect_err("seller denied").code(), "PERMISSION_DENIED");
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager");
    sqlx::query("CREATE TRIGGER fail_repair_audit BEFORE INSERT ON audit_events WHEN NEW.event_type='refund_allocation_repaired' BEGIN SELECT RAISE(ABORT,'fixture'); END;").execute(&pool).await.expect("fixture");
    assert!(sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-a", 200, "reason", "receipt", "rollback").await.is_err());
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM refund_allocation_repairs").fetch_one(&pool).await.expect("count");
    assert_eq!(count, 0);
    sqlx::query("DROP TRIGGER fail_repair_audit").execute(&pool).await.expect("fixture");
    sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-a", 200, "reason", "receipt", "r1").await.expect("partial");
    sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-a", 200, "reason", "receipt", "r1").await.expect("idempotent");
    assert!(sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-b", 200, "reason", "receipt", "r1").await.is_err());
    assert!(sales::refund_repair_case(&pool, tokens.as_ref(), "old-sale").await.expect("case").unresolved);
    sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-b", 300, "reason", "receipt two", "r2").await.expect("remainder");
    let after = sales::refund_repair_case(&pool, tokens.as_ref(), "old-sale").await.expect("case");
    assert!(!after.unresolved); assert_eq!(after.repairs.len(), 2);
    assert_eq!(after.payments.iter().find(|p| p.payment_id=="old-refund").expect("refund").allocated_minor, 600);
    assert!(sales::repair_refund_allocation(&pool, tokens.as_ref(), "old-refund", "original-b", 1, "reason", "receipt", "excess").await.is_err());
    assert!(sqlx::query("DELETE FROM refund_allocation_repairs").execute(&pool).await.is_err());
    let amount: i64 = sqlx::query_scalar("SELECT amount_minor FROM sale_payments WHERE id='old-refund'").fetch_one(&pool).await.expect("original refund");
    assert_eq!(amount, 600);
    let mut conn = pool.acquire().await.expect("conn");
    assert_eq!(sales_repo::allocated_refund_for_payment(&mut conn, "original-a").await.expect("used"), 300);
    assert_eq!(sales_repo::allocated_refund_for_payment(&mut conn, "original-b").await.expect("used"), 300);
}

#[tokio::test]
async fn evidenced_repair_unblocks_only_the_remaining_refund_capacity() {
    let (pool, tokens, manager, _, product, _) = setup_shop_for_returns().await;
    let lines = [SaleLineWithUnitInput { product_id: product, quantity: 2, warranty_start: None, warranty_end: None, imei: None }];
    let sale = sales::record_sale_with_discounts(&pool, tokens.as_ref(), &lines, Some(40_000), None, None, 0, &[0]).await.expect("sale");
    let line = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.expect("inspection").lines[0].line_id.clone();
    let input = [SaleReturnLineInput { sale_line_id: line.clone(), quantity: 1, condition: "intact".into() }];
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id)).await.expect("approve");
    let first = sales::record_sale_return(&pool, tokens.as_ref(), &sale.sale_id, &input, "first", None).await.expect("first return");
    let original: String = sqlx::query_scalar("SELECT id FROM sale_payments WHERE sale_id=?1").bind(&sale.sale_id).fetch_one(&pool).await.expect("original");
    let refund: String = sqlx::query_scalar("SELECT id FROM sale_payments WHERE sale_id=?1").bind(&first.return_sale_id).fetch_one(&pool).await.expect("refund");
    // Test-only emulation of a historical unlinked refund; never done in production.
    let mut conn = pool.acquire().await.expect("fixture");
    sqlx::query("DROP TRIGGER refund_allocations_no_delete").execute(&mut *conn).await.expect("fixture");
    sqlx::query("DELETE FROM refund_payment_allocations WHERE reversal_payment_id=?1").bind(&refund).execute(&mut *conn).await.expect("fixture");
    sqlx::query("CREATE TRIGGER refund_allocations_no_delete BEFORE DELETE ON refund_payment_allocations BEGIN SELECT RAISE(ABORT,'refund allocations are append-only'); END;").execute(&mut *conn).await.expect("restore trigger");
    drop(conn);
    assert!(sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.is_err());
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager");
    sales::repair_refund_allocation(&pool, tokens.as_ref(), &refund, &original, 10_000, "first part", "receipt", "part").await.expect("part");
    assert!(sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.is_err(), "partial evidence stays unresolved");
    sales::repair_refund_allocation(&pool, tokens.as_ref(), &refund, &original, 10_000, "second part", "receipt", "remaining").await.expect("rest");
    assert_eq!(sales::inspect_sale_for_return(&pool, tokens.as_ref(), &sale.sale_id).await.expect("resolved").payments[0].remaining_minor, 20_000);
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id)).await.expect("approve again");
    let second = sales::record_sale_return(&pool, tokens.as_ref(), &sale.sale_id, &input, "second", None).await.expect("remaining return");
    assert_eq!(second.refund_minor, 20_000);
    let allocated: i64 = sqlx::query_scalar("SELECT SUM(amount_minor) FROM refund_allocation_effective WHERE original_payment_id=?1").bind(&original).fetch_one(&pool).await.expect("effective total");
    assert_eq!(allocated, 40_000);
}

#[tokio::test]
async fn concurrent_historical_repair_and_normal_refund_share_the_same_capacity() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pool = mobile_shop_system_lib::data::db::open(&dir.path().join("repair-race.db")).await.expect("database");
    sqlx::query("INSERT INTO users(id,display_name,role,verifier,created_at,updated_at) VALUES('u','Fixture','manager','fixture',0,0)").execute(&pool).await.expect("user");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,total_minor,cost_total_minor) VALUES('s','s',1,'u','sale',NULL,100,0),('r1','r1',2,'u','reversal','s',100,0),('r2','r2',2,'u','reversal','s',100,0)").execute(&pool).await.expect("sales");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at) VALUES('p','s',1,'cash',100,1),('p1','r1',1,'cash',100,2),('p2','r2',1,'cash',100,2)").execute(&pool).await.expect("payments");
    async fn repair(pool: &SqlitePool) -> Result<(), sqlx::Error> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("INSERT INTO refund_allocation_repairs VALUES('req','p1','p',100,'reason','evidence','u',3)").execute(&mut *tx).await?;
        tx.commit().await
    }
    async fn allocate(pool: &SqlitePool) -> Result<(), sqlx::Error> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("INSERT INTO refund_payment_allocations VALUES('p2','p',100)").execute(&mut *tx).await?;
        tx.commit().await
    }
    let (a,b) = tokio::join!(repair(&pool), allocate(&pool));
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    let total: i64 = sqlx::query_scalar("SELECT SUM(amount_minor) FROM refund_allocation_effective WHERE original_payment_id='p'").fetch_one(&pool).await.expect("sum");
    assert_eq!(total, 100);
}

#[tokio::test]
async fn invoice_correction_ownership_seller_own_only_manager_all() {
    let (pool, tokens, manager_uid, seller_uid, cable_id, charger_id) =
        setup_shop_for_returns().await;
    // Setup ends logged in as the first seller (Youssef).
    let line = |product_id: &String, quantity: i64| SaleLineWithUnitInput {
        product_id: product_id.clone(),
        quantity,
        warranty_start: None,
        warranty_end: None,
        imei: None,
    };
    let seller_sale = sales::record_sale_with_discounts(
        &pool, tokens.as_ref(), &[line(&cable_id, 3)], Some(60_000), None, None, 0, &[0],
    )
    .await
    .expect("seller sale");
    let seller_line = sales::inspect_sale_for_return(&pool, tokens.as_ref(), &seller_sale.sale_id)
        .await
        .expect("seller inspects own invoice")
        .lines[0]
        .line_id
        .clone();

    // Manager records a sale of their own and creates a second seller.
    auth::login(&pool, tokens.as_ref(), manager_uid, PASSWORD)
        .await
        .expect("manager login");
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("manager reauthenticate");
    let manager_sale = sales::record_sale_with_discounts(
        &pool, tokens.as_ref(), &[line(&charger_id, 1)], Some(35_000), None, None, 0, &[0],
    )
    .await
    .expect("manager sale");
    let manager_session = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("manager session");
    let other_seller_uid = users::create_user(
        &pool,
        &manager_session,
        "Marina",
        "marina",
        Role::Sales,
        PASSWORD,
    )
    .await
    .expect("create other seller");

    // Manager sees and inspects every invoice.
    let manager_list = sales::list_recent_sales_for_return(&pool, tokens.as_ref(), None, None, None)
        .await
        .expect("manager correction list");
    assert!(manager_list.iter().any(|r| r.sale_id == seller_sale.sale_id));
    assert!(manager_list.iter().any(|r| r.sale_id == manager_sale.sale_id));
    sales::inspect_sale_for_return(&pool, tokens.as_ref(), &seller_sale.sale_id)
        .await
        .expect("manager inspects seller invoice");

    // The other seller: list holds neither invoice, and inspect / return /
    // exchange / cancel on the first seller's invoice are all refused in
    // the backend, owner PIN approval notwithstanding.
    auth::login(&pool, tokens.as_ref(), other_seller_uid, PASSWORD)
        .await
        .expect("other seller login");
    let other_list = sales::list_recent_sales_for_return(&pool, tokens.as_ref(), None, None, None)
        .await
        .expect("other seller correction list");
    assert!(!other_list.iter().any(|r| r.sale_id == seller_sale.sale_id));
    assert!(!other_list.iter().any(|r| r.sale_id == manager_sale.sale_id));
    let denied = |err: SaleServiceError| {
        assert!(
            matches!(err, SaleServiceError::Identity(DomainError::PermissionDenied)),
            "expected PermissionDenied, got {err:?}"
        );
    };
    denied(
        sales::inspect_sale_for_return(&pool, tokens.as_ref(), &seller_sale.sale_id)
            .await
            .expect_err("other seller cannot inspect"),
    );
    let return_input = [SaleReturnLineInput {
        sale_line_id: seller_line.clone(),
        quantity: 1,
        condition: "intact".to_owned(),
    }];
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&seller_sale.sale_id))
        .await
        .expect("owner approves");
    denied(
        sales::record_sale_return(
            &pool, tokens.as_ref(), &seller_sale.sale_id, &return_input, "رغبة العميل", None,
        )
        .await
        .expect_err("other seller cannot return"),
    );
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(&seller_sale.sale_id))
        .await
        .expect("owner approves exchange");
    denied(
        sales::record_sale_exchange(
            &pool,
            tokens.as_ref(),
            &seller_sale.sale_id,
            &return_input,
            "استبدال",
            None,
            &[line(&charger_id, 1)],
            &[0],
            0,
            Some(&[SalePaymentInput {
                method: "cash".to_owned(),
                amount_minor: 35_000,
                reference: None,
                wallet_id: None,
            }]),
            None,
        )
        .await
        .expect_err("other seller cannot exchange"),
    );
    denied(
        sales::cancel_sale(&pool, tokens.as_ref(), &seller_sale.sale_id, "إلغاء")
            .await
            .expect_err("other seller cannot cancel"),
    );

    // The owning seller: list holds only their invoice; return and then
    // exchange on it both work under the owner PIN.
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("owning seller login");
    let own_list = sales::list_recent_sales_for_return(&pool, tokens.as_ref(), None, None, None)
        .await
        .expect("owning seller correction list");
    assert!(own_list.iter().any(|r| r.sale_id == seller_sale.sale_id));
    assert!(!own_list.iter().any(|r| r.sale_id == manager_sale.sale_id));
    denied(
        sales::inspect_sale_for_return(&pool, tokens.as_ref(), &manager_sale.sale_id)
            .await
            .expect_err("seller cannot inspect manager invoice"),
    );
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&seller_sale.sale_id))
        .await
        .expect("owner approves own return");
    let returned = sales::record_sale_return(
        &pool, tokens.as_ref(), &seller_sale.sale_id, &return_input, "رغبة العميل", None,
    )
    .await
    .expect("owning seller returns own invoice");
    assert_eq!(returned.refund_minor, 20_000);
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(&seller_sale.sale_id))
        .await
        .expect("owner approves own exchange");
    let exchanged = sales::record_sale_exchange(
        &pool,
        tokens.as_ref(),
        &seller_sale.sale_id,
        &return_input,
        "استبدال",
        None,
        &[line(&charger_id, 1)],
        &[0],
        0,
        Some(&[SalePaymentInput {
            method: "cash".to_owned(),
            amount_minor: 35_000,
            reference: None,
            wallet_id: None,
        }]),
        None,
    )
    .await
    .expect("owning seller exchanges own invoice");
    assert_eq!(exchanged.net_difference_minor, 15_000);

    // Manager cancels the manager's own sale, and can also cancel a fresh
    // seller invoice outright (manager = all invoices).
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login again");
    let fresh_seller_sale = sales::record_sale_with_discounts(
        &pool, tokens.as_ref(), &[line(&cable_id, 1)], Some(20_000), None, None, 0, &[0],
    )
    .await
    .expect("fresh seller sale");
    auth::login(&pool, tokens.as_ref(), manager_uid, PASSWORD)
        .await
        .expect("manager login again");
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(&fresh_seller_sale.sale_id))
        .await
        .expect("owner approves cancel");
    sales::cancel_sale(&pool, tokens.as_ref(), &fresh_seller_sale.sale_id, "إلغاء")
        .await
        .expect("manager cancels seller invoice");
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(&manager_sale.sale_id))
        .await
        .expect("owner approves second cancel");
    sales::cancel_sale(&pool, tokens.as_ref(), &manager_sale.sale_id, "إلغاء")
        .await
        .expect("manager cancels own invoice");
}
