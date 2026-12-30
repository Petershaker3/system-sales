//! Stock redesign (`0060`): the merchant quick list, purchase invoices with a
//! balance, and the owner's direct edit of quantity / wholesale cost / sale
//! price / merchant — against real SQLite and the real service layer.
//!
//! The claims under test:
//!
//! * a merchant is one row per normalised name, however it is typed;
//! * a supplier delivery is ONE purchase invoice in the same transaction as
//!   its lines — a bad line saves nothing, not even the merchant or invoice;
//! * the balance owed is `total - paid`, on the invoice and on the merchant;
//! * the owner edit is `Sensitive` (owner PIN), a seller is refused by
//!   permission, and every hand-changed figure carries its reason in audit;
//! * IMEI stays optional: a new phone model and an accessory arrive with
//!   zero IMEIs in optional mode;
//! * history written before `0060` reads back with identical figures, its
//!   merchants backfilled from receipt names — used-handset sellers excluded.

use std::sync::Arc;

use super::PASSWORD;
use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::catalog::{Disposition, DEFAULT_BRANDS};
use mobile_shop_system_lib::domain::identity::{approval_kind, ApprovalOperation, Role, Sensitivity, UserId};
use mobile_shop_system_lib::domain::organisation::DEFAULT_CATEGORIES;
use mobile_shop_system_lib::domain::supplier::SupplierName;
use mobile_shop_system_lib::domain::unit::ReceiptKind;
use mobile_shop_system_lib::services::catalog::product::{self as catalog, NewProduct};
use mobile_shop_system_lib::services::catalog::{brands, CatalogContext};
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session, users};
use mobile_shop_system_lib::services::inventory::stock::{
    self as inventory, DocumentLine, NewCountedProduct, NewPhoneProduct, OwnerEditInput,
    ReceiptPaperwork,
};
use mobile_shop_system_lib::services::organisation::categories;
use sqlx::SqlitePool;

const OWNER_PIN: &str = "2580";
const SELLER_PASSWORD: &str = "seller password 1";

struct Shop {
    pool: SqlitePool,
    tokens: Arc<InMemoryTokenStore>,
    owner: UserId,
}

async fn shop() -> Shop {
    let pool = db::open_in_memory().await.expect("in-memory database");
    let tokens = Arc::new(InMemoryTokenStore::new());
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");
    auth::login(&pool, tokens.as_ref(), created.user_id, PASSWORD)
        .await
        .expect("login");
    categories::add_default_categories(&pool)
        .await
        .expect("default categories");
    brands::add_default_brands(&pool)
        .await
        .expect("default brands");
    Shop {
        pool,
        tokens,
        owner: created.user_id,
    }
}

async fn product(shop: &Shop, name: &str, sale_price_minor: Option<i64>) -> String {
    let ctx = CatalogContext::new(shop.pool.clone(), shop.tokens.clone());
    let current = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("session");
    catalog::create(
        &ctx,
        &current,
        NewProduct {
            name: name.to_string(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor,
            category: None,
        },
    )
    .await
    .expect("create product")
    .id
    .as_str()
    .to_string()
}

async fn owner_approves(shop: &Shop, operation: ApprovalOperation) {
    let current = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("session");
    let holders = pin::pin_holders(&shop.pool).await.expect("PIN holders");
    if !holders.contains(&shop.owner.as_str()) {
        pin::set_own_pin(&shop.pool, &current, None, OWNER_PIN)
            .await
            .expect("set owner PIN");
    }
    approval::approve_with_owner_pin(&shop.pool, shop.tokens.as_ref(), shop.owner, OWNER_PIN, operation)
        .await
        .expect("approve with owner PIN");
}

fn line(product_id: &str, quantity: i64, unit_cost_minor: i64) -> DocumentLine {
    DocumentLine {
        product_id: Some(product_id.to_string()),
        new_item: None,
        new_phone: None,
        quantity,
        unit_cost_minor,
        imeis: Vec::new(),
    }
}

async fn count(pool: &SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(pool)
        .await
        .expect("count query")
}

#[tokio::test]
async fn a_merchant_is_one_row_per_normalised_name_and_carries_its_balance() {
    let shop = shop().await;
    let charger = product(&shop, "شاحن", Some(15_000)).await;

    let created = inventory::create_supplier(
        &shop.pool,
        shop.tokens.as_ref(),
        "Al Nour",
        Some("01000000000"),
        None,
    )
    .await
    .expect("create merchant");
    assert_eq!(created.invoice_count, 0);
    assert_eq!(created.balance_minor, 0);
    assert_eq!(created.last_purchase_date, None);

    // The same merchant, typed with different case and spacing, is the same
    // row — returned unchanged rather than duplicated.
    let again = inventory::create_supplier(
        &shop.pool,
        shop.tokens.as_ref(),
        "  al nour ",
        Some("01111111111"),
        None,
    )
    .await
    .expect("idempotent create");
    assert_eq!(again.id, created.id);
    assert_eq!(again.name, "Al Nour");
    assert_eq!(again.phone.as_deref(), Some("01000000000"));
    assert_eq!(count(&shop.pool, "SELECT COUNT(*) FROM suppliers").await, 1);

    // A delivery typed with the merchant's name links to that same row and
    // the balance shows on the quick list.
    let saved = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        Some(SupplierName::parse("AL NOUR").expect("name")),
        None,
        Some(4_000),
        &ReceiptPaperwork {
            document_ref: Some("INV-1".to_string()),
            purchase_date: Some("2026-12-20".to_string()),
            ..Default::default()
        },
        &[line(&charger, 10, 1_000)],
    )
    .await
    .expect("receive delivery");
    assert_eq!(saved.supplier_id.as_deref(), Some(created.id.as_str()));
    assert_eq!(saved.total_minor, 10_000);
    assert_eq!(saved.paid_minor, 4_000);
    assert_eq!(saved.balance_minor, 6_000);
    assert!(saved.purchase_invoice_id.is_some());

    let list = inventory::list_suppliers(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("list merchants");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].invoice_count, 1);
    assert_eq!(list[0].total_minor, 10_000);
    assert_eq!(list[0].paid_minor, 4_000);
    assert_eq!(list[0].balance_minor, 6_000);
    assert_eq!(list[0].last_purchase_date.as_deref(), Some("2026-12-20"));

    // The item now defaults to the merchant it came from.
    session::reauthenticate(&shop.pool, shop.tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate for cost");
    let position = inventory::position(&shop.pool, shop.tokens.as_ref(), &charger)
        .await
        .expect("position");
    assert_eq!(position.supplier_id.as_deref(), Some(created.id.as_str()));
    assert_eq!(position.supplier_name.as_deref(), Some("Al Nour"));
    assert_eq!(position.registered_unit_count, 0);
}

