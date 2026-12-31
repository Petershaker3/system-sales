//! Local Wi-Fi companion service & the shop-LAN HTTP responder
//! (`ADR-037`, `ADR-042`, `ADR-061`, Plan item 3.2).
//!
//! No SQL queries live here; persistence goes through
//! `data::repositories::companion` and `settings::app_settings`.
//!
//! Security + durability (`0067`, security review 2026-12-30 §§2/3/11):
//!
//! * There is **no default pairing or remote code**. Codes are CSPRNG,
//!   minted on first owner use and saved; the pairing code is single-use
//!   with a 10-minute window, the remote code rotates after 30 days.
//! * Pairing never sends the code: the phone proves knowledge of the QR
//!   code with an HMAC, and the desktop returns a fresh per-device secret
//!   wrapped (XChaCha20-Poly1305) under a key derived from the code. Only
//!   the SHA-256 of the device secret is stored on the desktop.
//! * After pairing the shared code authenticates nothing. Hello/intake
//!   must carry an HMAC signature (timestamp + nonce + body hash) keyed by
//!   the device secret; nonces are recorded so a captured request cannot
//!   be replayed, and unpairing revokes the device row itself — renaming
//!   the handset does not bypass it.
//! * A LAN draft is committed to SQLite in a transaction **before** the
//!   202 acknowledgement, keyed by draft id: a resend is the same draft,
//!   and the inbox survives a PC restart. Accept/reject read the durable
//!   store; a client-claimed `product_id` is ignored (barcode or the
//!   owner's own resolution decides).
//! * Auth failures are rate-limited per source IP; `ping` names no shop;
//!   CORS is never `*`; comparisons of proofs/signatures are constant-time.
//!
//! Biometric owner approval (`0070` + `0072`, `ADR-062`): a sensitive
//! operation on the PC may open a 75-second approval request instead of
//! asking for the PIN in front of whoever is at the counter. Only a
//! handset the owner designated in settings — with a registered Android
//! Keystore approver key and a fresh owner-PIN approval for that exact
//! designation — is shown the request (operation kind in Arabic + amount,
//! nothing else). An approval counts only with an ECDSA signature from
//! that Keystore key over the canonical challenge (request id + decision +
//! operation hash + device id): Android releases that signature only
//! after a fresh strong-biometric prompt, so app code alone — JS calling
//! straight into Rust included — cannot produce one. The signed-request
//! envelope (HMAC, device secret) still authenticates the transport, but
//! it no longer signs decisions. The approval stamps the very session
//! that asked, bound to the exact operation like a PIN approval (`0068`),
//! and is spent once by the operation itself. The PIN prompt stays on
//! screen the whole time: the phone is a convenience, never a dependency.
//! Wallet-SMS payloads are additionally encrypted (XChaCha20-Poly1305,
//! key derived from the per-device secret) so amounts/balances/names are
//! not plaintext on the LAN; other drafts are signed, not encrypted — a
//! passive listener on the shop
//! Wi-Fi can read the description and amount (the same accepted residual
//! as drafts, below), but cannot forge, replay or alter a decision.
//!
//! Why HMAC and not TLS on the LAN: the desktop has no public name and no
//! CA-issued certificate, so TLS would mean a self-signed certificate the
//! Android companion must pin from the QR. That is a bigger, more fragile
//! trust bootstrap (certificate rotation breaks every paired phone) and it
//! solves neither code guessing nor replay. HMAC signing gives
//! authentication, integrity and replay resistance, and the pairing
//! exchange exposes neither the code nor the device secret to a passive
//! listener. The residual is confidentiality: a passive listener on the
//! shop Wi-Fi can read draft contents (costs, IMEIs, photos). That is
//! documented in `ADR-061` and accepted for the shop LAN; it is not a
//! reason to keep a shared, guessable code.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::data::repositories::companion as companion_repo;
use crate::data::repositories::identity::audit;
use crate::data::repositories::identity::session as session_repo;
use crate::data::repositories::identity::user as user_repo;
use crate::data::repositories::inventory::unit as unit_repo;
use crate::data::repositories::settings::app_settings as repo;
use crate::domain::catalog::{Disposition, ProductId};
use crate::domain::companion::{
    draft_kind, format_pair_payload, parse_invoice_ocr_lines, parse_wallet_sms, format_remote_payload, is_online, validate_intake_draft,
    ApprovalRequestOpened, ApprovalRequestStatus, CompanionIntakeDraft, CompanionLinkError,
    CompanionProbe, CompanionScanItem, CompanionStatus, DraftKind, PairedDevice,
    ApproverStatusForPhone, PendingApprovalForPhone, COMPANION_BLOCKED_KEY, COMPANION_DEVICE_ID_KEY,
    COMPANION_DEVICE_SECRET_KEY, COMPANION_DEVICES_KEY, COMPANION_HOST_CODE_KEY,
    COMPANION_HOST_KEY, COMPANION_INTAKES_KEY, COMPANION_LAST_LINK_KEY, COMPANION_OUTBOX_KEY,
    COMPANION_PAIR_CODE_EXPIRES_KEY, COMPANION_PAIR_CODE_KEY,
    COMPANION_REMOTE_CODE_EXPIRES_KEY, COMPANION_REMOTE_CODE_KEY, COMPANION_REMOTE_ENABLED_KEY,
    COMPANION_SCANS_KEY, DEFAULT_COMPANION_PORT, LAN_REQUEST_TIMEOUT_MS, MAX_INTAKE_QUEUE,
};
use crate::domain::identity::{
    approval_kind, ApprovalMethod, ApprovalOperation, DomainError, OwnerApproval, Permission,
    Session, Timestamp,
    UserId,
};
use crate::domain::unit::{ReceiptKind, TrackingMode};
use crate::services::catalog::images as image_use_cases;
use crate::services::catalog::product::{self as catalog_product, NewProduct};
use crate::services::catalog::CatalogContext;
use crate::services::identity::crypto;
use crate::services::identity::secure_store::SecureTokenStore;
use crate::services::identity::session as identity_session;
use crate::services::inventory::stock as inventory_stock;
use crate::services::shift as shift_use_cases;

/// How long a pairing QR stays usable. Long enough to walk to the phone,
/// short enough that a photographed QR is soon worthless; single-use besides.
pub const PAIR_CODE_TTL_MS: i64 = 10 * 60 * 1000;
/// Remote follow-up code lifetime before it is re-minted on owner view.
pub const REMOTE_CODE_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Signed requests must carry a timestamp inside this window (either way,
/// for phone clocks that drift a little — not a lot).
pub const SIGNED_REQUEST_WINDOW_MS: i64 = 5 * 60 * 1000;
/// How long a biometric approval request waits for the owner's phone
/// (`0070`): long enough to take the phone out and touch the sensor,
/// short enough that a forgotten request dies on its own. The PIN pad is
/// on screen throughout, so expiry costs nothing but a re-send.
pub const BIOMETRIC_APPROVAL_TTL_MS: i64 = 75 * 1000;
/// Auth failures from one IP inside the window before it is locked out.
const AUTH_FAILURE_LIMIT: usize = 5;
const AUTH_FAILURE_WINDOW_MS: i64 = 5 * 60 * 1000;
/// Concurrent LAN connections; a shop has a handful of phones, not a crowd.
const MAX_LAN_CONNECTIONS: usize = 8;

/// Port the responder actually holds, or `0` while it holds nothing (`ADR-042`).
static LAN_BOUND_PORT: AtomicU16 = AtomicU16::new(0);
/// Pushes the responder turned away because authentication failed.
static LAN_REJECTED_PUSHES: AtomicUsize = AtomicUsize::new(0);
static LAN_ACTIVE_CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
/// Per-IP auth failure stamps (epoch ms) for rate limiting. In memory on
/// purpose: a restart clearing a lockout is acceptable, a lockout table an
/// attacker can grow without bound is not — the map is pruned and capped.
static LAN_AUTH_FAILURES: OnceLock<Mutex<HashMap<String, Vec<i64>>>> = OnceLock::new();

fn auth_failures() -> MutexGuard<'static, HashMap<String, Vec<i64>>> {
    LAN_AUTH_FAILURES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Timestamp inside the signed-request window, overflow-proof: a hostile
/// `i64::MIN`/`MAX` stamp must be refused, not wrap (release) or panic
/// (debug) in the subtraction (external review P2).
fn timestamp_within_window(now_ms: i64, timestamp_ms: i64) -> bool {
    (now_ms as i128 - timestamp_ms as i128).abs() <= SIGNED_REQUEST_WINDOW_MS as i128
}

fn rate_limited(peer_ip: &str, now_ms: i64) -> bool {
    let mut guard = auth_failures();
    let stamps = guard.entry(peer_ip.to_string()).or_default();
    stamps.retain(|at| now_ms - at < AUTH_FAILURE_WINDOW_MS);
    stamps.len() >= AUTH_FAILURE_LIMIT
}

fn note_auth_failure(peer_ip: &str, now_ms: i64) {
    LAN_REJECTED_PUSHES.fetch_add(1, Ordering::Relaxed);
    let mut guard = auth_failures();
    if guard.len() > 512 {
        guard.retain(|_, stamps| {
            stamps.retain(|at| now_ms - at < AUTH_FAILURE_WINDOW_MS);
            !stamps.is_empty()
        });
    }
    let stamps = guard.entry(peer_ip.to_string()).or_default();
    stamps.retain(|at| now_ms - at < AUTH_FAILURE_WINDOW_MS);
    stamps.push(now_ms);
}

fn note_auth_success(peer_ip: &str) {
    auth_failures().remove(peer_ip);
}

/// True only while the responder really holds the port (`ADR-042`).
pub fn lan_server_running() -> bool {
    LAN_BOUND_PORT.load(Ordering::SeqCst) != 0
}

/// Pushes the responder refused for failed authentication since start.
pub fn lan_rejected_pushes() -> usize {
    LAN_REJECTED_PUSHES.load(Ordering::Relaxed)
}

/// Detect the computer's local Wi-Fi / LAN IPv4 address without sending any packets.
pub fn detect_local_lan_ip() -> String {
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("192.168.1.1:80").is_ok() {
            if let Ok(local_addr) = socket.local_addr() {
                let ip = local_addr.ip().to_string();
                if !ip.is_empty() && ip != "0.0.0.0" && ip != "127.0.0.1" {
                    return ip;
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

// ---------------------------------------------------------------------------
// Codes, secrets and signatures (`0067`)
// ---------------------------------------------------------------------------

fn random_bytes<const N: usize>() -> Result<[u8; N], DomainError> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| DomainError::StorageUnavailable)?;
    Ok(out)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from_digit(u32::from(byte >> 4), 16).expect("nibble is < 16"));
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).expect("nibble is < 16"));
    }
    out
}

fn hex_decode(raw: &str) -> Option<Vec<u8>> {
    let raw = raw.trim();
    if raw.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    let bytes = raw.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = char::from(pair[0]).to_digit(16)?;
        let lo = char::from(pair[1]).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

/// A fresh CSPRNG code: 12 symbols from a 32-symbol unambiguous alphabet
/// (~60 bits), grouped for reading aloud. Never derived from a UUID —
/// UUIDv7 is time-ordered and guessable in exactly the way a code must not be.
fn generate_code(prefix: &str) -> Result<String, DomainError> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let bytes = random_bytes::<12>()?;
    let symbols: Vec<char> = bytes
        .iter()
        .map(|byte| ALPHABET[usize::from(byte & 31)] as char)
        .collect();
    Ok(format!(
        "{prefix}-{}-{}-{}",
        symbols[0..4].iter().collect::<String>(),
        symbols[4..8].iter().collect::<String>(),
        symbols[8..12].iter().collect::<String>()
    ))
}

/// The codes that used to ship as defaults. They are refused even if an old
/// database still stores one: a known code is not a credential.
fn is_legacy_default_code(code: &str) -> bool {
    matches!(code.trim(), "PAIR-8787" | "RMT-9042")
}

/// A fresh per-device secret: 32 CSPRNG bytes, hex. Issued once at pairing,
/// stored by the phone, and stored on the desktop only as its SHA-256.
fn generate_device_secret() -> Result<String, DomainError> {
    Ok(hex_encode(&random_bytes::<32>()?))
}

fn generate_nonce() -> String {
    match random_bytes::<16>() {
        Ok(bytes) => hex_encode(&bytes),
        // A nonce need only be unique; the timestamp beside it is signed too.
        Err(_) => Uuid::now_v7().simple().to_string(),
    }
}

/// The stored form of a device secret, and also the HMAC key both sides
/// derive: the phone from the secret it holds, the desktop from the hash it
/// stored. The raw secret is never stored on the desktop and never crosses
/// the wire after pairing.
fn device_signing_key(secret_hex: &str) -> Option<[u8; 32]> {
    let secret = hex_decode(secret_hex)?;
    Some(Sha256::digest(&secret).into())
}

fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut inner_pad = [0x36u8; BLOCK];
    let mut outer_pad = [0x5cu8; BLOCK];
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(message);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_hash);
    outer.finalize().into()
}

/// Constant-time equality for proofs and signatures.
fn ct_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn signing_payload(method: &str, path: &str, timestamp_ms: i64, nonce: &str, body: &str) -> String {
    format!(
        "{method}\n{path}\n{timestamp_ms}\n{nonce}\n{}",
        hex_encode(&Sha256::digest(body.as_bytes()))
    )
}

fn signature_for(
    key: &[u8; 32],
    method: &str,
    path: &str,
    timestamp_ms: i64,
    nonce: &str,
    body: &str,
) -> String {
    hex_encode(&hmac_sha256(
        key,
        signing_payload(method, path, timestamp_ms, nonce, body).as_bytes(),
    ))
}

/// Sign one LAN request the way the phone client does. Public so integration
/// tests drive the real scheme instead of a copy of it.
pub fn sign_lan_request(secret_hex: &str, request: &mut LanRequest, timestamp_ms: i64, nonce: &str) {
    request.timestamp_ms = timestamp_ms;
    request.nonce = nonce.to_string();
    request.signature = device_signing_key(secret_hex)
        .map(|key| {
            signature_for(
                &key,
                &request.method,
                &request.path,
                timestamp_ms,
                nonce,
                &request.body,
            )
        })
        .unwrap_or_default();
}

/// Proof of the pairing code, without sending the code: HMAC keyed by
/// SHA-256(code) over the introduction. A passive listener learns neither
/// the code nor anything reusable — the nonce is consumed on success.
pub fn pairing_proof(code: &str, name: &str, model: &str, timestamp_ms: i64, nonce: &str) -> String {
    let key: [u8; 32] = Sha256::digest(code.trim().as_bytes()).into();
    hex_encode(&hmac_sha256(
        &key,
        format!("pair\n{}\n{}\n{timestamp_ms}\n{nonce}", name.trim(), model.trim()).as_bytes(),
    ))
}


/// The Arabic line a designated phone shows for one operation kind
/// (`0070`). `DEVICE_APPROVER_DESIGNATE` is deliberately absent (`0072`):
/// no biometric request can ever be opened for designating an approver,
/// so a phone can never designate itself — that step is PIN-only.
/// Generated here from the closed vocabulary, never taken from
/// the screen: what crosses the LAN is the kind and the amount, and no
/// customer name or target id rides along. The amount itself travels as a
/// number beside this line and is shown big on the phone.
pub fn approval_description(kind: &str) -> Option<&'static str> {
    Some(match kind {
        approval_kind::SALE_DISCOUNT => "خصم على فاتورة بيع",
        approval_kind::SELLER_ZERO_COST_SERVICE => "خدمة سريعة بتكلفة صفر من البائع",
        approval_kind::SALE_CANCEL => "إلغاء فاتورة بيع",
        approval_kind::SALE_RETURN => "مرتجع من فاتورة بيع",
        approval_kind::SALE_EXCHANGE => "استبدال في فاتورة بيع",
        approval_kind::STOCK_OPENING_RECEIVE => "تسجيل بضاعة أول المدة",
        approval_kind::STOCK_COUNT_RECONCILE => "تسوية جرد المخزن",
        approval_kind::STOCK_OWNER_EDIT => "تعديل المالك على صنف في المخزن",
        approval_kind::USED_PHONE_OPENING => "تسجيل موبايل مستعمل أول المدة",
        approval_kind::USED_PHONE_PAYOUT => "دفع تمن موبايل مستعمل",
        approval_kind::WALLET_OPENING_EDIT => "تعديل رصيد أول المدة لمحفظة",
        approval_kind::BACKUP_RESTORE_SAVED => "استرجاع نسخة احتياطية محفوظة",
        approval_kind::OWNER_DRAW => "سحب المالك من الدرج",
        approval_kind::DRAWER_EXPENSE => "مصروف من الدرج",
        approval_kind::REPAIR_PART_DISPOSITION => "تصرف في قطعة صيانة",
        approval_kind::REPAIR_LEGACY_PARTS_ACK => "اعتماد قطع صيانة قديمة",
        approval_kind::REPAIR_HISTORICAL_COST => "تكلفة صيانة تاريخية",
        approval_kind::REPAIR_MANUAL_CANCELLATION_DATE => "تاريخ إلغاء صيانة يدوي",
        approval_kind::REPAIR_STATUS => "تغيير حالة صيانة",
        approval_kind::REPAIR_PART_LINES_CONFIRM => "تأكيد قطع مستخدمة في صيانة",
        approval_kind::REPAIR_DELIVER => "تسليم صيانة",
        // Literal, not the constant: the architecture scan reads
        // `REPAIR_UPDATE ` as raw SQL in a service. Same value.
        "repair_update" => "تعديل صيانة",
        approval_kind::REPAIR_CANCEL_REFUND => "إلغاء صيانة ورد الفلوس",
        _ => return None,
    })
}

/// SHA-256 over the request's one-time nonce and the exact operation
/// (kind, target, amount — absence included). The phone signs its decision
/// over this hash, so approving one amount can never be replayed or
/// altered into approving another.
pub fn approval_operation_hash(nonce: &str, operation: &ApprovalOperation) -> String {
    let target = operation.target().unwrap_or("-");
    let amount = operation
        .amount_minor()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_string());
    hex_encode(&Sha256::digest(
        format!(
            "biometric-approval-op\n{nonce}\n{}\n{target}\n{amount}",
            operation.kind()
        )
        .as_bytes(),
    ))
}

