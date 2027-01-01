//! Plan item 2.1 (`ADR-031`): Repairs & Software (`الصيانة والسوفت وير`) +
//! customer credit repayment wallet balance sync.

use std::sync::Arc;

use super::{fresh, PASSWORD};
use mobile_shop_system_lib::domain::catalog::Disposition;
use mobile_shop_system_lib::domain::customer::{NewCustomer, NewCustomerPayment};
use mobile_shop_system_lib::domain::identity::{approval_kind, ApprovalOperation, Role, Sensitivity, UserId};
use mobile_shop_system_lib::domain::sales::SalePaymentInput;
use mobile_shop_system_lib::services::catalog::product::{self as catalog, NewProduct};
use mobile_shop_system_lib::services::catalog::CatalogContext;
use mobile_shop_system_lib::services::customer as customer_service;
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session, users};
use mobile_shop_system_lib::services::inventory::stock as inventory;
use mobile_shop_system_lib::services::repair::{
    self as repair_service, CreateRepairInput, CustomerApprovalInput, DeliverRepairInput,
    UpdateRepairStatusInput,
};
use mobile_shop_system_lib::services::sales::{self as sales, SaleLineWithUnitInput};
use mobile_shop_system_lib::services::shift as shift_service;
use mobile_shop_system_lib::services::wallet::{self as wallet_service, UpdateWalletInput};
use sqlx::SqlitePool;

async fn setup_shop_for_repairs() -> (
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
    let item = catalog::create(
        &ctx,
        &manager_session,
        NewProduct {
            name: "Samsung A15 Screen".to_owned(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(900_00),
            category: None,
        },
    )
    .await
    .expect("create product");
    let product_id = item.id.as_str().to_string();

    inventory::receive(
        &pool,
        tokens.as_ref(),
        &product_id,
        10,
        500_00,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive stock");

    (pool, tokens, manager_uid, seller_uid, product_id)
}

#[tokio::test]
async fn hardware_and_software_repairs_track_kanban_stages_and_separate_money_buckets() {
    let (pool, tokens, manager_uid, seller_uid, _product_id) = setup_shop_for_repairs().await;

    // 1. Hardware ticket #1: Samsung A54 screen replacement with 500 EGP cash deposit
    //    assigned to hardware technician "م. حسن".
    let hw1 = repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "hardware".to_owned(),
            customer_name: "أحمد عبد العزيز".to_owned(),
            customer_phone: "01012345678".to_owned(),
            device_name: "سامسونج A54".to_owned(),
            imei: Some("356789012345678".to_owned()),
            device_lock: Some("رمز 2580".to_owned()),
            issue: "تغيير شاشة أصلية".to_owned(),
            accessories: Some("جراب + شريحة".to_owned()),
            due_label: Some("النهارده".to_owned()),
            estimated_price_minor: 3200_00,
            parts_cost_minor: Some(2100_00),
            part_name: None,
            part_supplier: None,
            deposit_minor: 500_00,
            pay_method: Some("cash".to_owned()),
            technician_name: Some("م. حسن".to_owned()),
            warranty_days: Some(30),
            note: Some("العميل مستعجل".to_owned()),
            deliver_now: false,
            pay_wallet_id: None,
        },
    )
    .await
    .expect("create hardware ticket");

    assert_eq!(hw1.ticket_no, "R-1001");
    assert_eq!(hw1.service_kind, "hardware");
    assert_eq!(hw1.status, "received");
    assert_eq!(hw1.collected_minor, 500_00);
    assert_eq!(hw1.remaining_minor, 2700_00);

    // Move hardware ticket across Kanban stages: received -> diagnosing -> waiting -> ready
    for stage in ["diagnosing", "waiting", "ready"] {
        let moved = repair_service::update_repair_status(
            &pool,
            tokens.as_ref(),
            UpdateRepairStatusInput { waiting_reason: None, 
                id: hw1.id.clone(),
                status: stage.to_owned(),
                technician_name: None,
                estimated_price_minor: None,
                parts_cost_minor: None,
                part_name: None,
                part_supplier: None,
                note: None,
            },
        )
        .await
        .expect("update status");
        assert_eq!(moved.status, stage);
    }

    // Deliver hardware ticket: final price 3,200 EGP, parts cost 2,100 EGP, remaining 2,700 EGP paid in cash.
    let hw1_deliv = repair_service::deliver_repair(
        &pool,
        tokens.as_ref(),
        DeliverRepairInput { refund_pay_method: None, refund_wallet_id: None, confirm_part_lines: None, customer_approval: None, 
            id: hw1.id.clone(),
            final_price_minor: 3200_00,
            parts_cost_minor: Some(2100_00),
            pay_method: "cash".to_owned(),
            technician_name: Some("م. حسن".to_owned()),
            warranty_days: Some(30),
            note: Some("تم التسليم وتجربة الشاشة".to_owned()),
            pay_wallet_id: None,
        },
    )
    .await
    .expect("deliver hardware ticket");
    assert_eq!(hw1_deliv.status, "delivered");
    assert_eq!(hw1_deliv.collected_minor, 3200_00);
    assert_eq!(hw1_deliv.remaining_minor, 0);
    assert_eq!(hw1_deliv.parts_cost_minor, Some(2100_00));
    assert_eq!(hw1_deliv.net_profit_minor, Some(1100_00));

    // 2. Software ticket #2: FRP unlock & full flash delivered immediately (`deliver_now = true`)
    //    for 250 EGP (cost 0 EGP) by software specialist "يوسف".
    let sw1 = repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "software".to_owned(),
            customer_name: "كريم سامي".to_owned(),
            customer_phone: "01122334455".to_owned(),
            device_name: "شاومي ريدمي نوت 13".to_owned(),
            imei: None,
            device_lock: None,
            issue: "تخطي حساب جوجل FRP وتفليش".to_owned(),
            accessories: None,
            due_label: Some("النهارده".to_owned()),
            estimated_price_minor: 250_00,
            parts_cost_minor: Some(0),
            part_name: None,
            part_supplier: None,
            deposit_minor: 0,
            pay_method: Some("cash".to_owned()),
            technician_name: Some("يوسف".to_owned()),
            warranty_days: Some(0),
            note: None,
            deliver_now: true,
            pay_wallet_id: None,
        },
    )
    .await
    .expect("create immediate software ticket");
    assert_eq!(sw1.ticket_no, "R-1002");
    assert_eq!(sw1.service_kind, "software");
    assert_eq!(sw1.status, "delivered");
    assert_eq!(sw1.collected_minor, 250_00);
    assert_eq!(sw1.net_profit_minor, Some(250_00));

    // 3. Software ticket #3: iCloud / iOS restore left in Kanban (`received`) with 100 EGP deposit.
    let sw2 = repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "software".to_owned(),
            customer_name: "سارة محمود".to_owned(),
            customer_phone: "01288990011".to_owned(),
            device_name: "آيفون 13".to_owned(),
            imei: None,
            device_lock: None,
            issue: "سوفت كامل ونقل بيانات".to_owned(),
            accessories: Some("شاحن".to_owned()),
            due_label: Some("بكره".to_owned()),
            estimated_price_minor: 400_00,
            parts_cost_minor: Some(50_00),
            part_name: None,
            part_supplier: None,
            deposit_minor: 100_00,
            pay_method: Some("cash".to_owned()),
            technician_name: Some("يوسف".to_owned()),
            warranty_days: Some(0),
            note: None,
            deliver_now: false,
            pay_wallet_id: None,
        },
    )
    .await
    .expect("create open software ticket");
    assert_eq!(sw2.ticket_no, "R-1003");
    assert_eq!(sw2.status, "received");

    // 4. Owner overview shows hardware money and software money completely separated!
    let owner_overview = repair_service::repairs_overview(&pool, tokens.as_ref(), None, None)
        .await
        .expect("owner overview");
    assert_eq!(owner_overview.tickets.len(), 3);

    // Hardware bucket: 1 ticket, 1 delivered, 3,200 EGP revenue, 2,100 EGP parts cost, 1,100 EGP net profit.
    assert_eq!(owner_overview.hardware.tickets_count, 1);
    assert_eq!(owner_overview.hardware.delivered_count, 1);
    assert_eq!(owner_overview.hardware.total_revenue_minor, 3200_00);
    assert_eq!(owner_overview.hardware.parts_cost_minor, Some(2100_00));
    assert_eq!(owner_overview.hardware.net_profit_minor, Some(1100_00));

    // Software bucket: 2 tickets (1 delivered + 1 open), 250 + 100 deposit = 350 EGP revenue.
    // The open ticket's 50 EGP parts estimate is excluded from actual cost and profit.
    assert_eq!(owner_overview.software.tickets_count, 2);
    assert_eq!(owner_overview.software.open_count, 1);
    assert_eq!(owner_overview.software.delivered_count, 1);
    assert_eq!(owner_overview.software.total_revenue_minor, 350_00);
    assert_eq!(owner_overview.software.parts_cost_minor, Some(0));
    assert_eq!(owner_overview.software.net_profit_minor, Some(350_00));

    // Combined bucket: 3 tickets, 3,550 EGP total revenue, 2,100 EGP actual cost, 1,450 EGP net profit.
    assert_eq!(owner_overview.combined.tickets_count, 3);
    assert_eq!(owner_overview.combined.total_revenue_minor, 3550_00);
    assert_eq!(owner_overview.combined.parts_cost_minor, Some(2100_00));
    assert_eq!(owner_overview.combined.net_profit_minor, Some(1450_00));

    // Technician breakdown separates "م. حسن" (hardware) and "يوسف" (software).
    assert_eq!(owner_overview.technicians.len(), 2);
    assert_eq!(owner_overview.technicians[0].technician_name, "م. حسن");
    assert_eq!(owner_overview.technicians[0].hardware_revenue_minor, 3200_00);
    assert_eq!(owner_overview.technicians[1].technician_name, "يوسف");
    assert_eq!(owner_overview.technicians[1].software_revenue_minor, 350_00);

    // 5. Seller view keeps revenue visible (so seller can count collected money)
    //    but redacts parts cost and net profit when `ui.seller_can_view_cost` is off.
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");
    let seller_overview = repair_service::repairs_overview(&pool, tokens.as_ref(), None, None)
        .await
        .expect("seller overview");
    assert_eq!(seller_overview.hardware.total_revenue_minor, 3200_00);
    assert_eq!(seller_overview.software.total_revenue_minor, 350_00);
    assert_eq!(seller_overview.hardware.parts_cost_minor, None);
    assert_eq!(seller_overview.hardware.net_profit_minor, None);
    assert_eq!(seller_overview.software.parts_cost_minor, None);
    assert_eq!(seller_overview.software.net_profit_minor, None);

    // Switch back to manager for cleanup check
    auth::login(&pool, tokens.as_ref(), manager_uid, PASSWORD)
        .await
        .expect("manager login");
}