#[tokio::test]
async fn a_purchase_invoice_is_atomic_and_reads_back_with_its_lines() {
    let shop = shop().await;
    let charger = product(&shop, "شاحن", Some(15_000)).await;
    let cable = product(&shop, "كابل", Some(5_000)).await;
    let merchant = inventory::create_supplier(&shop.pool, shop.tokens.as_ref(), "النور", None, None)
        .await
        .expect("merchant");

    let saved = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        None,
        Some(&merchant.id),
        Some(20_000),
        &ReceiptPaperwork {
            document_ref: Some("فاتورة ٧٧".to_string()),
            purchase_date: Some("2026-12-28".to_string()),
            note: Some("دفعة أولى".to_string()),
            ..Default::default()
        },
        &[
            line(&charger, 10, 1_000),
            line(&cable, 20, 500),
            DocumentLine {
                product_id: None,
                new_item: Some(NewCountedProduct {
                    name: "سماعة".to_string(),
                    category_id: None,
                    sale_price_minor: Some(30_000),
                }),
                new_phone: None,
                quantity: 2,
                unit_cost_minor: 9_000,
                imeis: Vec::new(),
            },
        ],
    )
    .await
    .expect("multi-line delivery");
    // 10*1000 + 20*500 + 2*9000 = 38_000; paid 20_000; owed 18_000.
    assert_eq!(saved.total_minor, 38_000);
    assert_eq!(saved.balance_minor, 18_000);
    let invoice_id = saved.purchase_invoice_id.clone().expect("invoice id");

    // Every movement is linked to the invoice and the merchant, and keeps
    // the name snapshot.
    let linked: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT supplier_id, purchase_invoice_id, supplier_name
           FROM stock_movements WHERE kind = 'receipt' ORDER BY id",
    )
    .fetch_all(&shop.pool)
    .await
    .expect("receipt movements");
    assert_eq!(linked.len(), 3);
    for (supplier_id, movement_invoice, snapshot) in &linked {
        assert_eq!(supplier_id.as_deref(), Some(merchant.id.as_str()));
        assert_eq!(movement_invoice.as_deref(), Some(invoice_id.as_str()));
        assert_eq!(snapshot.as_deref(), Some("النور"));
    }

    // All three items default to the merchant now, the new one included.
    let sourced: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM products WHERE supplier_id = ?1",
    )
    .bind(&merchant.id)
    .fetch_one(&shop.pool)
    .await
    .expect("sourced products");
    assert_eq!(sourced, 3);

    // The invoice reads back whole: header, balance and lines.
    let invoices = inventory::list_purchase_invoices(&shop.pool, shop.tokens.as_ref(), 10, 0)
        .await
        .expect("list invoices");
    assert_eq!(invoices.len(), 1);
    let invoice = &invoices[0];
    assert_eq!(invoice.id, invoice_id);
    assert_eq!(invoice.supplier_name.as_deref(), Some("النور"));
    assert_eq!(invoice.document_ref.as_deref(), Some("فاتورة ٧٧"));
    assert_eq!(invoice.purchase_date.as_deref(), Some("2026-12-28"));
    assert_eq!(invoice.total_minor, 38_000);
    assert_eq!(invoice.paid_minor, 20_000);
    assert_eq!(invoice.balance_minor, 18_000);
    assert_eq!(invoice.line_count, 3);
    assert_eq!(invoice.total_quantity, 32);
    let line_total: i64 = invoice.lines.iter().map(|l| l.line_total_minor).sum();
    assert_eq!(line_total, 38_000);

    // One bad line saves NOTHING: no invoice, no movement, no stock change,
    // and not even the merchant the typed name would have created.
    let movements_before = count(&shop.pool, "SELECT COUNT(*) FROM stock_movements").await;
    let failed = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        Some(SupplierName::parse("تاجر جديد").expect("name")),
        None,
        Some(0),
        &ReceiptPaperwork::default(),
        &[
            line(&charger, 5, 1_000),
            line("00000000-0000-7000-8000-000000000000", 1, 100),
        ],
    )
    .await;
    assert!(failed.is_err(), "a line naming no product must refuse the document");
    assert_eq!(count(&shop.pool, "SELECT COUNT(*) FROM purchase_invoices").await, 1);
    assert_eq!(
        count(&shop.pool, "SELECT COUNT(*) FROM stock_movements").await,
        movements_before
    );
    assert_eq!(count(&shop.pool, "SELECT COUNT(*) FROM suppliers").await, 1);
    session::reauthenticate(&shop.pool, shop.tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate for cost");
    let position = inventory::position(&shop.pool, shop.tokens.as_ref(), &charger)
        .await
        .expect("position");
    assert_eq!(position.quantity, 10, "the good line rolled back with the bad one");
}

