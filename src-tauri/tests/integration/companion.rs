//! Integration tests for the LAN companion server & mobile helper
//! (`ADR-037`, `ADR-042`, `ADR-061`): pairing security, per-device HMAC
//! credentials, revocation, rate limiting, and the durable inbox (`0067`).

use std::io::{Read, Write};
use std::sync::Arc;

use super::PASSWORD;
use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::companion::{
    parse_pair_payload, parse_remote_payload, DEFAULT_COMPANION_PORT,
};
use mobile_shop_system_lib::domain::identity::{Role, Timestamp};
use mobile_shop_system_lib::services::catalog::CatalogContext;
use mobile_shop_system_lib::services::companion::{self, LanRequest, LanResponse};
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{auth, bootstrap, open_mode, session, users};
use mobile_shop_system_lib::services::inventory::stock as inventory;
use mobile_shop_system_lib::services::settings;
use sqlx::SqlitePool;

async fn signed_in_manager() -> (SqlitePool, Arc<InMemoryTokenStore>) {
    let pool = db::open_in_memory().await.expect("in-memory database");
    let tokens = Arc::new(InMemoryTokenStore::new());
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");
    auth::login(&pool, tokens.as_ref(), created.user_id, PASSWORD)
        .await
        .expect("login");
    (pool, tokens)
}

fn now_ms() -> i64 {
    Timestamp::now().as_millis()
}

/// One pairing attempt exactly as the phone makes it: proof of the code,
/// never the code.
async fn pairing_attempt(
    pool: &SqlitePool,
    code: &str,
    name: &str,
    model: &str,
    peer_ip: &str,
    nonce: &str,
) -> LanResponse {
    let timestamp_ms = now_ms();
    let proof = companion::pairing_proof(code, name, model, timestamp_ms, nonce);
    let body = serde_json::json!({
        "name": name,
        "model": model,
        "timestampMs": timestamp_ms,
        "nonce": nonce,
        "proof": proof,
    })
    .to_string();
    companion::handle_lan_request(
        pool,
        &LanRequest {
            method: "POST".to_string(),
            path: "/api/companion/hello".to_string(),
            body,
            peer_ip: peer_ip.to_string(),
            ..Default::default()
        },
    )
    .await
}

/// Pair a phone and return its `(device_id, device_secret)`, with the
/// owner link approval (`0076`) applied as test setup.
async fn pair_phone(
    pool: &SqlitePool,
    code: &str,
    name: &str,
    peer_ip: &str,
) -> (String, String) {
    let (device_id, secret) = pair_phone_pending(pool, code, name, peer_ip).await;
    sqlx::query("UPDATE companion_devices SET link_approved_at = paired_at WHERE id = ?1")
        .bind(&device_id)
        .execute(pool)
        .await
        .expect("approve link in test setup");
    (device_id, secret)
}

/// Pair only: the handset stays pending owner approval.
async fn pair_phone_pending(
    pool: &SqlitePool,
    code: &str,
    name: &str,
    peer_ip: &str,
) -> (String, String) {
    let nonce = format!("pair-nonce-{peer_ip}-{name}-padpad");
    let response = pairing_attempt(pool, code, name, "Pixel", peer_ip, &nonce).await;
    assert_eq!(response.status, 200, "pairing: {}", response.body);
    let value: serde_json::Value = serde_json::from_str(&response.body).expect("pairing json");
    let device_id = value["deviceId"].as_str().expect("deviceId").to_string();
    let secret = companion::unwrap_device_secret(
        code,
        value["wrapNonce"].as_str().expect("wrapNonce"),
        value["wrappedSecret"].as_str().expect("wrappedSecret"),
    )
    .expect("the phone unwraps its secret with the QR code");
    (device_id, secret)
}

async fn signed_intake(
    pool: &SqlitePool,
    device_id: &str,
    secret: &str,
    body: String,
    peer_ip: &str,
    nonce: &str,
) -> LanResponse {
    let mut request = LanRequest {
        method: "POST".to_string(),
        path: "/api/companion/intake".to_string(),
        body,
        peer_ip: peer_ip.to_string(),
        device_id: device_id.to_string(),
        ..Default::default()
    };
    companion::sign_lan_request(secret, &mut request, now_ms(), nonce);
    companion::handle_lan_request(pool, &request).await
}

async fn signed_hello(
    pool: &SqlitePool,
    device_id: &str,
    secret: &str,
    name: &str,
    peer_ip: &str,
    nonce: &str,
) -> LanResponse {
    let body = serde_json::json!({ "name": name, "model": "Pixel" }).to_string();
    let mut request = LanRequest {
        method: "POST".to_string(),
        path: "/api/companion/hello".to_string(),
        body,
        peer_ip: peer_ip.to_string(),
        device_id: device_id.to_string(),
        ..Default::default()
    };
    companion::sign_lan_request(secret, &mut request, now_ms(), nonce);
    companion::handle_lan_request(pool, &request).await
}

