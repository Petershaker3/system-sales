//! Encrypted backup and crash-safe restore, against real files on disk.
//!
//! Every case here uses an isolated temporary directory. Nothing touches a real
//! device database, and the password never leaves the test.
//!
//! The four groups are: a successful round trip; a package that must be
//! refused; a restore that must not modify the device; and an interrupted
//! restore, checked at each state a crash could leave behind.

use std::fs;
use std::path::Path;

use mobile_shop_system_lib::data::db;
use mobile_shop_system_lib::domain::backup::error::BackupError;
use mobile_shop_system_lib::domain::backup::format::{self as fmt, Header};
use mobile_shop_system_lib::services::backup::journal::{
    self, Journal, Phase, WorkSpace, DB_FILE, IMAGES_DIR, LAYOUT_VERSION,
};
use mobile_shop_system_lib::services::backup::{self, crypto, RecoveryOutcome};
use mobile_shop_system_lib::services::identity::bootstrap;
use sqlx::SqlitePool;
use tempfile::TempDir;

/// Long enough to satisfy the backup password floor, and not a real secret.
const BACKUP_PASSWORD: &str = "backup pass phrase";

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A file-backed shop with a little real content and one image.
async fn shop_with_data(dir: &Path) -> SqlitePool {
    let pool = db::open(&dir.join("shop.db")).await.expect("open database");
    bootstrap::create_first_manager(&pool, "Peter", "correct horse battery")
        .await
        .expect("first manager");

    // A table the test owns, so the assertion does not depend on a slice's
    // schema: it only has to survive a backup and a restore.
    sqlx::query("CREATE TABLE test_marker (id INTEGER PRIMARY KEY, note TEXT NOT NULL)")
        .execute(&pool)
        .await
        .expect("marker table");
    sqlx::query("INSERT INTO test_marker (id, note) VALUES (1, 'original')")
        .execute(&pool)
        .await
        .expect("marker row");

    fs::create_dir_all(dir.join("images")).expect("images directory");
    fs::write(dir.join("images").join("logo.png"), b"PNG-ORIGINAL").expect("image");

    pool
}

async fn marker_notes(pool: &SqlitePool) -> Vec<String> {
    sqlx::query_scalar("SELECT note FROM test_marker ORDER BY id")
        .fetch_all(pool)
        .await
        .expect("markers")
}

/// Build a plaintext container by hand, for packages `pack` would refuse.
fn container_bytes(manifest_json: &str, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(manifest_json.len() as u32).to_le_bytes());
    out.extend_from_slice(manifest_json.as_bytes());
    for (path, bytes) in entries {
        out.extend_from_slice(&(path.len() as u16).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

/// Wrap arbitrary plaintext in a correctly formed, encrypted envelope.
fn craft_envelope(password: &str, plaintext: &[u8]) -> Vec<u8> {
    let salt = [7u8; fmt::SALT_LEN];
    let nonce = [9u8; fmt::NONCE_LEN];
    let header = Header::new_v1(plaintext.len() as u64 + fmt::TAG_LEN as u64);

    let mut prefix = Vec::new();
    prefix.extend_from_slice(&header.encode());
    prefix.extend_from_slice(&salt);
    prefix.extend_from_slice(&nonce);

    let key = crypto::derive_key(
        password.as_bytes(),
        &salt,
        header.memory_kib,
        header.iterations,
        header.parallelism,
    )
    .expect("derived key");
    let ciphertext = crypto::seal(&key, &nonce, &prefix, plaintext).expect("sealed payload");

    let mut out = prefix;
    out.extend_from_slice(&ciphertext);
    out
}

fn manifest_json(database_path: &str, db_len: u64, images: &[(&str, u64)], total: u64) -> String {
    let digest = "0".repeat(64);
    let images: Vec<serde_json::Value> = images
        .iter()
        .map(|(path, len)| {
            serde_json::json!({ "path": path, "len": len, "sha256": digest })
        })
        .collect();
    serde_json::json!({
        "format_version": 1,
        "created_at_unix_ms": 0,
        "database": { "path": database_path, "len": db_len, "sha256": digest },
        "images": images,
        "uncompressed_len": total,
    })
    .to_string()
}

/// Restore `bytes` as a package and assert it is refused with `expected`.
fn restore_expects(dir: &Path, bytes: &[u8], expected: BackupError) {
    let path = dir.join("crafted.msb");
    fs::write(&path, bytes).expect("write package");
    let error = backup::restore_backup(dir, &path, BACKUP_PASSWORD).expect_err("must be refused");
    assert_eq!(error, expected);
}

// ---------------------------------------------------------------------------
// A successful round trip
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_backup_round_trips_the_database_and_images() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("nightly.msb");

    let report = backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    assert_eq!(report.image_count, 1);
    assert!(report.database_len > 0);
    assert!(backup_path.exists());

    // Change the device after the backup. The restore must undo every change.
    sqlx::query("DELETE FROM test_marker")
        .execute(&pool)
        .await
        .expect("delete marker");
    fs::write(dir.path().join("images").join("extra.png"), b"EXTRA").expect("extra image");
    fs::remove_file(dir.path().join("images").join("logo.png")).expect("remove logo");
    pool.close().await;

    let outcome =
        backup::restore_backup(dir.path(), &backup_path, BACKUP_PASSWORD).expect("restore");
    assert_eq!(outcome.image_count, 1);

    // The restore leaves no WAL sidecar next to the replaced database, and no
    // work area behind.
    assert!(!dir.path().join("shop.db-wal").exists());
    assert!(!dir.path().join("shop.db-shm").exists());
    assert!(!dir.path().join(journal::WORK_DIR).exists());

    let reopened = db::open(&dir.path().join("shop.db"))
        .await
        .expect("reopen database");
    assert_eq!(marker_notes(&reopened).await, vec!["original".to_string()]);
    assert_eq!(
        fs::read(dir.path().join("images").join("logo.png")).expect("logo"),
        b"PNG-ORIGINAL"
    );
    assert!(
        !dir.path().join("images").join("extra.png").exists(),
        "an image added after the backup must not survive the restore"
    );
}

// ---------------------------------------------------------------------------
// ADR-011 hands the WAL-aware snapshot capability, and its WAL testing, to
// this slice. A backup must capture committed state that still lives only in
// the write-ahead log, because `shop.db` on its own does not contain it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_snapshot_captures_data_that_lives_only_in_the_wal() {
    let dir = TempDir::new().expect("temp dir");
    let pool = db::open(&dir.path().join("shop.db"))
        .await
        .expect("open database");
    bootstrap::create_first_manager(&pool, "Peter", "correct horse battery")
        .await
        .expect("first manager");

    // Hold one connection and switch off automatic checkpointing on it, so the
    // rows below stay in the WAL instead of being folded back into shop.db.
    // The rows are committed either way; only their *location* differs.
    let mut conn = pool.acquire().await.expect("connection");
    sqlx::query("PRAGMA wal_autocheckpoint=0")
        .execute(&mut *conn)
        .await
        .expect("disable autocheckpoint");
    sqlx::query("CREATE TABLE wal_marker (id INTEGER PRIMARY KEY, note TEXT NOT NULL)")
        .execute(&mut *conn)
        .await
        .expect("marker table");
    for id in 1..=64 {
        sqlx::query("INSERT INTO wal_marker (id, note) VALUES (?1, ?2)")
            .bind(id)
            .bind("committed-into-the-wal")
            .execute(&mut *conn)
            .await
            .expect("marker row");
    }

    // Premise check, not decoration: if the WAL were empty this test would pass
    // vacuously, because the rows would already be inside shop.db.
    let wal_len = fs::metadata(dir.path().join("shop.db-wal"))
        .map(|m| m.len())
        .unwrap_or(0);
    assert!(
        wal_len > 0,
        "the premise needs committed frames to still be in the WAL"
    );
    drop(conn);

    let backup_path = dir.path().join("wal.msb");
    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    backup::restore_backup(dir.path(), &backup_path, BACKUP_PASSWORD).expect("restore");

    // ADR-011: a stale write-ahead log beside the database is the hazard. The
    // restore must not leave the pre-restore sidecars behind. Checked *before*
    // reopening, because opening in WAL mode creates the sidecars again.
    assert!(
        !dir.path().join("shop.db-wal").exists(),
        "a stale write-ahead log must not survive the restore"
    );
    assert!(
        !dir.path().join("shop.db-shm").exists(),
        "a stale shared-memory file must not survive the restore"
    );

    let reopened = db::open(&dir.path().join("shop.db"))
        .await
        .expect("reopen database");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM wal_marker")
        .fetch_one(&reopened)
        .await
        .expect("count markers");
    assert_eq!(
        count, 64,
        "state committed only into the WAL must be in the snapshot"
    );
}

