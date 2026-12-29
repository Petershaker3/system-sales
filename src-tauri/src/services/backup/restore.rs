//! Applying a backup to this device, without ever leaving it half-replaced.
//!
//! # Order of operations
//!
//! 1. Open and validate the envelope **completely** — header, length, AEAD tag,
//!    container, manifest, per-component hashes. A package that fails any of
//!    this is rejected before a single live file is touched.
//! 2. Write every component into `staging/` and re-read it to confirm the disk
//!    kept what was written.
//! 3. Copy the current live state into a complete `rollback/` snapshot and
//!    rename it into place atomically. From here on the previous state can
//!    always be reconstructed.
//! 4. Replace the live entries from `staging/`.
//! 5. Validate the installed bytes against the manifest.
//! 6. Discard the snapshot and the journal.
//!
//! Any failure in 2–5 reverts from the snapshot via
//! [`journal::recover_interrupted`], which is the same code that runs at the
//! next startup if the process dies instead. There is exactly one recovery path,
//! so it cannot be correct in one place and wrong in the other.
//!
//! # What "replace" means
//!
//! The backup is the authoritative state. Restoring it replaces the database,
//! its WAL sidecars and the image directory with the package's contents. A
//! stale `shop.db-wal` left beside a restored `shop.db` would corrupt the
//! database, so the sidecars are removed as part of the replacement.

use std::fs;
use std::path::Path;

use zeroize::Zeroizing;

use crate::domain::backup::error::BackupError;
use crate::domain::backup::format::{self as fmt, TAG_LEN};
use crate::domain::backup::manifest::{Manifest, DB_COMPONENT};

use super::container::{self, Unpacked};
use super::crypto;
use super::journal::{self, Journal, Phase, WorkSpace, DB_FILE, DB_SHM, DB_WAL, IMAGES_DIR};
use super::{check_password, now_ms};

/// What a completed restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOutcome {
    pub database_len: u64,
    pub image_count: usize,
}

/// Validate the database inside a package before anything live is touched:
/// SQLite integrity, the shop tables this build needs, and schema version.
/// Older schema is accepted (migrations run on restart — backward
/// compatibility); newer schema is refused with a clear error.
pub fn validate_database_bytes(bytes: &[u8]) -> Result<i64, BackupError> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_uchar};
    if !bytes.starts_with(b"SQLite format 3\0") {
        return Err(BackupError::DatabaseInvalid);
    }
    // Deserialize a read-only copy in memory; the caller's bytes stay alive
    // for the whole check and SQLite never writes into them.
    let mut owned = bytes.to_vec();
    unsafe {
        let mut db: *mut libsqlite3_sys::sqlite3 = std::ptr::null_mut();
        let name = CString::new(":memory:").map_err(|_| BackupError::DatabaseInvalid)?;
        if libsqlite3_sys::sqlite3_open(name.as_ptr(), &mut db) != libsqlite3_sys::SQLITE_OK
            || db.is_null()
        {
            if !db.is_null() {
                libsqlite3_sys::sqlite3_close(db);
            }
            return Err(BackupError::DatabaseInvalid);
        }
        struct Db(*mut libsqlite3_sys::sqlite3);
        impl Drop for Db {
            fn drop(&mut self) {
                unsafe { libsqlite3_sys::sqlite3_close(self.0) };
            }
        }
        let db = Db(db);
        let schema = CString::new("main").map_err(|_| BackupError::DatabaseInvalid)?;
        let rc = libsqlite3_sys::sqlite3_deserialize(
            db.0,
            schema.as_ptr(),
            owned.as_mut_ptr() as *mut c_uchar,
            owned.len() as i64,
            owned.len() as i64,
            libsqlite3_sys::SQLITE_DESERIALIZE_READONLY,
        );
        if rc != libsqlite3_sys::SQLITE_OK {
            return Err(BackupError::DatabaseInvalid);
        }
        let query_text = |sql: &str| -> Option<String> {
            let c_sql = CString::new(sql).ok()?;
            let mut stmt: *mut libsqlite3_sys::sqlite3_stmt = std::ptr::null_mut();
            if libsqlite3_sys::sqlite3_prepare_v2(
                db.0,
                c_sql.as_ptr(),
                -1,
                &mut stmt,
                std::ptr::null_mut(),
            ) != libsqlite3_sys::SQLITE_OK
                || stmt.is_null()
            {
                return None;
            }
            let out = if libsqlite3_sys::sqlite3_step(stmt) == libsqlite3_sys::SQLITE_ROW {
                let ptr = libsqlite3_sys::sqlite3_column_text(stmt, 0) as *const c_char;
                if ptr.is_null() {
                    None
                } else {
                    Some(
                        std::ffi::CStr::from_ptr(ptr)
                            .to_string_lossy()
                            .into_owned(),
                    )
                }
            } else {
                None
            };
            libsqlite3_sys::sqlite3_finalize(stmt);
            out
        };
        let query_int = |sql: &str| -> Option<i64> {
            query_text(sql).and_then(|v| v.trim().parse::<i64>().ok())
        };
        if query_text("PRAGMA integrity_check").as_deref() != Some("ok") {
            return Err(BackupError::DatabaseInvalid);
        }
        // integrity_check does not verify referential integrity: a package
        // whose rows point at missing parents is refused here too, before
        // anything live is touched. Any returned row is a violation.
        if query_text("PRAGMA foreign_key_check").is_some() {
            return Err(BackupError::DatabaseInvalid);
        }
        // The shop shape: a random valid SQLite file is not a shop backup.
        let tables = query_int(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('users','products','app_settings')",
        )
        .unwrap_or(0);
        if tables < 3 {
            return Err(BackupError::DatabaseInvalid);
        }
        // No migration ledger (very old package): shape+integrity already
        // passed, and startup migrations are forward-only from any state
        // they recognise; treat as schema 0 rather than refusing outright.
        let schema_version = query_int(
            "SELECT COALESCE(MAX(version),0) FROM _sqlx_migrations",
        )
        .unwrap_or(0);
        if schema_version > crate::data::migrations::CURRENT_SCHEMA_VERSION {
            return Err(BackupError::SchemaTooNew);
        }
        Ok(schema_version)
    }
}

