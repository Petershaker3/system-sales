//! Repairs redesign (`0062`): expected part lines, server-classified edits,
//! lock masking/reveal, deposit provenance, delivery refund, and the
//! historical-fixture upgrade keeping every figure identical.

use std::sync::Arc;

use super::{fresh, PASSWORD};
use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::identity::{Role, UserId};
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session, users};
use mobile_shop_system_lib::services::repair::{
    self as repair_service, CreateRepairInput, CustomerApprovalInput, DeliverRepairInput,
    ExpectedPartInput, PartLineConfirmation, PartLinePatch, UpdateRepairInput,
    UpdateRepairStatusInput,
};
use mobile_shop_system_lib::services::wallet as wallet_service;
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
        .expect("owner PIN");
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

impl Shop {
    async fn login_manager(&self) {
        auth::login(&self.pool, self.tokens.as_ref(), self.manager, PASSWORD)
            .await
            .expect("manager login");
    }
    async fn login_seller(&self) {
        auth::login(&self.pool, self.tokens.as_ref(), self.seller, PASSWORD)
            .await
            .expect("seller login");
    }
    async fn owner_approves(&self) {
        approval::approve_with_owner_pin(&self.pool, self.tokens.as_ref(), self.manager, OWNER_PIN)
            .await
            .expect("owner approves");
    }
}

fn base_create() -> CreateRepairInput {
    CreateRepairInput {
        service_kind: "hardware".into(),
        customer_name: "عميل".into(),
        customer_phone: "01000000000".into(),
        device_name: "Samsung Galaxy A16".into(),
        imei: None,
        device_lock: None,
        issue: "شاشة".into(),
        accessories: None,
        due_label: None,
        estimated_price_minor: 1000_00,
        parts_cost_minor: None,
        part_name: None,
        part_supplier: None,
        deposit_minor: 0,
        pay_method: Some("cash".into()),
        pay_wallet_id: None,
        technician_name: None,
        warranty_days: None,
        note: None,
        deliver_now: false,
        brand_id: None,
        model_name: None,
        device_condition: None,
        due_at: None,
        expected_part: None,
    }
}

fn deliver(id: &str, final_price_minor: i64) -> DeliverRepairInput {
    DeliverRepairInput {
        id: id.to_owned(),
        final_price_minor,
        parts_cost_minor: None,
        pay_method: "cash".into(),
        pay_wallet_id: None,
        technician_name: None,
        warranty_days: None,
        note: None,
        refund_pay_method: None,
        refund_wallet_id: None,
        confirm_part_lines: None,
    }
}

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./src/data/migrations");

