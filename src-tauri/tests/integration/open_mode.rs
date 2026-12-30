//! Running the shop before it has an account (`ADR-039`, owner decision 2026-10-19).
//!
//! The behaviour under test is the first launch of a new device: no setup form, no
//! password to invent, no lock card — the shop opens on the sales screen and runs.
//! The tests below are therefore about the *open* state specifically: that the
//! open row exists so the shop's writes have something to point at, that resolving
//! an operator works with no token and no session row, that claiming the row ends
//! all of it and hands back a normal signed-in account, and that a shop which
//! already has accounts is untouched by any of this.

use std::sync::Arc;

use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::identity::{Assurance, DomainError, Permission, Role};
use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
use mobile_shop_system_lib::services::identity::{
    auth, bootstrap, open_mode, password, pin, session, users,
};
use mobile_shop_system_lib::services::settings;
use sqlx::SqlitePool;

const PASSWORD: &str = "correct horse battery";
const SELLER_PASSWORD: &str = "seller password 1";

async fn fresh() -> (SqlitePool, Arc<InMemoryTokenStore>) {
    let pool = db::open_in_memory().await.expect("in-memory database");
    (pool, Arc::new(InMemoryTokenStore::new()))
}

/// Row count for a fixed statement. `&'static str` because sqlx borrows the SQL.
async fn count(pool: &SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(pool)
        .await
        .expect("count")
}

/// A shop at first launch: the open row exists, nobody signed in.
async fn open_shop() -> (SqlitePool, Arc<InMemoryTokenStore>) {
    let (pool, tokens) = fresh().await;
    open_mode::ensure_open_account(&pool)
        .await
        .expect("the open owner row")
        .expect("a fresh database has one");
    (pool, tokens)
}

#[tokio::test]
async fn a_fresh_database_makes_one_open_row_and_nothing_else() {
    let (pool, _tokens) = open_shop().await;

    // One row, so attribution has a target — and one credentials row, because
    // `user_credentials.username` is `NOT NULL UNIQUE` for every account (`0003`).
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM users").await, 1);
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM user_credentials").await,
        1,
        "the open row needs its credentials row, or login and resolve refuse it"
    );
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM users WHERE provisional = 1").await,
        1
    );
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM users WHERE provisional = 0").await,
        0,
        "nobody has claimed an account yet"
    );

    // No session row and no token: an open shop is signed in by being the shop's
    // own device, which is a fact about the database, not a credential.
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM sessions").await, 0);

    let started: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_events WHERE event_type = 'open_account_started'")
        .fetch_one(&pool)
        .await
        .expect("audit");
    assert_eq!(started, 1, "making the open row is a recorded event");
}

#[tokio::test]
async fn the_open_row_is_a_manager_that_nobody_can_sign_in_to() {
    let (pool, tokens) = open_shop().await;
    let open = open_mode::open_account(&pool).await.expect("read");
    let id = open.expect("the open row").id;

    assert_eq!(
        auth::login(&pool, tokens.as_ref(), id, "guess").await,
        Err(DomainError::InvalidCredentials),
        "the row's verifier is a random secret nobody is told, so it is not a login"
    );
    assert_eq!(
        auth::login_with_pin(&pool, tokens.as_ref(), id, "1111").await,
        Err(DomainError::PinNotSet),
        "and there is no PIN to type either"
    );
}

#[tokio::test]
async fn the_open_shop_resolves_its_operator_without_a_token() {
    let (pool, tokens) = open_shop().await;

    let resolved = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("a shop with no account has an operator");
    let open = open_mode::open_account(&pool)
        .await
        .expect("read")
        .expect("the open row");

    assert_eq!(resolved.user_id(), open.id, "the operator is the open row");
    assert_eq!(resolved.role(), Role::Manager);
    assert!(resolved.is_open_mode());
    assert!(
        !resolved.must_change_password(),
        "there is no password owed on a row that never had one"
    );
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM sessions").await,
        0,
        "resolving the open operator writes nothing"
    );
}

