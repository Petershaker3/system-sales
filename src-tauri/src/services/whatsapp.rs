//! WhatsApp open-conversation log use cases (`0066`).
//!
//! The app never sends a WhatsApp message: it opens the shop's own WhatsApp
//! with the text ready, and a person presses send. Recording an opening is
//! therefore all this service does — the row is evidence a chat was opened,
//! never that anything was sent or delivered, and the UI labels it so.
//!
//! Recording rides on `Permission::Sell` (both roles open chats: receipts,
//! repairs, owner reports). Reading the log is manager-only
//! (`ManageCustomers`): it is a list of customer numbers with times.

use std::fmt;

use sqlx::SqlitePool;

use crate::data::repositories::identity::user as user_repo;
use crate::data::repositories::whatsapp as repo;
pub use crate::data::repositories::whatsapp::WhatsAppOpenEntry;
use crate::domain::identity::{DomainError, Permission, Timestamp, UserId};
use crate::domain::settings::appearance::parse_owner_whatsapp;
use crate::services::identity::secure_store::SecureTokenStore;
use crate::services::identity::session as identity_session;

/// How long an opening (with its customer number) is kept: 12 months.
/// The number is operational evidence — «a chat was requested for this
/// customer, by whom, when» — not a permanent contact history, so rows
/// older than this are deleted on the next record/list.
pub const RETENTION_MS: i64 = 365 * 24 * 60 * 60 * 1000;

/// The kinds of conversation the app opens. Anything else is refused, so the
/// log stays a closed vocabulary the settings list can label.
pub const KINDS: [&str; 8] = [
    "receipt",
    "repair_ready",
    "repair_delivered",
    "repair_intake",
    "owner_summary",
    "shift",
    "overdue",
    "service",
];

#[derive(Debug)]
pub enum WhatsAppServiceError {
    Identity(DomainError),
    /// Unknown kind, a number that is not a real Egyptian mobile (the dummy
    /// placeholder included), or an over-long reference.
    Invalid,
}

impl From<DomainError> for WhatsAppServiceError {
    fn from(error: DomainError) -> Self {
        Self::Identity(error)
    }
}

impl WhatsAppServiceError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Identity(error) => error.code(),
            Self::Invalid => "WHATSAPP_LOG_INVALID",
        }
    }
}

impl fmt::Display for WhatsAppServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity(error) => write!(f, "{error}"),
            Self::Invalid => f.write_str("whatsapp open log entry is invalid"),
        }
    }
}

impl std::error::Error for WhatsAppServiceError {}

/// Validate and canonicalize one opening before it is stored. Pure, so the
/// refusal rules (fake prefixes, the dummy, unknown kinds) are unit-tested
/// without a database. Returns the normalized `(phone, kind, reference)`.
pub fn validate_open(
    phone: &str,
    kind: &str,
    reference: Option<&str>,
) -> Result<(String, String, Option<String>), WhatsAppServiceError> {
    // The owner-number parser is exactly «a real Egyptian mobile or empty»;
    // an opening additionally needs a number, so empty is refused here.
    let phone = parse_owner_whatsapp(phone)
        .filter(|p| !p.is_empty())
        .ok_or(WhatsAppServiceError::Invalid)?;
    let kind = kind.trim();
    if !KINDS.contains(&kind) {
        return Err(WhatsAppServiceError::Invalid);
    }
    let reference = match reference.map(str::trim).filter(|r| !r.is_empty()) {
        None => None,
        Some(r) if r.chars().count() <= 120 => Some(r.to_owned()),
        Some(_) => return Err(WhatsAppServiceError::Invalid),
    };
    Ok((phone, kind.to_owned(), reference))
}

/// Record one opened conversation, attributed to the current operator.
pub async fn record_open(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    phone: &str,
    kind: &str,
    reference: Option<&str>,
) -> Result<WhatsAppOpenEntry, WhatsAppServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    let (phone, kind, reference) = validate_open(phone, kind, reference)?;

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    // The name is copied onto the row so the list still reads after a rename;
    // a missing user row degrades to no name, never to a refused opening.
    let actor_name = user_repo::find_by_id(&mut conn, session.user_id())
        .await
        .ok()
        .flatten()
        .map(|user| user.display_name)
        .filter(|name| !name.trim().is_empty());
    let now_ms = Timestamp::now().as_millis();
    let entry = WhatsAppOpenEntry {
        id: UserId::generate().as_str().to_string(),
        occurred_at: now_ms,
        actor_id: Some(session.user_id().to_string()),
        actor_name,
        phone,
        kind,
        reference,
    };
    // Insert + retention cleanup in one transaction: a failed cleanup must
    // not leave a half-recorded opening, and vice versa. The lookup
    // connection goes back first — a one-connection pool must not deadlock.
    drop(conn);
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    repo::insert(&mut tx, &entry)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    repo::delete_older_than(&mut tx, now_ms - RETENTION_MS)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(entry)
}

/// The most recent openings, newest first. Manager-only.
pub async fn list_recent(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    limit: i64,
) -> Result<Vec<WhatsAppOpenEntry>, WhatsAppServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageCustomers)?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    // Reading also enforces retention, so a quiet shop's old numbers do not
    // linger just because nobody opened a chat lately.
    repo::delete_older_than(&mut conn, Timestamp::now().as_millis() - RETENTION_MS)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    repo::list_recent(&mut conn, limit.clamp(1, 200))
        .await
        .map_err(|_| DomainError::StorageUnavailable.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_real_opening_is_normalized_and_kept() {
        let (phone, kind, reference) =
            validate_open("+20 101 234 5678", "repair_ready", Some(" R-1091 "))
                .expect("valid opening");
        assert_eq!(phone, "01012345678");
        assert_eq!(kind, "repair_ready");
        assert_eq!(reference.as_deref(), Some("R-1091"));
    }

    #[test]
    fn fake_prefixes_the_dummy_and_unknown_kinds_are_refused() {
        for phone in ["01312345678", "01412345678", "01612345678", "01912345678"] {
            assert!(validate_open(phone, "receipt", None).is_err(), "{phone}");
        }
        assert!(validate_open("01000000000", "receipt", None).is_err());
        assert!(validate_open("", "receipt", None).is_err());
        assert!(validate_open("01012345678", "sent", None).is_err());
        assert!(validate_open("01012345678", "receipt", Some(&"x".repeat(121))).is_err());
    }
}