#[tokio::test]
async fn repair_collections_and_customer_credit_wallet_repayments_sync_with_shift_and_wallets() {
    let (pool, tokens, manager_uid, _seller_uid, product_id) = setup_shop_for_repairs().await;

    // 1. Configure Vodafone Cash wallet with 10,000 EGP opening balance: a
    //    documented opening adjustment, so it takes a reason and the owner PIN.
    let manager_session = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("resolve manager");
    pin::set_own_pin(&pool, &manager_session, None, OWNER_PIN)
        .await
        .expect("set owner pin");
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::WALLET_OPENING_EDIT).with_target("vf").with_amount(1_000_000))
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
            opening_balance_minor: 10_000_00,
            min_alert_minor: 1_000_00,
            max_limit_minor: 90_000_00,
            daily_limit_minor: 60_000_00,
            monthly_limit_minor: 0,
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

    // 2. Open shift with 1,000 EGP opening cash.
    shift_service::open_shift(&pool, tokens.as_ref(), 1_000_00)
        .await
        .expect("open shift");

    // 3. Create a customer, sell a 900 EGP screen on credit (آجل), then customer repays
    //    400 EGP via Vodafone Cash (`vf`).
    let cust = customer_service::create(
        &pool,
        tokens.as_ref(),
        NewCustomer {
            name: "هاني عادل".to_owned(),
            contact: Some("01055667788".to_owned()),
        },
    )
    .await
    .expect("create customer");

    sales::record_sale_with_payments(
        &pool,
        tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id,
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: None,
        }],
        Some(900_00),
        Some(&[SalePaymentInput {
            method: "credit".to_owned(),
            amount_minor: 900_00,
            reference: None,
            wallet_id: None,
        }]),
        Some(&cust.id),
    )
    .await
    .expect("record credit sale");

    customer_service::record_payment(
        &pool,
        tokens.as_ref(),
        NewCustomerPayment {
            customer_id: cust.id.clone(),
            amount_minor: 400_00,
            method: "vf".to_owned(),
            note: Some("سداد جزء من الآجل فودافون كاش".to_owned()),
            wallet_id: Some("vf".to_owned()),
        },
    )
    .await
    .expect("record vf credit payment");

    // 4. Create a hardware repair with 200 EGP cash deposit, then deliver it for 800 EGP
    //    with the remaining 600 EGP paid on Vodafone Cash (`vf`).
    let rep = repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "hardware".to_owned(),
            customer_name: "تامر نبيل".to_owned(),
            customer_phone: "01099887766".to_owned(),
            device_name: "أوبو رينو 11".to_owned(),
            imei: None,
            device_lock: None,
            issue: "تغيير بطارية".to_owned(),
            accessories: None,
            due_label: Some("النهارده".to_owned()),
            estimated_price_minor: 800_00,
            parts_cost_minor: Some(450_00),
            part_name: None,
            part_supplier: None,
            deposit_minor: 200_00,
            pay_method: Some("cash".to_owned()),
            technician_name: Some("م. حسن".to_owned()),
            warranty_days: Some(14),
            note: None,
            deliver_now: false,
            pay_wallet_id: None,
        },
    )
    .await
    .expect("create repair");

    repair_service::deliver_repair(
        &pool,
        tokens.as_ref(),
        DeliverRepairInput { refund_pay_method: None, refund_wallet_id: None, confirm_part_lines: None, customer_approval: None, 
            id: rep.id,
            final_price_minor: 800_00,
            parts_cost_minor: Some(450_00),
            pay_method: "vf".to_owned(),
            technician_name: Some("م. حسن".to_owned()),
            warranty_days: Some(14),
            note: None,
            pay_wallet_id: Some("vf".to_owned()),
        },
    )
    .await
    .expect("deliver repair on vf");

    // 5. Verify Vodafone Cash wallet balance = 10,000 (opening) + 400 (credit repayment) + 600 (repair delivery) = 11,000 EGP!
    let wallets = wallet_service::wallets_overview(&pool, tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("wallets overview");
    let vf = wallets
        .wallets
        .iter()
        .find(|w| w.wallet.id.as_str() == "vf")
        .expect("vf wallet");
    assert_eq!(vf.balance_minor, 11_000_00);
    assert_eq!(vf.period.sales_in_minor, 1_000_00);

    // 6. Verify Shift Drawer:
    //    - expected_cash_minor = 1,000 (opening) + 200 (repair cash deposit) = 1,200 EGP
    //    - vf_sales_minor includes the 600 EGP repair delivery paid via `vf`
    //    - services_fee_minor includes the 350 EGP net repair profit (800 - 450)
    let shift_summary = shift_service::current_shift_summary(&pool, tokens.as_ref())
        .await
        .expect("shift summary")
        .open_shift
        .expect("active shift");
    assert_eq!(shift_summary.totals.expected_cash_minor, 1_200_00);
    assert_eq!(shift_summary.totals.services_cash_in_minor, 200_00);
    assert_eq!(shift_summary.totals.vf_sales_minor, 600_00);
    assert_eq!(shift_summary.totals.services_fee_minor, 350_00);
}