#[tokio::test]
async fn an_open_shop_sells_freely_but_sensitive_screens_ask_for_the_owner_account() {
    // Routine work needs no account and no password: the till sells. What an
    // open shop must not do is act as an owner it does not have yet — settings,
    // users and cost/profit answer with the one-time setup refusal the UI
    // turns into "create the owner account and PIN", never with an elevation
    // nobody proved.
    let (pool, tokens) = open_shop().await;
    let operator = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the open operator");
    assert_eq!(operator.authorize(Permission::Sell), Ok(()));
    assert_eq!(operator.authorize(Permission::ManageCatalog), Ok(()));
    for permission in [
        Permission::ManageSettings,
        Permission::ManageUsers,
        Permission::ViewCostAndProfit,
    ] {
        assert_eq!(
            operator.authorize(permission),
            Err(DomainError::OwnerAccountSetupRequired),
            "{permission:?} is owner-only, and there is no owner yet"
        );
    }
    assert_eq!(
        session::reauthenticate(&pool, tokens.as_ref(), PASSWORD).await,
        Err(DomainError::OwnerAccountSetupRequired),
        "no password exists to re-prove, so re-authentication cannot elevate the till"
    );
    assert_eq!(
        settings::read_snapshot(&pool, tokens.as_ref())
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_ACCOUNT_SETUP_REQUIRED")
    );
    assert_eq!(
        settings::update(&pool, tokens.as_ref(), "invoice_prefix", "INV-2-")
            .await
            .err()
            .map(|e| e.code()),
        Some("OWNER_ACCOUNT_SETUP_REQUIRED")
    );
}

#[tokio::test]
async fn a_shop_with_accounts_is_left_alone() {
    let (pool, tokens) = fresh().await;
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");

    let made = open_mode::ensure_open_account(&pool)
        .await
        .expect("read the table");
    assert_eq!(made, None, "the shop already has an account to run on");
    assert!(
        !open_mode::is_open(&pool).await.expect("ask"),
        "and it is not open"
    );
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM users").await, 1);

    // The account that exists is still the ordinary kind, and still locked behind
    // its password: `resolve` has no open answer to fall back to.
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM users WHERE provisional = 1").await,
        0
    );
    assert_eq!(
        session::resolve(&pool, tokens.as_ref()).await,
        Err(DomainError::SessionNotFound),
        "a shop with accounts and no session is signed out, not open"
    );
    assert_eq!(created.role, Role::Manager);
}

#[tokio::test]
async fn claiming_the_open_row_ends_open_mode_and_keeps_the_operator_signed_in() {
    let (pool, tokens) = open_shop().await;
    let open = open_mode::open_account(&pool)
        .await
        .expect("read")
        .expect("the open row");

    let claimed = open_mode::claim_open_account(&pool, tokens.as_ref(), "Peter", PASSWORD)
        .await
        .expect("the owner claims the account");

    assert_eq!(claimed.user_id, open.id, "the same row, now the owner's");
    assert_eq!(claimed.display_name, "Peter");
    assert_eq!(claimed.role, Role::Manager);
    assert_eq!(
        claimed.assurance,
        Assurance::Normal,
        "and from here the session is an ordinary sign-in: elevation is earned again"
    );

    assert!(!open_mode::is_open(&pool).await.expect("ask"));
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM users").await, 1);
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM sessions").await,
        1,
        "the claim opened a real session, so the till did not stop"
    );

    let resolved = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the claimed session resolves the ordinary way");
    assert!(
        !resolved.is_open_mode(),
        "the flag is off, so the open answer is gone for good"
    );

    // The password the owner typed is now the only way back in, and it works.
    auth::logout(&pool, tokens.as_ref()).await.expect("sign out");
    assert_eq!(
        session::resolve(&pool, tokens.as_ref()).await,
        Err(DomainError::SessionNotFound),
        "signed out means signed out: there is no open fallback any more"
    );
    auth::login(&pool, tokens.as_ref(), open.id, PASSWORD)
        .await
        .expect("the new password opens the shop");
    assert_eq!(
        auth::login(&pool, tokens.as_ref(), open.id, "old guess")
            .await,
        Err(DomainError::InvalidCredentials)
    );
}

#[tokio::test]
async fn a_second_claim_is_refused_and_writes_nothing() {
    let (pool, tokens) = open_shop().await;
    open_mode::claim_open_account(&pool, tokens.as_ref(), "Peter", PASSWORD)
        .await
        .expect("the first claim");

    let second = open_mode::claim_open_account(&pool, tokens.as_ref(), "Someone Else", PASSWORD)
        .await;
    assert_eq!(second.err(), Some(DomainError::BootstrapAlreadyCompleted));

    let name: String =
        sqlx::query_scalar("SELECT display_name FROM users WHERE provisional = 0")
            .fetch_one(&pool)
            .await
            .expect("the claimed row");
    assert_eq!(name, "Peter", "a refused claim must not rename anything");
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM audit_events WHERE event_type = 'open_account_claimed'")
            .await,
        1
    );
}

