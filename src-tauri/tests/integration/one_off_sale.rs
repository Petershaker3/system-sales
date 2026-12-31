//! «إضافة قطعة / خدمة» (F7): a quick part/service (`one_off`) sells from the
//! till with no stock balance, an optional manager-typed cost snapshot on the
//! line, and returns/cancels that reverse money and cost without ever
//! restocking. A seller may create one, and sell it at zero cost only with
//! the owner's approval (phone biometric or PIN, bound to the amount);
//! naming a cost is the manager's authority, because cost is profit's other half.

use std::sync::Arc;

use super::{fresh, PASSWORD};
use mobile_shop_system_lib::domain::catalog::Disposition;
use mobile_shop_system_lib::domain::identity::{approval_kind, ApprovalOperation, DomainError, Role, Sensitivity, UserId};
use mobile_shop_system_lib::domain::sales::{SaleError, SaleReturnLineInput};
use mobile_shop_system_lib::services::catalog::product::{self as catalog, NewProduct};
use mobile_shop_system_lib::services::catalog::CatalogContext;
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session, users};
use mobile_shop_system_lib::services::inventory::stock as inventory;
use mobile_shop_system_lib::services::sales::{
    self as sales, SaleLineWithUnitInput, SaleServiceError,
};
use sqlx::SqlitePool;

const OWNER_PIN: &str = "2580";

struct Shop {
    pool: SqlitePool,
    tokens: Arc<InMemoryTokenStore>,
    manager: UserId,
    seller: UserId,
}

async fn shop() -> Shop {
    let (pool, tokens) = fresh().await;
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("bootstrap manager");
    let manager = created.user_id;
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD)
        .await
        .expect("manager login");
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate");
    let manager_session = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("manager session");
    pin::set_own_pin(&pool, &manager_session, None, OWNER_PIN)
        .await
        .expect("set owner pin");
    let seller = users::create_user(
        &pool,
        &manager_session,
        "Youssef",
        "youssef",
        Role::Sales,
        PASSWORD,
    )
    .await
    .expect("create seller");
    Shop {
        pool,
        tokens,
        manager,
        seller,
    }
}

async fn login(shop: &Shop, user: UserId) {
    auth::login(&shop.pool, shop.tokens.as_ref(), user, PASSWORD)
        .await
        .expect("login");
}

async fn quick(shop: &Shop, name: &str, price_minor: i64) -> String {
    let ctx = CatalogContext::new(shop.pool.clone(), shop.tokens.clone());
    let current = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("session");
    catalog::create_quick_one_off(&ctx, &current, name, price_minor)
        .await
        .expect("create quick one-off")
        .id
        .as_str()
        .to_string()
}

fn line(product_id: &str, quantity: i64) -> SaleLineWithUnitInput {
    SaleLineWithUnitInput {
        product_id: product_id.to_string(),
        quantity,
        warranty_start: None,
        warranty_end: None,
        imei: None,
    }
}

async fn sell(
    shop: &Shop,
    lines: &[SaleLineWithUnitInput],
    costs: &[Option<i64>],
) -> Result<sales::SaleOutcome, SaleServiceError> {
    sales::record_sale_with_line_prices_and_surcharge(
        &shop.pool,
        shop.tokens.as_ref(),
        lines,
        None,
        None,
        None,
        0,
        &[],
        &[],
        0,
        costs,
    )
    .await
}

async fn count(pool: &SqlitePool, sql: &'static str, bind: &str) -> i64 {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .expect("count")
}

#[tokio::test]
async fn quick_service_sells_with_typed_cost_and_returns_without_restocking() {
    let shop = shop().await;
    login(&shop, shop.manager).await;

    // Same name + same price reuses; a different price is a different row.
    let service = quick(&shop, "تركيب سكرينة", 15_000).await;
    assert_eq!(quick(&shop, "تركيب سكرينة", 15_000).await, service);
    assert_ne!(quick(&shop, "تركيب سكرينة", 20_000).await, service);

    let outcome = sell(&shop, &[line(&service, 2)], &[Some(5_000)])
        .await
        .expect("manager sells the service with a typed cost");
    assert_eq!(outcome.total_minor, 30_000);
    assert_eq!(outcome.cost_total_minor, 10_000);

    // No stock balance and no movement were ever written for it.
    assert_eq!(
        count(
            &shop.pool,
            "SELECT COUNT(*) FROM stock_levels WHERE product_id = ?1",
            &service
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &shop.pool,
            "SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1",
            &service
        )
        .await,
        0
    );

    let info = sales::inspect_sale_for_return(&shop.pool, shop.tokens.as_ref(), &outcome.sale_id)
        .await
        .expect("inspect");
    let line_id = info.lines[0].line_id.clone();

    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&outcome.sale_id))
        .await
        .expect("owner approves return");
    let returned = sales::record_sale_return(
        &shop.pool,
        shop.tokens.as_ref(),
        &outcome.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: line_id,
            quantity: 1,
            condition: "intact".to_string(),
        }],
        "العميل غيّر رأيه",
        None,
    )
    .await
    .expect("intact return of a service");
    assert_eq!(returned.refund_minor, 15_000);
    // The cost reverses on the documents even though nothing restocks.
    assert_eq!(returned.cost_returned_minor, 5_000);
    assert_eq!(returned.damaged_cost_minor, 0);
    assert_eq!(
        count(
            &shop.pool,
            "SELECT COUNT(*) FROM stock_levels WHERE product_id = ?1",
            &service
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &shop.pool,
            "SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1",
            &service
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &shop.pool,
            "SELECT COUNT(*) FROM damaged_stock WHERE product_id = ?1",
            &service
        )
        .await,
        0
    );
}