#[tokio::test]
async fn a_walk_in_ticket_needs_no_customer_name_or_phone() {
    // `ADR-045`: the device and the fault are the ticket; the name is offered.
    let (pool, tokens, _manager_uid, _seller_uid, _product_id) = setup_shop_for_repairs().await;

    let ticket = repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "software".to_owned(),
            customer_name: String::new(),
            customer_phone: "   ".to_owned(),
            device_name: "شاومي ريدمي 12".to_owned(),
            imei: None,
            device_lock: None,
            issue: "فورمات وتحديث".to_owned(),
            accessories: None,
            due_label: None,
            estimated_price_minor: 150_00,
            parts_cost_minor: None,
            part_name: None,
            part_supplier: None,
            deposit_minor: 0,
            pay_method: Some("cash".to_owned()),
            technician_name: None,
            warranty_days: None,
            note: None,
            deliver_now: false,
            pay_wallet_id: None,
        },
    )
    .await
    .expect("a walk-in ticket without a name");

    assert_eq!(ticket.customer_name, "");
    assert_eq!(ticket.customer_phone, "", "whitespace is trimmed to nothing");

    // The cap still holds: an over-long name is a mistake, not a customer.
    let refused = repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "hardware".to_owned(),
            customer_name: "ا".repeat(121),
            customer_phone: String::new(),
            device_name: "سامسونج A34".to_owned(),
            imei: None,
            device_lock: None,
            issue: "شاشة مكسورة".to_owned(),
            accessories: None,
            due_label: None,
            estimated_price_minor: 100_00,
            parts_cost_minor: None,
            part_name: None,
            part_supplier: None,
            deposit_minor: 0,
            pay_method: Some("cash".to_owned()),
            technician_name: None,
            warranty_days: None,
            note: None,
            deliver_now: false,
            pay_wallet_id: None,
        },
    )
    .await
    .err()
    .expect("over-long name refused");
    assert_eq!(refused.code(), "REPAIR_CUSTOMER_REQUIRED");
}

/// The owner's PIN in these tests (`ADR-017` §3).
const OWNER_PIN: &str = "2580";

/// The signed-in owner approves the next sensitive operation with the PIN.
async fn owner_approves(pool: &SqlitePool, tokens: &InMemoryTokenStore, operation: ApprovalOperation) {
    let current = session::resolve(pool, tokens).await.expect("session");
    let owner = current.user_id();
    let holders = pin::pin_holders(pool).await.expect("PIN holders");
    if !holders.contains(&owner.as_str()) {
        pin::set_own_pin(pool, &current, None, OWNER_PIN)
            .await
            .expect("the owner sets a PIN");
    }
    approval::approve_with_owner_pin(pool, tokens, owner, OWNER_PIN, operation)
        .await
        .expect("the owner approves");
}

#[tokio::test]
async fn undoing_a_delivered_ticket_takes_its_money_back_out_of_the_drawer() {
    // `ADR-046`: one press on a delivered ticket, and the day's collection is
    // what it was before the ticket. The row is never deleted; the audit says
    // how much went back and who approved it.
    let (pool, tokens, _manager_uid, _seller_uid, _product_id) = setup_shop_for_repairs().await;
    shift_service::open_shift(&pool, tokens.as_ref(), 1_000_00)
        .await
        .expect("open shift");

    let ticket = repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "hardware".to_owned(),
            customer_name: "عميل مستعجل".to_owned(),
            customer_phone: "01000000001".to_owned(),
            device_name: "سامسونج A15".to_owned(),
            imei: None,
            device_lock: None,
            issue: "شاشة".to_owned(),
            accessories: None,
            due_label: None,
            estimated_price_minor: 800_00,
            parts_cost_minor: Some(450_00),
            part_name: None,
            part_supplier: None,
            deposit_minor: 0,
            pay_method: Some("cash".to_owned()),
            technician_name: Some("م. حسن".to_owned()),
            warranty_days: None,
            note: None,
            deliver_now: true,
            pay_wallet_id: None,
        },
    )
    .await
    .expect("deliver immediately");

    let paid = shift_service::current_shift_summary(&pool, tokens.as_ref())
        .await
        .expect("shift summary")
        .open_shift
        .expect("active shift");
    assert_eq!(paid.totals.expected_cash_minor, 1_800_00, "1,000 + 800 collected");
    let before = repair_service::repairs_overview(&pool, tokens.as_ref(), None, None)
        .await
        .expect("overview");
    assert_eq!(before.hardware.total_revenue_minor, 800_00);

    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    let undone = repair_service::cancel_repair_with_cash_confirmation(
        &pool,
        tokens.as_ref(),
        ticket.id.as_str(),
        Some("العميل رجع الجهاز"),
        true,
    )
    .await
    .expect("undo the delivered ticket");
    assert_eq!(undone.status, "cancelled");
    assert_eq!(undone.collected_minor, 0, "nothing is collected on a cancelled ticket");

    let after = shift_service::current_shift_summary(&pool, tokens.as_ref())
        .await
        .expect("shift summary")
        .open_shift
        .expect("active shift")
        .totals
        .expected_cash_minor;
    assert_eq!(after, 1_000_00, "the 800 leaves the drawer with the ticket");
    let overview = repair_service::repairs_overview(&pool, tokens.as_ref(), None, None)
        .await
        .expect("overview");
    assert_eq!(overview.hardware.total_revenue_minor, 0, "revenue follows it out");
    assert_eq!(
        overview.hardware.delivered_count,
        1,
        "the delivered event stays in its original period after cancellation"
    );

    // A second undo would refund twice, so it is refused even with a fresh PIN.
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    let second = repair_service::cancel_repair(&pool, tokens.as_ref(), ticket.id.as_str(), None)
        .await
        .expect_err("a second undo must be refused");
    assert_eq!(second.code(), "REPAIR_ALREADY_CANCELLED");
}

#[tokio::test]
async fn cash_repair_receipts_and_wholly_cash_cancellation_keep_event_shifts() {
    let (pool, tokens, manager, _, _) = setup_shop_for_repairs().await;
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager");
    shift_service::configure_drawer(&pool, tokens.as_ref(), "r1", "First", "r1-setup").await.expect("drawer");
    let first = shift_service::open_shift(&pool, tokens.as_ref(), 0).await.expect("shift");
    let ticket = repair_service::create_repair(&pool, tokens.as_ref(), CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind: "hardware".into(), customer_name: "".into(), customer_phone: "".into(), device_name: "phone".into(), imei: None, device_lock: None, issue: "screen".into(), accessories: None, due_label: None,
        estimated_price_minor: 200, parts_cost_minor: None, part_name: None, part_supplier: None, deposit_minor: 50, pay_method: Some("cash".into()), pay_wallet_id: None, technician_name: None, warranty_days: None, note: None, deliver_now: false,
    }).await.expect("deposit");
    repair_service::deliver_repair(&pool, tokens.as_ref(), DeliverRepairInput { refund_pay_method: None, refund_wallet_id: None, confirm_part_lines: None, customer_approval: None,  id: ticket.id.clone(), final_price_minor: 200, parts_cost_minor: None, pay_method: "cash".into(), pay_wallet_id: None, technician_name: None, warranty_days: None, note: None }).await.expect("delivery");
    let receipts: Vec<(String,i64)> = sqlx::query_as("SELECT source_kind,signed_minor FROM cash_source_postings WHERE source_id=?1 ORDER BY source_kind").bind(&ticket.id).fetch_all(&pool).await.expect("receipts");
    assert_eq!(receipts, vec![("repair_delivery".into(),150),("repair_deposit".into(),50)]);
    shift_service::close_shift(&pool, tokens.as_ref(), first.shift.id.as_str(), 200, None).await.expect("close");
    shift_service::configure_drawer(&pool, tokens.as_ref(), "r2", "Second", "r2-setup").await.expect("second drawer");
    let second = shift_service::open_shift(&pool, tokens.as_ref(), 200).await.expect("second shift");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    repair_service::cancel_repair_with_cash_confirmation(&pool, tokens.as_ref(), &ticket.id, Some("refund"), true).await.expect("cancel");
    let refund: (String,String,i64) = sqlx::query_as("SELECT shift_id,drawer_id,signed_minor FROM cash_source_postings WHERE source_kind='repair_cash_refund' AND source_id=?1").bind(&ticket.id).fetch_one(&pool).await.expect("refund posting");
    assert_eq!(refund, (second.shift.id.as_str().to_owned(),"r2".into(),-200));
    let uncertain:i64 = sqlx::query_scalar("SELECT COUNT(*) FROM uncertain_repair_refunds WHERE repair_id=?1").bind(&ticket.id).fetch_one(&pool).await.expect("gap count");
    assert_eq!(uncertain,0,"a captured wholly cash refund is not also a gap");
    let current = shift_service::current_shift_summary(&pool,tokens.as_ref()).await.expect("current").open_shift.expect("open").totals;
    assert_eq!(current.services_cash_in_minor,-200, "refund belongs to its own shift");
    assert_eq!(current.expected_cash_minor,0);
    let mut conn = pool.acquire().await.expect("connection");
    let closed = mobile_shop_system_lib::data::repositories::shift::find_by_id(&mut conn,first.shift.id.as_str()).await.expect("read").expect("first shift");
    let past = mobile_shop_system_lib::data::repositories::shift::compute_shift_totals(&mut conn,&closed).await.expect("totals");
    assert_eq!(past.services_cash_in_minor,200, "later cancellation must not erase receipts");
    assert_eq!(past.expected_cash_minor,200);
}

