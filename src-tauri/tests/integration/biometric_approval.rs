//! Biometric owner approval from a designated phone (`0070` + `0071`,
//! `ADR-062`), against real SQLite and the real LAN request handler.
//!
//! The claims under test:
//!
//! * designation needs a registered Keystore approver key **and** a fresh
//!   owner-PIN approval bound to that exact handset — without either it
//!   is refused, the PIN approval is spent once, and no biometric request
//!   can even be opened for the designation kind (a phone cannot
//!   designate itself);
//! * only a designated handset is shown a request or can answer one — a
//!   seller's paired phone can neither see, approve, reject nor kill it;
//! * an approval counts only with an ECDSA signature from the registered
//!   key over the canonical challenge. The attacker cases are the point
//!   of `0071`: calling decide directly with **no signature**, an
//!   **HMAC made from the device secret** (the old `0070` scheme), a
//!   **wrong key**, or a signature over a **different amount / request /
//!   device** all fail closed and leave the request pending;
//! * registering a different key clears the designation; the same key
//!   again is idempotent;
//! * expiry (75s), rejection (unsigned — the safe direction) and
//!   cancellation spend nothing; a PIN grant cancels the session's
//!   pending biometric request in the same transaction, so the phone
//!   cannot re-grant afterwards (later decide: 409);
//! * an approved request stamps the asking session bound to the exact
//!   operation (kind/target/amount), is spent once by the operation, and
//!   the audit trail names the method (`biometric` vs `pin`) and handset.
//!
//! The test's `SigningKey` stands in for the Android Keystore key: same
//! curve, same SPKI registration, same DER signatures. What it cannot
//! prove is Android refusing to sign without the finger — that half is
//! the Kotlin plugin (compiled by Android CI) and stays unproven on a
//! real handset until the owner tries it (ADR-062).

use std::sync::Arc;

use super::PASSWORD;
use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::identity::{
    approval_kind, ApprovalMethod, ApprovalOperation, DomainError, Role, Timestamp, UserId,
};
use mobile_shop_system_lib::services::companion::{self, LanRequest, LanResponse};
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{approval, auth, bootstrap, pin, session, users};
use p256::ecdsa::SigningKey;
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

/// A deterministic stand-in for a handset's Keystore approver key.
fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_slice(&[seed; 32]).expect("test scalar is a valid P-256 key")
}

fn public_key_b64(key: &SigningKey) -> String {
    use base64::Engine as _;
    // SPKI DER for EC P-256, exactly as Android Keystore's
    // `publicKey.encoded` returns it: the fixed AlgorithmIdentifier
    // prefix (id-ecPublicKey + prime256v1) and the uncompressed point.
    // (Encoding via the `pem` feature would pull a PEM stack into the
    // app for a test-only need; decoding is what production uses.)
    const SPKI_P256_PREFIX: [u8; 26] = [
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
        0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ];
    let point = key.verifying_key().to_encoded_point(false);
    let mut der = SPKI_P256_PREFIX.to_vec();
    der.extend_from_slice(point.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(der)
}

fn sign_b64(key: &SigningKey, challenge: &str) -> String {
    use base64::Engine as _;
    use p256::ecdsa::signature::Signer as _;
    let signature: p256::ecdsa::Signature = key.sign(challenge.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(signature.to_der().as_bytes())
}

/// One signed-envelope LAN call against a pool, from a nonce-derived peer
/// address so refused attempts in one test do not trip the per-IP rate
/// limit meant for real attackers.
async fn signed_on(
    pool: &SqlitePool,
    path: &str,
    body: String,
    phone: &(String, String),
    nonce: &str,
    at_ms: i64,
) -> LanResponse {
    let octet = nonce.bytes().fold(10u32, |acc, byte| acc + u32::from(byte)) % 200 + 10;
    let mut request = LanRequest {
        method: "POST".to_string(),
        path: path.to_string(),
        body,
        peer_ip: format!("192.168.2.{octet}"),
        device_id: phone.0.clone(),
        ..Default::default()
    };
    companion::sign_lan_request(&phone.1, &mut request, at_ms, nonce);
    companion::handle_lan_request_at(pool, &request, at_ms).await
}

/// Register a phone's approver key through the real signed route.
async fn register_key(
    pool: &SqlitePool,
    phone: &(String, String),
    key: &SigningKey,
    nonce: &str,
) -> LanResponse {
    let body = serde_json::json!({ "publicKey": public_key_b64(key) }).to_string();
    signed_on(
        pool,
        "/api/companion/approval/register-key",
        body,
        phone,
        nonce,
        now_ms(),
    )
    .await
}

/// Designate a handset the way the owner does: fresh PIN approval bound
/// to this device, then the settings switch.
async fn designate(shop: &Shop, device_id: &str) {
    approval::approve_with_owner_pin(
        &shop.pool,
        shop.tokens.as_ref(),
        shop.owner,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::DEVICE_APPROVER_DESIGNATE).with_target(device_id),
    )
    .await
    .expect("PIN approval for the designation");
    companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), device_id, true)
        .await
        .expect("owner designates the handset");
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

