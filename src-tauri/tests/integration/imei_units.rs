//! Plan item 1.4 (`ADR-019`, `docs/PLAN.md` §7 & §11): optional IMEI units,
//! opening-balance vs supplier receiving, phone unit sales, late IMEI
//! registration at the counter, automatic retirement of the oldest registered
//! unit on unlinked sales overflow, and `ui.imei_mode = required`.

use std::sync::Arc;

use super::PASSWORD;
use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::catalog::{DeviceType, Disposition, DEFAULT_BRANDS};
use mobile_shop_system_lib::domain::identity::{approval_kind, ApprovalOperation, Sensitivity, UserId};
use mobile_shop_system_lib::domain::organisation::DEFAULT_CATEGORIES;
use mobile_shop_system_lib::domain::supplier::SupplierName;
use mobile_shop_system_lib::domain::unit::ReceiptKind;
use mobile_shop_system_lib::services::catalog::brands;
use mobile_shop_system_lib::services::catalog::phone::{self, NewPhone, NewUsedPhone};
use mobile_shop_system_lib::services::catalog::pos;
use mobile_shop_system_lib::services::catalog::product::{self as catalog, NewProduct};
use mobile_shop_system_lib::services::catalog::CatalogContext;
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session};
use mobile_shop_system_lib::services::inventory::stock as inventory;
use mobile_shop_system_lib::services::organisation::categories;
use mobile_shop_system_lib::domain::sales::SaleReturnLineInput;
use mobile_shop_system_lib::services::sales::{
    self as sales_service, SaleLineInput, SaleLineWithUnitInput,
};
use mobile_shop_system_lib::services::shortage::{self as shortage_service, AddShortageInput};
use mobile_shop_system_lib::services::settings::appearance;
use sqlx::SqlitePool;

const OWNER_PIN: &str = "2580";

// Valid 15-digit Luhn IMEIs for testing.
const IMEI_1: &str = "356938035643809";
const IMEI_2: &str = "490154203237518";
const IMEI_3: &str = "353918051234561";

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

async fn create_phone_product(shop: &Shop, model: &str, price_minor: i64) -> String {
    let samsung = DEFAULT_BRANDS
        .iter()
        .find(|b| b.name == "Samsung")
        .map(|b| b.brand_id())
        .expect("Samsung brand");
    let phones_cat = DEFAULT_CATEGORIES
        .iter()
        .find(|c| c.name == "موبايلات جديدة")
        .map(|c| c.department_id())
        .expect("phones category");
    let registered = phone::create_phone(
        &shop.pool,
        shop.tokens.as_ref(),
        NewPhone {
            category: phones_cat,
            brand: samsung,
            model: model.to_string(),
            device_type: DeviceType::Touch,
            storage_gb: Some(128),
            ram_gb: Some(6),
            sale_price_minor: Some(price_minor),
        },
    )
    .await
    .expect("register phone");
    registered.product.id.as_str().to_string()
}

async fn create_accessory_product(shop: &Shop, name: &str, price_minor: i64) -> String {
    let ctx = CatalogContext::new(shop.pool.clone(), shop.tokens.clone());
    let current = session::resolve(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("session");
    let created = catalog::create(
        &ctx,
        &current,
        NewProduct {
            name: name.to_string(),
            disposition: Disposition::Quantity,
            barcode: None,
            sale_price_minor: Some(price_minor),
            category: None,
        },
    )
    .await
    .expect("create accessory");
    created.id.as_str().to_string()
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

#[tokio::test]
async fn registering_a_phone_marks_it_serial_optional_and_exposes_units_in_pos_catalog() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A16", 925_000).await;
    let accessory_id = create_accessory_product(&shop, "جراب شفاف", 15_000).await;

    let read = pos::read(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("pos catalog");
    let phone_row = read.products.iter().find(|p| p.id == phone_id).expect("phone");
    let acc_row = read
        .products
        .iter()
        .find(|p| p.id == accessory_id)
        .expect("accessory");

    assert_eq!(phone_row.tracking, "serial_optional");
    assert_eq!(acc_row.tracking, "none");
    assert!(read.units.is_empty());
}

#[tokio::test]
async fn receiving_phones_by_imei_validates_luhn_and_refuses_duplicates() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A16", 925_000).await;
    let accessory_id = create_accessory_product(&shop, "شاحن أصلي", 45_000).await;

    // 1. Non-serial-tracked product refuses IMEIs.
    let not_serial = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &accessory_id,
        1,
        30_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await;
    assert_eq!(
        not_serial.err().map(|e| e.code()),
        Some("IMEI_PRODUCT_NOT_SERIAL_TRACKED")
    );

    // 2. Bad length or bad Luhn check digit is refused.
    let bad_len = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        780_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &["12345678901234".to_string()],
    )
    .await;
    assert_eq!(bad_len.err().map(|e| e.code()), Some("IMEI_LENGTH_INVALID"));

    let bad_luhn = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        780_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &["356938035643800".to_string()],
    )
    .await;
    assert_eq!(
        bad_luhn.err().map(|e| e.code()),
        Some("IMEI_CHECK_DIGIT_INVALID")
    );

    // 3. More IMEIs than quantity is refused.
    let too_many = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        780_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string(), IMEI_2.to_string()],
    )
    .await;
    assert_eq!(
        too_many.err().map(|e| e.code()),
        Some("IMEI_COUNT_EXCEEDS_QUANTITY")
    );

    // 4. Valid mixed receipt: 2 units received, 1 with IMEI_1 and 1 by count.
    let outcome = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        2,
        780_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        Some(SupplierName::parse("الشركة الهندسية").expect("supplier")),
        &[IMEI_1.to_string()],
    )
    .await
    .expect("mixed receipt");
    assert_eq!(outcome.quantity, 2);

    let units = inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
        .await
        .expect("units in stock");
    assert_eq!(units.len(), 1);
    assert_eq!(units[0].imei, IMEI_1);
    assert_eq!(units[0].unit_cost_minor, 780_000);

    // 5. Receiving the same IMEI again is refused (`IMEI_ALREADY_REGISTERED`).
    let dup_in_shop = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        790_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await;
    assert_eq!(
        dup_in_shop.err().map(|e| e.code()),
        Some("IMEI_ALREADY_REGISTERED")
    );
}

#[tokio::test]
async fn opening_stock_receipt_spends_owner_approval_and_forbids_supplier() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A55", 1_850_000).await;

    // Without owner approval, opening stock is refused.
    let unapproved = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_600_000,
        ReceiptKind::Opening,
        Sensitivity::Sensitive,
        None,
        &[IMEI_1.to_string()],
    )
    .await;
    assert_eq!(
        unapproved.err().map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED")
    );

    // Opening stock with a supplier name is refused before touching the approval.
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_OPENING_RECEIVE).with_amount(1_600_000)).await;
    let with_supplier = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_600_000,
        ReceiptKind::Opening,
        Sensitivity::Sensitive,
        Some(SupplierName::parse("مورد").expect("supplier")),
        &[IMEI_1.to_string()],
    )
    .await;
    assert_eq!(
        with_supplier.err().map(|e| e.code()),
        Some("RECEIPT_OPENING_HAS_SUPPLIER")
    );

    // Now receive opening stock properly: approval is spent and `receipt_kind = 'opening'`.
    let outcome = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_600_000,
        ReceiptKind::Opening,
        Sensitivity::Sensitive,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("opening stock receipt");
    assert_eq!(outcome.quantity, 1);

    let kind: Option<String> = sqlx::query_scalar(
        "SELECT receipt_kind FROM stock_movements WHERE product_id = ?1 AND kind = 'receipt'",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("movement row");
    assert_eq!(kind.as_deref(), Some("opening"));
}