#[tokio::test]
async fn paid_must_fit_the_invoice_and_opening_stock_is_not_a_purchase() {
    let shop = shop().await;
    let charger = product(&shop, "شاحن", None).await;
    let merchant = inventory::create_supplier(&shop.pool, shop.tokens.as_ref(), "النور", None, None)
        .await
        .expect("merchant");

    let overpaid = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        None,
        Some(&merchant.id),
        Some(10_001),
        &ReceiptPaperwork::default(),
        &[line(&charger, 10, 1_000)],
    )
    .await
    .expect_err("paid more than the total");
    assert_eq!(overpaid.code(), "PURCHASE_PAID_INVALID");

    let negative = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        None,
        Some(&merchant.id),
        Some(-1),
        &ReceiptPaperwork::default(),
        &[line(&charger, 10, 1_000)],
    )
    .await
    .expect_err("negative paid");
    assert_eq!(negative.code(), "PURCHASE_PAID_INVALID");

    // Opening stock: no merchant, no payment, no invoice.
    let opening_paid = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Opening,
        None,
        None,
        Some(100),
        &ReceiptPaperwork::default(),
        &[line(&charger, 3, 800)],
    )
    .await
    .expect_err("opening stock takes no payment");
    assert_eq!(opening_paid.code(), "PURCHASE_PAID_INVALID");

    let opening_merchant = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Opening,
        None,
        Some(&merchant.id),
        None,
        &ReceiptPaperwork::default(),
        &[line(&charger, 3, 800)],
    )
    .await
    .expect_err("opening stock names no merchant");
    assert_eq!(opening_merchant.code(), "RECEIPT_OPENING_HAS_SUPPLIER");

    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_OPENING_RECEIVE).with_amount(2_400)).await;
    let opening = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Opening,
        None,
        None,
        None,
        &ReceiptPaperwork::default(),
        &[line(&charger, 3, 800)],
    )
    .await
    .expect("opening stock");
    assert_eq!(opening.purchase_invoice_id, None);
    assert_eq!(opening.total_minor, 2_400);
    assert_eq!(opening.paid_minor, 0);
    assert_eq!(opening.balance_minor, 0);
    assert_eq!(count(&shop.pool, "SELECT COUNT(*) FROM purchase_invoices").await, 0);
}

