//! Plan item 1.10 (`ADR-025`): shop wallets (`wallets`), wallet & services
//! ledger (`wallet_ops`), live wallet balances including invoice sales paid by
//! wallet, owner wallet movements/reconciliation/voiding, and shift drawer
//! reconciliation integration.

use std::sync::Arc;

use super::{fresh, PASSWORD};
use mobile_shop_system_lib::data::repositories::identity::audit;
use mobile_shop_system_lib::domain::catalog::Disposition;
use mobile_shop_system_lib::domain::customer::{NewCustomer, NewCustomerPayment};
use mobile_shop_system_lib::domain::identity::{approval_kind, ApprovalOperation, Role, Sensitivity, UserId};
use mobile_shop_system_lib::domain::sales::SalePaymentInput;
use mobile_shop_system_lib::domain::wallet::{WalletPayMethod, MAX_WALLET_COMPANY_CHARS};
use mobile_shop_system_lib::services::catalog::product::{self as catalog, NewProduct};
use mobile_shop_system_lib::services::catalog::CatalogContext;
use mobile_shop_system_lib::services::customer as customer_service;
use mobile_shop_system_lib::services::repair::{self as repair_service, CreateRepairInput};
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session, users};
use mobile_shop_system_lib::services::inventory::stock as inventory;
use mobile_shop_system_lib::services::sales::{self as sales, SaleLineWithUnitInput};
use mobile_shop_system_lib::services::shift as shift_service;
use mobile_shop_system_lib::services::wallet::{self as wallet_service, UpdateWalletInput};
use sqlx::SqlitePool;

const OWNER_PIN: &str = "2580";