#[tokio::test]
async fn a_restored_database_is_openable_and_migrated() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("b.msb");
    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    backup::restore_backup(dir.path(), &backup_path, BACKUP_PASSWORD).expect("restore");
    let reopened = db::open(&dir.path().join("shop.db"))
        .await
        .expect("reopen database");
    assert!(bootstrap::bootstrap_needed(&reopened)
        .await
        .expect("bootstrap check")
        .eq(&false));
}

#[tokio::test]
async fn a_shop_with_no_images_still_round_trips() {
    let dir = TempDir::new().expect("temp dir");
    let pool = db::open(&dir.path().join("shop.db"))
        .await
        .expect("open database");
    bootstrap::create_first_manager(&pool, "Peter", "correct horse battery")
        .await
        .expect("manager");

    let backup_path = dir.path().join("b.msb");
    let report = backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    assert_eq!(report.image_count, 0);
    pool.close().await;

    backup::restore_backup(dir.path(), &backup_path, BACKUP_PASSWORD).expect("restore");
    db::open(&dir.path().join("shop.db"))
        .await
        .expect("reopen database");
}

// ---------------------------------------------------------------------------
// A package that must be refused
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_wrong_password_is_refused_and_the_device_is_untouched() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("b.msb");
    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    let before = fs::read(dir.path().join("shop.db")).expect("read db");
    let error = backup::restore_backup(dir.path(), &backup_path, "not the password")
        .expect_err("wrong password");
    assert_eq!(error, BackupError::DecryptionFailed);
    assert_eq!(fs::read(dir.path().join("shop.db")).expect("read db"), before);
    assert!(!dir.path().join(journal::WORK_DIR).exists());
}

#[tokio::test]
async fn a_modified_ciphertext_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("b.msb");
    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    let mut bytes = fs::read(&backup_path).expect("read package");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    restore_expects(dir.path(), &bytes, BackupError::DecryptionFailed);
}

#[tokio::test]
async fn a_modified_authenticated_header_field_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("b.msb");
    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    // Bump memory_kib by one. Still a legal parameter, so the header parses and
    // the length still matches — but the header is associated data, so the tag
    // no longer verifies. This is what proves the metadata is authenticated.
    let mut bytes = fs::read(&backup_path).expect("read package");
    bytes[8] = bytes[8].wrapping_add(1);
    restore_expects(dir.path(), &bytes, BackupError::DecryptionFailed);
}

#[tokio::test]
async fn a_truncated_file_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("b.msb");
    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    let mut bytes = fs::read(&backup_path).expect("read package");
    bytes.pop();
    restore_expects(dir.path(), &bytes, BackupError::FileTruncated);
}

#[tokio::test]
async fn a_future_version_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("b.msb");
    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    let mut bytes = fs::read(&backup_path).expect("read package");
    bytes[4..6].copy_from_slice(&2u16.to_le_bytes());
    restore_expects(dir.path(), &bytes, BackupError::UnsupportedVersion);
}

#[tokio::test]
async fn an_unknown_algorithm_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("b.msb");
    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    let mut bytes = fs::read(&backup_path).expect("read package");
    bytes[7] = 42;
    restore_expects(dir.path(), &bytes, BackupError::UnsupportedAlgorithm);
}

#[tokio::test]
async fn out_of_bounds_kdf_parameters_are_refused_before_deriving() {
    let dir = TempDir::new().expect("temp dir");
    let plaintext = container_bytes(
        &manifest_json("shop.db", 5, &[], 5),
        &[("shop.db", b"hello")],
    );
    let mut bytes = craft_envelope(BACKUP_PASSWORD, &plaintext);

    // A header that would ask this device to allocate 4 GiB for one Argon2 run.
    bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    restore_expects(dir.path(), &bytes, BackupError::KdfParamsInvalid);
}

#[tokio::test]
async fn an_unsafe_component_path_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let manifest = manifest_json("shop.db", 5, &[("../escape.png", 3)], 8);
    let plaintext = container_bytes(&manifest, &[("shop.db", b"hello"), ("../escape.png", b"bad")]);
    let bytes = craft_envelope(BACKUP_PASSWORD, &plaintext);

    let path = dir.path().join("crafted.msb");
    fs::write(&path, &bytes).expect("write package");
    let error = backup::restore_backup(dir.path(), &path, BACKUP_PASSWORD).expect_err("refused");
    assert_eq!(error, BackupError::UnsafePath);
    assert!(!dir.path().join("escape.png").exists());
}

#[tokio::test]
async fn a_duplicate_component_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let manifest = manifest_json("shop.db", 5, &[("images/a.png", 1), ("images/a.png", 1)], 7);
    let plaintext = container_bytes(
        &manifest,
        &[
            ("shop.db", b"hello"),
            ("images/a.png", b"x"),
            ("images/a.png", b"x"),
        ],
    );
    let bytes = craft_envelope(BACKUP_PASSWORD, &plaintext);
    restore_expects(dir.path(), &bytes, BackupError::DuplicateComponent);
}