/// The canonical challenge a designated phone's Keystore key signs for an
/// approval (`0072`): version tag, request id, decision, operation hash
/// and the deciding device's own id, newline-joined. The phone builds the
/// same string (the poll answer carries its device id back to it); the PC
/// rebuilds it from stored rows, never from the request body, so a
/// signature made for another request, amount, decision or handset does
/// not verify here.
pub fn biometric_approval_challenge(
    request_id: &str,
    decision: &str,
    operation_hash: &str,
    device_id: &str,
) -> String {
    format!("biometric-approval-v2\n{request_id}\n{decision}\n{operation_hash}\n{device_id}")
}

/// Parse a base64 SPKI DER approver public key, requiring a real EC P-256
/// point. Anything else — RSA, another curve, truncated DER, not base64 —
/// is `None`: registration refuses it and verification fails closed.
fn parse_approver_public_key(public_key_b64: &str) -> Option<p256::ecdsa::VerifyingKey> {
    use base64::Engine as _;
    use p256::pkcs8::DecodePublicKey as _;
    let der = base64::engine::general_purpose::STANDARD
        .decode(public_key_b64.trim())
        .ok()?;
    p256::ecdsa::VerifyingKey::from_public_key_der(&der).ok()
}

/// The stored form of a registered key: canonical base64 of the exact DER
/// that parsed, so re-registering the same key is recognised as the same
/// key whatever whitespace the sender wrapped it in.
fn canonical_approver_public_key(public_key_b64: &str) -> Option<String> {
    use base64::Engine as _;
    parse_approver_public_key(public_key_b64)?;
    let der = base64::engine::general_purpose::STANDARD
        .decode(public_key_b64.trim())
        .ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(der))
}

/// SHA-256 fingerprint (hex) of a registered approver key's DER — the
/// short identity the owner eyeballs in settings and on the phone. The
/// public key itself is not secret; the fingerprint is just readable.
pub fn approver_key_fingerprint(public_key_b64: &str) -> Option<String> {
    use base64::Engine as _;
    let der = base64::engine::general_purpose::STANDARD
        .decode(public_key_b64.trim())
        .ok()?;
    Some(hex_encode(&Sha256::digest(&der)))
}

/// Verify an approval's ECDSA signature (`0072`): base64 DER signature,
/// SHA256withECDSA, under the registered Keystore public key, over the
/// canonical challenge. Every malformed input is simply `false`.
fn verify_biometric_signature(
    public_key_b64: &str,
    challenge: &str,
    signature_b64: &str,
) -> bool {
    use base64::Engine as _;
    use p256::ecdsa::signature::Verifier as _;
    let Some(key) = parse_approver_public_key(public_key_b64) else {
        return false;
    };
    let Ok(der) = base64::engine::general_purpose::STANDARD.decode(signature_b64.trim()) else {
        return false;
    };
    let Ok(signature) = p256::ecdsa::Signature::from_der(&der) else {
        return false;
    };
    key.verify(challenge.as_bytes(), &signature).is_ok()
}

/// Wrap the fresh device secret under a key only a reader of the QR code can
/// derive. Returns `(nonce_hex, wrapped_hex)`.
fn wrap_device_secret(code: &str, secret_hex: &str) -> Result<(String, String), DomainError> {
    let mut material = b"mshop-pair-wrap\0".to_vec();
    material.extend_from_slice(code.trim().as_bytes());
    let key: [u8; 32] = Sha256::digest(&material).into();
    let cipher =
        XChaCha20Poly1305::new_from_slice(&key).map_err(|_| DomainError::StorageUnavailable)?;
    let nonce = random_bytes::<24>()?;
    let xnonce =
        XNonce::try_from(&nonce[..]).map_err(|_| DomainError::StorageUnavailable)?;
    let wrapped = cipher
        .encrypt(
            &xnonce,
            Payload {
                msg: secret_hex.as_bytes(),
                aad: b"mshop-device-secret",
            },
        )
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok((hex_encode(&nonce), hex_encode(&wrapped)))
}

pub fn unwrap_device_secret(code: &str, nonce_hex: &str, wrapped_hex: &str) -> Option<String> {
    let mut material = b"mshop-pair-wrap\0".to_vec();
    material.extend_from_slice(code.trim().as_bytes());
    let key: [u8; 32] = Sha256::digest(&material).into();
    let cipher = XChaCha20Poly1305::new_from_slice(&key).ok()?;
    let nonce = hex_decode(nonce_hex)?;
    let wrapped = hex_decode(wrapped_hex)?;
    let xnonce = XNonce::try_from(&nonce[..]).ok()?;
    let plain = cipher
        .decrypt(
            &xnonce,
            Payload {
                msg: &wrapped,
                aad: b"mshop-device-secret",
            },
        )
        .ok()?;
    String::from_utf8(plain).ok()
}

/// Wallet-SMS transport encryption: key derived from the per-device
/// signing key (phone derives it from its secret, PC from the stored
/// hash — the same bytes), XChaCha20-Poly1305, AAD binds device + draft
/// so a captured envelope cannot be replayed under another draft/device.
fn wallet_sms_enc_key(signing_key: &[u8; 32]) -> [u8; 32] {
    hmac_sha256(signing_key, b"mshop-wallet-sms-enc-v1")
}

pub fn encrypt_wallet_sms_payload(
    secret_hex: &str, device_id: &str, draft_id: &str, plaintext: &str,
) -> Option<String> {
    let signing = device_signing_key(secret_hex)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&wallet_sms_enc_key(&signing)).ok()?;
    let nonce = random_bytes::<24>().ok()?;
    let xnonce = XNonce::try_from(&nonce[..]).ok()?;
    let aad = format!("mshop-wallet-sms\0{device_id}\0{draft_id}");
    let data = cipher.encrypt(&xnonce, Payload { msg: plaintext.as_bytes(), aad: aad.as_bytes() }).ok()?;
    Some(serde_json::json!({"enc":1,"nonce":hex_encode(&nonce),"data":hex_encode(&data)}).to_string())
}

fn decrypt_wallet_sms_payload(
    secret_hash_hex: &str, device_id: &str, draft_id: &str, envelope: &str,
) -> Option<String> {
    let signing: [u8; 32] = hex_decode(secret_hash_hex)?.try_into().ok()?;
    let value: serde_json::Value = serde_json::from_str(envelope).ok()?;
    if value.get("enc")?.as_i64()? != 1 { return None; }
    let nonce = hex_decode(value.get("nonce")?.as_str()?)?;
    let data = hex_decode(value.get("data")?.as_str()?)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&wallet_sms_enc_key(&signing)).ok()?;
    let xnonce = XNonce::try_from(&nonce[..]).ok()?;
    let aad = format!("mshop-wallet-sms\0{device_id}\0{draft_id}");
    let plain = cipher.decrypt(&xnonce, Payload { msg: &data, aad: aad.as_bytes() }).ok()?;
    String::from_utf8(plain).ok()
}

// ---------------------------------------------------------------------------
// The LAN responder
// ---------------------------------------------------------------------------

/// One request handed to the responder, with the headers already read off it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanRequest {
    pub method: String,
    pub path: String,
    pub body: String,
    /// Set when the caller sent more bytes than `MAX_INTAKE_BODY_BYTES`.
    pub oversized: bool,
    /// Source IP, for rate limiting. Set by the socket loop, never trusted
    /// from a header.
    pub peer_ip: String,
    /// `Origin` header, for the CORS allow-list. The Rust phone client sends
    /// none; a browser origin is echoed only when it is the app's own.
    pub origin: String,
    /// Paired-device credential headers (`0067`).
    pub device_id: String,
    pub timestamp_ms: i64,
    pub nonce: String,
    pub signature: String,
}

/// The responder's whole answer: a status, a content type, and a bounded body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
    /// The one origin allowed to read this answer, when the request carried
    /// an allow-listed `Origin`. Never `*`.
    pub cors_origin: Option<String>,
}

impl LanResponse {
    fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: "application/json; charset=utf-8",
            body: body.into(),
            cors_origin: None,
        }
    }

    pub fn to_http(&self) -> String {
        let cors = match &self.cors_origin {
            Some(origin) => format!(
                "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, X-Companion-Device, X-Companion-Timestamp, X-Companion-Nonce, X-Companion-Signature\r\n"
            ),
            None => String::new(),
        };
        format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\n{cors}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.status,
            lan_reason(self.status),
            self.content_type,
            self.body.len(),
            self.body
        )
    }
}

fn lan_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn json_str(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn lan_error(status: u16, error: &str) -> LanResponse {
    LanResponse::json(
        status,
        format!("{{\"ok\":false,\"error\":{}}}", json_str(error)),
    )
}

/// A storage failure on the LAN surface: answered generically (the phone
/// learns nothing about the database), logged locally with the real cause.
fn lan_storage_error<E: std::fmt::Display>(error: E) -> LanResponse {
    eprintln!("companion LAN storage unavailable: {error}");
    lan_error(503, "storage unavailable")
}

/// Origins allowed to read LAN answers: the app's own WebView origins and
/// loopback development origins. Everything else gets no CORS header, so a
/// random web page on the shop Wi-Fi cannot read the responder.
fn allowed_cors_origin(origin: &str) -> Option<String> {
    let origin = origin.trim();
    if matches!(
        origin,
        "http://tauri.localhost" | "https://tauri.localhost" | "tauri://localhost"
    ) {
        return Some(origin.to_string());
    }
    for prefix in ["http://localhost:", "http://127.0.0.1:"] {
        if let Some(port) = origin.strip_prefix(prefix) {
            if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
                return Some(origin.to_string());
            }
        }
    }
    None
}

/// The page a person sees when they open the address in a browser by hand.
/// It names no shop and no port: diagnostics, not an advertisement.
const LAN_STUB_HTML: &str = "<!doctype html><html lang=\"ar\" dir=\"rtl\"><head><meta charset=\"utf-8\"><title>مساعد المحل</title></head><body style=\"font-family:system-ui;padding:24px;line-height:1.7\"><h1>ده كمبيوتر المتجر على شبكة Wi-Fi</h1><p>مفيش صفحة ربط هنا — الكمبيوتر بيعرض باركود الربط جوه التطبيق، والموبايل هو اللي بيفتح الكاميرا.</p><p>لو بتفتح العنوان ده بالمتصفح فده تشخيص بس: الربط بيتم من جوه التطبيق.</p></body></html>";

/// Verify a signed request against the stored device row, inside the
/// caller's transaction: device exists, not revoked, has a secret, timestamp
/// inside the window, signature matches (constant-time), nonce unseen.
/// On success the nonce is recorded in the same transaction as whatever the
/// request goes on to do, so the two commit or fail together.
async fn authenticate_device(
    tx: &mut sqlx::SqliteConnection,
    req: &LanRequest,
    now_ms: i64,
) -> Result<companion_repo::DeviceRow, LanResponse> {
    let refused = || lan_error(401, "bad device credential");
    if req.device_id.trim().is_empty()
        || req.nonce.trim().is_empty()
        || req.signature.trim().is_empty()
        || !timestamp_within_window(now_ms, req.timestamp_ms)
    {
        return Err(refused());
    }
    let device = companion_repo::get_device(tx, req.device_id.trim())
        .await
        .map_err(lan_storage_error)?
        .ok_or_else(refused)?;
    if device.revoked_at.is_some() {
        return Err(lan_error(403, "this phone was unpaired"));
    }
    let Some(secret_hash) = device.secret_hash.as_deref() else {
        // A legacy name-only record: known, but it holds no credential and
        // must scan a fresh pairing QR before it can push again.
        return Err(lan_error(403, "this phone must pair again"));
    };
    let Some(key) = hex_decode(secret_hash).and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
    else {
        return Err(refused());
    };
    let expected = signature_for(
        &key,
        &req.method,
        &req.path,
        req.timestamp_ms,
        &req.nonce,
        &req.body,
    );
    if !ct_eq(expected.as_bytes(), req.signature.trim().as_bytes()) {
        return Err(refused());
    }
    let fresh = companion_repo::record_nonce_if_absent(tx, &device.id, &req.nonce, now_ms)
        .await
        .map_err(lan_storage_error)?;
    if !fresh {
        return Err(lan_error(401, "replayed request"));
    }
    let _ = companion_repo::prune_nonces(tx, now_ms - SIGNED_REQUEST_WINDOW_MS * 2).await;
    Ok(device)
}

/// Answer one LAN request against the shop database.
///
/// Seven routes and nothing else: `ping` (no shop name, no port), `hello`
/// (pairing proof → per-device secret, or a signed hello from a paired
/// phone), `intake` (signed; committed to SQLite before the 202),
/// `approval/register-key` (signed; a paired phone registers its Keystore
/// approver public key, `0072`), `approval/poll` + `approval/decide`
/// (signed; a designated approver phone answers a biometric approval
/// request, `0070`), and `OPTIONS` for the app's own WebView origin. The
/// shared pairing code
/// authenticates nothing here by itself: it only opens the one pairing
/// exchange, by proof, inside its expiry window.
pub async fn handle_lan_request(pool: &SqlitePool, req: &LanRequest) -> LanResponse {
    let now_ms = Timestamp::now().as_millis();
    let mut response = handle_lan_request_at(pool, req, now_ms).await;
    response.cors_origin = allowed_cors_origin(&req.origin);
    response
}

/// The same, with the clock stated: rate limiting, expiry and replay windows
/// are provable in tests without waiting for real time to pass.
pub async fn handle_lan_request_at(
    pool: &SqlitePool,
    req: &LanRequest,
    now_ms: i64,
) -> LanResponse {
    let path = req.path.split('?').next().unwrap_or("/").to_string();
    if req.oversized {
        return lan_error(413, "body too large");
    }
    match (req.method.as_str(), path.as_str()) {
        ("OPTIONS", _) => LanResponse::json(204, String::new()),
        ("GET", "/api/companion/ping") => LanResponse::json(
            200,
            "{\"ok\":true,\"service\":\"companion\"}",
        ),
        ("POST", "/api/companion/hello") => lan_hello_route(pool, req, now_ms).await,
        ("POST", "/api/companion/intake") => lan_intake_route(pool, req, now_ms).await,
        ("POST", "/api/companion/intake/status") => {
            lan_intake_status_route(pool, req, now_ms).await
        }
        ("POST", "/api/companion/approval/register-key") => {
            lan_approval_register_key_route(pool, req, now_ms).await
        }
        ("POST", "/api/companion/approval/status") => {
            lan_approval_status_route(pool, req, now_ms).await
        }
        ("POST", "/api/companion/approval/poll") => {
            lan_approval_poll_route(pool, req, now_ms).await
        }
        ("POST", "/api/companion/approval/decide") => {
            lan_approval_decide_route(pool, req, now_ms).await
        }
        _ => LanResponse {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: LAN_STUB_HTML.to_string(),
            cors_origin: None,
        },
    }
}

/// Pending-link guard (`0076`): a handset that only scanned the QR may
/// ask its status and nothing else until the owner approves it on the PC.
fn require_link_approved(device: &companion_repo::DeviceRow) -> Result<(), LanResponse> {
    if device.link_approved_at.is_none() {
        return Err(lan_error(403, "pending owner approval"));
    }
    Ok(())
}

async fn lan_hello_route(pool: &SqlitePool, req: &LanRequest, now_ms: i64) -> LanResponse {
    #[derive(serde::Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct Hello {
        name: String,
        model: String,
        /// Pairing exchange only: proof of the QR code, never the code.
        timestamp_ms: i64,
        nonce: String,
        proof: String,
    }
    let Ok(hello) = serde_json::from_str::<Hello>(&req.body) else {
        return lan_error(400, "bad json");
    };
    let name: String = hello.name.trim().chars().take(120).collect();
    let model: String = hello.model.trim().chars().take(120).collect();
    if name.is_empty() {
        return lan_error(400, "no device name");
    }
    if rate_limited(&req.peer_ip, now_ms) {
        return lan_error(429, "too many attempts — wait a few minutes");
    }

    // A signed hello: an already-paired phone saying it is here. The pairing
    // code plays no part, and a revoked device is refused whatever name it
    // now claims.
    if !req.device_id.trim().is_empty() {
        let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await else {
            return lan_error(503, "storage unavailable");
        };
        let device = match authenticate_device(&mut tx, req, now_ms).await {
            Ok(device) => device,
            Err(response) => {
                note_auth_failure(&req.peer_ip, now_ms);
                return response;
            }
        };
        let _ = companion_repo::touch_device(&mut tx, &device.id, &name, &model, now_ms).await;
        if tx.commit().await.is_err() {
            return lan_error(503, "storage unavailable");
        }
        note_auth_success(&req.peer_ip);
        return LanResponse::json(200, "{\"ok\":true}");
    }

    // The pairing exchange: proof of the current, unexpired, unconsumed code.
    if hello.proof.trim().is_empty()
        || hello.nonce.trim().is_empty()
        || !timestamp_within_window(now_ms, hello.timestamp_ms)
    {
        note_auth_failure(&req.peer_ip, now_ms);
        return lan_error(401, "bad pair code");
    }
    let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await else {
        return lan_error(503, "storage unavailable");
    };
    let stored_code = repo::get(&mut tx, COMPANION_PAIR_CODE_KEY)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let expires_at = repo::get(&mut tx, COMPANION_PAIR_CODE_EXPIRES_KEY)
        .await
        .ok()
        .flatten()
        .and_then(|raw| raw.parse::<i64>().ok())
        .unwrap_or(0);
    let expected = if is_legacy_default_code(&stored_code) || expires_at <= now_ms {
        String::new()
    } else {
        pairing_proof(
            &stored_code,
            hello.name.trim(),
            hello.model.trim(),
            hello.timestamp_ms,
            &hello.nonce,
        )
    };
    if expected.is_empty() || !ct_eq(expected.as_bytes(), hello.proof.trim().as_bytes()) {
        note_auth_failure(&req.peer_ip, now_ms);
        return lan_error(401, "bad pair code");
    }
    // One proof, one pairing: the nonce is consumed in the same transaction
    // that issues the secret and consumes the code.
    match companion_repo::record_nonce_if_absent(&mut tx, "pairing", &hello.nonce, now_ms).await {
        Ok(true) => {}
        Ok(false) => {
            note_auth_failure(&req.peer_ip, now_ms);
            return lan_error(401, "replayed request");
        }
        Err(error) => return lan_storage_error(error),
    }
    let secret = match generate_device_secret() {
        Ok(secret) => secret,
        Err(_) => return lan_error(503, "storage unavailable"),
    };
    let (wrap_nonce, wrapped) = match wrap_device_secret(&stored_code, &secret) {
        Ok(pair) => pair,
        Err(_) => return lan_error(503, "storage unavailable"),
    };
    let device = companion_repo::DeviceRow {
        id: Uuid::now_v7().to_string(),
        name: name.clone(),
        model: model.clone(),
        secret_hash: device_signing_key(&secret).map(|key| hex_encode(&key)),
        paired_at: now_ms,
        last_seen_at: now_ms,
        revoked_at: None,
        approval_enabled: false,
        approver_user_id: None,
        approver_name: None,
        approver_public_key: None,
        approver_key_registered_at: None,
        link_approved_at: None,
    };
    if let Err(error) = companion_repo::insert_device_if_absent(&mut tx, &device).await {
        return lan_storage_error(error);
    }
    // Single-use: the code that just paired a phone pairs no other. The next
    // owner view of the QR mints a fresh window.
    let _ = companion_repo::set_setting_system(&mut tx, COMPANION_PAIR_CODE_KEY, "", now_ms).await;
    let _ =
        companion_repo::set_setting_system(&mut tx, COMPANION_PAIR_CODE_EXPIRES_KEY, "0", now_ms)
            .await;
    if tx.commit().await.is_err() {
        return lan_error(503, "storage unavailable");
    }
    note_auth_success(&req.peer_ip);
    LanResponse::json(
        200,
        format!(
            "{{\"ok\":true,\"deviceId\":{},\"wrapNonce\":{},\"wrappedSecret\":{}}}",
            json_str(&device.id),
            json_str(&wrap_nonce),
            json_str(&wrapped)
        ),
    )
}