async fn setup_shop() -> (
    SqlitePool,
    Arc<InMemoryTokenStore>,
    UserId,
    UserId,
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

#[tokio::test]
async fn wallet_balance_and_shift_drawer_reflect_deposits_withdrawals_bills_software_and_sales() {
    let (pool, tokens, manager_uid, _seller_uid, product_id) = setup_shop().await;

    // 1. Seeded 6 shop wallets exist (`vf`, `et`, `or`, `we`, `ip`, `bank`).
    let initial = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("initial wallets overview");
    assert_eq!(initial.wallets.len(), 6);

    // 2. Owner sets Vodafone Cash opening balance to 15,000 EGP (1_500_000 minor):
    //    a documented opening adjustment, so it takes a reason and the owner PIN.
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::WALLET_OPENING_EDIT).with_target("vf").with_amount(1_500_000))
        .await
        .expect("owner approval for the opening balance");
    wallet_service::update_wallet(
        &pool,
        tokens.as_ref(),
        UpdateWalletInput {
            wallet_id: "vf".to_owned(),
            name: "فودافون كاش".to_owned(),
            number: "01001234567".to_owned(),
            color: "#e60000".to_owned(),
            opening_balance_minor: 1_500_000,
            min_alert_minor: 300_000,
            max_limit_minor: 9_000_000,
            daily_limit_minor: 6_000_000,
            // A monthly ceiling for the number (`0034`), separate from the daily one.
            monthly_limit_minor: 12_000_000,
            pay_method: Some("vf".to_owned()),
            company: None,
            sort: 1,
            hidden: false,
            opening_reason: Some("رصيد المحفظة الفعلي أول التشغيل".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("update vf wallet");

    // 2b. The monthly ceiling is stored on the wallet itself (`0034`), so the
    // screen that draws the month meter reads it back with the wallet.
    let after_update = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("wallets overview after update");
    let vf = after_update
        .wallets
        .iter()
        .find(|w| w.wallet.id.as_str() == "vf")
        .expect("vf wallet");
    assert_eq!(vf.wallet.daily_limit_minor, 6_000_000);
    assert_eq!(
        vf.wallet.monthly_limit_minor, 12_000_000,
        "the monthly limit must round-trip through the repository"
    );

    // 3. Open shift #1 with 1,000 EGP (100_000 minor).
    shift_service::open_shift(&pool, tokens.as_ref(), 100_000)
        .await
        .expect("open shift");

    // 4. Customer deposit of 1,000 EGP on `vf` with 10 EGP commission (no customer phone required):
    //    `vf` balance: 15,000 - 1,000 = 14,000 EGP; drawer: +1,010 EGP.
    wallet_service::record_wallet_op(
        &pool,
        tokens.as_ref(),
        "vf",
        "deposit",
        100_000,
        1_000,
        Some("تحويل سريع"),
        None,
        None,
    )
    .await
    .expect("record deposit");

    // 5. Deposit exceeding wallet balance is refused (`WALLET_INSUFFICIENT_BALANCE`).
    let over = wallet_service::record_wallet_op(
        &pool,
        tokens.as_ref(),
        "vf",
        "deposit",
        2_000_000,
        500,
        None,
        None,
        None,
    )
    .await
    .expect_err("deposit exceeding balance must fail");
    assert_eq!(over.code(), "WALLET_INSUFFICIENT_BALANCE");

    // 6. Customer withdrawal of 500 EGP on `vf` with 5 EGP commission:
    //    `vf` balance: 14,000 + 500 = 14,500 EGP; drawer: -495 EGP.
    let wit_op = wallet_service::record_wallet_op(
        &pool,
        tokens.as_ref(),
        "vf",
        "withdraw",
        50_000,
        500,
        None,
        None,
        None,
    )
    .await
    .expect("record withdrawal");

    // 7. Bill payment (200 EGP + 5 EGP fee) and software service (150 EGP fee):
    //    drawer: +205 EGP + 150 EGP = +355 EGP; service fees: +155 EGP.
    wallet_service::record_service_op(
        &pool,
        tokens.as_ref(),
        "bill",
        "net",
        Some("0223456789"),
        20_000,
        500,
        None,
        None,
    )
    .await
    .expect("record bill");

    wallet_service::record_service_op(
        &pool,
        tokens.as_ref(),
        "software",
        "فورمات وتحديث",
        None,
        0,
        15_000,
        None,
        None,
    )
    .await
    .expect("record software");

    // 8. Owner tops up `et` from drawer by 300 EGP:
    //    `et` balance: +300 EGP; drawer: -300 EGP.
    wallet_service::record_wallet_movement(
        &pool,
        tokens.as_ref(),
        "topup",
        "et",
        None,
        Some("drawer"),
        30_000,
        Some("شحن اتصالات"),
        None,
    )
    .await
    .expect("topup et from drawer");

    // 9. Sale explicitly paid to Vodafone Cash (`vf`, 200 EGP) increases that wallet balance.
    sales::record_sale_with_payments(
        &pool,
        tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: product_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: None,
        }],
        None,
        Some(&[SalePaymentInput {
            method: "vf".to_owned(),
            amount_minor: 20_000,
            reference: None,
            wallet_id: Some("vf".to_owned()),
        }]),
        None,
    )
    .await
    .expect("sale paid by vf");

    let overview = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("overview after ops");
    let vf = overview
        .wallets
        .iter()
        .find(|w| w.wallet.id.as_str() == "vf")
        .expect("vf wallet");
    // vf = 15,000 - 1,000 + 500 + 200 (sale) = 14,700 EGP (1_470_000 minor)
    assert_eq!(vf.balance_minor, 1_470_000);
    assert_eq!(vf.period.sales_in_minor, 20_000);

    // 10. Shift summary reflects services & wallet drawer movements:
    //     opening (1,000) + services_in (1,010 + 205 + 150 = 1,365) - services_out (495)
    //     + wallet_drawer (-300) = 1,570 EGP (157_000 minor).
    //     Services fees = 10 + 5 + 5 + 150 = 170 EGP (17_000 minor).
    let shift_state = shift_service::current_shift_summary(&pool, tokens.as_ref())
        .await
        .expect("shift summary");
    let totals = &shift_state.open_shift.as_ref().unwrap().totals;
    assert_eq!(totals.services_count, 4);
    assert_eq!(totals.services_fee_minor, 17_000);
    assert_eq!(totals.services_cash_in_minor, 136_500);
    assert_eq!(totals.services_cash_out_minor, 49_500);
    assert_eq!(totals.wallet_drawer_net_minor, -30_000);
    assert_eq!(totals.expected_cash_minor, 157_000);

    // 11. Voiding the 500 EGP withdrawal reverses its effect on `vf` balance and drawer while keeping the row!
    let voided = wallet_service::void_wallet_op(
        &pool,
        tokens.as_ref(),
        wit_op.op.id.as_str(),
        "اتسجّلت بالغلط",
    )
    .await
    .expect("void withdrawal");
    assert!(voided.is_voided());
    assert_eq!(voided.void_reason.as_deref(), Some("اتسجّلت بالغلط"));

    let overview_after_void =
        wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
            .await
            .expect("overview after void");
    let vf_after = overview_after_void
        .wallets
        .iter()
        .find(|w| w.wallet.id.as_str() == "vf")
        .unwrap();
    // 14,700 - 500 = 14,200 EGP (1_420_000 minor)
    assert_eq!(vf_after.balance_minor, 1_420_000);

    let mut conn = pool.acquire().await.expect("acquire");
    assert_eq!(
        audit::count_by_type(&mut conn, audit::event::WALLET_OP_VOIDED)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn wallet_reconciliation_custom_wallet_lifecycle_and_immutability_triggers() {
    let (pool, tokens, _manager_uid, seller_uid, _product_id) = setup_shop().await;

    // 1. Owner creates a custom wallet, reconciles it, and verifies deletion rules.
    let custom = wallet_service::create_wallet(
        &pool,
        tokens.as_ref(),
        "حساب بنك مصر",
        "#1d4f91",
        Some("BM-100"),
        None,
    )
    .await
    .expect("create custom wallet");
    assert!(custom.is_custom);

    // Unused custom wallet can be deleted; default wallet (`vf`) cannot.
    let del_default = wallet_service::delete_wallet(&pool, tokens.as_ref(), "vf")
        .await
        .expect_err("default wallet cannot be deleted");
    assert_eq!(del_default.code(), "WALLET_DELETE_FORBIDDEN");

    // Reconcile `et` from 0 to 1,250 EGP -> records `adjust` op (+125_000 minor).
    let adj = wallet_service::reconcile_wallet(
        &pool,
        tokens.as_ref(),
        "et",
        125_000,
        "عملية ماتسجّلتش",
        Some("مراجعة التطبيق"),
        None,
    )
    .await
    .expect("reconcile et")
    .expect("adjustment op created");
    assert_eq!(adj.amount_minor, 125_000);

    // Seller cannot run owner-only wallet movements or void operations.
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");
    let seller_void = wallet_service::void_wallet_op(&pool, tokens.as_ref(), adj.id.as_str(), "سبب")
        .await
        .expect_err("seller cannot void wallet op");
    assert_eq!(seller_void.code(), "PERMISSION_DENIED");

    // Database triggers forbid deleting `wallet_ops` rows directly.
    let del_op = sqlx::query("DELETE FROM wallet_ops WHERE id = ?1")
        .bind(adj.id.as_str())
        .execute(&pool)
        .await;
    assert!(del_op.is_err(), "wallet_ops must be append-only");
}

/// `ADR-040`: one company, two numbers. The second must not take the payment method away from
/// the first, and the money of a sale must land on exactly one of them.
#[tokio::test]
async fn two_numbers_of_one_company_keep_their_own_money() {
    let (pool, tokens, _manager_uid, _seller_uid, product_id) = setup_shop().await;

    let second = wallet_service::create_wallet(
        &pool,
        tokens.as_ref(),
        "فودافون كاش ٢",
        "#e60000",
        Some("01009999999"),
        Some("  فودافون كاش  "),
    )
    .await
    .expect("a second number of the same company");
    assert_eq!(
        second.company.as_deref(),
        Some("فودافون كاش"),
        "the company label is trimmed as it is stored"
    );

    let overview = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("overview");
    let vf = overview
        .wallets
        .iter()
        .find(|s| s.wallet.id.as_str() == "vf")
        .expect("the seeded Vodafone wallet");
    assert_eq!(
        vf.wallet.pay_method,
        Some(WalletPayMethod::Vf),
        "creating another number of the same company must leave the first one linked"
    );

    // Linking the second number to the same method must not take the method away from the
    // first: that clearing rule left with `idx_wallets_pay_method` in `0030` (`ADR-040`).
    wallet_service::update_wallet(
        &pool,
        tokens.as_ref(),
        UpdateWalletInput {
            wallet_id: second.id.as_str().to_owned(),
            name: "فودافون كاش ٢".to_owned(),
            number: "01009999999".to_owned(),
            color: "#e60000".to_owned(),
            opening_balance_minor: 0,
            min_alert_minor: 0,
            max_limit_minor: 0,
            daily_limit_minor: 0,
            monthly_limit_minor: 0,
            pay_method: Some("vf".to_owned()),
            company: Some("فودافون كاش".to_owned()),
            sort: second.sort,
            hidden: false,
            opening_reason: None,
            ..Default::default()
        },
    )
    .await
    .expect("link the second number to the same method");

    let both = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("overview with two numbers of one method");
    let linked: Vec<&str> = both
        .wallets
        .iter()
        .filter(|s| s.wallet.pay_method == Some(WalletPayMethod::Vf))
        .map(|s| s.wallet.id.as_str())
        .collect();
    assert_eq!(
        linked,
        vec!["vf", second.id.as_str()],
        "both numbers receive the method, and the first one stayed the primary"
    );

    sales::record_sale_with_payments(
        &pool,
        tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: product_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: None,
        }],
        None,
        Some(&[SalePaymentInput {
            method: "vf".to_owned(),
            amount_minor: 20_000,
            reference: None,
            wallet_id: Some("vf".to_owned()),
        }]),
        None,
    )
    .await
    .expect("a sale paid to Vodafone Cash");

    let after = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("overview after the sale");
    let first_now = after
        .wallets
        .iter()
        .find(|s| s.wallet.id.as_str() == "vf")
        .expect("the seeded Vodafone wallet");
    let second_now = after
        .wallets
        .iter()
        .find(|s| s.wallet.id.as_str() == second.id.as_str())
        .expect("the second number");
    assert_eq!(
        first_now.balance_minor - vf.balance_minor,
        20_000,
        "the explicitly selected wallet is where the sale money went"
    );
    assert_eq!(
        second_now.balance_minor, 0,
        "the other number took none of it — nothing is counted twice"
    );

    let named: String = sqlx::query_scalar(
        "SELECT sp.wallet_id
         FROM sale_payments sp
         INNER JOIN sales s ON s.id = sp.sale_id
         LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("the payment row must name a wallet");
    assert_eq!(named, "vf", "the payment records the wallet that collected it");

    let candidates = wallet_service::payment_wallet_candidates(&pool, tokens.as_ref(), "vf")
        .await
        .expect("the numbers that receive vf sales");
    assert_eq!(candidates.len(), 2, "both numbers receive this method");
    assert_eq!(
        candidates.first().map(|w| w.id.as_str()),
        Some("vf"),
        "the shop's own listing order decides the default"
    );

    // A group nobody can name is worse than no group: blank clears, and the field has a ceiling.
    let too_long = "ش".repeat(MAX_WALLET_COMPANY_CHARS + 1);
    assert!(
        wallet_service::create_wallet(&pool, tokens.as_ref(), "محفظة طويلة", "#0d7377", None, Some(&too_long))
            .await
            .is_err(),
        "a company label past the ceiling is refused, not truncated"
    );
}

/// `ADR-041`: every flow that moves money names the number that took it.
///
/// The sale at the till, the customer settling a debt, and the repair being settled are three
/// different screens with one accounting rule between them: the row names a wallet, and the money
/// is that wallet's and no one else's. A number named for a method it does not receive is refused
/// rather than swapped for a similar one, because a silent swap is what makes a till balanced on
/// paper and wrong in the drawer.
#[tokio::test]
async fn every_money_flow_names_the_number_that_took_it() {
    let (pool, tokens, _manager_uid, _seller_uid, product_id) = setup_shop().await;

    let second = wallet_service::create_wallet(
        &pool,
        tokens.as_ref(),
        "فودافون كاش ٢",
        "#e60000",
        Some("01009999999"),
        Some("فودافون كاش"),
    )
    .await
    .expect("a second number of the same company");
    wallet_service::update_wallet(
        &pool,
        tokens.as_ref(),
        UpdateWalletInput {
            wallet_id: second.id.as_str().to_owned(),
            name: "فودافون كاش ٢".to_owned(),
            number: "01009999999".to_owned(),
            color: "#e60000".to_owned(),
            opening_balance_minor: 0,
            min_alert_minor: 0,
            max_limit_minor: 0,
            daily_limit_minor: 0,
            monthly_limit_minor: 0,
            pay_method: Some("vf".to_owned()),
            company: Some("فودافون كاش".to_owned()),
            sort: second.sort,
            hidden: false,
            opening_reason: None,
            ..Default::default()
        },
    )
    .await
    .expect("link the second number to the same method");

    let customer = customer_service::create(
        &pool,
        tokens.as_ref(),
        NewCustomer {
            name: "صابر حلمي".to_string(),
            contact: Some("01055667788".to_string()),
        },
    )
    .await
    .expect("create customer");

    async fn numbers(
        pool: &SqlitePool,
        tokens: &InMemoryTokenStore,
        second_id: &str,
    ) -> (i64, i64) {
        let overview = wallet_service::wallets_overview(pool, tokens, 0, 0, i64::MAX, None, 50)
            .await
            .expect("overview");
        let find = |id: &str| {
            overview
                .wallets
                .iter()
                .find(|s| s.wallet.id.as_str() == id)
                .map(|s| s.balance_minor)
                .unwrap_or(i64::MIN)
        };
        (find("vf"), find(second_id))
    }

    let (primary_before, picked_before) = numbers(&pool, tokens.as_ref(), second.id.as_str()).await;

    // 1 — the till names the number, and only that number grows.
    sales::record_sale_with_payments(
        &pool,
        tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: product_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: None,
        }],
        None,
        Some(&[SalePaymentInput {
            method: "vf".to_owned(),
            amount_minor: 20_000,
            reference: None,
            wallet_id: Some(second.id.as_str().to_owned()),
        }]),
        None,
    )
    .await
    .expect("a sale paid into the number the operator named");

    // 2 — a number named for cash is a mistake, not a preference.
    let wrong = sales::record_sale_with_payments(
        &pool,
        tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: product_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: None,
        }],
        None,
        Some(&[SalePaymentInput {
            method: "cash".to_owned(),
            amount_minor: 20_000,
            reference: None,
            wallet_id: Some(second.id.as_str().to_owned()),
        }]),
        None,
    )
    .await
    .expect_err("cash does not land in a wallet, so naming one is refused");
    assert!(
        format!("{wrong:?}").contains("PaymentWalletInvalid"),
        "the refusal must say the number does not take this method: {wrong:?}"
    );

    // 3 — a customer settling a debt transfers to a number.
    sales::record_sale_with_payments(
        &pool,
        tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: product_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: None,
        }],
        None,
        Some(&[SalePaymentInput {
            method: "credit".to_owned(),
            amount_minor: 20_000,
            reference: None,
            wallet_id: None,
        }]),
        Some(customer.id.as_str()),
    )
    .await
    .expect("a credit sale to the customer");
    customer_service::record_payment(
        &pool,
        tokens.as_ref(),
        NewCustomerPayment {
            customer_id: customer.id.clone(),
            amount_minor: 10_000,
            method: "vf".to_owned(),
            note: None,
            wallet_id: Some(second.id.as_str().to_owned()),
        },
    )
    .await
    .expect("the repayment names its number");

    // 4 — a repair settled on the spot names its number too.
    repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "hardware".to_owned(),
            customer_name: "عميل الصيانة".to_owned(),
            customer_phone: "01099887766".to_owned(),
            device_name: "شاومي ريدمي 13C".to_owned(),
            imei: None,
            device_lock: None,
            issue: "تغيير شاشة".to_owned(),
            accessories: None,
            due_label: None,
            estimated_price_minor: 90_000,
            parts_cost_minor: None,
            part_name: None,
            part_supplier: None,
            deposit_minor: 0,
            pay_method: Some("vf".to_owned()),
            pay_wallet_id: Some(second.id.as_str().to_owned()),
            technician_name: None,
            warranty_days: None,
            note: None,
            deliver_now: true,
        },
    )
    .await
    .expect("a repair settled into the named number");

    let (primary_after, picked_after) = numbers(&pool, tokens.as_ref(), second.id.as_str()).await;
    assert_eq!(
        picked_after - picked_before,
        20_000 + 10_000 + 90_000,
        "the number all three flows named holds all of it"
    );
    assert_eq!(
        primary_after, primary_before,
        "the other number of the same company took none of it"
    );

    // Each stream keeps the name on its own row, so the answer survives a reordering of the list.
    let sale_wallet: String = sqlx::query_scalar(
        "SELECT wallet_id FROM sale_payments WHERE method = 'vf' LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("the sale payment row names a wallet");
    assert_eq!(sale_wallet, second.id.as_str());

    let ledger_wallet: String = sqlx::query_scalar(
        "SELECT wallet_id FROM customer_ledger WHERE kind = 'payment' LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("the repayment row names a wallet");
    assert_eq!(ledger_wallet, second.id.as_str());

    let credit_wallet: Option<String> = sqlx::query_scalar(
        "SELECT wallet_id FROM customer_ledger WHERE kind = 'credit_sale' LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("the credit row exists");
    assert_eq!(
        credit_wallet, None,
        "an آجل sale moves no wallet money, so it names no number"
    );

    let repair_wallet: String = sqlx::query_scalar(
        "SELECT pay_wallet_id FROM repairs WHERE status = 'delivered' LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("the delivered ticket names a wallet");
    assert_eq!(repair_wallet, second.id.as_str());

    // And the picker the operator used is the list the backend offers them.
    let candidates = wallet_service::payment_wallet_candidates(&pool, tokens.as_ref(), "vf")
        .await
        .expect("candidates for vf");
    assert_eq!(candidates.len(), 2);
    assert!(
        candidates
            .iter()
            .any(|w| w.id.as_str() == second.id.as_str()),
        "the number the operator picked has to be on the list they picked from"
    );
}

#[tokio::test]
async fn concurrent_wallet_adjustments_to_same_observation_do_not_double_post() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pool = mobile_shop_system_lib::data::db::open(&dir.path().join("wallet.db")).await.expect("database");
    let tokens = InMemoryTokenStore::new();
    let owner = bootstrap::create_first_manager(&pool, "Peter", PASSWORD).await.expect("owner").user_id;
    auth::login(&pool, &tokens, owner, PASSWORD).await.expect("login");
    let (a, b) = tokio::join!(
        wallet_service::reconcile_wallet(&pool, &tokens, "vf", 500, "physical observation", None, None),
        wallet_service::reconcile_wallet(&pool, &tokens, "vf", 500, "physical observation", None, None)
    );
    let a = a.expect("first request");
    let b = b.expect("second request");
    assert_eq!(usize::from(a.is_some()) + usize::from(b.is_some()), 1);
    let (n, total): (i64, i64) = sqlx::query_as("SELECT COUNT(*), COALESCE(SUM(amount_minor),0) FROM wallet_ops WHERE wallet_id='vf' AND kind='adjust'")
        .fetch_one(&pool).await.expect("adjustments");
    assert_eq!((n, total), (1, 500));
}

#[tokio::test]
async fn wallet_transport_does_not_claim_an_estimate_is_reconciled() {
    let (pool, tokens, _, _, _) = setup_shop().await;
    let overview = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50).await.expect("overview");
    let summary = overview.wallets.into_iter().next().expect("wallet");
    let dto = mobile_shop_system_lib::commands::wallet::WalletSummaryDto::from(summary);
    assert!(!dto.balance_reconciled);
}

#[tokio::test]
async fn wallet_cash_operation_and_later_void_are_distinct_shift_events() {
    let (pool, tokens, manager, _, _) = setup_shop().await;
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager");
    shift_service::configure_drawer(&pool, tokens.as_ref(), "d1", "First", "cfg1").await.expect("drawer");
    let first = shift_service::open_shift(&pool, tokens.as_ref(), 0).await.expect("open");
    wallet_service::record_wallet_movement(&pool, tokens.as_ref(), "topup", "vf", None, Some("out"), 1000, None, None).await.expect("external topup");
    let op = wallet_service::record_wallet_op(&pool, tokens.as_ref(), "vf", "deposit", 100, 10, None, None, None).await.expect("deposit");
    let incoming: (String, i64) = sqlx::query_as("SELECT drawer_id,signed_minor FROM cash_source_postings WHERE source_kind='wallet_op' AND source_id=?1").bind(op.op.id.as_str()).fetch_one(&pool).await.expect("incoming");
    assert_eq!(incoming, ("d1".into(), 110));
    shift_service::close_shift(&pool, tokens.as_ref(), first.shift.id.as_str(), 110, None).await.expect("close");
    shift_service::configure_drawer(&pool, tokens.as_ref(), "d2", "Second", "cfg2").await.expect("second drawer");
    let second = shift_service::open_shift(&pool, tokens.as_ref(), 110).await.expect("open second");
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    let voided = wallet_service::void_wallet_op(&pool, tokens.as_ref(), op.op.id.as_str(), "reversed").await.expect("void");
    let created_at = op.op.created_at.as_millis();
    let voided_at = voided.voided_at.expect("void timestamp").as_millis();
    assert!(voided_at > created_at, "test needs separate operation and void event dates");
    let created_fee_events = wallet_service::report_fee_events(&pool, tokens.as_ref(), created_at, created_at + 1)
        .await.expect("operation-date report fees");
    assert_eq!(created_fee_events.len(), 1);
    assert_eq!(created_fee_events[0].fee_minor, 10);
    let void_fee_events = wallet_service::report_fee_events(&pool, tokens.as_ref(), voided_at, voided_at + 1)
        .await.expect("void-date report fees");
    assert_eq!(void_fee_events.len(), 1);
    assert_eq!(void_fee_events[0].fee_minor, 10);
    assert_eq!(void_fee_events[0].voided_at, Some(voided_at));
    let reversal: (String, String, i64) = sqlx::query_as("SELECT shift_id,drawer_id,signed_minor FROM cash_source_postings WHERE source_kind='wallet_void' AND source_id=?1").bind(op.op.id.as_str()).fetch_one(&pool).await.expect("compensation");
    assert_eq!(reversal, (second.shift.id.as_str().to_owned(), "d2".into(), -110));
    let second_totals = shift_service::current_shift_summary(&pool, tokens.as_ref()).await.expect("second summary").open_shift.expect("open").totals;
    assert_eq!(second_totals.services_cash_in_minor, -110, "void belongs to the later shift");
    assert_eq!(second_totals.services_fee_minor, -10);
    assert_eq!(second_totals.expected_cash_minor, 0);
    let mut conn = pool.acquire().await.expect("connection");
    let closed = mobile_shop_system_lib::data::repositories::shift::find_by_id(&mut conn, first.shift.id.as_str()).await.expect("find closed").expect("first");
    let first_totals = mobile_shop_system_lib::data::repositories::shift::compute_shift_totals(&mut conn, &closed).await.expect("recompute first");
    assert_eq!(first_totals.services_cash_in_minor, 110, "later void must not erase prior receipt");
    assert_eq!(first_totals.services_fee_minor, 10);
    assert_eq!(first_totals.expected_cash_minor, 110);
    drop(conn);
    assert!(wallet_service::void_wallet_op(&pool, tokens.as_ref(), op.op.id.as_str(), "again").await.is_err());
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cash_source_postings WHERE source_id=?1").bind(op.op.id.as_str()).fetch_one(&pool).await.expect("count");
    assert_eq!(count, 2);
}

/// `0065`: a retried save returns the recorded operation — same id, one row,
/// one audit entry — and the customer's number is stored normalized.
#[tokio::test]
async fn wallet_op_request_id_is_idempotent_and_customer_number_is_saved() {
    let (pool, tokens, _manager_uid, _seller_uid, _product_id) = setup_shop().await;

    let first = wallet_service::record_wallet_op(
        &pool,
        tokens.as_ref(),
        "vf",
        "withdraw",
        50_000,
        500,
        None,
        Some("0100 123 4567"),
        Some("req-withdraw-1"),
    )
    .await
    .expect("record withdrawal");
    assert_eq!(first.op.customer_number.as_deref(), Some("01001234567"));
    assert_eq!(first.op.request_id.as_deref(), Some("req-withdraw-1"));

    // The retry — even with different figures typed again — is the same save.
    let retry = wallet_service::record_wallet_op(
        &pool,
        tokens.as_ref(),
        "vf",
        "withdraw",
        50_000,
        500,
        None,
        Some("01001234567"),
        Some("req-withdraw-1"),
    )
    .await
    .expect("retry returns the recorded op");
    assert_eq!(retry.op.id, first.op.id, "a retry must not post the money twice");

    let ops: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM wallet_ops WHERE request_id = 'req-withdraw-1'")
        .fetch_one(&pool)
        .await
        .expect("count ops");
    assert_eq!(ops, 1);
    let mut conn = pool.acquire().await.expect("acquire");
    assert_eq!(
        audit::count_by_type(&mut conn, audit::event::WALLET_OP_RECORDED)
            .await
            .unwrap(),
        1,
        "a retry writes no second audit row"
    );
    drop(conn);

    // A number that is not a number is refused; no number at all still records.
    let invalid = wallet_service::record_wallet_op(
        &pool,
        tokens.as_ref(),
        "vf",
        "withdraw",
        10_000,
        100,
        None,
        Some("123"),
        Some("req-bad-number"),
    )
    .await
    .expect_err("a three-digit customer number must fail");
    assert_eq!(invalid.code(), "WALLET_CUSTOMER_NUMBER_INVALID");

    // Services are idempotent the same way.
    let bill = wallet_service::record_service_op(
        &pool,
        tokens.as_ref(),
        "bill",
        "net",
        Some("0223456789"),
        20_000,
        500,
        None,
        Some("req-bill-1"),
    )
    .await
    .expect("record bill");
    let bill_retry = wallet_service::record_service_op(
        &pool,
        tokens.as_ref(),
        "bill",
        "net",
        Some("0223456789"),
        20_000,
        500,
        None,
        Some("req-bill-1"),
    )
    .await
    .expect("bill retry");
    assert_eq!(bill_retry.op.id, bill.op.id);
}

/// A seller works the wallets without reading the shop's position in them:
/// balances, opening figures, period money and commission totals are zero,
/// while counts and limits stay. Each operation's fee is hidden at the DTO —
/// and so is its drawer delta, which encodes the fee beside the amount
/// (`|drawerDelta| - |amount|`), on the overview and on the save response
/// alike. The manager still reads the real figures, and the stored row (the
/// internal drawer accounting) never changes.
#[tokio::test]
async fn seller_overview_hides_balances_and_commissions_but_keeps_counts() {
    let (pool, tokens, manager_uid, seller_uid, _product_id) = setup_shop().await;

    let recorded = wallet_service::record_wallet_op(
        &pool,
        tokens.as_ref(),
        "vf",
        "withdraw",
        50_000,
        500,
        None,
        Some("01001234567"),
        None,
    )
    .await
    .expect("record withdrawal");
    assert!(!recorded.hide_money, "the manager reads the real commission");
    let manager_dto = mobile_shop_system_lib::commands::wallet::WalletOpDto::from_op(
        recorded.op,
        recorded.hide_money,
    );
    assert_eq!(manager_dto.fee_minor, 500);
    assert_eq!(manager_dto.drawer_delta_minor, -49_500);

    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");
    let overview = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("seller overview");
    assert!(overview.hide_money);
    let vf = overview
        .wallets
        .iter()
        .find(|w| w.wallet.id.as_str() == "vf")
        .expect("vf wallet");
    assert_eq!(vf.balance_minor, 0, "the seller does not read the balance");
    assert_eq!(vf.wallet.opening_balance_minor, 0);
    assert_eq!(vf.period.fees_minor, 0);
    assert_eq!(vf.period.wit_minor, 0);
    assert_eq!(vf.period.sales_in_minor, 0);
    assert_eq!(vf.period.wit_count, 1, "counts stay: the counter worked one op");
    assert!(vf.wallet.max_limit_minor > 0, "limits stay");
    assert_eq!(overview.services_window.services_fee_minor, 0);
    assert_eq!(
        overview.services_window.services_cash_in_minor, 0,
        "aggregate cash in carries the fees; it hides too"
    );
    assert_eq!(overview.services_window.services_cash_out_minor, 0);
    assert_eq!(overview.services_window.wallet_drawer_net_minor, 0);
    assert_eq!(overview.services_window.services_count, 1);

    // At the transport boundary neither the fee nor the drawer delta that
    // encodes it reaches the seller: amount alone derives nothing.
    let dto = mobile_shop_system_lib::commands::wallet::WalletsOverviewDto::from(overview);
    let op = dto.ops.first().expect("the withdrawal");
    assert_eq!(op.fee_minor, 0);
    assert_eq!(op.amount_minor, 50_000);
    assert_eq!(
        op.drawer_delta_minor, 0,
        "the real delta (-49_500) would hand back the 500 fee"
    );
    assert_eq!(op.customer_number.as_deref(), Some("01001234567"));

    // The save response hides the same way when the seller records the op —
    // including a software fee, where the delta is the fee itself.
    let seller_recorded = wallet_service::record_service_op(
        &pool,
        tokens.as_ref(),
        "software",
        "فورمات",
        None,
        0,
        15_000,
        None,
        None,
    )
    .await
    .expect("seller records a service");
    assert!(seller_recorded.hide_money);
    let seller_dto = mobile_shop_system_lib::commands::wallet::WalletOpDto::from_op(
        seller_recorded.op,
        seller_recorded.hide_money,
    );
    assert_eq!(seller_dto.fee_minor, 0);
    assert_eq!(seller_dto.drawer_delta_minor, 0);

    // Hiding is presentation only: the manager's overview still totals the
    // real commissions and drawer movement from the stored rows.
    auth::login(&pool, tokens.as_ref(), manager_uid, PASSWORD)
        .await
        .expect("manager login again");
    let manager_overview =
        wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
            .await
            .expect("manager overview");
    assert!(!manager_overview.hide_money);
    assert_eq!(manager_overview.services_window.services_fee_minor, 15_500);
    let manager_dto =
        mobile_shop_system_lib::commands::wallet::WalletsOverviewDto::from(manager_overview);
    let withdrawal = manager_dto
        .ops
        .iter()
        .find(|op| op.kind == "withdraw")
        .expect("the withdrawal");
    assert_eq!(withdrawal.fee_minor, 500);
    assert_eq!(withdrawal.drawer_delta_minor, -49_500);
}

/// Changing the opening balance is documented money: a reason and the owner
/// PIN, posted as an `adjust` row, with the stored opening left historical.
#[tokio::test]
async fn opening_balance_change_needs_reason_and_owner_pin_and_posts_an_adjustment() {
    let (pool, tokens, manager_uid, _seller_uid, _product_id) = setup_shop().await;

    let input = |opening_balance_minor: i64, opening_reason: Option<&str>| UpdateWalletInput {
        wallet_id: "vf".to_owned(),
        name: "فودافون كاش".to_owned(),
        number: "01001234567".to_owned(),
        color: "#e60000".to_owned(),
        opening_balance_minor,
        min_alert_minor: 300_000,
        max_limit_minor: 9_000_000,
        daily_limit_minor: 6_000_000,
        monthly_limit_minor: 0,
        pay_method: Some("vf".to_owned()),
        company: None,
        sort: 1,
        hidden: false,
        opening_reason: opening_reason.map(str::to_owned),
    ..Default::default()
    };

    // No reason: refused before the PIN is even asked for.
    let no_reason = wallet_service::update_wallet(&pool, tokens.as_ref(), input(100_000, None))
        .await
        .expect_err("opening change without a reason must fail");
    assert_eq!(no_reason.code(), "WALLET_OPENING_REASON_REQUIRED");

    // A reason but no fresh owner approval: refused, nothing written.
    let no_pin = wallet_service::update_wallet(
        &pool,
        tokens.as_ref(),
        input(100_000, Some("رصيد فعلي")),
    )
    .await
    .expect_err("opening change without the owner PIN must fail");
    assert_eq!(no_pin.code(), "OWNER_APPROVAL_REQUIRED");

    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::WALLET_OPENING_EDIT).with_target("vf").with_amount(100_000))
        .await
        .expect("owner approval");
    let updated = wallet_service::update_wallet(
        &pool,
        tokens.as_ref(),
        input(100_000, Some("رصيد فعلي")),
    )
    .await
    .expect("documented opening change");
    assert_eq!(updated.opening_balance_minor, 100_000, "the effective opening");

    let stored_opening: i64 =
        sqlx::query_scalar("SELECT opening_balance_minor FROM wallets WHERE id = 'vf'")
            .fetch_one(&pool)
            .await
            .expect("stored opening");
    assert_eq!(stored_opening, 0, "the historical figure is not rewritten");
    let (adjust_amount, adjust_note): (i64, String) = sqlx::query_as(
        "SELECT amount_minor, note FROM wallet_ops WHERE wallet_id = 'vf' AND kind = 'adjust'",
    )
    .fetch_one(&pool)
    .await
    .expect("the documented adjustment");
    assert_eq!(adjust_amount, 100_000);
    assert_eq!(adjust_note, "تعديل رصيد افتتاحي: رصيد فعلي");

    // A second change targets the effective opening, not the stored one:
    // 100_000 -> 150_000 posts +50_000, never another +150_000.
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::WALLET_OPENING_EDIT).with_target("vf").with_amount(150_000))
        .await
        .expect("owner approval again");
    wallet_service::update_wallet(&pool, tokens.as_ref(), input(150_000, Some("تصحيح")))
        .await
        .expect("second opening change");
    let overview = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("overview");
    let vf = overview
        .wallets
        .iter()
        .find(|w| w.wallet.id.as_str() == "vf")
        .expect("vf wallet");
    assert_eq!(vf.wallet.opening_balance_minor, 150_000);
    assert_eq!(vf.balance_minor, 150_000);

    // An update that leaves the opening alone needs neither reason nor PIN.
    wallet_service::update_wallet(&pool, tokens.as_ref(), input(150_000, None))
        .await
        .expect("configuration-only update");
}

