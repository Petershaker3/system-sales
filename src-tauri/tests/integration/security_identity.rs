//! Identity/seller security (security review 2026-12-30, §§1, 4, 5, 6, 9):
//! an open shop sells freely but cannot act as an owner it does not have, a
//! seller's shift payload carries no cost/profit, an owner-PIN approval is
//! bound to the operation it was granted for, and cash leaving the drawer
//! through a seller takes that bound approval.

use std::sync::Arc;

use super::{fresh, PASSWORD};
use mobile_shop_system_lib::commands::shift::CurrentShiftStateDto;
use mobile_shop_system_lib::domain::catalog::{DeviceType, Disposition, DEFAULT_BRANDS};
use mobile_shop_system_lib::domain::identity::{
    approval_kind, ApprovalOperation, Role, Sensitivity, UserId,
};
use mobile_shop_system_lib::domain::organisation::DEFAULT_CATEGORIES;
use mobile_shop_system_lib::domain::shift::SELLER_CASH_OUT_CAP_MINOR;
use mobile_shop_system_lib::services::catalog::brands;
use mobile_shop_system_lib::services::catalog::phone::{self, NewUsedPhone};
use mobile_shop_system_lib::services::catalog::product::{self as catalog, NewProduct};
use mobile_shop_system_lib::services::catalog::CatalogContext;
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{
    approval, auth, bootstrap, open_mode, pin, session, users,
};
use mobile_shop_system_lib::services::inventory::stock as inventory;
use mobile_shop_system_lib::services::organisation::categories;
use mobile_shop_system_lib::services::sales::{self as sales, SaleLineInput};
use mobile_shop_system_lib::services::shift as shift_service;
use sqlx::SqlitePool;

const OWNER_PIN: &str = "2580";

/// Manager (with PIN) + seller + one stocked product, manager signed in.
async fn setup_shop() -> (SqlitePool, Arc<InMemoryTokenStore>, UserId, UserId, String) {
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
            sale_price_minor: Some(200_00),
            category: None,
        },
    )
    .await
    .expect("create product");
    let product_id = cable.id.as_str().to_string();
    inventory::receive(
        &pool,
        tokens.as_ref(),
        &product_id,
        30,
        120_00,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive stock");
    (pool, tokens, manager_uid, seller_uid, product_id)
}

