//! Authorized entry points for the in-app backup commands (P2a-Rust).
//!
//! The transport layer (`commands::backup`) resolves paths and owns the process
//! lifetime; this module owns the operator check. Authorization lives here, never
//! in a command, following the settings slice exactly: resolve the session from
//! the OS credential store, then require `Permission::ManageSettings`.
//!
//! The backup bundle carries purchase prices and all device data, so it is at
//! least as sensitive as settings. Reusing `ManageSettings` (manager-only +
//! blanket re-authenticated) avoids touching the authority matrix: no new
//! permission variant, no role change.
//!
//! # Path policy, per direction
//!
//! This module owns two resolvers, because writing and reading have different
//! requirements. [`resolve_inside`] governs every path this app WRITES: a backup
//! lands inside the app data dir, and an absolute path or a traversal out of it
//! is refused. [`resolve_readable`] governs the path a bundle is READ from,
//! which may be absolute because the bundle arrives from another device.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use sqlx::SqlitePool;

use crate::domain::backup::error::BackupError;
use crate::domain::identity::{DomainError, Permission};
use crate::services::identity::secure_store::SecureTokenStore;
use crate::services::identity::session as identity_session;

use super::create::{create_backup, BackupReport};

/// Everything the backup commands can refuse: identity failures (no session, no
/// permission, storage down) and backup failures (bad password, bad package,
/// unsafe path). Flattened to one stable code at the command boundary.
#[derive(Debug)]
pub enum BackupServiceError {
    Identity(DomainError),
    Backup(BackupError),
}

impl From<DomainError> for BackupServiceError {
    fn from(error: DomainError) -> Self {
        Self::Identity(error)
    }
}

impl From<BackupError> for BackupServiceError {
    fn from(error: BackupError) -> Self {
        Self::Backup(error)
    }
}

impl BackupServiceError {
    /// Delegates to the two domain enums; this layer invents no codes, so the
    /// drift guard keeps covering everything the frontend can see.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Identity(error) => error.code(),
            Self::Backup(error) => error.code(),
        }
    }
}

impl fmt::Display for BackupServiceError {
    /// Developer-facing only; the operator reads the Arabic message indexed by
    /// [`BackupServiceError::code`].
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity(error) => write!(f, "{error}"),
            Self::Backup(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for BackupServiceError {}

/// Resolve the current operator and require backup management.
///
/// The check only; the caller decides what happens next. Keeping it separate
/// from [`authorized_create`] is what lets the restore command authorize while
/// the pool is still open, close it, and only then touch the database file.
pub async fn authorize(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
) -> Result<(), BackupServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageSettings)?;
    Ok(())
}

/// Create an encrypted backup after authorizing the operator.
///
/// `output` must already be resolved with [`resolve_inside`]; this function
/// performs no path policy of its own.
pub async fn authorized_create(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    data_dir: &Path,
    output: &Path,
    password: &str,
) -> Result<BackupReport, BackupServiceError> {
    authorize(pool, tokens).await?;
    // `create_backup` copies the password into a `Zeroizing` buffer itself; the
    // caller's `&str` is borrowed and cannot be wiped here.
    let report = create_backup(pool, data_dir, output, password).await?;
    Ok(report)
}

/// Resolve a caller-supplied backup path against the application data directory.
///
/// Only relative, traversal-free paths that stay inside `data_dir` are
/// accepted. Absolute paths and any `..` that would leave the directory are
/// refused with [`BackupError::UnsafePath`]: a backup must never be written
/// outside the app data dir, and a restore must never read from outside it.
///
/// The check is lexical (no filesystem access, so symlinks cannot smuggle a
/// path out between check and use) plus a final `starts_with` confirmation.
pub fn resolve_inside(data_dir: &Path, raw: &str) -> Result<PathBuf, BackupError> {
    if raw.is_empty() {
        return Err(BackupError::UnsafePath);
    }
    let candidate = Path::new(raw);
    if candidate.is_absolute() {
        return Err(BackupError::UnsafePath);
    }
    let mut joined = PathBuf::from(data_dir);
    // Depth below `data_dir`. A `..` at depth zero would leave the directory.
    let mut depth = 0usize;
    for component in candidate.components() {
        match component {
            Component::Normal(part) => {
                joined.push(part);
                depth += 1;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 {
                    return Err(BackupError::UnsafePath);
                }
                joined.pop();
                depth -= 1;
            }
            Component::Prefix(_) | Component::RootDir => {
                return Err(BackupError::UnsafePath);
            }
        }
    }
    // A path that resolves to the directory itself (`.`, `a/..`) names no file.
    if depth == 0 {
        return Err(BackupError::UnsafePath);
    }
    // Belt and braces: the lexical build above already guarantees containment.
    if !joined.starts_with(data_dir) {
        return Err(BackupError::UnsafePath);
    }
    Ok(joined)
}