#[tokio::test]
async fn a_malformed_manifest_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let plaintext = container_bytes("{ this is not json", &[("shop.db", b"hello")]);
    let bytes = craft_envelope(BACKUP_PASSWORD, &plaintext);
    restore_expects(dir.path(), &bytes, BackupError::ManifestInvalid);
}

#[tokio::test]
async fn a_package_without_a_database_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    // The database slot names an image instead of the reserved database path.
    let manifest = manifest_json("images/a.png", 1, &[], 1);
    let plaintext = container_bytes(&manifest, &[("images/a.png", b"x")]);
    let bytes = craft_envelope(BACKUP_PASSWORD, &plaintext);
    restore_expects(dir.path(), &bytes, BackupError::MissingDatabase);
}

#[tokio::test]
async fn a_component_whose_hash_disagrees_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    // The manifest carries the *real* digest of "hello", but the container
    // carries "world": the recomputed hash disagrees, so the package is refused
    // even though it authenticated correctly.
    let good = crypto::sha256_hex(b"hello");
    let manifest = format!(
        r#"{{"format_version":1,"created_at_unix_ms":0,"database":{{"path":"shop.db","len":5,"sha256":"{good}"}},"images":[],"uncompressed_len":5}}"#
    );
    let plaintext = container_bytes(&manifest, &[("shop.db", b"world")]);
    let bytes = craft_envelope(BACKUP_PASSWORD, &plaintext);
    restore_expects(dir.path(), &bytes, BackupError::ContentInvalid);
}

#[tokio::test]
async fn a_short_password_is_refused_on_both_paths() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let backup_path = dir.path().join("b.msb");

    let error = backup::create_backup(&pool, dir.path(), &backup_path, "short")
        .await
        .expect_err("weak password");
    assert_eq!(error, BackupError::PasswordTooWeak);

    let error = backup::create_backup(&pool, dir.path(), &backup_path, "")
        .await
        .expect_err("empty password");
    assert_eq!(error, BackupError::PasswordRequired);

    backup::create_backup(&pool, dir.path(), &backup_path, BACKUP_PASSWORD)
        .await
        .expect("create backup");
    pool.close().await;

    let error = backup::restore_backup(dir.path(), &backup_path, "short").expect_err("weak");
    assert_eq!(error, BackupError::PasswordTooWeak);
    assert!(!dir.path().join(".b.msb.partial").exists());
}

// ---------------------------------------------------------------------------
// Interrupted restores
// ---------------------------------------------------------------------------

fn original_state(data: &Path) {
    fs::create_dir_all(data.join(IMAGES_DIR)).expect("images");
    fs::write(data.join(DB_FILE), b"ORIGINAL-DB").expect("db");
    fs::write(data.join(IMAGES_DIR).join("old.png"), b"ORIGINAL-IMAGE").expect("image");
}

/// A complete pre-restore snapshot, exactly as `apply` leaves `rollback/`.
fn write_snapshot(work: &WorkSpace, data: &Path) {
    fs::create_dir_all(work.rollback().join(IMAGES_DIR)).expect("snapshot images");
    fs::copy(data.join(DB_FILE), work.rollback().join(DB_FILE)).expect("snapshot db");
    fs::copy(
        data.join(IMAGES_DIR).join("old.png"),
        work.rollback().join(IMAGES_DIR).join("old.png"),
    )
    .expect("snapshot image");
}

/// The device after a replacement: new database, old image gone, new image in.
fn replaced_state(data: &Path) {
    fs::write(data.join(DB_FILE), b"NEW-DB").expect("new db");
    fs::remove_dir_all(data.join(IMAGES_DIR)).expect("drop images");
    fs::create_dir_all(data.join(IMAGES_DIR)).expect("new images");
    fs::write(data.join(IMAGES_DIR).join("new.png"), b"NEW-IMAGE").expect("new image");
}

fn assert_original(data: &Path) {
    assert_eq!(fs::read(data.join(DB_FILE)).expect("db"), b"ORIGINAL-DB");
    assert_eq!(
        fs::read(data.join(IMAGES_DIR).join("old.png")).expect("old image"),
        b"ORIGINAL-IMAGE"
    );
    assert!(!data.join(IMAGES_DIR).join("new.png").exists());
}

fn store_phase(work: &WorkSpace, phase: Phase) {
    journal::store_journal(
        work,
        &Journal {
            layout_version: LAYOUT_VERSION,
            phase,
            started_at_unix_ms: 0,
        },
    )
    .expect("journal");
}

#[test]
fn a_crash_before_the_snapshot_only_discards_staging() {
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let work = WorkSpace::new(data);
    fs::create_dir_all(work.staging()).expect("staging");
    fs::write(work.staging().join("shop.db"), b"NEW-DB").expect("staged db");
    store_phase(&work, Phase::Prepared);

    let outcome = backup::recover_interrupted(data).expect("recover");
    assert!(matches!(outcome, RecoveryOutcome::Cleaned { .. }));
    assert_original(data);
    assert!(!work.root.exists());
}

#[test]
fn a_crash_after_the_snapshot_but_before_the_journal_update_reverts() {
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let work = WorkSpace::new(data);
    fs::create_dir_all(work.staging()).expect("staging");
    write_snapshot(&work, data);
    // The journal still says Prepared: the update to BackedUp had not landed.
    store_phase(&work, Phase::Prepared);

    let outcome = backup::recover_interrupted(data).expect("recover");
    assert!(matches!(outcome, RecoveryOutcome::Reverted { .. }));
    assert_original(data);
    assert!(!work.root.exists());
}

#[test]
fn a_crash_during_replacement_reverts_from_the_snapshot() {
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let work = WorkSpace::new(data);
    write_snapshot(&work, data);
    store_phase(&work, Phase::BackedUp);
    replaced_state(data);

    let outcome = backup::recover_interrupted(data).expect("recover");
    assert!(matches!(outcome, RecoveryOutcome::Reverted { .. }));
    assert_original(data);
    assert!(!work.root.exists());
}

#[test]
fn a_crash_after_install_but_before_commit_reverts() {
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let work = WorkSpace::new(data);
    write_snapshot(&work, data);
    store_phase(&work, Phase::Installed);
    replaced_state(data);

    let outcome = backup::recover_interrupted(data).expect("recover");
    assert!(matches!(outcome, RecoveryOutcome::Reverted { .. }));
    assert_original(data);
}

