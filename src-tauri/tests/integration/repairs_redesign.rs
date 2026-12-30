//! Repairs redesign (`0062`): expected part lines, server-classified edits,
//! lock masking/reveal, deposit provenance, delivery refund, and the
//! historical-fixture upgrade keeping every figure identical.

use std::sync::Arc;

use super::{fresh, PASSWORD};
use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::identity::{approval_kind, ApprovalOperation, Role, UserId};
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session, users};
use mobile_shop_system_lib::services::repair::{
    self as repair_service, CancelRepairInput, CreateRepairInput, CustomerApprovalInput,
    DeliverRepairInput, ExpectedPartInput, PartLineConfirmation, PartLinePatch,
    UpdateRepairInput, UpdateRepairStatusInput,
};
use mobile_shop_system_lib::services::shift as shift_service;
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
    async fn owner_approves(&self, operation: ApprovalOperation) {
        approval::approve_with_owner_pin(&self.pool, self.tokens.as_ref(), self.manager, OWNER_PIN, operation)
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
        customer_approval: None,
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

    let upgraded = db::open(&path).await.expect("upgrade through 0068 (0067 reserved for the companion branch)");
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
    assert_eq!(ledger, (1..=66).chain([68]).collect::<Vec<i64>>());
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

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_PART_LINES_CONFIRM).with_target(&ticket.id)).await;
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
    // Confirming inside delivery needs the owner's PIN, like standalone.
    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_DELIVER).with_target(&ticket2.id)).await;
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
    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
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

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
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

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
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

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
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
    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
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

#[tokio::test]
async fn delivery_above_quote_needs_customer_approval_recorded_atomically() {
    let shop = shop().await;
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), base_create())
        .await
        .expect("create quoted 1000");

    shop.login_seller().await;
    let refused = repair_service::deliver_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        deliver(&ticket.id, 1200_00),
    )
    .await
    .expect_err("seller delivering above the quote without approval refused");
    assert_eq!(refused.code(), "REPAIR_CUSTOMER_APPROVAL_REQUIRED");

    // An approval below the final price does not cover it.
    let mut insufficient = deliver(&ticket.id, 1200_00);
    insufficient.customer_approval = Some(CustomerApprovalInput {
        approved_price_minor: 1100_00,
        approval_method: "call".into(),
    });
    let refused = repair_service::deliver_repair(&shop.pool, shop.tokens.as_ref(), insufficient)
        .await
        .expect_err("approval below final refused");
    assert_eq!(refused.code(), "REPAIR_CUSTOMER_APPROVAL_REQUIRED");

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    let stored = overview.tickets.iter().find(|t| t.id == ticket.id).expect("ticket");
    assert_ne!(stored.status, "delivered", "refusals delivered nothing");
    assert_eq!(stored.approved_price_minor, None, "refusals recorded no approval");

    let mut approved = deliver(&ticket.id, 1200_00);
    approved.customer_approval = Some(CustomerApprovalInput {
        approved_price_minor: 1200_00,
        approval_method: "whatsapp".into(),
    });
    let delivered = repair_service::deliver_repair(&shop.pool, shop.tokens.as_ref(), approved)
        .await
        .expect("deliver with customer approval");
    assert_eq!(delivered.status, "delivered");
    assert_eq!(delivered.final_price_minor, 1200_00);
    assert_eq!(delivered.approved_price_minor, Some(1200_00));
    assert_eq!(delivered.approval_method.as_deref(), Some("whatsapp"));
    assert!(delivered.approved_at.is_some());
    assert_eq!(
        delivered.approved_by.as_deref(),
        Some(shop.seller.as_str().as_str()),
        "the operator who recorded the approval is named"
    );
    assert_eq!(delivered.original_estimated_price_minor, Some(1000_00));
}