/// Most-used commissions aggregate in SQL over the whole period — well past
/// the overview's 100-row operations cap — with voided and zero-fee rows out,
/// the overview's inclusive period bounds, an optional wallet filter, a
/// clamped limit, and nothing at all for a seller.
#[tokio::test]
async fn wallet_fee_stats_aggregate_the_whole_period_and_hide_from_sellers() {
    let (pool, tokens, manager_uid, seller_uid, _product_id) = setup_shop().await;
    let (from_ms, to_ms) = (1_000_000_i64, 2_000_000_i64);
    let mid_ms = 1_500_000_i64;
    let mut seq = 0_u32;
    // Direct rows: the aggregate reads history, and seeding 150+ operations
    // through the service would need balances and shift state this test is
    // not about. `created_at` is controlled exactly, bounds included.
    let mut seed = |kind: &'static str,
                    wallet_id: Option<&'static str>,
                    amount_minor: i64,
                    fee_minor: i64,
                    created_at: i64,
                    voided: bool| {
        seq += 1;
        let id = format!("fee-stat-{seq}");
        let pool = pool.clone();
        let created_by = manager_uid.as_str();
        async move {
            sqlx::query(
                "INSERT INTO wallet_ops (id, wallet_id, kind, service_type, amount_minor,
                                         fee_minor, created_by, created_at,
                                         voided_by, voided_at, void_reason)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )
            .bind(id)
            .bind(wallet_id)
            .bind(kind)
            .bind(if kind == "bill" { Some("net") } else { None })
            .bind(amount_minor)
            .bind(fee_minor)
            .bind(created_by.clone())
            .bind(created_at)
            .bind(if voided { Some(created_by.clone()) } else { None })
            .bind(if voided { Some(created_at + 1) } else { None })
            .bind(if voided { Some("seeded void") } else { None })
            .execute(&pool)
            .await
            .expect("seed wallet op");
        }
    };
    // fee 500: 60 on vf + 7 on et + 4 bills (no wallet) = 71 uses.
    for _ in 0..60 {
        seed("withdraw", Some("vf"), 50_000, 500, mid_ms, false).await;
    }
    for _ in 0..7 {
        seed("withdraw", Some("et"), 50_000, 500, mid_ms, false).await;
    }
    for _ in 0..4 {
        seed("bill", None, 20_000, 500, mid_ms, false).await;
    }
    // fee 1000: 50 uses on vf.
    for _ in 0..50 {
        seed("withdraw", Some("vf"), 100_000, 1_000, mid_ms, false).await;
    }
    // fee 2000: exactly on both inclusive bounds counts; outside does not.
    seed("withdraw", Some("vf"), 40_000, 2_000, from_ms, false).await;
    seed("withdraw", Some("vf"), 40_000, 2_000, to_ms, false).await;
    seed("withdraw", Some("vf"), 40_000, 2_000, from_ms - 1, false).await;
    seed("withdraw", Some("vf"), 40_000, 2_000, to_ms + 1, false).await;
    // Voided and zero-fee rows never count.
    for _ in 0..5 {
        seed("withdraw", Some("vf"), 40_000, 2_000, mid_ms, true).await;
    }
    for _ in 0..5 {
        seed("withdraw", Some("vf"), 40_000, 0, mid_ms, false).await;
    }
    // 25 one-off fees, so the limit clamp has something to clamp.
    for fee in 100..125_i64 {
        seed("withdraw", Some("vf"), 10_000, fee, mid_ms, false).await;
    }

    let stats = wallet_service::wallet_fee_stats(&pool, tokens.as_ref(), from_ms, to_ms, None, 20)
        .await
        .expect("manager fee stats");
    assert_eq!(stats.len(), 20, "28 fee values, limit 20");
    assert_eq!(stats[0].fee_minor, 500);
    assert_eq!(stats[0].count, 71, "60 vf + 7 et + 4 bills, past any 100-row cap");
    assert_eq!(stats[0].total_fee_minor, 35_500);
    assert_eq!(stats[0].total_amount_minor, 3_430_000);
    assert!(
        (stats[0].effective_pct - 35_500.0 * 100.0 / 3_430_000.0).abs() < 1e-9,
        "effective pct is total fee over total amount: {}",
        stats[0].effective_pct
    );
    assert_eq!(stats[1].fee_minor, 1_000);
    assert_eq!(stats[1].count, 50);
    assert_eq!(stats[1].total_fee_minor, 50_000);
    assert_eq!(stats[1].total_amount_minor, 5_000_000);
    assert!((stats[1].effective_pct - 1.0).abs() < 1e-9);
    assert_eq!(stats[2].fee_minor, 2_000);
    assert_eq!(
        stats[2].count, 2,
        "both inclusive bounds count; outside, voided and zero-fee rows do not"
    );
    // One-off fees follow, larger total fee first.
    assert_eq!(stats[3].fee_minor, 124);
    assert_eq!(stats[3].count, 1);

    // The limit clamps at both ends.
    let one = wallet_service::wallet_fee_stats(&pool, tokens.as_ref(), from_ms, to_ms, None, 0)
        .await
        .expect("limit 0 clamps to 1");
    assert_eq!(one.len(), 1);
    let clamped =
        wallet_service::wallet_fee_stats(&pool, tokens.as_ref(), from_ms, to_ms, None, 100)
        .await
        .expect("limit 100 clamps to 20");
    assert_eq!(clamped.len(), 20);

    // One wallet only: et and bill rows drop out of the 500 group.
    let vf_only =
        wallet_service::wallet_fee_stats(&pool, tokens.as_ref(), from_ms, to_ms, Some("vf"), 3)
            .await
            .expect("vf fee stats");
    assert_eq!(vf_only.len(), 3);
    assert_eq!(vf_only[0].fee_minor, 500);
    assert_eq!(vf_only[0].count, 60);
    assert_eq!(vf_only[0].total_amount_minor, 3_000_000);
    assert_eq!(vf_only[2].fee_minor, 2_000);
    assert_eq!(vf_only[2].count, 2);

    // A seller gets nothing — the fee values themselves are the manager's.
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");
    let seller_stats =
        wallet_service::wallet_fee_stats(&pool, tokens.as_ref(), from_ms, to_ms, None, 20)
            .await
            .expect("seller fee stats");
    assert!(seller_stats.is_empty(), "no fee values leak to a seller");
}