async fn sell_one(pool: &SqlitePool, tokens: &InMemoryTokenStore, product_id: &str) -> String {
    sales::record_sale(
        pool,
        tokens,
        &[SaleLineInput {
            product_id: product_id.to_owned(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
        }],
        None,
    )
    .await
    .expect("routine sale")
    .sale_id
}

#[tokio::test]
async fn open_shop_sells_without_login_but_sensitive_ops_ask_for_owner_setup() {
    let (pool, tokens) = fresh().await;
    open_mode::ensure_open_account(&pool)
        .await
        .expect("open row")
        .expect("a fresh shop opens");
    let operator = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("open operator");
    assert!(operator.is_open_mode());

    // Routine work is free: stock in, shift open, a sale, a small expense.
    let ctx = CatalogContext::new(pool.clone(), tokens.clone());
    let cable = catalog::create(
        &ctx,
        &operator,
        NewProduct {
            name: "كابل".to_owned(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(200_00),
            category: None,
        },
    )
    .await
    .expect("create product in open mode");
    let product_id = cable.id.as_str().to_string();
    inventory::receive(
        &pool,
        tokens.as_ref(),
        &product_id,
        10,
        120_00,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("routine receipt in open mode");
    shift_service::open_shift(&pool, tokens.as_ref(), 1_000_00)
        .await
        .expect("open shift in open mode");
    let sale_id = sell_one(&pool, tokens.as_ref(), &product_id).await;
    shift_service::record_expense(&pool, tokens.as_ref(), "شاي", 20_00, None)
        .await
        .expect("small expense stays easy");

    // Sensitive work is not auto-approved: each refusal names the one-time
    // owner setup, and nothing is written.
    assert_eq!(
        sales::cancel_sale(&pool, tokens.as_ref(), &sale_id, "غلط")
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_ACCOUNT_SETUP_REQUIRED"),
        "cancelling a sale is owner work"
    );
    assert_eq!(
        shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 50_00, "سحب")
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_ACCOUNT_SETUP_REQUIRED"),
        "the till cannot draw the owner's cash before there is an owner"
    );
    assert_eq!(
        shift_service::record_expense(
            &pool,
            tokens.as_ref(),
            "مصروف كبير",
            SELLER_CASH_OUT_CAP_MINOR + 1,
            None,
        )
        .await
        .err()
        .map(|e| e.code()),
        Some("OWNER_ACCOUNT_SETUP_REQUIRED"),
        "an expense above the cap is owner work too"
    );
    let movements: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cash_movements")
        .fetch_one(&pool)
        .await
        .expect("count movements");
    assert_eq!(movements, 0, "refusals wrote nothing");
    let sales_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sales")
        .fetch_one(&pool)
        .await
        .expect("count sales");
    assert_eq!(sales_rows, 1, "no cancellation reversal was written");
}

#[tokio::test]
async fn seller_shift_payload_has_no_cost_profit_or_owner_draw() {
    let (pool, tokens, manager_uid, seller_uid, product_id) = setup_shop().await;

    // A closed shift with a counted figure and a note, then an open one with
    // a sale (cost 120, price 200), an expense and an owner draw.
    let first = shift_service::open_shift(&pool, tokens.as_ref(), 1_000_00)
        .await
        .expect("first shift");
    shift_service::close_shift(
        &pool,
        tokens.as_ref(),
        first.shift.id.as_str(),
        990_00,
        Some("عجز فكة"),
    )
    .await
    .expect("close first shift");
    shift_service::open_shift(&pool, tokens.as_ref(), 1_000_00)
        .await
        .expect("second shift");
    sell_one(&pool, tokens.as_ref(), &product_id).await;
    shift_service::record_expense(&pool, tokens.as_ref(), "شاي", 10_00, None)
        .await
        .expect("expense");
    shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 50_00, "سحب المالك")
        .await
        .expect("manager draws freely");

    // The manager's payload is unchanged: cost, profit and the draw are there.
    let manager_state = shift_service::current_shift_summary(&pool, tokens.as_ref())
        .await
        .expect("manager summary");
    let manager_json =
        serde_json::to_value(CurrentShiftStateDto::from(manager_state)).expect("serialize");
    let totals = &manager_json["openShift"]["totals"];
    assert_eq!(totals["salesCostMinor"], 120_00);
    assert_eq!(totals["grossProfitMinor"], 80_00);
    assert_eq!(totals["ownerDrawMinor"], 50_00);
    assert!(totals["expectedCashMinor"].as_i64().expect("expected") > 0);

    // The seller's serialized payload is redacted at the backend, not merely
    // hidden by the screen.
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");
    let seller_state = shift_service::current_shift_summary(&pool, tokens.as_ref())
        .await
        .expect("seller summary");
    let seller_json =
        serde_json::to_value(CurrentShiftStateDto::from(seller_state)).expect("serialize");
    let totals = &seller_json["openShift"]["totals"];
    // Every owner financial field, named one by one so a new field cannot
    // slip into the seller payload unclassified (external review P2).
    for field in [
        "salesCostMinor",
        "grossProfitMinor",
        "netProfitMinor",
        "servicesFeeMinor",
        "servicesCashInMinor",
        "servicesCashOutMinor",
        "walletDrawerNetMinor",
        "drawerTransferNetMinor",
        "ownerDrawMinor",
        "expectedCashMinor",
    ] {
        assert_eq!(totals[field], 0, "seller payload must not carry {field}");
    }
    // Operational fields the seller works with stay, by decision.
    assert_eq!(totals["salesTotalMinor"], 200_00, "the sale itself is theirs to see");
    assert_eq!(totals["cashSalesMinor"], 200_00);
    assert_eq!(totals["salesCount"], 1);
    assert_eq!(totals["expensesMinor"], 10_00, "their own expense stays visible");
    assert_eq!(totals["openingCashMinor"], 1_000_00, "the drawer they counted");
    let movements = seller_json["openShift"]["cashMovements"]
        .as_array()
        .expect("movements");
    assert!(
        movements.iter().all(|m| m["kind"] != "owner_draw"),
        "owner draws are not listed for the seller to sum: {movements:?}"
    );
    for closed in [
        &seller_json["lastClosedShift"],
        &seller_json["recentClosedShifts"][0],
    ] {
        assert_eq!(closed["countedCashMinor"], serde_json::Value::Null);
        assert_eq!(closed["expectedCashMinor"], serde_json::Value::Null);
        assert_eq!(closed["differenceMinor"], serde_json::Value::Null);
        assert_eq!(closed["closeNote"], serde_json::Value::Null);
    }
    let _ = manager_uid;
}

#[tokio::test]
async fn seller_cash_out_needs_a_bound_owner_approval() {
    assert_eq!(SELLER_CASH_OUT_CAP_MINOR, 100_000, "the cap is 1000 EGP");
    let (pool, tokens, manager_uid, seller_uid, _product_id) = setup_shop().await;
    shift_service::open_shift(&pool, tokens.as_ref(), 5_000_00)
        .await
        .expect("open shift");
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");

    // Owner draw without the PIN: refused, nothing written.
    assert_eq!(
        shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 50_00, "سحب")
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED")
    );

    // An approval bound to 50 EGP does not spend on 60, spends once on 50,
    // and is gone afterwards.
    approval::approve_with_owner_pin(
        &pool,
        tokens.as_ref(),
        manager_uid,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::OWNER_DRAW).with_amount(50_00),
    )
    .await
    .expect("owner approves a 50 EGP draw");
    assert_eq!(
        shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 60_00, "سحب")
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED"),
        "a different amount is a different operation"
    );
    shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 50_00, "سحب")
        .await
        .expect("the approved draw lands");
    assert_eq!(
        shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 50_00, "سحب")
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED"),
        "single-use: the approval was spent"
    );

    // An approval for a different operation kind does not spend here either.
    approval::approve_with_owner_pin(
        &pool,
        tokens.as_ref(),
        manager_uid,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target("some-sale"),
    )
    .await
    .expect("owner approves a cancellation");
    assert_eq!(
        shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 10_00, "سحب")
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED"),
        "approval reuse for a different operation is rejected"
    );

    // Routine small expense stays easy; above the cap it takes the bound PIN.
    shift_service::record_expense(&pool, tokens.as_ref(), "شاي", 20_00, None)
        .await
        .expect("small expense needs no PIN");
    assert_eq!(
        shift_service::record_expense(
            &pool,
            tokens.as_ref(),
            "قطع غيار",
            SELLER_CASH_OUT_CAP_MINOR + 100_00,
            None,
        )
        .await
        .err()
        .map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED")
    );
    approval::approve_with_owner_pin(
        &pool,
        tokens.as_ref(),
        manager_uid,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::DRAWER_EXPENSE)
            .with_amount(SELLER_CASH_OUT_CAP_MINOR + 100_00),
    )
    .await
    .expect("owner approves the big expense");
    shift_service::record_expense(
        &pool,
        tokens.as_ref(),
        "قطع غيار",
        SELLER_CASH_OUT_CAP_MINOR + 100_00,
        None,
    )
    .await
    .expect("the approved expense lands");
}