#[tokio::test]
async fn part_confirmation_via_delivery_needs_owner_pin() {
    let shop = shop().await;
    let mut input = base_create();
    input.expected_part = Some(ExpectedPartInput {
        part_name: "شاشة A16".into(),
        price_minor: 500_00,
        supplier_id: None,
        supplier_name: None,
    });
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with expected part");
    let line_id = ticket.part_lines[0].id.clone();

    shop.login_seller().await;
    let mut delivery = deliver(&ticket.id, 1000_00);
    delivery.confirm_part_lines = Some(vec![PartLineConfirmation {
        line_id: line_id.clone(),
        state: "used".into(),
    }]);
    let refused = repair_service::deliver_repair(&shop.pool, shop.tokens.as_ref(), delivery.clone())
        .await
        .expect_err("seller confirming parts via delivery without PIN refused");
    assert_eq!(refused.code(), "OWNER_APPROVAL_REQUIRED");

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    let stored = overview.tickets.iter().find(|t| t.id == ticket.id).expect("ticket");
    assert_ne!(stored.status, "delivered", "refusal delivered nothing");
    assert_eq!(stored.part_lines[0].state, "expected", "refusal confirmed nothing");

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_DELIVER).with_target(&ticket.id)).await;
    let delivered = repair_service::deliver_repair(&shop.pool, shop.tokens.as_ref(), delivery)
        .await
        .expect("owner-approved confirmation via delivery");
    assert_eq!(delivered.status, "delivered");
    assert_eq!(delivered.part_lines[0].state, "used");
    assert_eq!(delivered.parts_cost_minor, None, "cost masked for the seller");
    shop.login_manager().await;
    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("manager overview");
    let stored = overview.tickets.iter().find(|t| t.id == ticket.id).expect("ticket");
    assert_eq!(stored.parts_cost_minor, Some(500_00), "confirmed cost counts once");
}

#[tokio::test]
async fn deposit_correction_is_dated_in_its_own_period() {
    let shop = shop().await;
    let mut input = base_create();
    input.deposit_minor = 500_00;
    input.technician_name = Some("حسن".into());
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with cash deposit");
    // Intake was two days ago; the correction happens today.
    let created_at = ticket.created_at - 2 * 86_400_000;
    sqlx::query("UPDATE repairs SET created_at = ?1 WHERE id = ?2")
        .bind(created_at)
        .bind(&ticket.id)
        .execute(&shop.pool)
        .await
        .expect("backdate intake");

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
    repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            deposit_minor: Some(650_00),
            ..Default::default()
        },
    )
    .await
    .expect("deposit correction with PIN");
    let adjusted_at: i64 = sqlx::query_scalar(
        "SELECT occurred_at FROM repair_money_adjustments WHERE repair_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("adjustment time");

    // The historical intake day keeps the original 500 exactly.
    let intake_day = repair_service::repairs_overview(
        &shop.pool,
        shop.tokens.as_ref(),
        Some(created_at),
        Some(created_at),
    )
    .await
    .expect("intake period");
    assert_eq!(intake_day.hardware.deposit_collected_minor, 500_00);
    assert_eq!(intake_day.hardware.total_revenue_minor, 500_00);
    assert_eq!(intake_day.hardware.cash_collected_minor, 500_00);
    assert_eq!(intake_day.hardware.net_profit_minor, Some(500_00));
    let tech = intake_day
        .technicians
        .iter()
        .find(|t| t.technician_name == "حسن")
        .expect("technician on intake day");
    assert_eq!(tech.total_revenue_minor, 500_00);

    // The correction day carries the signed +150 only.
    let correction_day = repair_service::repairs_overview(
        &shop.pool,
        shop.tokens.as_ref(),
        Some(adjusted_at),
        Some(adjusted_at),
    )
    .await
    .expect("correction period");
    assert_eq!(correction_day.hardware.deposit_collected_minor, 150_00);
    assert_eq!(correction_day.hardware.total_revenue_minor, 150_00);
    assert_eq!(correction_day.hardware.cash_collected_minor, 150_00);
    assert_eq!(correction_day.hardware.net_profit_minor, Some(150_00));
    assert_eq!(correction_day.hardware.recorded_profit_minor, Some(150_00));
    let tech = correction_day
        .technicians
        .iter()
        .find(|t| t.technician_name == "حسن")
        .expect("technician on correction day");
    assert_eq!(tech.total_revenue_minor, 150_00);
    assert_eq!(tech.net_profit_minor, Some(150_00));

    // All periods together still sum to the current deposit.
    let all = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("all time");
    assert_eq!(all.hardware.deposit_collected_minor, 650_00);
    assert_eq!(all.hardware.total_revenue_minor, 650_00);
}