#[tokio::test]
async fn selling_by_registered_imei_uses_the_units_exact_cost_and_marks_it_sold() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A16", 925_000).await;

    // Receive IMEI_1 at 750,000 and IMEI_2 at 810,000.
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        750_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive IMEI_1");
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        810_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_2.to_string()],
    )
    .await
    .expect("receive IMEI_2");

    // Sell IMEI_2 specifically: must consume 810,000 (not the 780,000 average!).
    let sale = sales_service::record_sale_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: phone_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: Some(IMEI_2.to_string()),
        }],
        Some(925_000),
    )
    .await
    .expect("sell IMEI_2");
    assert_eq!(sale.total_minor, 925_000);
    assert_eq!(sale.cost_total_minor, 810_000);

    // Remaining in stock: only IMEI_1, and stock_levels holds quantity=1, total_cost=750,000.
    let remaining_units =
        inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
            .await
            .expect("units in stock");
    assert_eq!(remaining_units.len(), 1);
    assert_eq!(remaining_units[0].imei, IMEI_1);

    let (qty, total_cost): (i64, i64) = sqlx::query_as(
        "SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("stock_levels");
    assert_eq!((qty, total_cost), (1, 750_000));

    // Selling IMEI_2 again is refused (`IMEI_UNIT_NOT_AVAILABLE`).
    let again = sales_service::record_sale_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: phone_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: Some(IMEI_2.to_string()),
        }],
        Some(925_000),
    )
    .await;
    assert_eq!(
        again.err().map(|e| e.code()),
        Some("IMEI_UNIT_NOT_AVAILABLE")
    );
}

#[tokio::test]
async fn late_imei_registration_at_sale_time_works_when_unregistered_stock_exists() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A16", 925_000).await;

    // Receive 2 phones: 1 registered (IMEI_1 at 750,000) and 1 by count (at 790,000).
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        750_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive IMEI_1");
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        790_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[],
    )
    .await
    .expect("receive 1 by count");

    // At the counter, seller scans IMEI_3 (new box not registered at receiving):
    // consumes the 1 unregistered unit at 790,000 and leaves IMEI_1 in stock!
    let sale = sales_service::record_sale_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: phone_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: Some(IMEI_3.to_string()),
        }],
        Some(925_000),
    )
    .await
    .expect("late-register and sell IMEI_3");
    assert_eq!(sale.cost_total_minor, 790_000);

    // Now on_hand == 1 and in_stock_units == 1 (IMEI_1). Trying to late-register
    // another unknown IMEI (IMEI_2) is refused because no unregistered stock remains.
    let refused = sales_service::record_sale_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: phone_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: Some(IMEI_2.to_string()),
        }],
        Some(925_000),
    )
    .await;
    assert_eq!(
        refused.err().map(|e| e.code()),
        Some("IMEI_NO_UNREGISTERED_STOCK")
    );
}

#[tokio::test]
async fn selling_without_imei_retires_oldest_registered_unit_on_overflow_and_cancel_restores_it() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A16", 925_000).await;

    // Receive IMEI_1 (oldest, at 740,000) then IMEI_2 (newer, at 800,000).
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        740_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive IMEI_1");
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        800_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_2.to_string()],
    )
    .await
    .expect("receive IMEI_2");

    // Sell 1 phone WITHOUT an IMEI (`PLAN.md` §7.3):
    // remaining_on_hand becomes 1, which is less than the 2 registered units,
    // so the oldest unit (IMEI_1, cost 740,000) is automatically retired!
    let sale = sales_service::record_sale(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineInput {
            product_id: phone_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
        }],
        Some(925_000),
    )
    .await
    .expect("unlinked phone sale");
    assert_eq!(sale.cost_total_minor, 740_000);

    let in_stock = inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
        .await
        .expect("in stock");
    assert_eq!(in_stock.len(), 1);
    assert_eq!(in_stock[0].imei, IMEI_2, "newest stays in stock, oldest was retired");

    let (status_1, reason_1): (String, Option<String>) = sqlx::query_as(
        "SELECT status, retired_reason FROM units WHERE imei = ?1",
    )
    .bind(IMEI_1)
    .fetch_one(&shop.pool)
    .await
    .expect("IMEI_1 row");
    assert_eq!(status_1, "retired");
    assert_eq!(reason_1.as_deref(), Some("untracked_sale_overflow"));

    // Cancelling the sale restores IMEI_1 back to `in_stock`!
    owner_approves(&shop, ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(&sale.sale_id)).await;
    sales_service::cancel_sale(&shop.pool, shop.tokens.as_ref(), &sale.sale_id, "رجوع")
        .await
        .expect("cancel sale");

    let restored = inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
        .await
        .expect("in stock after cancel");
    assert_eq!(restored.len(), 2);
    assert_eq!(restored[0].imei, IMEI_1);
    assert_eq!(restored[1].imei, IMEI_2);
}

#[tokio::test]
async fn required_imei_mode_enforces_imei_on_phone_receiving_and_selling() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A16", 925_000).await;
    let accessory_id = create_accessory_product(&shop, "اسكرينة زجاج", 10_000).await;

    // Owner enables required IMEI mode (`ui.imei_mode = required`).
    appearance::update(&shop.pool, shop.tokens.as_ref(), "ui.imei_mode", "required")
        .await
        .expect("set imei_mode to required");

    // 1. Receiving a phone without IMEIs is now refused!
    let refused_receive = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        780_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[],
    )
    .await;
    assert_eq!(
        refused_receive.err().map(|e| e.code()),
        Some("IMEI_REQUIRED_FOR_ALL_UNITS")
    );

    // 2. Receiving with matching IMEI count succeeds.
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        780_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive phone with IMEI");

    // 3. Selling a phone without an IMEI is refused in required mode.
    let refused_sale = sales_service::record_sale(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineInput {
            product_id: phone_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
        }],
        Some(925_000),
    )
    .await;
    assert_eq!(
        refused_sale.err().map(|e| e.code()),
        Some("IMEI_REQUIRED_FOR_ALL_UNITS")
    );

    // 4. Selling the phone with its IMEI succeeds, and accessories still sell by count.
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &accessory_id,
        5,
        4_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive accessory");

    sales_service::record_sale_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &[
            SaleLineWithUnitInput {
                product_id: phone_id.clone(),
                quantity: 1,
                warranty_start: None,
                warranty_end: None,
                imei: Some(IMEI_1.to_string()),
            },
            SaleLineWithUnitInput {
                product_id: accessory_id.clone(),
                quantity: 2,
                warranty_start: None,
                warranty_end: None,
                imei: None,
            },
        ],
        Some(945_000),
    )
    .await
    .expect("sell phone with IMEI + accessory by count");
}