/// Pair a phone through the real hello exchange and approve its link the
/// way the owner does (`0076`): fresh PIN approval bound to this handset,
/// spent by the approval. Until that runs the handset is pending and its
/// signed requests — key registration included — are refused, so a paired
/// phone in these tests is an approved one. Returns (device_id, secret).
async fn pair_phone(shop: &Shop, name: &str, peer_ip: &str) -> (String, String) {
    let (device_id, secret) = pair_phone_pending(shop, name, peer_ip).await;
    approval::approve_with_owner_pin(
        &shop.pool,
        shop.tokens.as_ref(),
        shop.owner,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::DEVICE_LINK_APPROVE).with_target(&device_id),
    )
    .await
    .expect("PIN approval for the link");
    companion::approve_device_link(&shop.pool, shop.tokens.as_ref(), &device_id)
        .await
        .expect("owner approves the handset link");
    (device_id, secret)
}

/// Pair only, through the real hello exchange: the handset stays pending
/// owner approval (`0076`). Returns (device_id, secret).
async fn pair_phone_pending(shop: &Shop, name: &str, peer_ip: &str) -> (String, String) {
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
    owner_key: SigningKey,
    seller_key: SigningKey,
}

async fn stage() -> Stage {
    let shop = shop().await;
    let owner_phone = pair_phone(&shop, "موبايل بيتر", "192.168.1.60").await;
    let seller_phone = pair_phone(&shop, "موبايل يوسف", "192.168.1.61").await;
    let owner_key = signing_key(7);
    let seller_key = signing_key(9);
    // Both phones register their approver keys; only the owner's is
    // designated (with the PIN), so the seller's key existing proves
    // registration alone grants nothing.
    let registered = register_key(&shop.pool, &owner_phone, &owner_key, "register-owner-00001").await;
    assert_eq!(registered.status, 200, "register owner key: {}", registered.body);
    let registered =
        register_key(&shop.pool, &seller_phone, &seller_key, "register-seller-0001").await;
    assert_eq!(registered.status, 200, "register seller key: {}", registered.body);
    designate(&shop, &owner_phone.0).await;
    auth::login(&shop.pool, shop.tokens.as_ref(), shop.seller, SELLER_PASSWORD)
        .await
        .expect("seller signs in at the till");
    Stage {
        shop,
        owner_phone,
        seller_phone,
        owner_key,
        seller_key,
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
    signed_on(&stage.shop.pool, path, body, phone, nonce, at_ms).await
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

/// A decide body signed the way the phone signs it: ECDSA from the
/// Keystore key over the canonical challenge. `None` sends no signature
/// at all — the rejection shape, and the direct-call attacker shape.
fn decide_body(
    key: Option<&SigningKey>,
    device_id: &str,
    request_id: &str,
    decision: &str,
    operation_hash: &str,
) -> String {
    let signature = key.map(|key| {
        sign_b64(
            key,
            &companion::biometric_approval_challenge(
                request_id,
                decision,
                operation_hash,
                device_id,
            ),
        )
    });
    serde_json::json!({
        "requestId": request_id,
        "decision": decision,
        "operationHash": operation_hash,
        "biometricSignature": signature,
    })
    .to_string()
}

fn owner_decide_body(stage: &Stage, request_id: &str, decision: &str, hash: &str) -> String {
    decide_body(
        Some(&stage.owner_key),
        &stage.owner_phone.0,
        request_id,
        decision,
        hash,
    )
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
    let body = owner_decide_body(&stage, &request_id, "approved", &hash);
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
        let body = decide_body(Some(&stage.seller_key), &stage.seller_phone.0, &request_id, decision, &hash);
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
    let body = owner_decide_body(&stage, &request_id, "approved", &hash);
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
    let body = owner_decide_body(&stage, &request_id, "approved", &hash);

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
    let body = owner_decide_body(&stage, &request_id, "approved", &hash);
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
    let body = owner_decide_body(&stage, &request_id, "approved", &tampered_hash);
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

    // The right hash and challenge, signed with the wrong key,
    // presented as the owner's device: the signature does not verify.
    let body = decide_body(Some(&stage.seller_key), &stage.owner_phone.0, &request_id, "approved", &hash);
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
    let body = owner_decide_body(&stage, &request_id, "approved", &hash);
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
    let body = decide_body(None, &stage.owner_phone.0, &request_id, "rejected", &hash);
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
    let body = owner_decide_body(&stage, &request_id, "approved", &hash);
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
    let owner_key = signing_key(7);
    let registered = register_key(&shop.pool, &owner_phone, &owner_key, "register-designate-1").await;
    assert_eq!(registered.status, 200, "register: {}", registered.body);
    designate(&shop, &owner_phone.0).await;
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
            .all(|device| {
                !device.approval_enabled
                    && device.approver_name.is_none()
                    && device.approver_key_fingerprint.is_none()
            }),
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
    // Link approval (`0076`) itself spends a PIN approval, which this
    // manager has not set — so the approved link is stamped as test setup
    // (as in companion.rs) to isolate the designation guard under test: a
    // registered key alone must not designate without a PIN fallback.
    let phone = pair_phone_pending(&shop, "موبايل بيتر", "192.168.1.63").await;
    sqlx::query("UPDATE companion_devices SET link_approved_at = paired_at WHERE id = ?1")
        .bind(&phone.0)
        .execute(&shop.pool)
        .await
        .expect("approve link in test setup");
    let registered = register_key(&shop.pool, &phone, &signing_key(7), "register-nopin-00001").await;
    assert_eq!(registered.status, 200, "register: {}", registered.body);
    assert_eq!(
        companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &phone.0, true)
            .await
            .map_err(|error: DomainError| error.code()),
        Err("PIN_NOT_SET"),
        "the PIN fallback must exist before the phone may approve"
    );
}

#[tokio::test]
async fn designation_requires_key_and_fresh_pin_approval_spent_once() {
    let shop = shop().await;
    let phone = pair_phone(&shop, "موبايل بيتر", "192.168.1.64").await;
    let key = signing_key(7);

    // No registered key yet: designation refused even before the PIN.
    assert_eq!(
        companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &phone.0, true)
            .await
            .map_err(|error: DomainError| error.code()),
        Err("PERMISSION_DENIED"),
        "keyless handset cannot be designated"
    );

    // A key that is not EC P-256 SPKI registers nothing.
    let bad = signed_on(
        &shop.pool,
        "/api/companion/approval/register-key",
        serde_json::json!({ "publicKey": "bm90LWEtcC0yNTYta2V5" }).to_string(),
        &phone,
        "register-bad-key-001",
        now_ms(),
    )
    .await;
    assert_eq!(bad.status, 400, "bad key: {}", bad.body);

    let registered = register_key(&shop.pool, &phone, &key, "register-designate-2").await;
    assert_eq!(registered.status, 200, "register: {}", registered.body);
    let value: serde_json::Value = serde_json::from_str(&registered.body).expect("register json");
    assert_eq!(
        value["fingerprint"].as_str(),
        companion::approver_key_fingerprint(&public_key_b64(&key)).as_deref(),
        "the fingerprint the owner eyeballs is the stored key's"
    );
    assert_eq!(value["designationCleared"], false);

    // Registered key, but no PIN approval: refused, and the answer is
    // the one the prompt acts on.
    assert_eq!(
        companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &phone.0, true)
            .await
            .map_err(|error: DomainError| error.code()),
        Err("OWNER_APPROVAL_REQUIRED"),
        "designation without the PIN approval is refused"
    );

    // A PIN approval bound to a different handset does not designate this one.
    approval::approve_with_owner_pin(
        &shop.pool,
        shop.tokens.as_ref(),
        shop.owner,
        OWNER_PIN,
        ApprovalOperation::new(approval_kind::DEVICE_APPROVER_DESIGNATE)
            .with_target("some-other-device"),
    )
    .await
    .expect("PIN approval for another device");
    assert_eq!(
        companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &phone.0, true)
            .await
            .map_err(|error: DomainError| error.code()),
        Err("OWNER_APPROVAL_REQUIRED"),
        "approval for another handset spends nowhere here"
    );

    // The exact approval designates — and is spent: disabling and
    // re-enabling needs a fresh PIN entry.
    designate(&shop, &phone.0).await;
    companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &phone.0, false)
        .await
        .expect("unmarking needs no approval");
    assert_eq!(
        companion::set_device_approver(&shop.pool, shop.tokens.as_ref(), &phone.0, true)
            .await
            .map_err(|error: DomainError| error.code()),
        Err("OWNER_APPROVAL_REQUIRED"),
        "the spent PIN approval cannot designate twice"
    );

    // No biometric request can be opened for designating: a phone can
    // never designate itself.
    assert_eq!(
        companion::request_biometric_approval(
            &shop.pool,
            shop.tokens.as_ref(),
            ApprovalOperation::new(approval_kind::DEVICE_APPROVER_DESIGNATE)
                .with_target(&phone.0),
        )
        .await
        .map_err(|error: DomainError| error.code()),
        Err("PERMISSION_DENIED"),
        "designation is PIN-only by construction"
    );
}