#[tokio::test]
async fn deposit_method_change_is_dated_and_shift_totals_stay_exact() {
    let shop = shop().await;
    let vf_before = wallet_balance(&shop, "vf").await;
    let mut input = base_create();
    input.deposit_minor = 500_00;
    input.pay_method = Some("vf".into());
    input.pay_wallet_id = Some("vf".into());
    input.technician_name = Some("حسن".into());
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with Vodafone deposit");
    let created_at = ticket.created_at - 2 * 86_400_000;
    sqlx::query("UPDATE repairs SET created_at = ?1 WHERE id = ?2")
        .bind(created_at)
        .bind(&ticket.id)
        .execute(&shop.pool)
        .await
        .expect("backdate intake");
    assert_eq!(wallet_balance(&shop, "vf").await - vf_before, 500_00);

    // The correction happens inside today's shift: it was cash all along.
    shift_service::open_shift(&shop.pool, shop.tokens.as_ref(), 0)
        .await
        .expect("open shift");
    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
    repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            deposit_pay_method: Some("cash".into()),
            deposit_wallet_id: Some(None),
            ..Default::default()
        },
    )
    .await
    .expect("method correction with PIN");
    assert_eq!(
        wallet_balance(&shop, "vf").await - vf_before,
        0,
        "the deposit no longer sits in the wallet"
    );
    let adjusted_at: i64 = sqlx::query_scalar(
        "SELECT MAX(occurred_at) FROM repair_money_adjustments WHERE repair_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("adjustment time");

    // Intake day: Vodafone, as it was. Correction day: -500 vf, +500 cash.
    let intake_day = repair_service::repairs_overview(
        &shop.pool,
        shop.tokens.as_ref(),
        Some(created_at),
        Some(created_at),
    )
    .await
    .expect("intake period");
    assert_eq!(intake_day.hardware.deposit_collected_minor, 500_00);
    assert_eq!(intake_day.hardware.vf_collected_minor, 500_00);
    assert_eq!(intake_day.hardware.cash_collected_minor, 0);
    let correction_day = repair_service::repairs_overview(
        &shop.pool,
        shop.tokens.as_ref(),
        Some(adjusted_at),
        Some(adjusted_at),
    )
    .await
    .expect("correction period");
    assert_eq!(correction_day.hardware.deposit_collected_minor, 0);
    assert_eq!(correction_day.hardware.total_revenue_minor, 0);
    assert_eq!(correction_day.hardware.vf_collected_minor, -500_00);
    assert_eq!(correction_day.hardware.cash_collected_minor, 500_00);
    assert_eq!(correction_day.hardware.net_profit_minor, Some(0));
    let tech = correction_day
        .technicians
        .iter()
        .find(|t| t.technician_name == "حسن")
        .expect("technician on correction day");
    assert_eq!(tech.total_revenue_minor, 0, "method move is revenue-neutral");

    // Today's drawer holds the corrected cash exactly once.
    let totals = shift_service::current_shift_summary(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("shift summary")
        .open_shift
        .expect("open shift")
        .totals;
    assert_eq!(totals.services_cash_in_minor, 500_00);
    assert_eq!(totals.expected_cash_minor, 500_00);
}

#[tokio::test]
async fn deposit_correction_lands_in_its_own_shift_not_the_intake_shift() {
    let shop = shop().await;
    let first = shift_service::open_shift(&shop.pool, shop.tokens.as_ref(), 0)
        .await
        .expect("first shift");
    let mut input = base_create();
    input.deposit_minor = 500_00;
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("cash deposit in first shift");
    shift_service::close_shift(
        &shop.pool,
        shop.tokens.as_ref(),
        first.shift.id.as_str(),
        500_00,
        None,
    )
    .await
    .expect("close first shift");
    shift_service::open_shift(&shop.pool, shop.tokens.as_ref(), 500_00)
        .await
        .expect("second shift");

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
    repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            deposit_minor: Some(650_00),
            ..Default::default()
        },
    )
    .await
    .expect("deposit correction in second shift");

    let current = shift_service::current_shift_summary(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("shift summary")
        .open_shift
        .expect("open shift")
        .totals;
    assert_eq!(current.services_cash_in_minor, 150_00, "only the correction");
    assert_eq!(current.expected_cash_minor, 650_00);

    let mut conn = shop.pool.acquire().await.expect("connection");
    let closed = mobile_shop_system_lib::data::repositories::shift::find_by_id(
        &mut conn,
        first.shift.id.as_str(),
    )
    .await
    .expect("read first shift")
    .expect("first shift exists");
    let past = mobile_shop_system_lib::data::repositories::shift::compute_shift_totals(
        &mut conn, &closed,
    )
    .await
    .expect("first shift totals");
    assert_eq!(past.services_cash_in_minor, 500_00, "intake shift never rewrites");
    assert_eq!(past.expected_cash_minor, 500_00);
}