#[tokio::test]
async fn a_claim_needs_a_real_name_and_a_real_password() {
    let (pool, tokens) = open_shop().await;

    assert_eq!(
        open_mode::claim_open_account(&pool, tokens.as_ref(), "   ", PASSWORD)
            .await
            .err(),
        Some(DomainError::DisplayNameRequired)
    );
    assert_eq!(
        open_mode::claim_open_account(&pool, tokens.as_ref(), "Peter", "short")
            .await
            .err(),
        Some(DomainError::WeakPassword)
    );
    assert!(
        open_mode::is_open(&pool).await.expect("ask"),
        "a refused claim leaves the shop open rather than half-claimed"
    );
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM users WHERE provisional = 1").await,
        1
    );
}

#[tokio::test]
async fn an_open_shop_cannot_hire_anybody_before_the_owner_claims() {
    // Hiring is user management. Letting the open till create a seller first
    // was the fallback hole: that seller signing out (or their session
    // expiring) landed back on an open manager. The owner claims first, then
    // hires — and the refused hire writes nothing.
    let (pool, tokens) = open_shop().await;
    let operator = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the open operator");

    assert_eq!(
        users::create_user(
            &pool,
            &operator,
            "Youssef",
            "youssef",
            Role::Sales,
            SELLER_PASSWORD,
        )
        .await
        .err(),
        Some(DomainError::OwnerAccountSetupRequired)
    );
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM users").await, 1);
    assert!(
        open_mode::is_open(&pool).await.expect("ask"),
        "the shop is still open, selling, with nobody hired"
    );
}

#[tokio::test]
async fn what_the_open_till_left_behind_does_not_survive_the_claim() {
    // The open operator is a manager, which is what made the manager powers that
    // write a secret reachable on the open row itself (`ADR-039`). They refuse it
    // now — the case below — but the claim answers for more than the paths that
    // happen to be closed today, so the values are planted straight in the row:
    // whatever a till left behind must not outlive the claim, or the owner's new
    // account would still open for whoever stood there before them.
    let (pool, tokens) = open_shop().await;
    let operator = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the open operator");
    let open_id = operator.user_id();

    sqlx::query(
        "UPDATE user_credentials
            SET pin_verifier = 'planted', recovery_verifier = 'planted',
                recovery_created_at = 1, must_change_password = 1
            WHERE user_id = ?1",
    )
    .bind(open_id.as_str())
    .execute(&pool)
    .await
    .expect("plant what an open till must not keep");
    assert_eq!(
        count(
            &pool,
            "SELECT COUNT(*) FROM user_credentials WHERE pin_verifier IS NOT NULL"
        )
        .await,
        1,
        "the setup really did write a PIN verifier"
    );

    open_mode::claim_open_account(&pool, tokens.as_ref(), "Peter", PASSWORD)
        .await
        .expect("the owner claims the account");

    assert_eq!(
        auth::login_with_pin(&pool, tokens.as_ref(), open_id, "1111").await,
        Err(DomainError::PinNotSet),
        "the PIN typed before the claim does not open the owner's account"
    );
    assert_eq!(
        count(
            &pool,
            "SELECT COUNT(*) FROM user_credentials
                WHERE pin_verifier IS NOT NULL OR recovery_verifier IS NOT NULL",
        )
        .await,
        0,
        "the PIN and the recovery code the till left behind are gone, not merely unused"
    );
    let owed: i64 = sqlx::query_scalar("SELECT must_change_password FROM user_credentials")
        .fetch_one(&pool)
        .await
        .expect("the credentials row");
    assert_eq!(
        owed, 0,
        "and the owner is not sent into a forced change on top of the password they chose"
    );
}

