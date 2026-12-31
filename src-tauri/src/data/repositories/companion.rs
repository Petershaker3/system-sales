//! Companion devices, durable inbox and HMAC nonces (`0067`).
//!
//! The only layer permitted to contain SQL for `companion_devices`,
//! `companion_intakes` and `companion_nonces`. The service decides *whether*
//! a request is authenticated; this layer only records what it was told, in
//! the caller's transaction where durability-before-ACK matters.

use sqlx::{Row, SqliteConnection};

/// One paired (or formerly paired) handset. `secret_hash` is the SHA-256 of
/// the per-device secret — the secret itself is never stored on the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub model: String,
    pub secret_hash: Option<String>,
    pub paired_at: i64,
    pub last_seen_at: i64,
    pub revoked_at: Option<i64>,
    /// The owner designated this handset a biometric approver (`0070`).
    pub approval_enabled: bool,
    /// The manager account the designation answers for.
    pub approver_user_id: Option<String>,
    /// That manager's display name, joined for the settings list.
    pub approver_name: Option<String>,
    /// Base64 SPKI DER of the handset's Keystore approver public key
    /// (`0072`). `None` until the phone registers one; designation and
    /// deciding both require it.
    pub approver_public_key: Option<String>,
    /// When that key was registered over the signed envelope.
    pub approver_key_registered_at: Option<i64>,
    /// Owner approved this link on the PC (`0076`); `None` = pending,
    /// intake/approval routes refuse it.
    pub link_approved_at: Option<i64>,
}

fn device_from_row(row: &sqlx::sqlite::SqliteRow) -> DeviceRow {
    DeviceRow {
        id: row.get("id"),
        name: row.get("name"),
        model: row.get("model"),
        secret_hash: row.get("secret_hash"),
        paired_at: row.get("paired_at"),
        last_seen_at: row.get("last_seen_at"),
        revoked_at: row.get("revoked_at"),
        approval_enabled: row.get::<i64, _>("approval_enabled") != 0,
        approver_user_id: row.get("approver_user_id"),
        approver_name: row.get("approver_name"),
        approver_public_key: row.get("approver_public_key"),
        approver_key_registered_at: row.get("approver_key_registered_at"),
        link_approved_at: row.get("link_approved_at"),
    }
}


pub async fn get_device(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<DeviceRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT d.id, d.name, d.model, d.secret_hash, d.paired_at, d.last_seen_at, d.revoked_at, d.approval_enabled, d.approver_user_id, u.display_name AS approver_name, d.approver_public_key, d.approver_key_registered_at, d.link_approved_at FROM companion_devices d \
         LEFT JOIN users u ON u.id = d.approver_user_id WHERE d.id = ?1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.as_ref().map(device_from_row))
}

/// Devices the panel may show: paired and not revoked, oldest first.
pub async fn list_active_devices(
    conn: &mut SqliteConnection,
) -> Result<Vec<DeviceRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT d.id, d.name, d.model, d.secret_hash, d.paired_at, d.last_seen_at, d.revoked_at, d.approval_enabled, d.approver_user_id, u.display_name AS approver_name, d.approver_public_key, d.approver_key_registered_at, d.link_approved_at FROM companion_devices d \
         LEFT JOIN users u ON u.id = d.approver_user_id \
         WHERE d.revoked_at IS NULL ORDER BY d.paired_at, d.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.iter().map(device_from_row).collect())
}