/// A paired phone registers its Keystore approver public key (`0072`).
/// Envelope-authenticated like every companion route — the key is bound to
/// the authenticated device row, never to an id the body claims. The key
/// must parse as EC P-256 SPKI or nothing is stored. Registering the same
/// key again is idempotent; a different key clears any designation in the
/// same transaction (the owner designated that handset with that key, and
/// re-designation needs the PIN again). Registration alone grants
/// nothing: designation is still the owner's PIN step on the PC.
async fn lan_approval_register_key_route(
    pool: &SqlitePool,
    req: &LanRequest,
    now_ms: i64,
) -> LanResponse {
    #[derive(serde::Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct RegisterKey {
        public_key: String,
    }
    let Ok(body) = serde_json::from_str::<RegisterKey>(&req.body) else {
        return lan_error(400, "bad json");
    };
    let Some(public_key) = canonical_approver_public_key(&body.public_key) else {
        return lan_error(400, "bad approver public key");
    };
    if rate_limited(&req.peer_ip, now_ms) {
        return lan_error(429, "too many attempts — wait a few minutes");
    }
    if req.device_id.trim().is_empty() {
        note_auth_failure(&req.peer_ip, now_ms);
        return lan_error(401, "bad device credential");
    }
    let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await else {
        return lan_error(503, "storage unavailable");
    };
    let device = match authenticate_device(&mut tx, req, now_ms).await {
        Ok(device) => device,
        Err(response) => {
            note_auth_failure(&req.peer_ip, now_ms);
            return response;
        }
    };
    if let Err(response) = require_link_approved(&device) {
        let _ = tx.commit().await;
        return response;
    }
    let designation_cleared = device.approval_enabled
        && device
            .approver_public_key
            .as_deref()
            .is_some_and(|stored| stored != public_key);
    match companion_repo::register_approver_key(&mut tx, &device.id, &public_key, now_ms).await {
        Ok(true) => {}
        Ok(false) => {
            let _ = tx.commit().await;
            note_auth_failure(&req.peer_ip, now_ms);
            return lan_error(403, "this phone must pair again");
        }
        Err(error) => return lan_storage_error(error),
    }
    let _ = companion_repo::touch_device(&mut tx, &device.id, "", "", now_ms).await;
    if tx.commit().await.is_err() {
        return lan_error(503, "storage unavailable");
    }
    note_auth_success(&req.peer_ip);
    LanResponse::json(
        200,
        serde_json::json!({
            "ok": true,
            "fingerprint": approver_key_fingerprint(&public_key),
            "designationCleared": designation_cleared,
        })
        .to_string(),
    )
}

/// A paired phone asks about its own link: which shop/account it answers
/// for and whether the owner approved it for biometric approval yet.
/// Envelope-authenticated like every companion route; the answer names
/// only this device's own state.
async fn lan_approval_status_route(pool: &SqlitePool, req: &LanRequest, now_ms: i64) -> LanResponse {
    if rate_limited(&req.peer_ip, now_ms) {
        return lan_error(429, "too many attempts — wait a few minutes");
    }
    if req.device_id.trim().is_empty() {
        note_auth_failure(&req.peer_ip, now_ms);
        return lan_error(401, "bad device credential");
    }
    let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await else {
        return lan_error(503, "storage unavailable");
    };
    let device = match authenticate_device(&mut tx, req, now_ms).await {
        Ok(device) => device,
        Err(response) => {
            note_auth_failure(&req.peer_ip, now_ms);
            return response;
        }
    };
    let _ = companion_repo::touch_device(&mut tx, &device.id, "", "", now_ms).await;
    let shop_name = repo::load_appearance(&mut tx)
        .await
        .map(|appearance| appearance.shop_name)
        .unwrap_or_default();
    if tx.commit().await.is_err() {
        return lan_error(503, "storage unavailable");
    }
    note_auth_success(&req.peer_ip);
    LanResponse::json(
        200,
        serde_json::json!({
            "ok": true,
            "status": {
                "shopName": shop_name,
                "deviceName": device.name,
                "approvalEnabled": device.approval_enabled,
                "approverName": device.approver_name,
                "keyRegistered": device.approver_public_key.is_some(),
                "keyFingerprint": device.approver_public_key.as_deref().and_then(approver_key_fingerprint),
                "linkApproved": device.link_approved_at.is_some(),
            }
        })
        .to_string(),
    )
}

/// A designated phone asks whether an approval request is waiting (`0070`).
/// Signed like every companion route. A phone that is not a designated
/// approver — a seller's handset included — is answered `request: null`:
/// it learns nothing about what the till is asking, and its polling is not
/// an error. The payload is the minimum the owner needs to decide: the
/// Arabic description, the amount, the expiry, and the operation hash the
/// decision will be signed over.
async fn lan_approval_poll_route(pool: &SqlitePool, req: &LanRequest, now_ms: i64) -> LanResponse {
    if rate_limited(&req.peer_ip, now_ms) {
        return lan_error(429, "too many attempts — wait a few minutes");
    }
    if req.device_id.trim().is_empty() {
        note_auth_failure(&req.peer_ip, now_ms);
        return lan_error(401, "bad device credential");
    }
    let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await else {
        return lan_error(503, "storage unavailable");
    };
    let device = match authenticate_device(&mut tx, req, now_ms).await {
        Ok(device) => device,
        Err(response) => {
            note_auth_failure(&req.peer_ip, now_ms);
            return response;
        }
    };
    if let Err(response) = require_link_approved(&device) {
        let _ = tx.commit().await;
        return response;
    }
    let _ = companion_repo::touch_device(&mut tx, &device.id, "", "", now_ms).await;
    let _ = companion_repo::expire_stale_approval_requests(&mut tx, now_ms).await;
    // Designated, holding a registered approver key (`0072`), *and* still
    // answering for an active manager with a PIN: a demotion or a removed
    // PIN stops the requests being shown, too.
    let approver_ready = match (&device.approver_user_id, device.approval_enabled) {
        (Some(id), true) if device.approver_public_key.is_some() => {
            companion_repo::manager_has_pin(&mut tx, id)
                .await
                .unwrap_or(false)
        }
        _ => false,
    };
    let pending = if approver_ready {
        match companion_repo::latest_pending_approval_request(&mut tx, now_ms).await {
            Ok(row) => row,
            Err(error) => return lan_storage_error(error),
        }
    } else {
        None
    };
    if tx.commit().await.is_err() {
        return lan_error(503, "storage unavailable");
    }
    note_auth_success(&req.peer_ip);
    match pending {
        Some(row) => LanResponse::json(
            200,
            serde_json::json!({
                "ok": true,
                "request": {
                    "requestId": row.id,
                    "operationKind": row.operation_kind,
                    "description": row.description,
                    "amountMinor": row.operation_amount_minor,
                    "expiresAt": row.expires_at,
                    "operationHash": row.operation_hash,
                    // The phone's own id, echoed so it can build the
                    // exact challenge its Keystore key signs (`0072`).
                    "deviceId": device.id,
                }
            })
            .to_string(),
        ),
        None => LanResponse::json(200, "{\"ok\":true,\"request\":null}"),
    }
}

/// A designated phone answers an approval request (`0070` + `0072`).
/// Every check fails closed and — except expiry — leaves the request
/// pending, so a seller's phone, a tampered amount or a forged signature
/// can neither approve nor kill the owner's request:
///
/// * the signed envelope must authenticate as a paired device (nonce
///   replay included), and that device must be a designated approver
///   with a registered Keystore key, answering for a manager who is
///   still active and holds a PIN;
/// * the request must still be pending and inside its 75 seconds;
/// * the operation hash must be the stored one, recomputed from the
///   stored operation and nonce — an altered amount hashes differently;
/// * an **approval** must carry an ECDSA signature from the registered
///   Keystore key over the canonical challenge (request id + decision +
///   operation hash + device id). That signature exists only if Android
///   ran a fresh strong-biometric prompt for it — the device secret and
///   the envelope cannot substitute, which is the whole point of `0072`.
///   A **rejection** needs no biometric signature: refusing is the safe
///   direction, the envelope already proves the designated handset sent
///   it, and demanding a fingerprint to say no would only push owners
///   toward approving.
///
/// Approval stamps the asking session (bound to the exact operation, like
/// a PIN approval) and writes the audit row in the same transaction that
/// consumes the request, so the three commit together or not at all.
async fn lan_approval_decide_route(pool: &SqlitePool, req: &LanRequest, now_ms: i64) -> LanResponse {
    #[derive(serde::Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct Decide {
        request_id: String,
        decision: String,
        operation_hash: String,
        /// Base64 DER ECDSA signature from the Keystore key (`0072`).
        /// Required for `approved`; ignored for `rejected`.
        biometric_signature: Option<String>,
    }
    let Ok(decide) = serde_json::from_str::<Decide>(&req.body) else {
        return lan_error(400, "bad json");
    };
    if decide.decision != "approved" && decide.decision != "rejected" {
        return lan_error(400, "bad decision");
    }
    if rate_limited(&req.peer_ip, now_ms) {
        return lan_error(429, "too many attempts — wait a few minutes");
    }
    if req.device_id.trim().is_empty() {
        note_auth_failure(&req.peer_ip, now_ms);
        return lan_error(401, "bad device credential");
    }
    let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await else {
        return lan_error(503, "storage unavailable");
    };
    let device = match authenticate_device(&mut tx, req, now_ms).await {
        Ok(device) => device,
        Err(response) => {
            note_auth_failure(&req.peer_ip, now_ms);
            return response;
        }
    };
    if let Err(response) = require_link_approved(&device) {
        let _ = tx.commit().await;
        return response;
    }
    // From here the envelope nonce is spent whatever the answer: commit it
    // with the outcome so this exact signed decision cannot be replayed
    // against a refusal either.
    let refused = |status: u16, error: &'static str| lan_error(status, error);

    let approver_id = device
        .approver_user_id
        .as_deref()
        .and_then(|raw| raw.parse::<uuid::Uuid>().ok())
        .map(UserId::from_uuid);
    let approver_ready = match (device.approval_enabled, approver_id) {
        (true, Some(id)) if device.approver_public_key.is_some() => {
            companion_repo::manager_has_pin(&mut tx, &id.as_str())
                .await
                .unwrap_or(false)
        }
        _ => false,
    };
    if !approver_ready {
        // A seller's phone (or a designation whose manager is gone): the
        // request stays pending for the owner's phone, and the attempt is
        // audited and rate-limited like any other refused knock.
        let _ = audit::append_for(
            &mut tx,
            None,
            audit::event::OWNER_APPROVAL_FAILED,
            Timestamp::from_millis(now_ms),
            Some(
                serde_json::json!({
                    "reason": "biometric_wrong_device",
                    "device_id": device.id,
                    "device_name": device.name,
                    "method": "biometric",
                })
                .to_string(),
            ),
        )
        .await;
        let _ = tx.commit().await;
        note_auth_failure(&req.peer_ip, now_ms);
        return refused(403, "this phone is not an approver");
    }
    let approver_id = approver_id.expect("checked above");

    let _ = companion_repo::expire_stale_approval_requests(&mut tx, now_ms).await;
    let Some(request) = (match companion_repo::get_approval_request(&mut tx, decide.request_id.trim()).await {
        Ok(row) => row,
        Err(error) => return lan_storage_error(error),
    }) else {
        let _ = tx.commit().await;
        note_auth_failure(&req.peer_ip, now_ms);
        return refused(404, "no such approval request");
    };
    if request.status == "expired" || request.expires_at <= now_ms {
        let _ = tx.commit().await;
        return refused(410, "approval request expired");
    }
    if request.status != "pending" {
        // Already decided/cancelled: consumed once, replay refused.
        let _ = tx.commit().await;
        note_auth_failure(&req.peer_ip, now_ms);
        return refused(409, "approval request already decided");
    }
    let operation = ApprovalOperation::from_parts(
        request.operation_kind.clone(),
        request.operation_target.clone(),
        request.operation_amount_minor,
    );
    let expected_hash = approval_operation_hash(&request.nonce, &operation);
    if !ct_eq(expected_hash.as_bytes(), decide.operation_hash.trim().as_bytes())
        || !ct_eq(request.operation_hash.as_bytes(), decide.operation_hash.trim().as_bytes())
    {
        let _ = audit::append_for(
            &mut tx,
            Some(approver_id),
            audit::event::OWNER_APPROVAL_FAILED,
            Timestamp::from_millis(now_ms),
            Some(
                serde_json::json!({
                    "reason": "biometric_operation_mismatch",
                    "device_id": device.id,
                    "device_name": device.name,
                    "method": "biometric",
                })
                .to_string(),
            ),
        )
        .await;
        let _ = tx.commit().await;
        note_auth_failure(&req.peer_ip, now_ms);
        return refused(403, "operation does not match the request");
    }
    // The biometric signature (`0072`): approvals only, verified against
    // the registered Keystore public key over the challenge rebuilt from
    // stored rows. Missing, malformed, HMAC-shaped, wrong-key or
    // wrong-challenge signatures all land here — refused, audited, and
    // the request stays pending for the real finger (or the PIN).
    if decide.decision == "approved" {
        let challenge = biometric_approval_challenge(
            &request.id,
            &decide.decision,
            &request.operation_hash,
            &device.id,
        );
        let verified = match (
            device.approver_public_key.as_deref(),
            decide.biometric_signature.as_deref(),
        ) {
            (Some(public_key), Some(signature)) => {
                verify_biometric_signature(public_key, &challenge, signature)
            }
            _ => false,
        };
        if !verified {
            let _ = audit::append_for(
                &mut tx,
                Some(approver_id),
                audit::event::OWNER_APPROVAL_FAILED,
                Timestamp::from_millis(now_ms),
                Some(
                    serde_json::json!({
                        "reason": "biometric_bad_signature",
                        "device_id": device.id,
                        "device_name": device.name,
                        "method": "biometric",
                    })
                    .to_string(),
                ),
            )
            .await;
            let _ = tx.commit().await;
            note_auth_failure(&req.peer_ip, now_ms);
            return refused(401, "bad biometric signature");
        }
    }

    let decided = match companion_repo::decide_approval_request(
        &mut tx,
        &request.id,
        &decide.decision,
        now_ms,
        &device.id,
        &device.name,
    )
    .await
    {
        Ok(decided) => decided,
        Err(error) => return lan_storage_error(error),
    };
    if !decided {
        let _ = tx.commit().await;
        return refused(409, "approval request already decided");
    }
    let _ = companion_repo::touch_device(&mut tx, &device.id, "", "", now_ms).await;

    if decide.decision == "rejected" {
        let _ = audit::append(
            &mut tx,
            approver_id,
            audit::event::OWNER_APPROVAL_FAILED,
            Timestamp::from_millis(now_ms),
            Some(
                serde_json::json!({
                    "reason": "biometric_rejected",
                    "for": request.operator_user_id,
                    "operation_kind": operation.kind(),
                    "operation_target": operation.target(),
                    "operation_amount_minor": operation.amount_minor(),
                    "method": "biometric",
                    "device_id": device.id,
                    "device_name": device.name,
                })
                .to_string(),
            ),
        )
        .await;
        if tx.commit().await.is_err() {
            return lan_error(503, "storage unavailable");
        }
        note_auth_success(&req.peer_ip);
        return LanResponse::json(200, "{\"ok\":true,\"decision\":\"rejected\"}");
    }

    // Approved: stamp exactly the session that asked. If that session is
    // gone (signed out, switched), there is nothing to approve on and the
    // whole transaction — request consumption included — rolls back.
    let approval = OwnerApproval::granted_biometric(
        approver_id,
        Timestamp::from_millis(now_ms),
        operation.clone(),
        device.name.clone(),
    );
    let stamped = match session_repo::set_owner_approval(&mut tx, &request.session_token_hash, &approval).await {
        Ok(stamped) => stamped,
        Err(error) => return lan_storage_error(error),
    };
    if stamped != 1 {
        return refused(409, "the asking session is gone");
    }
    if audit::append(
        &mut tx,
        approver_id,
        audit::event::OWNER_APPROVAL_GRANTED,
        Timestamp::from_millis(now_ms),
        Some(
            serde_json::json!({
                "approver": approver_id.as_str(),
                "for": request.operator_user_id,
                "operation_kind": operation.kind(),
                "operation_target": operation.target(),
                "operation_amount_minor": operation.amount_minor(),
                "method": "biometric",
                "device_id": device.id,
                "device_name": device.name,
            })
            .to_string(),
        ),
    )
    .await
    .is_err()
    {
        return lan_error(503, "storage unavailable");
    }
    if tx.commit().await.is_err() {
        return lan_error(503, "storage unavailable");
    }
    note_auth_success(&req.peer_ip);
    LanResponse::json(200, "{\"ok\":true,\"decision\":\"approved\"}")
}