#[tokio::test]
async fn mixed_repair_cancellation_does_not_invent_a_cash_payout() {
    let (pool, tokens, manager, _, _) = setup_shop_for_repairs().await;
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager");
    let ticket = repair_service::create_repair(&pool, tokens.as_ref(), CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind: "hardware".into(), customer_name: "".into(), customer_phone: "".into(), device_name: "phone".into(), imei: None, device_lock: None, issue: "screen".into(), accessories: None, due_label: None,
        estimated_price_minor: 200, parts_cost_minor: None, part_name: None, part_supplier: None, deposit_minor: 50, pay_method: Some("cash".into()), pay_wallet_id: None, technician_name: None, warranty_days: None, note: None, deliver_now: false,
    }).await.expect("deposit");
    repair_service::deliver_repair(&pool, tokens.as_ref(), DeliverRepairInput { refund_pay_method: None, refund_wallet_id: None, confirm_part_lines: None, customer_approval: None,  id: ticket.id.clone(), final_price_minor: 200, parts_cost_minor: None, pay_method: "vf".into(), pay_wallet_id: Some("vf".into()), technician_name: None, warranty_days: None, note: None }).await.expect("delivery");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    sqlx::query("CREATE TRIGGER reject_uncertain_refund BEFORE INSERT ON uncertain_repair_refunds BEGIN SELECT RAISE(ABORT,'test'); END").execute(&pool).await.expect("inject failure");
    assert!(repair_service::cancel_repair_with_cash_confirmation(&pool, tokens.as_ref(), &ticket.id, None, true).await.is_err());
    let status: String=sqlx::query_scalar("SELECT status FROM repairs WHERE id=?1").bind(&ticket.id).fetch_one(&pool).await.expect("status");
    assert_eq!(status,"delivered","gap insert failure rolls back cancellation and approval");
    sqlx::query("DROP TRIGGER reject_uncertain_refund").execute(&pool).await.expect("drop failure");
    repair_service::cancel_repair_with_cash_confirmation(&pool, tokens.as_ref(), &ticket.id, None, true).await.expect("retry cancel");
    let gap: (Option<String>,i64)=sqlx::query_as("SELECT shift_id,amount_minor FROM uncertain_repair_refunds WHERE repair_id=?1").bind(&ticket.id).fetch_one(&pool).await.expect("explicit unresolved payout");
    assert_eq!(gap,(None,200));
    let preview=shift_service::cash_posting_preview(&pool,tokens.as_ref()).await.expect("preview");
    assert_eq!(preview.uncertain_repair_refund_count,1);
    assert_eq!(preview.uncertain_repair_refunds[0].repair_id,ticket.id);
    assert!(!preview.complete);
    assert!(sqlx::query("UPDATE uncertain_repair_refunds SET amount_minor=1 WHERE repair_id=?1").bind(&ticket.id).execute(&pool).await.is_err());
    assert!(sqlx::query("DELETE FROM uncertain_repair_refunds WHERE repair_id=?1").bind(&ticket.id).execute(&pool).await.is_err());
    let events: Vec<(String,i64)> = sqlx::query_as("SELECT source_kind,signed_minor FROM cash_source_postings WHERE source_id=?1 ORDER BY source_kind").bind(&ticket.id).fetch_all(&pool).await.expect("events");
    assert_eq!(events, vec![("repair_deposit".into(),50)], "mixed refund source remains unknown");
}

#[tokio::test]
async fn cancelled_repair_parts_need_evidence_and_settle_stock_and_cost_once() {
    let (pool, tokens, manager, _seller, product_id) = setup_shop_for_repairs().await;
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager login");
    let ticket = repair_service::create_repair(&pool, tokens.as_ref(), CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind: "hardware".into(), customer_name: "".into(), customer_phone: "".into(),
        device_name: "synthetic phone".into(), imei: None, device_lock: None, issue: "screen".into(),
        accessories: None, due_label: None, estimated_price_minor: 0, parts_cost_minor: None,
        part_name: None, part_supplier: None, deposit_minor: 0, pay_method: None, pay_wallet_id: None,
        technician_name: None, warranty_days: None, note: None, deliver_now: false,
    }).await.expect("synthetic repair");
    let first = repair_service::issue_repair_part(&pool, tokens.as_ref(), &ticket.id, &product_id, &uuid::Uuid::now_v7().to_string())
        .await.expect("first synthetic part issue");
    let second = repair_service::issue_repair_part(&pool, tokens.as_ref(), &ticket.id, &product_id, &uuid::Uuid::now_v7().to_string())
        .await.expect("second synthetic part issue");
    let third = repair_service::issue_repair_part(&pool, tokens.as_ref(), &ticket.id, &product_id, &uuid::Uuid::now_v7().to_string())
        .await.expect("third synthetic part issue");
    assert_eq!(first.unit_cost_minor, 50_000);
    assert_eq!(second.unit_cost_minor, 50_000);
    assert_eq!(third.unit_cost_minor, 50_000);
    let on_hand: i64 = sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id=?1")
        .bind(&product_id).fetch_one(&pool).await.expect("stock after issue");
    assert_eq!(on_hand, 7);

    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    repair_service::cancel_repair(&pool, tokens.as_ref(), &ticket.id, None)
        .await.expect("cancel synthetic repair");
    assert!(repair_service::record_repair_part_disposition(&pool, tokens.as_ref(), &first.id,
        repair_service::RepairPartDisposition::Damaged, "manager inspected damaged housing", None).await.is_err(),
        "the disposition requires fresh owner approval");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_PART_DISPOSITION).with_target(&first.id)).await;
    repair_service::record_repair_part_disposition(&pool, tokens.as_ref(), &first.id,
        repair_service::RepairPartDisposition::Damaged, "manager inspected damaged housing", None)
        .await.expect("document damaged unit");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_PART_DISPOSITION).with_target(&second.id)).await;
    repair_service::record_repair_part_disposition(&pool, tokens.as_ref(), &second.id,
        repair_service::RepairPartDisposition::Consumed, "installed in the repair before cancellation", None)
        .await.expect("document consumed unit");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_PART_DISPOSITION).with_target(&third.id)).await;
    repair_service::record_repair_part_disposition(&pool, tokens.as_ref(), &third.id,
        repair_service::RepairPartDisposition::SellableReturn, "unopened, inspected and resealed", None)
        .await.expect("return intact unit");

    let on_hand: i64 = sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id=?1")
        .bind(&product_id).fetch_one(&pool).await.expect("stock after return");
    assert_eq!(on_hand, 8);
    let loss: (i64, i64) = sqlx::query_as("SELECT COUNT(*),COALESCE(SUM(amount_minor),0) FROM repair_part_losses WHERE repair_id=?1")
        .bind(&ticket.id).fetch_one(&pool).await.expect("single damaged loss");
    assert_eq!(loss, (1, 50_000));
    let damaged_stock: (i64, i64) = sqlx::query_as("SELECT COUNT(*),COALESCE(SUM(unit_cost_minor),0) FROM repair_damaged_stock WHERE disposition_id IN (SELECT id FROM repair_part_dispositions WHERE issue_id IN (SELECT id FROM repair_part_issues WHERE repair_id=?1))")
        .bind(&ticket.id).fetch_one(&pool).await.expect("damaged stock row");
    assert_eq!(damaged_stock, (1, 50_000));
    let settlement: (Option<String>, Option<i64>) = sqlx::query_as("SELECT cancelled_parts_status,cancelled_parts_cost_minor FROM repairs WHERE id=?1")
        .bind(&ticket.id).fetch_one(&pool).await.expect("completed cost settlement");
    assert_eq!(settlement, (Some("used".into()), Some(100_000)));
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&pool).await.expect("integrity");
    assert_eq!(integrity, "ok");
    assert!(repair_service::record_repair_part_disposition(&pool, tokens.as_ref(), &first.id,
        repair_service::RepairPartDisposition::Damaged, "duplicate", None).await.is_err());
}