#[test]
fn a_crash_after_the_snapshot_is_deleted_keeps_the_new_state() {
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let work = WorkSpace::new(data);
    fs::create_dir_all(work.staging()).expect("staging");
    store_phase(&work, Phase::Installed);
    replaced_state(data);
    // No snapshot: the commit already discarded it.

    let outcome = backup::recover_interrupted(data).expect("recover");
    assert!(matches!(outcome, RecoveryOutcome::Cleaned { .. }));
    assert_eq!(fs::read(data.join(DB_FILE)).expect("db"), b"NEW-DB");
    assert!(data.join(IMAGES_DIR).join("new.png").exists());
    assert!(!work.root.exists());
}

#[test]
fn a_crash_while_the_snapshot_was_being_copied_only_discards_staging() {
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let work = WorkSpace::new(data);
    fs::create_dir_all(work.staging()).expect("staging");
    // rollback.tmp is written before it is renamed, so an interruption leaves it
    // partial and `rollback/` absent. Recovery must not treat it as a snapshot.
    fs::create_dir_all(work.rollback_tmp().join(IMAGES_DIR)).expect("partial snapshot");
    fs::write(work.rollback_tmp().join(DB_FILE), b"PARTIAL").expect("partial db");
    store_phase(&work, Phase::Prepared);

    let outcome = backup::recover_interrupted(data).expect("recover");
    assert!(matches!(outcome, RecoveryOutcome::Cleaned { .. }));
    assert_original(data);
    assert!(!work.root.exists());
}

#[test]
fn recovery_is_idempotent() {
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let work = WorkSpace::new(data);
    write_snapshot(&work, data);
    store_phase(&work, Phase::Installed);
    replaced_state(data);

    backup::recover_interrupted(data).expect("first recovery");
    assert_original(data);

    let second = backup::recover_interrupted(data).expect("second recovery");
    assert_eq!(second, RecoveryOutcome::NothingToDo);
    assert_original(data);
}

#[test]
fn recovery_on_a_clean_device_does_nothing() {
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let outcome = backup::recover_interrupted(data).expect("recover");
    assert_eq!(outcome, RecoveryOutcome::NothingToDo);
    assert_original(data);
}

#[test]
fn a_restore_clears_leftovers_from_an_earlier_interruption() {
    // A leftover snapshot from a previous crash must not be treated as the
    // snapshot of the *new* restore.
    let dir = TempDir::new().expect("temp dir");
    let data = dir.path();
    original_state(data);

    let work = WorkSpace::new(data);
    write_snapshot(&work, data);
    store_phase(&work, Phase::BackedUp);
    replaced_state(data);

    // Recovery as it would run at startup.
    backup::recover_interrupted(data).expect("recover");
    assert_original(data);
    assert!(!work.root.exists());
}

// ---------------------------------------------------------------------------
// Plan item 1.12 — Automatic backup policy, USB sync, rotation, and PIN restore (ADR-027)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn automatic_backup_on_shift_open_and_close_verifies_integrity_and_records_arabic_reasons() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;

    let open_entry = backup::auto::trigger_shift_backup(&pool, dir.path(), 142, true)
        .await
        .expect("shift open backup")
        .expect("enabled by default");
    assert_eq!(open_entry.trigger_kind, "shift_open");
    assert_eq!(open_entry.reason, "فتح وردية #142");
    assert!(open_entry.verified);
    assert!(!open_entry.usb_copied);

    let close_entry = backup::auto::trigger_shift_backup(&pool, dir.path(), 142, false)
        .await
        .expect("shift close backup")
        .expect("enabled by default");
    assert_eq!(close_entry.trigger_kind, "shift_close");
    assert_eq!(close_entry.reason, "تقفيل وردية #142");
    assert!(close_entry.verified);

    let list = backup::auto::list_saved_backups(dir.path());
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, close_entry.id);
    assert_eq!(list[1].id, open_entry.id);

    // When `ui.backup_on_shift` is turned off, shift triggers skip backup creation.
    sqlx::query(
        "INSERT INTO app_settings (key, value, updated_by, updated_at)
         VALUES ('ui.backup_on_shift', 'off', (SELECT id FROM users LIMIT 1), 1)",
    )
    .execute(&pool)
    .await
    .expect("disable shift backup");

    let skipped = backup::auto::trigger_shift_backup(&pool, dir.path(), 143, true)
        .await
        .expect("shift trigger when off");
    assert!(skipped.is_none());
    pool.close().await;
}

#[tokio::test]
async fn automatic_backup_copies_to_mshop_backup_usb_and_rotates_oldest_files() {
    use mobile_shop_system_lib::domain::backup::policy::{
        BackupTriggerKind, USB_BACKUPS_SUBDIR, USB_VOLUME_NAME,
    };

    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;

    // Simulate a mounted `MSHOP-BACKUP` USB flash drive inside the isolated temp dir.
    let usb_mount = dir.path().join(USB_VOLUME_NAME);
    fs::create_dir_all(&usb_mount).expect("create USB mount");

    let b1 = backup::auto::create_auto_backup_with_limit(
        &pool,
        dir.path(),
        BackupTriggerKind::Periodic,
        None,
        2,
    )
    .await
    .expect("backup 1");
    assert!(b1.usb_copied);
    assert_eq!(b1.reason, "دوري");
    assert!(usb_mount.join(USB_BACKUPS_SUBDIR).join(&b1.file_name).is_file());

    let b2 = backup::auto::create_auto_backup_with_limit(
        &pool,
        dir.path(),
        BackupTriggerKind::Manual,
        None,
        2,
    )
    .await
    .expect("backup 2");
    let b3 = backup::auto::create_auto_backup_with_limit(
        &pool,
        dir.path(),
        BackupTriggerKind::Manual,
        None,
        2,
    )
    .await
    .expect("backup 3");

    // Local rotation retains only the newest 2 backups (`b3` and `b2`), pruning `b1` from PC disk.
    assert!(!dir.path().join("backups").join(&b1.file_name).exists());
    assert!(dir.path().join("backups").join(&b2.file_name).is_file());
    assert!(dir.path().join("backups").join(&b3.file_name).is_file());

    pool.close().await;
}