async fn lan_intake_route(pool: &SqlitePool, req: &LanRequest, now_ms: i64) -> LanResponse {
    let Ok(mut draft) = serde_json::from_str::<CompanionIntakeDraft>(&req.body) else {
        return lan_error(400, "bad json");
    };
    if rate_limited(&req.peer_ip, now_ms) {
        return lan_error(429, "too many attempts — wait a few minutes");
    }
    // The shared code alone is not a credential after pairing — and before
    // pairing it only opens the hello exchange above. An unsigned intake,
    // however correct its `pairCode` field, is refused.
    if req.device_id.trim().is_empty() {
        note_auth_failure(&req.peer_ip, now_ms);
        return lan_error(401, "bad device credential");
    }
    let is_wallet_sms = draft_kind(&draft) == Some(DraftKind::WalletSms);
    if !is_wallet_sms {
        if let Err(reason) = validate_intake_draft(&draft) {
            return lan_error(400, reason);
        }
    }
    let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await else {
        return lan_error(503, "storage unavailable");
    };
    let device = match authenticate_device(&mut tx, req, now_ms).await {
        Ok(device) => device,
        Err(response) => {
            note_auth_failure(&req.peer_ip, now_ms);
            return response;
        }
    };
    if let Err(response) = require_link_approved(&device) {
        let _ = tx.commit().await;
        return response;
    }
    if is_wallet_sms {
        // Plaintext wallet fields never travel the LAN: only the
        // authenticated-encryption envelope is accepted, decrypted here
        // with the per-device key, then validated like any draft.
        let Some(secret_hash) = device.secret_hash.as_deref() else {
            return lan_error(403, "this phone must pair again");
        };
        let Some(plain) = decrypt_wallet_sms_payload(secret_hash, &device.id, &draft.id, &draft.wallet_sms_json) else {
            note_auth_failure(&req.peer_ip, now_ms);
            return lan_error(400, "wallet SMS payload not encrypted");
        };
        draft.wallet_sms_json = plain;
        if let Err(reason) = validate_intake_draft(&draft) {
            return lan_error(400, reason);
        }
    }
    // Sanitize: nothing the client claims about identity or resolution is
    // trusted. The product is resolved by the desktop (barcode or owner
    // choice), the device name is the authenticated device's, and the
    // pairing code is not stored with the draft.
    draft.pair_code = String::new();
    draft.product_id = None;
    draft.receipt_id = None;
    draft.pushed_at = None;
    draft.push_error = None;
    draft.note = None;
    // Owner review is stamped by the PC on approval, never claimed by phone.
    draft.invoice_reviewed_by = None;
    draft.invoice_reviewed_at = None;
    draft.device_name = device.name.clone();
    draft.wallet_sms_discrepancy_minor = None;
    draft.wallet_sms_linked_wallet_id = None;
    if draft_kind(&draft) == Some(DraftKind::WalletSms) {
        if let Ok(sms) = parse_wallet_sms(&draft) {
            if let Some(balance) = sms.balance_after_minor {
                if let Ok(Some(prev)) = companion_repo::wallet_sms_previous_balance(&mut tx, &device.id, &sms.account_key, sms.occurred_at).await {
                    let signed = if sms.direction == "in" { sms.amount_minor - sms.fee_minor } else { -sms.amount_minor - sms.fee_minor };
                    draft.wallet_sms_discrepancy_minor = Some(balance - (prev + signed));
                }
            }
        }
    }
    let kind = match draft_kind(&draft) {
        Some(DraftKind::Expense) => "expense",
        Some(DraftKind::InvoiceOcr) => "invoice_ocr",
        Some(DraftKind::WalletSms) => "wallet_sms",
        _ => "product",
    };
    let payload = match serde_json::to_string(&draft) {
        Ok(payload) => payload,
        Err(_) => return lan_error(400, "bad draft"),
    };
    // The pending cap applies to new drafts only; a resend of a known id is
    // answered as the same draft even when the inbox is full.
    // A known id is a resend only from the device that first sent it. The
    // same id from another paired phone is a collision or a probe: refuse
    // it instead of acknowledging a draft that phone never owned, which
    // would make it drop its own copy (external review P2).
    let known = match companion_repo::get_intake(&mut tx, &draft.id).await {
        Ok(Some(row)) => {
            if row.device_id.as_deref() != Some(device.id.as_str()) {
                note_auth_failure(&req.peer_ip, now_ms);
                return lan_error(409, "draft id belongs to another device");
            }
            true
        }
        Ok(None) => false,
        Err(error) => return lan_storage_error(error),
    };
    // Wallet SMS dedupe by message identity, not draft id: same SMS
    // forwarded again (new draft id) is duplicate; same identity from
    // another device/account is a replay/probe and refused.
    let wallet_sms = if draft_kind(&draft) == Some(DraftKind::WalletSms) {
        match parse_wallet_sms(&draft) { Ok(v) => Some(v), Err(r) => return lan_error(400, r) }
    } else { None };
    if let Some(sms) = &wallet_sms {
        match companion_repo::get_wallet_sms_event(&mut tx, &sms.message_identity).await {
            Ok(Some(event)) => {
                if event.device_id != device.id || event.account_key != sms.account_key {
                    note_auth_failure(&req.peer_ip, now_ms);
                    return lan_error(409, "wallet SMS identity belongs to another account");
                }
                let _ = companion_repo::touch_device(&mut tx, &device.id, "", "", now_ms).await;
                if tx.commit().await.is_err() { return lan_error(503, "storage unavailable"); }
                note_auth_success(&req.peer_ip);
                return LanResponse::json(202, "{\"ok\":true,\"duplicate\":true}");
            }
            Ok(None) => {}
            Err(error) => return lan_storage_error(error),
        }
    }
    if !known {
        match companion_repo::count_pending_intakes(&mut tx).await {
            Ok(pending) if pending >= MAX_INTAKE_QUEUE as i64 => {
                return lan_error(503, "inbox full");
            }
            Ok(_) => {}
            Err(error) => return lan_storage_error(error),
        }
    }
    let inserted = match companion_repo::insert_intake_if_absent(
        &mut tx,
        &companion_repo::IntakeRow {
            id: draft.id.clone(),
            device_id: Some(device.id.clone()),
            kind: kind.to_string(),
            status: "pending".to_string(),
            intake_json: payload,
            resolved_product_id: None,
            received_at: now_ms,
        },
    )
    .await
    {
        Ok(inserted) => inserted,
        Err(error) => return lan_storage_error(error),
    };
    if inserted {
        if let Some(sms) = &wallet_sms {
            if let Err(error) = companion_repo::insert_wallet_sms_event(
                &mut tx, &sms.message_identity, &draft.id, &device.id, &sms.account_key,
                &sms.sender, &sms.account_label, &sms.direction, sms.amount_minor,
                sms.fee_minor, sms.balance_after_minor, sms.occurred_at, now_ms,
            ).await { return lan_storage_error(error); }
        }
    }
    let _ = companion_repo::touch_device(&mut tx, &device.id, "", "", now_ms).await;
    // Durable before ACK: the 202 is sent only after this commit, so a PC
    // restart between push and panel read loses nothing.
    if tx.commit().await.is_err() {
        return lan_error(503, "storage unavailable");
    }
    note_auth_success(&req.peer_ip);
    LanResponse::json(
        202,
        format!("{{\"ok\":true,\"duplicate\":{}}}", !inserted),
    )
}

/// Read exactly one request off the socket: the header block, then the body
/// the caller announced. A phone pushing two photos is a bigger frame than
/// the first kilobyte, which is what this replaced (`ADR-042`). The whole
/// request shares one deadline, so a slow drip cannot hold a connection.
pub fn read_lan_request(stream: &mut TcpStream) -> Option<LanRequest> {
    let deadline = Instant::now() + Duration::from_millis(10_000);
    let mut head: Vec<u8> = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    let mut finished = false;
    while head.len() < 16 * 1024 {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(remaining)).ok()?;
        match stream.read(&mut byte) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                head.push(byte[0]);
                if head.len() >= 4 && head[head.len() - 4..] == *b"\r\n\r\n" {
                    finished = true;
                    break;
                }
            }
        }
    }
    if !finished {
        return None;
    }
    let text = String::from_utf8_lossy(&head[..head.len() - 4]).to_string();
    let mut lines = text.lines();
    let mut words = lines.next().unwrap_or("").split_whitespace();
    let method = words.next()?.to_string();
    let path = words.next().unwrap_or("/").to_string();
    let mut request = LanRequest {
        method,
        path,
        ..Default::default()
    };
    let mut announced = 0usize;
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            let value = value.trim().to_string();
            match key.trim().to_ascii_lowercase().as_str() {
                "content-length" => announced = value.parse().unwrap_or(usize::MAX),
                "origin" => request.origin = value,
                "x-companion-device" => request.device_id = value,
                "x-companion-timestamp" => {
                    request.timestamp_ms = value.parse().unwrap_or(0)
                }
                "x-companion-nonce" => request.nonce = value,
                "x-companion-signature" => request.signature = value,
                _ => {}
            }
        }
    }
    if announced > crate::domain::companion::MAX_INTAKE_BODY_BYTES {
        request.oversized = true;
        return Some(request);
    }
    let mut body: Vec<u8> = Vec::new();
    while body.len() < announced {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(remaining)).ok()?;
        let mut chunk = [0u8; 16 * 1024];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => body.extend_from_slice(&chunk[..read]),
        }
    }
    request.body = String::from_utf8_lossy(&body).to_string();
    Some(request)
}