#[tokio::test]
async fn used_phone_registration_opening_stock_and_imei_check_work_end_to_end() {
    let shop = shop().await;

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

    // 1. Validation: secondary IMEI matching primary is refused.
    let same_imei = phone::create_used_phone(
        &shop.pool,
        shop.tokens.as_ref(),
        NewUsedPhone {
            category: used_cat,
            brand: samsung,
            model: "Galaxy A54".to_string(),
            device_type: DeviceType::Touch,
            storage_gb: Some(128),
            ram_gb: Some(8),
            color: Some("أسود".to_string()),
            imei: IMEI_1.to_string(),
            imei2: Some(IMEI_1.to_string()),
            condition_grade: "A".to_string(),
            battery_health_pct: Some(91),
            accessories: Some("علبة، شاحن".to_string()),
            intake_note: Some("حالة ممتازة".to_string()),
            cost_minor: 950_000,
            sale_price_minor: Some(1_150_000),
            seller_name: Some("أحمد سمير".to_string()),
            seller_phone: Some("01012345678".to_string()),
            seller_national_id: Some("29501011234567".to_string()),
            is_opening_stock: false,
            payout_from_drawer: false,
        },
    )
    .await;
    assert_eq!(
        same_imei.err().map(|e| e.code()),
        Some("IMEI_SECONDARY_MATCHES_PRIMARY")
    );

    // 2. Register a customer-purchased used phone (Grade A, 91% battery).
    let used_a = phone::create_used_phone(
        &shop.pool,
        shop.tokens.as_ref(),
        NewUsedPhone {
            category: used_cat,
            brand: samsung,
            model: "Galaxy A54".to_string(),
            device_type: DeviceType::Touch,
            storage_gb: Some(128),
            ram_gb: Some(8),
            color: Some("أسود".to_string()),
            imei: IMEI_1.to_string(),
            imei2: Some(IMEI_2.to_string()),
            condition_grade: "A".to_string(),
            battery_health_pct: Some(91),
            accessories: Some("علبة، شاحن".to_string()),
            intake_note: Some("حالة ممتازة".to_string()),
            cost_minor: 950_000,
            sale_price_minor: Some(1_150_000),
            seller_name: Some("أحمد سمير".to_string()),
            seller_phone: Some("01012345678".to_string()),
            seller_national_id: Some("29501011234567".to_string()),
            is_opening_stock: false,
            payout_from_drawer: false,
        },
    )
    .await
    .expect("register used phone");

    assert_eq!(
        used_a.product.name.as_str(),
        "Samsung Galaxy A54 128GB مستعمل فئة A"
    );
    assert_eq!(used_a.on_hand, 1);

    // 3. Opening-stock used phone requires owner PIN approval.
    let without_approval = phone::create_used_phone(
        &shop.pool,
        shop.tokens.as_ref(),
        NewUsedPhone {
            category: used_cat,
            brand: samsung,
            model: "Galaxy A54".to_string(),
            device_type: DeviceType::Touch,
            storage_gb: Some(128),
            ram_gb: Some(8),
            color: Some("أبيض".to_string()),
            imei: IMEI_3.to_string(),
            imei2: None,
            condition_grade: "A".to_string(),
            battery_health_pct: Some(86),
            accessories: Some("شاحن".to_string()),
            intake_note: None,
            cost_minor: 900_000,
            sale_price_minor: Some(1_150_000),
            seller_name: None,
            seller_phone: None,
            seller_national_id: None,
            is_opening_stock: true,
            payout_from_drawer: false,
        },
    )
    .await;
    assert_eq!(
        without_approval.err().map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED")
    );

    owner_approves(&shop, ApprovalOperation::new(approval_kind::USED_PHONE_OPENING).with_amount(900_000)).await;

    let opening_used = phone::create_used_phone(
        &shop.pool,
        shop.tokens.as_ref(),
        NewUsedPhone {
            category: used_cat,
            brand: samsung,
            model: "Galaxy A54".to_string(),
            device_type: DeviceType::Touch,
            storage_gb: Some(128),
            ram_gb: Some(8),
            color: Some("أبيض".to_string()),
            imei: IMEI_3.to_string(),
            imei2: None,
            condition_grade: "A".to_string(),
            battery_health_pct: Some(86),
            accessories: Some("شاحن".to_string()),
            intake_note: None,
            cost_minor: 900_000,
            sale_price_minor: Some(1_150_000),
            seller_name: None,
            seller_phone: None,
            seller_national_id: None,
            is_opening_stock: true,
            payout_from_drawer: false,
        },
    )
    .await
    .expect("opening stock used phone");
    assert_eq!(opening_used.product.id, used_a.product.id);
    assert_eq!(opening_used.on_hand, 2);

    // 4. IMEI check finds the unit by secondary IMEI too and validates Luhn + TAC.
    let report = phone::check_imei(&shop.pool, shop.tokens.as_ref(), IMEI_2)
        .await
        .expect("check IMEI");
    assert!(report.format_valid);
    assert!(report.luhn_valid);
    assert_eq!(report.tac.as_deref(), Some("49015420"));
    let matched = report.local_unit.expect("local unit match");
    assert_eq!(matched.imei, IMEI_1);
    assert_eq!(matched.condition_grade.as_deref(), Some("A"));
    assert_eq!(matched.battery_health_pct, Some(91));
    assert_eq!(matched.seller_name.as_deref(), Some("أحمد سمير"));
    assert_eq!(matched.unit_cost_minor, Some(950_000));
}

#[tokio::test]
async fn stock_count_reconciliation_requires_owner_approval_and_retires_missing_imei_at_exact_cost() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A35", 1_350_000).await;

    // Receive IMEI_1 at 1,000,000 and IMEI_2 at 1,150,000 -> total cost 2,150,000.
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_000_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive IMEI_1");
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_150_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_2.to_string()],
    )
    .await
    .expect("receive IMEI_2");

    let all_units = inventory::list_all_units_in_stock(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("list all in_stock units");
    assert_eq!(all_units.len(), 2);
    let unit2 = all_units.iter().find(|u| u.imei == IMEI_2).expect("IMEI_2 unit");

    let items = vec![inventory::StockCountItemInput {
        product_id: phone_id.clone(),
        counted_quantity: 1,
        missing_unit_ids: vec![unit2.id.clone()],
        unit_cost_minor: None,
    }];

    // Without Owner PIN approval, reconciliation is refused with OWNER_APPROVAL_REQUIRED.
    let without_approval = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "جرد دوري للمخزن",
        &items,
    )
    .await;
    assert_eq!(
        without_approval.err().map(|e| e.code()),
        Some("OWNER_APPROVAL_REQUIRED")
    );

    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;

    let outcome = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "جرد دوري للمخزن",
        &items,
    )
    .await
    .expect("reconcile stock count");
    assert_eq!(outcome.adjusted_products, 1);
    assert_eq!(outcome.retired_units, 1);
    assert_eq!(outcome.net_quantity_delta, -1);
    assert_eq!(outcome.net_cost_delta_minor, -1_150_000);

    let movement_note: Option<String> = sqlx::query_scalar(
        "SELECT note FROM stock_movements
         WHERE product_id = ?1 AND kind = 'adjustment'
         ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("documented stock adjustment movement");
    assert_eq!(movement_note, None, "0035 keeps stock_movements.note NULL outside receipts");

    let retired_reason: Option<String> =
        sqlx::query_scalar("SELECT retired_reason FROM units WHERE id = ?1")
            .bind(&unit2.id)
            .fetch_one(&shop.pool)
            .await
            .expect("retired unit reason");
    assert_eq!(retired_reason.as_deref(), Some("جرد: جرد دوري للمخزن"));

    let (removed_reason, removed_approver): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT json_extract(detail, '$.reason'), json_extract(detail, '$.approved_by')
         FROM audit_events
         WHERE event_type = 'stock_removed'
           AND json_extract(detail, '$.product') = ?1
         ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("stock_removed audit event");
    assert_eq!(removed_reason.as_deref(), Some("جرد دوري للمخزن"));
    assert!(removed_approver.is_some());

    // Remaining position has quantity 1 and exact cost 1,000,000 (IMEI_1).
    let (qty, total_cost): (i64, i64) = sqlx::query_as(
        "SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("stock_levels after stock count");
    assert_eq!((qty, total_cost), (1, 1_000_000));

    let remaining_units =
        inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
            .await
            .expect("remaining units");
    assert_eq!(remaining_units.len(), 1);
    assert_eq!(remaining_units[0].imei, IMEI_1);

    // Positive stock-count reconciliation (`qty_delta > 0`) also keeps `note = NULL`
    // while recording the operator's reason and owner approval in `audit_events`.
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;
    let surplus_items = vec![inventory::StockCountItemInput {
        product_id: phone_id.clone(),
        counted_quantity: 2,
        missing_unit_ids: vec![],
        unit_cost_minor: None,
    }];
    let surplus = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "تسوية زيادة جرد",
        &surplus_items,
    )
    .await
    .expect("reconcile positive stock count");
    assert_eq!(surplus.adjusted_products, 1);
    assert_eq!(surplus.net_quantity_delta, 1);
    assert_eq!(surplus.net_cost_delta_minor, 1_000_000);

    let (surplus_qty_delta, surplus_note): (i64, Option<String>) = sqlx::query_as(
        "SELECT quantity_delta, note FROM stock_movements
         WHERE product_id = ?1 AND kind = 'adjustment'
         ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("surplus stock adjustment movement");
    assert_eq!((surplus_qty_delta, surplus_note), (1, None));

    let (added_reason, added_approver): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT json_extract(detail, '$.reason'), json_extract(detail, '$.approved_by')
         FROM audit_events
         WHERE event_type = 'stock_received'
           AND json_extract(detail, '$.product') = ?1
         ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("stock_received audit event");
    assert_eq!(added_reason.as_deref(), Some("تسوية زيادة جرد"));
    assert!(added_approver.is_some());
}

#[tokio::test]
async fn stock_count_audit_failure_rolls_back_position_movement_audit_and_owner_approval() {
    let shop = shop().await;
    let product_id = create_accessory_product(&shop, "Counted Cable", 25_000).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &product_id,
        3,
        10_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive counted stock");
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;

    let position_before: (i64, i64) =
        sqlx::query_as("SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1")
            .bind(&product_id)
            .fetch_one(&shop.pool)
            .await
            .expect("position before reconciliation");
    let movements_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1")
            .bind(&product_id)
            .fetch_one(&shop.pool)
            .await
            .expect("movement count before reconciliation");
    let audits_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_events")
        .fetch_one(&shop.pool)
        .await
        .expect("audit count before reconciliation");

    sqlx::query(
        "CREATE TRIGGER reject_stock_count_audit BEFORE INSERT ON audit_events
         WHEN NEW.event_type = 'stock_removed'
         BEGIN SELECT RAISE(ABORT, 'injected stock count audit failure'); END",
    )
    .execute(&shop.pool)
    .await
    .expect("inject late audit failure");

    let refused = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Count audit rollback",
        &[inventory::StockCountItemInput {
            product_id: product_id.clone(),
            counted_quantity: 2,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        }],
    )
    .await;
    assert!(
        refused.is_err(),
        "the injected audit failure must reach the caller"
    );

    let position_after: (i64, i64) =
        sqlx::query_as("SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1")
            .bind(&product_id)
            .fetch_one(&shop.pool)
            .await
            .expect("position after failed reconciliation");
    assert_eq!(
        position_after, position_before,
        "position write rolled back"
    );
    let movements_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1")
            .bind(&product_id)
            .fetch_one(&shop.pool)
            .await
            .expect("movement count after failed reconciliation");
    assert_eq!(movements_after, movements_before, "movement rolled back");
    let audits_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_events")
        .fetch_one(&shop.pool)
        .await
        .expect("audit count after failed reconciliation");
    assert_eq!(audits_after, audits_before, "audit row did not persist");

    sqlx::query("DROP TRIGGER reject_stock_count_audit")
        .execute(&shop.pool)
        .await
        .expect("remove injected failure");
    let retried = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Count approval rollback check",
        &[inventory::StockCountItemInput {
            product_id,
            counted_quantity: 2,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        }],
    )
    .await;
    assert!(
        retried.is_ok(),
        "failed transaction must not consume owner approval"
    );
}

