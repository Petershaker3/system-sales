//! Biometric owner approval from a designated phone (`0070`, `ADR-062`),
//! against real SQLite and the real LAN request handler.
//!
//! The claims under test:
//!
//! * only a handset the owner marked as an approver (manager account, PIN
//!   held, credential from a pairing QR) is shown a request or can answer
//!   one — a seller's paired phone can neither see, approve, reject nor
//!   kill it;
//! * the decision is signed over request id + decision + operation hash,
//!   inside the signed-request envelope: replay, a tampered amount/hash
//!   and a wrong-secret signature all fail closed and leave the request
//!   pending for the owner's phone;
//! * expiry (75s), rejection and cancellation spend nothing, and the PIN
//!   approval remains as the permanent fallback in every one of those
//!   states, including when no approver phone exists at all;
//! * an approved request stamps the asking session bound to the exact
//!   operation (kind/target/amount), is spent once by the operation, and
//!   the audit trail names the method (`biometric` vs `pin`) and handset.
//!
//! The native BiometricPrompt itself cannot run here: that half is proven
//! by the Android CI build compiling the Kotlin plugin, and stays
//! unproven on a real handset until the owner tries it (ADR-062).

use std::sync::Arc;

use super::PASSWORD;
use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::identity::{
    approval_kind, ApprovalMethod, ApprovalOperation, DomainError, Role, Timestamp, UserId,
};
use mobile_shop_system_lib::services::companion::{self, LanRequest, LanResponse};
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session, users};
use sqlx::SqlitePool;

const OWNER_PIN: &str = "246810";
const SELLER_PASSWORD: &str = "seller-pass-1";

struct Shop {
    pool: SqlitePool,
    tokens: Arc<InMemoryTokenStore>,
    owner: UserId,
    seller: UserId,
}

fn now_ms() -> i64 {
    Timestamp::now().as_millis()
}

/// Owner signed in with a PIN; a seller account exists but is not signed in.
async fn shop() -> Shop {
    let pool = db::open_in_memory().await.expect("in-memory database");
    let tokens = Arc::new(InMemoryTokenStore::new());
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");
    auth::login(&pool, tokens.as_ref(), created.user_id, PASSWORD)
        .await
        .expect("owner signs in");
    let current = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("session");
    pin::set_own_pin(&pool, &current, None, OWNER_PIN)
        .await
        .expect("owner sets a PIN");
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("owner re-authenticates");
    let owner_session = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("owner session");
    let seller = users::create_user(
        &pool,
        &owner_session,
        "Youssef",
        "youssef",
        Role::Sales,
        SELLER_PASSWORD,
    )
    .await
    .expect("seller account");
    Shop {
        pool,
        tokens,
        owner: created.user_id,
        seller,
    }
}