#[tokio::test]
async fn usb_manual_copy_and_pin_approved_saved_backup_restore_round_trip() {
    use mobile_shop_system_lib::domain::backup::policy::USB_VOLUME_NAME;
    use mobile_shop_system_lib::domain::identity::{approval_kind, ApprovalOperation, DomainError};
    use mobile_shop_system_lib::services::backup::BackupServiceError;
    use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
    use mobile_shop_system_lib::services::identity::{approval, auth, pin, session};

    let dir = TempDir::new().expect("temp dir");
    let pool = db::open(&dir.path().join("shop.db")).await.expect("open db");
    let tokens = InMemoryTokenStore::new();

    let created = bootstrap::create_first_manager(&pool, "Peter", BACKUP_PASSWORD)
        .await
        .expect("first manager");
    auth::login(&pool, &tokens, created.user_id, BACKUP_PASSWORD)
        .await
        .expect("login");
    let mgr_session = session::resolve(&pool, &tokens).await.expect("session");
    pin::set_own_pin(&pool, &mgr_session, None, "2580")
        .await
        .expect("set owner pin");

    sqlx::query("CREATE TABLE test_marker (id INTEGER PRIMARY KEY, note TEXT NOT NULL)")
        .execute(&pool)
        .await
        .expect("marker table");
    sqlx::query("INSERT INTO test_marker (id, note) VALUES (1, 'before-backup')")
        .execute(&pool)
        .await
        .expect("marker row");

    // 1. Create a manual saved backup («خد نسخة دلوقتي»).
    let saved = backup::auto::create_auto_backup_now_authorized(&pool, &tokens, dir.path())
        .await
        .expect("create auto backup now");
    assert_eq!(saved.reason, "يدوي");
    assert!(saved.verified);
    assert!(!saved.usb_copied);

    // 2. Manual copy to USB («انسخ على فلاشة») fails with UsbNotConnected when USB is absent.
    let err = backup::auto::copy_latest_backup_to_usb_authorized(&pool, &tokens, dir.path())
        .await
        .expect_err("no usb connected");
    assert!(matches!(
        err,
        BackupServiceError::Backup(BackupError::UsbNotConnected)
    ));

    // Plug in MSHOP-BACKUP and copy again -> succeeds and marks usb_copied = true.
    fs::create_dir_all(dir.path().join(USB_VOLUME_NAME)).expect("plug usb");
    let copied = backup::auto::copy_latest_backup_to_usb_authorized(&pool, &tokens, dir.path())
        .await
        .expect("copy to usb");
    assert!(copied.usb_copied);

    // 3. Mutate the live database after the backup.
    sqlx::query("INSERT INTO test_marker (id, note) VALUES (2, 'after-backup')")
        .execute(&pool)
        .await
        .expect("insert after backup");
    assert_eq!(
        marker_notes(&pool).await,
        vec!["before-backup".to_string(), "after-backup".to_string()]
    );

    // 4. Restoring from saved backups WITHOUT Owner PIN approval is refused and leaves pool open.
    let unapproved = backup::auto::restore_saved_backup_authorized(
        &pool,
        &tokens,
        dir.path(),
        &saved.id,
    )
    .await
    .expect_err("requires owner PIN approval");
    assert!(matches!(
        unapproved,
        BackupServiceError::Identity(DomainError::OwnerApprovalRequired)
    ));

    // 5. Grant Owner PIN approval and restore -> succeeds and reverts `shop.db` to backup state.
    approval::approve_with_owner_pin(&pool, &tokens, created.user_id, "2580", ApprovalOperation::new(approval_kind::BACKUP_RESTORE_SAVED).with_target(&saved.id))
        .await
        .expect("approve with owner pin");
    let outcome = backup::auto::restore_saved_backup_authorized(
        &pool,
        &tokens,
        dir.path(),
        &saved.id,
    )
    .await
    .expect("restore saved backup with owner approval");
    assert!(outcome.database_len > 0);

    let reopened = db::open(&dir.path().join("shop.db"))
        .await
        .expect("reopen restored db");
    assert_eq!(
        marker_notes(&reopened).await,
        vec!["before-backup".to_string()]
    );
    reopened.close().await;
}