#[tokio::test]
async fn companion_overview_pairing_and_scan_queue_respect_roles_and_settings_snapshot() {
    let (pool, tokens) = signed_in_manager().await;
    let ip = "192.168.1.50";

    let initial = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview");
    assert_eq!(initial.port, DEFAULT_COMPANION_PORT);
    assert!(!initial.running);
    assert!(initial.paired_devices.is_empty());
    assert!(initial.pending_intakes.is_empty());
    assert_eq!(initial.last_link_at, None);
    assert_eq!(initial.remote_host, "");
    // No defaults, ever: the first owner view mints CSPRNG codes.
    assert_ne!(initial.pair_code, "PAIR-8787");
    assert_ne!(initial.remote_code, "RMT-9042");
    assert!(initial.pair_code.starts_with("PAIR-"), "{}", initial.pair_code);
    assert!(initial.pair_code_expires_at.is_some(), "the window is stated");
    let parsed = parse_pair_payload(&initial.pair_payload).expect("valid QR payload");
    assert_eq!(parsed.2, DEFAULT_COMPANION_PORT);
    assert_eq!(parsed.3, initial.pair_code);
    assert!(!initial.remote_enabled);
    let parsed_remote = parse_remote_payload(&initial.remote_payload).expect("valid remote QR");
    assert_eq!(parsed_remote.1, initial.remote_code);

    // The same live window is shown again, not re-minted under the owner.
    let again = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview again");
    assert_eq!(again.pair_code, initial.pair_code);

    // Manual pairing records a label and issues no credential.
    let paired = companion::pair_device(&pool, tokens.as_ref(), "موبايل مينا", "Galaxy A55")
        .await
        .expect("owner records device");
    assert_eq!(paired.paired_devices.len(), 1);
    assert!(!paired.paired_devices[0].online);
    let added_id = paired.paired_devices[0].id.clone();

    // Seller: overview and scans yes; codes, payloads, pending intakes and
    // every pairing action no (backend DTO split, not a hidden button).
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate");
    let manager = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("manager");
    let seller = users::create_user(&pool, &manager, "Youssef", "youssef", Role::Sales, PASSWORD)
        .await
        .expect("create seller");
    auth::login(&pool, tokens.as_ref(), seller, PASSWORD)
        .await
        .expect("seller login");

    let seller_view = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("seller overview");
    assert_eq!(seller_view.pair_code, "", "seller never reads the pair code");
    assert_eq!(seller_view.pair_payload, "");
    assert_eq!(seller_view.pair_code_expires_at, None);
    assert_eq!(seller_view.remote_code, "", "seller never reads the remote code");
    assert_eq!(seller_view.remote_payload, "");
    assert!(seller_view.pending_intakes.is_empty());

    for refused in [
        companion::pair_device(&pool, tokens.as_ref(), "موبايل خارجي", "Pixel")
            .await
            .err()
            .map(|e| e.code()),
        companion::unpair_device(&pool, tokens.as_ref(), &added_id)
            .await
            .err()
            .map(|e| e.code()),
        companion::set_remote_follow_up(&pool, tokens.as_ref(), true)
            .await
            .err()
            .map(|e| e.code()),
        companion::rotate_pair_code(&pool, tokens.as_ref())
            .await
            .err()
            .map(|e| e.code()),
    ] {
        assert_eq!(refused, Some("PERMISSION_DENIED"));
    }

    let after_pos_scan = companion::push_scan(
        &pool,
        tokens.as_ref(),
        "pos",
        "356789104210348",
        Some("prod-1".to_string()),
        Some("Samsung Galaxy A55".to_string()),
        "موبايل يوسف",
    )
    .await
    .expect("seller pushes POS scan");
    assert_eq!(after_pos_scan.pending_scans.len(), 1);
    assert_eq!(after_pos_scan.pair_code, "", "scan answer is codeless too");
    let pos_scans = companion::consume_scans(&pool, tokens.as_ref(), "pos")
        .await
        .expect("consume pos scans");
    assert_eq!(pos_scans.len(), 1);
    assert_eq!(pos_scans[0].code, "356789104210348");

    // Back to the manager.
    let manager_id = manager.user_id();
    auth::login(&pool, tokens.as_ref(), manager_id, PASSWORD)
        .await
        .expect("manager login");
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("reauthenticate manager");

    let after_unpair = companion::unpair_device(&pool, tokens.as_ref(), &added_id)
        .await
        .expect("owner unpairs device");
    assert!(after_unpair.paired_devices.is_empty());

    let remote_before = after_unpair.remote_code.clone();
    let after_remote = companion::set_remote_follow_up(&pool, tokens.as_ref(), true)
        .await
        .expect("owner enables remote follow-up");
    assert!(after_remote.remote_enabled);
    assert_ne!(
        after_remote.remote_code, remote_before,
        "switching the relay on re-mints its code"
    );
    assert_eq!(after_remote.last_link_at, None);

    // --- the wire -----------------------------------------------------------
    let seen = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("owner overview before pairing");

    // The old shipped default is refused even as a proof.
    let knock = pairing_attempt(&pool, "PAIR-8787", "غريب", "Pixel", ip, "knock-default-1-pad").await;
    assert_eq!(knock.status, 401, "default code rejected");
    // A wrong code is refused and counted.
    let rejected_before = companion::lan_rejected_pushes();
    let knock = pairing_attempt(&pool, "PAIR-AAAA-AAAA-AAAA", "غريب", "Pixel", ip, "knock-wrong-1-padpad").await;
    assert_eq!(knock.status, 401);
    assert!(companion::lan_rejected_pushes() > rejected_before);

    // Real pairing: proof in, wrapped per-device secret out, code consumed.
    let (device_id, secret) = pair_phone(&pool, &seen.pair_code, "موبايل بيتر", ip).await;
    let reuse = pairing_attempt(&pool, &seen.pair_code, "موبايل تاني", "Pixel", ip, "knock-reuse-1-padpad").await;
    assert_eq!(reuse.status, 401, "pairing code is single-use");
    let next = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview after pairing");
    assert_ne!(next.pair_code, seen.pair_code, "next owner view mints fresh");
    assert_eq!(next.paired_devices.len(), 1);
    assert_eq!(next.paired_devices[0].name, "موبايل بيتر");

    // Shared code alone is not a credential after pairing.
    let draft = serde_json::json!({
        "id": "intake-lifecycle",
        "kind": "product",
        "pairCode": next.pair_code,
        "deviceName": "موبايل بيتر",
        "createdAt": 1,
        "disposition": "serialized",
        "productName": "آيفون ١٤ برو ماكس",
        "barcode": "6221234560011",
        "quantity": 1,
        "unitCostMinor": 780_000,
        "imeis": ["356938035643809"],
        "photos": [],
        // A client-claimed product must be ignored, not trusted.
        "productId": "00000000-0000-7000-8000-000000000001",
    });
    let unsigned = companion::handle_lan_request(
        &pool,
        &LanRequest {
            method: "POST".to_string(),
            path: "/api/companion/intake".to_string(),
            body: draft.to_string(),
            peer_ip: ip.to_string(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(unsigned.status, 401, "shared code alone is not a credential");

    // Signed, it is committed before the 202 and waits in the inbox.
    let taken = signed_intake(&pool, &device_id, &secret, draft.to_string(), ip, "intake-nonce-1-padpad").await;
    assert_eq!(taken.status, 202, "{}", taken.body);
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox after a push");
    assert_eq!(inbox.pending_intakes.len(), 1);
    assert_eq!(inbox.pending_intakes[0].product_name, "آيفون ١٤ برو ماكس");
    assert_eq!(
        inbox.pending_intakes[0].product_id, None,
        "client product_id is cleared; resolution is the desktop's"
    );

    // Resend (fresh signature, same draft id): same draft, no duplicate.
    let resent = signed_intake(&pool, &device_id, &secret, draft.to_string(), ip, "intake-nonce-2-padpad").await;
    assert_eq!(resent.status, 202);
    assert!(resent.body.contains("\"duplicate\":true"), "{}", resent.body);
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox after resend");
    assert_eq!(inbox.pending_intakes.len(), 1);

    // Applying it is ordinary, audited receiving work; applying again is a
    // no-op, not a second receipt.
    let data_dir = std::env::temp_dir().join(format!("mshop-intake-{}", std::process::id()));
    std::fs::create_dir_all(&data_dir).expect("temporary data directory");
    let catalog = CatalogContext::new(pool.clone(), tokens.clone());
    let (after_apply, applied) =
        companion::accept_intake(&pool, tokens.as_ref(), &catalog, &data_dir, "intake-lifecycle")
            .await
            .expect("the draft became a receipt");
    assert!(after_apply.pending_intakes.is_empty());
    let product_id = applied.product_id.clone().expect("the draft names its product");
    assert_ne!(product_id, "00000000-0000-7000-8000-000000000001");
    let units = inventory::list_units_in_stock(&pool, tokens.as_ref(), &product_id)
        .await
        .expect("units in stock");
    assert_eq!(units.len(), 1);
    assert_eq!(units[0].imei, "356938035643809");

    let (_again_status, _again) =
        companion::accept_intake(&pool, tokens.as_ref(), &catalog, &data_dir, "intake-lifecycle")
            .await
            .expect("accepting twice is idempotent");
    let units = inventory::list_units_in_stock(&pool, tokens.as_ref(), &product_id)
        .await
        .expect("units after second accept");
    assert_eq!(units.len(), 1, "no double receipt");

    // A resend after acceptance is answered as known, never re-queued.
    let resent = signed_intake(&pool, &device_id, &secret, draft.to_string(), ip, "intake-nonce-3-padpad").await;
    assert_eq!(resent.status, 202);
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox after post-accept resend");
    assert!(inbox.pending_intakes.is_empty());

    // Rotating the pairing window does not lock out a paired phone: its
    // secret is its credential now. The old QR, though, is dead.
    let rotated = companion::rotate_pair_code(&pool, tokens.as_ref())
        .await
        .expect("rotated pair code");
    assert_ne!(rotated.pair_code, next.pair_code);
    let hello = signed_hello(&pool, &device_id, &secret, "موبايل بيتر", ip, "hello-nonce-1-padpad").await;
    assert_eq!(hello.status, 200, "paired phone survives rotation");
    let stale = pairing_attempt(&pool, &next.pair_code, "موبايل قديم", "Pixel", ip, "knock-stale-1-padpad").await;
    assert_eq!(stale.status, 401, "an old QR stops working at once");

    // Reject is durable too: the same draft resent does not come back.
    let second = serde_json::json!({
        "id": "intake-refused",
        "deviceName": "موبايل بيتر",
        "createdAt": 2,
        "disposition": "quantity",
        "productName": "كفر سيليكون",
        "barcode": "",
        "quantity": 6,
        "unitCostMinor": 9_000,
        "imeis": [],
        "photos": [],
    });
    let taken = signed_intake(&pool, &device_id, &secret, second.to_string(), ip, "intake-nonce-4-padpad").await;
    assert_eq!(taken.status, 202);
    let rejected = companion::reject_intake(&pool, tokens.as_ref(), "intake-refused")
        .await
        .expect("rejected");
    assert!(rejected.pending_intakes.is_empty());
    let resent = signed_intake(&pool, &device_id, &secret, second.to_string(), ip, "intake-nonce-5-padpad").await;
    assert_eq!(resent.status, 202);
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox after rejected resend");
    assert!(inbox.pending_intakes.is_empty(), "a rejected draft stays rejected");

    settings::read_snapshot(&pool, tokens.as_ref())
        .await
        .expect("companion keys never break the settings snapshot");
}

#[tokio::test]
async fn wrong_pairing_codes_are_rate_limited_per_ip() {
    let (pool, tokens) = signed_in_manager().await;
    let status = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview");
    let ip = "192.168.1.51";
    for attempt in 0..5 {
        let nonce = format!("rate-nonce-{attempt}-padpadpad");
        let knock = pairing_attempt(&pool, "PAIR-AAAA-AAAA-AAAA", "غريب", "Pixel", ip, &nonce).await;
        assert_eq!(knock.status, 401, "attempt {attempt}");
    }
    // Even the right code is refused from the locked-out address…
    let locked = pairing_attempt(&pool, &status.pair_code, "موبايل بيتر", "Pixel", ip, "rate-nonce-right-pad").await;
    assert_eq!(locked.status, 429, "rate limited per IP");
    // …while another address pairs normally.
    let (device_id, _secret) = pair_phone(&pool, &status.pair_code, "موبايل بيتر", "192.168.1.52").await;
    assert!(!device_id.is_empty());
}

#[tokio::test]
async fn an_unpaired_phone_is_revoked_even_if_it_renames_itself() {
    let (pool, tokens) = signed_in_manager().await;
    let ip = "192.168.1.53";
    let status = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview");
    let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل هيتفصل", ip).await;

    let hello = signed_hello(&pool, &device_id, &secret, "موبايل هيتفصل", ip, "revoke-hello-1-pad").await;
    assert_eq!(hello.status, 200, "{}", hello.body);

    companion::unpair_device(&pool, tokens.as_ref(), &device_id)
        .await
        .expect("owner unpairs");

    // Same credential, new name: still refused, hello and intake alike.
    let hello = signed_hello(&pool, &device_id, &secret, "اسم جديد خالص", ip, "revoke-hello-2-pad").await;
    assert_eq!(hello.status, 403, "renaming does not bypass revocation");
    let draft = serde_json::json!({
        "id": "revoked-draft",
        "deviceName": "اسم جديد خالص",
        "disposition": "quantity",
        "productName": "كفر",
        "barcode": "",
        "quantity": 1,
        "unitCostMinor": 100,
        "imeis": [],
        "photos": [],
    });
    let intake = signed_intake(&pool, &device_id, &secret, draft.to_string(), ip, "revoke-intake-1-pad").await;
    assert_eq!(intake.status, 403);
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview after revocation");
    assert!(inbox.pending_intakes.is_empty());
    assert!(inbox.paired_devices.is_empty());
}

#[tokio::test]
async fn a_captured_signed_request_cannot_be_replayed() {
    let (pool, tokens) = signed_in_manager().await;
    let ip = "192.168.1.54";
    let status = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview");
    let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل بيتر", ip).await;
    let draft = serde_json::json!({
        "id": "replay-draft",
        "deviceName": "موبايل بيتر",
        "disposition": "quantity",
        "productName": "شاحن",
        "barcode": "",
        "quantity": 2,
        "unitCostMinor": 5_000,
        "imeis": [],
        "photos": [],
    });
    let mut request = LanRequest {
        method: "POST".to_string(),
        path: "/api/companion/intake".to_string(),
        body: draft.to_string(),
        peer_ip: ip.to_string(),
        device_id: device_id.clone(),
        ..Default::default()
    };
    companion::sign_lan_request(&secret, &mut request, now_ms(), "replay-nonce-1-padpad");
    let first = companion::handle_lan_request(&pool, &request).await;
    assert_eq!(first.status, 202);
    let replay = companion::handle_lan_request(&pool, &request).await;
    assert_eq!(replay.status, 401, "identical signed request is a replay");
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox");
    assert_eq!(inbox.pending_intakes.len(), 1);
}

#[tokio::test]
async fn a_draft_survives_a_pc_restart_and_resend_does_not_duplicate() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("shop.db");
    let ip = "192.168.1.55";
    let (manager_id, device_id, secret, draft) = {
        let pool = db::open(&path).await.expect("open file db");
        let tokens = Arc::new(InMemoryTokenStore::new());
        let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
            .await
            .expect("first manager");
        let manager_id = created.user_id;
        auth::login(&pool, tokens.as_ref(), manager_id, PASSWORD)
            .await
            .expect("login");
        let status = companion::overview(&pool, tokens.as_ref())
            .await
            .expect("overview");
        let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل بيتر", ip).await;
        let draft = serde_json::json!({
            "id": "durable-draft",
            "deviceName": "موبايل بيتر",
            "disposition": "quantity",
            "productName": "سماعة",
            "barcode": "",
            "quantity": 3,
            "unitCostMinor": 7_500,
            "imeis": [],
            "photos": [],
        })
        .to_string();
        let taken = signed_intake(&pool, &device_id, &secret, draft.clone(), ip, "durable-nonce-1-pad").await;
        assert_eq!(taken.status, 202, "{}", taken.body);
        pool.close().await;
        (manager_id, device_id, secret, draft)
    };

    // "Restart": a fresh pool on the same file. The draft is already there —
    // it was committed before the 202, not staged in the old process.
    let pool = db::open(&path).await.expect("reopen file db");
    let tokens = Arc::new(InMemoryTokenStore::new());
    auth::login(&pool, tokens.as_ref(), manager_id, PASSWORD)
        .await
        .expect("login after restart");
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox after restart");
    assert_eq!(inbox.pending_intakes.len(), 1, "draft survived the restart");
    assert_eq!(inbox.pending_intakes[0].id, "durable-draft");

    let resent = signed_intake(&pool, &device_id, &secret, draft, ip, "durable-nonce-2-pad").await;
    assert_eq!(resent.status, 202);
    assert!(resent.body.contains("\"duplicate\":true"));
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox after resend");
    assert_eq!(inbox.pending_intakes.len(), 1, "resend did not duplicate");
}

#[tokio::test]
async fn ping_leaks_no_shop_and_cors_is_not_open() {
    let (pool, _tokens) = signed_in_manager().await;
    let ping = companion::handle_lan_request(
        &pool,
        &LanRequest {
            method: "GET".to_string(),
            path: "/api/companion/ping".to_string(),
            peer_ip: "192.168.1.56".to_string(),
            origin: "https://evil.example".to_string(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(ping.status, 200);
    assert!(!ping.body.contains("shop"), "ping names no shop: {}", ping.body);
    assert!(!ping.body.contains("8787"), "ping names no port");
    assert_eq!(ping.cors_origin, None, "foreign origin gets no CORS");
    assert!(!ping.to_http().contains("Access-Control-Allow-Origin: *"));

    let app = companion::handle_lan_request(
        &pool,
        &LanRequest {
            method: "GET".to_string(),
            path: "/api/companion/ping".to_string(),
            peer_ip: "192.168.1.56".to_string(),
            origin: "http://tauri.localhost".to_string(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(app.cors_origin.as_deref(), Some("http://tauri.localhost"));
    assert!(app
        .to_http()
        .contains("Access-Control-Allow-Origin: http://tauri.localhost"));
}

#[tokio::test]
async fn lan_framing_reads_a_body_that_arrives_in_pieces() {
    let (pool, tokens) = signed_in_manager().await;
    let status = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview");
    let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل الاختبار", "192.168.1.57").await;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();

    let photo = "A".repeat(200_000);
    let body = serde_json::json!({
        "id": "framing-1",
        "deviceName": "موبايل الاختبار",
        "disposition": "quantity",
        "productName": "شاحن سريع 65 واط",
        "quantity": 4,
        "unitCostMinor": 25_000,
        "imeis": [],
        "photos": [format!("data:image/jpeg;base64,{photo}")],
    })
    .to_string();
    let mut signed = LanRequest {
        method: "POST".to_string(),
        path: "/api/companion/intake".to_string(),
        body: body.clone(),
        device_id: device_id.clone(),
        ..Default::default()
    };
    companion::sign_lan_request(&secret, &mut signed, now_ms(), "framing-nonce-1-pad");
    let head = format!(
        "POST /api/companion/intake HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         Content-Type: application/json\r\n\
         X-Companion-Device: {}\r\nX-Companion-Timestamp: {}\r\n\
         X-Companion-Nonce: {}\r\nX-Companion-Signature: {}\r\n\
         Content-Length: {}\r\n\r\n",
        signed.device_id,
        signed.timestamp_ms,
        signed.nonce,
        signed.signature,
        body.len()
    );
    // Client on its own thread; the request is read off the real socket and
    // answered on this runtime, the way the desktop listener answers it.
    let client = std::thread::spawn(move || {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream.write_all(head.as_bytes()).expect("write headers");
        stream.write_all(body.as_bytes()).expect("write body");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("read answer");
        answer
    });
    let mut stream = listener
        .incoming()
        .next()
        .expect("one connection")
        .expect("accepted socket");
    let mut request = companion::read_lan_request(&mut stream).expect("a whole request");
    request.peer_ip = "127.0.0.1".to_string();
    let response = companion::handle_lan_request(&pool, &request).await;
    stream
        .write_all(response.to_http().as_bytes())
        .expect("write the answer");
    drop(stream);
    let answer = client.join().expect("client thread");
    assert!(
        answer.starts_with("HTTP/1.1 202"),
        "the framed signed body must be accepted, got: {answer}"
    );
    assert_eq!(response.status, 202);
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox");
    assert_eq!(inbox.pending_intakes.len(), 1);
    assert_eq!(inbox.pending_intakes[0].photos[0].len(), 200_000 + "data:image/jpeg;base64,".len());
}

#[tokio::test]
async fn an_oversized_push_is_answered_with_413() {
    let (pool, _tokens) = signed_in_manager().await;
    let response = companion::handle_lan_request(
        &pool,
        &LanRequest {
            method: "POST".to_string(),
            path: "/api/companion/intake".to_string(),
            body: String::new(),
            oversized: true,
            peer_ip: "192.168.1.58".to_string(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(response.status, 413);
}

#[tokio::test]
async fn a_phone_expense_is_refused_without_a_source_and_applied_once_as_money() {
    use mobile_shop_system_lib::domain::shift::PaidFrom;
    use mobile_shop_system_lib::services::shift as shift_service;

    let (pool, tokens) = signed_in_manager().await;
    let ip = "192.168.1.59";
    let status = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview");
    let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل بيتر", ip).await;

    // The phone remembers the computer it scanned (`ADR-043`); the shared
    // code is not what it stores any more.
    let linked = companion::save_host(&pool, tokens.as_ref(), "192.168.1.10:8787")
        .await
        .expect("the phone stores its computer");
    assert_eq!(linked.remote_host, "192.168.1.10:8787");

    // A source the wire does not know never becomes a draft.
    let unknown_source = serde_json::json!({
        "id": "expense-unknown",
        "kind": "expense",
        "deviceName": "موبايل بيتر",
        "expenseCategory": "كهربا",
        "expenseAmountMinor": 20_000,
        "expensePaidFrom": "cash",
    });
    let bad = signed_intake(&pool, &device_id, &secret, unknown_source.to_string(), ip, "expense-nonce-0-pad").await;
    assert_eq!(bad.status, 400);

    let rent = serde_json::json!({
        "id": "expense-from-phone",
        "kind": "expense",
        "deviceName": "موبايل بيتر",
        "createdAt": 1,
        "expenseCategory": "إيجار",
        "expenseAmountMinor": 500_000,
        "expensePaidFrom": "outside",
        "expenseNote": "إيجار شهر أكتوبر",
        "photos": [],
    });
    let taken = signed_intake(&pool, &device_id, &secret, rent.to_string(), ip, "expense-nonce-1-pad").await;
    assert_eq!(taken.status, 202, "{}", taken.body);

    let data_dir = std::env::temp_dir().join(format!("mshop-expense-{}", std::process::id()));
    std::fs::create_dir_all(&data_dir).expect("temporary data directory");
    let catalog = CatalogContext::new(pool.clone(), tokens.clone());
    let (after_apply, applied) = companion::accept_intake(
        &pool,
        tokens.as_ref(),
        &catalog,
        &data_dir,
        "expense-from-phone",
    )
    .await
    .expect("the draft became the shop's expense");
    assert!(after_apply.pending_intakes.is_empty());
    assert_eq!(applied.expense_category, "إيجار");
    assert!(applied.product_id.is_none(), "no stock was invented");

    // Accept again + resend the draft: still exactly one expense.
    companion::accept_intake(&pool, tokens.as_ref(), &catalog, &data_dir, "expense-from-phone")
        .await
        .expect("second accept is idempotent");
    let resent = signed_intake(&pool, &device_id, &secret, rent.to_string(), ip, "expense-nonce-2-pad").await;
    assert_eq!(resent.status, 202);
    assert!(resent.body.contains("\"duplicate\":true"));

    let section = shift_service::expenses_overview(&pool, tokens.as_ref(), None, None)
        .await
        .expect("the section reads the applied expense");
    assert_eq!(section.count, 1, "expense replay does not double");
    assert_eq!(section.outside_minor, 500_000);
    assert_eq!(section.drawer_minor, 0);
    assert_eq!(section.rows[0].record.paid_from, PaidFrom::Outside);
    assert_eq!(section.rows[0].created_by_name, "Peter");

    // A drawer expense with no shift open is refused at acceptance and the
    // draft stays pending in the durable inbox.
    let drawer = serde_json::json!({
        "id": "expense-drawer",
        "kind": "expense",
        "deviceName": "موبايل بيتر",
        "expenseCategory": "ضيافة",
        "expenseAmountMinor": 5_000,
        "expensePaidFrom": "drawer",
    });
    let taken = signed_intake(&pool, &device_id, &secret, drawer.to_string(), ip, "expense-nonce-3-pad").await;
    assert_eq!(taken.status, 202);
    let refused = companion::accept_intake(&pool, tokens.as_ref(), &catalog, &data_dir, "expense-drawer")
        .await;
    assert_eq!(
        refused.expect_err("no shift is open").code(),
        "SHIFT_NOT_OPEN"
    );
    let inbox = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("inbox after refusal");
    assert_eq!(inbox.pending_intakes.len(), 1, "refused draft stays pending");
    assert_eq!(inbox.pending_intakes[0].id, "expense-drawer");

    let unchanged = shift_service::expenses_overview(&pool, tokens.as_ref(), None, None)
        .await
        .expect("still one expense");
    assert_eq!(unchanged.count, 1);
    assert_eq!(unchanged.drawer_minor, 0);
}


#[tokio::test]
async fn open_shop_reads_no_codes_and_cannot_administer_the_link() {
    // External review P1: the open till wears the manager role, but codes,
    // QR payloads, pending drafts and every admin action are the claimed
    // owner's. Routine selling is untouched by this gate.
    let pool = db::open_in_memory().await.expect("in-memory database");
    let tokens = Arc::new(InMemoryTokenStore::new());
    open_mode::ensure_open_account(&pool)
        .await
        .expect("open row")
        .expect("a fresh shop opens");

    let view = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("open overview");
    assert_eq!(view.pair_code, "", "open till never reads the pair code");
    assert_eq!(view.pair_payload, "", "no QR for the open till");
    assert_eq!(view.pair_code_expires_at, None);
    assert_eq!(view.remote_code, "", "open till never reads the remote code");
    assert_eq!(view.remote_payload, "");
    assert!(view.pending_intakes.is_empty(), "pending drafts name costs");

    let catalog = CatalogContext::new(pool.clone(), tokens.clone());
    let data_dir = tempfile::tempdir().expect("temp dir");
    for refused in [
        companion::pair_device(&pool, tokens.as_ref(), "موبايل خارجي", "Pixel")
            .await
            .err()
            .map(|e| e.code()),
        companion::unpair_device(&pool, tokens.as_ref(), "any-device")
            .await
            .err()
            .map(|e| e.code()),
        companion::set_remote_follow_up(&pool, tokens.as_ref(), true)
            .await
            .err()
            .map(|e| e.code()),
        companion::rotate_pair_code(&pool, tokens.as_ref())
            .await
            .err()
            .map(|e| e.code()),
        companion::reject_intake(&pool, tokens.as_ref(), "any-draft")
            .await
            .err()
            .map(|e| e.code()),
        companion::accept_intake(
            &pool,
            tokens.as_ref(),
            &catalog,
            data_dir.path(),
            "any-draft",
        )
        .await
        .err()
        .map(|e| e.code()),
    ] {
        assert_eq!(refused, Some("OWNER_ACCOUNT_SETUP_REQUIRED"));
    }
}

#[tokio::test]
async fn a_draft_id_from_another_device_is_refused_not_acknowledged() {
    // External review P2: device B reusing device A's draft id must not get
    // a duplicate ACK for a draft it never owned.
    let (pool, tokens) = signed_in_manager().await;
    let status = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview");
    let (device_a, secret_a) = pair_phone(&pool, &status.pair_code, "موبايل أ", "192.168.1.60").await;
    let status = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("fresh code for second phone");
    let (device_b, secret_b) = pair_phone(&pool, &status.pair_code, "موبايل ب", "192.168.1.61").await;

    let draft = serde_json::json!({
        "id": "shared-id-draft",
        "deviceName": "موبايل أ",
        "disposition": "quantity",
        "productName": "سماعة",
        "barcode": "",
        "quantity": 1,
        "unitCostMinor": 7_500,
        "imeis": [],
        "photos": [],
    })
    .to_string();
    let taken = signed_intake(&pool, &device_a, &secret_a, draft.clone(), "192.168.1.60", "owner-nonce-1-pad").await;
    assert_eq!(taken.status, 202, "{}", taken.body);

    let stolen = signed_intake(&pool, &device_b, &secret_b, draft.clone(), "192.168.1.61", "thief-nonce-1-pad").await;
    assert_eq!(stolen.status, 409, "another device's id is refused: {}", stolen.body);

    // The owner resending its own draft still gets the duplicate ACK.
    let resent = signed_intake(&pool, &device_a, &secret_a, draft, "192.168.1.60", "owner-nonce-2-pad").await;
    assert_eq!(resent.status, 202);
    assert!(resent.body.contains("\"duplicate\":true"));
}

#[tokio::test]
async fn hostile_timestamps_are_refused_without_overflow() {
    // External review P2: i64 extremes in the signature window must be a
    // clean refusal, never a wrap or a panic.
    let (pool, tokens) = signed_in_manager().await;
    let status = companion::overview(&pool, tokens.as_ref())
        .await
        .expect("overview");
    let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل بيتر", "192.168.1.62").await;

    for (index, stamp) in [i64::MIN, i64::MAX, -1, 0].into_iter().enumerate() {
        let mut request = LanRequest {
            method: "POST".to_string(),
            path: "/api/companion/hello".to_string(),
            body: serde_json::json!({ "name": "موبايل بيتر", "model": "Pixel" }).to_string(),
            peer_ip: format!("192.168.1.{}", 70 + index),
            device_id: device_id.clone(),
            ..Default::default()
        };
        companion::sign_lan_request(&secret, &mut request, stamp, &format!("stamp-nonce-{index}-pad"));
        let response = companion::handle_lan_request(&pool, &request).await;
        assert_eq!(response.status, 401, "stamp {stamp} refused: {}", response.body);
    }

    // The pairing exchange takes the same hostile stamp.
    let body = serde_json::json!({
        "name": "مهاجم",
        "model": "Pixel",
        "timestampMs": i64::MIN,
        "nonce": "pair-stamp-nonce-pad",
        "proof": "00",
    })
    .to_string();
    let response = companion::handle_lan_request(
        &pool,
        &LanRequest {
            method: "POST".to_string(),
            path: "/api/companion/hello".to_string(),
            body,
            peer_ip: "192.168.1.80".to_string(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(response.status, 401);
}

#[tokio::test]
async fn a_reviewed_paper_invoice_lands_in_stock_once_with_confirmation() {
    let (pool, tokens) = signed_in_manager().await;
    let ip = "192.168.1.60";
    let status = companion::overview(&pool, tokens.as_ref()).await.expect("overview");
    let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل بيتر", ip).await;
    // Phone claims reviewed=true and even an owner stamp: neither is proof.
    let lines = serde_json::json!([
        {"name": "جراب Samsung A55 شفاف", "quantity": 12, "unitCostMinor": 6000, "reviewed": true},
        {"name": "شاحن Anker 25W سريع", "quantity": 8, "unitCostMinor": 24050, "reviewed": true},
    ]);
    let draft = serde_json::json!({
        "id": "invoice-ocr-1",
        "kind": "invoice_ocr",
        "deviceName": "موبايل بيتر",
        "productName": "شركة النور",
        "invoiceLinesJson": lines.to_string(),
        "invoicePaidMinor": 264400,
        "invoiceDocumentRef": "٤٤٢",
        "invoiceNoNumber": false,
        "invoiceReviewedBy": "forged-owner",
        "invoiceReviewedAt": 1,
        "photos": [],
    });
    // Neither number nor explicit no-number: refused. Both: refused.
    for (id, extra) in [
        ("invoice-ocr-nonumber-missing", serde_json::json!({})),
        ("invoice-ocr-both", serde_json::json!({"invoiceDocumentRef": "9", "invoiceNoNumber": true})),
    ] {
        let mut bad = draft.clone();
        bad["id"] = serde_json::json!(id);
        bad["invoiceDocumentRef"] = serde_json::json!("");
        bad["invoiceNoNumber"] = serde_json::json!(false);
        if let (Some(obj), Some(add)) = (bad.as_object_mut(), extra.as_object()) {
            for (k, v) in add { obj.insert(k.clone(), v.clone()); }
        }
        assert_eq!(
            signed_intake(&pool, &device_id, &secret, bad.to_string(), ip,
                &format!("ocr-{id}-nonce-pad")).await.status,
            400, "{id} must state number or explicit no-number"
        );
    }
    // Unreviewed lines queue as a draft only; stock does not move and the
    // phone's reviewed claim is not what gates anything.
    let unreviewed_lines = serde_json::json!([
        {"name": "جراب", "quantity": 1, "unitCostMinor": 100, "reviewed": false},
    ]);
    let unreviewed = serde_json::json!({
        "id": "invoice-ocr-unreviewed", "kind": "invoice_ocr", "deviceName": "موبايل بيتر",
        "productName": "شركة النور",
        "invoiceLinesJson": unreviewed_lines.to_string(), "invoicePaidMinor": 0,
        "invoiceDocumentRef": "", "invoiceNoNumber": true, "photos": [],
    });
    assert_eq!(signed_intake(&pool, &device_id, &secret, unreviewed.to_string(), ip, "ocr-nonce-0000-pad").await.status, 202);
    let queued_stock: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(quantity),0) FROM stock_levels")
        .fetch_one(&pool).await.expect("stock sum");
    assert_eq!(queued_stock, 0, "queued draft never touches stock");

    let taken = signed_intake(&pool, &device_id, &secret, draft.to_string(), ip, "ocr-nonce-1111-pad").await;
    assert_eq!(taken.status, 202, "{}", taken.body);
    // Duplicate send: same draft, no second copy.
    let resent = signed_intake(&pool, &device_id, &secret, draft.to_string(), ip, "ocr-nonce-2222-pad").await;
    assert_eq!(resent.status, 202);
    assert!(resent.body.contains("\"duplicate\":true"));

    let data_dir = std::env::temp_dir().join(format!("mshop-ocr-{}", std::process::id()));
    std::fs::create_dir_all(&data_dir).expect("temporary data directory");
    let catalog = CatalogContext::new(pool.clone(), tokens.clone());
    // Concurrent accepts land exactly once, both reporting the same invoice.
    let (first, second) = tokio::join!(
        companion::accept_intake(&pool, tokens.as_ref(), &catalog, &data_dir, "invoice-ocr-1"),
        companion::accept_intake(&pool, tokens.as_ref(), &catalog, &data_dir, "invoice-ocr-1"),
    );
    let (_s, applied) = first.expect("first concurrent accept");
    let (_s2, applied2) = second.expect("second concurrent accept");
    assert!(applied.receipt_id.is_some(), "purchase invoice id confirms");
    assert_eq!(applied.receipt_id, applied2.receipt_id);
    assert!(applied.note.as_deref().unwrap_or("").contains("اتسجل في المخزن"));
    // Owner-review stamp is server-side, not the phone's forged claim.
    assert!(applied.invoice_reviewed_by.is_some());
    assert_ne!(applied.invoice_reviewed_by.as_deref(), Some("forged-owner"));
    assert!(applied.invoice_reviewed_at.is_some_and(|at| at > 1));
    let audit_stamps: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events WHERE event_type = 'invoice_ocr_owner_reviewed'",
    ).fetch_one(&pool).await.expect("audit stamps");
    assert_eq!(audit_stamps, 1, "exactly one owner-review stamp");

    // Stock exact, and re-accept does not double it.
    let stock: Vec<(String, i64)> = sqlx::query_as(
        "SELECT p.name, s.quantity FROM stock_levels s JOIN products p ON p.id = s.product_id ORDER BY p.name",
    ).fetch_all(&pool).await.expect("stock reads");
    assert_eq!(stock.len(), 2);
    assert_eq!(stock.iter().map(|(_, q)| q).sum::<i64>(), 20);
    companion::accept_intake(&pool, tokens.as_ref(), &catalog, &data_dir, "invoice-ocr-1")
        .await.expect("second accept idempotent");
    let after: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(quantity),0) FROM stock_levels")
        .fetch_one(&pool).await.expect("stock sum");
    assert_eq!(after, 20, "retry never doubles stock");
    let invoices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM purchase_invoices")
        .fetch_one(&pool).await.expect("invoice count");
    assert_eq!(invoices, 1);

    // LAN status route: signed, own draft, confirmed from DB re-read.
    let mut status_req = LanRequest {
        method: "POST".to_string(),
        path: "/api/companion/intake/status".to_string(),
        body: serde_json::json!({"intakeId": "invoice-ocr-1"}).to_string(),
        peer_ip: ip.to_string(),
        device_id: device_id.clone(),
        ..Default::default()
    };
    companion::sign_lan_request(&secret, &mut status_req, now_ms(), "ocr-status-nonce-pad");
    let status_res = companion::handle_lan_request(&pool, &status_req).await;
    assert_eq!(status_res.status, 200, "{}", status_res.body);
    let status_json: serde_json::Value = serde_json::from_str(&status_res.body).expect("status json");
    assert_eq!(status_json["status"], "accepted");
    assert_eq!(status_json["confirmationState"], "confirmed");
    assert_eq!(
        status_json["confirmation"]["purchaseInvoiceId"],
        serde_json::json!(applied.receipt_id.clone().unwrap())
    );
    assert_eq!(status_json["confirmation"]["lines"].as_array().map(|l| l.len()), Some(2));
    assert!(status_json["confirmation"]["reviewedBy"].is_string());

    // Same paper invoice, brand-new draft id, Latin digits: blocked whole.
    let mut duplicate = draft.clone();
    duplicate["id"] = serde_json::json!("invoice-ocr-2");
    duplicate["invoiceDocumentRef"] = serde_json::json!("442");
    assert_eq!(signed_intake(&pool, &device_id, &secret, duplicate.to_string(), ip, "ocr-nonce-3333-pad").await.status, 202);
    let refused = companion::accept_intake(
        &pool, tokens.as_ref(), &catalog, &data_dir, "invoice-ocr-2",
    ).await.expect_err("same merchant + number must refuse");
    assert_eq!(refused.code(), "PURCHASE_INVOICE_DUPLICATE");
    let after_dup: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(quantity),0) FROM stock_levels")
        .fetch_one(&pool).await.expect("stock sum");
    assert_eq!(after_dup, 20, "duplicate paper invoice never doubles stock");
    let invoices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM purchase_invoices")
        .fetch_one(&pool).await.expect("invoice count");
    assert_eq!(invoices, 1);
    // Refused draft stays pending and explicit, not silently accepted.
    let dup_status: String = sqlx::query_scalar(
        "SELECT status FROM companion_intakes WHERE id = 'invoice-ocr-2'",
    ).fetch_one(&pool).await.expect("dup status");
    assert_eq!(dup_status, "pending");

    // Confirmation failure is distinct: corrupt the stock row behind the
    // ledger's back, then LAN status and re-accept must refuse success.
    sqlx::query("UPDATE stock_levels SET quantity = quantity + 1")
        .execute(&pool).await.expect("corrupt stock");
    let mut status_req2 = LanRequest {
        method: "POST".to_string(),
        path: "/api/companion/intake/status".to_string(),
        body: serde_json::json!({"intakeId": "invoice-ocr-1"}).to_string(),
        peer_ip: ip.to_string(),
        device_id: device_id.clone(),
        ..Default::default()
    };
    companion::sign_lan_request(&secret, &mut status_req2, now_ms(), "ocr-status2-nonce-pad");
    let status_res2 = companion::handle_lan_request(&pool, &status_req2).await;
    let status_json2: serde_json::Value = serde_json::from_str(&status_res2.body).expect("status json");
    assert_eq!(status_json2["confirmationState"], "confirmation_failed");
    assert!(status_json2["confirmation"].is_null());
    let reaccept = companion::accept_intake(
        &pool, tokens.as_ref(), &catalog, &data_dir, "invoice-ocr-1",
    ).await.expect_err("unverifiable stock is never a success");
    assert_eq!(reaccept.code(), "COMPANION_INVOICE_CONFIRMATION_FAILED");
}

fn wallet_sms_body(device_id: &str, secret: &str, id: &str, identity: &str, account: &str, amount: i64, balance: i64, occurred: i64) -> String {
    wallet_sms_body_dir(device_id, secret, id, identity, account, "in", amount, 0, balance, occurred)
}

#[allow(clippy::too_many_arguments)]
fn wallet_sms_body_dir(device_id: &str, secret: &str, id: &str, identity: &str, account: &str, direction: &str, amount: i64, fee: i64, balance: i64, occurred: i64) -> String {
    let sms = serde_json::json!({
        "messageIdentity": identity,
        "accountKey": account,
        "accountLabel": "المحل",
        "sender": "VF-Cash",
        "direction": direction,
        "amountMinor": amount,
        "feeMinor": fee,
        "balanceAfterMinor": balance,
        "occurredAt": occurred,
        "counterpartyName": "",
        "counterpartyNumber": "",
        "reference": "",
    });
    serde_json::json!({
        "id": id,
        "kind": "wallet_sms",
        "deviceName": "موبايل بيتر",
        "disposition": "quantity",
        "productName": "",
        "barcode": "",
        "quantity": 1,
        "unitCostMinor": 0,
        "imeis": [],
        "photos": [],
        "walletSmsJson": companion::encrypt_wallet_sms_payload(secret, device_id, id, &sms.to_string()).expect("encrypt"),
    })
    .to_string()
}

#[tokio::test]
async fn wallet_sms_pending_dedupe_replay_and_zero_fee_approval() {
    let (pool, tokens) = signed_in_manager().await;
    let ip = "192.168.1.60";
    let status = companion::overview(&pool, tokens.as_ref()).await.expect("overview");
    let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل بيتر", ip).await;
    let identity = "a".repeat(64);
    let body = wallet_sms_body(&device_id, &secret, "sms-1", &identity, "VF-Cash:sim1", 100_000, 500_000, now_ms() - 60_000);

    // Unsigned attacker push is refused; nothing pending.
    let unsigned = companion::handle_lan_request(&pool, &LanRequest {
        method: "POST".to_string(),
        path: "/api/companion/intake".to_string(),
        body: body.clone(),
        peer_ip: "192.168.1.99".to_string(),
        device_id: device_id.clone(),
        ..Default::default()
    }).await;
    assert_ne!(unsigned.status, 202);

    // Plaintext wallet fields on the LAN are refused, signed or not.
    assert!(!body.contains("amountMinor"), "no plaintext fields on the wire: {body}");
    let mut plain: serde_json::Value = serde_json::from_str(&body).expect("body json");
    plain["id"] = serde_json::json!("sms-plain");
    plain["walletSmsJson"] = serde_json::json!(serde_json::json!({
        "messageIdentity": identity, "accountKey": "VF-Cash:sim1", "sender": "VF-Cash",
        "direction": "in", "amountMinor": 100_000, "feeMinor": 0,
        "balanceAfterMinor": 500_000, "occurredAt": now_ms() - 60_000,
    }).to_string());
    let plain_res = signed_intake(&pool, &device_id, &secret, plain.to_string(), ip, "sms-nonce-plain-pad").await;
    assert_eq!(plain_res.status, 400, "plaintext refused: {}", plain_res.body);
    // Tampered envelope (valid signature over tampered body) is refused.
    let mut tampered: serde_json::Value = serde_json::from_str(&body).expect("body json");
    tampered["id"] = serde_json::json!("sms-tampered");
    let tampered_res = signed_intake(&pool, &device_id, &secret, tampered.to_string(), ip, "sms-nonce-tamper-pad").await;
    assert_eq!(tampered_res.status, 400, "AAD-bound envelope: {}", tampered_res.body);

    let taken = signed_intake(&pool, &device_id, &secret, body.clone(), ip, "sms-nonce-1-padpad").await;
    assert_eq!(taken.status, 202, "{}", taken.body);
    // Replay of the captured signed request (same nonce) is refused.
    let replay = signed_intake(&pool, &device_id, &secret, body.clone(), ip, "sms-nonce-1-padpad").await;
    assert_ne!(replay.status, 202, "replay must be refused: {}", replay.body);
    // Same message identity under a fresh draft id dedupes, no second pending.
    let dup_body = wallet_sms_body(&device_id, &secret, "sms-1-again", &identity, "VF-Cash:sim1", 100_000, 500_000, now_ms() - 60_000);
    let dup = signed_intake(&pool, &device_id, &secret, dup_body, ip, "sms-nonce-2-padpad").await;
    assert_eq!(dup.status, 202);
    assert!(dup.body.contains("\"duplicate\":true"), "{}", dup.body);

    let inbox = companion::overview(&pool, tokens.as_ref()).await.expect("inbox");
    assert_eq!(inbox.pending_intakes.len(), 1);
    assert_eq!(inbox.pending_intakes[0].kind, "wallet_sms");

    // Another paired phone claiming the same identity is refused, not merged.
    let status2 = companion::overview(&pool, tokens.as_ref()).await.expect("overview2");
    let (device2, secret2) = pair_phone(&pool, &status2.pair_code, "موبايل تاني", "192.168.1.61").await;
    let stolen = wallet_sms_body(&device2, &secret2, "sms-stolen", &identity, "VF-Cash:sim9", 100_000, 500_000, now_ms() - 60_000);
    let refused = signed_intake(&pool, &device2, &secret2, stolen, "192.168.1.61", "sms-nonce-3-padpad").await;
    assert_eq!(refused.status, 409, "{}", refused.body);

    // Owner approves as a customer service with explicit zero fee.
    let decision = companion::WalletSmsDecision {
        wallet_id: "vf".to_string(),
        classification: "service".to_string(),
        fee_override_minor: Some(0),
        fee_reason: "زبون المحل".to_string(),
        apply_discrepancy_adjustment: false,
    };
    let data_dir = std::env::temp_dir();
    let catalog = CatalogContext::new(pool.clone(), tokens.clone());
    let (_status, applied) = companion::accept_intake_decision(&pool, tokens.as_ref(), &catalog, &data_dir, "sms-1", Some(decision.clone()))
        .await
        .expect("accept wallet sms");
    assert!(applied.note.as_deref().unwrap_or("").contains("المحافظ"));
    let (kind, fee): (String, i64) = sqlx::query_as(
        "SELECT kind, fee_minor FROM wallet_ops WHERE reference = ?1",
    )
    .bind(&identity)
    .fetch_one(&pool)
    .await
    .expect("posted op");
    assert_eq!(kind, "withdraw");
    assert_eq!(fee, 0, "«من غير رسوم» posts fee zero");

    // Second approval of the same intake cannot post again.
    let _ = companion::accept_intake_decision(&pool, tokens.as_ref(), &catalog, &data_dir, "sms-1", Some(decision)).await;
    let ops: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM wallet_ops WHERE reference = ?1")
        .bind(&identity)
        .fetch_one(&pool)
        .await
        .expect("count ops");
    assert_eq!(ops, 1);
}

#[tokio::test]
async fn wallet_sms_discrepancy_posts_append_only_adjustment() {
    let (pool, tokens) = signed_in_manager().await;
    let ip = "192.168.1.62";
    let status = companion::overview(&pool, tokens.as_ref()).await.expect("overview");
    let (device_id, secret) = pair_phone(&pool, &status.pair_code, "موبايل بيتر", ip).await;
    // System wallet opens aligned with the provider: 4,000 EGP.
    sqlx::query("UPDATE wallets SET opening_balance_minor = 400000 WHERE id = 'vf'")
        .execute(&pool).await.expect("opening");
    let t0 = now_ms() - 300_000;
    let catalog = CatalogContext::new(pool.clone(), tokens.clone());
    let data_dir = std::env::temp_dir();
    let decide = |classification: &str, adjust: bool| companion::WalletSmsDecision {
        wallet_id: "vf".to_string(),
        classification: classification.to_string(),
        fee_override_minor: Some(0),
        fee_reason: String::new(),
        apply_discrepancy_adjustment: adjust,
    };

    let first = wallet_sms_body(&device_id, &secret, "sms-a", &"b".repeat(64), "VF-Cash:sim1", 100_000, 500_000, t0);
    assert_eq!(signed_intake(&pool, &device_id, &secret, first, ip, "sms-nonce-a-padpad").await.status, 202);
    // Balance should be 600_000 after another +100_000; SMS says 590_000.
    let second = wallet_sms_body(&device_id, &secret, "sms-b", &"c".repeat(64), "VF-Cash:sim1", 100_000, 590_000, t0 + 60_000);
    assert_eq!(signed_intake(&pool, &device_id, &secret, second, ip, "sms-nonce-b-padpad").await.status, 202);

    let inbox = companion::overview(&pool, tokens.as_ref()).await.expect("inbox");
    let gap_draft = inbox.pending_intakes.iter().find(|d| d.id == "sms-b").expect("sms-b pending");
    assert_eq!(gap_draft.wallet_sms_discrepancy_minor, Some(-10_000));
    assert_eq!(gap_draft.wallet_sms_linked_wallet_id, None, "no link before first approval");

    // Settling the later message while an earlier one is pending is refused
    // whole: it would absorb the earlier op, then double-count on approval.
    let refused = companion::accept_intake_decision(
        &pool, tokens.as_ref(), &catalog, &data_dir, "sms-b", Some(decide("service", true)),
    ).await.expect_err("earlier pending blocks settlement");
    assert_eq!(refused.code(), "COMPANION_INTAKE_NOT_RECEIVABLE");

    // Approve in order. First: expected system 400k+100k=500k = SMS balance,
    // settlement zero, no adjust op. This also links the account to vf.
    companion::accept_intake_decision(
        &pool, tokens.as_ref(), &catalog, &data_dir, "sms-a", Some(decide("service", true)),
    ).await.expect("approve first");
    let inbox = companion::overview(&pool, tokens.as_ref()).await.expect("inbox after link");
    let linked = inbox.pending_intakes.iter().find(|d| d.id == "sms-b").expect("sms-b still pending");
    assert_eq!(linked.wallet_sms_linked_wallet_id.as_deref(), Some("vf"),
        "linked wallet is the review default");

    // Second: settlement recomputed at approval vs system expected
    // (500k + 100k = 600k) against SMS 590k -> -10k adjust.
    companion::accept_intake_decision(
        &pool, tokens.as_ref(), &catalog, &data_dir, "sms-b", Some(decide("service", true)),
    ).await.expect("approve second with settlement");

    // Provider-fee drift: out 50_000 with provider fee 500, SMS balance
    // 590_000-50_000-500. System op is -50_000 only, so settlement is -500.
    let third = wallet_sms_body_dir(
        &device_id, &secret, "sms-c", &"d".repeat(64), "VF-Cash:sim1",
        "out", 50_000, 500, 539_500, t0 + 120_000,
    );
    assert_eq!(signed_intake(&pool, &device_id, &secret, third, ip, "sms-nonce-c-padpad").await.status, 202);
    companion::accept_intake_decision(
        &pool, tokens.as_ref(), &catalog, &data_dir, "sms-c", Some(decide("service", true)),
    ).await.expect("approve third with provider fee drift");

    let adjusts: Vec<i64> = sqlx::query_scalar(
        "SELECT amount_minor FROM wallet_ops WHERE kind = 'adjust' ORDER BY created_at, rowid",
    ).fetch_all(&pool).await.expect("adjustments");
    assert_eq!(adjusts, vec![-10_000, -500]);
    // System wallet now equals the provider balance exactly.
    let system_balance: i64 = sqlx::query_scalar(
        "SELECT 400000 + COALESCE(SUM(CASE WHEN kind IN ('deposit','unload') THEN -amount_minor          WHEN kind IN ('withdraw','topup','adjust') THEN amount_minor ELSE 0 END),0)          FROM wallet_ops WHERE wallet_id = 'vf' AND voided_at IS NULL",
    ).fetch_one(&pool).await.expect("system balance");
    assert_eq!(system_balance, 539_500);
}

#[tokio::test]
async fn pending_handset_can_only_ask_status_until_owner_approves_link() {
    let (pool, tokens) = signed_in_manager().await;
    let status = companion::overview(&pool, tokens.as_ref()).await.expect("overview");
    let (device_id, secret) =
        pair_phone_pending(&pool, &status.pair_code, "موبايل مستني", "10.0.0.99").await;
    // Intake refused while pending.
    let body = serde_json::json!({
        "id": "pending-1", "kind": "product", "deviceName": "موبايل مستني",
        "createdAt": 1, "disposition": "serialized", "productName": "آيفون",
        "barcode": "6221234560011", "quantity": 1, "unitCostMinor": 1000,
        "imeis": ["356938035643809"], "photos": []
    }).to_string();
    let refused = signed_intake(&pool, &device_id, &secret, body, "10.0.0.99", "pending-nonce-1-pad").await;
    assert_eq!(refused.status, 403, "pending intake: {}", refused.body);
    assert!(refused.body.contains("pending owner approval"));
    // Status answers and says pending.
    let mut request = LanRequest {
        method: "POST".to_string(),
        path: "/api/companion/approval/status".to_string(),
        body: "{}".to_string(),
        peer_ip: "10.0.0.99".to_string(),
        device_id: device_id.clone(),
        ..Default::default()
    };
    companion::sign_lan_request(&secret, &mut request, now_ms(), "pending-status-1-pad");
    let answered = companion::handle_lan_request(&pool, &request).await;
    assert_eq!(answered.status, 200, "status: {}", answered.body);
    let value: serde_json::Value = serde_json::from_str(&answered.body).expect("json");
    assert_eq!(value["status"]["linkApproved"], false);
}