#[tokio::test]
async fn stock_count_late_failure_on_second_product_rolls_back_the_whole_batch() {
    let shop = shop().await;
    let first_product = create_accessory_product(&shop, "First Count Cable", 25_000).await;
    let second_product = create_accessory_product(&shop, "Second Count Cable", 25_000).await;
    for product_id in [&first_product, &second_product] {
        inventory::receive(
            &shop.pool,
            shop.tokens.as_ref(),
            product_id,
            3,
            10_000,
            Sensitivity::Routine,
            None,
        )
        .await
        .expect("receive counted stock");
    }
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;

    let position_before: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT product_id, quantity, total_cost_minor FROM stock_levels
         WHERE product_id IN (?1, ?2) ORDER BY product_id",
    )
    .bind(&first_product)
    .bind(&second_product)
    .fetch_all(&shop.pool)
    .await
    .expect("positions before reconciliation");
    let movements_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements WHERE product_id IN (?1, ?2)")
            .bind(&first_product)
            .bind(&second_product)
            .fetch_one(&shop.pool)
            .await
            .expect("movement count before reconciliation");
    let audits_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_events")
        .fetch_one(&shop.pool)
        .await
        .expect("audit count before reconciliation");

    sqlx::query(
        "CREATE TRIGGER reject_second_stock_count_audit BEFORE INSERT ON audit_events
         WHEN NEW.event_type = 'stock_received'
          AND json_extract(NEW.detail, '$.product') =
              (SELECT id FROM products WHERE name = 'Second Count Cable')
         BEGIN SELECT RAISE(ABORT, 'injected second product audit failure'); END",
    )
    .execute(&shop.pool)
    .await
    .expect("inject failure for the second product only");

    let refused = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Two product count",
        &[
            inventory::StockCountItemInput {
                product_id: first_product.clone(),
                counted_quantity: 2,
                missing_unit_ids: vec![],
                unit_cost_minor: None,
            },
            inventory::StockCountItemInput {
                product_id: second_product.clone(),
                counted_quantity: 4,
                missing_unit_ids: vec![],
                unit_cost_minor: None,
            },
        ],
    )
    .await;
    assert!(
        refused.is_err(),
        "the second product audit failure must reach the caller"
    );

    let position_after: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT product_id, quantity, total_cost_minor FROM stock_levels
         WHERE product_id IN (?1, ?2) ORDER BY product_id",
    )
    .bind(&first_product)
    .bind(&second_product)
    .fetch_all(&shop.pool)
    .await
    .expect("positions after failed reconciliation");
    assert_eq!(
        position_after, position_before,
        "both position writes rolled back"
    );
    let movements_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements WHERE product_id IN (?1, ?2)")
            .bind(&first_product)
            .bind(&second_product)
            .fetch_one(&shop.pool)
            .await
            .expect("movement count after failed reconciliation");
    assert_eq!(
        movements_after, movements_before,
        "both movements rolled back"
    );
    let audits_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_events")
        .fetch_one(&shop.pool)
        .await
        .expect("audit count after failed reconciliation");
    assert_eq!(audits_after, audits_before, "no batch audit row persisted");

    sqlx::query("DROP TRIGGER reject_second_stock_count_audit")
        .execute(&shop.pool)
        .await
        .expect("remove injected failure");
    let retried = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Two product count retry",
        &[
            inventory::StockCountItemInput {
                product_id: first_product,
                counted_quantity: 2,
                missing_unit_ids: vec![],
                unit_cost_minor: None,
            },
            inventory::StockCountItemInput {
                product_id: second_product,
                counted_quantity: 4,
                missing_unit_ids: vec![],
                unit_cost_minor: None,
            },
        ],
    )
    .await;
    let retried = retried.expect("failed batch must not consume owner approval");
    assert_eq!(retried.adjusted_products, 2);
    assert_eq!(retried.retired_units, 0);
    assert_eq!(retried.net_quantity_delta, 0);
    assert_eq!(retried.net_cost_delta_minor, 0);
}