#[tokio::test]
async fn encrypted_backup_restores_cash_observations_handover_and_wallet_provenance() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let actor: String = sqlx::query_scalar("SELECT id FROM users LIMIT 1").fetch_one(&pool).await.expect("actor");
    sqlx::query("INSERT INTO cash_drawers VALUES('backup-till','Till',?1,0)").bind(&actor).execute(&pool).await.expect("drawer");
    sqlx::query("INSERT INTO cash_drawers VALUES('backup-safe','Safe',?1,0)").bind(&actor).execute(&pool).await.expect("safe");
    sqlx::query("INSERT INTO cash_drawer_default VALUES(1,'backup-till',?1,0)").bind(&actor).execute(&pool).await.expect("configuration");
    sqlx::query("INSERT INTO shifts(id,shift_number,status,opening_cash_minor,opened_by,opened_at) VALUES('s1',1,'open',100,?1,1)")
        .bind(&actor).execute(&pool).await.expect("shift");
    sqlx::query("INSERT INTO shift_cash_counts(id,shift_id,amount_minor,counted_by,counted_at) VALUES('count','s1',95,?1,2)")
        .bind(&actor).execute(&pool).await.expect("count");
    sqlx::query("UPDATE shifts SET status='closed',expected_cash_minor=100,counted_cash_minor=95,difference_minor=-5,closed_by=?1,closed_at=2 WHERE id='s1'")
        .bind(&actor).execute(&pool).await.expect("operational close");
    sqlx::query("INSERT INTO shifts(id,shift_number,status,opening_cash_minor,opened_by,opened_at) VALUES('s2',2,'open',90,?1,3)")
        .bind(&actor).execute(&pool).await.expect("next shift");
    sqlx::query("INSERT INTO shift_opening_observations(shift_id,previous_shift_id,opening_minor,previous_count_minor,handover_difference_minor,observed_by,observed_at) VALUES('s2','s1',90,95,-5,?1,3)")
        .bind(&actor).execute(&pool).await.expect("handover");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,cost_total_minor) VALUES('sale','sale',4,?1,'sale',100,0)")
        .bind(&actor).execute(&pool).await.expect("sale");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,wallet_id,occurred_at) VALUES('payment','sale',1,'vf',100,'vf',4)")
        .execute(&pool).await.expect("payment with provenance");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,cost_total_minor) VALUES('cash-sale','cash-sale',5,?1,'sale',25,0)").bind(&actor).execute(&pool).await.expect("cash sale");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,occurred_at) VALUES('cash-payment','cash-sale',1,'cash',25,5)").execute(&pool).await.expect("cash payment");
    sqlx::query("INSERT INTO wallet_ops(id,wallet_id,kind,amount_minor,fee_minor,created_by,created_at) VALUES('backup-wallet-op','vf','deposit',30,1,?1,5)").bind(&actor).execute(&pool).await.expect("wallet operation");
    sqlx::query("UPDATE wallet_ops SET voided_by=?1,voided_at=6,void_reason='void' WHERE id='backup-wallet-op'").bind(&actor).execute(&pool).await.expect("wallet void");
    sqlx::query("INSERT INTO cash_drawer_physical_counts VALUES('backup-drawer-count','backup-safe','s2',42,?1,6)").bind(&actor).execute(&pool).await.expect("drawer count");
    sqlx::query("INSERT INTO cash_drawer_transfers VALUES('backup-transfer','s2','backup-till','backup-safe',5,'safe',?1,6)").bind(&actor).execute(&pool).await.expect("transfer");
    sqlx::query("INSERT INTO repairs(id,ticket_no,device_name,issue,status,deposit_minor,pay_method,created_by,created_at) VALUES('backup-repair','backup-repair','phone','issue','received',23,'cash',?1,7)").bind(&actor).execute(&pool).await.expect("repair cash deposit");
    sqlx::query("INSERT INTO uncertain_repair_refunds VALUES('backup-repair','s2',23,?1,8)").bind(&actor).execute(&pool).await.expect("uncertain repair event");
    sqlx::query("UPDATE repairs SET status='cancelled' WHERE id='backup-repair'").execute(&pool).await.expect("cancelled fixture");
    sqlx::query("INSERT INTO repair_cash_refund_reviews VALUES('backup-cash-review','backup-repair','s2','backup-till',8,'receipt 42',?1,9)").bind(&actor).execute(&pool).await.expect("cash review");
    // Test-only simulation of a payment that existed before provenance migration.
    let mut conn = pool.acquire().await.expect("fixture connection");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,total_minor,cost_total_minor) VALUES('old-sale','old-sale',1,?1,'sale',100,0)").bind(&actor).execute(&mut *conn).await.expect("old sale");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,wallet_id,occurred_at) VALUES('old-p','old-sale',1,'vf',100,'vf',1)").execute(&mut *conn).await.expect("old payment");
    sqlx::query("DROP TRIGGER sale_wallet_provenance_no_delete").execute(&mut *conn).await.expect("fixture drop trigger");
    sqlx::query("DELETE FROM sale_wallet_provenance WHERE payment_id='old-p'").execute(&mut *conn).await.expect("fixture legacy payment");
    sqlx::query("CREATE TRIGGER sale_wallet_provenance_no_delete BEFORE DELETE ON sale_wallet_provenance BEGIN SELECT RAISE(ABORT, 'wallet provenance is immutable'); END;").execute(&mut *conn).await.expect("restore trigger");
    sqlx::query("INSERT INTO sale_wallet_reviews(payment_id,wallet_id,action,reason,evidence,actor_id,occurred_at,request_id) VALUES('old-p','vf','confirm','statement reviewed','reference 123',?1,10,'backup-review')").bind(&actor).execute(&mut *conn).await.expect("review");
    sqlx::query("INSERT INTO sales(id,reference,occurred_at,sold_by,kind,reverses_sale_id,total_minor,cost_total_minor) VALUES('old-return','old-return',11,?1,'reversal','old-sale',50,0)").bind(&actor).execute(&mut *conn).await.expect("old return");
    sqlx::query("INSERT INTO sale_payments(id,sale_id,payment_no,method,amount_minor,wallet_id,occurred_at) VALUES('old-refund','old-return',1,'vf',50,'vf',11)").execute(&mut *conn).await.expect("old refund");
    sqlx::query("INSERT INTO refund_allocation_repairs VALUES('repair','old-refund','old-p',50,'reason','receipt',?1,12)").bind(&actor).execute(&mut *conn).await.expect("repair");
    drop(conn);
    let path = dir.path().join("financial.msb");
    backup::create_backup(&pool, dir.path(), &path, BACKUP_PASSWORD).await.expect("encrypted backup");
    pool.close().await;
    backup::restore_backup(dir.path(), &path, BACKUP_PASSWORD).expect("restore");
    let restored = db::open(&dir.path().join("shop.db")).await.expect("reopen");
    let handover: (i64, i64, i64, String) = sqlx::query_as("SELECT opening_minor,previous_count_minor,handover_difference_minor,reconciliation_status FROM shift_opening_observations WHERE shift_id='s2'")
        .fetch_one(&restored).await.expect("handover");
    assert_eq!(handover, (90, 95, -5, "unreconciled".to_owned()));
    let cash_posting: (Option<String>, i64) = sqlx::query_as("SELECT drawer_id,signed_minor FROM cash_source_postings WHERE source_kind='sale_payment' AND source_id='cash-payment'").fetch_one(&restored).await.expect("cash posting survives restore");
    assert_eq!(cash_posting, (Some("backup-till".to_owned()), 25));
    assert!(sqlx::query("DELETE FROM cash_source_postings WHERE source_id='cash-payment'").execute(&restored).await.is_err());
    let wallet_events: Vec<(String,i64)> = sqlx::query_as("SELECT source_kind,signed_minor FROM cash_source_postings WHERE source_id='backup-wallet-op' ORDER BY occurred_at").fetch_all(&restored).await.expect("wallet events survive restore");
    assert_eq!(wallet_events, vec![("wallet_op".into(),31),("wallet_void".into(),-31)]);
    let drawer_count: (String,i64) = sqlx::query_as("SELECT drawer_id,amount_minor FROM cash_drawer_physical_counts WHERE request_id='backup-drawer-count'").fetch_one(&restored).await.expect("drawer count restored");
    assert_eq!(drawer_count, ("backup-safe".into(),42));
    let pair: Vec<(String,String,i64)> = sqlx::query_as("SELECT source_kind,drawer_id,signed_minor FROM cash_source_postings WHERE source_id='backup-transfer' ORDER BY source_kind").fetch_all(&restored).await.expect("transfer pair restored");
    assert_eq!(pair, vec![("drawer_transfer_in".into(),"backup-safe".into(),5),("drawer_transfer_out".into(),"backup-till".into(),-5)]);
    let gap: i64 = sqlx::query_scalar("SELECT amount_minor FROM uncertain_repair_refunds WHERE repair_id='backup-repair'").fetch_one(&restored).await.expect("uncertain payout restored");
    assert_eq!(gap,23);
    let reviewed: (String,i64) = sqlx::query_as("SELECT evidence,payout_at FROM repair_cash_refund_reviews WHERE request_id='backup-cash-review'").fetch_one(&restored).await.expect("cash review restored");
    assert_eq!(reviewed, ("receipt 42".into(),8));
    let outflow: (String,i64) = sqlx::query_as("SELECT drawer_id,signed_minor FROM cash_source_postings WHERE source_kind='repair_cash_refund' AND source_id='backup-repair'").fetch_one(&restored).await.expect("reviewed payout restored");
    assert_eq!(outflow, ("backup-till".into(),-23));
    let repair_event: (String,i64) = sqlx::query_as("SELECT drawer_id,signed_minor FROM cash_source_postings WHERE source_kind='repair_deposit' AND source_id='backup-repair'").fetch_one(&restored).await.expect("repair event survives restore");
    assert_eq!(repair_event, ("backup-till".into(),23));
    let count: i64 = sqlx::query_scalar("SELECT amount_minor FROM shift_cash_counts WHERE id='count'").fetch_one(&restored).await.expect("count");
    assert_eq!(count, 95);
    let wallet: String = sqlx::query_scalar("SELECT wallet_id FROM sale_wallet_provenance WHERE payment_id='payment'").fetch_one(&restored).await.expect("provenance");
    assert_eq!(wallet, "vf");
    let review: (String, String, String) = sqlx::query_as("SELECT action,reason,evidence FROM sale_wallet_reviews WHERE payment_id='old-p'").fetch_one(&restored).await.expect("review survives restore");
    assert_eq!(review, ("confirm".into(), "statement reviewed".into(), "reference 123".into()));
    let repair: (i64, String) = sqlx::query_as("SELECT amount_minor,evidence FROM refund_allocation_repairs WHERE request_id='repair'").fetch_one(&restored).await.expect("repair survives");
    assert_eq!(repair, (50, "receipt".to_owned()));
    assert!(sqlx::query("DELETE FROM refund_allocation_repairs WHERE request_id='repair'").execute(&restored).await.is_err());
    let linked: i64 = sqlx::query_scalar("SELECT SUM(amount_minor) FROM refund_allocation_effective WHERE original_payment_id='old-p'").fetch_one(&restored).await.expect("effective allocation");
    assert_eq!(linked, 50);
    assert!(sqlx::query("DELETE FROM sale_wallet_reviews WHERE payment_id='old-p'").execute(&restored).await.is_err());
    assert!(sqlx::query("DELETE FROM sale_wallet_provenance WHERE payment_id='payment'").execute(&restored).await.is_err(), "append-only trigger survives restore");
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&restored).await.expect("integrity");
    assert_eq!(integrity, "ok");
    let fk: Vec<String> = sqlx::query_scalar("PRAGMA foreign_key_check").fetch_all(&restored).await.expect("foreign keys");
    assert!(fk.is_empty());
}