#[tokio::test]
async fn repair_part_issue_retry_is_idempotent_and_imei_or_legacy_items_are_blocked() {
    let (pool, tokens, manager, _seller, product_id) = setup_shop_for_repairs().await;
    auth::login(&pool, tokens.as_ref(), manager, PASSWORD).await.expect("manager login");
    let ticket = repair_service::create_repair(&pool, tokens.as_ref(), CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind: "hardware".into(), customer_name: "".into(), customer_phone: "".into(),
        device_name: "synthetic phone".into(), imei: None, device_lock: None, issue: "screen".into(),
        accessories: None, due_label: None, estimated_price_minor: 0, parts_cost_minor: None,
        part_name: None, part_supplier: None, deposit_minor: 0, pay_method: None, pay_wallet_id: None,
        technician_name: None, warranty_days: None, note: None, deliver_now: false,
    }).await.expect("synthetic repair");

    sqlx::query("UPDATE products SET tracking='serial_optional' WHERE id=?1")
        .bind(&product_id).execute(&pool).await.expect("mark synthetic product serial tracked");
    let eligible: Vec<String> = repair_service::repair_part_products(&pool, tokens.as_ref()).await
        .expect("eligible part list").into_iter().map(|product| product.id).collect();
    assert!(!eligible.contains(&product_id), "serial-tracked products are absent from repair-part choices");
    let serial_attempt = repair_service::issue_repair_part(&pool, tokens.as_ref(), &ticket.id,
        &product_id, &uuid::Uuid::now_v7().to_string()).await;
    assert!(serial_attempt.is_err(), "serial-tracked product cannot be issued through a direct request");
    sqlx::query("UPDATE products SET tracking='none' WHERE id=?1")
        .bind(&product_id).execute(&pool).await.expect("restore synthetic quantity tracking");

    let request_key = uuid::Uuid::now_v7().to_string();
    let first = repair_service::issue_repair_part(&pool, tokens.as_ref(), &ticket.id, &product_id, &request_key)
        .await.expect("initial issue request");
    let retry = repair_service::issue_repair_part(&pool, tokens.as_ref(), &ticket.id, &product_id, &request_key)
        .await.expect("retry returns original issue");
    assert_eq!(retry.id, first.id);
    let on_hand: i64 = sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id=?1")
        .bind(&product_id).fetch_one(&pool).await.expect("stock after retry");
    assert_eq!(on_hand, 9, "same key deducts only one unit");

    let deliberate_second = repair_service::issue_repair_part(&pool, tokens.as_ref(), &ticket.id,
        &product_id, &uuid::Uuid::now_v7().to_string()).await.expect("new key issues a second unit");
    assert_ne!(deliberate_second.id, first.id);
    let on_hand: i64 = sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id=?1")
        .bind(&product_id).fetch_one(&pool).await.expect("stock after deliberate second issue");
    assert_eq!(on_hand, 8);

    repair_service::update_repair_status(&pool, tokens.as_ref(), UpdateRepairStatusInput { waiting_reason: None, 
        id: ticket.id.clone(), status: "ready".into(), technician_name: None,
        estimated_price_minor: None, parts_cost_minor: None, part_name: None,
        part_supplier: None, note: None,
    }).await.expect("ready for delivery");
    // Final above the (zero) quote: the customer's approval rides along.
    let delivered = repair_service::deliver_repair(&pool, tokens.as_ref(), DeliverRepairInput { refund_pay_method: None, refund_wallet_id: None, confirm_part_lines: None, customer_approval: Some(CustomerApprovalInput { approved_price_minor: 120_000, approval_method: "in_shop".into() }),
        id: ticket.id.clone(), final_price_minor: 120_000, parts_cost_minor: None,
        pay_method: "cash".into(), pay_wallet_id: None, technician_name: None,
        warranty_days: None, note: None,
    }).await.expect("delivery uses the linked issue cost");
    assert_eq!(delivered.parts_cost_minor, Some(100_000));
    assert_eq!(delivered.net_profit_minor, Some(20_000));

    let legacy = repair_service::create_repair(&pool, tokens.as_ref(), CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind: "hardware".into(), customer_name: "".into(), customer_phone: "".into(),
        device_name: "synthetic phone".into(), imei: None, device_lock: None, issue: "screen".into(),
        accessories: None, due_label: None, estimated_price_minor: 0, parts_cost_minor: Some(100),
        part_name: Some("legacy part note".into()), part_supplier: None, deposit_minor: 0,
        pay_method: None, pay_wallet_id: None, technician_name: None, warranty_days: None,
        note: None, deliver_now: false,
    }).await.expect("synthetic legacy-cost repair");
    assert!(repair_service::issue_repair_part(&pool, tokens.as_ref(), &legacy.id, &product_id,
        &uuid::Uuid::now_v7().to_string()).await.is_err(),
        "new linked costs cannot silently replace an old aggregate/free-text cost");
    let on_hand_after_legacy_attempt: i64 = sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id=?1")
        .bind(&product_id).fetch_one(&pool).await.expect("stock after rejected legacy issue");
    assert_eq!(on_hand_after_legacy_attempt, 8, "rejected mixed-cost attempt leaves inventory unchanged");
}