#[tokio::test]
async fn stock_count_prices_mixed_missing_imei_and_untracked_units_separately() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A35 Mixed Count", 1_350_000).await;
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_000_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive first registered unit");
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_150_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_2.to_string()],
    )
    .await
    .expect("receive second registered unit");
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        3,
        500_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive untracked units");
    let missing_unit = inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
        .await
        .expect("list registered units")
        .into_iter()
        .find(|unit| unit.imei == IMEI_2)
        .expect("second registered unit");
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;

    let outcome = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Mixed missing stock count",
        &[inventory::StockCountItemInput {
            product_id: phone_id.clone(),
            counted_quantity: 2,
            missing_unit_ids: vec![missing_unit.id.clone()],
            unit_cost_minor: None,
        }],
    )
    .await
    .expect("reconcile mixed registered and untracked stock");

    assert_eq!(outcome.adjusted_products, 1);
    assert_eq!(outcome.retired_units, 1);
    assert_eq!(outcome.net_quantity_delta, -3);
    assert_eq!(outcome.net_cost_delta_minor, -2_150_000);
    let position: (i64, i64) = sqlx::query_as(
        "SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("reconciled stock position");
    assert_eq!(position, (2, 1_500_000));
    let retired_status: String =
        sqlx::query_scalar("SELECT status FROM units WHERE id = ?1")
            .bind(&missing_unit.id)
            .fetch_one(&shop.pool)
            .await
            .expect("missing registered unit status");
    assert_eq!(retired_status, "retired");
    let remaining_units = inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
        .await
        .expect("remaining registered unit");
    assert_eq!(remaining_units.len(), 1);
    assert_eq!(remaining_units[0].imei, IMEI_1);
}

#[tokio::test]
async fn stock_count_to_zero_retires_registered_units_after_untracked_stock_is_removed() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A35 Empty Count", 1_350_000).await;
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_000_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive first registered unit");
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        1_150_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_2.to_string()],
    )
    .await
    .expect("receive second registered unit");
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        3,
        500_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive untracked units");
    let registered_units = inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
        .await
        .expect("list registered units");
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;

    let outcome = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "All units missing",
        &[inventory::StockCountItemInput {
            product_id: phone_id.clone(),
            counted_quantity: 0,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        }],
    )
    .await
    .expect("reconcile empty physical stock");

    assert_eq!(outcome.adjusted_products, 1);
    assert_eq!(outcome.retired_units, 2);
    assert_eq!(outcome.net_quantity_delta, -5);
    assert_eq!(outcome.net_cost_delta_minor, -3_650_000);
    let position: (i64, i64) = sqlx::query_as(
        "SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("empty reconciled stock position");
    assert_eq!(position, (0, 0));
    let in_stock_units = inventory::list_units_in_stock(&shop.pool, shop.tokens.as_ref(), &phone_id)
        .await
        .expect("no registered units remain in stock");
    assert!(in_stock_units.is_empty());
    for unit in registered_units {
        let status: String = sqlx::query_scalar("SELECT status FROM units WHERE id = ?1")
            .bind(unit.id)
            .fetch_one(&shop.pool)
            .await
            .expect("registered unit status");
        assert_eq!(status, "retired");
    }
}

#[tokio::test]
async fn stock_count_rejects_invalid_reason_negative_quantity_and_unknown_product_without_writes() {
    let shop = shop().await;
    let product_id = create_accessory_product(&shop, "Count Input Cable", 25_000).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &product_id,
        3,
        10_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive counted stock");
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;

    let position_before: (i64, i64) =
        sqlx::query_as("SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1")
            .bind(&product_id)
            .fetch_one(&shop.pool)
            .await
            .expect("position before invalid inputs");
    let movements_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1")
            .bind(&product_id)
            .fetch_one(&shop.pool)
            .await
            .expect("movement count before invalid inputs");
    let audits_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_events")
        .fetch_one(&shop.pool)
        .await
        .expect("audit count before invalid inputs");

    let empty_reason =
        inventory::reconcile_stock_count(&shop.pool, shop.tokens.as_ref(), "   ", &[]).await;
    assert_eq!(
        empty_reason.err().map(|e| e.code()),
        Some("STOCK_ADJUSTMENT_REASON_INVALID")
    );

    let long_reason =
        inventory::reconcile_stock_count(&shop.pool, shop.tokens.as_ref(), &"x".repeat(301), &[])
            .await;
    assert_eq!(
        long_reason.err().map(|e| e.code()),
        Some("STOCK_ADJUSTMENT_REASON_INVALID")
    );

    let negative_count = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Negative count",
        &[inventory::StockCountItemInput {
            product_id: product_id.clone(),
            counted_quantity: -1,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        }],
    )
    .await;
    assert_eq!(
        negative_count.err().map(|e| e.code()),
        Some("COST_NEGATIVE_QUANTITY")
    );

    let unknown_product = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Unknown product",
        &[inventory::StockCountItemInput {
            product_id: "not-a-product".to_owned(),
            counted_quantity: 1,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        }],
    )
    .await;
    assert_eq!(
        unknown_product.err().map(|e| e.code()),
        Some("STOCK_PRODUCT_NOT_FOUND")
    );

    let position_after: (i64, i64) =
        sqlx::query_as("SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1")
            .bind(&product_id)
            .fetch_one(&shop.pool)
            .await
            .expect("position after invalid inputs");
    assert_eq!(position_after, position_before);
    let movements_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1")
            .bind(&product_id)
            .fetch_one(&shop.pool)
            .await
            .expect("movement count after invalid inputs");
    assert_eq!(movements_after, movements_before);
    let audits_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_events")
        .fetch_one(&shop.pool)
        .await
        .expect("audit count after invalid inputs");
    assert_eq!(audits_after, audits_before);
}

#[tokio::test]
async fn stock_count_accepts_the_maximum_reason_length_and_records_it() {
    let shop = shop().await;
    let product_id = create_accessory_product(&shop, "Maximum Reason Cable", 25_000).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &product_id,
        2,
        10_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive counted stock");
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;

    let reason = "x".repeat(300);
    let outcome = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        &reason,
        &[inventory::StockCountItemInput {
            product_id: product_id.clone(),
            counted_quantity: 1,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        }],
    )
    .await
    .expect("the maximum allowed reason length is accepted");
    assert_eq!(outcome.adjusted_products, 1);
    assert_eq!(outcome.net_quantity_delta, -1);

    let recorded_reason: String = sqlx::query_scalar(
        "SELECT json_extract(detail, '$.reason') FROM audit_events
         WHERE event_type = 'stock_removed'
           AND json_extract(detail, '$.product') = ?1
         ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .bind(&product_id)
    .fetch_one(&shop.pool)
    .await
    .expect("stock count reason in audit");
    assert_eq!(recorded_reason, reason);
}

#[tokio::test]
async fn stock_count_surplus_resolves_the_product_shortage_in_the_same_operation() {
    let shop = shop().await;
    let product_id = create_accessory_product(&shop, "Shortage Count Cable", 25_000).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &product_id,
        2,
        10_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive counted stock");
    let shortage = shortage_service::add_shortage(
        &shop.pool,
        shop.tokens.as_ref(),
        AddShortageInput {
            product_id: Some(product_id.clone()),
            name: None,
            qty: 1,
            note: None,
            customer_name: None,
            customer_phone: None,
        },
    )
    .await
    .expect("add product shortage");
    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;

    let outcome = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Count resolved shortage",
        &[inventory::StockCountItemInput {
            product_id: product_id.clone(),
            counted_quantity: 3,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        }],
    )
    .await
    .expect("reconcile surplus stock");
    assert_eq!(outcome.net_quantity_delta, 1);

    let resolved_at: Option<i64> =
        sqlx::query_scalar("SELECT resolved_at FROM shortages WHERE id = ?1")
        .bind(shortage.entry.id)
        .fetch_one(&shop.pool)
        .await
        .expect("shortage resolution timestamp after stock count");
    assert!(resolved_at.is_some(), "stock count resolves the active shortage");
}