/// Pair a phone through the real hello exchange; returns (device_id, secret).
async fn pair_phone(shop: &Shop, name: &str, peer_ip: &str) -> (String, String) {
    let status = companion::overview(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("overview mints a pairing window");
    let timestamp_ms = now_ms();
    let nonce = format!("pair-nonce-{peer_ip}-{name}-padpad");
    let proof = companion::pairing_proof(&status.pair_code, name, "Pixel", timestamp_ms, &nonce);
    let body = serde_json::json!({
        "name": name,
        "model": "Pixel",
        "timestampMs": timestamp_ms,
        "nonce": nonce,
        "proof": proof,
    })
    .to_string();
    let response = companion::handle_lan_request(
        &shop.pool,
        &LanRequest {
            method: "POST".to_string(),
            path: "/api/companion/hello".to_string(),
            body,
            peer_ip: peer_ip.to_string(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(response.status, 200, "pairing: {}", response.body);
    let value: serde_json::Value = serde_json::from_str(&response.body).expect("pairing json");
    let secret = companion::unwrap_device_secret(
        &status.pair_code,
        value["wrapNonce"].as_str().expect("wrapNonce"),
        value["wrappedSecret"].as_str().expect("wrappedSecret"),
    )
    .expect("phone unwraps its secret");
    (
        value["deviceId"].as_str().expect("deviceId").to_string(),
        secret,
    )
}

/// Owner phone designated, seller phone paired but not designated, and the
/// seller signed in at the till asking for approval.
struct Stage {
    shop: Shop,
    owner_phone: (String, String),
    seller_phone: (String, String),
}

async fn stage() -> Stage {
    let shop = shop().await;
    let owner_phone = pair_phone(&shop, "موبايل بيتر", "192.168.1.60").await;
    let seller_phone = pair_phone(&shop, "موبايل يوسف", "192.168.1.61").await;
    companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &owner_phone.0, true)
        .await
        .expect("owner designates his phone");
    auth::login(&shop.pool, shop.tokens.as_ref(), shop.seller, SELLER_PASSWORD)
        .await
        .expect("seller signs in at the till");
    Stage {
        shop,
        owner_phone,
        seller_phone,
    }
}

fn operation() -> ApprovalOperation {
    ApprovalOperation::new(approval_kind::OWNER_DRAW).with_amount(50_000)
}

async fn open_request(stage: &Stage) -> (String, i64) {
    let opened =
        companion::request_biometric_approval(&stage.shop.pool, stage.shop.tokens.as_ref(), operation())
            .await
            .expect("request opens");
    assert!(opened.available, "designated approver exists");
    assert_eq!(opened.device_names, vec!["موبايل بيتر".to_string()]);
    (
        opened.request_id.expect("request id"),
        opened.expires_at.expect("expiry"),
    )
}

async fn signed(
    stage: &Stage,
    path: &str,
    body: String,
    phone: &(String, String),
    nonce: &str,
    at_ms: i64,
) -> LanResponse {
    let mut request = LanRequest {
        method: "POST".to_string(),
        path: path.to_string(),
        body,
        peer_ip: "192.168.1.60".to_string(),
        device_id: phone.0.clone(),
        ..Default::default()
    };
    companion::sign_lan_request(&phone.1, &mut request, at_ms, nonce);
    companion::handle_lan_request_at(&stage.shop.pool, &request, at_ms).await
}

async fn poll(stage: &Stage, phone: &(String, String), nonce: &str) -> LanResponse {
    signed(
        stage,
        "/api/companion/approval/poll",
        "{}".to_string(),
        phone,
        nonce,
        now_ms(),
    )
    .await
}

fn decide_body(
    secret: &str,
    request_id: &str,
    decision: &str,
    operation_hash: &str,
) -> String {
    serde_json::json!({
        "requestId": request_id,
        "decision": decision,
        "operationHash": operation_hash,
        "decisionSignature": companion::biometric_decision_signature(
            secret, request_id, decision, operation_hash,
        ),
    })
    .to_string()
}

async fn poll_hash(stage: &Stage) -> String {
    let response = poll(stage, &stage.owner_phone, "poll-nonce-owner-0001").await;
    assert_eq!(response.status, 200, "poll: {}", response.body);
    let value: serde_json::Value = serde_json::from_str(&response.body).expect("poll json");
    let request = &value["request"];
    assert_eq!(request["description"], "سحب المالك من الدرج");
    assert_eq!(request["amountMinor"], 50_000);
    request["operationHash"]
        .as_str()
        .expect("operation hash")
        .to_string()
}

async fn audit_detail(pool: &SqlitePool, event: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE event_type = ?1 ORDER BY occurred_at DESC, rowid DESC LIMIT 1",
    )
    .bind(event)
    .fetch_optional(pool)
    .await
    .expect("audit query")
    .flatten()
}

#[tokio::test]
async fn designated_phone_approves_and_the_approval_spends_once() {
    let stage = stage().await;
    let (request_id, _expires) = open_request(&stage).await;

    // The seller's paired phone is shown nothing.
    let seller_poll = poll(&stage, &stage.seller_phone, "poll-nonce-seller-001").await;
    assert_eq!(seller_poll.status, 200);
    assert!(
        seller_poll.body.contains("\"request\":null"),
        "seller learns nothing: {}",
        seller_poll.body
    );

    let hash = poll_hash(&stage).await;
    let body = decide_body(&stage.owner_phone.1, &request_id, "approved", &hash);
    let decided = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-owner-01",
        now_ms(),
    )
    .await;
    assert_eq!(decided.status, 200, "decide: {}", decided.body);

    let status = companion::biometric_approval_status(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        &request_id,
    )
    .await
    .expect("status");
    assert_eq!(status.status, "approved");
    assert_eq!(status.device_name.as_deref(), Some("موبايل بيتر"));

    // The asking (seller) session holds the approval, bound to the exact
    // operation, method and handset named.
    let current = session::resolve(&stage.shop.pool, stage.shop.tokens.as_ref())
        .await
        .expect("session");
    let held = current.owner_approval().expect("approval stamped");
    assert_eq!(held.approved_by(), stage.shop.owner);
    assert_eq!(held.method(), ApprovalMethod::Biometric);
    assert_eq!(held.device_name(), Some("موبايل بيتر"));
    assert!(held.operation().expect("bound").matches(&operation()));

    // A different amount cannot spend it.
    let other = ApprovalOperation::new(approval_kind::OWNER_DRAW).with_amount(60_000);
    assert_eq!(
        current
            .require_sensitivity_for(&other, Timestamp::now())
            .map_err(|error| error.code()),
        Err("OWNER_APPROVAL_REQUIRED")
    );

    // The exact operation spends it once; the second spend finds nothing.
    let spendable = current
        .require_sensitivity_for(&operation(), Timestamp::now())
        .expect("fresh and bound");
    let mut tx = stage.shop.pool.begin().await.expect("tx");
    let approver = approval::consume_in_tx(&mut tx, &current, spendable.clone())
        .await
        .expect("first spend");
    assert_eq!(approver, Some(stage.shop.owner));
    assert_eq!(
        approval::consume_in_tx(&mut tx, &current, spendable)
            .await
            .map_err(|error| error.code()),
        Err("OWNER_APPROVAL_REQUIRED"),
        "one approval, one operation"
    );
    tx.commit().await.expect("commit");

    let detail = audit_detail(&stage.shop.pool, "owner_approval_granted")
        .await
        .expect("grant audited");
    assert!(detail.contains("\"method\":\"biometric\""), "{detail}");
    assert!(detail.contains("موبايل بيتر"), "{detail}");
}

#[tokio::test]
async fn seller_phone_cannot_approve_reject_or_kill_the_request() {
    let stage = stage().await;
    let (request_id, _expires) = open_request(&stage).await;
    let hash = poll_hash(&stage).await;

    for decision in ["approved", "rejected"] {
        let body = decide_body(&stage.seller_phone.1, &request_id, decision, &hash);
        let attempt = signed(
            &stage,
            "/api/companion/approval/decide",
            body,
            &stage.seller_phone,
            &format!("decide-nonce-seller-{decision}"),
            now_ms(),
        )
        .await;
        assert_eq!(attempt.status, 403, "{decision} by seller: {}", attempt.body);
    }

    // Still pending, and the owner's phone can still answer it.
    let status = companion::biometric_approval_status(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        &request_id,
    )
    .await
    .expect("status");
    assert_eq!(status.status, "pending");
    let body = decide_body(&stage.owner_phone.1, &request_id, "approved", &hash);
    let decided = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-owner-02",
        now_ms(),
    )
    .await;
    assert_eq!(decided.status, 200, "owner still decides: {}", decided.body);
}