#[tokio::test]
async fn seller_zero_cost_service_needs_owner_approval_and_cannot_name_a_cost() {
    let shop = shop().await;
    login(&shop, shop.seller).await;

    // Creating the quick service itself is till work (Sell), not cataloguing.
    let service = quick(&shop, "نقل بيانات", 10_000).await;
    // Zero cost without the owner's approval: refused, nothing recorded.
    // Absent cost is zero cost too — no bypass by omitting it.
    for costs in [&[Some(0)][..], &[None][..]] {
        let refused = sell(&shop, &[line(&service, 1)], costs)
            .await
            .expect_err("seller zero-cost service without owner approval");
        assert!(matches!(
            refused,
            SaleServiceError::Identity(DomainError::OwnerApprovalRequired)
        ));
    }
    // Approval bound to a different amount does not spend.
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SELLER_ZERO_COST_SERVICE).with_amount(9_999))
        .await
        .expect("owner approves a different amount");
    let refused = sell(&shop, &[line(&service, 1)], &[Some(0)])
        .await
        .expect_err("approval for another amount must not spend");
    assert!(matches!(
        refused,
        SaleServiceError::Identity(DomainError::OwnerApprovalRequired)
    ));
    // The exact amount: sells, cost zero, approval spent once.
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SELLER_ZERO_COST_SERVICE).with_amount(10_000))
        .await
        .expect("owner approves zero-cost service");
    let outcome = sell(&shop, &[line(&service, 1)], &[Some(0)])
        .await
        .expect("seller sells at zero cost with owner approval");
    assert_eq!(outcome.total_minor, 10_000);
    assert_eq!(outcome.cost_total_minor, 0);
    let refused = sell(&shop, &[line(&service, 1)], &[Some(0)])
        .await
        .expect_err("the spent approval does not sell a second service");
    assert!(matches!(
        refused,
        SaleServiceError::Identity(DomainError::OwnerApprovalRequired)
    ));

    let refused = sell(&shop, &[line(&service, 1)], &[Some(4_000)])
        .await
        .expect_err("a seller naming a cost must be refused");
    assert!(matches!(
        refused,
        SaleServiceError::Identity(DomainError::PermissionDenied)
    ));

    // A typed cost on a stocked line is refused whoever types it: that cost
    // is what the shelf held, not a number from the counter.
    login(&shop, shop.manager).await;
    // Manager at zero cost: unchanged, no approval needed.
    let manager_outcome = sell(&shop, &[line(&service, 1)], &[Some(0)])
        .await
        .expect("manager sells at zero cost without approval");
    assert_eq!(manager_outcome.cost_total_minor, 0);
    let ctx = CatalogContext::new(shop.pool.clone(), shop.tokens.clone());
    let manager_session = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("manager session");
    let cable = catalog::create(
        &ctx,
        &manager_session,
        NewProduct {
            name: "وصلة".to_string(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(20_000),
            category: None,
        },
    )
    .await
    .expect("create cable");
    let cable_id = cable.id.as_str().to_string();
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &cable_id,
        3,
        12_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive cables");
    let refused = sell(&shop, &[line(&cable_id, 1)], &[Some(1_000)])
        .await
        .expect_err("typed cost on a stocked line must be refused");
    assert!(matches!(
        refused,
        SaleServiceError::Sale(SaleError::LineCostInvalid)
    ));
}