#[tokio::test]
async fn used_phone_payout_needs_seller_identity_and_bound_approval_above_cap() {
    let (pool, tokens, manager_uid, seller_uid, _product_id) = setup_shop().await;
    categories::add_default_categories(&pool)
        .await
        .expect("default categories");
    brands::add_default_brands(&pool)
        .await
        .expect("default brands");
    shift_service::open_shift(&pool, tokens.as_ref(), 10_000_00)
        .await
        .expect("open shift");
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");

    let samsung = DEFAULT_BRANDS
        .iter()
        .find(|b| b.name == "Samsung")
        .map(|b| b.brand_id())
        .expect("Samsung brand");
    let used_cat = DEFAULT_CATEGORIES
        .iter()
        .find(|c| c.name == "مستعمل")
        .map(|c| c.department_id())
        .expect("used phones category");
    let payout = |seller_name: Option<String>, seller_phone: Option<String>| NewUsedPhone {
        category: used_cat,
        brand: samsung,
        model: "Galaxy A54".to_string(),
        device_type: DeviceType::Touch,
        storage_gb: Some(128),
        ram_gb: Some(8),
        color: None,
        imei: "356938035643809".to_string(),
        imei2: None,
        condition_grade: "A".to_string(),
        battery_health_pct: None,
        accessories: None,
        intake_note: None,
        cost_minor: SELLER_CASH_OUT_CAP_MINOR + 100_000,
        sale_price_minor: Some(300_000),
        seller_name,
        seller_phone,
        seller_national_id: None,
        is_opening_stock: false,
        payout_from_drawer: true,
    };

    // Cash out of the drawer to a person the shop cannot name: refused first.
    assert_eq!(
        phone::create_used_phone(&pool, tokens.as_ref(), payout(None, None))
            .await
            .err()
            .map(|e| e.code()),
        Some("USED_PHONE_SELLER_IDENTITY_REQUIRED")
    );
    // Named, but above the cap without the owner's PIN: refused.
    assert_eq!(
        phone::create_used_phone(
            &pool,
            tokens.as_ref(),
            payout(Some("أحمد سمير".to_string()), Some("01012345678".to_string())),
        )
        .await
        .err()
        .map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED")
    );
    // Bound approval for exactly this payout: lands, and the drawer records it.
    approval::approve_with_owner_pin(
        &pool,
        tokens.as_ref(),
        manager_uid,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::USED_PHONE_PAYOUT)
            .with_amount(SELLER_CASH_OUT_CAP_MINOR + 100_000),
    )
    .await
    .expect("owner approves the payout");
    phone::create_used_phone(
        &pool,
        tokens.as_ref(),
        payout(Some("أحمد سمير".to_string()), Some("01012345678".to_string())),
    )
    .await
    .expect("approved payout registers the phone");
    let drawn: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_minor), 0) FROM cash_movements WHERE kind = 'owner_draw'",
    )
    .fetch_one(&pool)
    .await
    .expect("drawer payout recorded");
    assert_eq!(drawn, SELLER_CASH_OUT_CAP_MINOR + 100_000);
}


