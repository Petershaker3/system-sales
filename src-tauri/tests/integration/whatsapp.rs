//! WhatsApp open-conversation log (`0066`): an opening is recorded with its
//! actor, number, kind, and reference — and nothing here claims a send.

use super::{fresh, PASSWORD};
use mobile_shop_system_lib::services::identity::{auth, bootstrap};
use mobile_shop_system_lib::services::whatsapp;

#[tokio::test]
async fn an_opening_is_recorded_and_listed_newest_first() {
    let (pool, tokens) = fresh().await;
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");
    auth::login(&pool, tokens.as_ref(), created.user_id, PASSWORD)
        .await
        .expect("login");

    let entry = whatsapp::record_open(
        &pool,
        tokens.as_ref(),
        "+20 101 234 5678",
        "repair_ready",
        Some("R-1091"),
    )
    .await
    .expect("record opening");
    assert_eq!(entry.phone, "01012345678");
    assert_eq!(entry.kind, "repair_ready");
    assert_eq!(entry.reference.as_deref(), Some("R-1091"));
    assert_eq!(entry.actor_name.as_deref(), Some("Peter"));

    whatsapp::record_open(&pool, tokens.as_ref(), "01112345678", "owner_summary", None)
        .await
        .expect("second opening");

    let listed = whatsapp::list_recent(&pool, tokens.as_ref(), 30)
        .await
        .expect("list log");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].kind, "owner_summary", "newest first");
    assert_eq!(listed[1].kind, "repair_ready");

    // The dummy and fake prefixes never enter the log.
    for bad in ["01000000000", "01312345678"] {
        assert!(
            whatsapp::record_open(&pool, tokens.as_ref(), bad, "receipt", None)
                .await
                .is_err(),
            "{bad}"
        );
    }
    let listed = whatsapp::list_recent(&pool, tokens.as_ref(), 30)
        .await
        .expect("list log again");
    assert_eq!(listed.len(), 2, "refusals recorded nothing");
}

#[tokio::test]
async fn openings_older_than_twelve_months_are_cleaned_up() {
    let (pool, tokens) = fresh().await;
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");
    auth::login(&pool, tokens.as_ref(), created.user_id, PASSWORD)
        .await
        .expect("login");

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i64;
    // One row past the 12-month retention, one just inside it.
    for (id, age_ms, reference) in [
        ("old-row", whatsapp::RETENTION_MS + 86_400_000, "OLD"),
        ("kept-row", whatsapp::RETENTION_MS - 86_400_000, "KEPT"),
    ] {
        sqlx::query(
            "INSERT INTO whatsapp_open_log
             (id, occurred_at, actor_id, actor_name, phone, kind, reference)
             VALUES (?1, ?2, NULL, NULL, '01012345678', 'receipt', ?3)",
        )
        .bind(id)
        .bind(now_ms - age_ms)
        .bind(reference)
        .execute(&pool)
        .await
        .expect("seed log row");
    }

    // Recording a new opening enforces retention in the same transaction.
    whatsapp::record_open(&pool, tokens.as_ref(), "01112345678", "service", None)
        .await
        .expect("record opening");

    let listed = whatsapp::list_recent(&pool, tokens.as_ref(), 30)
        .await
        .expect("list log");
    let references: Vec<Option<&str>> =
        listed.iter().map(|e| e.reference.as_deref()).collect();
    assert!(
        !references.contains(&Some("OLD")),
        "older than 12 months is deleted: {references:?}"
    );
    assert!(
        references.contains(&Some("KEPT")),
        "inside 12 months is kept: {references:?}"
    );
    assert_eq!(listed.len(), 2, "kept row + the new opening");
}