/// An HMAC over the challenge keyed from the device secret — exactly
/// what app code could produce under the old `0070` scheme, and what a
/// direct JS→Rust call could still ask for if any signing path remained.
fn hmac_style_signature(secret: &str, challenge: &str) -> String {
    use base64::Engine as _;
    use sha2::{Digest as _, Sha256};
    let key: [u8; 32] = Sha256::digest(secret.as_bytes()).into();
    let mut inner_pad = [0x36u8; 64];
    let mut outer_pad = [0x5cu8; 64];
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(challenge.as_bytes());
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_hash);
    base64::engine::general_purpose::STANDARD.encode(outer.finalize())
}

#[tokio::test]
async fn attacker_without_the_biometric_signature_cannot_approve() {
    let stage = stage().await;
    let (request_id, _expires) = open_request(&stage).await;
    let hash = poll_hash(&stage).await;
    let challenge = companion::biometric_approval_challenge(
        &request_id,
        "approved",
        &hash,
        &stage.owner_phone.0,
    );
    let attacker_key = signing_key(42);
    let other_amount_hash = companion::approval_operation_hash(
        "attacker-nonce-000000000000000000",
        &ApprovalOperation::new(approval_kind::OWNER_DRAW).with_amount(1),
    );

    // Every forgery an attacker with the unlocked phone, the device
    // secret, or another key could present. Each is refused and the
    // request stays pending.
    let forgeries: Vec<(&str, Option<String>)> = vec![
        // Direct decide call, no signature at all (the P0).
        ("no-signature", None),
        // HMAC from the device secret over the exact challenge (`0070`).
        (
            "hmac-secret",
            Some(hmac_style_signature(&stage.owner_phone.1, &challenge)),
        ),
        // A real ECDSA signature, from a key that was never registered.
        ("wrong-key", Some(sign_b64(&attacker_key, &challenge))),
        // The registered key, signing a different amount's hash.
        (
            "other-amount",
            Some(sign_b64(
                &stage.owner_key,
                &companion::biometric_approval_challenge(
                    &request_id,
                    "approved",
                    &other_amount_hash,
                    &stage.owner_phone.0,
                ),
            )),
        ),
        // The registered key, signing a different request.
        (
            "other-request",
            Some(sign_b64(
                &stage.owner_key,
                &companion::biometric_approval_challenge(
                    "some-other-request",
                    "approved",
                    &hash,
                    &stage.owner_phone.0,
                ),
            )),
        ),
        // The registered key, signing as a different device.
        (
            "other-device",
            Some(sign_b64(
                &stage.owner_key,
                &companion::biometric_approval_challenge(
                    &request_id,
                    "approved",
                    &hash,
                    &stage.seller_phone.0,
                ),
            )),
        ),
        // Garbage that is not even DER.
        ("garbage", Some("AAAA".to_string())),
    ];
    for (label, signature) in forgeries {
        let body = serde_json::json!({
            "requestId": request_id,
            "decision": "approved",
            "operationHash": hash,
            "biometricSignature": signature,
        })
        .to_string();
        let attempt = signed(
            &stage,
            "/api/companion/approval/decide",
            body,
            &stage.owner_phone,
            &format!("decide-attacker-{label}"),
            now_ms(),
        )
        .await;
        assert_eq!(attempt.status, 401, "{label}: {}", attempt.body);
        let status = companion::biometric_approval_status(
            &stage.shop.pool,
            stage.shop.tokens.as_ref(),
            &request_id,
        )
        .await
        .expect("status");
        assert_eq!(status.status, "pending", "{label} left the request pending");
    }

    // Nothing was stamped, and the real finger still answers.
    let current = session::resolve(&stage.shop.pool, stage.shop.tokens.as_ref())
        .await
        .expect("session");
    assert!(current.owner_approval().is_none(), "no forgery stamped");
    let body = owner_decide_body(&stage, &request_id, "approved", &hash);
    let decided = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-attacker-real1",
        now_ms(),
    )
    .await;
    assert_eq!(decided.status, 200, "real decision: {}", decided.body);
}