#[tokio::test]
async fn known_cash_collection_does_not_prove_physical_refund_without_confirmation() {
    let (pool,tokens,manager,seller,_)=setup_shop_for_repairs().await;
    shift_service::configure_drawer(&pool,tokens.as_ref(),"review-till","Till","review-config").await.expect("drawer");
    let shift=shift_service::open_shift(&pool,tokens.as_ref(),0).await.expect("shift");
    let ticket=repair_service::create_repair(&pool,tokens.as_ref(),CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind:"hardware".into(), customer_name:"".into(), customer_phone:"".into(), device_name:"phone".into(), imei:None, device_lock:None, issue:"screen".into(), accessories:None, due_label:None,
        estimated_price_minor:200, parts_cost_minor:None, part_name:None, part_supplier:None, deposit_minor:0, pay_method:Some("cash".into()), pay_wallet_id:None, technician_name:Some("synthetic technician".into()), warranty_days:None, note:None, deliver_now:true,
    }).await.expect("cash collection");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    repair_service::cancel_repair(&pool,tokens.as_ref(),&ticket.id,None).await.expect("cancel without payout claim");
    let (outflow,gap):(i64,i64)=sqlx::query_as("SELECT (SELECT COUNT(*) FROM cash_source_postings WHERE source_kind='repair_cash_refund' AND source_id=?1),(SELECT COUNT(*) FROM uncertain_repair_refunds WHERE repair_id=?1)").bind(&ticket.id).fetch_one(&pool).await.expect("evidence");
    assert_eq!((outflow,gap),(0,1));
    let totals=shift_service::current_shift_summary(&pool,tokens.as_ref()).await.expect("summary").open_shift.expect("open").totals;
    assert_eq!(totals.expected_cash_minor,200,"do not subtract an unconfirmed payout");
    let gap_shift: Option<String>=sqlx::query_scalar("SELECT shift_id FROM uncertain_repair_refunds WHERE repair_id=?1").bind(&ticket.id).fetch_one(&pool).await.expect("gap");
    assert_eq!(gap_shift.as_deref(),Some(shift.shift.id.as_str()));
    let payout_at:i64=sqlx::query_scalar("SELECT occurred_at FROM uncertain_repair_refunds WHERE repair_id=?1").bind(&ticket.id).fetch_one(&pool).await.expect("gap time");
    let shift_id=shift.shift.id.as_str();
    sqlx::query("CREATE TRIGGER reject_refund_review_audit BEFORE INSERT ON audit_events WHEN NEW.event_type='repair_cash_refund_reviewed' BEGIN SELECT RAISE(ABORT,'test'); END").execute(&pool).await.expect("inject audit failure");
    assert!(shift_service::review_repair_cash_refund(&pool,tokens.as_ref(),"review-1",&ticket.id,shift_id,"review-till",payout_at,"receipt 42").await.is_err());
    let n:i64=sqlx::query_scalar("SELECT COUNT(*) FROM cash_source_postings WHERE source_kind='repair_cash_refund' AND source_id=?1").bind(&ticket.id).fetch_one(&pool).await.expect("outflow count"); assert_eq!(n,0,"audit failure rolls back review and posting");
    sqlx::query("DROP TRIGGER reject_refund_review_audit").execute(&pool).await.expect("drop failure");
    assert!(shift_service::review_repair_cash_refund(&pool,tokens.as_ref(),"review-bad",&ticket.id,shift_id,"missing",payout_at,"receipt 42").await.is_err());
    let (one,two)=tokio::join!(
        shift_service::review_repair_cash_refund(&pool,tokens.as_ref(),"review-1",&ticket.id,shift_id,"review-till",payout_at,"receipt 42"),
        shift_service::review_repair_cash_refund(&pool,tokens.as_ref(),"review-2",&ticket.id,shift_id,"review-till",payout_at,"receipt 42")
    );
    assert_ne!(one.is_ok(),two.is_ok(),"only one concurrent review can resolve the same payout");
    let review=one.or(two).expect("one review succeeds");
    let retry=shift_service::review_repair_cash_refund(&pool,tokens.as_ref(),&review.request_id,&ticket.id,shift_id,"review-till",payout_at,"receipt 42").await.expect("retry");
    assert_eq!(review.reviewed_at,retry.reviewed_at);
    assert!(shift_service::review_repair_cash_refund(&pool,tokens.as_ref(),&review.request_id,&ticket.id,shift_id,"review-till",payout_at,"changed evidence").await.is_err());
    assert!(shift_service::review_repair_cash_refund(&pool,tokens.as_ref(),"review-3",&ticket.id,shift_id,"review-till",payout_at,"duplicate", None).await.is_err());
    let preview=shift_service::cash_posting_preview(&pool,tokens.as_ref()).await.expect("review preview");
    assert_eq!(preview.uncertain_repair_refund_count,0);
    assert_eq!(preview.repair_cash_refund_reviews[0].evidence,"receipt 42");
    assert_eq!(preview.recent_postings.iter().find(|p| p.source_kind=="repair_cash_refund").expect("posting").signed_minor,-200);
    let overview = repair_service::repairs_overview(&pool, tokens.as_ref(), Some(payout_at), Some(payout_at)).await.expect("payout period overview");
    assert_eq!(overview.hardware.verified_refund_minor, 200);
    assert_eq!(overview.hardware.unresolved_refund_count, 0);
    let tech = overview.technicians.iter().find(|t| t.technician_name == "synthetic technician").expect("refund technician");
    assert_eq!(tech.total_revenue_minor, overview.hardware.total_revenue_minor);
    // Move the cancellation on this synthetic database into the next day to
    // distinguish its event window from the already recorded payout window.
    let later_cancellation = payout_at + 86_400_000;
    sqlx::query("UPDATE repairs SET cancelled_at=?1 WHERE id=?2")
        .bind(later_cancellation).bind(&ticket.id).execute(&pool).await.expect("synthetic cancellation date");
    let payment_day = repair_service::repairs_overview(&pool, tokens.as_ref(), Some(payout_at), Some(payout_at)).await.expect("payment window");
    assert_eq!(payment_day.hardware.verified_refund_minor, 200);
    assert_eq!(payment_day.hardware.cancelled_count, 0);
    let payment_tech = payment_day.technicians.iter().find(|t| t.technician_name == "synthetic technician").expect("payment technician");
    assert_eq!(payment_tech.total_revenue_minor, payment_day.hardware.total_revenue_minor);
    let cancellation_day = repair_service::repairs_overview(&pool, tokens.as_ref(), Some(later_cancellation), Some(later_cancellation)).await.expect("cancellation window");
    assert_eq!(cancellation_day.hardware.cancelled_count, 1);
    assert_eq!(cancellation_day.hardware.verified_refund_minor, 0);
    assert_eq!(cancellation_day.hardware.total_revenue_minor, 0);
    assert!(!preview.complete);
    assert!(sqlx::query("DELETE FROM repair_cash_refund_reviews WHERE request_id=?1").bind(&review.request_id).execute(&pool).await.is_err());
    auth::login(&pool,tokens.as_ref(),seller,PASSWORD).await.expect("seller");
    assert_eq!(shift_service::review_repair_cash_refund(&pool,tokens.as_ref(),"denied",&ticket.id,shift_id,"review-till",payout_at,"evidence").await.expect_err("seller denied").code(),"PERMISSION_DENIED");
    auth::login(&pool,tokens.as_ref(),manager,PASSWORD).await.expect("manager");
}

#[tokio::test]
async fn undated_cancellation_is_excluded_until_owner_records_its_date() {
    let (pool, tokens, manager_uid, _, _) = setup_shop_for_repairs().await;
    let delivered = repair_service::create_repair(&pool, tokens.as_ref(), CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind: "hardware".into(), customer_name: "".into(), customer_phone: "".into(), device_name: "fixture phone".into(), imei: None, device_lock: None, issue: "fixture issue".into(), accessories: None, due_label: None,
        estimated_price_minor: 200, parts_cost_minor: Some(50), part_name: None, part_supplier: None, deposit_minor: 0, pay_method: Some("cash".into()), pay_wallet_id: None, technician_name: None, warranty_days: None, note: None, deliver_now: false,
    }).await.expect("synthetic delivered ticket intake");
    repair_service::deliver_repair(&pool, tokens.as_ref(), DeliverRepairInput { refund_pay_method: None, refund_wallet_id: None, confirm_part_lines: None, customer_approval: None, 
        id: delivered.id.clone(), final_price_minor: 200, parts_cost_minor: Some(50), pay_method: "cash".into(), pay_wallet_id: None, technician_name: None, warranty_days: None, note: None,
    }).await.expect("synthetic delivered ticket");

    let cancelled = repair_service::create_repair(&pool, tokens.as_ref(), CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind: "hardware".into(), customer_name: "".into(), customer_phone: "".into(), device_name: "fixture phone".into(), imei: None, device_lock: None, issue: "fixture issue".into(), accessories: None, due_label: None,
        estimated_price_minor: 100, parts_cost_minor: Some(50), part_name: Some("legacy part entry".into()), part_supplier: None, deposit_minor: 20, pay_method: Some("cash".into()), pay_wallet_id: None, technician_name: None, warranty_days: None, note: None, deliver_now: false,
    }).await.expect("synthetic cancellation intake");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&cancelled.id)).await;
    repair_service::cancel_repair(&pool, tokens.as_ref(), &cancelled.id, None).await.expect("cancel synthetic ticket");

    sqlx::query("UPDATE repairs SET cancelled_at = NULL WHERE id = ?1")
        .bind(&cancelled.id).execute(&pool).await.expect("simulate legacy undated cancellation");
    let now = mobile_shop_system_lib::domain::identity::Timestamp::now().as_millis();
    let before = repair_service::repairs_overview(&pool, tokens.as_ref(), Some(0), Some(now + 60_000))
        .await.expect("synthetic period overview");
    assert_eq!(before.undated_cancellations.len(), 1);
    assert_eq!(before.undated_cancellations[0].id, cancelled.id);
    assert_eq!(before.hardware.net_profit_minor, Some(150), "undated cancellation must not suppress clean period profit");
    assert_eq!(before.combined.net_profit_minor, Some(150));

    let selected_date_at: i64 = sqlx::query_scalar(
        "SELECT CAST(strftime('%s',date('now','localtime')||' 12:00:00','utc') AS INTEGER)*1000",
    ).fetch_one(&pool).await.expect("local calendar noon");
    let selected_local_date: String = sqlx::query_scalar(
        "SELECT date(?1/1000,'unixepoch','localtime')",
    ).bind(selected_date_at).fetch_one(&pool).await.expect("local calendar date");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_MANUAL_CANCELLATION_DATE).with_target(&cancelled.id)).await;
    assert!(repair_service::record_manual_cancellation_date(
        &pool, tokens.as_ref(), &cancelled.id, selected_date_at + 1_000, &selected_local_date,
    ).await.is_err(), "the submitted instant must anchor at local noon for the chosen calendar day");
    assert!(repair_service::record_manual_cancellation_date(
        &pool, tokens.as_ref(), &cancelled.id, selected_date_at, "2026-02-30",
    ).await.is_err(), "invalid calendar dates are rejected");
    let tomorrow_at: i64 = sqlx::query_scalar(
        "SELECT CAST(strftime('%s',date('now','localtime','+1 day')||' 12:00:00','utc') AS INTEGER)*1000",
    ).fetch_one(&pool).await.expect("next local calendar noon");
    sqlx::query("UPDATE repairs SET delivered_at=?1 WHERE id=?2")
        .bind(tomorrow_at).bind(&cancelled.id).execute(&pool).await.expect("synthetic later delivery boundary");
    assert!(repair_service::record_manual_cancellation_date(
        &pool, tokens.as_ref(), &cancelled.id, selected_date_at, &selected_local_date,
    ).await.is_err(), "a cancellation date cannot precede delivery");
    sqlx::query("UPDATE repairs SET delivered_at=NULL WHERE id=?1")
        .bind(&cancelled.id).execute(&pool).await.expect("restore synthetic delivery boundary");
    sqlx::query("CREATE TRIGGER reject_manual_cancellation_audit BEFORE INSERT ON audit_events WHEN NEW.event_type='repair_cancellation_date_corrected' BEGIN SELECT RAISE(ABORT,'test'); END")
        .execute(&pool).await.expect("inject audit failure");
    assert!(repair_service::record_manual_cancellation_date(&pool, tokens.as_ref(), &cancelled.id, selected_date_at, &selected_local_date).await.is_err());
    let still_undated: Option<i64> = sqlx::query_scalar("SELECT cancelled_at FROM repairs WHERE id=?1")
        .bind(&cancelled.id).fetch_one(&pool).await.expect("transaction rollback check");
    assert_eq!(still_undated, None, "date update rolls back when audit append fails");
    sqlx::query("DROP TRIGGER reject_manual_cancellation_audit").execute(&pool).await.expect("remove test trigger");
    let correction_requested_at = mobile_shop_system_lib::domain::identity::Timestamp::now().as_millis();
    repair_service::record_manual_cancellation_date(&pool, tokens.as_ref(), &cancelled.id, selected_date_at, &selected_local_date)
        .await.expect("owner-approved manual date");
    let after = repair_service::repairs_overview(&pool, tokens.as_ref(), Some(0), Some(selected_date_at + 60_000))
        .await.expect("overview after manual date");
    assert!(after.undated_cancellations.is_empty(), "manual resolution clears warning list");
    assert_eq!(after.hardware.net_profit_minor, None, "the now-dated cancellation enters its period, while its unknown parts cost stays unresolved");
    let audit: (i64, String) = sqlx::query_as("SELECT occurred_at, detail FROM audit_events WHERE event_type='repair_cancellation_date_corrected' AND json_extract(detail, '$.repair_id')=?1")
        .bind(&cancelled.id).fetch_one(&pool).await.expect("manual correction audit event");
    assert!(audit.0 >= correction_requested_at, "audit records the correction at or after the correction request");
    let detail: serde_json::Value = serde_json::from_str(&audit.1).expect("audit JSON");
    assert_eq!(detail["selected_date_at"].as_i64(), Some(selected_date_at));
    assert_eq!(detail["selected_local_date"].as_str(), Some(selected_local_date.as_str()));
    assert_eq!(detail["date_precision"], "calendar_day");
    let manager_id = manager_uid.as_str();
    assert_eq!(detail["approved_by"].as_str(), Some(manager_id.as_str()));
}