#[tokio::test]
async fn the_owner_edits_quantity_cost_price_and_merchant_with_a_reason() {
    let shop = shop().await;
    let charger = product(&shop, "شاحن", Some(15_000)).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        10,
        1_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("stock 10 at 1000");
    let merchant = inventory::create_supplier(&shop.pool, shop.tokens.as_ref(), "النور", None, None)
        .await
        .expect("merchant");

    // No reason, no edit.
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_OWNER_EDIT).with_target(&charger)).await;
    let no_reason = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            quantity: Some(12),
            reason: "  ".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect_err("reason is required");
    assert_eq!(no_reason.code(), "STOCK_ADJUSTMENT_REASON_INVALID");

    // Quantity up, surplus priced at the stated wholesale cost; sale price
    // and merchant set in the same edit.
    let outcome = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            quantity: Some(12),
            unit_cost_minor: Some(1_200),
            sale_price_minor: Some(20_000),
            supplier_id: Some(merchant.id.clone()),
            reason: "لقيت قطعتين في المخزن".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect("owner edit");
    assert_eq!(outcome.quantity, 12);
    // 10*1000 already on the shelf + 2 surplus at 1200.
    assert_eq!(outcome.total_cost_minor, Some(12_400));
    assert_eq!(outcome.effective_cost_minor, 12_400);
    assert_eq!(outcome.sale_price_minor, Some(20_000));
    assert_eq!(outcome.supplier_id.as_deref(), Some(merchant.id.as_str()));
    assert_eq!(outcome.supplier_name.as_deref(), Some("النور"));

    // The quantity change is an adjustment movement, so the ledger sums to
    // the shelf; the price change has its history row; the audit row carries
    // the reason and the old/new figures.
    let adjustment: (i64, i64, i64) = sqlx::query_as(
        "SELECT quantity_delta, unit_cost_minor, cost_delta_minor
           FROM stock_movements WHERE kind = 'adjustment'",
    )
    .fetch_one(&shop.pool)
    .await
    .expect("adjustment movement");
    assert_eq!(adjustment, (2, 1_200, 2_400));
    let price_history: (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT old_price_minor, new_price_minor FROM product_price_history",
    )
    .fetch_one(&shop.pool)
    .await
    .expect("price history");
    assert_eq!(price_history, (Some(15_000), Some(20_000)));
    let audit_detail: String = sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE event_type = 'stock_owner_edited'",
    )
    .fetch_one(&shop.pool)
    .await
    .expect("owner edit audit");
    assert!(audit_detail.contains("لقيت قطعتين في المخزن"), "{audit_detail}");
    assert!(audit_detail.contains("\"quantity\":10"), "{audit_detail}");
    assert!(audit_detail.contains("\"quantity\":12"), "{audit_detail}");

    // Cost only, no quantity change: the shelf revalues and no movement is
    // written (the ledger refuses a zero-quantity row; the audit is its
    // record).
    let movements_before = count(&shop.pool, "SELECT COUNT(*) FROM stock_movements").await;
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_OWNER_EDIT).with_target(&charger)).await;
    let revalued = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            unit_cost_minor: Some(1_500),
            reason: "سعر الجملة اتغير".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect("cost-only edit");
    assert_eq!(revalued.quantity, 12);
    assert_eq!(revalued.total_cost_minor, Some(18_000));
    assert_eq!(
        count(&shop.pool, "SELECT COUNT(*) FROM stock_movements").await,
        movements_before
    );

    // Quantity down: cost leaves proportionally through an adjustment.
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_OWNER_EDIT).with_target(&charger)).await;
    let reduced = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            quantity: Some(5),
            reason: "جرد فعلي".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect("deficit edit");
    assert_eq!(reduced.quantity, 5);
    // Removing 7 of 12 at a 18_000 total removes ceil(7*18000/12) = 10_500.
    assert_eq!(reduced.total_cost_minor, Some(7_500));
    let ledger: (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(quantity_delta),0), COALESCE(SUM(cost_delta_minor),0)
           FROM stock_movements WHERE product_id = ?1",
    )
    .bind(&charger)
    .fetch_one(&shop.pool)
    .await
    .expect("ledger sums");
    // Quantity always reconciles. Cost reconciles except for the one
    // cost-only revalue (12_400 -> 18_000), which the audit row records.
    assert_eq!(ledger.0, 5);
    assert_eq!(ledger.1, 7_500 - (18_000 - 12_400));
}