#[tokio::test]
async fn imei_edit_is_simple_lock_edit_needs_owner_pin_and_stays_secret() {
    let shop = shop().await;
    let mut input = base_create();
    input.imei = Some("356789012345670".into());
    input.device_lock = Some("old-lock-1111".into());
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with imei and lock");

    shop.login_seller().await;
    let edited = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            imei: Some(Some("356789012345671".into())),
            ..Default::default()
        },
    )
    .await
    .expect("seller IMEI edit is simple");
    assert_eq!(edited.imei.as_deref(), Some("356789012345671"));
    let detail: String = sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE event_type = 'repair_edited'
          ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .fetch_one(&shop.pool)
    .await
    .expect("imei audit");
    let detail: serde_json::Value = serde_json::from_str(&detail).expect("audit JSON");
    assert_eq!(detail["changes"]["imei"]["old"], "356789012345670");
    assert_eq!(detail["changes"]["imei"]["new"], "356789012345671");

    // Lock change without the owner's PIN: refused, old code intact.
    let refused = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            device_lock: Some(Some("new-lock-2222".into())),
            ..Default::default()
        },
    )
    .await
    .expect_err("seller lock edit without PIN refused");
    assert_eq!(refused.code(), "OWNER_APPROVAL_REQUIRED");

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
    let edited = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            device_lock: Some(Some("new-lock-2222".into())),
            ..Default::default()
        },
    )
    .await
    .expect("owner-approved lock edit");
    assert_eq!(edited.device_lock, "", "the value is never returned");
    assert!(edited.has_device_lock);
    let detail: String = sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE event_type = 'repair_edited'
          AND json_extract(detail, '$.device_lock_changed') = 1
          ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .fetch_one(&shop.pool)
    .await
    .expect("lock audit");
    assert!(!detail.contains("new-lock-2222"), "audit never holds the new value");
    assert!(!detail.contains("old-lock-1111"), "audit never holds the old value");
    let detail: serde_json::Value = serde_json::from_str(&detail).expect("audit JSON");
    assert_eq!(detail["changes"]["device_lock_changed"], true);
    assert_eq!(
        detail["approved_by"].as_str(),
        Some(shop.manager.as_str().as_str())
    );

    shop.login_manager().await;
    let revealed = repair_service::reveal_repair_lock(&shop.pool, shop.tokens.as_ref(), &ticket.id)
        .await
        .expect("manager reveal");
    assert_eq!(revealed, "new-lock-2222");

    // Clearing both: IMEI simple, lock still PIN-gated.
    let cleared = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            imei: Some(None),
            ..Default::default()
        },
    )
    .await
    .expect("clear imei");
    assert_eq!(cleared.imei, None);
    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_UPDATE).with_target(&ticket.id)).await;
    let cleared = repair_service::update_repair(
        &shop.pool,
        shop.tokens.as_ref(),
        UpdateRepairInput {
            id: ticket.id.clone(),
            device_lock: Some(None),
            ..Default::default()
        },
    )
    .await
    .expect("clear lock with PIN");
    assert!(!cleared.has_device_lock);
}