#[tokio::test]
async fn replayed_decision_is_refused_by_both_layers() {
    let stage = stage().await;
    let (request_id, _expires) = open_request(&stage).await;
    let hash = poll_hash(&stage).await;
    let body = decide_body(&stage.owner_phone.1, &request_id, "approved", &hash);

    let first = signed(
        &stage,
        "/api/companion/approval/decide",
        body.clone(),
        &stage.owner_phone,
        "decide-nonce-replay-1",
        now_ms(),
    )
    .await;
    assert_eq!(first.status, 200, "first: {}", first.body);

    // The captured request byte-for-byte: the envelope nonce is spent.
    let replay = signed(
        &stage,
        "/api/companion/approval/decide",
        body.clone(),
        &stage.owner_phone,
        "decide-nonce-replay-1",
        now_ms(),
    )
    .await;
    assert_eq!(replay.status, 401, "envelope replay: {}", replay.body);

    // The same decision under a fresh envelope: the request is consumed.
    let again = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-replay-2",
        now_ms(),
    )
    .await;
    assert_eq!(again.status, 409, "consumed request: {}", again.body);
}

#[tokio::test]
async fn expired_request_decides_nothing_and_pin_still_works() {
    let stage = stage().await;
    let (request_id, expires_at) = open_request(&stage).await;
    let hash = poll_hash(&stage).await;
    let body = decide_body(&stage.owner_phone.1, &request_id, "approved", &hash);
    let late = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-expired1",
        expires_at + 1_000,
    )
    .await;
    assert_eq!(late.status, 410, "expired: {}", late.body);

    let current = session::resolve(&stage.shop.pool, stage.shop.tokens.as_ref())
        .await
        .expect("session");
    assert!(current.owner_approval().is_none(), "nothing was stamped");

    // The PIN fallback never depended on the phone.
    approval::approve_with_owner_pin(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        stage.shop.owner,
        OWNER_PIN,
        operation(),
    )
    .await
    .expect("PIN approval after expiry");
    let current = session::resolve(&stage.shop.pool, stage.shop.tokens.as_ref())
        .await
        .expect("session");
    assert_eq!(
        current.owner_approval().expect("stamped").method(),
        ApprovalMethod::Pin
    );
    let detail = audit_detail(&stage.shop.pool, "owner_approval_granted")
        .await
        .expect("grant audited");
    assert!(detail.contains("\"method\":\"pin\""), "{detail}");
}

