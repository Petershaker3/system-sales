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
    }
}

pub async fn get_device(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<DeviceRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, name, model, secret_hash, paired_at, last_seen_at, revoked_at \
         FROM companion_devices WHERE id = ?1",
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
        "SELECT id, name, model, secret_hash, paired_at, last_seen_at, revoked_at \
         FROM companion_devices WHERE revoked_at IS NULL ORDER BY paired_at, id",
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
         (id, name, model, secret_hash, paired_at, last_seen_at, revoked_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (id) DO NOTHING",
    )
    .bind(&device.id)
    .bind(&device.name)
    .bind(&device.model)
    .bind(&device.secret_hash)
    .bind(device.paired_at)
    .bind(device.last_seen_at)
    .bind(device.revoked_at)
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
        "UPDATE companion_devices SET revoked_at = ?2 \
         WHERE id = ?1 AND revoked_at IS NULL",
    )
    .bind(id)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// One durable inbox draft. `payload_json` is the sanitized draft exactly as
/// the desktop will apply it; `resolved_product_id` is the desktop's own
/// resolution, never the client's claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntakeRow {
    pub id: String,
    pub device_id: Option<String>,
    pub kind: String,
    pub status: String,
    pub payload_json: String,
    pub resolved_product_id: Option<String>,
    pub received_at: i64,
}

fn intake_from_row(row: &sqlx::sqlite::SqliteRow) -> IntakeRow {
    IntakeRow {
        id: row.get("id"),
        device_id: row.get("device_id"),
        kind: row.get("kind"),
        status: row.get("status"),
        payload_json: row.get("payload_json"),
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
         (id, device_id, kind, status, payload_json, resolved_product_id, received_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (id) DO NOTHING",
    )
    .bind(&intake.id)
    .bind(&intake.device_id)
    .bind(&intake.kind)
    .bind(&intake.status)
    .bind(&intake.payload_json)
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
        "SELECT id, device_id, kind, status, payload_json, resolved_product_id, received_at \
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
        "SELECT id, device_id, kind, status, payload_json, resolved_product_id, received_at \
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