#[tokio::test]
async fn an_incomplete_approval_description_never_matches_loosely() {
    // External review P1: exact matching, fail closed. A grant missing the
    // amount the service declares, or carrying a target it does not, is a
    // different operation — not a close enough one.
    let (pool, tokens, manager_uid, seller_uid, _product_id) = setup_shop().await;
    shift_service::open_shift(&pool, tokens.as_ref(), 5_000_00)
        .await
        .expect("open shift");
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");

    // Kind only, no amount: the owner draw declares its amount.
    approval::approve_with_owner_pin(
        &pool,
        tokens.as_ref(),
        manager_uid,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::OWNER_DRAW),
    )
    .await
    .expect("grant kind-only approval");
    assert_eq!(
        shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 50_00, "سحب")
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED"),
        "a grant without the amount does not spend on a declared amount"
    );

    // Amount plus an extra target the expense does not declare.
    approval::approve_with_owner_pin(
        &pool,
        tokens.as_ref(),
        manager_uid,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::DRAWER_EXPENSE)
            .with_amount(SELLER_CASH_OUT_CAP_MINOR + 1)
            .with_target("somewhere-else"),
    )
    .await
    .expect("grant over-described approval");
    assert_eq!(
        shift_service::record_expense(
            &pool,
            tokens.as_ref(),
            "مصروف كبير",
            SELLER_CASH_OUT_CAP_MINOR + 1,
            None,
        )
        .await
        .err()
        .map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED"),
        "a grant carrying an undeclared target does not spend either"
    );

    // The exact descriptor still spends, once.
    approval::approve_with_owner_pin(
        &pool,
        tokens.as_ref(),
        manager_uid,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::OWNER_DRAW).with_amount(50_00),
    )
    .await
    .expect("grant exact approval");
    shift_service::record_cash_movement(&pool, tokens.as_ref(), "owner_draw", 50_00, "سحب")
        .await
        .expect("exact approval spends");
}