#[tokio::test]
async fn historical_tickets_upgrade_with_identical_money() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("shop.db");
    let pool = SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .foreign_keys(true),
    )
    .await
    .expect("open v61 database");
    MIGRATOR.run_to(61, &pool).await.expect("migrate to 61");
    sqlx::query(
        "INSERT INTO users (id, display_name, role, verifier, created_at, updated_at)
         VALUES ('u-1', 'Peter', 'manager', 'fixture', 0, 0)",
    )
    .execute(&pool)
    .await
    .expect("user");
    // Delivered legacy ticket with typed part, and an open one with a
    // deposit above its estimate — the shapes history actually holds.
    for (id, ticket_no, status, estimated, final_price, parts, deposit, delivered_at) in [
        ("r-1", "R-1001", "delivered", 3200_00, 3200_00, 2100_00, 500_00, Some(2000)),
        ("r-2", "R-1002", "waiting", 1000_00, 0, 450_00, 1200_00, None),
    ] {
        sqlx::query(
            "INSERT INTO repairs
                (id, ticket_no, service_kind, customer_name, customer_phone,
                 device_name, device_lock, issue, accessories, due_label, status,
                 estimated_price_minor, final_price_minor, parts_cost_minor,
                 deposit_minor, pay_method, warranty_days, note,
                 created_by, created_at, delivered_at, part_name, part_supplier)
             VALUES (?1, ?2, 'hardware', 'عميل قديم', '0100', 'جهاز قديم', '9999',
                     'شاشة', 'جراب', 'بكره', ?3, ?4, ?5, ?6, ?7, 'cash', 14, '',
                     'u-1', 1000, ?8, 'شاشة أصلية', 'مورد الشاشات')",
        )
        .bind(id)
        .bind(ticket_no)
        .bind(status)
        .bind(estimated)
        .bind(final_price)
        .bind(parts)
        .bind(deposit)
        .bind(delivered_at)
        .execute(&pool)
        .await
        .expect("historical ticket");
    }
    let before: Vec<(String, i64, i64, i64, i64, String, String, String)> = sqlx::query_as(
        "SELECT id, estimated_price_minor, final_price_minor, parts_cost_minor,
                deposit_minor, status, part_name, due_label
           FROM repairs ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .expect("before snapshot");
    pool.close().await;

    let upgraded = db::open(&path).await.expect("upgrade through 0062");
    let after: Vec<(String, i64, i64, i64, i64, String, String, String)> = sqlx::query_as(
        "SELECT id, estimated_price_minor, final_price_minor, parts_cost_minor,
                deposit_minor, status, part_name, due_label
           FROM repairs ORDER BY id",
    )
    .fetch_all(&upgraded)
    .await
    .expect("after snapshot");
    assert_eq!(before, after, "historical money/status/labels identical");

    let new_columns: Vec<(Option<String>, String, Option<i64>, Option<i64>, Option<i64>)> =
        sqlx::query_as(
            "SELECT brand_id, device_condition, due_at, ready_at, refund_minor
               FROM repairs ORDER BY id",
        )
        .fetch_all(&upgraded)
        .await
        .expect("new columns");
    assert_eq!(
        new_columns,
        vec![
            (None, String::new(), None, None, None),
            (None, String::new(), None, None, None),
        ],
        "new columns start null/default; no invented history"
    );
    let lines: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM repair_part_lines")
        .fetch_one(&upgraded)
        .await
        .expect("part lines");
    assert_eq!(lines, 0, "no backfilled part lines");
    let ledger: Vec<i64> = sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
        .fetch_all(&upgraded)
        .await
        .expect("ledger");
    assert_eq!(ledger, (1..=62).collect::<Vec<i64>>());
}

#[tokio::test]
async fn expected_part_costs_nothing_until_confirmed_used() {
    let shop = shop().await;
    let mut input = base_create();
    input.expected_part = Some(ExpectedPartInput {
        part_name: "شاشة A16".into(),
        price_minor: 500_00,
        supplier_id: None,
        supplier_name: Some("مورد الشاشات".into()),
    });
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with expected part");
    assert_eq!(ticket.parts_cost_minor, Some(0), "expected part is not a cost yet");
    assert_eq!(ticket.part_name, "", "legacy fields stay empty on a line ticket");
    assert_eq!(ticket.part_lines.len(), 1);
    assert_eq!(ticket.part_lines[0].state, "expected");
    let line_id = ticket.part_lines[0].id.clone();

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    assert_eq!(overview.hardware.recorded_parts_cost_minor, Some(0));

    // Standalone confirmation is money/part sensitive: no PIN, no confirm.
    let refused = repair_service::confirm_repair_part_lines(
        &shop.pool,
        shop.tokens.as_ref(),
        &ticket.id,
        vec![PartLineConfirmation {
            line_id: line_id.clone(),
            state: "used".into(),
        }],
    )
    .await
    .expect_err("confirm without PIN refused");
    assert_eq!(refused.code(), "OWNER_APPROVAL_REQUIRED");

    shop.owner_approves().await;
    let confirmed = repair_service::confirm_repair_part_lines(
        &shop.pool,
        shop.tokens.as_ref(),
        &ticket.id,
        vec![PartLineConfirmation {
            line_id,
            state: "used".into(),
        }],
    )
    .await
    .expect("confirm with PIN");
    assert_eq!(confirmed.parts_cost_minor, Some(500_00), "cost counts once, at confirm");

    let delivered = repair_service::deliver_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        deliver(&ticket.id, 1000_00),
    )
    .await
    .expect("deliver");
    assert_eq!(delivered.collected_minor, 1000_00);
    assert_eq!(delivered.parts_cost_minor, Some(500_00));
    assert_eq!(delivered.net_profit_minor, Some(500_00));

    // A removed line is excluded from cost and kept as a row.
    let mut input = base_create();
    input.expected_part = Some(ExpectedPartInput {
        part_name: "بطارية".into(),
        price_minor: 300_00,
        supplier_id: None,
        supplier_name: None,
    });
    let ticket2 = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("second ticket");
    let mut delivery = deliver(&ticket2.id, 400_00);
    delivery.confirm_part_lines = Some(vec![PartLineConfirmation {
        line_id: ticket2.part_lines[0].id.clone(),
        state: "removed".into(),
    }]);
    let delivered2 = repair_service::deliver_repair(&shop.pool, shop.tokens.as_ref(), delivery)
        .await
        .expect("deliver with removed line");
    assert_eq!(delivered2.parts_cost_minor, Some(0), "removed line excluded");
    assert_eq!(delivered2.part_lines[0].state, "removed", "row kept, not deleted");
}