/// Record a newly paired handset. `ON CONFLICT DO NOTHING` so the legacy
/// migration can run twice without duplicating, while CHECK/FK violations
/// still surface as errors instead of being silently ignored.
pub async fn insert_device_if_absent(
    conn: &mut SqliteConnection,
    device: &DeviceRow,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "INSERT INTO companion_devices \
         (id, name, model, secret_hash, paired_at, last_seen_at, revoked_at, \
          approval_enabled, approver_user_id, approver_public_key, \
          approver_key_registered_at, link_approved_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(&device.id)
    .bind(&device.name)
    .bind(&device.model)
    .bind(&device.secret_hash)
    .bind(device.paired_at)
    .bind(device.last_seen_at)
    .bind(device.revoked_at)
    .bind(i64::from(device.approval_enabled))
    .bind(&device.approver_user_id)
    .bind(&device.approver_public_key)
    .bind(device.approver_key_registered_at)
    .bind(device.link_approved_at)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// A signed hello/intake was heard from this device; refresh what the panel
/// shows. The name/model come from the authenticated device, so a rename is
/// cosmetic only — it never changes which credential was presented.
pub async fn touch_device(
    conn: &mut SqliteConnection,
    id: &str,
    name: &str,
    model: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE companion_devices SET last_seen_at = ?2, \
         name = CASE WHEN length(trim(?3)) > 0 THEN ?3 ELSE name END, \
         model = CASE WHEN length(trim(?4)) > 0 THEN ?4 ELSE model END \
         WHERE id = ?1",
    )
    .bind(id)
    .bind(now_ms)
    .bind(name)
    .bind(model)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Unpair: revoke the credential itself. The row stays so the revocation is
/// remembered; a renamed handset presenting the same secret is still refused.
pub async fn revoke_device(
    conn: &mut SqliteConnection,
    id: &str,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE companion_devices SET revoked_at = ?2, approval_enabled = 0, \
         approver_user_id = NULL, approver_public_key = NULL, \
         approver_key_registered_at = NULL \
         WHERE id = ?1 AND revoked_at IS NULL",
    )
    .bind(id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Owner approved the link on the PC (`0076`).
pub async fn approve_device_link(
    conn: &mut SqliteConnection,
    id: &str,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE companion_devices SET link_approved_at = ?2 \
         WHERE id = ?1 AND revoked_at IS NULL AND secret_hash IS NOT NULL \
           AND link_approved_at IS NULL",
    )
    .bind(id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// One durable inbox draft. `intake_json` is the sanitized draft exactly as
/// the desktop will apply it; `resolved_product_id` is the desktop's own
/// resolution, never the client's claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntakeRow {
    pub id: String,
    pub device_id: Option<String>,
    pub kind: String,
    pub status: String,
    pub intake_json: String,
    pub resolved_product_id: Option<String>,
    pub received_at: i64,
}

fn intake_from_row(row: &sqlx::sqlite::SqliteRow) -> IntakeRow {
    IntakeRow {
        id: row.get("id"),
        device_id: row.get("device_id"),
        kind: row.get("kind"),
        status: row.get("status"),
        intake_json: row.get("intake_json"),
        resolved_product_id: row.get("resolved_product_id"),
        received_at: row.get("received_at"),
    }
}

/// Commit one draft to the durable inbox. `false` means the id was already
/// known — the resend of a draft the desktop already holds (pending,
/// accepted or rejected), which is answered as the same draft, not a copy.
pub async fn insert_intake_if_absent(
    conn: &mut SqliteConnection,
    intake: &IntakeRow,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "INSERT INTO companion_intakes \
         (id, device_id, kind, status, intake_json, resolved_product_id, received_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (id) DO NOTHING",
    )
    .bind(&intake.id)
    .bind(&intake.device_id)
    .bind(&intake.kind)
    .bind(&intake.status)
    .bind(&intake.intake_json)
    .bind(&intake.resolved_product_id)
    .bind(intake.received_at)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// One inbox draft by id, whatever its status.
pub async fn get_intake(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<IntakeRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, device_id, kind, status, intake_json, resolved_product_id, received_at \
         FROM companion_intakes WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.as_ref().map(intake_from_row))
}

/// Drafts still waiting for the owner, oldest first.
pub async fn list_pending_intakes(
    conn: &mut SqliteConnection,
) -> Result<Vec<IntakeRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, device_id, kind, status, intake_json, resolved_product_id, received_at \
         FROM companion_intakes WHERE status = 'pending' ORDER BY received_at, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.iter().map(intake_from_row).collect())
}

pub async fn count_pending_intakes(
    conn: &mut SqliteConnection,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM companion_intakes WHERE status = 'pending'",
    )
    .fetch_one(&mut *conn)
    .await
}