#[tokio::test]
async fn a_seller_is_refused_and_a_manager_without_pin_approval_is_refused() {
    let shop = shop().await;
    let charger = product(&shop, "شاحن", None).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        4,
        1_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("stock");

    // The owner himself, with no fresh PIN approval, is refused: the edit is
    // Sensitive even on the owner's own session.
    let unapproved = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            quantity: Some(9),
            reason: "من غير موافقة".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect_err("no PIN approval");
    assert_eq!(unapproved.code(), "OWNER_APPROVAL_REQUIRED");

    // A seller is refused by permission, before any PIN question — for the
    // edit, the merchant list and merchant creation alike.
    session::reauthenticate(&shop.pool, shop.tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate");
    let owner_session = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("owner session");
    let seller = users::create_user(
        &shop.pool,
        &owner_session,
        "Seller",
        "seller1",
        Role::Sales,
        SELLER_PASSWORD,
    )
    .await
    .expect("create seller");
    auth::login(&shop.pool, shop.tokens.as_ref(), seller, SELLER_PASSWORD)
        .await
        .expect("seller login");

    let seller_edit = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            quantity: Some(9),
            reason: "بائع بيعدل".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect_err("seller edit");
    assert_eq!(seller_edit.code(), "PERMISSION_DENIED");

    let seller_list = inventory::list_suppliers(&shop.pool, shop.tokens.as_ref())
        .await
        .expect_err("seller list");
    assert_eq!(seller_list.code(), "PERMISSION_DENIED");

    let seller_create =
        inventory::create_supplier(&shop.pool, shop.tokens.as_ref(), "النور", None, None)
            .await
            .expect_err("seller create");
    assert_eq!(seller_create.code(), "PERMISSION_DENIED");

    let seller_invoices =
        inventory::list_purchase_invoices(&shop.pool, shop.tokens.as_ref(), 10, 0)
            .await
            .expect_err("seller invoices");
    assert_eq!(seller_invoices.code(), "PERMISSION_DENIED");
}

#[tokio::test]
async fn a_new_phone_and_an_accessory_arrive_with_zero_imeis() {
    let shop = shop().await;
    let samsung = DEFAULT_BRANDS
        .iter()
        .find(|b| b.name == "Samsung")
        .map(|b| b.brand_id().as_str())
        .expect("Samsung brand");
    let phones_cat = DEFAULT_CATEGORIES
        .iter()
        .find(|c| c.name == "موبايلات جديدة")
        .map(|c| c.department_id().as_str())
        .expect("phones category");

    // Optional IMEI mode (the default): a whole delivery of phones and
    // accessories with no serials at all must save.
    let saved = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        Some(SupplierName::parse("النور").expect("name")),
        None,
        None,
        &ReceiptPaperwork::default(),
        &[
            DocumentLine {
                product_id: None,
                new_item: None,
                new_phone: Some(NewPhoneProduct {
                    category_id: phones_cat,
                    brand_id: samsung,
                    model: "Galaxy A16".to_string(),
                    device_type: "touch".to_string(),
                    storage_gb: Some(128),
                    ram_gb: Some(6),
                    sale_price_minor: Some(925_000),
                }),
                quantity: 3,
                unit_cost_minor: 800_000,
                imeis: Vec::new(),
            },
            DocumentLine {
                product_id: None,
                new_item: Some(NewCountedProduct {
                    name: "جراب".to_string(),
                    category_id: None,
                    sale_price_minor: Some(15_000),
                }),
                new_phone: None,
                quantity: 5,
                unit_cost_minor: 5_000,
                imeis: Vec::new(),
            },
        ],
    )
    .await
    .expect("delivery with zero IMEIs");
    assert_eq!(saved.total_quantity(), 8);
    assert_eq!(count(&shop.pool, "SELECT COUNT(*) FROM units").await, 0);

    let phone_id = &saved.lines[0].0;
    session::reauthenticate(&shop.pool, shop.tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate for cost");
    let position = inventory::position(&shop.pool, shop.tokens.as_ref(), phone_id)
        .await
        .expect("phone position");
    assert_eq!(position.quantity, 3);
    assert_eq!(position.registered_unit_count, 0);
    assert_eq!(position.supplier_name.as_deref(), Some("النور"));
}

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./src/data/migrations");

#[tokio::test]
async fn history_before_0060_keeps_its_figures_and_gains_its_merchants() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("shop.db");
    let pool = SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .foreign_keys(true),
    )
    .await
    .expect("open v59 database");
    MIGRATOR.run_to(59, &pool).await.expect("migrate to 59");

    // A shop as 0059 left it: two deliveries from one merchant typed two
    // ways, a sale, and one used handset whose seller was written into
    // `supplier_name`.
    sqlx::query(
        "INSERT INTO users (id, display_name, role, verifier, created_at, updated_at)
         VALUES ('u-1', 'Peter', 'manager', 'fixture', 0, 0)",
    )
    .execute(&pool)
    .await
    .expect("user");
    for (id, name) in [("p-1", "شاحن"), ("p-2", "موبايل مستعمل")] {
        sqlx::query(
            "INSERT INTO products
                 (id, name, disposition, sale_price_minor, status,
                  created_by, updated_by, created_at, updated_at)
             VALUES (?1, ?2, 'quantity', 15000, 'active', 'u-1', 'u-1', 0, 0)",
        )
        .bind(id)
        .bind(name)
        .execute(&pool)
        .await
        .expect("product");
    }
    // p-1: 10 @ 1000 from AlNour, 3 sold, 2 @ 1200 from alnour.
    // Shelf: 9 pieces worth 10_000 - 3_000 + 2_400 = 9_400.
    // p-2: 1 used handset @ 50_000 from a person, not a merchant.
    for (id, product_id, kind, qty, unit, cost, supplier, receipt_kind, at) in [
        ("m-1", "p-1", "receipt", 10, 1_000, 10_000, Some("AlNour"), Some("supplier"), 1_000),
        ("m-2", "p-1", "sale", -3, 1_000, -3_000, None, None, 2_000),
        ("m-3", "p-1", "receipt", 2, 1_200, 2_400, Some("alnour"), Some("supplier"), 3_000),
        ("m-4", "p-2", "receipt", 1, 50_000, 50_000, Some("أحمد البائع"), Some("supplier"), 4_000),
    ] {
        sqlx::query(
            "INSERT INTO stock_movements
                 (id, product_id, kind, quantity_delta, unit_cost_minor,
                  cost_delta_minor, occurred_at, actor_id, supplier_name, receipt_kind)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'u-1', ?8, ?9)",
        )
        .bind(id)
        .bind(product_id)
        .bind(kind)
        .bind(qty)
        .bind(unit)
        .bind(cost)
        .bind(at)
        .bind(supplier)
        .bind(receipt_kind)
        .execute(&pool)
        .await
        .expect("movement");
    }
    sqlx::query(
        "INSERT INTO units
             (id, product_id, imei, unit_cost_minor, status, received_movement_id,
              condition_grade, seller_name, created_by, created_at)
         VALUES ('unit-1', 'p-2', '356938035643809', 50000, 'in_stock', 'm-4',
                 'B', 'أحمد البائع', 'u-1', 4000)",
    )
    .execute(&pool)
    .await
    .expect("used unit");
    for (product_id, quantity, total) in [("p-1", 9, 9_400), ("p-2", 1, 50_000)] {
        sqlx::query(
            "INSERT INTO stock_levels (product_id, quantity, total_cost_minor, updated_by, updated_at)
             VALUES (?1, ?2, ?3, 'u-1', 4000)",
        )
        .bind(product_id)
        .bind(quantity)
        .bind(total)
        .execute(&pool)
        .await
        .expect("stock level");
    }
    pool.close().await;

    // Upgrade through the real open path, which applies 0060.
    let upgraded = db::open(&path).await.expect("upgrade through 0060");

    // Historical figures are byte-for-byte the same answers.
    let levels: Vec<(String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT product_id, quantity, total_cost_minor FROM stock_levels ORDER BY product_id",
    )
    .fetch_all(&upgraded)
    .await
    .expect("levels");
    assert_eq!(
        levels,
        vec![
            ("p-1".to_string(), 9, Some(9_400)),
            ("p-2".to_string(), 1, Some(50_000)),
        ]
    );
    let ledger: Vec<(String, i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT product_id, SUM(quantity_delta), SUM(cost_delta_minor), NULL
           FROM stock_movements GROUP BY product_id ORDER BY product_id",
    )
    .fetch_all(&upgraded)
    .await
    .expect("ledger sums");
    assert_eq!(ledger[0].1, 9);
    assert_eq!(ledger[0].2, 9_400);
    assert_eq!(ledger[1].1, 1);
    assert_eq!(ledger[1].2, 50_000);
    let snapshots: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT id, supplier_name FROM stock_movements ORDER BY id")
            .fetch_all(&upgraded)
            .await
            .expect("snapshots");
    assert_eq!(snapshots[0].1.as_deref(), Some("AlNour"));
    assert_eq!(snapshots[2].1.as_deref(), Some("alnour"));
    assert_eq!(snapshots[3].1.as_deref(), Some("أحمد البائع"));

    // One merchant was backfilled — the earliest spelling — and the used
    // handset's seller was not turned into a merchant.
    let merchants: Vec<(String, String)> =
        sqlx::query_as("SELECT id, name FROM suppliers ORDER BY name")
            .fetch_all(&upgraded)
            .await
            .expect("merchants");
    assert_eq!(merchants.len(), 1);
    assert_eq!(merchants[0].1, "AlNour");

    // Both of the merchant's receipts link to it; the used-phone receipt
    // does not, and no invoice or product default was invented.
    let links: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, supplier_id, purchase_invoice_id FROM stock_movements ORDER BY id",
    )
    .fetch_all(&upgraded)
    .await
    .expect("links");
    assert_eq!(links[0].1.as_deref(), Some(merchants[0].0.as_str()));
    assert_eq!(links[1].1, None);
    assert_eq!(links[2].1.as_deref(), Some(merchants[0].0.as_str()));
    assert_eq!(links[3].1, None, "a used-handset seller is not a merchant");
    assert!(links.iter().all(|(_, _, invoice)| invoice.is_none()));
    assert_eq!(count(&upgraded, "SELECT COUNT(*) FROM purchase_invoices").await, 0);
    assert_eq!(
        count(&upgraded, "SELECT COUNT(*) FROM products WHERE supplier_id IS NOT NULL").await,
        0
    );

    // The ledger is append-only again after the backfill.
    let rewrite = sqlx::query("UPDATE stock_movements SET supplier_name = 'x' WHERE id = 'm-1'")
        .execute(&upgraded)
        .await;
    assert!(rewrite.is_err(), "stock_movements must refuse updates after 0060");
}