#[tokio::test]
async fn seller_simple_edit_ok_money_edit_needs_owner_pin() {
    let shop = shop().await;
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), base_create())
        .await
        .expect("create");

    shop.login_seller().await;
    let simple = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            customer_name: Some("عميل محدث".into()),
            note: Some("ملحوظة".into()),
            ..Default::default()
        },
    )
    .await
    .expect("seller simple edit");
    assert_eq!(simple.customer_name, "عميل محدث");

    // Mixed patch (simple + money) without PIN: refused and atomic.
    let refused = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            note: Some("لا يجب أن تحفظ".into()),
            estimated_price_minor: Some(900_00),
            ..Default::default()
        },
    )
    .await
    .expect_err("seller money edit refused");
    assert_eq!(refused.code(), "OWNER_APPROVAL_REQUIRED");
    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    let stored = overview.tickets.iter().find(|t| t.id == ticket.id).expect("ticket");
    assert_eq!(stored.note, "ملحوظة", "mixed patch saved nothing");
    assert_eq!(stored.estimated_price_minor, 1000_00);
    // Seller may not view cost: part-line prices and parts cost are masked.
    assert_eq!(stored.parts_cost_minor, None);

    // With the owner's PIN approval on the seller session, the edit lands
    // and the audit carries old/new plus the approver.
    shop.owner_approves().await;
    let edited = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            estimated_price_minor: Some(900_00),
            part_lines: Some(vec![PartLinePatch {
                id: None,
                part_name: "شاشة".into(),
                price_minor: 400_00,
                supplier_id: None,
                supplier_name: Some("مورد".into()),
            }]),
            ..Default::default()
        },
    )
    .await
    .expect("PIN-approved money edit");
    assert_eq!(edited.estimated_price_minor, 900_00);
    assert_eq!(edited.part_lines.len(), 1);
    assert_eq!(edited.part_lines[0].price_minor, None, "cost masked for seller");

    let detail: String = sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE event_type = 'repair_edited'
          AND json_extract(detail, '$.sensitive') = 1
          ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .fetch_one(&shop.pool)
    .await
    .expect("repair_edited audit");
    let detail: serde_json::Value = serde_json::from_str(&detail).expect("audit JSON");
    assert_eq!(detail["approved_by"].as_str(), Some(shop.manager.as_str().as_str()));
    assert_eq!(detail["changes"]["estimated_price_minor"]["old"], 1000_00);
    assert_eq!(detail["changes"]["estimated_price_minor"]["new"], 900_00);
}

#[tokio::test]
async fn price_increase_above_original_needs_customer_approval() {
    let shop = shop().await;
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), base_create())
        .await
        .expect("create");

    shop.owner_approves().await;
    let refused = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            estimated_price_minor: Some(1200_00),
            ..Default::default()
        },
    )
    .await
    .expect_err("increase without customer approval refused");
    assert_eq!(refused.code(), "REPAIR_CUSTOMER_APPROVAL_REQUIRED");

    shop.owner_approves().await;
    let edited = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            estimated_price_minor: Some(1200_00),
            customer_approval: Some(CustomerApprovalInput {
                approved_price_minor: 1200_00,
                approval_method: "whatsapp".into(),
            }),
            ..Default::default()
        },
    )
    .await
    .expect("increase with customer approval");
    assert_eq!(edited.estimated_price_minor, 1200_00);
    assert_eq!(edited.approved_price_minor, Some(1200_00));
    assert_eq!(edited.approval_method.as_deref(), Some("whatsapp"));
    assert!(edited.approved_at.is_some());
    assert_eq!(edited.original_estimated_price_minor, Some(1000_00));
}