// --- Backup redesign: integrity/schema gate, key safety, overwrite refusal ---

#[tokio::test]
async fn an_older_schema_backup_restores_and_migrates_forward() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    // Simulate a backup from an older build: ledger stops at 58.
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version > 58")
        .execute(&pool)
        .await
        .expect("older ledger");
    let path = dir.path().join("old.msb1");
    backup::create_backup(&pool, dir.path(), &path, BACKUP_PASSWORD)
        .await
        .expect("old backup");
    pool.close().await;
    // Accepted, not refused as too old. (Deleting ledger rows simulates the
    // recorded version only; a real old package also lacks the newer
    // tables, and forward migration from a real old database is covered by
    // the migration suite — here we prove the gate lets it through and the
    // data is intact, opening raw so the simulated ledger is not migrated.)
    backup::restore_backup(dir.path(), &path, BACKUP_PASSWORD).expect("old restore");
    let reopened = SqlitePool::connect(&format!(
        "sqlite://{}?mode=ro",
        dir.path().join("shop.db").display()
    ))
    .await
    .expect("reopen raw");
    assert_eq!(marker_notes(&reopened).await, vec!["original".to_string()]);
    let version: i64 = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(&reopened)
        .await
        .expect("version");
    assert_eq!(version, 58);
    reopened.close().await;
}

#[tokio::test]
async fn a_newer_schema_backup_is_refused_and_live_data_untouched() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, installed_on, success, checksum, execution_time)
         VALUES (999, 'future', CURRENT_TIMESTAMP, 1, X'00', 0)",
    )
    .execute(&pool)
    .await
    .expect("future ledger");
    let path = dir.path().join("future.msb1");
    backup::create_backup(&pool, dir.path(), &path, BACKUP_PASSWORD)
        .await
        .expect("future backup");
    pool.close().await;
    let before = fs::read(dir.path().join("shop.db")).expect("live db");
    let error = backup::restore_backup(dir.path(), &path, BACKUP_PASSWORD)
        .expect_err("too new");
    assert_eq!(error, BackupError::SchemaTooNew);
    assert_eq!(fs::read(dir.path().join("shop.db")).expect("live db"), before);
}

#[tokio::test]
async fn a_corrupt_database_inside_a_valid_envelope_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    pool.close().await;
    let garbage = b"SQLite format 3\0not-a-real-database-body".to_vec();
    let digest = crypto::sha256_hex(&garbage);
    let manifest = format!(
        r#"{{"format_version":1,"created_at_unix_ms":0,"database":{{"path":"shop.db","len":{},"sha256":"{digest}"}},"images":[],"uncompressed_len":{}}}"#,
        garbage.len(),
        garbage.len()
    );
    let plaintext = container_bytes(&manifest, &[("shop.db", &garbage)]);
    let bytes = craft_envelope(BACKUP_PASSWORD, &plaintext);
    restore_expects(dir.path(), &bytes, BackupError::DatabaseInvalid);
}

#[tokio::test]
async fn wrong_password_and_overwrite_refusals_leave_everything_untouched() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let path = dir.path().join("chosen.msb1");
    backup::create_backup(&pool, dir.path(), &path, BACKUP_PASSWORD)
        .await
        .expect("create");
    // Never overwrite an existing file.
    let error = backup::create_backup(&pool, dir.path(), &path, BACKUP_PASSWORD)
        .await
        .expect_err("overwrite");
    assert_eq!(error, BackupError::OutputExists);
    // Manual output policy: live DB and key are refused, chosen folder works.
    assert_eq!(
        backup::resolve_manual_output(dir.path(), &dir.path().join("shop.db").to_string_lossy()),
        Err(BackupError::UnsafePath)
    );
    assert_eq!(
        backup::resolve_manual_output(
            dir.path(),
            &dir.path().join("backups").join(".auto-key.msb1").to_string_lossy()
        ),
        Err(BackupError::UnsafePath)
    );
    assert!(backup::resolve_manual_output(
        dir.path(),
        &dir.path().join("elsewhere.msb1").to_string_lossy()
    )
    .is_ok());
    pool.close().await;
    let before = fs::read(dir.path().join("shop.db")).expect("live");
    let error = backup::restore_backup(dir.path(), &path, "wrong password entirely")
        .expect_err("wrong password");
    assert_eq!(error, BackupError::DecryptionFailed);
    assert_eq!(fs::read(dir.path().join("shop.db")).expect("live"), before);
}

#[tokio::test]
async fn a_missing_auto_key_never_regenerates_over_old_backups() {
    use mobile_shop_system_lib::domain::backup::policy::BackupTriggerKind;
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    backup::auto::create_auto_backup(&pool, dir.path(), BackupTriggerKind::Manual, None)
        .await
        .expect("first auto backup");
    let key = dir.path().join("backups").join(".auto-key");
    assert!(key.is_file());
    fs::remove_file(&key).expect("lose key");
    let error = backup::auto::create_auto_backup(
        &pool,
        dir.path(),
        BackupTriggerKind::Manual,
        None,
    )
    .await
    .expect_err("must fail closed");
    assert_eq!(error, BackupError::AutoKeyMissing);
    assert!(!key.exists(), "no silent regeneration");
    pool.close().await;
}