/// Decrypt, authenticate and parse the package, touching nothing on the device.
fn open_envelope(backup_path: &Path, secret: &[u8]) -> Result<Unpacked, BackupError> {
    let file = fs::read(backup_path).map_err(|_| BackupError::RestoreFailed)?;
    if file.len() < fmt::AAD_LEN + TAG_LEN {
        return Err(BackupError::FileTruncated);
    }

    let header = fmt::decode_header(&file)?;
    fmt::check_file_len(&header, file.len() as u64)?;

    let salt: [u8; fmt::SALT_LEN] = file[fmt::HEADER_LEN..fmt::HEADER_LEN + fmt::SALT_LEN]
        .try_into()
        .map_err(|_| BackupError::HeaderInvalid)?;
    let nonce: [u8; fmt::NONCE_LEN] = file[fmt::HEADER_LEN + fmt::SALT_LEN..fmt::AAD_LEN]
        .try_into()
        .map_err(|_| BackupError::HeaderInvalid)?;

    let aad = &file[..fmt::AAD_LEN];
    let ciphertext = &file[fmt::AAD_LEN..];

    let key = crypto::derive_key(
        secret,
        &salt,
        header.memory_kib,
        header.iterations,
        header.parallelism,
    )?;
    let plaintext = crypto::open(&key, &nonce, aad, ciphertext)?;
    let unpacked = container::unpack(&plaintext)?;
    // Integrity + schema gate: a package that decrypts but carries a
    // corrupt or too-new database is refused here, before any live file
    // (or the connection pool) is touched.
    validate_database_bytes(&unpacked.database)?;
    Ok(unpacked)
}

/// Write one staged component and confirm the disk kept the bytes.
fn write_staged(
    staging: &Path,
    rel: &str,
    bytes: &[u8],
    expected_sha256: &str,
) -> Result<(), BackupError> {
    // `rel` was validated as a relative, traversal-free path before this point.
    let target = staging.join(rel);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|_| BackupError::RestoreFailed)?;
    }
    fs::write(&target, bytes).map_err(|_| BackupError::RestoreFailed)?;

    let written = fs::read(&target).map_err(|_| BackupError::RestoreFailed)?;
    if crypto::sha256_hex(&written) != expected_sha256 {
        return Err(BackupError::RestoreFailed);
    }
    Ok(())
}

/// Validate the live entries against the manifest after replacement.
fn validate_installed(data_dir: &Path, unpacked: &Unpacked) -> Result<(), BackupError> {
    let db = fs::read(data_dir.join(DB_FILE)).map_err(|_| BackupError::RestoreFailed)?;
    if crypto::sha256_hex(&db) != unpacked.manifest.database.sha256 {
        return Err(BackupError::ContentInvalid);
    }
    for (index, (path, _)) in unpacked.images.iter().enumerate() {
        let bytes = fs::read(data_dir.join(path)).map_err(|_| BackupError::RestoreFailed)?;
        if crypto::sha256_hex(&bytes) != unpacked.manifest.images[index].sha256 {
            return Err(BackupError::ContentInvalid);
        }
    }
    Ok(())
}