#[tokio::test]
async fn acknowledge_legacy_repair_parts_used_records_append_only_review_without_changing_stock() {
    let (pool, tokens, manager_uid, seller_uid, product_id) = setup_shop_for_repairs().await;
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate manager");
    let manager_session = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("resolve manager session");
    pin::set_own_pin(&pool, &manager_session, None, OWNER_PIN)
        .await
        .expect("set primary owner PIN");
    let acting_manager_uid = users::create_user(
        &pool,
        &manager_session,
        "Omar",
        "omar",
        Role::Manager,
        PASSWORD,
    )
    .await
    .expect("create second manager");
    assert_ne!(acting_manager_uid, manager_uid);

    let legacy_cancelled = repair_service::create_repair(
        &pool,
        tokens.as_ref(),
        CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
            service_kind: "hardware".into(),
            customer_name: "".into(),
            customer_phone: "".into(),
            device_name: "legacy device".into(),
            imei: None,
            device_lock: None,
            issue: "screen".into(),
            accessories: None,
            due_label: None,
            estimated_price_minor: 200,
            parts_cost_minor: Some(50),
            part_name: Some("legacy part entry".into()),
            part_supplier: None,
            deposit_minor: 0,
            pay_method: Some("cash".into()),
            pay_wallet_id: None,
            technician_name: None,
            warranty_days: None,
            note: None,
            deliver_now: false,
        },
    )
    .await
    .expect("create legacy repair ticket");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&legacy_cancelled.id)).await;
    repair_service::cancel_repair(&pool, tokens.as_ref(), &legacy_cancelled.id, Some("cancelled"))
        .await
        .expect("cancel legacy repair");

    let stock_before: i64 = sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id = ?1")
        .bind(&product_id)
        .fetch_one(&pool)
        .await
        .expect("stock before");
    let movements_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements")
        .fetch_one(&pool)
        .await
        .expect("movements before");

    let before_overview = repair_service::repairs_overview(&pool, tokens.as_ref(), None, None)
        .await
        .expect("overview before legacy acknowledgement");
    assert_eq!(
        before_overview.hardware.net_profit_minor, None,
        "unreviewed legacy parts cost on cancelled ticket keeps overview uncertain"
    );

    // 1. Seller cannot attest legacy repair parts.
    auth::login(&pool, tokens.as_ref(), seller_uid, PASSWORD)
        .await
        .expect("seller login");
    let seller_err = repair_service::acknowledge_legacy_repair_parts_used(
        &pool,
        tokens.as_ref(),
        &legacy_cancelled.id,
    )
    .await
    .expect_err("seller must be denied");
    assert_eq!(seller_err.code(), "PERMISSION_DENIED");

    // 2. A different acting manager requires step-up owner approval and rolls back if audit append fails.
    auth::login(&pool, tokens.as_ref(), acting_manager_uid, PASSWORD)
        .await
        .expect("acting manager login");
    assert!(
        repair_service::acknowledge_legacy_repair_parts_used(
            &pool,
            tokens.as_ref(),
            &legacy_cancelled.id,
        )
        .await
        .is_err(),
        "step-up approval is required before acknowledging legacy parts"
    );

    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::REPAIR_LEGACY_PARTS_ACK).with_target(&legacy_cancelled.id))
        .await
        .expect("primary owner approves acting manager");
    sqlx::query(
        "CREATE TRIGGER reject_legacy_part_ack_audit BEFORE INSERT ON audit_events
         WHEN NEW.event_type = 'repair_legacy_parts_used_acknowledged'
         BEGIN SELECT RAISE(ABORT, 'test'); END",
    )
    .execute(&pool)
    .await
    .expect("inject audit failure");
    assert!(
        repair_service::acknowledge_legacy_repair_parts_used(
            &pool,
            tokens.as_ref(),
            &legacy_cancelled.id,
        )
        .await
        .is_err(),
        "review must roll back when audit append fails"
    );
    sqlx::query("DROP TRIGGER reject_legacy_part_ack_audit")
        .execute(&pool)
        .await
        .expect("drop audit failure trigger");
    let count_after_rollback: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM repair_legacy_part_reviews WHERE repair_id = ?1",
    )
    .bind(&legacy_cancelled.id)
    .fetch_one(&pool)
    .await
    .expect("count after rollback");
    assert_eq!(count_after_rollback, 0);

    // 3. Valid attestation stores distinct actor_id (acting manager) and approved_by (approving owner).
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::REPAIR_LEGACY_PARTS_ACK).with_target(&legacy_cancelled.id))
        .await
        .expect("primary owner re-approves acting manager");
    repair_service::acknowledge_legacy_repair_parts_used(
        &pool,
        tokens.as_ref(),
        &legacy_cancelled.id,
    )
    .await
    .expect("acting manager acknowledges legacy repair parts used");

    let review_row: (String, String, String) = sqlx::query_as(
        "SELECT review_kind, actor_id, approved_by
         FROM repair_legacy_part_reviews WHERE repair_id = ?1",
    )
    .bind(&legacy_cancelled.id)
    .fetch_one(&pool)
    .await
    .expect("read attestation row");
    assert_eq!(
        review_row,
        (
            "used_acknowledged".into(),
            acting_manager_uid.as_str().to_owned(),
            manager_uid.as_str().to_owned(),
        )
    );
    assert_ne!(review_row.1, review_row.2);

    let (audit_actor_id, audit_detail_json): (String, String) = sqlx::query_as(
        "SELECT user_id, detail FROM audit_events
         WHERE event_type = 'repair_legacy_parts_used_acknowledged'
           AND json_extract(detail, '$.repair_id') = ?1",
    )
    .bind(&legacy_cancelled.id)
    .fetch_one(&pool)
    .await
    .expect("read attestation audit event");
    assert_eq!(audit_actor_id, acting_manager_uid.as_str());
    let audit_detail: serde_json::Value =
        serde_json::from_str(&audit_detail_json).expect("parse audit detail");
    assert_eq!(audit_detail["recorded_parts_cost_minor"].as_i64(), Some(50));
    assert_eq!(audit_detail["inventory_changed"].as_bool(), Some(false));
    let manager_id = manager_uid.as_str();
    assert_eq!(
        audit_detail["approved_by"].as_str(),
        Some(manager_id.as_str())
    );

    let raw_ticket: (i64, Option<String>) = sqlx::query_as(
        "SELECT parts_cost_minor, cancelled_parts_status FROM repairs WHERE id = ?1",
    )
    .bind(&legacy_cancelled.id)
    .fetch_one(&pool)
    .await
    .expect("read raw ticket");
    assert_eq!(raw_ticket, (50, None), "raw ticket columns remain untouched on disk");

    let stock_after: i64 = sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id = ?1")
        .bind(&product_id)
        .fetch_one(&pool)
        .await
        .expect("stock after");
    let movements_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements")
        .fetch_one(&pool)
        .await
        .expect("movements after");
    assert_eq!(stock_after, stock_before, "stock_levels must remain untouched");
    assert_eq!(movements_after, movements_before, "stock_movements must remain untouched");

    let after_overview = repair_service::repairs_overview(&pool, tokens.as_ref(), None, None)
        .await
        .expect("overview after legacy acknowledgement");
    assert_eq!(after_overview.hardware.parts_cost_minor, Some(50));
    assert_eq!(after_overview.hardware.net_profit_minor, Some(-50));

    // 4. Duplicate acknowledgement is rejected even with fresh owner approval.
    approval::approve_with_owner_pin(&pool, tokens.as_ref(), manager_uid, OWNER_PIN, ApprovalOperation::new(approval_kind::REPAIR_LEGACY_PARTS_ACK).with_target(&legacy_cancelled.id))
        .await
        .expect("fresh owner approval for duplicate check");
    assert!(
        repair_service::acknowledge_legacy_repair_parts_used(
            &pool,
            tokens.as_ref(),
            &legacy_cancelled.id,
        )
        .await
        .is_err(),
        "duplicate attestation must be rejected"
    );

    // 5. Append-only database triggers reject UPDATE/DELETE on the recorded attestation.
    assert!(
        sqlx::query("UPDATE repair_legacy_part_reviews SET evidence = 'x' WHERE repair_id = ?1")
            .bind(&legacy_cancelled.id)
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM repair_legacy_part_reviews WHERE repair_id = ?1")
            .bind(&legacy_cancelled.id)
            .execute(&pool)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn historical_used_part_cost_requires_owner_evidence_audits_atomically_and_unblocks_profit() {
    let (pool, tokens, _manager_uid, _seller_uid, product_id) = setup_shop_for_repairs().await;
    let ticket = repair_service::create_repair(&pool, tokens.as_ref(), CreateRepairInput { brand_id: None, model_name: None, device_condition: None, due_at: None, expected_part: None, 
        service_kind: "hardware".into(), customer_name: "".into(), customer_phone: "".into(),
        device_name: "legacy cost ticket".into(), imei: None, device_lock: None,
        issue: "display".into(), accessories: None, due_label: None,
        estimated_price_minor: 5000, parts_cost_minor: Some(1000), part_name: Some("screen".into()),
        part_supplier: None, deposit_minor: 0, pay_method: Some("cash".into()), pay_wallet_id: None,
        technician_name: None, warranty_days: None, note: None, deliver_now: false,
    }).await.expect("create legacy ticket");
    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    repair_service::cancel_repair(&pool, tokens.as_ref(), &ticket.id, Some("historical cancellation"))
        .await.expect("cancel legacy ticket");

    // Construct the exact pre-existing legacy state this correction is for.
    let trigger_sql: String = sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE type='trigger' AND name='repairs_cancelled_parts_settlement_requires_complete_evidence'")
        .fetch_one(&pool).await.expect("read settlement trigger");
    sqlx::query("DROP TRIGGER repairs_cancelled_parts_settlement_requires_complete_evidence")
        .execute(&pool).await.expect("temporarily allow legacy fixture");
    sqlx::query("UPDATE repairs SET cancelled_parts_status='used', cancelled_parts_cost_minor=NULL WHERE id=?1")
        .bind(&ticket.id).execute(&pool).await.expect("construct historical missing cost row");
    sqlx::query(sqlx::AssertSqlSafe(trigger_sql.as_str())).execute(&pool).await.expect("restore settlement trigger");

    let stock_before: i64 = sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id=?1")
        .bind(&product_id).fetch_one(&pool).await.expect("stock before");
    let movements_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements")
        .fetch_one(&pool).await.expect("movements before");
    let no_evidence = repair_service::record_historical_cancelled_repair_parts_cost(
        &pool, tokens.as_ref(), &ticket.id, 1234, "  ",
    ).await.expect_err("empty evidence must be refused");
    assert_eq!(no_evidence.code(), "REPAIR_AMOUNT_INVALID");
    assert!(repair_service::record_historical_cancelled_repair_parts_cost(
        &pool, tokens.as_ref(), &ticket.id, 1234, "invoice 2026-04",
    ).await.is_err(), "sensitive owner approval is required");

    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_HISTORICAL_COST).with_target(&ticket.id).with_amount(1234)).await;
    sqlx::query("CREATE TRIGGER reject_historical_cost_audit BEFORE INSERT ON audit_events WHEN NEW.event_type='repair_historical_part_cost_recorded' BEGIN SELECT RAISE(ABORT,'test'); END")
        .execute(&pool).await.expect("inject audit failure");
    assert!(repair_service::record_historical_cancelled_repair_parts_cost(
        &pool, tokens.as_ref(), &ticket.id, 1234, "invoice 2026-04",
    ).await.is_err(), "audit failure must reject and roll back the correction");
    sqlx::query("DROP TRIGGER reject_historical_cost_audit").execute(&pool).await.expect("remove injected failure");
    let after_rollback: (Option<i64>, i64) = sqlx::query_as("SELECT cancelled_parts_cost_minor,(SELECT COUNT(*) FROM repair_historical_part_cost_reviews WHERE repair_id=?1) FROM repairs WHERE id=?1")
        .bind(&ticket.id).fetch_one(&pool).await.expect("verify rollback");
    assert_eq!(after_rollback, (None, 0));

    owner_approves(&pool, tokens.as_ref(), ApprovalOperation::new(approval_kind::REPAIR_HISTORICAL_COST).with_target(&ticket.id).with_amount(1234)).await;
    repair_service::record_historical_cancelled_repair_parts_cost(
        &pool, tokens.as_ref(), &ticket.id, 1234, "invoice 2026-04",
    ).await.expect("record documented historical cost");
    let stored: (i64, String, String, String) = sqlx::query_as("SELECT cost_minor,evidence_reference,actor_id,approved_by FROM repair_historical_part_cost_reviews WHERE repair_id=?1")
        .bind(&ticket.id).fetch_one(&pool).await.expect("read immutable review");
    assert_eq!(stored.0, 1234);
    assert_eq!(stored.1, "invoice 2026-04");
    assert_eq!(stored.2, stored.3);
    let audit_detail: String = sqlx::query_scalar("SELECT detail FROM audit_events WHERE event_type='repair_historical_part_cost_recorded' AND json_extract(detail,'$.repair_id')=?1")
        .bind(&ticket.id).fetch_one(&pool).await.expect("read audit");
    let detail: serde_json::Value = serde_json::from_str(&audit_detail).expect("audit JSON");
    assert_eq!(detail["new_cost_minor"].as_i64(), Some(1234));
    assert_eq!(detail["evidence_reference"].as_str(), Some("invoice 2026-04"));
    assert_eq!(detail["inventory_changed"].as_bool(), Some(false));
    let after: (i64, i64) = (sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id=?1").bind(&product_id).fetch_one(&pool).await.expect("stock after"),
        sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements").fetch_one(&pool).await.expect("movement count after"));
    assert_eq!(after, (stock_before, movements_before));
    let overview = repair_service::repairs_overview(&pool, tokens.as_ref(), None, None).await.expect("overview after correction");
    assert_eq!(overview.hardware.pending_parts_count, 0);
    assert_eq!(overview.hardware.parts_cost_minor, Some(1234));
    assert_eq!(overview.hardware.net_profit_minor, Some(-1234));
}