#[tokio::test]
async fn lock_is_masked_reveal_is_audited_and_cleared_on_deliver() {
    let shop = shop().await;
    let mut input = base_create();
    input.device_lock = Some("2580-secret".into());
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with lock");
    assert_eq!(ticket.device_lock, "", "payload never carries the code");
    assert!(ticket.has_device_lock);

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    let serialized = serde_json::to_string(&overview.tickets).expect("serialize tickets");
    assert!(!serialized.contains("2580-secret"), "lock absent from list payload");

    shop.login_seller().await;
    let refused = repair_service::reveal_repair_lock(&shop.pool, shop.tokens.as_ref(), &ticket.id)
        .await
        .expect_err("seller reveal refused");
    assert_eq!(refused.code(), "PERMISSION_DENIED");

    shop.login_manager().await;
    let revealed = repair_service::reveal_repair_lock(&shop.pool, shop.tokens.as_ref(), &ticket.id)
        .await
        .expect("manager reveal");
    assert_eq!(revealed, "2580-secret");
    let audit_detail: String = sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE event_type = 'repair_lock_revealed' LIMIT 1",
    )
    .fetch_one(&shop.pool)
    .await
    .expect("reveal audit");
    assert!(!audit_detail.contains("2580-secret"), "audit never holds the value");

    repair_service::deliver_repair(&shop.pool, shop.tokens.as_ref(), deliver(&ticket.id, 1000_00))
        .await
        .expect("deliver");
    let after = repair_service::reveal_repair_lock(&shop.pool, shop.tokens.as_ref(), &ticket.id)
        .await
        .expect("reveal after deliver");
    assert_eq!(after, "", "lock cleared on delivery");
}

async fn wallet_balance(shop: &Shop, wallet_id: &str) -> i64 {
    let overview = wallet_service::wallets_overview(&shop.pool, shop.tokens.as_ref(), 0, 0, i64::MAX, None, 50)
        .await
        .expect("wallets overview");
    overview
        .wallets
        .iter()
        .find(|s| s.wallet.id.as_str() == wallet_id)
        .map(|s| s.balance_minor)
        .expect("wallet exists")
}

#[tokio::test]
async fn vodafone_deposit_lands_in_wallet_and_refund_returns_to_it() {
    let shop = shop().await;
    let before = wallet_balance(&shop, "vf").await;

    let mut input = base_create();
    input.deposit_minor = 800_00;
    input.pay_method = Some("vf".into());
    input.pay_wallet_id = Some("vf".into());
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with Vodafone deposit");
    assert_eq!(ticket.deposit_pay_method.as_deref(), Some("vf"));
    assert_eq!(ticket.deposit_wallet_id.as_deref(), Some("vf"));
    assert_eq!(
        wallet_balance(&shop, "vf").await - before,
        800_00,
        "deposit is in the wallet from intake"
    );
    let cash_postings: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM cash_source_postings WHERE source_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("cash postings");
    assert_eq!(cash_postings, 0, "wallet deposit is not drawer cash");

    // Final below deposit: explicit refund back to the same wallet.
    let delivered = repair_service::deliver_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        deliver(&ticket.id, 600_00),
    )
    .await
    .expect("deliver below deposit");
    assert_eq!(delivered.refund_minor, Some(200_00));
    assert_eq!(delivered.refund_pay_method.as_deref(), Some("vf"));
    assert_eq!(delivered.collected_minor, 600_00, "collected equals final after refund");
    assert_eq!(delivered.remaining_minor, 0);
    assert_eq!(
        wallet_balance(&shop, "vf").await - before,
        600_00,
        "wallet keeps exactly the final price"
    );

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    assert_eq!(overview.hardware.total_revenue_minor, 600_00);
    assert_eq!(overview.hardware.vf_collected_minor, 600_00);
    assert_eq!(overview.hardware.cash_collected_minor, 0);
    assert_eq!(overview.hardware.verified_refund_minor, 200_00);
}