#[tokio::test]
async fn cancelling_and_exchanging_a_service_never_touch_stock() {
    let shop = shop().await;
    login(&shop, shop.manager).await;
    let service = quick(&shop, "سوفت وير سريع", 25_000).await;

    let outcome = sell(&shop, &[line(&service, 1)], &[Some(8_000)])
        .await
        .expect("sell service");
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(&outcome.sale_id))
        .await
        .expect("owner approves cancel");
    let cancelled = sales::cancel_sale(
        &shop.pool,
        shop.tokens.as_ref(),
        &outcome.sale_id,
        "اتكتبت غلط",
    )
    .await
    .expect("cancel a service sale");
    assert_eq!(cancelled.total_minor, 25_000);
    assert_eq!(cancelled.cost_total_minor, 8_000);
    assert_eq!(
        count(
            &shop.pool,
            "SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1",
            &service
        )
        .await,
        0
    );

    // Exchange: the replacement may itself be a quick service with a cost.
    let second = sell(&shop, &[line(&service, 1)], &[Some(8_000)])
        .await
        .expect("sell again");
    let info = sales::inspect_sale_for_return(&shop.pool, shop.tokens.as_ref(), &second.sale_id)
        .await
        .expect("inspect");
    let replacement = quick(&shop, "تركيب جراب", 5_000).await;
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(&second.sale_id))
        .await
        .expect("owner approves exchange");
    let exchanged = sales::record_sale_exchange_with_extras(
        &shop.pool,
        shop.tokens.as_ref(),
        &second.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: info.lines[0].line_id.clone(),
            quantity: 1,
            condition: "intact".to_string(),
        }],
        "استبدال خدمة",
        None,
        &[line(&replacement, 1)],
        &[],
        &[],
        &[Some(1_500)],
        0,
        0,
        None,
        None,
    )
    .await
    .expect("exchange into a quick service");
    assert_eq!(exchanged.sale_outcome.total_minor, 5_000);
    assert_eq!(exchanged.sale_outcome.cost_total_minor, 1_500);
    assert_eq!(exchanged.return_outcome.cost_returned_minor, 8_000);
    assert_eq!(
        count(
            &shop.pool,
            "SELECT COUNT(*) FROM stock_levels WHERE product_id IN (?1)",
            &replacement
        )
        .await,
        0
    );
}