fn apply(data_dir: &Path, unpacked: &Unpacked) -> Result<(), BackupError> {
    fs::create_dir_all(data_dir).map_err(|_| BackupError::RestoreFailed)?;
    let work = WorkSpace::new(data_dir);
    let _ = journal::remove_if_exists(&work.root);
    fs::create_dir_all(&work.staging()).map_err(|_| BackupError::RestoreFailed)?;

    journal::store_journal(
        &work,
        &Journal {
            layout_version: journal::LAYOUT_VERSION,
            phase: Phase::Prepared,
            started_at_unix_ms: now_ms(),
        },
    )?;

    // 2. Stage everything, verifying each write.
    write_staged(
        &work.staging(),
        DB_COMPONENT,
        &unpacked.database,
        &unpacked.manifest.database.sha256,
    )?;
    for (index, (path, bytes)) in unpacked.images.iter().enumerate() {
        let meta = &unpacked.manifest.images[index];
        write_staged(&work.staging(), path, bytes, &meta.sha256)?;
    }

    // 3. Complete snapshot of the previous state, renamed into place atomically.
    journal::snapshot_live(data_dir, &work)?;
    journal::store_journal(
        &work,
        &Journal {
            layout_version: journal::LAYOUT_VERSION,
            phase: Phase::BackedUp,
            started_at_unix_ms: now_ms(),
        },
    )?;

    // 4. Replace the live entries, sidecars included.
    for name in [DB_FILE, DB_WAL, DB_SHM, IMAGES_DIR] {
        journal::remove_if_exists(&data_dir.join(name))?;
    }
    let staged_db = work.staging().join(DB_COMPONENT);
    fs::rename(&staged_db, data_dir.join(DB_FILE)).map_err(|_| BackupError::RestoreFailed)?;
    let staged_images = work.staging().join(IMAGES_DIR);
    if fs::symlink_metadata(&staged_images).is_ok() {
        fs::rename(&staged_images, data_dir.join(IMAGES_DIR))
            .map_err(|_| BackupError::RestoreFailed)?;
    }

    journal::store_journal(
        &work,
        &Journal {
            layout_version: journal::LAYOUT_VERSION,
            phase: Phase::Installed,
            started_at_unix_ms: now_ms(),
        },
    )?;

    // 5. Confirm the live bytes match the manifest.
    validate_installed(data_dir, unpacked)?;

    // 6. Commit. Best effort: once the installed bytes are validated, a failure
    //    to delete the snapshot must not revert a good restore.
    let _ = journal::remove_if_exists(&work.rollback());
    let _ = journal::remove_if_exists(&work.root);
    Ok(())
}

/// Verify a backup file's integrity without touching any live device files (`ADR-027` §3.3).
///
/// Re-reads the file from disk, validates the `MSB1` header and exact file
/// length, derives the key, authenticates the AEAD tag, parses the manifest,
/// and checks the SHA-256 digest of `shop.db` and every image component.
pub fn verify_backup(backup_path: &Path, password: &str) -> Result<Manifest, BackupError> {
    check_password(password)?;
    let secret = Zeroizing::new(password.as_bytes().to_vec());
    let unpacked = open_envelope(backup_path, &secret)?;
    Ok(unpacked.manifest)
}

/// Restore `backup_path` over the device data at `data_dir`.
///
/// The database connection must be closed before this is called: the function
/// replaces `shop.db` on disk. It does not open or close the pool for you.
pub fn restore_backup(
    data_dir: &Path,
    backup_path: &Path,
    password: &str,
) -> Result<RestoreOutcome, BackupError> {
    check_password(password)?;
    let secret = Zeroizing::new(password.as_bytes().to_vec());

    // Fully validate before touching the device.
    let unpacked = open_envelope(backup_path, &secret)?;

    // Clear any leftover from a previous interrupted attempt (idempotent).
    journal::recover_interrupted(data_dir)?;

    let outcome = RestoreOutcome {
        database_len: unpacked.manifest.database.len,
        image_count: unpacked.manifest.images.len(),
    };

    match apply(data_dir, &unpacked) {
        Ok(()) => Ok(outcome),
        Err(error) => {
            // Same recovery path as startup: revert from the snapshot, or
            // discard staging if the live device was never touched.
            let _ = journal::recover_interrupted(data_dir);
            Err(error)
        }
    }
}