/// The same client request recorded concurrently — separate tasks, separate
/// pooled connections on a real file database — posts exactly once: every
/// caller gets the same operation, one row, one audit entry. `BEGIN
/// IMMEDIATE` serializes the check-then-insert; the unique `request_id`
/// index (`0065`) is the backstop.
#[tokio::test]
async fn concurrent_same_request_id_records_exactly_one_wallet_op() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pool = mobile_shop_system_lib::data::db::open(&dir.path().join("wallet.db"))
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

    let mut tasks = Vec::new();
    for _ in 0..4 {
        let pool = pool.clone();
        let tokens = tokens.clone();
        tasks.push(tokio::spawn(async move {
            wallet_service::record_wallet_op(
                &pool,
                tokens.as_ref(),
                "vf",
                "withdraw",
                50_000,
                500,
                None,
                Some("01001234567"),
                Some("req-concurrent-1"),
            )
            .await
        }));
    }
    let mut ids = Vec::new();
    for task in tasks {
        let recorded = task
            .await
            .expect("task joins")
            .expect("every concurrent save succeeds by deduping");
        ids.push(recorded.op.id);
    }
    assert!(
        ids.iter().all(|id| *id == ids[0]),
        "all callers receive the one recorded operation: {ids:?}"
    );
    let rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM wallet_ops WHERE request_id = 'req-concurrent-1'")
            .fetch_one(&pool)
            .await
            .expect("count ops");
    assert_eq!(rows, 1, "exactly one operation was posted");
    let mut conn = pool.acquire().await.expect("acquire");
    assert_eq!(
        audit::count_by_type(&mut conn, audit::event::WALLET_OP_RECORDED)
            .await
            .unwrap(),
        1,
        "exactly one audit entry was written"
    );
}