#[tokio::test]
async fn key_change_clears_designation_same_key_is_idempotent() {
    let stage = stage().await;

    // Same key again: idempotent, designation stands.
    let again = register_key(
        &stage.shop.pool,
        &stage.owner_phone,
        &stage.owner_key,
        "register-same-key-01",
    )
    .await;
    assert_eq!(again.status, 200, "same key: {}", again.body);
    let value: serde_json::Value = serde_json::from_str(&again.body).expect("json");
    assert_eq!(value["designationCleared"], false);
    let (request_id, _expires) = open_request(&stage).await;
    companion::cancel_biometric_approval(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        &request_id,
    )
    .await
    .expect("cancel the probe request");

    // A different key (new enrollment invalidated the old one): the
    // designation is cleared in the same step, requests stop being
    // offered, and the old key's signature is worthless.
    let new_key = signing_key(11);
    let changed = register_key(
        &stage.shop.pool,
        &stage.owner_phone,
        &new_key,
        "register-new-key-001",
    )
    .await;
    assert_eq!(changed.status, 200, "new key: {}", changed.body);
    let value: serde_json::Value = serde_json::from_str(&changed.body).expect("json");
    assert_eq!(value["designationCleared"], true);
    let opened = companion::request_biometric_approval(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        operation(),
    )
    .await
    .expect("no approver is not an error");
    assert!(!opened.available, "designation cleared: PIN only again");

    // The owner sees the new fingerprint and no designation.
    auth::login(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        stage.shop.owner,
        PASSWORD,
    )
    .await
    .expect("owner signs in");
    let view = companion::overview(&stage.shop.pool, stage.shop.tokens.as_ref())
        .await
        .expect("owner overview");
    let device = view
        .paired_devices
        .iter()
        .find(|device| device.id == stage.owner_phone.0)
        .expect("owner phone listed");
    assert!(!device.approval_enabled);
    assert_eq!(
        device.approver_key_fingerprint.as_deref(),
        companion::approver_key_fingerprint(&public_key_b64(&new_key)).as_deref()
    );
}

