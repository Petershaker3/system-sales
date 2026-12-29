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