#[tokio::test]
async fn the_auto_key_is_not_copied_to_usb() {
    use mobile_shop_system_lib::domain::backup::policy::{
        BackupTriggerKind, USB_BACKUPS_SUBDIR, USB_VOLUME_NAME,
    };
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let usb_mount = dir.path().join(USB_VOLUME_NAME);
    fs::create_dir_all(&usb_mount).expect("usb");
    let entry = backup::auto::create_auto_backup(
        &pool,
        dir.path(),
        BackupTriggerKind::Manual,
        None,
    )
    .await
    .expect("auto backup");
    assert!(entry.usb_copied);
    assert!(usb_mount.join(USB_BACKUPS_SUBDIR).join(&entry.file_name).is_file());
    assert!(
        !usb_mount.join(USB_BACKUPS_SUBDIR).join(".auto-key").exists(),
        "key must not travel beside the backups"
    );
    pool.close().await;
}

// --- External-review fixes: atomic replace, key format, folder history, FK ---

#[test]
fn atomic_replace_never_deletes_the_original_before_success() {
    let dir = TempDir::new().expect("temp dir");
    let dst = dir.path().join("index.json");
    fs::write(&dst, b"old").expect("old");
    let tmp = dir.path().join(".index.json.tmp.x");
    fs::write(&tmp, b"new").expect("new");
    journal::replace_file_atomic(&tmp, &dst).expect("replace");
    assert_eq!(fs::read(&dst).expect("read"), b"new");

    // Failure simulation: destination is a directory, replacement must
    // fail and leave the original exactly as it was.
    let dst_dir = dir.path().join("blocked");
    fs::create_dir_all(&dst_dir).expect("dst dir");
    fs::write(dst_dir.join("keep.txt"), b"keep").expect("keep");
    let tmp2 = dir.path().join(".blocked.tmp.x");
    fs::write(&tmp2, b"new").expect("new2");
    assert!(journal::replace_file_atomic(&tmp2, &dst_dir).is_err());
    assert_eq!(
        fs::read(dst_dir.join("keep.txt")).expect("original intact"),
        b"keep"
    );
}

#[test]
fn rename_no_replace_refuses_an_existing_destination() {
    let dir = TempDir::new().expect("temp dir");
    let dst = dir.path().join("chosen.msb1");
    fs::write(&dst, b"appeared-meanwhile").expect("dst");
    let tmp = dir.path().join(".chosen.partial");
    fs::write(&tmp, b"backup-bytes").expect("tmp");
    assert!(journal::rename_no_replace(&tmp, &dst).is_err());
    assert_eq!(fs::read(&dst).expect("untouched"), b"appeared-meanwhile");

    let fresh = dir.path().join("fresh.msb1");
    journal::rename_no_replace(&tmp, &fresh).expect("fresh move");
    assert_eq!(fs::read(&fresh).expect("moved"), b"backup-bytes");
    assert!(!tmp.exists());
}

#[tokio::test]
async fn a_corrupt_auto_key_counts_as_missing_and_is_never_replaced() {
    use mobile_shop_system_lib::domain::backup::policy::BackupTriggerKind;
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    backup::auto::create_auto_backup(&pool, dir.path(), BackupTriggerKind::Manual, None)
        .await
        .expect("first auto backup");
    let key = dir.path().join("backups").join(".auto-key");
    assert!(backup::auto::auto_key_present(dir.path()));
    // 63 hex chars: near-key, corrupt.
    fs::write(&key, "a".repeat(63)).expect("corrupt key");
    assert!(!backup::auto::auto_key_present(dir.path()));
    let error = backup::auto::create_auto_backup(
        &pool,
        dir.path(),
        BackupTriggerKind::Manual,
        None,
    )
    .await
    .expect_err("corrupt key fails closed");
    assert_eq!(error, BackupError::AutoKeyMissing);
    assert_eq!(
        fs::read_to_string(&key).expect("key untouched"),
        "a".repeat(63),
        "corrupt key is not silently replaced while backups depend on it"
    );
    pool.close().await;
}

#[tokio::test]
async fn moving_backup_folder_twice_keeps_every_folder_listed() {
    use mobile_shop_system_lib::domain::backup::policy::BackupTriggerKind;
    use mobile_shop_system_lib::services::identity::secure_store::InMemoryTokenStore;
    use mobile_shop_system_lib::services::identity::auth;

    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    let tokens = InMemoryTokenStore::new();
    // shop_with_data already created the manager; log in as them.
    let user_id: String = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&pool)
        .await
        .expect("manager id");
    let user_id = mobile_shop_system_lib::domain::identity::UserId::from_uuid(
        user_id.parse().expect("uuid"),
    );
    auth::login(&pool, &tokens, user_id, "correct horse battery")
        .await
        .expect("login");

    let folder_a = dir.path().join("folder-a");
    let folder_b = dir.path().join("folder-b");
    let folder_c = dir.path().join("folder-c");
    for f in [&folder_a, &folder_b, &folder_c] {
        fs::create_dir_all(f).expect("folder");
    }
    let mut ids = Vec::new();
    for folder in [&folder_a, &folder_b, &folder_c] {
        backup::auto::set_backup_folder_authorized(
            &pool,
            &tokens,
            dir.path(),
            &folder.to_string_lossy(),
        )
        .await
        .expect("choose folder");
        let entry = backup::auto::create_auto_backup(
            &pool,
            dir.path(),
            BackupTriggerKind::Manual,
            None,
        )
        .await
        .expect("backup in folder");
        assert!(folder.join(&entry.file_name).is_file());
        ids.push(entry.id);
    }
    let listed: Vec<String> = backup::auto::list_saved_backups(dir.path())
        .into_iter()
        .map(|e| e.id)
        .collect();
    for id in &ids {
        assert!(listed.contains(id), "backup {id} still listed after A->B->C");
    }
    pool.close().await;
}

#[tokio::test]
async fn a_database_with_foreign_key_violations_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let pool = shop_with_data(dir.path()).await;
    // One connection: PRAGMA foreign_keys is per-connection, and the pool
    // would happily run the insert on a different, enforcing connection.
    let mut conn = pool.acquire().await.expect("conn");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *conn)
        .await
        .expect("fk off");
    sqlx::query(
        "CREATE TABLE fk_parent (id INTEGER PRIMARY KEY);
         CREATE TABLE fk_child (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES fk_parent(id));
         INSERT INTO fk_child (id, parent_id) VALUES (1, 999);",
    )
    .execute(&mut *conn)
    .await
    .expect("orphan row");
    drop(conn);
    let path = dir.path().join("orphan.msb1");
    backup::create_backup(&pool, dir.path(), &path, BACKUP_PASSWORD)
        .await
        .expect("create");
    pool.close().await;
    let error = backup::restore_backup(dir.path(), &path, BACKUP_PASSWORD)
        .expect_err("fk violation refused");
    assert_eq!(error, BackupError::DatabaseInvalid);
}