#[tokio::test]
async fn cash_refund_final_below_deposit_posts_to_drawer() {
    let shop = shop().await;
    let mut input = base_create();
    input.deposit_minor = 500_00;
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with cash deposit");
    let delivered = repair_service::deliver_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        deliver(&ticket.id, 300_00),
    )
    .await
    .expect("deliver below deposit");
    assert_eq!(delivered.refund_minor, Some(200_00));
    assert_eq!(delivered.refund_pay_method.as_deref(), Some("cash"));
    assert_eq!(delivered.collected_minor, 300_00);
    let refund_posting: i64 = sqlx::query_scalar(
        "SELECT signed_minor FROM cash_source_postings
          WHERE source_kind = 'repair_cash_refund' AND source_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("cash refund posting");
    assert_eq!(refund_posting, -200_00);
}

#[tokio::test]
async fn intake_and_flow_need_no_imei_shift_or_drawer() {
    let shop = shop().await;
    // A brand row to pick from, as the shop's list would hold.
    sqlx::query(
        "INSERT INTO brands (id, name, device_type, sort_order, hidden, created_by, updated_by, created_at, updated_at)
         VALUES ('brand-1', 'Samsung', 'touch', 1, 0, ?1, ?1, 0, 0)",
    )
    .bind(shop.manager.as_str())
    .execute(&shop.pool)
    .await
    .expect("brand");

    let mut input = base_create();
    input.customer_name = String::new();
    input.customer_phone = String::new();
    input.imei = None;
    input.deposit_minor = 0;
    input.brand_id = Some("brand-1".into());
    input.model_name = Some("Galaxy A16".into());
    input.device_condition = Some("خدوش بسيطة، شغال".into());
    input.due_at = Some(1_800_000_000_000);
    input.technician_name = Some("حسن".into());
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("bare intake saves");
    assert_eq!(ticket.brand_id.as_deref(), Some("brand-1"));
    assert_eq!(ticket.due_at, Some(1_800_000_000_000));

    let waiting = repair_service::update_repair_status(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairStatusInput {
            id: ticket.id.clone(),
            status: "waiting".into(),
            technician_name: None,
            estimated_price_minor: None,
            parts_cost_minor: None,
            part_name: None,
            part_supplier: None,
            note: None,
            waiting_reason: Some("approval".into()),
        },
    )
    .await
    .expect("waiting for approval");
    assert_eq!(waiting.waiting_reason.as_deref(), Some("approval"));

    let ready = repair_service::update_repair_status(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairStatusInput {
            id: ticket.id.clone(),
            status: "ready".into(),
            technician_name: None,
            estimated_price_minor: None,
            parts_cost_minor: None,
            part_name: None,
            part_supplier: None,
            note: None,
            waiting_reason: None,
        },
    )
    .await
    .expect("ready");
    assert!(ready.ready_at.is_some(), "ready stamps ready_at");
    assert_eq!(ready.waiting_reason, None, "waiting reason clears off waiting");

    let back = repair_service::update_repair_status(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairStatusInput {
            id: ticket.id.clone(),
            status: "diagnosing".into(),
            technician_name: None,
            estimated_price_minor: None,
            parts_cost_minor: None,
            part_name: None,
            part_supplier: None,
            note: None,
            waiting_reason: None,
        },
    )
    .await
    .expect("back to diagnosing");
    assert_eq!(back.ready_at, None, "moving back clears ready_at");

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    assert!(!overview.fault_presets.is_empty(), "fault presets seeded on first use");
    assert!(overview.model_suggestions.iter().any(|m| m == "Galaxy A16"));
    assert!(overview.technician_suggestions.iter().any(|t| t == "حسن"));
    assert!(overview.brands.iter().any(|b| b.id == "brand-1"));

    let preset = repair_service::add_repair_fault_preset(
        &shop.pool,
        shop.tokens.as_ref(),
        "سماعة",
        "hardware",
    )
    .await
    .expect("add preset");
    repair_service::hide_repair_fault_preset(&shop.pool, shop.tokens.as_ref(), &preset.id)
        .await
        .expect("hide preset");
    let visible = repair_service::list_repair_fault_presets(&shop.pool, shop.tokens.as_ref(), false)
        .await
        .expect("list presets");
    assert!(!visible.iter().any(|p| p.id == preset.id), "hidden preset not listed");
}