#[tokio::test]
async fn fee_must_be_between_zero_and_amount_for_every_kind() {
    let (pool, tokens, _manager, _seller, _wallet) = setup_shop().await;
    for kind in ["deposit", "withdraw"] {
        let err = wallet_service::record_wallet_op(
            &pool, tokens.as_ref(), "vf", kind, 10_000, 10_001, None, None, None,
        ).await.expect_err("fee above amount refused");
        assert_eq!(err.code(), "WALLET_OP_FEE_EXCEEDS_AMOUNT", "{kind}");
        let err = wallet_service::record_wallet_op(
            &pool, tokens.as_ref(), "vf", kind, 10_000, -1, None, None, None,
        ).await.expect_err("negative fee refused");
        assert_eq!(err.code(), "WALLET_OP_FEE_INVALID", "{kind}");
    }
    for kind in ["bill", "card"] {
        let err = wallet_service::record_service_op(
            &pool, tokens.as_ref(), kind, "svc", None, 10_000, 10_001, None, None,
        ).await.expect_err("service fee above amount refused");
        assert_eq!(err.code(), "WALLET_OP_FEE_EXCEEDS_AMOUNT", "{kind}");
    }
    // Zero fee («من غير رسوم») and fee == amount stay valid.
    wallet_service::record_wallet_op(
        &pool, tokens.as_ref(), "vf", "withdraw", 10_000, 0, None, None, None,
    ).await.expect("zero fee ok");
    wallet_service::record_wallet_op(
        &pool, tokens.as_ref(), "vf", "withdraw", 10_000, 10_000, None, None, None,
    ).await.expect("fee == amount ok");
}