/// Write the desktop-resolved product onto a pending draft before the
/// receipt is attempted, so a refusal does not invent the item twice.
pub async fn set_intake_resolved_product(
    conn: &mut SqliteConnection,
    id: &str,
    product_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE companion_intakes SET resolved_product_id = ?2 \
         WHERE id = ?1 AND status = 'pending'",
    )
    .bind(id)
    .bind(product_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Decide a pending draft. `false` means it was already decided — the
/// second accept/reject is a no-op, never a second application.
pub async fn decide_intake(
    conn: &mut SqliteConnection,
    id: &str,
    status: &str,
    decided_by: &str,
    decided_at: i64,
    applied_ref: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE companion_intakes SET status = ?2, decided_by = ?3, \
         decided_at = ?4, applied_ref = ?5 \
         WHERE id = ?1 AND status = 'pending'",
    )
    .bind(id)
    .bind(status)
    .bind(decided_by)
    .bind(decided_at)
    .bind(applied_ref)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Record an HMAC nonce as seen. `false` means this exact signed request was
/// already presented — a replay, refused even inside its timestamp window.
pub async fn record_nonce_if_absent(
    conn: &mut SqliteConnection,
    device_id: &str,
    nonce: &str,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "INSERT INTO companion_nonces (device_id, nonce, seen_at) \
         VALUES (?1, ?2, ?3) ON CONFLICT (device_id, nonce) DO NOTHING",
    )
    .bind(device_id)
    .bind(nonce)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Drop nonces older than the signed-request window; they can never verify
/// again because their timestamp is stale anyway.
pub async fn prune_nonces(
    conn: &mut SqliteConnection,
    before_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM companion_nonces WHERE seen_at < ?1")
        .bind(before_ms)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Write an `app_settings` row with no human actor (`updated_by` NULL): the
/// LAN responder consuming a pairing code is the system acting, and naming a
/// user who was not there would be a false attribution.
pub async fn set_setting_system(
    conn: &mut SqliteConnection,
    key: &str,
    value: &str,
    updated_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO app_settings (key, value, updated_by, updated_at) \
         VALUES (?1, ?2, NULL, ?3) \
         ON CONFLICT(key) DO UPDATE SET \
             value = excluded.value, \
             updated_by = NULL, \
             updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(updated_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Mark (or unmark) a handset as a biometric approver for one manager
/// (`0070`, key required since `0072`). Only a live device that holds a
/// credential **and** has registered its Keystore approver public key can
/// be marked: both `IS NOT NULL` guards live in the statement, so neither
/// a hand-typed label nor a keyless phone can become an approver by a
/// service mistake. Unmarking is always allowed. `false` means nothing
/// changed.
pub async fn set_device_approver(
    conn: &mut SqliteConnection,
    id: &str,
    enabled: bool,
    approver_user_id: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let done = if enabled {
        sqlx::query(
            "UPDATE companion_devices SET approval_enabled = 1, approver_user_id = ?2 \
             WHERE id = ?1 AND revoked_at IS NULL AND secret_hash IS NOT NULL \
               AND approver_public_key IS NOT NULL",
        )
        .bind(id)
        .bind(approver_user_id)
        .execute(&mut *conn)
        .await?
    } else {
        sqlx::query(
            "UPDATE companion_devices SET approval_enabled = 0, approver_user_id = NULL \
             WHERE id = ?1 AND revoked_at IS NULL",
        )
        .bind(id)
        .execute(&mut *conn)
        .await?
    };
    Ok(done.rows_affected() > 0)
}

/// Register (or re-register) a handset's Keystore approver public key
/// (`0072`), from the signed LAN envelope. The same key again is
/// idempotent and keeps any designation; a **different** key clears the
/// designation in the same statement — the owner approved that handset
/// with that key, and a new key (new enrollment, new phone internals) is
/// a new approver until the owner designates it again with the PIN.
/// Only a live, credentialed device can register. `false` = nothing did.
pub async fn register_approver_key(
    conn: &mut SqliteConnection,
    id: &str,
    public_key: &str,
    registered_at: i64,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE companion_devices SET \
             approval_enabled = CASE \
                 WHEN approver_public_key IS NOT NULL \
                      AND approver_public_key <> ?2 THEN 0 \
                 ELSE approval_enabled END, \
             approver_user_id = CASE \
                 WHEN approver_public_key IS NOT NULL \
                      AND approver_public_key <> ?2 THEN NULL \
                 ELSE approver_user_id END, \
             approver_public_key = ?2, \
             approver_key_registered_at = ?3 \
         WHERE id = ?1 AND revoked_at IS NULL AND secret_hash IS NOT NULL",
    )
    .bind(id)
    .bind(public_key)
    .bind(registered_at)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Whether this manager currently holds a PIN. A biometric approver must:
/// the PIN is the permanent fallback, and spending an approval re-checks
/// the approver still holds one (`consume_owner_approval`).
pub async fn manager_has_pin(
    conn: &mut SqliteConnection,
    user_id: &str,
) -> Result<bool, sqlx::Error> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM users u JOIN user_credentials c ON c.user_id = u.id \
         WHERE u.id = ?1 AND u.role = 'manager' AND u.disabled_at IS NULL \
           AND c.pin_verifier IS NOT NULL",
    )
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(found.is_some())
}

/// Designated approver handsets that could answer right now: marked, not
/// revoked, holding a credential **and a registered approver key**
/// (`0072`), and answering for a manager who is still active and still
/// holds a PIN. A designation whose manager was demoted, disabled or left
/// PIN-less simply stops being offered — fail closed.
pub async fn list_approval_devices(
    conn: &mut SqliteConnection,
) -> Result<Vec<DeviceRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT d.id, d.name, d.model, d.secret_hash, d.paired_at, d.last_seen_at, d.revoked_at, d.approval_enabled, d.approver_user_id, u.display_name AS approver_name, d.approver_public_key, d.approver_key_registered_at, d.link_approved_at FROM companion_devices d \
         JOIN users u ON u.id = d.approver_user_id \
         JOIN user_credentials c ON c.user_id = u.id \
         WHERE d.approval_enabled = 1 AND d.revoked_at IS NULL \
           AND d.secret_hash IS NOT NULL AND d.approver_public_key IS NOT NULL \
           AND u.role = 'manager' \
           AND u.disabled_at IS NULL AND c.pin_verifier IS NOT NULL \
         ORDER BY d.paired_at, d.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.iter().map(device_from_row).collect())
}