#[tokio::test]
async fn tampered_amount_hash_and_wrong_signature_fail_closed() {
    let stage = stage().await;
    let (request_id, _expires) = open_request(&stage).await;
    let hash = poll_hash(&stage).await;

    // A decision signed over a different operation (another amount): the
    // hash does not match the stored request.
    let tampered_hash = companion::approval_operation_hash(
        "attacker-nonce-000000000000000000",
        &ApprovalOperation::new(approval_kind::OWNER_DRAW).with_amount(1),
    );
    let body = decide_body(&stage.owner_phone.1, &request_id, "approved", &tampered_hash);
    let attempt = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-tamper-1",
        now_ms(),
    )
    .await;
    assert_eq!(attempt.status, 403, "tampered hash: {}", attempt.body);

    // The right hash, signed with the wrong secret, presented as the
    // owner's device: the inner signature does not verify.
    let body = decide_body(&stage.seller_phone.1, &request_id, "approved", &hash);
    let attempt = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-tamper-2",
        now_ms(),
    )
    .await;
    assert_eq!(attempt.status, 401, "wrong signature: {}", attempt.body);

    // Both refusals left the request pending for the real decision.
    let body = decide_body(&stage.owner_phone.1, &request_id, "approved", &hash);
    let decided = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-tamper-3",
        now_ms(),
    )
    .await;
    assert_eq!(decided.status, 200, "real decision: {}", decided.body);
}

#[tokio::test]
async fn rejection_spends_nothing_and_is_audited() {
    let stage = stage().await;
    let (request_id, _expires) = open_request(&stage).await;
    let hash = poll_hash(&stage).await;
    let body = decide_body(&stage.owner_phone.1, &request_id, "rejected", &hash);
    let decided = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-reject-1",
        now_ms(),
    )
    .await;
    assert_eq!(decided.status, 200, "reject: {}", decided.body);

    let status = companion::biometric_approval_status(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        &request_id,
    )
    .await
    .expect("status");
    assert_eq!(status.status, "rejected");
    let current = session::resolve(&stage.shop.pool, stage.shop.tokens.as_ref())
        .await
        .expect("session");
    assert!(current.owner_approval().is_none());
    let detail = audit_detail(&stage.shop.pool, "owner_approval_failed")
        .await
        .expect("rejection audited");
    assert!(detail.contains("biometric_rejected"), "{detail}");
    assert!(detail.contains("\"method\":\"biometric\""), "{detail}");
}