/// Resolve a caller-supplied bundle path for READING, widening only the read side.
///
/// A backup this app creates is always written inside `data_dir`, so
/// [`resolve_inside`] governs it. A bundle to restore is different: it arrives
/// from another device, off a USB stick, an SD card or a shared folder, so it
/// need not live in the app data dir and an absolute path is accepted as the
/// operator naming one exact file.
///
/// The asymmetry costs nothing, because reading is the only direction a restore
/// leaves the data dir in: every write it performs is confined to the restore
/// root by the manifest path policy, which validates each component of each
/// entry (`validate_component_path`) before extraction, so a hostile bundle
/// cannot use a read path to place a file anywhere.
///
/// A relative path is still jailed exactly as [`resolve_inside`] jails it — an
/// absolute path is the operator saying "this file", not "walk up from here" —
/// and everything else about the lexical check is unchanged.
pub fn resolve_readable(data_dir: &Path, raw: &str) -> Result<PathBuf, BackupError> {
    let candidate = Path::new(raw);
    if candidate.is_absolute() {
        return Ok(candidate.to_path_buf());
    }
    resolve_inside(data_dir, raw)
}

/// Resolve where a MANUAL backup may be written: the owner picks the place
/// (native save dialog), so an absolute path is legitimate — but it must be
/// a fresh `.msb1`/`.msb` file in an existing folder, never an existing
/// file, never the live database or its sidecars, never inside `images/`,
/// and never the automatic-backup key/index.
pub fn resolve_manual_output(data_dir: &Path, raw: &str) -> Result<PathBuf, BackupError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(BackupError::UnsafePath);
    }
    let candidate = Path::new(trimmed);
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        resolve_inside(data_dir, trimmed)?
    };
    let name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(BackupError::UnsafePath)?
        .to_ascii_lowercase();
    if !(name.ends_with(".msb1") || name.ends_with(".msb")) {
        return Err(BackupError::UnsafePath);
    }
    let parent = resolved.parent().ok_or(BackupError::UnsafePath)?;
    if !parent.is_dir() {
        return Err(BackupError::UnsafePath);
    }
    if resolved.exists() {
        return Err(BackupError::OutputExists);
    }
    let live = [
        data_dir.join("shop.db"),
        data_dir.join("shop.db-wal"),
        data_dir.join("shop.db-shm"),
        data_dir.join("backups").join(".auto-key"),
        data_dir.join("backups").join("index.json"),
        data_dir.join("backup-location.txt"),
    ];
    if live.iter().any(|p| p == &resolved)
        || resolved.starts_with(data_dir.join("images"))
        || name == ".auto-key"
        || name == "index.json"
    {
        return Err(BackupError::UnsafePath);
    }
    Ok(resolved)
}

/// What the restore confirmation shows about a chosen file.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFileInfo {
    pub path: String,
    pub file_name: String,
    pub total_len: u64,
    /// Present only after the password verified the package.
    pub created_at_unix_ms: Option<i64>,
    pub database_len: Option<u64>,
    pub image_count: Option<usize>,
    pub verified: bool,
}

/// Inspect a chosen backup file. Without a password: name/size only.
/// With one: full envelope + database integrity + schema verification,
/// touching nothing live — the confirmation summary the owner approves.
pub async fn inspect_backup_authorized(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    data_dir: &Path,
    raw_path: &str,
    password: Option<&str>,
) -> Result<BackupFileInfo, BackupServiceError> {
    authorize(pool, tokens).await?;
    let resolved = resolve_readable(data_dir, raw_path)?;
    let meta = std::fs::metadata(&resolved).map_err(|_| BackupError::BackupNotFound)?;
    if !meta.is_file() {
        return Err(BackupError::BackupNotFound.into());
    }
    let mut info = BackupFileInfo {
        path: resolved.to_string_lossy().into_owned(),
        file_name: resolved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        total_len: meta.len(),
        created_at_unix_ms: None,
        database_len: None,
        image_count: None,
        verified: false,
    };
    if let Some(password) = password.filter(|p| !p.is_empty()) {
        let manifest = super::verify_backup(&resolved, password)?;
        info.created_at_unix_ms = Some(manifest.created_at_unix_ms);
        info.database_len = Some(manifest.database.len);
        info.image_count = Some(manifest.images.len());
        info.verified = true;
    }
    Ok(info)
}