/// One biometric approval request (`0070`), as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequestRow {
    pub id: String,
    pub nonce: String,
    pub session_token_hash: String,
    pub operator_user_id: String,
    pub operation_kind: String,
    pub operation_target: Option<String>,
    pub operation_amount_minor: Option<i64>,
    pub description: String,
    pub operation_hash: String,
    pub status: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub decided_device_name: Option<String>,
}

fn approval_request_from_row(row: &sqlx::sqlite::SqliteRow) -> ApprovalRequestRow {
    ApprovalRequestRow {
        id: row.get("id"),
        nonce: row.get("nonce"),
        session_token_hash: row.get("session_token_hash"),
        operator_user_id: row.get("operator_user_id"),
        operation_kind: row.get("operation_kind"),
        operation_target: row.get("operation_target"),
        operation_amount_minor: row.get("operation_amount_minor"),
        description: row.get("description"),
        operation_hash: row.get("operation_hash"),
        status: row.get("status"),
        created_at: row.get("created_at"),
        expires_at: row.get("expires_at"),
        decided_device_name: row.get("decided_device_name"),
    }
}


pub async fn insert_approval_request(
    conn: &mut SqliteConnection,
    request: &ApprovalRequestRow,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO biometric_approval_requests \
         (id, nonce, session_token_hash, operator_user_id, operation_kind, \
          operation_target, operation_amount_minor, description, operation_hash, \
          status, created_at, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', ?10, ?11)",
    )
    .bind(&request.id)
    .bind(&request.nonce)
    .bind(&request.session_token_hash)
    .bind(&request.operator_user_id)
    .bind(&request.operation_kind)
    .bind(&request.operation_target)
    .bind(request.operation_amount_minor)
    .bind(&request.description)
    .bind(&request.operation_hash)
    .bind(request.created_at)
    .bind(request.expires_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn get_approval_request(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<ApprovalRequestRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, nonce, session_token_hash, operator_user_id, operation_kind, operation_target, operation_amount_minor, description, operation_hash, status, created_at, expires_at, decided_device_name FROM biometric_approval_requests WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.as_ref().map(approval_request_from_row))
}

/// The newest still-answerable request, for a designated phone's poll.
pub async fn latest_pending_approval_request(
    conn: &mut SqliteConnection,
    now_ms: i64,
) -> Result<Option<ApprovalRequestRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, nonce, session_token_hash, operator_user_id, operation_kind, operation_target, operation_amount_minor, description, operation_hash, status, created_at, expires_at, decided_device_name FROM biometric_approval_requests \
         WHERE status = 'pending' AND expires_at > ?1 \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(now_ms)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.as_ref().map(approval_request_from_row))
}