#[tokio::test]
async fn cancelled_request_cannot_be_decided() {
    let stage = stage().await;
    let (request_id, _expires) = open_request(&stage).await;
    let hash = poll_hash(&stage).await;
    companion::cancel_biometric_approval(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        &request_id,
    )
    .await
    .expect("operator cancels (chose the PIN)");
    let body = decide_body(&stage.owner_phone.1, &request_id, "approved", &hash);
    let attempt = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-nonce-cancel-1",
        now_ms(),
    )
    .await;
    assert_eq!(attempt.status, 409, "cancelled: {}", attempt.body);
}

#[tokio::test]
async fn no_approver_phone_means_pin_only_not_an_error() {
    let shop = shop().await;
    let opened =
        companion::request_biometric_approval(&shop.pool, shop.tokens.as_ref(), operation())
            .await
            .expect("no approver is not an error");
    assert!(!opened.available);
    assert!(opened.request_id.is_none());
    approval::approve_with_owner_pin(
        &shop.pool,
        shop.tokens.as_ref(),
        shop.owner,
        OWNER_PIN,
        operation(),
    )
    .await
    .expect("PIN stands alone");
}

#[tokio::test]
async fn designation_needs_a_manager_a_pin_and_a_credential() {
    let shop = shop().await;
    let owner_phone = pair_phone(&shop, "موبايل بيتر", "192.168.1.62").await;

    // A hand-typed label holds no credential and cannot be designated.
    let status = companion::pair_device(&shop.pool, shop.tokens.as_ref(), "موبايل مكتوب", "يدوي")
        .await
        .expect("hand-typed label");
    let label = status
        .paired_devices
        .iter()
        .find(|device| device.name == "موبايل مكتوب")
        .expect("label listed");
    assert!(!label.has_credential);
    assert_eq!(
        companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &label.id, true)
            .await
            .map_err(|error: DomainError| error.code()),
        Err("PERMISSION_DENIED")
    );

    // A seller session cannot designate anybody.
    auth::login(&shop.pool, shop.tokens.as_ref(), shop.seller, SELLER_PASSWORD)
        .await
        .expect("seller signs in");
    assert!(
        companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &owner_phone.0, true)
            .await
            .is_err(),
        "seller designation refused"
    );

    // The seller's overview masks the designation entirely.
    auth::login(&shop.pool, shop.tokens.as_ref(), shop.owner, PASSWORD)
        .await
        .expect("owner signs back in");
    companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &owner_phone.0, true)
        .await
        .expect("owner designates");
    auth::login(&shop.pool, shop.tokens.as_ref(), shop.seller, SELLER_PASSWORD)
        .await
        .expect("seller signs in");
    let seller_view = companion::overview(&shop.pool, shop.tokens.as_ref())
        .await
        .expect("seller overview");
    assert!(
        seller_view
            .paired_devices
            .iter()
            .all(|device| !device.approval_enabled && device.approver_name.is_none()),
        "designation masked for sellers"
    );
}

#[tokio::test]
async fn manager_without_a_pin_cannot_designate_an_approver() {
    let pool = db::open_in_memory().await.expect("in-memory database");
    let tokens = Arc::new(InMemoryTokenStore::new());
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");
    auth::login(&pool, tokens.as_ref(), created.user_id, PASSWORD)
        .await
        .expect("owner signs in");
    let shop = Shop {
        pool,
        tokens,
        owner: created.user_id,
        seller: created.user_id,
    };
    let phone = pair_phone(&shop, "موبايل بيتر", "192.168.1.63").await;
    assert_eq!(
        companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &phone.0, true)
            .await
            .map_err(|error: DomainError| error.code()),
        Err("PIN_NOT_SET"),
        "the PIN fallback must exist before the phone may approve"
    );
}