#[tokio::test]
async fn a_later_payment_settles_the_merchant_balance_and_overpayment_is_refused() {
    let shop = shop().await;
    let charger = product(&shop, "شاحن", Some(15_000)).await;
    let merchant =
        inventory::create_supplier(&shop.pool, shop.tokens.as_ref(), "النور", None, None)
            .await
            .expect("merchant");
    let saved = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        None,
        Some(&merchant.id),
        Some(4_000),
        &ReceiptPaperwork::default(),
        &[line(&charger, 10, 1_000)],
    )
    .await
    .expect("delivery");
    let invoice_id = saved.purchase_invoice_id.expect("invoice");
    assert_eq!(saved.balance_minor, 6_000);

    // Paying more than is owed is refused and writes nothing.
    let over = inventory::record_supplier_payment(
        &shop.pool,
        shop.tokens.as_ref(),
        &invoice_id,
        6_001,
        Some("cash"),
        None,
    )
    .await
    .expect_err("overpayment");
    assert_eq!(over.code(), "PURCHASE_PAID_INVALID");
    assert_eq!(
        count(&shop.pool, "SELECT COUNT(*) FROM supplier_payments").await,
        0
    );

    // A later payment moves the balance on the invoice and the merchant,
    // with no drawer or shift anywhere in the story.
    let after = inventory::record_supplier_payment(
        &shop.pool,
        shop.tokens.as_ref(),
        &invoice_id,
        2_500,
        Some("vodafone_cash"),
        Some("دفعة تانية"),
    )
    .await
    .expect("later payment");
    assert_eq!(after.paid_minor, 6_500);
    assert_eq!(after.balance_minor, 3_500);
    assert_eq!(after.payments.len(), 1);
    assert_eq!(after.payments[0].method.as_deref(), Some("vodafone_cash"));

    let settled = inventory::record_supplier_payment(
        &shop.pool,
        shop.tokens.as_ref(),
        &invoice_id,
        3_500,
        None,
        None,
    )
    .await
    .expect("settling payment");
    assert_eq!(settled.balance_minor, 0);
    assert_eq!(settled.payments.len(), 2);

    let list = inventory::list_suppliers(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("merchants");
    assert_eq!(list[0].paid_minor, 10_000);
    assert_eq!(list[0].balance_minor, 0);

    // The original paid figure was never rewritten; payments are append-only.
    let on_spot: i64 = sqlx::query_scalar("SELECT paid_minor FROM purchase_invoices")
        .fetch_one(&shop.pool)
        .await
        .expect("paid on the spot");
    assert_eq!(on_spot, 4_000);
    let rewrite = sqlx::query("UPDATE supplier_payments SET amount_minor = 1")
        .execute(&shop.pool)
        .await;
    assert!(rewrite.is_err(), "supplier_payments must refuse updates");
}