/// Decide a pending, unexpired request exactly once. `false` means it was
/// already decided, cancelled or expired — a replay finds nothing to spend.
pub async fn decide_approval_request(
    conn: &mut SqliteConnection,
    id: &str,
    status: &str,
    decided_at: i64,
    device_id: &str,
    device_name: &str,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE biometric_approval_requests \
         SET status = ?2, decided_at = ?3, decided_device_id = ?4, \
             decided_device_name = ?5 \
         WHERE id = ?1 AND status = 'pending' AND expires_at > ?3",
    )
    .bind(id)
    .bind(status)
    .bind(decided_at)
    .bind(device_id)
    .bind(device_name)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Cancel this session's pending requests (the operator backed out, chose
/// the PIN, or opened a newer request). Scoped by the session hash so one
/// till session can never cancel another's.
pub async fn cancel_pending_approval_requests(
    conn: &mut SqliteConnection,
    session_token_hash: &str,
    request_id: Option<&str>,
    now_ms: i64,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE biometric_approval_requests \
         SET status = 'cancelled', decided_at = ?3 \
         WHERE session_token_hash = ?1 AND status = 'pending' \
           AND (?2 IS NULL OR id = ?2)",
    )
    .bind(session_token_hash)
    .bind(request_id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected())
}

/// Stamp every pending request whose window has closed as expired, so the
/// record says what happened instead of a pending row that can never answer.
pub async fn expire_stale_approval_requests(
    conn: &mut SqliteConnection,
    now_ms: i64,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE biometric_approval_requests \
         SET status = 'expired', decided_at = ?1 \
         WHERE status = 'pending' AND expires_at <= ?1",
    )
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected())
}

/// Confirmation lines for an accepted invoice draft (`ADR-063`): what landed,
/// and the stock on hand after it, read back from the ledger.
pub async fn invoice_confirmation_lines(
    conn: &mut SqliteConnection,
    purchase_invoice_id: &str,
) -> Result<Vec<(String, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.name, m.quantity_delta, COALESCE(s.quantity, 0) \
         FROM stock_movements m \
         JOIN products p ON p.id = m.product_id \
         LEFT JOIN stock_levels s ON s.product_id = m.product_id \
         WHERE m.purchase_invoice_id = ?1 ORDER BY m.occurred_at, m.id",
    )
    .bind(purchase_invoice_id)
    .fetch_all(&mut *conn)
    .await
}


/// Independent confirmation facts for an accepted paper invoice, read back
/// from SQLite after receiving committed (`ADR-063`): the invoice header,
/// its receipt movements, and whether every moved product's stock row
/// agrees with its full movement ledger. The accept path compares these
/// against the draft before «اتسجل في المخزن» may be said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceConfirmationFacts {
    pub total_minor: i64,
    pub paid_minor: i64,
    pub document_ref: Option<String>,
    pub movement_count: i64,
    pub movement_quantity: i64,
    pub movement_cost_minor: i64,
    /// Products whose stock row is missing or disagrees with the ledger.
    pub stock_mismatches: i64,
}