#[tokio::test]
async fn the_open_till_is_not_an_account_somebody_can_act_on() {
    // Every manager power that takes an id was asked what it can write on the open
    // row (`ADR-039`). The lists hide the row, so no screen can name it, and no
    // screen offers it as a target — but the commands are the ones that have to be
    // sure. Each answers the way a missing id is answered, and none of them wrote.
    let (pool, tokens) = open_shop().await;
    let operator = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the open operator");
    let open_id = operator.user_id();

    assert_eq!(
        pin::manager_set_pin(&pool, &operator, open_id, "1111").await,
        Err(DomainError::OwnerAccountSetupRequired),
        "no PIN for the till, from whoever is standing at it"
    );
    assert_eq!(
        users::change_role(&pool, &operator, open_id, Role::Sales).await,
        Err(DomainError::OwnerAccountSetupRequired),
        "no demoting the shop's own row out of management"
    );
    assert_eq!(
        users::disable_user(&pool, &operator, open_id).await,
        Err(DomainError::OwnerAccountSetupRequired),
        "disabling answers with the older rule first: a manager cannot sign out their own device"
    );
    assert_eq!(
        users::enable_user(&pool, &operator, open_id).await,
        Err(DomainError::OwnerAccountSetupRequired),
        "not even re-enabling"
    );
    assert_eq!(
        users::set_username(&pool, &operator, open_id, "till").await,
        Err(DomainError::OwnerAccountSetupRequired),
        "and its placeholder login name stays a placeholder"
    );

    assert!(
        open_mode::open_account(&pool)
            .await
            .expect("read")
            .is_some(),
        "the refusals changed nothing: the shop is still open on that row"
    );
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM users WHERE provisional = 1").await,
        1,
        "and it is still the one provisional row"
    );

    // Claimed, it is an account, and the same powers answer it like any other one —
    // the rule is about `provisional`, never about an id.
    open_mode::claim_open_account(&pool, tokens.as_ref(), "Peter", PASSWORD)
        .await
        .expect("the claim");
    // The claim hands back the session `auth::login` made, and a login is
    // `Normal`: the guard above is about `provisional`, and everything else about
    // the ordinary rules is still in force — including that a manager proving
    // themselves for `ManageUsers` types the password they just chose.
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("the owner proves the password");
    let owner = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the owner, freshly proven");
    let seller = users::create_user(&pool, &owner, "Sara", "sara", Role::Sales, SELLER_PASSWORD)
        .await
        .expect("a seller after the claim");
    pin::manager_set_pin(&pool, &owner, seller, "4321")
        .await
        .expect("a seller's PIN is a normal thing to set");
    assert_eq!(
        users::set_username(&pool, &owner, open_id, "peter").await,
        Ok(()),
        "and the row that used to be the till takes a login name of its own"
    );
}

#[tokio::test]
async fn a_legacy_open_row_beside_a_real_manager_is_dead_weight_not_a_fallback() {
    // Shops that hired or promoted somebody while open (the old behaviour)
    // carry a provisional row beside real accounts. That row must never
    // resolve as an operator again: signing out is signing out, claiming it
    // is refused while a manager exists, and the manager still cannot act on
    // the row itself.
    let (pool, tokens) = fresh().await;
    let created = bootstrap::create_first_manager(&pool, "Peter", PASSWORD)
        .await
        .expect("first manager");
    let legacy_id = "00000000-0000-4000-8000-000000000001";
    sqlx::query(
        "INSERT INTO users (id, display_name, role, verifier, failed_attempts, created_at, updated_at, provisional)
         SELECT ?1, 'المحل', 'manager', verifier, 0, created_at, updated_at, 1 FROM users WHERE id = ?2",
    )
    .bind(legacy_id)
    .bind(created.user_id.as_str())
    .execute(&pool)
    .await
    .expect("plant the legacy open row");
    sqlx::query(
        "INSERT INTO user_credentials (user_id, username) VALUES (?1, 'legacy-open')",
    )
    .bind(legacy_id)
    .execute(&pool)
    .await
    .expect("its credentials row");

    assert!(
        !open_mode::is_open(&pool).await.expect("ask"),
        "a real account exists, so the shop is not open whatever row survives"
    );
    assert_eq!(
        session::resolve(&pool, tokens.as_ref()).await,
        Err(DomainError::SessionNotFound),
        "no session means signed out, never the open manager"
    );
    assert_eq!(
        open_mode::claim_open_account(&pool, tokens.as_ref(), "Someone Else", PASSWORD)
            .await
            .err(),
        Some(DomainError::BootstrapAlreadyCompleted),
        "the legacy row cannot be claimed into a second owner"
    );

    auth::login(&pool, tokens.as_ref(), created.user_id, PASSWORD)
        .await
        .expect("the manager signs in");
    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("and proves the password, so `ManageUsers` opens");
    let manager = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the manager's session");
    let legacy = mobile_shop_system_lib::domain::identity::UserId::from_uuid(
        legacy_id.parse().expect("uuid"),
    );
    assert_eq!(
        users::disable_user(&pool, &manager, legacy).await,
        Err(DomainError::UserNotFound),
        "the legacy row cannot be acted on"
    );
    assert_eq!(
        users::change_role(&pool, &manager, legacy, Role::Sales).await,
        Err(DomainError::UserNotFound)
    );
    assert_eq!(
        password::manager_reset_password(&pool, &manager, legacy, "temporary pass phrase").await,
        Err(DomainError::UserNotFound),
        "and no temporary password turns it into somebody's sign-in"
    );

    auth::logout(&pool, tokens.as_ref()).await.expect("sign out");
    assert_eq!(
        session::resolve(&pool, tokens.as_ref()).await,
        Err(DomainError::SessionNotFound),
        "logout is not a promotion to open manager"
    );
}