#[tokio::test]
async fn saving_the_same_receiving_draft_twice_receives_it_once() {
    let shop = shop().await;
    let charger = product(&shop, "شاحن", Some(15_000)).await;
    let paperwork = ReceiptPaperwork {
        request_id: Some("draft-req-1".to_string()),
        ..Default::default()
    };
    let first = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        None,
        None,
        Some(10_000),
        &paperwork,
        &[line(&charger, 10, 1_000)],
    )
    .await
    .expect("first save");
    // The crash-and-retry: same draft identity, same lines.
    let retry = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        None,
        None,
        Some(10_000),
        &paperwork,
        &[line(&charger, 10, 1_000)],
    )
    .await
    .expect("retry save");
    assert_eq!(retry.document_id, first.document_id);
    assert_eq!(retry.purchase_invoice_id, first.purchase_invoice_id);
    assert_eq!(retry.total_minor, first.total_minor);
    assert_eq!(
        count(&shop.pool, "SELECT COUNT(*) FROM purchase_invoices").await,
        1
    );
    let on_hand: i64 =
        sqlx::query_scalar("SELECT quantity FROM stock_levels WHERE product_id = ?1")
            .bind(&charger)
            .fetch_one(&shop.pool)
            .await
            .expect("on hand");
    assert_eq!(on_hand, 10, "the carton landed once, not twice");
}

#[tokio::test]
async fn the_same_new_product_twice_on_one_invoice_is_one_product() {
    let shop = shop().await;
    let samsung = DEFAULT_BRANDS
        .iter()
        .find(|b| b.name == "Samsung")
        .map(|b| b.brand_id().as_str())
        .expect("Samsung brand");
    let phones_cat = DEFAULT_CATEGORIES
        .iter()
        .find(|c| c.name == "موبايلات جديدة")
        .map(|c| c.department_id().as_str())
        .expect("phones category");
    let new_phone = |quantity: i64| DocumentLine {
        product_id: None,
        new_item: None,
        new_phone: Some(NewPhoneProduct {
            category_id: phones_cat.to_string(),
            brand_id: samsung.to_string(),
            model: "Galaxy A16".to_string(),
            device_type: "touch".to_string(),
            storage_gb: Some(128),
            ram_gb: Some(6),
            sale_price_minor: Some(900_000),
        }),
        quantity,
        unit_cost_minor: 700_000,
        imeis: Vec::new(),
    };
    let new_item = |quantity: i64| DocumentLine {
        product_id: None,
        new_item: Some(NewCountedProduct {
            name: "جراب  سيليكون".to_string(),
            category_id: None,
            sale_price_minor: Some(20_000),
        }),
        new_phone: None,
        quantity,
        unit_cost_minor: 5_000,
        imeis: Vec::new(),
    };
    let saved = inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        None,
        None,
        Some(0),
        &ReceiptPaperwork::default(),
        &[new_phone(2), new_phone(3), new_item(5), new_item(10)],
    )
    .await
    .expect("duplicate new lines save");
    assert_eq!(saved.lines[0].0, saved.lines[1].0, "one phone model");
    assert_eq!(saved.lines[2].0, saved.lines[3].0, "one accessory");
    assert_eq!(
        count(&shop.pool, "SELECT COUNT(*) FROM products").await,
        2,
        "no duplicate catalogue products"
    );
    let quantities: Vec<i64> =
        sqlx::query_scalar("SELECT quantity FROM stock_levels ORDER BY quantity")
            .fetch_all(&shop.pool)
            .await
            .expect("quantities");
    assert_eq!(quantities, vec![5, 15]);
}