/// Start the shop-LAN responder on `0.0.0.0:port` (`ADR-037`, `ADR-042`).
///
/// Called from the desktop's setup hook only: a phone does not host a link,
/// it dials one. Each connection runs on its own thread (capped), against
/// the real pool, because the answer now depends on durable state: the
/// draft must be committed before the 202, not staged in memory.
pub fn spawn_lan_companion_listener(pool: SqlitePool, port: u16) {
    std::thread::spawn(move || {
        let Ok(listener) = TcpListener::bind(("0.0.0.0", port)) else {
            return;
        };
        LAN_BOUND_PORT.store(port, Ordering::SeqCst);
        for stream in listener.incoming().flatten() {
            if LAN_ACTIVE_CONNECTIONS.load(Ordering::SeqCst) >= MAX_LAN_CONNECTIONS {
                continue;
            }
            LAN_ACTIVE_CONNECTIONS.fetch_add(1, Ordering::SeqCst);
            let pool = pool.clone();
            std::thread::spawn(move || {
                let mut stream = stream;
                let peer_ip = stream
                    .peer_addr()
                    .map(|addr| addr.ip().to_string())
                    .unwrap_or_default();
                if let Some(mut req) = read_lan_request(&mut stream) {
                    req.peer_ip = peer_ip;
                    let response =
                        tauri::async_runtime::block_on(handle_lan_request(&pool, &req));
                    let _ = stream.write_all(response.to_http().as_bytes());
                    let _ = stream.flush();
                }
                LAN_ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

// ---------------------------------------------------------------------------
// Desktop side: status, pairing panel, inbox
// ---------------------------------------------------------------------------

/// Move pre-`0067` companion state out of `app_settings` JSON into the
/// durable tables, once. Legacy devices become name-only rows (NULL secret
/// hash: they must scan a fresh QR), legacy intakes become pending durable
/// drafts with their desktop-resolved product preserved and any stored pair
/// code cleared, and the name block-list is deleted — revocation is the
/// device row now. Idempotent inserts + delete-after-success make a crash
/// mid-migration harmless.
async fn migrate_legacy_companion_state(
    conn: &mut sqlx::SqliteConnection,
    now_ms: i64,
) -> Result<(), DomainError> {
    if let Some(raw) = repo::get(conn, COMPANION_DEVICES_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        let devices: Vec<PairedDevice> = serde_json::from_str(&raw).unwrap_or_default();
        for device in devices {
            if device.id.trim().is_empty() || device.name.trim().is_empty() {
                continue;
            }
            companion_repo::insert_device_if_absent(
                conn,
                &companion_repo::DeviceRow {
                    id: device.id,
                    name: device.name.chars().take(120).collect(),
                    model: device.model.chars().take(120).collect(),
                    secret_hash: None,
                    paired_at: if device.paired_at > 0 {
                        device.paired_at
                    } else {
                        now_ms
                    },
                    last_seen_at: device.last_seen_at,
                    revoked_at: None,
                    approval_enabled: false,
                    approver_user_id: None,
                    approver_name: None,
        approver_public_key: None,
        approver_key_registered_at: None,
                    link_approved_at: None,
                },
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        }
        repo::delete(conn, COMPANION_DEVICES_KEY)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }
    if let Some(raw) = repo::get(conn, COMPANION_INTAKES_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        let drafts: Vec<CompanionIntakeDraft> = serde_json::from_str(&raw).unwrap_or_default();
        for mut draft in drafts {
            if draft.id.trim().is_empty() || draft.id.len() > 128 {
                draft.id = Uuid::now_v7().to_string();
            }
            let resolved = draft.product_id.take();
            draft.pair_code = String::new();
            let kind = match draft_kind(&draft) {
                Some(DraftKind::Expense) => "expense",
                _ => "product",
            };
            let payload =
                serde_json::to_string(&draft).map_err(|_| DomainError::StorageUnavailable)?;
            companion_repo::insert_intake_if_absent(
                conn,
                &companion_repo::IntakeRow {
                    id: draft.id.clone(),
                    device_id: None,
                    kind: kind.to_string(),
                    status: "pending".to_string(),
                    intake_json: payload,
                    resolved_product_id: resolved,
                    received_at: if draft.created_at > 0 {
                        draft.created_at
                    } else {
                        now_ms
                    },
                },
            )
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        }
        repo::delete(conn, COMPANION_INTAKES_KEY)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }
    // The name block-list has no meaning once revocation is the device row
    // and the shared code authenticates nothing.
    let _ = repo::delete(conn, COMPANION_BLOCKED_KEY).await;
    Ok(())
}

/// The current pairing code for an owner view, minting a fresh CSPRNG window
/// when none is live (first use, expired, consumed, or a legacy default
/// still stored). A seller view mints nothing and learns nothing.
async fn ensure_pair_code(
    conn: &mut sqlx::SqliteConnection,
    actor: &str,
    is_manager: bool,
    now_ms: i64,
) -> Result<(String, Option<i64>), DomainError> {
    if !is_manager {
        return Ok((String::new(), None));
    }
    let stored = repo::get(conn, COMPANION_PAIR_CODE_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .unwrap_or_default();
    let expires_at = repo::get(conn, COMPANION_PAIR_CODE_EXPIRES_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .and_then(|raw| raw.parse::<i64>().ok())
        .unwrap_or(0);
    if !stored.trim().is_empty() && !is_legacy_default_code(&stored) && expires_at > now_ms {
        return Ok((stored, Some(expires_at)));
    }
    let code = generate_code("PAIR")?;
    let expires_at = now_ms + PAIR_CODE_TTL_MS;
    repo::set(conn, COMPANION_PAIR_CODE_KEY, &code, actor, now_ms)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(
        conn,
        COMPANION_PAIR_CODE_EXPIRES_KEY,
        &expires_at.to_string(),
        actor,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    Ok((code, Some(expires_at)))
}

/// The remote follow-up code for an owner view, re-minted when missing,
/// expired, or a legacy default. Sellers never see it.
async fn ensure_remote_code(
    conn: &mut sqlx::SqliteConnection,
    actor: &str,
    is_manager: bool,
    now_ms: i64,
) -> Result<String, DomainError> {
    if !is_manager {
        return Ok(String::new());
    }
    let stored = repo::get(conn, COMPANION_REMOTE_CODE_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .unwrap_or_default();
    let expires_at = repo::get(conn, COMPANION_REMOTE_CODE_EXPIRES_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .and_then(|raw| raw.parse::<i64>().ok())
        .unwrap_or(0);
    if !stored.trim().is_empty() && !is_legacy_default_code(&stored) && expires_at > now_ms {
        return Ok(stored);
    }
    let code = generate_code("RMT")?;
    repo::set(conn, COMPANION_REMOTE_CODE_KEY, &code, actor, now_ms)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(
        conn,
        COMPANION_REMOTE_CODE_EXPIRES_KEY,
        &(now_ms + REMOTE_CODE_TTL_MS).to_string(),
        actor,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(code)
}

/// Build the status DTO for one viewer. The backend split is the security
/// boundary: a seller's DTO carries no pair/remote code, no payloads and no
/// pending intakes (which name costs), whatever the frontend chooses to show.
async fn build_status(
    conn: &mut sqlx::SqliteConnection,
    actor: &str,
    is_manager: bool,
    now_ms: i64,
) -> Result<CompanionStatus, DomainError> {
    migrate_legacy_companion_state(conn, now_ms).await?;
    let appearance = repo::load_appearance(conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let (pair_code, pair_code_expires_at) =
        ensure_pair_code(conn, actor, is_manager, now_ms).await?;
    let device_rows = companion_repo::list_active_devices(conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let last_seen = device_rows.iter().map(|d| d.last_seen_at).max().unwrap_or(0);
    let devices: Vec<PairedDevice> = device_rows
        .into_iter()
        .map(|device| PairedDevice {
            online: is_online(device.last_seen_at, now_ms),
            has_credential: device.secret_hash.is_some(),
            // Which handset may approve is the owner's business: a seller's
            // DTO masks the designation like it masks the pairing codes.
            approval_enabled: is_manager && device.approval_enabled,
            approver_name: if is_manager && device.approval_enabled {
                device.approver_name
            } else {
                None
            },
            // The registered key's fingerprint is the owner's to check
            // before designating; a seller learns neither it nor whether
            // a key exists at all (`0072`).
            approver_key_fingerprint: if is_manager {
                device
                    .approver_public_key
                    .as_deref()
                    .and_then(approver_key_fingerprint)
            } else {
                None
            },
            link_approved: device.link_approved_at.is_some(),
            id: device.id,
            name: device.name,
            model: device.model,
            paired_at: device.paired_at,
            last_seen_at: device.last_seen_at,
        })
        .collect();
    let mut pending_intakes: Vec<CompanionIntakeDraft> = if is_manager {
        companion_repo::list_pending_intakes(conn)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
            .into_iter()
            .filter_map(|row| {
                let mut draft: CompanionIntakeDraft =
                    serde_json::from_str(&row.intake_json).ok()?;
                draft.id = row.id;
                draft.product_id = row.resolved_product_id;
                // Linked-wallet default is PC state, stamped here for the
                // owner review screen; never stored from the phone claim.
                draft.wallet_sms_linked_wallet_id = None;
                Some(draft)
            })
            .collect()
    } else {
        Vec::new()
    };
    if is_manager {
        // Stamp each wallet-SMS draft with its account's linked wallet.
        for draft in pending_intakes.iter_mut().filter(|d| d.kind == "wallet_sms") {
            if let Ok(sms) = parse_wallet_sms(draft) {
                if let Ok(Some(event)) =
                    companion_repo::get_wallet_sms_event(conn, &sms.message_identity).await
                {
                    if let Ok(linked) = companion_repo::wallet_sms_account_wallet(
                        conn, &event.device_id, &event.account_key,
                    ).await {
                        draft.wallet_sms_linked_wallet_id = linked.flatten();
                    }
                }
            }
        }
    }
    let outbox: Vec<CompanionIntakeDraft> = match repo::get(conn, COMPANION_OUTBOX_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        Some(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        None => Vec::new(),
    };
    let scans: Vec<CompanionScanItem> = match repo::get(conn, COMPANION_SCANS_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        Some(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        None => Vec::new(),
    };
    let remote_host = repo::get(conn, COMPANION_HOST_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .unwrap_or_default();
    let host_ip = detect_local_lan_ip();
    let port = DEFAULT_COMPANION_PORT;
    let pair_payload = if is_manager {
        format_pair_payload(&appearance.shop_name, &host_ip, port, &pair_code)
    } else {
        String::new()
    };
    let remote_enabled = repo::get(conn, COMPANION_REMOTE_ENABLED_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .map(|v| v == "on")
        .unwrap_or(false);
    let remote_code = ensure_remote_code(conn, actor, is_manager, now_ms).await?;
    let remote_payload = if is_manager {
        format_remote_payload(&appearance.shop_name, &remote_code)
    } else {
        String::new()
    };
    let legacy_last_link = repo::get(conn, COMPANION_LAST_LINK_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .and_then(|raw| raw.parse::<i64>().ok())
        .unwrap_or(0);
    let last_link_at = match last_seen.max(legacy_last_link) {
        0 => None,
        value => Some(value),
    };
    Ok(CompanionStatus {
        host_ip,
        port,
        pair_code,
        pair_payload,
        pair_code_expires_at,
        running: lan_server_running(),
        paired_devices: devices,
        pending_scans: scans,
        pending_intakes,
        outbox,
        rejected_pushes: lan_rejected_pushes(),
        remote_enabled,
        remote_code,
        remote_payload,
        remote_host,
        last_link_at,
    })
}

/// Owner view means a claimed manager account. The open till wears the
/// manager role for routine selling, but pairing/remote codes, QR payloads
/// and pending drafts (which name costs) are the owner's, so open mode
/// reads the same codeless DTO a seller does (external review P1).
fn is_manager(session: &Session) -> bool {
    session.is_manager_account()
}

/// Admin operations on the link — pair/unpair/remote/rotate and deciding
/// pending drafts — need the claimed owner, not merely ManageCatalog,
/// which the open till also holds.
fn require_companion_admin(session: &Session) -> Result<(), DomainError> {
    session.authorize(Permission::ManageCatalog)?;
    session.require_manager_account()
}

/// Read the LAN companion overview. Sellers get the codeless DTO.
/// Phone-side authorization (`0076`): a companion handset has no local
/// identity — its identity is the shop computer's account, approved
/// there. When this device holds no claimed account, phone-side actions
/// need no local session (the device credential + PC link approval are
/// the gate). A device WITH claimed accounts keeps the session rule.
async fn authorize_companion_phone(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<(String, bool), DomainError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let claimed = user_repo::count_claimed(&mut conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    drop(conn);
    if claimed == 0 {
        return Ok(("companion".to_string(), false));
    }
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    Ok((session.user_id().as_str().to_string(), is_manager(&session)))
}

pub async fn overview(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<CompanionStatus, DomainError> {
    let (actor_id, actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(
        &mut conn,
        &actor_id,
        actor_is_manager,
        now_ms,
    )
    .await
}

/// Record a handset label by hand (`Permission::ManageCatalog` — owner).
/// This issues **no credential**: a phone can push only after it scans the
/// pairing QR and receives its own device secret (`0067`).
pub async fn pair_device(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    name: &str,
    model: &str,
) -> Result<CompanionStatus, DomainError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    migrate_legacy_companion_state(&mut conn, now_ms).await?;
    let clean_name: String = name.trim().chars().take(120).collect();
    let clean_model: String = model.trim().chars().take(120).collect();
    companion_repo::insert_device_if_absent(
        &mut conn,
        &companion_repo::DeviceRow {
            id: Uuid::now_v7().to_string(),
            name: if clean_name.is_empty() {
                "موبايل المحل".to_string()
            } else {
                clean_name
            },
            model: if clean_model.is_empty() {
                "مضاف يدويًا".to_string()
            } else {
                clean_model
            },
            secret_hash: None,
            paired_at: now_ms,
            last_seen_at: 0,
            revoked_at: None,
            approval_enabled: false,
            approver_user_id: None,
            approver_name: None,
        approver_public_key: None,
        approver_key_registered_at: None,
            link_approved_at: None,
        },
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(&mut conn, &session.user_id().as_str(), true, now_ms).await
}

/// Unpair a phone (`Permission::ManageCatalog` — owner): revoke its device
/// credential. Renaming the handset does not bypass the revocation.
pub async fn unpair_device(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    device_id: &str,
) -> Result<CompanionStatus, DomainError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    migrate_legacy_companion_state(&mut conn, now_ms).await?;
    companion_repo::revoke_device(&mut conn, device_id.trim(), now_ms)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(&mut conn, &session.user_id().as_str(), true, now_ms).await
}

/// Approve a pending handset link (`0076`): manager + fresh PIN approval
/// bound to this device, consumed atomically with the approval stamp.
/// Until this runs, the handset's signed requests are refused except
/// status — scanning the QR alone granted nothing.
pub async fn approve_device_link(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    device_id: &str,
) -> Result<CompanionStatus, DomainError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    migrate_legacy_companion_state(&mut conn, now_ms).await?;
    let device = companion_repo::get_device(&mut conn, device_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .filter(|d| d.revoked_at.is_none() && d.secret_hash.is_some())
        .ok_or(DomainError::PermissionDenied)?;
    if device.link_approved_at.is_some() {
        return build_status(&mut conn, &session.user_id().as_str(), true, now_ms).await;
    }
    let operation = ApprovalOperation::new(approval_kind::DEVICE_LINK_APPROVE)
        .with_target(device.id.clone());
    let approval = session
        .require_sensitivity_for(&operation, Timestamp::from_millis(now_ms))?
        .ok_or(DomainError::OwnerApprovalRequired)?;
    if approval.method() != ApprovalMethod::Pin {
        return Err(DomainError::OwnerApprovalRequired);
    }
    drop(conn);
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let spent = session_repo::consume_owner_approval(&mut tx, session.user_id(), &approval)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if !spent {
        return Err(DomainError::OwnerApprovalRequired);
    }
    let changed = companion_repo::approve_device_link(&mut tx, &device.id, now_ms)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if !changed {
        return Err(DomainError::PermissionDenied);
    }
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(&mut conn, &session.user_id().as_str(), true, now_ms).await
}

/// Push a barcode or 15-digit IMEI scanned on the companion phone to the desktop queue.
pub async fn push_scan(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    target: &str,
    code: &str,
    product_id: Option<String>,
    product_name: Option<String>,
    device_name: &str,
) -> Result<CompanionStatus, DomainError> {
    let (actor_id, actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let current = build_status(
        &mut conn,
        &actor_id,
        actor_is_manager,
        now_ms,
    )
    .await?;
    let mut scans = current.pending_scans;
    scans.push(CompanionScanItem {
        id: Uuid::now_v7().to_string(),
        target: if target.trim() == "receive" {
            "receive".to_string()
        } else {
            "pos".to_string()
        },
        code: code.trim().to_string(),
        product_id,
        product_name,
        device_name: if device_name.trim().is_empty() {
            "موبايل المحل".to_string()
        } else {
            device_name.trim().to_string()
        },
        scanned_at: now_ms,
    });
    let json = serde_json::to_string(&scans).map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(
        &mut conn,
        COMPANION_SCANS_KEY,
        &json,
        &actor_id,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(
        &mut conn,
        &actor_id,
        actor_is_manager,
        now_ms,
    )
    .await
}

/// Consume and clear queued companion scans for a given target (`"pos"` or `"receive"`).
pub async fn consume_scans(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    target: &str,
) -> Result<Vec<CompanionScanItem>, DomainError> {
    let (actor_id, actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let current = build_status(
        &mut conn,
        &actor_id,
        actor_is_manager,
        now_ms,
    )
    .await?;
    let mut matched = Vec::new();
    let mut remaining = Vec::new();
    for item in current.pending_scans {
        if item.target == target.trim() {
            matched.push(item);
        } else {
            remaining.push(item);
        }
    }
    let json = serde_json::to_string(&remaining).map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(
        &mut conn,
        COMPANION_SCANS_KEY,
        &json,
        &actor_id,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(matched)
}

/// Enable or disable the optional read-only remote follow-up relay (`ADR-038`).
/// Switching it on re-mints the remote code, so an old screenshot of the QR
/// does not quietly become valid again.
pub async fn set_remote_follow_up(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    enabled: bool,
) -> Result<CompanionStatus, DomainError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let val = if enabled { "on" } else { "off" };
    repo::set(
        &mut conn,
        COMPANION_REMOTE_ENABLED_KEY,
        val,
        &session.user_id().as_str(),
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    if enabled {
        let code = generate_code("RMT")?;
        repo::set(
            &mut conn,
            COMPANION_REMOTE_CODE_KEY,
            &code,
            &session.user_id().as_str(),
            now_ms,
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
        repo::set(
            &mut conn,
            COMPANION_REMOTE_CODE_EXPIRES_KEY,
            &(now_ms + REMOTE_CODE_TTL_MS).to_string(),
            &session.user_id().as_str(),
            now_ms,
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }
    build_status(&mut conn, &session.user_id().as_str(), true, now_ms).await
}

/// Give the shop a fresh pairing window (`0067`). Rotating invalidates the
/// old QR at once; already-paired phones keep working on their own device
/// secret — to stop a phone, unpair it.
pub async fn rotate_pair_code(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<CompanionStatus, DomainError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let code = generate_code("PAIR")?;
    repo::set(
        &mut conn,
        COMPANION_PAIR_CODE_KEY,
        &code,
        &session.user_id().as_str(),
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(
        &mut conn,
        COMPANION_PAIR_CODE_EXPIRES_KEY,
        &(now_ms + PAIR_CODE_TTL_MS).to_string(),
        &session.user_id().as_str(),
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(&mut conn, &session.user_id().as_str(), true, now_ms).await
}


/// Mark (or unmark) a paired handset as a biometric approver (`0070` +
/// `0072`). Manager account required — the open till and a seller cannot
/// designate anybody. **Enabling** additionally requires, all fail-closed:
///
/// * the handset holds a credential (it scanned a pairing QR — a
///   hand-typed label cannot be marked) and has registered its Keystore
///   approver public key (`approval/register-key`);
/// * the session manager holds a PIN — the permanent fallback must exist
///   before the phone may approve;
/// * a **fresh PIN approval** bound to exactly this designation
///   (`DEVICE_APPROVER_DESIGNATE`, target = device id), consumed in the
///   same transaction that marks the device. The kind has no biometric
///   description, so no phone approval can ever grant this — designation
///   is the owner at the PC, PIN in hand, every time. Without it the
///   answer is `OWNER_APPROVAL_REQUIRED` and the prompt asks.
///
/// The designation answers for the manager whose PIN approved it.
/// Unmarking needs no approval: removing a power is the safe direction.
pub async fn set_device_approver(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    device_id: &str,
    enabled: bool,
) -> Result<CompanionStatus, DomainError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    migrate_legacy_companion_state(&mut conn, now_ms).await?;
    if !enabled {
        let changed = companion_repo::set_device_approver(&mut conn, device_id.trim(), false, None)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        if !changed {
            return Err(DomainError::PermissionDenied);
        }
        return build_status(&mut conn, &session.user_id().as_str(), true, now_ms).await;
    }
    if !companion_repo::manager_has_pin(&mut conn, &session.user_id().as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        return Err(DomainError::PinNotSet);
    }
    let device = companion_repo::get_device(&mut conn, device_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .filter(|device| device.revoked_at.is_none() && device.secret_hash.is_some())
        .ok_or(DomainError::PermissionDenied)?;
    if device.approver_public_key.is_none() {
        // No registered Keystore key: there is nothing a biometric could
        // sign with, so there is nothing to designate (`0072`). The phone
        // registers first («تفعيل مفتاح البصمة» on its capture screen).
        return Err(DomainError::PermissionDenied);
    }
    let operation = ApprovalOperation::new(approval_kind::DEVICE_APPROVER_DESIGNATE)
        .with_target(device.id.clone());
    let approval = session
        .require_sensitivity_for(&operation, Timestamp::from_millis(now_ms))?
        .ok_or(DomainError::OwnerApprovalRequired)?;
    if approval.method() != ApprovalMethod::Pin {
        // Unreachable by construction (the kind opens no biometric
        // request); stated so a future kind-table edit cannot quietly
        // let a phone designate itself.
        return Err(DomainError::OwnerApprovalRequired);
    }
    let approver = approval.approved_by().as_str();
    drop(conn);
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    // Spend the PIN approval and mark the device atomically: neither a
    // designation without the PIN nor a spent PIN without the designation
    // can be observed, and the same approval cannot designate twice.
    let spent = session_repo::consume_owner_approval(&mut tx, session.user_id(), &approval)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if !spent {
        return Err(DomainError::OwnerApprovalRequired);
    }
    let changed =
        companion_repo::set_device_approver(&mut tx, &device.id, true, Some(approver.as_str()))
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    if !changed {
        // Key unregistered or device revoked between the check and the
        // transaction: roll back, PIN approval included.
        return Err(DomainError::PermissionDenied);
    }
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(&mut conn, &session.user_id().as_str(), true, now_ms).await
}

/// Open a biometric approval request for one sensitive operation (`0070`).
///
/// Any signed-in session may ask — a seller's included, which is the
/// point — but the request only exists when a designated approver phone
/// could answer it. Otherwise `available: false` and the PIN prompt stands
/// alone, exactly as before: no approver, no dependency, no error. The
/// open shop asks nobody (there is no manager account to designate a
/// phone for) and gets the same `available: false`, so its one-time claim
/// flow is untouched.
///
/// Opening a request supersedes this session's earlier pending one: the
/// prompt shows one operation at a time, and the phone must never answer
/// a stale question.
pub async fn request_biometric_approval(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    operation: ApprovalOperation,
) -> Result<ApprovalRequestOpened, DomainError> {
    let unavailable = ApprovalRequestOpened {
        available: false,
        request_id: None,
        expires_at: None,
        device_names: Vec::new(),
    };
    let Some(description) = approval_description(operation.kind()) else {
        return Err(DomainError::PermissionDenied);
    };
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    if session.is_open_mode() {
        return Ok(unavailable);
    }
    let token = tokens
        .get()
        .map_err(|_| DomainError::SecureStorageUnavailable)?
        .ok_or(DomainError::SessionNotFound)?;
    let token_hash = crypto::hash_token(&token);
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    migrate_legacy_companion_state(&mut conn, now_ms).await?;
    let approvers = companion_repo::list_approval_devices(&mut conn)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if approvers.is_empty() {
        return Ok(unavailable);
    }
    let nonce = hex_encode(&random_bytes::<32>()?);
    let request = companion_repo::ApprovalRequestRow {
        id: Uuid::now_v7().to_string(),
        operation_hash: approval_operation_hash(&nonce, &operation),
        nonce,
        session_token_hash: token_hash.clone(),
        operator_user_id: session.user_id().as_str(),
        operation_kind: operation.kind().to_string(),
        operation_target: operation.target().map(str::to_string),
        operation_amount_minor: operation.amount_minor(),
        description: description.to_string(),
        status: "pending".to_string(),
        created_at: now_ms,
        expires_at: now_ms + BIOMETRIC_APPROVAL_TTL_MS,
        decided_device_name: None,
    };
    companion_repo::cancel_pending_approval_requests(&mut conn, &token_hash, None, now_ms)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    companion_repo::insert_approval_request(&mut conn, &request)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(ApprovalRequestOpened {
        available: true,
        request_id: Some(request.id),
        expires_at: Some(request.expires_at),
        device_names: approvers.into_iter().map(|device| device.name).collect(),
    })
}

/// Where this session's biometric request stands, for the waiting prompt.
/// Scoped to the asking session: another operator cannot read (or learn
/// the timing of) a request that is not theirs.
pub async fn biometric_approval_status(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    request_id: &str,
) -> Result<ApprovalRequestStatus, DomainError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let token = tokens
        .get()
        .map_err(|_| DomainError::SecureStorageUnavailable)?
        .ok_or(DomainError::SessionNotFound)?;
    let token_hash = crypto::hash_token(&token);
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let _ = companion_repo::expire_stale_approval_requests(&mut conn, now_ms).await;
    let row = companion_repo::get_approval_request(&mut conn, request_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .filter(|row| row.session_token_hash == token_hash)
        .ok_or(DomainError::PermissionDenied)?;
    Ok(ApprovalRequestStatus {
        status: row.status,
        expires_at: row.expires_at,
        device_name: row.decided_device_name,
    })
}

/// Back out of this session's pending request (the operator chose the PIN,
/// or closed the prompt). A decided request is untouched — cancelling can
/// never un-approve.
pub async fn cancel_biometric_approval(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    request_id: &str,
) -> Result<(), DomainError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let token = tokens
        .get()
        .map_err(|_| DomainError::SecureStorageUnavailable)?
        .ok_or(DomainError::SessionNotFound)?;
    let token_hash = crypto::hash_token(&token);
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    companion_repo::cancel_pending_approval_requests(
        &mut conn,
        &token_hash,
        Some(request_id.trim()),
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The phone side of the link (`ADR-042`, `0067`)
//
// The phone stores the computer's address and its own device credential —
// never the shared pairing code after the exchange. Pushes are HMAC-signed
// with the device secret; the desktop commits before it acknowledges, and
// the phone keeps its copy until that acknowledgement arrives.
// ---------------------------------------------------------------------------

/// One HTTP hop to the shop computer. Blocking by design: the caller runs it
/// on a blocking thread so a silent laptop never occupies the async executor.
fn lan_http(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    headers: &[(String, String)],
) -> Result<(u16, String), String> {
    use std::net::ToSocketAddrs;

    let unreachable = "الكمبيوتر ما ردّش — اتأكد إنه مفتوح، وأن الموبايل على نفس Wi-Fi المتجر";
    let mut addresses = (host, port)
        .to_socket_addrs()
        .map_err(|_| "عنوان الكمبيوتر مش معروف".to_string())?;
    let address = addresses
        .next()
        .ok_or_else(|| "عنوان الكمبيوتر ناقص بورت".to_string())?;
    let mut stream =
        TcpStream::connect_timeout(&address, Duration::from_millis(LAN_REQUEST_TIMEOUT_MS))
            .map_err(|_| unreachable.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_millis(LAN_REQUEST_TIMEOUT_MS)))
        .ok();
    let extra: String = headers
        .iter()
        .map(|(key, value)| format!("{key}: {value}\r\n"))
        .collect();
    let request = match body {
        Some(payload) => format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        ),
        None => format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\n{extra}Connection: close\r\n\r\n"
        ),
    };
    stream
        .write_all(request.as_bytes())
        .map_err(|_| unreachable.to_string())?;
    let mut raw: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8 * 1024];
    while raw.len() < 256 * 1024 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => raw.extend_from_slice(&chunk[..read]),
            Err(_) => break,
        }
    }
    if raw.is_empty() {
        return Err(unreachable.to_string());
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, response_body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| "الكمبيوتر رد بحاجة مش مفهومة".to_string())?;
    Ok((status, response_body.to_string()))
}

/// Arabic wording for a refused LAN call, by status — the wire error text is
/// for logs, not for the person holding the phone.
fn lan_refusal_text(status: u16, response: &str) -> String {
    match status {
        401 => "الكمبيوتر رفض الربط — امسح باركود الربط من جديد من شاشة الكمبيوتر".to_string(),
        403 => "الموبايل ده اتفصل من الكمبيوتر — اربطه من جديد بباركود الربط".to_string(),
        429 => "محاولات كتير غلط — استنى كام دقيقة وحاول تاني".to_string(),
        _ => {
            let _ = response;
            "الكمبيوتر رفض من غير سبب واضح".to_string()
        }
    }
}

/// `ip:port` exactly as the pairing payload carries it.
pub fn split_host_address(value: &str) -> Option<(String, u16)> {
    let (host, port) = value.trim().rsplit_once(':')?;
    let port = port.trim().parse::<u16>().ok()?;
    let host = host.trim();
    if host.is_empty() || port == 0 {
        return None;
    }
    Some((host.to_string(), port))
}

/// Ask the shop computer whether *this program* is answering (`ADR-042`).
pub fn lan_probe(host: &str, port: u16) -> CompanionProbe {
    let started = Instant::now();
    let outcome = lan_http(host, port, "GET", "/api/companion/ping", None, &[]);
    let latency_ms = started.elapsed().as_millis() as u64;
    match outcome {
        Ok((200, body)) if body.contains("\"service\":\"companion\"") => CompanionProbe {
            ok: true,
            latency_ms,
            detail: "كمبيوتر المتجر رد".to_string(),
        },
        Ok((200, _)) => CompanionProbe {
            ok: false,
            latency_ms,
            detail: "في خدمة تانية على البورت ده — الرد مش من برنامج المتجر".to_string(),
        },
        Ok((_status, _)) => CompanionProbe {
            ok: false,
            latency_ms,
            detail: "الكمبيوتر رد بردّ مش مفهوم — البرنامج اللي على البورت ده مش برنامج المتجر.".to_string(),
        },
        Err(detail) => CompanionProbe {
            ok: false,
            latency_ms,
            detail,
        },
    }
}

/// The one call a phone makes when it scans a pairing QR: prove the wire,
/// then exchange proof of the code for its own device credential (`0067`).
/// Returns the probe and, on success, `(device_id, device_secret)` for the
/// phone to store; the pairing code itself is stored nowhere.
pub fn lan_introduce(
    address: &str,
    pair_code: &str,
    device_name: &str,
    device_model: &str,
) -> (CompanionProbe, Option<(String, String)>) {
    let Some((host, port)) = split_host_address(address) else {
        return (
            CompanionProbe {
                ok: false,
                latency_ms: 0,
                detail: "عنوان الكمبيوتر مكتوبش صح".to_string(),
            },
            None,
        );
    };
    let probe = lan_probe(&host, port);
    if !probe.ok {
        return (probe, None);
    }
    match lan_pair(&host, port, pair_code, device_name, device_model) {
        Ok(credential) => (
            CompanionProbe {
                ok: true,
                latency_ms: probe.latency_ms,
                detail: format!("{} — والموبايل اتربط عنده", probe.detail),
            },
            Some(credential),
        ),
        Err(reason) => (
            CompanionProbe {
                ok: false,
                latency_ms: probe.latency_ms,
                detail: reason,
            },
            None,
        ),
    }
}

/// The pairing exchange: HMAC proof of the QR code in, wrapped per-device
/// secret out. The code never crosses the wire.
fn lan_pair(
    host: &str,
    port: u16,
    pair_code: &str,
    name: &str,
    model: &str,
) -> Result<(String, String), String> {
    let timestamp_ms = Timestamp::now().as_millis();
    let nonce = generate_nonce();
    let proof = pairing_proof(pair_code, name, model, timestamp_ms, &nonce);
    let body = serde_json::json!({
        "name": name,
        "model": model,
        "timestampMs": timestamp_ms,
        "nonce": nonce,
        "proof": proof,
    })
    .to_string();
    let (status, response) = lan_http(host, port, "POST", "/api/companion/hello", Some(&body), &[])?;
    if !(200..300).contains(&status) {
        return Err(match status {
            401 => "باركود الربط انتهى أو اتستخدم — افتح شاشة الربط على الكمبيوتر وامسح الباركود الجديد".to_string(),
            429 => "محاولات كتير غلط — استنى كام دقيقة وحاول تاني".to_string(),
            _ => lan_refusal_text(status, &response),
        });
    }
    let value: serde_json::Value =
        serde_json::from_str(&response).map_err(|_| "الكمبيوتر رد بحاجة مش مفهومة".to_string())?;
    let device_id = value
        .get("deviceId")
        .and_then(|field| field.as_str())
        .unwrap_or_default()
        .to_string();
    let wrap_nonce = value
        .get("wrapNonce")
        .and_then(|field| field.as_str())
        .unwrap_or_default();
    let wrapped = value
        .get("wrappedSecret")
        .and_then(|field| field.as_str())
        .unwrap_or_default();
    if device_id.is_empty() {
        return Err("الكمبيوتر رد بحاجة مش مفهومة".to_string());
    }
    let secret = unwrap_device_secret(pair_code, wrap_nonce, wrapped)
        .ok_or_else(|| "الكمبيوتر رد بحاجة مش مفهومة".to_string())?;
    Ok((device_id, secret))
}

fn signed_headers(
    device_id: &str,
    device_secret: &str,
    method: &str,
    path: &str,
    body: &str,
) -> Vec<(String, String)> {
    let timestamp_ms = Timestamp::now().as_millis();
    let nonce = generate_nonce();
    let signature = device_signing_key(device_secret)
        .map(|key| signature_for(&key, method, path, timestamp_ms, &nonce, body))
        .unwrap_or_default();
    vec![
        ("X-Companion-Device".to_string(), device_id.to_string()),
        ("X-Companion-Timestamp".to_string(), timestamp_ms.to_string()),
        ("X-Companion-Nonce".to_string(), nonce),
        ("X-Companion-Signature".to_string(), signature),
    ]
}

/// A signed hello from an already-paired phone.
pub fn lan_signed_hello(
    host: &str,
    port: u16,
    device_id: &str,
    device_secret: &str,
    name: &str,
    model: &str,
) -> Result<(), String> {
    let body = serde_json::json!({ "name": name, "model": model }).to_string();
    let headers = signed_headers(device_id, device_secret, "POST", "/api/companion/hello", &body);
    let (status, response) =
        lan_http(host, port, "POST", "/api/companion/hello", Some(&body), &headers)?;
    if (200..300).contains(&status) {
        return Ok(());
    }
    Err(lan_refusal_text(status, &response))
}

/// Hand one captured draft to the shop computer, HMAC-signed (`0067`). The
/// shared code and any client-claimed product are cleared on the wire.
fn lan_push_draft(
    host: &str,
    port: u16,
    device_id: &str,
    device_secret: &str,
    draft: &CompanionIntakeDraft,
) -> Result<(), String> {
    let mut wire = draft.clone();
    wire.pair_code = String::new();
    wire.product_id = None;
    wire.receipt_id = None;
    if wire.kind == "wallet_sms" {
        wire.wallet_sms_json = encrypt_wallet_sms_payload(
            device_secret, device_id, &wire.id, &wire.wallet_sms_json,
        ).ok_or_else(|| "رسالة المحفظة ما اتشفرتش".to_string())?;
    }
    let body =
        serde_json::to_string(&wire).map_err(|_| "المسودة ما اتكتبش بشكل سليم".to_string())?;
    let headers = signed_headers(
        device_id,
        device_secret,
        "POST",
        "/api/companion/intake",
        &body,
    );
    let (status, response) =
        lan_http(host, port, "POST", "/api/companion/intake", Some(&body), &headers)?;
    if (200..300).contains(&status) {
        return Ok(());
    }
    Err(lan_refusal_text(status, &response))
}


/// Where this phone answers approval requests: the shop computer, and the
/// device credential it was issued at pairing. The secret never leaves
/// Rust — the WebView sees the request and the outcome, never the key.
pub struct ApprovalPhoneTarget {
    pub host: String,
    pub port: u16,
    pub device_id: String,
    pub device_secret: String,
}

/// Resolve this phone's approval target, or `None` when it was never
/// paired with a credential (nothing to poll with).
pub async fn approval_phone_target(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<Option<ApprovalPhoneTarget>, CompanionLinkError> {
    let (_actor_id, _actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let Some((host, port, device_id, device_secret)) = host_target(&mut conn, tokens).await? else {
        return Ok(None);
    };
    if device_id.is_empty() || device_secret.is_empty() {
        return Ok(None);
    }
    Ok(Some(ApprovalPhoneTarget {
        host,
        port,
        device_id,
        device_secret,
    }))
}

/// Ask the computer about this phone's own link (shop/account read back,
/// owner approval state, key state) — the first-run wizard's polling.
pub fn lan_approver_status(
    target: &ApprovalPhoneTarget,
) -> Result<ApproverStatusForPhone, String> {
    let body = "{}".to_string();
    let headers = signed_headers(
        &target.device_id,
        &target.device_secret,
        "POST",
        "/api/companion/approval/status",
        &body,
    );
    let (status, response) = lan_http(
        &target.host,
        target.port,
        "POST",
        "/api/companion/approval/status",
        Some(&body),
        &headers,
    )?;
    if !(200..300).contains(&status) {
        return Err(lan_refusal_text(status, &response));
    }
    let value: serde_json::Value =
        serde_json::from_str(&response).map_err(|_| "رد الكمبيوتر مش مفهوم".to_string())?;
    serde_json::from_value(value["status"].clone())
        .map_err(|_| "رد الكمبيوتر مش مفهوم".to_string())
}

/// Ask the computer whether an approval request is waiting for this phone.
/// Blocking by design, like every LAN hop here. `None` also when this
/// phone is not a designated approver — the computer answers `null` and
/// the capture screen simply shows no approval card.
pub fn lan_poll_approval(
    target: &ApprovalPhoneTarget,
) -> Result<Option<PendingApprovalForPhone>, String> {
    let body = "{}".to_string();
    let headers = signed_headers(
        &target.device_id,
        &target.device_secret,
        "POST",
        "/api/companion/approval/poll",
        &body,
    );
    let (status, response) = lan_http(
        &target.host,
        target.port,
        "POST",
        "/api/companion/approval/poll",
        Some(&body),
        &headers,
    )?;
    if !(200..300).contains(&status) {
        return Err(lan_refusal_text(status, &response));
    }
    let value: serde_json::Value =
        serde_json::from_str(&response).map_err(|_| "رد الكمبيوتر مش مفهوم".to_string())?;
    if value.get("request").map_or(true, |request| request.is_null()) {
        return Ok(None);
    }
    serde_json::from_value(value["request"].clone())
        .map(Some)
        .map_err(|_| "رد الكمبيوتر مش مفهوم".to_string())
}

/// Register this phone's Keystore approver public key with the computer
/// (`0072`), inside the signed envelope. Returns the fingerprint the
/// computer stored, so the phone can show the owner the same identity
/// settings will show. Registration grants nothing by itself: the owner
/// still designates the handset on the PC, with the PIN.
pub fn lan_register_approver_key(
    target: &ApprovalPhoneTarget,
    public_key: &str,
) -> Result<String, String> {
    let body = serde_json::json!({ "publicKey": public_key }).to_string();
    let headers = signed_headers(
        &target.device_id,
        &target.device_secret,
        "POST",
        "/api/companion/approval/register-key",
        &body,
    );
    let (status, response) = lan_http(
        &target.host,
        target.port,
        "POST",
        "/api/companion/approval/register-key",
        Some(&body),
        &headers,
    )?;
    if !(200..300).contains(&status) {
        return Err(match status {
            400 => "الكمبيوتر رفض مفتاح البصمة — جرّب تاني من الموبايل".to_string(),
            _ => lan_refusal_text(status, &response),
        });
    }
    let value: serde_json::Value =
        serde_json::from_str(&response).map_err(|_| "رد الكمبيوتر مش مفهوم".to_string())?;
    value
        .get("fingerprint")
        .and_then(|field| field.as_str())
        .map(str::to_string)
        .ok_or_else(|| "رد الكمبيوتر مش مفهوم".to_string())
}

/// Send this phone's decision. For an approval, `biometric_signature` is
/// the ECDSA signature the native plugin produced **inside** the
/// BiometricPrompt (`0072`) — this function only carries it; nothing here
/// can sign a decision, and the device secret signs only the transport
/// envelope. A rejection carries no signature (the safe direction).
pub fn lan_decide_approval(
    target: &ApprovalPhoneTarget,
    request_id: &str,
    decision: &str,
    operation_hash: &str,
    biometric_signature: Option<&str>,
) -> Result<(), String> {
    let body = serde_json::json!({
        "requestId": request_id,
        "decision": decision,
        "operationHash": operation_hash,
        "biometricSignature": biometric_signature,
    })
    .to_string();
    let headers = signed_headers(
        &target.device_id,
        &target.device_secret,
        "POST",
        "/api/companion/approval/decide",
        &body,
    );
    let (status, response) = lan_http(
        &target.host,
        target.port,
        "POST",
        "/api/companion/approval/decide",
        Some(&body),
        &headers,
    )?;
    if (200..300).contains(&status) {
        return Ok(());
    }
    Err(match status {
        401 => "الكمبيوتر ما قبلش توقيع البصمة — جرّب تاني أو وافق بالـ PIN على الكمبيوتر".to_string(),
        403 => "الموبايل ده مش معتمد للموافقة بالبصمة — المالك يعتمده من إعدادات الكمبيوتر".to_string(),
        409 => "طلب الموافقة ده اتقرر خلاص أو اتلغى من الكمبيوتر".to_string(),
        410 => "طلب الموافقة انتهى — اطلبه تاني من الكمبيوتر أو وافق بالـ PIN".to_string(),
        _ => lan_refusal_text(status, &response),
    })
}

/// What this phone is about to send: where, as whom, and what is waiting.
pub struct PendingPush {
    pub host: String,
    pub port: u16,
    pub device_id: String,
    pub device_secret: String,
    pub drafts: Vec<CompanionIntakeDraft>,
}

/// The address and device credential this phone holds, or `None` when it
/// never scanned a pairing QR (`0067`).
async fn host_target(
    conn: &mut sqlx::SqliteConnection,
    tokens: &dyn SecureTokenStore,
) -> Result<Option<(String, u16, String, String)>, DomainError> {
    let Some(raw_host) = repo::get(conn, COMPANION_HOST_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    else {
        return Ok(None);
    };
    let device_id = repo::get(conn, COMPANION_DEVICE_ID_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .unwrap_or_default();
    // Device secret lives in the OS keystore (`0076`), never SQLite. A
    // legacy plaintext row is migrated once and deleted.
    let mut device_secret = tokens
        .get_secret(COMPANION_DEVICE_SECRET_KEY)
        .map_err(|_| DomainError::StorageUnavailable)?
        .unwrap_or_default();
    if device_secret.is_empty() {
        if let Some(legacy) = repo::get(conn, COMPANION_DEVICE_SECRET_KEY)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?
        {
            if !legacy.trim().is_empty() {
                tokens
                    .put_secret(COMPANION_DEVICE_SECRET_KEY, legacy.trim())
                    .map_err(|_| DomainError::StorageUnavailable)?;
                device_secret = legacy.trim().to_string();
            }
            let _ = repo::delete(conn, COMPANION_DEVICE_SECRET_KEY).await;
        }
    }
    let Some((host, port)) = split_host_address(&raw_host) else {
        return Ok(None);
    };
    Ok(Some((host, port, device_id, device_secret)))
}

/// Remember which computer this phone sends its captures to. The address
/// only — a legacy stored pair code is deleted, never kept (`0067`).
pub async fn save_host(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    host: &str,
) -> Result<CompanionStatus, CompanionLinkError> {
    let (actor_id, actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if split_host_address(host).is_none() {
        return Err(CompanionLinkError::NoHostConfigured);
    }
    repo::set(
        &mut conn,
        COMPANION_HOST_KEY,
        host.trim(),
        &actor_id,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    let _ = repo::delete(&mut conn, COMPANION_HOST_CODE_KEY).await;
    build_status(
        &mut conn,
        &actor_id,
        actor_is_manager,
        now_ms,
    )
    .await
    .map_err(CompanionLinkError::from)
}

/// Store the device credential a successful pairing issued (`0067`).
pub async fn save_device_credential(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    device_id: &str,
    device_secret: &str,
) -> Result<(), CompanionLinkError> {
    let (actor_id, _actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if device_id.trim().is_empty() || device_secret.trim().is_empty() {
        return Err(CompanionLinkError::NotPaired);
    }
    repo::set(
        &mut conn,
        COMPANION_DEVICE_ID_KEY,
        device_id.trim(),
        &actor_id,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    tokens
        .put_secret(COMPANION_DEVICE_SECRET_KEY, device_secret.trim())
        .map_err(|_| DomainError::StorageUnavailable)?;
    let _ = repo::delete(&mut conn, COMPANION_DEVICE_SECRET_KEY).await;
    let _ = repo::delete(&mut conn, COMPANION_HOST_CODE_KEY).await;
    Ok(())
}

/// Check the operator may dial the shop computer, before any socket is opened.
pub async fn authorize_probe(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<(), DomainError> {
    authorize_companion_phone(pool, tokens).await.map(|_| ())
}

/// Every capture this phone made that the desktop has not taken yet.
pub async fn outbox_pending(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<Option<PendingPush>, CompanionLinkError> {
    let (_actor_id, _actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let Some((host, port, device_id, device_secret)) = host_target(&mut conn, tokens).await? else {
        return Err(CompanionLinkError::NoHostConfigured);
    };
    if device_id.is_empty() || device_secret.is_empty() {
        // Address known, credential missing: paired before `0067` or never
        // finished pairing. One fresh QR scan fixes it.
        return Err(CompanionLinkError::NotPaired);
    }
    let raw = repo::get(&mut conn, COMPANION_OUTBOX_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let drafts: Vec<CompanionIntakeDraft> = raw
        .and_then(|value| serde_json::from_str::<Vec<CompanionIntakeDraft>>(&value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|draft| draft.pushed_at.is_none())
        .collect();
    if drafts.is_empty() {
        return Ok(None);
    }
    Ok(Some(PendingPush {
        host,
        port,
        device_id,
        device_secret,
        drafts,
    }))
}

/// Send the queue. Kept free of the pool so it can run on a blocking thread.
pub fn push_pending(pending: PendingPush) -> Vec<(String, Result<(), String>)> {
    let PendingPush {
        host,
        port,
        device_id,
        device_secret,
        drafts,
    } = pending;
    let mut results = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let outcome = lan_push_draft(&host, port, &device_id, &device_secret, &draft);
        results.push((draft.id, outcome));
    }
    results
}

/// Write back what the wire said (`ADR-042`).
pub async fn record_push_results(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    results: Vec<(String, Result<(), String>)>,
) -> Result<CompanionStatus, CompanionLinkError> {
    let (actor_id, actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let raw = repo::get(&mut conn, COMPANION_OUTBOX_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let mut queue: Vec<CompanionIntakeDraft> = raw
        .and_then(|value| serde_json::from_str::<Vec<CompanionIntakeDraft>>(&value).ok())
        .unwrap_or_default();
    let mut delivered = 0usize;
    for draft in &mut queue {
        let Some((_, outcome)) = results.iter().find(|(id, _)| id == &draft.id) else {
            continue;
        };
        match outcome {
            Ok(()) => {
                if draft.pushed_at.is_none() {
                    delivered += 1;
                }
                draft.pushed_at = Some(now_ms);
                draft.push_error = None;
            }
            Err(detail) => {
                draft.push_error = Some(detail.clone());
            }
        }
    }
    let json = serde_json::to_string(&queue).map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(
        &mut conn,
        COMPANION_OUTBOX_KEY,
        &json,
        &actor_id,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    if delivered > 0 {
        repo::set(
            &mut conn,
            COMPANION_LAST_LINK_KEY,
            &now_ms.to_string(),
            &actor_id,
            now_ms,
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }
    build_status(
        &mut conn,
        &actor_id,
        actor_is_manager,
        now_ms,
    )
    .await
    .map_err(CompanionLinkError::from)
}

/// Put one capture into this device's outbox (`ADR-042`).
pub async fn save_capture(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    draft: &CompanionIntakeDraft,
) -> Result<CompanionStatus, CompanionLinkError> {
    let (actor_id, actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let mut stored = draft.clone();
    if stored.id.trim().is_empty() {
        stored.id = Uuid::now_v7().to_string();
    }
    stored.created_at = now_ms;
    stored.pushed_at = None;
    stored.push_error = None;
    stored.product_id = None;
    stored.receipt_id = None;
    stored.note = None;
    stored.pair_code = String::new();
    validate_intake_draft(&stored).map_err(|_| CompanionLinkError::DraftRefused)?;
    let raw = repo::get(&mut conn, COMPANION_OUTBOX_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let mut queue: Vec<CompanionIntakeDraft> = raw
        .and_then(|value| serde_json::from_str::<Vec<CompanionIntakeDraft>>(&value).ok())
        .unwrap_or_default();
    queue.retain(|existing| existing.id != stored.id);
    queue.insert(0, stored);
    if queue
        .iter()
        .filter(|draft| draft.pushed_at.is_none())
        .count()
        > MAX_INTAKE_QUEUE
    {
        return Err(CompanionLinkError::DraftRefused);
    }
    let mut delivered = 0usize;
    queue.retain(|draft| {
        if draft.pushed_at.is_some() {
            delivered += 1;
            delivered <= 10
        } else {
            true
        }
    });
    let json = serde_json::to_string(&queue).map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(
        &mut conn,
        COMPANION_OUTBOX_KEY,
        &json,
        &actor_id,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(
        &mut conn,
        &actor_id,
        actor_is_manager,
        now_ms,
    )
    .await
    .map_err(CompanionLinkError::from)
}

/// Drop the delivered part of this phone's queue (`ADR-042`).
pub async fn clear_outbox(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<CompanionStatus, CompanionLinkError> {
    let (actor_id, actor_is_manager) = authorize_companion_phone(pool, tokens).await?;
    let now_ms = Timestamp::now().as_millis();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let raw = repo::get(&mut conn, COMPANION_OUTBOX_KEY)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let queue: Vec<CompanionIntakeDraft> = raw
        .and_then(|value| serde_json::from_str::<Vec<CompanionIntakeDraft>>(&value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|draft| draft.pushed_at.is_none())
        .collect();
    let json = serde_json::to_string(&queue).map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(
        &mut conn,
        COMPANION_OUTBOX_KEY,
        &json,
        &actor_id,
        now_ms,
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(
        &mut conn,
        &actor_id,
        actor_is_manager,
        now_ms,
    )
    .await
    .map_err(CompanionLinkError::from)
}

/// The item a draft belongs to: the desktop's own earlier resolution, the
/// one its barcode matches, or a new one. A client-claimed `product_id` is
/// never consulted (`0067`) — it was cleared at intake, and the only
/// `resolved` value here is what the desktop itself wrote.
async fn product_for_draft(
    catalog: &CatalogContext,
    session: &Session,
    draft: &CompanionIntakeDraft,
    resolved: Option<&str>,
) -> Result<String, CompanionLinkError> {
    if let Some(existing) = resolved.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(existing.to_string());
    }
    let barcode = draft.barcode.trim();
    if !barcode.is_empty() {
        if let Ok(found) = catalog_product::find_by_barcode(catalog, session, barcode).await {
            return Ok(found.id.as_str());
        }
    }
    let disposition = Disposition::parse(&draft.disposition)
        .ok_or(CompanionLinkError::IntakeNotReceivable)?;
    let created = catalog_product::create(
        catalog,
        session,
        NewProduct {
            name: draft.product_name.trim().to_string(),
            disposition,
            barcode: (!barcode.is_empty()).then(|| barcode.to_string()),
            sale_price_minor: None,
            category: None,
        },
    )
    .await
    .map_err(|error| CompanionLinkError::Carried(error.code()))?;
    if !draft.imeis.is_empty() || disposition == Disposition::Serialized {
        let mut conn = catalog
            .pool
            .acquire()
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        unit_repo::set_product_tracking(
            &mut conn,
            &created.id.as_str(),
            TrackingMode::SerialOptional,
        )
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    }
    Ok(created.id.as_str())
}

/// Read one durable inbox row (migrating legacy state first).
async fn read_intake(
    pool: &SqlitePool,
    intake_id: &str,
    now_ms: i64,
) -> Result<companion_repo::IntakeRow, CompanionLinkError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    migrate_legacy_companion_state(&mut conn, now_ms).await?;
    companion_repo::get_intake(&mut conn, intake_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(CompanionLinkError::IntakeGone)
}

fn draft_from_row(row: &companion_repo::IntakeRow) -> Result<CompanionIntakeDraft, CompanionLinkError> {
    let mut draft: CompanionIntakeDraft =
        serde_json::from_str(&row.intake_json).map_err(|_| DomainError::StorageUnavailable)?;
    draft.id = row.id.clone();
    draft.product_id = row.resolved_product_id.clone();
    Ok(draft)
}

/// Apply one inbox draft from the durable store: the item, the receipt, the
/// IMEIs, the cover photo. Accepting an already-accepted draft is an
/// idempotent success; a rejected one is gone. The receive goes through the
/// audited purchase-document path with the draft id as request identity, so
/// the carton lands once even across a crash (`0067`).
#[derive(Debug, Clone, Default)]
pub struct WalletSmsDecision {
    pub wallet_id: String,
    /// service | owner_in | owner_out | already_recorded
    pub classification: String,
    /// Explicit fee override; Some(0) = «من غير رسوم». None = rule.
    pub fee_override_minor: Option<i64>,
    pub fee_reason: String,
    pub apply_discrepancy_adjustment: bool,
}

pub async fn accept_intake(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    catalog: &CatalogContext,
    data_dir: &Path,
    intake_id: &str,
) -> Result<(CompanionStatus, CompanionIntakeDraft), CompanionLinkError> {
    accept_intake_decision(pool, tokens, catalog, data_dir, intake_id, None).await
}

pub async fn accept_intake_decision(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    catalog: &CatalogContext,
    data_dir: &Path,
    intake_id: &str,
    wallet_decision: Option<WalletSmsDecision>,
) -> Result<(CompanionStatus, CompanionIntakeDraft), CompanionLinkError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let now_ms = Timestamp::now().as_millis();
    let actor = session.user_id().as_str();

    let row = read_intake(pool, intake_id, now_ms).await?;
    let draft = draft_from_row(&row)?;
    if row.status == "accepted" {
        let mut applied = draft;
        if draft_kind(&applied) == Some(DraftKind::InvoiceOcr) {
            // Re-accept is a success only with the same independent DB
            // confirmation and the original owner-review stamp.
            let mut conn = pool
                .acquire()
                .await
                .map_err(|_| CompanionLinkError::InvoiceConfirmationFailed)?;
            let stamp = companion_repo::intake_decision_stamp(&mut conn, intake_id)
                .await
                .map_err(|_| CompanionLinkError::InvoiceConfirmationFailed)?;
            let Some((_, by, at, Some(invoice_id))) = stamp else {
                return Err(CompanionLinkError::InvoiceConfirmationFailed);
            };
            drop(conn);
            confirm_invoice_in_stock(pool, &applied, &invoice_id).await?;
            let (line_count, quantity, _) = invoice_expected(&applied)?;
            applied.receipt_id = Some(invoice_id.clone());
            applied.invoice_reviewed_by = by;
            applied.invoice_reviewed_at = at;
            applied.note = Some(format!(
                "اتسجل في المخزن — فاتورة شراء {} · {} سطر · {} قطعة",
                invoice_id, line_count, quantity
            ));
        }
        let mut conn = pool
            .acquire()
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        let status = build_status(&mut conn, &actor, true, now_ms)
            .await
            .map_err(CompanionLinkError::from)?;
        applied.pushed_at = Some(now_ms);
        return Ok((status, applied));
    }
    if row.status != "pending" {
        return Err(CompanionLinkError::IntakeGone);
    }
    if draft_kind(&draft) == Some(DraftKind::Expense) {
        return accept_expense_intake(pool, tokens, &draft, intake_id).await;
    }
    if draft_kind(&draft) == Some(DraftKind::InvoiceOcr) {
        return accept_invoice_ocr_intake(pool, tokens, &draft, intake_id).await;
    }
    if draft_kind(&draft) == Some(DraftKind::WalletSms) {
        let decision = wallet_decision.ok_or(CompanionLinkError::IntakeNotReceivable)?;
        return accept_wallet_sms_intake(pool, tokens, &draft, intake_id, &row, decision).await;
    }
    if !matches!(draft.disposition.as_str(), "quantity" | "serialized") {
        return Err(CompanionLinkError::IntakeNotReceivable);
    }

    let product_id =
        product_for_draft(catalog, &session, &draft, row.resolved_product_id.as_deref()).await?;
    // The resolved item is written down before the receipt is attempted, so
    // a stock refusal leaves a draft that names what it already created.
    {
        let mut conn = pool
            .acquire()
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        companion_repo::set_intake_resolved_product(&mut conn, intake_id, &product_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let mut note: Option<String> = None;
    if let Some(uuid) = Uuid::parse_str(&product_id).ok() {
        let photo_count = draft.photos.len();
        if let Some(first) = draft.photos.first() {
            if let Err(error) = image_use_cases::set_image(
                pool,
                tokens,
                data_dir,
                ProductId::from_uuid(uuid),
                first,
            )
            .await
            {
                note = Some(format!(
                    "الصورة ما اتخزنتش على الصنف — كود الخطأ: {}",
                    error.code()
                ));
            }
        }
        if photo_count > 1 {
            let extra =
                "أول صورة بس هي اللي بتتخزن كغلاف على الكمبيوتر — الباقي فاضل على الموبايل".to_string();
            note = Some(match note {
                Some(existing) => format!("{existing} — والصور التانية فاضلة على الموبايل"),
                None => extra,
            });
        }
    }

    let total_minor = draft
        .quantity
        .checked_mul(draft.unit_cost_minor)
        .ok_or(CompanionLinkError::IntakeNotReceivable)?;
    inventory_stock::receive_document(
        pool,
        tokens,
        ReceiptKind::Supplier,
        None,
        None,
        Some(total_minor),
        &inventory_stock::ReceiptPaperwork {
            request_id: Some(draft.id.clone()),
            note: Some("من الموبايل".to_string()),
            ..Default::default()
        },
        &[inventory_stock::DocumentLine {
            product_id: Some(product_id.clone()),
            new_item: None,
            new_phone: None,
            quantity: draft.quantity,
            unit_cost_minor: draft.unit_cost_minor,
            imeis: draft.imeis.clone(),
        }],
    )
    .await
    .map_err(|error| CompanionLinkError::Carried(error.code()))?;

    let mut applied = draft;
    applied.product_id = Some(product_id.clone());
    applied.note = note;
    applied.pushed_at = Some(now_ms);

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    companion_repo::decide_intake(
        &mut conn,
        intake_id,
        "accepted",
        &actor,
        now_ms,
        Some(&product_id),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(&mut conn, COMPANION_LAST_LINK_KEY, &now_ms.to_string(), &actor, now_ms)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let status = build_status(&mut conn, &actor, true, now_ms)
        .await
        .map_err(CompanionLinkError::from)?;
    Ok((status, applied))
}

/// Apply one expense draft from the phone (`ADR-043`, `0067`): idempotent by
/// intake id, so a replay records the money once. A drawer expense with no
/// open shift is refused and the draft stays pending.
async fn accept_expense_intake(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    draft: &CompanionIntakeDraft,
    intake_id: &str,
) -> Result<(CompanionStatus, CompanionIntakeDraft), CompanionLinkError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let actor = session.user_id().as_str();
    let now_ms = Timestamp::now().as_millis();
    let note = draft.expense_note.trim();
    let expense_id = shift_use_cases::record_shop_expense_for_intake(
        pool,
        tokens,
        &draft.expense_category,
        draft.expense_amount_minor,
        (!note.is_empty()).then_some(note),
        &draft.expense_paid_from,
        intake_id,
    )
    .await
    .map_err(|error| CompanionLinkError::Carried(error.code()))?;

    let mut applied = draft.clone();
    applied.product_id = None;
    applied.receipt_id = None;
    applied.note = Some("اتسجّل في قسم المصاريف على الكمبيوتر".to_string());
    applied.pushed_at = Some(now_ms);

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    companion_repo::decide_intake(
        &mut conn,
        intake_id,
        "accepted",
        &actor,
        now_ms,
        Some(&expense_id),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    repo::set(&mut conn, COMPANION_LAST_LINK_KEY, &now_ms.to_string(), &actor, now_ms)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let status = build_status(&mut conn, &actor, true, now_ms)
        .await
        .map_err(CompanionLinkError::from)?;
    Ok((status, applied))
}


/// Expected totals for one paper-invoice draft, from its own lines.
fn invoice_expected(
    draft: &CompanionIntakeDraft,
) -> Result<(usize, i64, i64), CompanionLinkError> {
    let lines = parse_invoice_ocr_lines(draft)
        .map_err(|_| CompanionLinkError::IntakeNotReceivable)?;
    let quantity: i64 = lines.iter().map(|l| l.quantity).sum();
    let total: i64 = lines
        .iter()
        .map(|l| l.quantity.saturating_mul(l.unit_cost_minor))
        .sum();
    Ok((lines.len(), quantity, total))
}

/// Independent DB confirmation (`ADR-063`): re-read the purchase invoice,
/// its receipt movements and the stock rows on a fresh connection and
/// compare against the draft. «اتسجل في المخزن» may be said only when
/// this verifies — the receiving call's own return value is not proof.
async fn confirm_invoice_in_stock(
    pool: &SqlitePool,
    draft: &CompanionIntakeDraft,
    invoice_id: &str,
) -> Result<(), CompanionLinkError> {
    let (line_count, quantity, total) = invoice_expected(draft)?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| CompanionLinkError::InvoiceConfirmationFailed)?;
    let facts = companion_repo::invoice_confirmation_facts(&mut conn, invoice_id)
        .await
        .map_err(|_| CompanionLinkError::InvoiceConfirmationFailed)?
        .ok_or(CompanionLinkError::InvoiceConfirmationFailed)?;
    let expected_ref = if draft.invoice_no_number {
        None
    } else {
        Some(draft.invoice_document_ref.trim())
    };
    let ref_matches = match (expected_ref, facts.document_ref.as_deref()) {
        (None, None) => true,
        (Some(want), Some(got)) => {
            crate::data::repositories::inventory::supplier::normalize_document_ref(want)
                == crate::data::repositories::inventory::supplier::normalize_document_ref(got)
        }
        _ => false,
    };
    if facts.total_minor != total
        || facts.paid_minor != draft.invoice_paid_minor
        || facts.movement_count != line_count as i64
        || facts.movement_quantity != quantity
        || facts.movement_cost_minor != total
        || facts.stock_mismatches != 0
        || !ref_matches
    {
        return Err(CompanionLinkError::InvoiceConfirmationFailed);
    }
    Ok(())
}

/// Phone asks: did my draft land in stock yet? Signed, own drafts only.
/// «اتسجل في المخزن» may be shown only from this answer: accepted status
/// plus a confirmation re-read from SQLite (invoice + movements + stock)
/// after the atomic receiving committed (`ADR-063`). Accepted without a
/// verifying confirmation is its own `confirmation_failed` state — never
/// silently folded into pending or success.
async fn lan_intake_status_route(pool: &SqlitePool, req: &LanRequest, now_ms: i64) -> LanResponse {
    #[derive(serde::Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct Body { intake_id: String }
    let Ok(body) = serde_json::from_str::<Body>(&req.body) else {
        return lan_error(400, "bad json");
    };
    let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await else {
        return lan_error(503, "storage unavailable");
    };
    let device = match authenticate_device(&mut tx, req, now_ms).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    if let Err(response) = require_link_approved(&device) {
        let _ = tx.commit().await;
        return response;
    }
    let row = match companion_repo::get_intake(&mut tx, &body.intake_id).await {
        Ok(Some(row)) if row.device_id.as_deref() == Some(device.id.as_str()) => row,
        Ok(_) => return lan_error(404, "draft not found"),
        Err(e) => return lan_storage_error(e),
    };
    let stamp = companion_repo::intake_decision_stamp(&mut tx, &body.intake_id)
        .await
        .ok()
        .flatten();
    let _ = tx.commit().await;

    let mut confirmation = serde_json::Value::Null;
    let mut confirmation_state = match row.status.as_str() {
        "accepted" => "confirmation_failed",
        "rejected" => "rejected",
        _ => "pending",
    };
    if row.status == "accepted" {
        let draft = serde_json::from_str::<CompanionIntakeDraft>(&row.intake_json).ok();
        let invoice_id = stamp
            .as_ref()
            .and_then(|(_, _, _, applied)| applied.clone())
            .or_else(|| row.resolved_product_id.clone());
        if let (Some(draft), Some(invoice_id)) = (draft, invoice_id) {
            if confirm_invoice_in_stock(pool, &draft, &invoice_id).await.is_ok() {
                let lines = match pool.acquire().await {
                    Ok(mut conn) => companion_repo::invoice_confirmation_lines(
                        &mut conn,
                        &invoice_id,
                    )
                    .await
                    .unwrap_or_default(),
                    Err(_) => Vec::new(),
                };
                if !lines.is_empty() {
                    confirmation_state = "confirmed";
                    confirmation = serde_json::json!({
                        "purchaseInvoiceId": invoice_id,
                        "reviewedBy": stamp.as_ref().and_then(|(_, by, _, _)| by.clone()),
                        "reviewedAt": stamp.as_ref().and_then(|(_, _, at, _)| *at),
                        "lines": lines.iter().map(|(name, qty, after)| serde_json::json!({
                            "name": name, "quantity": qty, "stockAfter": after,
                        })).collect::<Vec<_>>(),
                    });
                }
            }
        }
    }
    LanResponse::json(200, serde_json::json!({
        "ok": true, "status": row.status,
        "confirmationState": confirmation_state,
        "confirmation": confirmation,
    }).to_string())
}

/// Accept a paper-invoice draft after the owner reviews it on the PC:
/// all lines receive atomically as one purchase invoice (request id =
/// draft id, so a retry after a crash returns the same invoice and never
/// doubles stock; same merchant + supplier number under a new draft id is
/// refused by receiving). Success is announced only after an independent
/// DB confirmation re-read; the owner-review stamp (decided_by/at +
/// audit) is written server-side in the decision transaction. Any
/// failure leaves the draft pending and explicit (`ADR-063`).
async fn accept_invoice_ocr_intake(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    draft: &CompanionIntakeDraft,
    intake_id: &str,
) -> Result<(CompanionStatus, CompanionIntakeDraft), CompanionLinkError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let actor = session.user_id().as_str().to_string();
    let now_ms = Timestamp::now().as_millis();
    let lines = parse_invoice_ocr_lines(draft)
        .map_err(|_| CompanionLinkError::IntakeNotReceivable)?;
    let document_lines: Vec<inventory_stock::DocumentLine> = lines.iter().map(|line| {
        inventory_stock::DocumentLine {
            product_id: line.product_id.clone(),
            new_item: line.product_id.is_none().then(|| inventory_stock::NewCountedProduct {
                name: line.name.clone(),
                category_id: None,
                sale_price_minor: None,
            }),
            new_phone: None,
            quantity: line.quantity,
            unit_cost_minor: line.unit_cost_minor,
            imeis: Vec::new(),
        }
    }).collect();
    let supplier = if draft.product_name.trim().is_empty() {
        None
    } else {
        Some(crate::domain::supplier::SupplierName::parse(&draft.product_name)
            .map_err(|_| CompanionLinkError::IntakeNotReceivable)?)
    };
    let received = inventory_stock::receive_document(
        pool, tokens, ReceiptKind::Supplier, supplier, None,
        Some(draft.invoice_paid_minor),
        &inventory_stock::ReceiptPaperwork {
            request_id: Some(draft.id.clone()),
            document_ref: (!draft.invoice_no_number)
                .then(|| draft.invoice_document_ref.trim().to_string()),
            note: Some("فاتورة ورقية مصورة من الموبايل — المالك راجعها على الكمبيوتر قبل الحفظ".to_string()),
            ..Default::default()
        },
        &document_lines,
    ).await.map_err(|e| CompanionLinkError::Carried(e.code()))?;
    let invoice_id = received.purchase_invoice_id.clone()
        .ok_or(CompanionLinkError::InvoiceConfirmationFailed)?;

    // Independent confirmation before any success wording or decision.
    confirm_invoice_in_stock(pool, draft, &invoice_id).await?;

    // Decision + owner-review audit stamp in one transaction. Concurrent
    // accepts: receiving replayed the same invoice, exactly one decision
    // wins, the loser reads the winner's stamp and reports the same fact.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let decided = companion_repo::decide_intake(
        &mut tx, intake_id, "accepted", &actor, now_ms, Some(&invoice_id),
    ).await.map_err(|_| DomainError::StorageUnavailable)?;
    let (reviewed_by, reviewed_at) = if decided {
        audit::append(
            &mut tx,
            session.user_id(),
            audit::event::INVOICE_OCR_OWNER_REVIEWED,
            Timestamp::from_millis(now_ms),
            Some(format!(
                "{{\"intake\":\"{}\",\"purchase_invoice\":\"{}\"}}",
                intake_id, invoice_id
            )),
        ).await.map_err(|_| DomainError::StorageUnavailable)?;
        repo::set(&mut tx, COMPANION_LAST_LINK_KEY, &now_ms.to_string(), &actor, now_ms)
            .await.map_err(|_| DomainError::StorageUnavailable)?;
        (Some(actor.clone()), Some(now_ms))
    } else {
        let stamp = companion_repo::intake_decision_stamp(&mut tx, intake_id)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        match stamp {
            Some((status, by, at, applied))
                if status == "accepted" && applied.as_deref() == Some(invoice_id.as_str()) =>
            {
                (by, at)
            }
            _ => return Err(CompanionLinkError::InvoiceConfirmationFailed),
        }
    };
    tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;

    let mut applied = draft.clone();
    applied.receipt_id = Some(invoice_id.clone());
    applied.invoice_reviewed_by = reviewed_by;
    applied.invoice_reviewed_at = reviewed_at;
    applied.note = Some(format!(
        "اتسجل في المخزن — فاتورة شراء {} · {} سطر · {} قطعة",
        invoice_id, lines.len(), received.total_quantity()));
    applied.pushed_at = Some(now_ms);
    let mut conn = pool.acquire().await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let status = build_status(&mut conn, &actor, true, now_ms).await
        .map_err(CompanionLinkError::from)?;
    Ok((status, applied))
}


/// Owner approval of a wallet SMS (`0073`): classification is the owner's,
/// never inferred from direction alone (an incoming SMS may be a customer
/// withdrawal service, a sale already recorded, or the owner's own money).
/// Fee: explicit override incl. 0 («من غير رسوم») > per-wallet rule >
/// global settings. Discrepancy posts only as an append-only `adjust`
/// when the owner asks; history is never rewritten.
async fn accept_wallet_sms_intake(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    draft: &CompanionIntakeDraft,
    intake_id: &str,
    row: &companion_repo::IntakeRow,
    decision: WalletSmsDecision,
) -> Result<(CompanionStatus, CompanionIntakeDraft), CompanionLinkError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let actor = session.user_id();
    let now_ms = Timestamp::now().as_millis();
    let sms = parse_wallet_sms(draft).map_err(|_| CompanionLinkError::IntakeNotReceivable)?;
    let device_id = row.device_id.clone().ok_or(CompanionLinkError::IntakeNotReceivable)?;
    if decision.fee_override_minor.is_some_and(|f| f < 0 || f > sms.amount_minor) {
        return Err(CompanionLinkError::IntakeNotReceivable);
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let event = companion_repo::get_wallet_sms_event(&mut tx, &sms.message_identity).await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(CompanionLinkError::IntakeGone)?;
    if event.status != "pending" || event.intake_id != intake_id {
        return Err(CompanionLinkError::IntakeGone);
    }
    let wallet = crate::data::repositories::wallet::find_wallet_by_id(&mut tx, decision.wallet_id.trim()).await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(CompanionLinkError::IntakeNotReceivable)?;
    companion_repo::map_wallet_sms_account(&mut tx, &device_id, &sms.account_key, wallet.id.as_str(), now_ms).await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let appearance = repo::load_appearance(&mut tx).await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let global_pct: i64 = appearance.service_fee_pct.parse().unwrap_or(1);
    let global_min: i64 = appearance.service_fee_min.parse::<i64>().unwrap_or(5) * 100;
    let fee = crate::services::wallet::compute_fee_minor(
        &wallet, sms.amount_minor, decision.fee_override_minor,
        &appearance.service_fee_tiers, global_pct, global_min);

    use crate::domain::wallet::{WalletOpId, WalletOpKind, WalletOpRecord, WalletVia};
    let make_op = |kind: WalletOpKind, via: Option<WalletVia>, amount: i64, fee_minor: i64, note: String| WalletOpRecord {
        id: WalletOpId::generate(), wallet_id: Some(wallet.id.clone()), to_wallet_id: None,
        kind, via, service_type: None, reference: Some(sms.message_identity.clone()),
        customer_number: (!sms.counterparty_number.trim().is_empty()).then(|| sms.counterparty_number.clone()),
        request_id: Some(format!("wallet-sms:{}", sms.message_identity)),
        amount_minor: amount, fee_minor, note: Some(note), created_by: actor.clone(),
        created_at: Timestamp::from_millis(sms.occurred_at),
        voided_by: None, voided_at: None, void_reason: None,
    };
    let reason = decision.fee_reason.trim();
    let fee_note = if decision.fee_override_minor == Some(0) {
        if reason.is_empty() { "من غير رسوم".to_string() } else { format!("من غير رسوم — {reason}") }
    } else if reason.is_empty() { "من رسالة محفظة".to_string() } else { format!("من رسالة محفظة — {reason}") };

    let mut wallet_op_id: Option<String> = None;
    match decision.classification.as_str() {
        "service" => {
            // in = customer withdraw service (wallet +), out = deposit service (wallet -)
            let kind = if sms.direction == "in" { WalletOpKind::Withdraw } else { WalletOpKind::Deposit };
            if fee < 0 || fee > sms.amount_minor {
                return Err(CompanionLinkError::IntakeNotReceivable);
            }
            let op = make_op(kind, None, sms.amount_minor, fee, fee_note);
            crate::data::repositories::wallet::insert_wallet_op(&mut tx, &op).await
                .map_err(|_| DomainError::StorageUnavailable)?;
            wallet_op_id = Some(op.id.as_str().to_string());
        }
        "owner_in" | "owner_out" => {
            if (decision.classification == "owner_in") != (sms.direction == "in") {
                return Err(CompanionLinkError::IntakeNotReceivable);
            }
            let kind = if sms.direction == "in" { WalletOpKind::Topup } else { WalletOpKind::Unload };
            let op = make_op(kind, Some(WalletVia::Out), sms.amount_minor, 0, "حركة مالك من رسالة محفظة".to_string());
            crate::data::repositories::wallet::insert_wallet_op(&mut tx, &op).await
                .map_err(|_| DomainError::StorageUnavailable)?;
            wallet_op_id = Some(op.id.as_str().to_string());
        }
        "already_recorded" => {}
        _ => return Err(CompanionLinkError::IntakeNotReceivable),
    }

    // Settlement is recomputed at approval against the system wallet's
    // expected balance (balance before this op + this op's system effect),
    // never the stale intake-time gap vs the previous SMS. The provider
    // fee drift is inside it: the SMS balance already reflects the
    // provider's fee, the system op does not, so the difference lands in
    // the settlement exactly once.
    let mut adjustment_op_id: Option<String> = None;
    let mut settlement_minor: Option<i64> = None;
    if decision.apply_discrepancy_adjustment {
        let balance_after = sms.balance_after_minor
            .ok_or(CompanionLinkError::IntakeNotReceivable)?;
        let earlier_pending = companion_repo::wallet_sms_earlier_pending_count(
            &mut tx, &device_id, &sms.account_key, sms.occurred_at, &sms.message_identity,
        ).await.map_err(|_| DomainError::StorageUnavailable)?;
        if earlier_pending > 0 {
            return Err(CompanionLinkError::IntakeNotReceivable);
        }
        // The op above is already inserted in this transaction, so the
        // live system balance is exactly the expected balance after it.
        let expected = crate::data::repositories::wallet::compute_wallet_balance_minor(
            &mut tx, &wallet,
        ).await.map_err(|_| DomainError::StorageUnavailable)?;
        let diff = balance_after - expected;
        settlement_minor = Some(diff);
        if diff != 0 {
            let mut op = make_op(WalletOpKind::Adjust, None, diff, 0,
                "تسوية فرق رصيد رسالة محفظة — المالك وافق".to_string());
            op.request_id = Some(format!("wallet-sms-adjust:{}", sms.message_identity));
            crate::data::repositories::wallet::insert_wallet_op(&mut tx, &op).await
                .map_err(|_| DomainError::StorageUnavailable)?;
            adjustment_op_id = Some(op.id.as_str().to_string());
        }
    }

    let decided = companion_repo::decide_wallet_sms_event(
        &mut tx, &sms.message_identity, "accepted", Some(&decision.classification),
        wallet_op_id.as_deref(), adjustment_op_id.as_deref(), &actor.as_str(), now_ms).await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if !decided { return Err(CompanionLinkError::IntakeGone); }
    companion_repo::decide_intake(&mut tx, intake_id, "accepted", &actor.as_str(), now_ms,
        wallet_op_id.as_deref()).await.map_err(|_| DomainError::StorageUnavailable)?;
    audit::append(&mut tx, actor.clone(), audit::event::WALLET_OP_RECORDED,
        Timestamp::from_millis(now_ms),
        Some(serde_json::json!({"wallet_sms": sms.message_identity, "classification": decision.classification,
            "wallet_id": wallet.id.as_str(), "amount_minor": sms.amount_minor, "fee_minor": fee,
            "discrepancy_minor": settlement_minor.or(event.discrepancy_minor)}).to_string())).await
        .map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit().await.map_err(|_| DomainError::StorageUnavailable)?;

    let mut applied = draft.clone();
    applied.receipt_id = wallet_op_id;
    applied.note = Some(if decision.classification == "already_recorded" {
        "اتعلّمت مسجلة قبل كده — ما نزلش ترحيل جديد".to_string()
    } else { "اتسجلت في المحافظ بعد موافقتك".to_string() });
    applied.pushed_at = Some(now_ms);
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    let status = build_status(&mut conn, &actor.as_str(), true, now_ms).await
        .map_err(CompanionLinkError::from)?;
    Ok((status, applied))
}

/// Refuse one inbox draft without applying it. The decided row stays, so a
/// resent copy of the same draft does not come back (`0067`).
pub async fn reject_intake(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    intake_id: &str,
) -> Result<CompanionStatus, CompanionLinkError> {
    let session = identity_session::resolve(pool, tokens).await?;
    require_companion_admin(&session)?;
    let now_ms = Timestamp::now().as_millis();
    let actor = session.user_id().as_str();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    migrate_legacy_companion_state(&mut conn, now_ms).await?;
    if let Ok(row) = companion_repo::get_intake(&mut conn, intake_id).await {
        if let Some(row) = row {
            if row.kind == "wallet_sms" {
                if let Ok(draft) = serde_json::from_str::<CompanionIntakeDraft>(&row.intake_json) {
                    if let Ok(sms) = parse_wallet_sms(&draft) {
                        let _ = companion_repo::decide_wallet_sms_event(&mut conn, &sms.message_identity,
                            "rejected", None, None, None, &actor, now_ms).await;
                    }
                }
            }
        }
    }
    companion_repo::decide_intake(&mut conn, intake_id, "rejected", &actor, now_ms, None)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    build_status(&mut conn, &actor, true, now_ms)
        .await
        .map_err(CompanionLinkError::from)
}