#[tokio::test]
async fn stock_issue_links_expected_line_instead_of_being_blocked() {
    use mobile_shop_system_lib::domain::catalog::Disposition;
    use mobile_shop_system_lib::domain::identity::Sensitivity;
    use mobile_shop_system_lib::services::catalog::product::{self as catalog, NewProduct};
    use mobile_shop_system_lib::services::catalog::CatalogContext;
    use mobile_shop_system_lib::services::inventory::stock as inventory;

    let shop = shop().await;
    let manager_session = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("manager session");
    let ctx = CatalogContext::new(shop.pool.clone(), shop.tokens.clone());
    let product = catalog::create(
        &ctx,
        &manager_session,
        NewProduct {
            name: "شاشة A16 مخزن".into(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(900_00),
            category: None,
        },
    )
    .await
    .expect("product");
    let product_id = product.id.as_str().to_string();
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &product_id,
        5,
        450_00,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive stock");

    let mut input = base_create();
    input.expected_part = Some(ExpectedPartInput {
        part_name: "شاشة".into(),
        price_minor: 500_00,
        supplier_id: None,
        supplier_name: None,
    });
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("line ticket");

    let issue = repair_service::issue_repair_part(
        &shop.pool,
        shop.tokens.as_ref(),
        &ticket.id,
        &product_id,
        &uuid::Uuid::now_v7().to_string(),
    )
    .await
    .expect("stock issue not blocked by expected line");
    assert_eq!(issue.unit_cost_minor, 450_00);

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    let stored = overview.tickets.iter().find(|t| t.id == ticket.id).expect("ticket");
    assert_eq!(stored.part_lines.len(), 1, "expected line linked, not duplicated");
    assert_eq!(stored.part_lines[0].state, "used");
    assert_eq!(stored.part_lines[0].product_id.as_deref(), Some(product_id.as_str()));
    assert_eq!(stored.part_lines[0].price_minor, Some(450_00), "real stock cost wins");
    assert_eq!(stored.parts_cost_minor, Some(450_00), "counted once");

    let delivered = repair_service::deliver_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        deliver(&ticket.id, 1000_00),
    )
    .await
    .expect("deliver");
    assert_eq!(delivered.parts_cost_minor, Some(450_00));
    assert_eq!(delivered.net_profit_minor, Some(550_00));
}

#[tokio::test]
async fn deposit_edit_records_adjustment_and_closed_ticket_refuses_money() {
    let shop = shop().await;
    let mut input = base_create();
    input.deposit_minor = 500_00;
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with cash deposit");

    shop.owner_approves().await;
    let edited = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            deposit_minor: Some(650_00),
            ..Default::default()
        },
    )
    .await
    .expect("deposit edit with PIN");
    assert_eq!(edited.deposit_minor, 650_00);
    assert_eq!(edited.collected_minor, 650_00);
    let adjustment: i64 = sqlx::query_scalar(
        "SELECT signed_minor FROM repair_money_adjustments WHERE repair_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("deposit adjustment record");
    assert_eq!(adjustment, 150_00, "delta is its own append-only fact");

    repair_service::deliver_repair(&shop.pool, shop.tokens.as_ref(), deliver(&ticket.id, 1000_00))
        .await
        .expect("deliver");
    shop.owner_approves().await;
    let refused = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            estimated_price_minor: Some(900_00),
            ..Default::default()
        },
    )
    .await
    .expect_err("delivered money edit refused");
    assert_eq!(refused.code(), "REPAIR_TICKET_CLOSED_FOR_MONEY_EDIT");

    // Simple note edit on the delivered ticket still works.
    let noted = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            note: Some("العميل استلم".into()),
            ..Default::default()
        },
    )
    .await
    .expect("simple edit on delivered ticket");
    assert_eq!(noted.note, "العميل استلم");
}