/// Exchange replacement carrying a zero-cost quick service and an
/// over-limit discount: the one exchange approval binds the original
/// invoice, the zero-cost total and the discount exactly (ChatGPT review,
/// 2026-12-31). A plain exchange approval — or one naming another
/// discount — must not spend, and a refused attempt records nothing.
#[tokio::test]
async fn exchange_zero_cost_service_and_discount_bind_the_approval() {
    let shop = shop().await;
    login(&shop, shop.manager).await;
    let ctx = CatalogContext::new(shop.pool.clone(), shop.tokens.clone());
    let manager_session = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("manager session");
    let cable = catalog::create(
        &ctx,
        &manager_session,
        NewProduct {
            name: "وصلة استبدال".to_string(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(20_000),
            category: None,
        },
    )
    .await
    .expect("create cable");
    let cable_id = cable.id.as_str().to_string();
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &cable_id,
        2,
        12_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive cables");
    let service = quick(&shop, "نقل بيانات استبدال", 10_000).await;

    login(&shop, shop.seller).await;
    let original = sell(&shop, &[line(&cable_id, 1)], &[None])
        .await
        .expect("seller sells the cable");
    let info = sales::inspect_sale_for_return(&shop.pool, shop.tokens.as_ref(), &original.sale_id)
        .await
        .expect("inspect original");
    let return_line = SaleReturnLineInput {
        sale_line_id: info.lines[0].line_id.clone(),
        quantity: 1,
        condition: "intact".to_string(),
    };

    // Replacement: zero-cost service 100.00 with a 20.00 invoice discount
    // (20%, over the default 5% limit). Zero-cost total binds as the amount;
    // the discount binds in the target beside the original invoice.
    let exchange = |discount_minor: i64| {
        let return_line = return_line.clone();
        let service = service.clone();
        let original_id = original.sale_id.clone();
        let pool = shop.pool.clone();
        let tokens = shop.tokens.clone();
        async move {
            sales::record_sale_exchange_with_extras(
                &pool,
                tokens.as_ref(),
                &original_id,
                &[return_line],
                "استبدال بخدمة",
                None,
                &[line(&service, 1)],
                &[],
                &[],
                &[Some(0)],
                discount_minor,
                0,
                None,
                None,
            )
            .await
        }
    };

    // Plain exchange approval (original invoice only): refused.
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(&original.sale_id))
        .await
        .expect("owner approves a plain exchange");
    let refused = exchange(2_000).await.expect_err("plain approval must not spend");
    assert!(matches!(
        refused,
        SaleServiceError::Identity(DomainError::OwnerApprovalRequired)
    ));
    // Approval naming a different discount: refused, nothing recorded.
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(format!("{}|seller_zero_cost_service:10000|sale_discount:1000", original.sale_id)).with_amount(10_000))
        .await
        .expect("owner approves another discount");
    let refused = exchange(2_000).await.expect_err("another discount must not spend");
    assert!(matches!(
        refused,
        SaleServiceError::Identity(DomainError::OwnerApprovalRequired)
    ));
    let still = sales::inspect_sale_for_return(&shop.pool, shop.tokens.as_ref(), &original.sale_id)
        .await
        .expect("inspect after refusals");
    assert_eq!(still.lines[0].remaining_qty, 1, "refused exchanges return nothing");
    assert!(still.returns.is_empty(), "refused exchanges record no return");

    // The exact bound approval: exchange records, cost zero, discount kept.
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(format!("{}|seller_zero_cost_service:10000|sale_discount:2000", original.sale_id)).with_amount(10_000))
        .await
        .expect("owner approves the bound exchange");
    let exchanged = exchange(2_000).await.expect("bound exchange records");
    assert_eq!(exchanged.sale_outcome.total_minor, 8_000);
    assert_eq!(exchanged.sale_outcome.cost_total_minor, 0);
    assert_eq!(exchanged.return_outcome.refund_minor, 20_000);

    // Zero-cost service without a discount binds its amount alone.
    let second = sell(&shop, &[line(&cable_id, 1)], &[None])
        .await
        .expect("seller sells the second cable");
    let info = sales::inspect_sale_for_return(&shop.pool, shop.tokens.as_ref(), &second.sale_id)
        .await
        .expect("inspect second");
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(&second.sale_id))
        .await
        .expect("owner approves a plain exchange again");
    let refused = sales::record_sale_exchange_with_extras(
        &shop.pool,
        shop.tokens.as_ref(),
        &second.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: info.lines[0].line_id.clone(),
            quantity: 1,
            condition: "intact".to_string(),
        }],
        "استبدال بخدمة",
        None,
        &[line(&service, 1)],
        &[],
        &[],
        &[None],
        0,
        0,
        None,
        None,
    )
    .await
    .expect_err("absent cost is zero cost in an exchange too");
    assert!(matches!(
        refused,
        SaleServiceError::Identity(DomainError::OwnerApprovalRequired)
    ));
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.manager, OWNER_PIN, ApprovalOperation::new(approval_kind::SALE_EXCHANGE).with_target(format!("{}|seller_zero_cost_service:10000", second.sale_id)).with_amount(10_000))
        .await
        .expect("owner approves the zero-cost exchange");
    let exchanged = sales::record_sale_exchange_with_extras(
        &shop.pool,
        shop.tokens.as_ref(),
        &second.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: info.lines[0].line_id.clone(),
            quantity: 1,
            condition: "intact".to_string(),
        }],
        "استبدال بخدمة",
        None,
        &[line(&service, 1)],
        &[],
        &[],
        &[None],
        0,
        0,
        None,
        None,
    )
    .await
    .expect("zero-cost exchange records with bound approval");
    assert_eq!(exchanged.sale_outcome.total_minor, 10_000);
    assert_eq!(exchanged.sale_outcome.cost_total_minor, 0);
}

/// The same quick service created concurrently — separate tasks, separate
/// pooled connections on a real file database — lands exactly once: every
/// caller gets the same product and the catalogue holds one row.
/// `BEGIN IMMEDIATE` serializes the search-then-insert.
#[tokio::test]
async fn concurrent_quick_service_creation_lands_exactly_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pool = mobile_shop_system_lib::data::db::open(&dir.path().join("shop.db"))
        .await
        .expect("database");
    let tokens = Arc::new(InMemoryTokenStore::new());
    let owner = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("owner")
        .user_id;
    auth::login(&pool, tokens.as_ref(), owner, PASSWORD)
        .await
        .expect("login");
    let current = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("session");

    let mut tasks = Vec::new();
    for _ in 0..4 {
        let ctx = CatalogContext::new(pool.clone(), tokens.clone());
        let current = current.clone();
        tasks.push(tokio::spawn(async move {
            catalog::create_quick_one_off(&ctx, &current, "تركيب سكرينة", 15_000).await
        }));
    }
    let mut ids = Vec::new();
    for task in tasks {
        let product = task
            .await
            .expect("task joins")
            .expect("every concurrent creation succeeds by reusing");
        ids.push(product.id.as_str().to_string());
    }
    assert!(
        ids.iter().all(|id| *id == ids[0]),
        "all callers receive the one created product: {ids:?}"
    );
    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM products
         WHERE disposition = 'one_off' AND status = 'active'
           AND name = 'تركيب سكرينة' AND sale_price_minor = 15000",
    )
    .fetch_one(&pool)
    .await
    .expect("count products");
    assert_eq!(rows, 1, "exactly one catalogue row was created");
}