#[tokio::test]
async fn cancellation_vodafone_deposit_refunded_cash_keeps_wallet_and_leaves_drawer() {
    let shop = shop().await;
    let vf_before = wallet_balance(&shop, "vf").await;
    let mut input = base_create();
    input.deposit_minor = 800_00;
    input.pay_method = Some("vf".into());
    input.pay_wallet_id = Some("vf".into());
    input.technician_name = Some("حسن".into());
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with Vodafone deposit");
    assert_eq!(wallet_balance(&shop, "vf").await - vf_before, 800_00);

    shift_service::open_shift(&shop.pool, shop.tokens.as_ref(), 1000_00)
        .await
        .expect("open shift");
    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    let cancelled = repair_service::cancel_repair_with_refund_destination(
        &shop.pool,
        shop.tokens.as_ref(),
        CancelRepairInput {
            id: ticket.id.clone(),
            note: None,
            cash_payout_confirmed: false,
            refund_pay_method: Some("cash".into()),
            refund_wallet_id: None,
        },
    )
    .await
    .expect("cancel refunded in cash");
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(cancelled.cancellation_refund_minor, Some(800_00));
    assert_eq!(cancelled.cancellation_refund_pay_method.as_deref(), Some("cash"));
    assert_eq!(cancelled.cancellation_refund_wallet_id, None);
    assert!(cancelled.cancellation_refunded_at.is_some());

    assert_eq!(
        wallet_balance(&shop, "vf").await - vf_before,
        800_00,
        "the money stayed in the wallet"
    );
    let posting: i64 = sqlx::query_scalar(
        "SELECT signed_minor FROM cash_source_postings
          WHERE source_kind = 'repair_cash_refund' AND source_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("cash refund posting");
    assert_eq!(posting, -800_00, "the drawer paid it out");
    let uncertain: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM uncertain_repair_refunds WHERE repair_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("uncertain count");
    assert_eq!(uncertain, 0, "a recorded destination is never uncertain");

    let totals = shift_service::current_shift_summary(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("shift summary")
        .open_shift
        .expect("open shift")
        .totals;
    assert_eq!(totals.expected_cash_minor, 200_00, "1000 opening - 800 refund");

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    assert_eq!(overview.hardware.total_revenue_minor, 0);
    assert_eq!(overview.hardware.vf_collected_minor, 800_00);
    assert_eq!(overview.hardware.cash_collected_minor, -800_00);
    assert_eq!(overview.hardware.verified_refund_minor, 800_00);
    assert_eq!(overview.hardware.unresolved_refund_count, 0);
}

#[tokio::test]
async fn cancellation_vodafone_deposit_refunded_to_wallet_leaves_wallet() {
    let shop = shop().await;
    let vf_before = wallet_balance(&shop, "vf").await;
    let mut input = base_create();
    input.deposit_minor = 600_00;
    input.pay_method = Some("vf".into());
    input.pay_wallet_id = Some("vf".into());
    let ticket = repair_service::create_repair(&shop.pool, shop.tokens.as_ref(), input)
        .await
        .expect("create with Vodafone deposit");
    assert_eq!(wallet_balance(&shop, "vf").await - vf_before, 600_00);

    shop.owner_approves(ApprovalOperation::new(approval_kind::REPAIR_CANCEL_REFUND).with_target(&ticket.id)).await;
    let cancelled = repair_service::cancel_repair_with_refund_destination(
        &shop.pool,
        shop.tokens.as_ref(),
        CancelRepairInput {
            id: ticket.id.clone(),
            note: None,
            cash_payout_confirmed: false,
            refund_pay_method: Some("vf".into()),
            refund_wallet_id: Some("vf".into()),
        },
    )
    .await
    .expect("cancel refunded to wallet");
    assert_eq!(cancelled.cancellation_refund_minor, Some(600_00));
    assert_eq!(cancelled.cancellation_refund_pay_method.as_deref(), Some("vf"));
    assert_eq!(cancelled.cancellation_refund_wallet_id.as_deref(), Some("vf"));

    assert_eq!(
        wallet_balance(&shop, "vf").await - vf_before,
        0,
        "the refund left the wallet"
    );
    let postings: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM cash_source_postings WHERE source_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("cash postings");
    assert_eq!(postings, 0, "no drawer cash moved");
    let uncertain: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM uncertain_repair_refunds WHERE repair_id = ?1",
    )
    .bind(&ticket.id)
    .fetch_one(&shop.pool)
    .await
    .expect("uncertain count");
    assert_eq!(uncertain, 0);

    // Wallet period stats follow the same dated destination.
    let overview = wallet_service::wallets_overview(
        &shop.pool,
        shop.tokens.as_ref(),
        0,
        0,
        i64::MAX,
        None,
        50,
    )
    .await
    .expect("wallets overview");
    let vf = overview
        .wallets
        .iter()
        .find(|s| s.wallet.id.as_str() == "vf")
        .expect("vf wallet");
    assert_eq!(vf.period.sales_in_minor, 0, "+600 deposit -600 refund");
    assert_eq!(vf.balance_minor, vf_before);

    let overview = repair_service::repairs_overview(&shop.pool, shop.tokens.as_ref(), None, None)
        .await
        .expect("overview");
    assert_eq!(overview.hardware.total_revenue_minor, 0);
    assert_eq!(overview.hardware.vf_collected_minor, 0);
    assert_eq!(overview.hardware.cash_collected_minor, 0);
    assert_eq!(overview.hardware.verified_refund_minor, 600_00);
    assert_eq!(overview.hardware.unresolved_refund_count, 0);
}