#[tokio::test]
async fn the_owner_edit_is_one_commit_and_a_price_change_needs_the_pin() {
    let shop = shop().await;
    let charger = product(&shop, "شاحن", Some(15_000)).await;
    let cable = product(&shop, "كابل", Some(5_000)).await;
    // Give the cable a barcode the charger's edit will collide with.
    let ctx = CatalogContext::new(shop.pool.clone(), shop.tokens.clone());
    let session = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("session");
    catalog::update(
        &ctx,
        &session,
        mobile_shop_system_lib::domain::catalog::ProductId::from_uuid(
            uuid::Uuid::parse_str(&cable).expect("cable id"),
        ),
        mobile_shop_system_lib::services::catalog::product::ProductPatch {
            barcode: Some(Some("6221000000017".to_string())),
            ..Default::default()
        },
    )
    .await
    .expect("cable barcode");
    inventory::receive_document(
        &shop.pool,
        shop.tokens.as_ref(),
        ReceiptKind::Supplier,
        None,
        None,
        Some(10_000),
        &ReceiptPaperwork::default(),
        &[line(&charger, 10, 1_000)],
    )
    .await
    .expect("stock");

    // A price-only edit with no PIN approval is refused: the price is an
    // owner figure, not a descriptive one.
    let unapproved = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            sale_price_minor: Some(18_000),
            reason: "سعر جديد".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect_err("price edit needs PIN");
    assert_eq!(unapproved.code(), "OWNER_APPROVAL_REQUIRED");

    // Quantity + price + a barcode that belongs to the cable: the whole
    // form refuses, and nothing — not the quantity, not the price — moved.
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_OWNER_EDIT).with_target(&charger)).await;
    let refused = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            quantity: Some(12),
            sale_price_minor: Some(18_000),
            barcode: Some(Some("6221000000017".to_string())),
            reason: "تعديل شامل".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect_err("barcode collision refuses the whole edit");
    assert_eq!(refused.code(), "BARCODE_ALREADY_EXISTS");
    let (quantity, price): (i64, Option<i64>) = sqlx::query_as(
        "SELECT sl.quantity, p.sale_price_minor FROM stock_levels sl
           JOIN products p ON p.id = sl.product_id WHERE sl.product_id = ?1",
    )
    .bind(&charger)
    .fetch_one(&shop.pool)
    .await
    .expect("unchanged figures");
    assert_eq!(quantity, 10, "quantity rolled back with the barcode");
    assert_eq!(price, Some(15_000), "price rolled back with the barcode");

    // The same edit with a free barcode lands as one commit, name included.
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_OWNER_EDIT).with_target(&charger)).await;
    let outcome = inventory::owner_edit_stock(
        &shop.pool,
        shop.tokens.as_ref(),
        &charger,
        &OwnerEditInput {
            quantity: Some(12),
            sale_price_minor: Some(18_000),
            name: Some("شاحن سريع".to_string()),
            barcode: Some(Some("6221000000024".to_string())),
            reason: "تعديل شامل".to_string(),
            ..Default::default()
        },
    )
    .await
    .expect("atomic owner edit");
    assert_eq!(outcome.quantity, 12);
    assert_eq!(outcome.sale_price_minor, Some(18_000));
    assert_eq!(outcome.name, "شاحن سريع");
}

#[tokio::test]
async fn a_merchant_typed_with_double_spaces_is_the_same_merchant() {
    let shop = shop().await;
    let created = inventory::create_supplier(
        &shop.pool,
        shop.tokens.as_ref(),
        "شركة  النور",
        None,
        None,
    )
    .await
    .expect("create merchant");
    assert_eq!(created.name, "شركة النور");
    let again = inventory::create_supplier(
        &shop.pool,
        shop.tokens.as_ref(),
        " شركة النور ",
        None,
        None,
    )
    .await
    .expect("same merchant");
    assert_eq!(again.id, created.id);
    assert_eq!(count(&shop.pool, "SELECT COUNT(*) FROM suppliers").await, 1);
}