#[tokio::test]
async fn stock_count_surplus_on_zero_stock_requires_a_positive_unit_cost() {
    let shop = shop().await;
    let stocked_product_id =
        create_accessory_product(&shop, "Stocked Count Cable", 25_000).await;
    let product_id = create_accessory_product(&shop, "Zero Stock Count Cable", 25_000).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &stocked_product_id,
        1,
        500,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive stock before atomicity check");

    for unit_cost_minor in [None, Some(0), Some(-1)] {
        owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;
        let result = inventory::reconcile_stock_count(
            &shop.pool,
            shop.tokens.as_ref(),
            "Zero stock surplus without cost",
            &[
                inventory::StockCountItemInput {
                    product_id: stocked_product_id.clone(),
                    counted_quantity: 2,
                    missing_unit_ids: vec![],
                    unit_cost_minor: None,
                },
                inventory::StockCountItemInput {
                    product_id: product_id.clone(),
                    counted_quantity: 2,
                    missing_unit_ids: vec![],
                    unit_cost_minor,
                },
            ],
        )
        .await;
        assert!(matches!(
            result,
            Err(inventory::StockServiceError::Stock(
                inventory::StockError::CountUnitCostRequired
            ))
        ), "unexpected stock count result: {result:?}");
    }

    let quantity: i64 = sqlx::query_scalar(
        "SELECT quantity FROM stock_levels WHERE product_id = ?1",
    )
    .bind(&product_id)
    .fetch_optional(&shop.pool)
    .await
    .expect("read stock quantity after rejected counts")
    .unwrap_or(0);
    assert_eq!(quantity, 0);
    let movement_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1",
    )
    .bind(&product_id)
    .fetch_one(&shop.pool)
    .await
    .expect("count stock movements after rejected counts");
    assert_eq!(movement_count, 0);
    let (stocked_quantity, adjustment_count): (i64, i64) = sqlx::query_as(
        "SELECT
            (SELECT quantity FROM stock_levels WHERE product_id = ?1),
            (SELECT COUNT(*) FROM stock_movements WHERE product_id = ?1 AND kind = 'adjustment')",
    )
    .bind(&stocked_product_id)
    .fetch_one(&shop.pool)
    .await
    .expect("read earlier product after rejected batch");
    assert_eq!((stocked_quantity, adjustment_count), (1, 0));

    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;
    let outcome = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Zero stock surplus with cost",
        &[inventory::StockCountItemInput {
            product_id: product_id.clone(),
            counted_quantity: 2,
            missing_unit_ids: vec![],
            unit_cost_minor: Some(1_250),
        }],
    )
    .await
    .expect("positive unit cost permits zero stock surplus");
    assert_eq!(outcome.net_quantity_delta, 2);
    assert_eq!(outcome.net_cost_delta_minor, 2_500);

    let (quantity, total_cost): (i64, i64) = sqlx::query_as(
        "SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1",
    )
    .bind(&product_id)
    .fetch_one(&shop.pool)
    .await
    .expect("read stock position after accepted count");
    assert_eq!((quantity, total_cost), (2, 2_500));
}

#[tokio::test]
async fn stock_count_ignores_unknown_foreign_and_sold_missing_unit_ids_with_owner_approval() {
    let shop = shop().await;
    let counted_product = create_phone_product(&shop, "Counted Phone", 925_000).await;
    let other_product = create_phone_product(&shop, "Other Phone", 945_000).await;
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &counted_product,
        1,
        750_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive first counted unit");
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &counted_product,
        1,
        810_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_2.to_string()],
    )
    .await
    .expect("receive second counted unit");
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &other_product,
        1,
        820_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_3.to_string()],
    )
    .await
    .expect("receive unit belonging to other product");

    let units = inventory::list_all_units_in_stock(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("list units before sale");
    let sold_unit_id = units
        .iter()
        .find(|unit| unit.imei == IMEI_1)
        .expect("first counted unit")
        .id
        .clone();
    let foreign_unit_id = units
        .iter()
        .find(|unit| unit.imei == IMEI_3)
        .expect("foreign product unit")
        .id
        .clone();
    sales_service::record_sale_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: counted_product.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: Some(IMEI_1.to_string()),
        }],
        Some(925_000),
    )
    .await
    .expect("sell one counted unit before reconciliation");

    let item = inventory::StockCountItemInput {
        product_id: counted_product.clone(),
        counted_quantity: 1,
        missing_unit_ids: vec![
            "unit-that-does-not-exist".to_owned(),
            foreign_unit_id,
            sold_unit_id.clone(),
        ],
        unit_cost_minor: None,
    };
    let without_approval = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Ignore invalid missing IMEI ids",
        std::slice::from_ref(&item),
    )
    .await;
    assert_eq!(
        without_approval.err().map(|error| error.code()),
        Some("OWNER_APPROVAL_REQUIRED")
    );

    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE)).await;
    let outcome = inventory::reconcile_stock_count(
        &shop.pool,
        shop.tokens.as_ref(),
        "Ignore invalid missing IMEI ids",
        &[item],
    )
    .await
    .expect("ignore invalid missing IMEI ids after owner approval");
    assert_eq!(outcome.adjusted_products, 0);
    assert_eq!(outcome.retired_units, 0);
    assert_eq!(outcome.net_quantity_delta, 0);
    assert_eq!(outcome.net_cost_delta_minor, 0);

    let (counted_quantity, foreign_quantity): (i64, i64) = sqlx::query_as(
        "SELECT
            (SELECT quantity FROM stock_levels WHERE product_id = ?1),
            (SELECT quantity FROM stock_levels WHERE product_id = ?2)",
    )
    .bind(&counted_product)
    .bind(&other_product)
    .fetch_one(&shop.pool)
    .await
    .expect("read both stock positions");
    assert_eq!((counted_quantity, foreign_quantity), (1, 1));

    let sold_status: String = sqlx::query_scalar("SELECT status FROM units WHERE id = ?1")
        .bind(sold_unit_id)
        .fetch_one(&shop.pool)
        .await
        .expect("read previously sold unit");
    assert_eq!(sold_status, "sold");
}

#[tokio::test]
async fn stock_count_session_refuses_a_sale_during_counting_and_links_movements_to_the_session() {
    let shop = shop().await;
    let product_id = create_accessory_product(&shop, "جراب جرد", 50_000).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &product_id,
        5,
        10_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive five");

    // Counting started at 5 and found 4; then one piece sold mid-count, so
    // the live balance is also 4. The old absolute approval would have
    // silently absorbed the missing piece into the sale.
    inventory::remove(&shop.pool, shop.tokens.as_ref(), &product_id, 1)
        .await
        .expect("sale during counting");

    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE).with_target("SC-20261229-AB12")).await;
    let stale = vec![inventory::StockCountSessionItem {
        expected_quantity: Some(5),
        expected_movement_count: None,
        item: inventory::StockCountItemInput {
            product_id: product_id.clone(),
            counted_quantity: 4,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        },
    }];
    let refused = inventory::reconcile_stock_count_session(
        &shop.pool,
        shop.tokens.as_ref(),
        "جرد دوري للمخزن",
        Some("SC-20261229-AB12"),
        Some("رف الجرابات"),
        &stale,
    )
    .await;
    let refused = refused.expect_err("changed balance must refuse the whole count");
    assert_eq!(refused.code(), "STOCK_COUNT_CHANGED_DURING_COUNT");
    assert_eq!(refused.detail().as_deref(), Some("جراب جرد"));

    // Nothing was written and the owner approval was not spent.
    let (quantity, adjustments): (i64, i64) = sqlx::query_as(
        "SELECT
            (SELECT quantity FROM stock_levels WHERE product_id = ?1),
            (SELECT COUNT(*) FROM stock_movements
              WHERE product_id = ?1 AND kind = 'adjustment'
                AND document_id = 'SC-20261229-AB12')",
    )
    .bind(&product_id)
    .fetch_one(&shop.pool)
    .await
    .expect("position after refusal");
    assert_eq!((quantity, adjustments), (4, 0));

    // Recount against the new expectation (4), still finding one missing:
    // the same approval now approves, and the movement carries the session.
    let recounted = vec![inventory::StockCountSessionItem {
        expected_quantity: Some(4),
        expected_movement_count: None,
        item: inventory::StockCountItemInput {
            product_id: product_id.clone(),
            counted_quantity: 3,
            missing_unit_ids: vec![],
            unit_cost_minor: None,
        },
    }];
    let outcome = inventory::reconcile_stock_count_session(
        &shop.pool,
        shop.tokens.as_ref(),
        "جرد دوري للمخزن",
        Some("SC-20261229-AB12"),
        Some("رف الجرابات"),
        &recounted,
    )
    .await
    .expect("recounted approval with the unspent owner approval");
    assert_eq!(outcome.adjusted_products, 1);
    assert_eq!(outcome.session_id.as_deref(), Some("SC-20261229-AB12"));

    let (document_id, note, quantity_delta): (Option<String>, Option<String>, i64) =
        sqlx::query_as(
            "SELECT document_id, note, quantity_delta FROM stock_movements
             WHERE product_id = ?1 AND kind = 'adjustment'
               AND document_id = 'SC-20261229-AB12'",
        )
        .bind(&product_id)
        .fetch_one(&shop.pool)
        .await
        .expect("session-linked adjustment movement");
    assert_eq!(document_id.as_deref(), Some("SC-20261229-AB12"));
    assert_eq!(
        note.as_deref(),
        Some("جرد SC-20261229-AB12: جرد دوري للمخزن — رف الجرابات")
    );
    assert_eq!(quantity_delta, -1);

    let audit_session: Option<String> = sqlx::query_scalar(
        "SELECT json_extract(detail, '$.stock_count_session') FROM audit_events
         WHERE event_type = 'stock_removed'
           AND json_extract(detail, '$.product') = ?1
         ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .bind(&product_id)
    .fetch_one(&shop.pool)
    .await
    .expect("audit session");
    assert_eq!(audit_session.as_deref(), Some("SC-20261229-AB12"));
}

