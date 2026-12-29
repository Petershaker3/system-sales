//! WhatsApp open-conversation log persistence (`0066`).
//!
//! The only place SQL for the log may appear. Rows are append-only by use —
//! nothing updates them — except the 12-month retention cleanup
//! (`delete_older_than`): customer numbers are kept only while «did we open
//! a chat for this customer?» is an operational question.

use sqlx::{Row, SqliteConnection};

/// One opened conversation, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsAppOpenEntry {
    pub id: String,
    pub occurred_at: i64,
    pub actor_id: Option<String>,
    pub actor_name: Option<String>,
    /// Normalized local number (`01xxxxxxxxx`).
    pub phone: String,
    pub kind: String,
    pub reference: Option<String>,
}

pub async fn insert(
    conn: &mut SqliteConnection,
    entry: &WhatsAppOpenEntry,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO whatsapp_open_log
         (id, occurred_at, actor_id, actor_name, phone, kind, reference)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(&entry.id)
    .bind(entry.occurred_at)
    .bind(entry.actor_id.as_deref())
    .bind(entry.actor_name.as_deref())
    .bind(&entry.phone)
    .bind(&entry.kind)
    .bind(entry.reference.as_deref())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The most recent openings, newest first.
pub async fn list_recent(
    conn: &mut SqliteConnection,
    limit: i64,
) -> Result<Vec<WhatsAppOpenEntry>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, occurred_at, actor_id, actor_name, phone, kind, reference
         FROM whatsapp_open_log
         ORDER BY occurred_at DESC, id DESC
         LIMIT ?1",
    )
    .bind(limit)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| WhatsAppOpenEntry {
            id: row.get("id"),
            occurred_at: row.get("occurred_at"),
            actor_id: row.get("actor_id"),
            actor_name: row.get("actor_name"),
            phone: row.get("phone"),
            kind: row.get("kind"),
            reference: row.get("reference"),
        })
        .collect())
}

/// Retention cleanup: drop openings older than `cutoff_ms`. Only this log
/// table is touched; returns how many rows went.
pub async fn delete_older_than(
    conn: &mut SqliteConnection,
    cutoff_ms: i64,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM whatsapp_open_log WHERE occurred_at < ?1")
        .bind(cutoff_ms)
        .execute(&mut *conn)
        .await?;
    Ok(result.rows_affected())
}