#[tokio::test]
async fn the_open_row_is_listed_nowhere_until_it_is_an_account() {
    // Both account lists answer "which account do you mean": the login picker and
    // user management (`ADR-039`). The open row is in neither while it is open —
    // there is nothing to sign in with, and every row in the management list is a
    // row somebody can disable or re-role — and both of them show it as soon as the
    // owner claims it, because from then on it is an ordinary account.
    let (pool, tokens) = open_shop().await;
    let operator = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the open operator");

    assert!(
        auth::list_users(&pool).await.expect("read").is_empty(),
        "the picker offers nobody to sign in as"
    );
    assert_eq!(
        users::list_managed(&pool, &operator).await.err(),
        Some(DomainError::OwnerAccountSetupRequired),
        "and user management itself waits for the owner account"
    );

    let open_id = open_mode::open_account(&pool)
        .await
        .expect("read")
        .expect("the open row")
        .id;
    assert_eq!(
        open_id,
        operator.user_id(),
        "while the row itself stays exactly where it was, selling"
    );

    open_mode::claim_open_account(&pool, tokens.as_ref(), "Peter", PASSWORD)
        .await
        .expect("the claim");
    let picker = auth::list_users(&pool).await.expect("read");
    assert_eq!(picker.len(), 1, "claimed, it is a sign-in like any other");
    assert_eq!(picker[0].id, open_id, "the same account, not a new one");

    session::reauthenticate(&pool, tokens.as_ref(), PASSWORD)
        .await
        .expect("the owner proves the password");
    let owner = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the claimed session");
    let managed = users::list_managed(&pool, &owner)
        .await
        .expect("the owner reads the list");
    assert_eq!(managed.len(), 1);
    assert_eq!(managed[0].display_name, "Peter");
}

#[tokio::test]
async fn the_setup_gate_off_is_the_open_row_not_a_forgotten_form() {
    let (pool, _tokens) = fresh().await;
    assert!(
        bootstrap::bootstrap_needed(&pool).await.expect("ask"),
        "before the open row is made, the database is empty and the fallback form \
         is what a broken start-up shows"
    );

    open_mode::ensure_open_account(&pool)
        .await
        .expect("open the shop");
    assert!(
        !bootstrap::bootstrap_needed(&pool).await.expect("ask"),
        "and once the shop is open the gate is off: `ADR-039` replaced the form"
    );
}

#[tokio::test]
async fn a_device_with_nothing_on_it_is_claimed_from_the_same_place() {
    // The first-run form used to be the only door to an owner account on a device with
    // no rows at all. The form is gone (`ADR-039`), and the claim answers that device
    // too — which is what makes the card in الإعدادات the whole story instead of one of
    // two doors that can drift apart. A shop that already has accounts is still refused,
    // so this is not a way to take over somebody else's till.
    let (pool, tokens) = fresh().await;
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM users").await, 0);
    assert!(
        bootstrap::bootstrap_needed(&pool).await.expect("ask"),
        "this is the state the setup screen used to open on"
    );

    let signed_in = open_mode::claim_open_account(&pool, tokens.as_ref(), "Abu Karim", PASSWORD)
        .await
        .expect("an empty device is claimed by the same command");
    assert_eq!(signed_in.role, Role::Manager, "the shop gets a manager");
    assert!(
        !bootstrap::bootstrap_needed(&pool).await.expect("ask"),
        "and the gate the screen used to check is off"
    );

    let session = session::resolve(&pool, tokens.as_ref())
        .await
        .expect("the owner is signed in with the password they chose");
    assert!(
        !session.is_open_mode(),
        "an account was made, so the ordinary rules are on"
    );
    assert!(
        !open_mode::is_open(&pool).await.expect("ask"),
        "no open row was ever made on this device, and none is needed"
    );

    assert_eq!(
        open_mode::claim_open_account(&pool, tokens.as_ref(), "Someone Else", PASSWORD).await,
        Err(DomainError::BootstrapAlreadyCompleted),
        "one account, one shot — the same refusal the open row gives a double submit"
    );
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM users").await,
        1,
        "and the second submit wrote nothing"
    );
}