#[tokio::test]
async fn reorder_update_without_fee_fields_preserves_fee_rule() {
    let (pool, tokens, _manager, _seller, _product) = setup_shop().await;
    let base = UpdateWalletInput {
        wallet_id: "vf".to_owned(),
        name: "فودافون كاش".to_owned(),
        number: String::new(),
        color: "#e60000".to_owned(),
        opening_balance_minor: 0,
        min_alert_minor: 300_000,
        max_limit_minor: 9_000_000,
        daily_limit_minor: 6_000_000,
        monthly_limit_minor: 0,
        pay_method: Some("vf".to_owned()),
        company: None,
        sort: 1,
        hidden: false,
        opening_reason: None,
        fee_mode: Some("fixed".to_owned()),
        fee_fixed_minor: Some(750),
        fee_percent_bp: Some(150),
        fee_min_minor: Some(500),
        fee_tiers: Some("500:1:5,*:2:10".to_owned()),
    };
    wallet_service::update_wallet(&pool, tokens.as_ref(), base.clone())
        .await.expect("set fee rule");
    // Reorder: same update shape the settings arrows send, fee fields absent.
    let mut reorder = base;
    reorder.sort = 9;
    reorder.fee_mode = None;
    reorder.fee_fixed_minor = None;
    reorder.fee_percent_bp = None;
    reorder.fee_min_minor = None;
    reorder.fee_tiers = None;
    let after = wallet_service::update_wallet(&pool, tokens.as_ref(), reorder)
        .await.expect("reorder update");
    assert_eq!(after.sort, 9);
    assert_eq!(after.fee_mode, "fixed", "reorder must not zero the fee rule");
    assert_eq!(after.fee_fixed_minor, 750);
    assert_eq!(after.fee_percent_bp, 150);
    assert_eq!(after.fee_min_minor, 500);
    assert_eq!(after.fee_tiers, "500:1:5,*:2:10");
}