#[tokio::test]
async fn pin_grant_cancels_pending_biometric_request() {
    let stage = stage().await;
    let (request_id, _expires) = open_request(&stage).await;
    let hash = poll_hash(&stage).await;

    // The owner types the PIN instead: the grant and the cancellation
    // commit together.
    approval::approve_with_owner_pin(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        stage.shop.owner,
        OWNER_PIN,
        operation(),
    )
    .await
    .expect("PIN approval");
    let status = companion::biometric_approval_status(
        &stage.shop.pool,
        stage.shop.tokens.as_ref(),
        &request_id,
    )
    .await
    .expect("status");
    assert_eq!(status.status, "cancelled", "PIN grant cancelled the request");

    // The phone answering late — even with a perfect signature — finds
    // nothing to grant: no second approval behind the PIN's back.
    let body = owner_decide_body(&stage, &request_id, "approved", &hash);
    let late = signed(
        &stage,
        "/api/companion/approval/decide",
        body,
        &stage.owner_phone,
        "decide-after-pin-001",
        now_ms(),
    )
    .await;
    assert_eq!(late.status, 409, "late biometric decide: {}", late.body);
    let current = session::resolve(&stage.shop.pool, stage.shop.tokens.as_ref())
        .await
        .expect("session");
    assert_eq!(
        current.owner_approval().expect("PIN stamp stands").method(),
        ApprovalMethod::Pin
    );
}