#[tokio::test]
async fn stock_count_conflict_refuses_instead_of_clamping_and_aba_movements_refuse() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A54", 1_200_000).await;
    // 10 on hand, 5 registered by IMEI, 5 by count.
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        10,
        100_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[
            IMEI_1.to_string(),
            IMEI_2.to_string(),
            IMEI_3.to_string(),
            "351000000000013".to_string(),
            "353000000000011".to_string(),
        ],
    )
    .await
    .expect("receive ten, five registered");
    let missing_ids: Vec<String> = inventory::list_all_units_in_stock(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("units")
        .into_iter()
        .filter(|u| u.product_id == phone_id)
        .map(|u| u.id)
        .collect();
    assert_eq!(missing_ids.len(), 5);

    owner_approves(&shop, ApprovalOperation::new(approval_kind::STOCK_COUNT_RECONCILE).with_target("SC-20261229-CD34")).await;
    // Counted 9 by hand, none of the 5 registered scanned: conflict.
    // The old settlement clamped to 5 and recorded shortage 5 while the
    // summary showed shortage 1.
    for counted in [9_i64, 12] {
        let refused = inventory::reconcile_stock_count_session(
            &shop.pool,
            shop.tokens.as_ref(),
            "جرد دوري للمخزن",
            Some("SC-20261229-CD34"),
            None,
            &[inventory::StockCountSessionItem {
                expected_quantity: Some(10),
                expected_movement_count: None,
                item: inventory::StockCountItemInput {
                    product_id: phone_id.clone(),
                    counted_quantity: counted,
                    missing_unit_ids: missing_ids.clone(),
                    unit_cost_minor: None,
                },
            }],
        )
        .await
        .expect_err("manual/IMEI conflict must refuse");
        assert_eq!(refused.code(), "STOCK_COUNT_MANUAL_IMEI_CONFLICT");
    }
    let quantity: i64 = sqlx::query_scalar(
        "SELECT quantity FROM stock_levels WHERE product_id = ?1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("quantity after conflict refusals");
    assert_eq!(quantity, 10, "nothing was clamped or written");

    // ABA: sale + receipt during counting returns the balance to the frozen
    // figure, but the movement count moved — approval must still refuse.
    let accessory_id = create_accessory_product(&shop, "كابل جرد", 20_000).await;
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &accessory_id,
        5,
        10_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("receive five cables");
    let snapshot = pos::read(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("catalog snapshot")
        .products
        .into_iter()
        .find(|p| p.id == accessory_id)
        .expect("cable row")
        .movement_count;
    inventory::remove(&shop.pool, shop.tokens.as_ref(), &accessory_id, 1)
        .await
        .expect("sale during counting");
    inventory::receive(
        &shop.pool,
        shop.tokens.as_ref(),
        &accessory_id,
        1,
        10_000,
        Sensitivity::Routine,
        None,
    )
    .await
    .expect("return during counting");
    let refused = inventory::reconcile_stock_count_session(
        &shop.pool,
        shop.tokens.as_ref(),
        "جرد دوري للمخزن",
        Some("SC-20261229-CD34"),
        None,
        &[inventory::StockCountSessionItem {
            expected_quantity: Some(5),
            expected_movement_count: Some(snapshot),
            item: inventory::StockCountItemInput {
                product_id: accessory_id.clone(),
                counted_quantity: 4,
                missing_unit_ids: vec![],
                unit_cost_minor: None,
            },
        }],
    )
    .await
    .expect_err("ABA movements must refuse");
    assert_eq!(refused.code(), "STOCK_COUNT_CHANGED_DURING_COUNT");
}

/// A sold IMEI bought back used returns as a new ownership cycle; the
/// original sale line is never rewritten, and an in-stock IMEI still
/// refuses a second registration.
#[tokio::test]
async fn sold_imei_can_be_bought_back_used_without_touching_the_old_sale() {
    let shop = shop().await;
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

    let input = |cost_minor: i64| NewUsedPhone {
        category: used_cat.clone(),
        brand: samsung.clone(),
        model: "Galaxy A54".to_string(),
        device_type: DeviceType::Touch,
        storage_gb: Some(128),
        ram_gb: Some(8),
        color: Some("أسود".to_string()),
        imei: IMEI_1.to_string(),
        imei2: None,
        condition_grade: "A".to_string(),
        battery_health_pct: Some(91),
        accessories: None,
        intake_note: None,
        cost_minor,
        sale_price_minor: Some(1_150_000),
        seller_name: Some("أحمد سمير".to_string()),
        seller_phone: Some("01012345678".to_string()),
        seller_national_id: None,
        is_opening_stock: false,
        payout_from_drawer: false,
    };

    let first = phone::create_used_phone(&shop.pool, shop.tokens.as_ref(), input(950_000))
        .await
        .expect("register used phone");
    assert_eq!(first.on_hand, 1);

    // In stock: a second registration of the same IMEI is refused.
    let duplicate = phone::create_used_phone(&shop.pool, shop.tokens.as_ref(), input(900_000)).await;
    assert_eq!(
        duplicate.err().map(|e| e.code()),
        Some("IMEI_ALREADY_REGISTERED")
    );

    // Sell it, then buy the same device back used at a new cost.
    let sale = sales_service::record_sale_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: first.product.id.as_str().to_string(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: Some(IMEI_1.to_string()),
        }],
        Some(1_150_000),
    )
    .await
    .expect("sell the used phone");

    let bought_back = phone::create_used_phone(&shop.pool, shop.tokens.as_ref(), input(800_000))
        .await
        .expect("buy back the sold IMEI used");
    assert_eq!(bought_back.on_hand, 1);

    let report = phone::check_imei(&shop.pool, shop.tokens.as_ref(), IMEI_1)
        .await
        .expect("check IMEI after buyback");
    let local = report.local_unit.expect("unit found after buyback");
    assert_eq!(local.status, "in_stock");
    assert_eq!(local.unit_cost_minor, Some(800_000));

    // The original sale still stands exactly as recorded.
    let sold_lines: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sale_lines WHERE sale_id = ?1")
            .bind(&sale.sale_id)
            .fetch_one(&shop.pool)
            .await
            .expect("original sale lines");
    assert_eq!(sold_lines, 1);
    // Ownership cycles (`0075`): two rows, the old cycle still sold and
    // linked to the old invoice, the new cycle in stock chained to it.
    let cycles: Vec<(String, i64, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, cycle_no, status, sale_line_id, previous_unit_id FROM units
         WHERE imei = ?1 ORDER BY cycle_no",
    )
    .bind(IMEI_1)
    .fetch_all(&shop.pool)
    .await
    .expect("unit cycles");
    assert_eq!(cycles.len(), 2, "one row per ownership cycle");
    let (old_id, _, old_status, old_sale_line, old_prev) = &cycles[0];
    let (new_id, _, new_status, new_sale_line, new_prev) = &cycles[1];
    assert_eq!(cycles[0].1, 1);
    assert_eq!(cycles[1].1, 2);
    assert_eq!(old_status, "sold", "old cycle keeps its sold state");
    assert!(old_sale_line.is_some(), "old cycle keeps its sale link");
    assert_eq!(old_prev, &None);
    assert_eq!(new_status, "in_stock");
    assert_eq!(new_sale_line, &None);
    assert_eq!(new_prev.as_deref(), Some(old_id.as_str()));
    assert_ne!(old_id, new_id);
    let line_unit: Option<String> =
        sqlx::query_scalar("SELECT unit_id FROM sale_lines WHERE sale_id = ?1")
            .bind(&sale.sale_id)
            .fetch_one(&shop.pool)
            .await
            .expect("old line unit");
    assert_eq!(
        line_unit.as_deref(),
        Some(old_id.as_str()),
        "old line still points at old cycle"
    );

    // Returning or cancelling the OLD invoice after the buy-back is refused
    // explicitly and writes nothing: stock stays the one rebought device.
    let line_id: String = sqlx::query_scalar("SELECT id FROM sale_lines WHERE sale_id = ?1")
        .bind(&sale.sale_id)
        .fetch_one(&shop.pool)
        .await
        .expect("old line id");
    owner_approves(
        &shop,
        ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id),
    )
    .await;
    let refused_return = sales_service::record_sale_return(
        &shop.pool,
        shop.tokens.as_ref(),
        &sale.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: line_id,
            quantity: 1,
            condition: "intact".to_string(),
        }],
        "رجوع العميل",
        None,
    )
    .await;
    assert_eq!(
        refused_return.err().map(|e| e.code()),
        Some("SALE_RETURN_UNIT_REBOUGHT")
    );
    owner_approves(
        &shop,
        ApprovalOperation::new(approval_kind::SALE_CANCEL).with_target(&sale.sale_id),
    )
    .await;
    let refused_cancel =
        sales_service::cancel_sale(&shop.pool, shop.tokens.as_ref(), &sale.sale_id, "رجوع").await;
    assert_eq!(
        refused_cancel.err().map(|e| e.code()),
        Some("SALE_RETURN_UNIT_REBOUGHT")
    );
    let (quantity, total_cost): (i64, i64) = sqlx::query_as(
        "SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1",
    )
    .bind(first.product.id.as_str())
    .fetch_one(&shop.pool)
    .await
    .expect("stock after refused return/cancel");
    assert_eq!((quantity, total_cost), (1, 800_000), "no double-counted stock");
    let returns: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sale_returns")
        .fetch_one(&shop.pool)
        .await
        .expect("returns");
    assert_eq!(returns, 0);
}