pub async fn invoice_confirmation_facts(
    conn: &mut SqliteConnection,
    purchase_invoice_id: &str,
) -> Result<Option<InvoiceConfirmationFacts>, sqlx::Error> {
    let header: Option<(i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT total_minor, paid_minor, document_ref FROM purchase_invoices WHERE id = ?1",
    )
    .bind(purchase_invoice_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((total_minor, paid_minor, document_ref)) = header else {
        return Ok(None);
    };
    let (movement_count, movement_quantity, movement_cost_minor): (i64, i64, i64) =
        sqlx::query_as(
            "SELECT COUNT(*), COALESCE(SUM(quantity_delta), 0), \
                    COALESCE(SUM(cost_delta_minor), 0) \
             FROM stock_movements WHERE purchase_invoice_id = ?1",
        )
        .bind(purchase_invoice_id)
        .fetch_one(&mut *conn)
        .await?;
    let stock_mismatches: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ( \
             SELECT DISTINCT m.product_id FROM stock_movements m \
             WHERE m.purchase_invoice_id = ?1 \
         ) moved \
         LEFT JOIN stock_levels s ON s.product_id = moved.product_id \
         WHERE s.product_id IS NULL \
            OR s.quantity <> ( \
                SELECT COALESCE(SUM(all_m.quantity_delta), 0) \
                FROM stock_movements all_m \
                WHERE all_m.product_id = moved.product_id \
            )",
    )
    .bind(purchase_invoice_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(Some(InvoiceConfirmationFacts {
        total_minor,
        paid_minor,
        document_ref,
        movement_count,
        movement_quantity,
        movement_cost_minor,
        stock_mismatches,
    }))
}

/// The server-side owner-review stamp for a decided intake: who decided
/// on the PC and when, plus the applied reference. Never phone-supplied.
pub async fn intake_decision_stamp(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<(String, Option<String>, Option<i64>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT status, decided_by, decided_at, applied_ref \
         FROM companion_intakes WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
}

// --- Wallet SMS link (`0073`) ---
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletSmsEventRow {
    pub message_identity: String,
    pub intake_id: String,
    pub device_id: String,
    pub account_key: String,
    pub status: String,
    pub discrepancy_minor: Option<i64>,
    pub wallet_op_id: Option<String>,
}

pub async fn get_wallet_sms_event(conn: &mut SqliteConnection, identity: &str) -> Result<Option<WalletSmsEventRow>, sqlx::Error> {
    let row = sqlx::query("SELECT message_identity,intake_id,device_id,account_key,status,discrepancy_minor,wallet_op_id FROM wallet_sms_events WHERE message_identity=?1")
        .bind(identity).fetch_optional(&mut *conn).await?;
    Ok(row.map(|r| WalletSmsEventRow {
        message_identity: r.get("message_identity"), intake_id: r.get("intake_id"),
        device_id: r.get("device_id"), account_key: r.get("account_key"),
        status: r.get("status"), discrepancy_minor: r.get("discrepancy_minor"),
        wallet_op_id: r.get("wallet_op_id"),
    }))
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_wallet_sms_event(
    conn: &mut SqliteConnection, identity: &str, intake_id: &str, device_id: &str,
    account_key: &str, sender: &str, label: &str, direction: &str,
    amount_minor: i64, fee_minor: i64, balance_after: Option<i64>,
    occurred_at: i64, now_ms: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query("INSERT INTO wallet_sms_accounts(device_id,account_key,sender,label,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?5) ON CONFLICT(device_id,account_key) DO UPDATE SET sender=excluded.sender,label=CASE WHEN length(trim(excluded.label))>0 THEN excluded.label ELSE label END,updated_at=excluded.updated_at")
        .bind(device_id).bind(account_key).bind(sender).bind(label).bind(now_ms).execute(&mut *conn).await?;
    // Discrepancy vs previous balance-bearing event for this exact
    // device+account (never sender alone), by occurred time.
    let prev: Option<(i64,i64,String,i64)> = sqlx::query_as(
        "SELECT balance_after_minor,amount_minor,direction,fee_minor FROM wallet_sms_events WHERE device_id=?1 AND account_key=?2 AND balance_after_minor IS NOT NULL AND occurred_at<?3 AND status<>'rejected' ORDER BY occurred_at DESC,message_identity DESC LIMIT 1")
        .bind(device_id).bind(account_key).bind(occurred_at).fetch_optional(&mut *conn).await?;
    let discrepancy = match (prev, balance_after) {
        (Some((prev_balance,_,_,_)), Some(balance)) => {
            let signed = if direction=="in" { amount_minor } else { -amount_minor - fee_minor };
            Some(balance - (prev_balance + signed))
        }
        _ => None,
    };
    sqlx::query("INSERT INTO wallet_sms_events(message_identity,intake_id,device_id,account_key,sender,direction,amount_minor,fee_minor,balance_after_minor,occurred_at,discrepancy_minor) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)")
        .bind(identity).bind(intake_id).bind(device_id).bind(account_key).bind(sender)
        .bind(direction).bind(amount_minor).bind(fee_minor).bind(balance_after)
        .bind(occurred_at).bind(discrepancy).execute(&mut *conn).await?;
    Ok(discrepancy)
}

pub async fn wallet_sms_account_wallet(conn: &mut SqliteConnection, device_id: &str, account_key: &str) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT wallet_id FROM wallet_sms_accounts WHERE device_id=?1 AND account_key=?2")
        .bind(device_id).bind(account_key).fetch_optional(&mut *conn).await
}

pub async fn map_wallet_sms_account(conn: &mut SqliteConnection, device_id: &str, account_key: &str, wallet_id: &str, now_ms: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE wallet_sms_accounts SET wallet_id=?3,updated_at=?4 WHERE device_id=?1 AND account_key=?2")
        .bind(device_id).bind(account_key).bind(wallet_id).bind(now_ms).execute(&mut *conn).await?;
    Ok(())
}

pub async fn decide_wallet_sms_event(conn: &mut SqliteConnection, identity: &str, status: &str, classification: Option<&str>, wallet_op_id: Option<&str>, adjustment_op_id: Option<&str>, decided_by: &str, decided_at: i64) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("UPDATE wallet_sms_events SET status=?2,classification=?3,wallet_op_id=?4,adjustment_op_id=?5,decided_by=?6,decided_at=?7 WHERE message_identity=?1 AND status='pending'")
        .bind(identity).bind(status).bind(classification).bind(wallet_op_id).bind(adjustment_op_id).bind(decided_by).bind(decided_at).execute(&mut *conn).await?;
    Ok(done.rows_affected()>0)
}

pub async fn wallet_sms_previous_balance(conn: &mut SqliteConnection, device_id: &str, account_key: &str, occurred_at: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT balance_after_minor FROM wallet_sms_events WHERE device_id=?1 AND account_key=?2 AND balance_after_minor IS NOT NULL AND occurred_at<?3 AND status<>'rejected' ORDER BY occurred_at DESC,message_identity DESC LIMIT 1")
        .bind(device_id).bind(account_key).bind(occurred_at).fetch_optional(&mut *conn).await.map(|v| v.flatten())
}

/// Earlier still-pending balance events for the same account: settling a
/// later message against the system balance before these are decided
/// would absorb them, then approving them would double-count.
pub async fn wallet_sms_earlier_pending_count(
    conn: &mut SqliteConnection, device_id: &str, account_key: &str,
    occurred_at: i64, identity: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM wallet_sms_events WHERE device_id=?1 AND account_key=?2 \
         AND status='pending' AND message_identity<>?4 AND occurred_at<?3",
    )
    .bind(device_id).bind(account_key).bind(occurred_at).bind(identity)
    .fetch_one(&mut *conn).await
}