/// A device retired as damaged never becomes sellable through ordinary
/// receiving; only used-phone intake with a recorded inspection decision
/// (grade + note) brings it back, as a new cycle.
#[tokio::test]
async fn damaged_retired_imei_needs_inspection_decision_to_sell_again() {
    let shop = shop().await;
    let phone_id = create_phone_product(&shop, "Galaxy A16", 925_000).await;
    inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        780_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await
    .expect("receive phone");
    let sale = sales_service::record_sale_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &[SaleLineWithUnitInput {
            product_id: phone_id.clone(),
            quantity: 1,
            warranty_start: None,
            warranty_end: None,
            imei: Some(IMEI_1.to_string()),
        }],
        Some(925_000),
    )
    .await
    .expect("sell phone");
    let line_id: String = sqlx::query_scalar("SELECT id FROM sale_lines WHERE sale_id = ?1")
        .bind(&sale.sale_id)
        .fetch_one(&shop.pool)
        .await
        .expect("line id");
    owner_approves(
        &shop,
        ApprovalOperation::new(approval_kind::SALE_RETURN).with_target(&sale.sale_id),
    )
    .await;
    sales_service::record_sale_return(
        &shop.pool,
        shop.tokens.as_ref(),
        &sale.sale_id,
        &[SaleReturnLineInput {
            sale_line_id: line_id,
            quantity: 1,
            condition: "damaged".to_string(),
        }],
        "شاشة مكسورة",
        None,
    )
    .await
    .expect("damaged return");

    // Ordinary receiving must not revive it.
    let refused = inventory::receive_with_units(
        &shop.pool,
        shop.tokens.as_ref(),
        &phone_id,
        1,
        500_000,
        ReceiptKind::Supplier,
        Sensitivity::Routine,
        None,
        &[IMEI_1.to_string()],
    )
    .await;
    assert_eq!(
        refused.err().map(|e| e.code()),
        Some("IMEI_INSPECTION_REQUIRED")
    );
    let (quantity, _): (i64, i64) = sqlx::query_as(
        "SELECT quantity, total_cost_minor FROM stock_levels WHERE product_id = ?1",
    )
    .bind(&phone_id)
    .fetch_one(&shop.pool)
    .await
    .expect("stock after refused receiving");
    assert_eq!(quantity, 0, "refused receiving wrote no stock");

    // Used-phone intake without the inspection note is refused too.
    let samsung = DEFAULT_BRANDS
        .iter()
        .find(|b| b.name == "Samsung")
        .map(|b| b.brand_id())
        .expect("Samsung brand");
    let used_cat = DEFAULT_CATEGORIES
        .iter()
        .find(|b| b.name == "مستعمل")
        .map(|b| b.department_id())
        .expect("used category");
    let input = |note: Option<String>| NewUsedPhone {
        category: used_cat.clone(),
        brand: samsung.clone(),
        model: "Galaxy A16".to_string(),
        device_type: DeviceType::Touch,
        storage_gb: Some(128),
        ram_gb: Some(6),
        color: None,
        imei: IMEI_1.to_string(),
        imei2: None,
        condition_grade: "C".to_string(),
        battery_health_pct: Some(70),
        accessories: None,
        intake_note: note,
        cost_minor: 500_000,
        sale_price_minor: Some(700_000),
        seller_name: Some("أحمد سمير".to_string()),
        seller_phone: Some("01012345678".to_string()),
        seller_national_id: None,
        is_opening_stock: false,
        payout_from_drawer: false,
    };
    let no_note = phone::create_used_phone(&shop.pool, shop.tokens.as_ref(), input(None)).await;
    assert_eq!(
        no_note.err().map(|e| e.code()),
        Some("IMEI_INSPECTION_REQUIRED")
    );
    let with_note = phone::create_used_phone(
        &shop.pool,
        shop.tokens.as_ref(),
        input(Some("اتفحص: شاشة اتغيرت واتجربت، صالح للبيع فئة C".to_string())),
    )
    .await
    .expect("intake with inspection decision");
    assert_eq!(with_note.on_hand, 1);
    let cycles: Vec<(i64, String)> =
        sqlx::query_as("SELECT cycle_no, status FROM units WHERE imei = ?1 ORDER BY cycle_no")
            .bind(IMEI_1)
            .fetch_all(&shop.pool)
            .await
            .expect("cycles");
    assert_eq!(
        cycles,
        vec![(1, "retired".to_string()), (2, "in_stock".to_string())]
    );
}
