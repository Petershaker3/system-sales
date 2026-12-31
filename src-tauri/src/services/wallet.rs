//! Shop wallets and services ledger use cases (Plan item 1.10, `ADR-025`, `PLAN.md` §9, §12, §16, §19).
//!
//! No SQL appears here; persistence queries live in `data/repositories/wallet.rs`.

use std::fmt;

use sqlx::SqlitePool;

use crate::data::repositories::identity::audit;
use crate::data::repositories::wallet as repo;
use crate::domain::identity::{
    approval_kind, ApprovalOperation, DomainError, Permission, Timestamp,
};
use crate::domain::wallet::{
    validate_customer_number, validate_non_negative_minor, validate_optional_note,
    validate_request_id, validate_void_reason, validate_wallet_color, validate_wallet_company,
    validate_wallet_number, ServicesWindowTotals, WalletError, WalletFeeStat, WalletId, WalletName,
    WalletOpId, WalletOpKind, WalletOpRecord, WalletPayMethod, WalletRecord, WalletSummary,
    WalletVia,
    MAX_SERVICE_REFERENCE_CHARS, MAX_SERVICE_TYPE_CHARS, OPENING_ADJUST_NOTE_PREFIX,
};
use crate::services::identity::approval as approval_service;
use crate::services::identity::secure_store::SecureTokenStore;
use crate::services::identity::session as identity_session;

/// Combined overview returned for the «المحافظ» screen and `F9` services dialog.
#[derive(Debug, Clone)]
pub struct WalletsOverview {
    pub wallets: Vec<WalletSummary>,
    pub ops: Vec<WalletOpRecord>,
    pub services_window: ServicesWindowTotals,
    /// True when the viewer is not a manager: balances, opening figures,
    /// period money and commission totals were zeroed below, and the command
    /// DTO must also zero each operation's `feeMinor` and `drawerDeltaMinor`
    /// — the real drawer delta encodes the fee (`|drawerDelta| - |amount|`),
    /// so keeping it would hand the hidden commission straight back. The op
    /// rows keep their real fee here; internal drawer accounting (shift
    /// totals, cash postings) reads the stored row, never the DTO.
    pub hide_money: bool,
}

/// A just-recorded customer operation plus whether the operator who recorded
/// it may read its commission. The flag travels with the row from the same
/// session that recorded it, so the command DTO zeroes `feeMinor` and
/// `drawerDeltaMinor` for a seller exactly as the overview does — the save
/// response must not leak what the overview hides.
#[derive(Debug, Clone)]
pub struct RecordedWalletOp {
    pub op: WalletOpRecord,
    pub hide_money: bool,
}

/// The operation an earlier save of this client request already recorded
/// (`0065`), read inside the caller's `BEGIN IMMEDIATE` transaction so the
/// check and the insert cannot race. `None` request id asks for nothing.
async fn existing_for_request(
    tx: &mut sqlx::SqliteConnection,
    request_id: &Option<String>,
) -> Result<Option<WalletOpRecord>, WalletServiceError> {
    let Some(request_id) = request_id else {
        return Ok(None);
    };
    repo::find_wallet_op_by_request_id(tx, request_id)
        .await
        .map_err(|_| DomainError::StorageUnavailable.into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportWalletFeeEvent {
    pub fee_minor: i64,
    pub created_at: i64,
    pub voided_at: Option<i64>,
}

/// Input payload for updating a shop wallet's configuration in Settings.
#[derive(Debug, Clone, Default)]
pub struct UpdateWalletInput {
    pub wallet_id: String,
    pub name: String,
    pub number: String,
    pub color: String,
    pub opening_balance_minor: i64,
    pub min_alert_minor: i64,
    pub max_limit_minor: i64,
    pub daily_limit_minor: i64,
    /// The month's ceiling for this number (`0034`). 0 means «no limit».
    pub monthly_limit_minor: i64,
    pub pay_method: Option<String>,
    /// The company this number belongs to (`ADR-040`). Blank clears the grouping.
    pub company: Option<String>,
    pub sort: i64,
    pub hidden: bool,
    /// Why the opening balance is changing. Required (with a fresh owner PIN
    /// approval) only when `opening_balance_minor` differs from the wallet's
    /// effective opening; ignored otherwise.
    pub opening_reason: Option<String>,
    /// Fee rule fields: `None` preserves the stored rule (a reorder or any
    /// other partial update must never zero it — Arena P1).
    pub fee_mode: Option<String>,
    pub fee_fixed_minor: Option<i64>,
    pub fee_percent_bp: Option<i64>,
    pub fee_min_minor: Option<i64>,
    pub fee_tiers: Option<String>,
}

/// Service error combining identity/session errors and wallet domain errors.
#[derive(Debug)]
pub enum WalletServiceError {
    Identity(DomainError),
    Wallet(WalletError),
}

impl From<DomainError> for WalletServiceError {
    fn from(error: DomainError) -> Self {
        Self::Identity(error)
    }
}

impl From<WalletError> for WalletServiceError {
    fn from(error: WalletError) -> Self {
        Self::Wallet(error)
    }
}

impl WalletServiceError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Identity(error) => error.code(),
            Self::Wallet(error) => error.code(),
        }
    }
}

impl fmt::Display for WalletServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity(error) => write!(f, "{error}"),
            Self::Wallet(error) => write!(f, "{}", error.code()),
        }
    }
}

impl std::error::Error for WalletServiceError {}

/// Read all wallets (with live balances and period stats), operations log, and services window summary.
pub async fn wallets_overview(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    today_from_ms: i64,
    period_from_ms: i64,
    period_to_ms: i64,
    wallet_id: Option<&str>,
    limit: u32,
) -> Result<WalletsOverview, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let mut wallets = repo::compute_wallet_summaries(
        &mut conn,
        today_from_ms.max(0),
        period_from_ms.max(0),
        period_to_ms.max(0),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    let filtered_wid = wallet_id.map(str::trim).filter(|s| !s.is_empty());
    let ops = repo::list_wallet_ops(
        &mut conn,
        filtered_wid,
        period_from_ms.max(0),
        period_to_ms.max(0),
        limit.clamp(1, 500),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    let mut services_window = repo::compute_services_window_totals(
        &mut conn,
        period_from_ms.max(0),
        period_to_ms.max(0),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;

    // The opening figure the screens read is the effective one: the stored
    // historical opening plus its documented adjustments. Balances were
    // already computed from the stored figure and every op, so this only
    // re-labels the opening, it moves no money.
    for summary in &mut wallets {
        let adjustments =
            repo::opening_adjustments_sum_minor(&mut conn, summary.wallet.id.as_str())
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
        summary.wallet.opening_balance_minor += adjustments;
    }

    // A seller works the wallets without reading the shop's position in
    // them: the list, numbers, alert state, limits and operation counts stay
    // (they are how the counter works), while balances, opening figures,
    // period money and commission totals read as zero. Operation amounts
    // stay — that is cash in the seller's own hand — while the fee on each
    // op, and the drawer delta that encodes it, are hidden at the DTO (see
    // `hide_money`).
    let hide_money = !session.is_manager_account();
    if hide_money {
        for summary in &mut wallets {
            summary.balance_minor = 0;
            summary.wallet.opening_balance_minor = 0;
            for stats in [&mut summary.today, &mut summary.period] {
                stats.dep_minor = 0;
                stats.wit_minor = 0;
                stats.fees_minor = 0;
                stats.used_minor = 0;
                stats.sales_in_minor = 0;
            }
        }
        services_window.services_fee_minor = 0;
        // The window's cash totals carry the same commissions in aggregate
        // (cash in = amounts + fees), so they hide with the fee total; the
        // count stays, it derives nothing.
        services_window.services_cash_in_minor = 0;
        services_window.services_cash_out_minor = 0;
        services_window.wallet_drawer_net_minor = 0;
    }

    Ok(WalletsOverview {
        wallets,
        ops,
        services_window,
        hide_money,
    })
}

/// Read fee-event dates for the manager report without reusing the wallet
/// screen's current-only totals. A void is a negative event on `voided_at`.
pub async fn report_fee_events(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    from_ms: i64,
    to_ms_exclusive: i64,
) -> Result<Vec<ReportWalletFeeEvent>, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    if !session.is_manager_account() {
        return Err(DomainError::PermissionDenied.into());
    }
    if from_ms >= to_ms_exclusive { return Err(WalletError::ReportPeriodInvalid.into()); }
    let mut conn = pool.acquire().await.map_err(|_| DomainError::StorageUnavailable)?;
    repo::report_fee_events(&mut conn, from_ms, to_ms_exclusive)
        .await
        .map(|events| events.into_iter().map(Into::into).collect())
        .map_err(|_| DomainError::StorageUnavailable.into())
}

impl From<repo::ReportWalletFeeEvent> for ReportWalletFeeEvent {
    fn from(event: repo::ReportWalletFeeEvent) -> Self {
        Self { fee_minor: event.fee_minor, created_at: event.created_at, voided_at: event.voided_at }
    }
}

/// The most-used commission values in a period, aggregated in SQL over every
/// non-voided operation that charged a fee — not over the overview's capped
/// operations list, which would silently drop older rows from the count.
/// The period is the overview's inclusive `[period_from_ms, period_to_ms]`.
/// A seller gets an empty list: the same rule that hides each operation's
/// fee hides the fee values themselves, with no totals to derive them from.
pub async fn wallet_fee_stats(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    period_from_ms: i64,
    period_to_ms: i64,
    wallet_id: Option<&str>,
    limit: u32,
) -> Result<Vec<WalletFeeStat>, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;
    if !session.is_manager_account() {
        return Ok(Vec::new());
    }
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    let aggregates = repo::wallet_fee_aggregates(
        &mut conn,
        period_from_ms.max(0),
        period_to_ms.max(0),
        wallet_id.map(str::trim).filter(|s| !s.is_empty()),
        limit.clamp(1, 20),
    )
    .await
    .map_err(|_| DomainError::StorageUnavailable)?;
    Ok(aggregates
        .into_iter()
        .map(|a| WalletFeeStat {
            fee_minor: a.fee_minor,
            count: a.count,
            total_fee_minor: a.total_fee_minor,
            total_amount_minor: a.total_amount_minor,
            effective_pct: if a.total_amount_minor > 0 {
                a.total_fee_minor as f64 * 100.0 / a.total_amount_minor as f64
            } else {
                0.0
            },
        })
        .collect())
}

/// Record a customer wallet operation (`deposit` or `withdraw`). The
/// customer's number is welcome but never required (`ADR-016` #27, `0065`);
/// a `request_id` makes the save idempotent — a retry returns the recorded
/// operation, with no second posting and no second audit row.
#[allow(clippy::too_many_arguments)]
pub async fn record_wallet_op(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    wallet_id: &str,
    kind_raw: &str,
    amount_minor: i64,
    fee_minor: i64,
    note_raw: Option<&str>,
    customer_number_raw: Option<&str>,
    request_id_raw: Option<&str>,
) -> Result<RecordedWalletOp, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let kind = WalletOpKind::parse(kind_raw)?;
    if !matches!(kind, WalletOpKind::Deposit | WalletOpKind::Withdraw) {
        return Err(WalletError::WalletOpKindInvalid.into());
    }
    if amount_minor <= 0 {
        return Err(WalletError::WalletOpAmountInvalid.into());
    }
    if fee_minor < 0 {
        return Err(WalletError::WalletOpFeeInvalid.into());
    }
    // Every kind: 0 <= fee <= amount (deposit included — a fee above the
    // operation amount is a data-entry error, never a posting).
    if fee_minor > amount_minor {
        return Err(WalletError::WalletOpFeeExceedsAmount.into());
    }
    let note = validate_optional_note(note_raw)?;
    let customer_number = validate_customer_number(customer_number_raw)?;
    let request_id = validate_request_id(request_id_raw)?;
    let actor = session.user_id();
    let now = Timestamp::now();

    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(existing) = existing_for_request(&mut tx, &request_id).await? {
        return Ok(RecordedWalletOp {
            op: existing,
            hide_money: !session.is_manager_account(),
        });
    }

    let wallet = repo::find_wallet_by_id(&mut tx, wallet_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(WalletError::WalletNotFound)?;

    if kind == WalletOpKind::Deposit {
        let balance_minor = repo::compute_wallet_balance_minor(&mut tx, &wallet)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
        if amount_minor > balance_minor {
            return Err(WalletError::WalletInsufficientBalance.into());
        }
    }

    let op = WalletOpRecord {
        id: WalletOpId::generate(),
        wallet_id: Some(wallet.id.clone()),
        to_wallet_id: None,
        kind,
        via: None,
        service_type: None,
        reference: None,
        customer_number,
        request_id,
        amount_minor,
        fee_minor,
        note,
        created_by: actor,
        created_at: now,
        voided_by: None,
        voided_at: None,
        void_reason: None,
    };

    repo::insert_wallet_op(&mut tx, &op)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let detail = format!(
        r#"{{"op_id":"{}","wallet_id":"{}","kind":"{}","amount_minor":{},"fee_minor":{}}}"#,
        op.id.as_str(),
        wallet.id.as_str(),
        kind.as_str(),
        amount_minor,
        fee_minor
    );
    audit::append(&mut tx, actor, audit::event::WALLET_OP_RECORDED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(RecordedWalletOp {
        op,
        hide_money: !session.is_manager_account(),
    })
}

/// Record a quick service operation (`bill`, `card`, or `software`) in
/// `wallet_ops` (`ADR-025` §1). The reference already names the customer's
/// number/account here, so there is no separate customer number; a
/// `request_id` makes the save idempotent exactly as for wallet operations.
#[allow(clippy::too_many_arguments)]
pub async fn record_service_op(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    kind_raw: &str,
    service_type_raw: &str,
    reference_raw: Option<&str>,
    amount_minor: i64,
    fee_minor: i64,
    note_raw: Option<&str>,
    request_id_raw: Option<&str>,
) -> Result<RecordedWalletOp, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let kind = WalletOpKind::parse(kind_raw)?;
    if !matches!(
        kind,
        WalletOpKind::Bill | WalletOpKind::Card | WalletOpKind::Software
    ) {
        return Err(WalletError::WalletOpKindInvalid.into());
    }

    let service_type = service_type_raw.trim();
    if service_type.is_empty()
        || service_type.chars().count() > MAX_SERVICE_TYPE_CHARS
        || service_type.chars().any(char::is_control)
    {
        return Err(WalletError::WalletOpKindInvalid.into());
    }

    let reference = match reference_raw {
        Some(r) => {
            let t = r.trim();
            if t.is_empty() {
                None
            } else if t.chars().count() > MAX_SERVICE_REFERENCE_CHARS
                || t.chars().any(char::is_control)
            {
                return Err(WalletError::WalletOpNoteInvalid.into());
            } else {
                Some(t.to_owned())
            }
        }
        None => None,
    };

    match kind {
        WalletOpKind::Bill | WalletOpKind::Card => {
            if amount_minor <= 0 {
                return Err(WalletError::WalletOpAmountInvalid.into());
            }
            if fee_minor < 0 {
                return Err(WalletError::WalletOpFeeInvalid.into());
            }
            if fee_minor > amount_minor {
                return Err(WalletError::WalletOpFeeExceedsAmount.into());
            }
        }
        // Software: amount is 0 by model and the fee IS the charge
        // (drawer + fee), so the bound is fee > 0, checked here.
        WalletOpKind::Software => {
            if fee_minor <= 0 {
                return Err(WalletError::WalletOpAmountInvalid.into());
            }
        }
        _ => unreachable!(),
    }

    let normalized_amount = if kind == WalletOpKind::Software {
        0
    } else {
        amount_minor
    };
    let note = validate_optional_note(note_raw)?;
    let request_id = validate_request_id(request_id_raw)?;
    let actor = session.user_id();
    let now = Timestamp::now();

    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(existing) = existing_for_request(&mut tx, &request_id).await? {
        return Ok(RecordedWalletOp {
            op: existing,
            hide_money: !session.is_manager_account(),
        });
    }

    let op = WalletOpRecord {
        id: WalletOpId::generate(),
        wallet_id: None,
        to_wallet_id: None,
        kind,
        via: None,
        service_type: Some(service_type.to_owned()),
        reference,
        customer_number: None,
        request_id,
        amount_minor: normalized_amount,
        fee_minor,
        note,
        created_by: actor,
        created_at: now,
        voided_by: None,
        voided_at: None,
        void_reason: None,
    };

    repo::insert_wallet_op(&mut tx, &op)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let detail = format!(
        r#"{{"op_id":"{}","kind":"{}","service_type":"{}","amount_minor":{},"fee_minor":{}}}"#,
        op.id.as_str(),
        kind.as_str(),
        service_type,
        normalized_amount,
        fee_minor
    );
    audit::append(&mut tx, actor, audit::event::WALLET_OP_RECORDED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(RecordedWalletOp {
        op,
        hide_money: !session.is_manager_account(),
    })
}

/// Record an owner wallet movement (`topup`, `unload`, or `move`)
/// (`ADR-025` §1). A `request_id` makes the save idempotent.
#[allow(clippy::too_many_arguments)]
pub async fn record_wallet_movement(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    kind_raw: &str,
    wallet_id: &str,
    to_wallet_id_raw: Option<&str>,
    via_raw: Option<&str>,
    amount_minor: i64,
    note_raw: Option<&str>,
    request_id_raw: Option<&str>,
) -> Result<WalletOpRecord, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageCatalog)?;
    session.require_owner_account()?;

    let kind = WalletOpKind::parse(kind_raw)?;
    if !matches!(
        kind,
        WalletOpKind::Topup | WalletOpKind::Unload | WalletOpKind::Move
    ) {
        return Err(WalletError::WalletOpKindInvalid.into());
    }
    if amount_minor <= 0 {
        return Err(WalletError::WalletOpAmountInvalid.into());
    }
    let note = validate_optional_note(note_raw)?;
    let request_id = validate_request_id(request_id_raw)?;
    let actor = session.user_id();
    let now = Timestamp::now();

    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(existing) = existing_for_request(&mut tx, &request_id).await? {
        return Ok(existing);
    }

    let wallet = repo::find_wallet_by_id(&mut tx, wallet_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(WalletError::WalletNotFound)?;

    let (to_wallet_id, via) = match kind {
        WalletOpKind::Topup | WalletOpKind::Unload => {
            let v = WalletVia::parse(via_raw.unwrap_or(""))?;
            if kind == WalletOpKind::Unload {
                let bal = repo::compute_wallet_balance_minor(&mut tx, &wallet)
                    .await
                    .map_err(|_| DomainError::StorageUnavailable)?;
                if amount_minor > bal {
                    return Err(WalletError::WalletInsufficientBalance.into());
                }
            }
            (None, Some(v))
        }
        WalletOpKind::Move => {
            let target_raw = to_wallet_id_raw
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(WalletError::WalletNotFound)?;
            if target_raw == wallet.id.as_str() {
                return Err(WalletError::WalletOpKindInvalid.into());
            }
            let target = repo::find_wallet_by_id(&mut tx, target_raw)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?
                .ok_or(WalletError::WalletNotFound)?;
            let bal = repo::compute_wallet_balance_minor(&mut tx, &wallet)
                .await
                .map_err(|_| DomainError::StorageUnavailable)?;
            if amount_minor > bal {
                return Err(WalletError::WalletInsufficientBalance.into());
            }
            (Some(target.id), None)
        }
        _ => unreachable!(),
    };

    let op = WalletOpRecord {
        id: WalletOpId::generate(),
        wallet_id: Some(wallet.id.clone()),
        to_wallet_id,
        kind,
        via,
        service_type: None,
        reference: None,
        customer_number: None,
        request_id,
        amount_minor,
        fee_minor: 0,
        note,
        created_by: actor,
        created_at: now,
        voided_by: None,
        voided_at: None,
        void_reason: None,
    };

    repo::insert_wallet_op(&mut tx, &op)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let detail = format!(
        r#"{{"op_id":"{}","wallet_id":"{}","kind":"{}","amount_minor":{}}}"#,
        op.id.as_str(),
        wallet.id.as_str(),
        kind.as_str(),
        amount_minor
    );
    audit::append(&mut tx, actor, audit::event::WALLET_OP_RECORDED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(op)
}

/// Record an authorized adjustment against the computed estimate (owner only).
/// This does not prove historical sources or mark the balance reconciled.
/// Returns `Ok(None)` if `real_balance_minor` already equals the computed balance.
pub async fn reconcile_wallet(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    wallet_id: &str,
    real_balance_minor: i64,
    reason_raw: &str,
    note_raw: Option<&str>,
    request_id_raw: Option<&str>,
) -> Result<Option<WalletOpRecord>, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageCatalog)?;
    session.require_owner_account()?;

    if real_balance_minor < 0 {
        return Err(WalletError::WalletOpAmountInvalid.into());
    }

    let request_id = validate_request_id(request_id_raw)?;
    let actor = session.user_id();
    let now = Timestamp::now();

    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(existing) = existing_for_request(&mut tx, &request_id).await? {
        return Ok(Some(existing));
    }

    let wallet = repo::find_wallet_by_id(&mut tx, wallet_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(WalletError::WalletNotFound)?;

    let expected_minor = repo::compute_wallet_balance_minor(&mut tx, &wallet)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let diff_minor = real_balance_minor.checked_sub(expected_minor)
        .ok_or(DomainError::StorageUnavailable)?;
    if diff_minor == 0 {
        return Ok(None);
    }

    let reason = validate_void_reason(reason_raw)?;
    let extra = validate_optional_note(note_raw)?;
    let combined_note = match extra {
        Some(n) => format!("جرد: {reason}، {n}"),
        None => format!("جرد: {reason}"),
    };
    let final_note = validate_optional_note(Some(&combined_note))?;

    let op = WalletOpRecord {
        id: WalletOpId::generate(),
        wallet_id: Some(wallet.id.clone()),
        to_wallet_id: None,
        kind: WalletOpKind::Adjust,
        via: None,
        service_type: None,
        reference: None,
        customer_number: None,
        request_id,
        amount_minor: diff_minor,
        fee_minor: 0,
        note: final_note,
        created_by: actor,
        created_at: now,
        voided_by: None,
        voided_at: None,
        void_reason: None,
    };

    repo::insert_wallet_op(&mut tx, &op)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let detail = format!(
        r#"{{"op_id":"{}","wallet_id":"{}","kind":"adjust","diff_minor":{}}}"#,
        op.id.as_str(),
        wallet.id.as_str(),
        diff_minor
    );
    audit::append(&mut tx, actor, audit::event::WALLET_OP_RECORDED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(Some(op))
}

/// Void a recorded operation with a reason (owner only; row remains in `wallet_ops` struck through).
pub async fn void_wallet_op(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    op_id: &str,
    reason_raw: &str,
) -> Result<WalletOpRecord, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageCatalog)?;
    session.require_owner_account()?;

    let reason = validate_void_reason(reason_raw)?;
    let actor = session.user_id();
    let now = Timestamp::now();

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let existing = repo::find_wallet_op_by_id(&mut tx, op_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(WalletError::WalletOpNotFound)?;

    if existing.is_voided() {
        return Err(WalletError::WalletOpAlreadyVoided.into());
    }

    let voided_at = Timestamp::from_millis(now.as_millis().max(existing.created_at.as_millis()));
    repo::void_wallet_op(&mut tx, existing.id.as_str(), &actor, voided_at, &reason)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let detail = format!(
        r#"{{"op_id":"{}","kind":"{}"}}"#,
        existing.id.as_str(),
        existing.kind.as_str()
    );
    audit::append(&mut tx, actor, audit::event::WALLET_OP_VOIDED, voided_at, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let updated = repo::find_wallet_op_by_id(&mut tx, existing.id.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(WalletError::WalletOpNotFound)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(updated)
}

/// Create a custom shop wallet (owner only).
pub async fn create_wallet(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    name_raw: &str,
    color_raw: &str,
    number_raw: Option<&str>,
    company_raw: Option<&str>,
) -> Result<WalletRecord, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageCatalog)?;
    session.require_owner_account()?;

    let name = WalletName::new(name_raw)?;
    let color = validate_wallet_color(color_raw)?;
    let number = validate_wallet_number(number_raw.unwrap_or(""))?;
    let company = validate_wallet_company(company_raw)?;
    let actor = session.user_id();
    let now = Timestamp::now();

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if repo::find_wallet_by_name(&mut tx, name.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .is_some()
    {
        return Err(WalletError::WalletNameDuplicate.into());
    }

    let sort = repo::next_wallet_sort(&mut tx)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let wallet = WalletRecord {
        id: WalletId::generate(),
        name,
        company,
        number,
        color,
        opening_balance_minor: 0,
        min_alert_minor: 0,
        max_limit_minor: 0,
        daily_limit_minor: 0,
        monthly_limit_minor: 0,
        pay_method: None,
        sort,
        hidden: false,
        is_custom: true,
        created_at: now,
        fee_mode: "global".to_string(), fee_fixed_minor: 0, fee_percent_bp: 0,
        fee_min_minor: 0, fee_tiers: String::new(),
    };

    repo::insert_wallet(&mut tx, &wallet)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let detail = format!(r#"{{"action":"created","wallet_id":"{}"}}"#, wallet.id.as_str());
    audit::append(&mut tx, actor, audit::event::WALLET_CHANGED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(wallet)
}

/// Why the shop wallet a payment named could not be resolved (`ADR-041`).
///
/// The two cases are kept apart on purpose: a caller that turns a storage failure into "that
/// wallet does not take this method" sends the operator to fix an input that was never wrong, and
/// a caller that turns a refusal into a storage error hides a mistake behind a retry.
pub enum PaymentWalletFailure {
    /// The read itself failed — the transaction must be rolled back and nothing written.
    Storage(sqlx::Error),
    /// The number named is unknown, does not receive that method, or was named for a method no
    /// shop wallet holds at all.
    NotEligible(WalletError),
}

/// Require an explicitly selected wallet for electronic payment methods.
/// Missing selection is not evidence that a current primary received the money.
pub async fn resolve_payment_wallet_id(
    conn: &mut sqlx::SqliteConnection,
    method_raw: &str,
    chosen_raw: Option<&str>,
) -> Result<Option<String>, PaymentWalletFailure> {
    let chosen = chosen_raw.map(str::trim).filter(|s| !s.is_empty());
    let method = match method_raw.trim() {
        "vf" | "instapay" | "et" | "orange" | "we" | "bank" => WalletPayMethod::parse_optional(Some(method_raw))
            .map_err(PaymentWalletFailure::NotEligible)?,
        _ => None,
    };
    let Some(method) = method else {
        return match chosen {
            Some(_) => Err(PaymentWalletFailure::NotEligible(
                WalletError::WalletPayMethodInvalid,
            )),
            None => Ok(None),
        };
    };

    if let Some(chosen) = chosen {
        let wallet = repo::find_wallet_by_id(conn, chosen)
            .await
            .map_err(PaymentWalletFailure::Storage)?
            .ok_or(PaymentWalletFailure::NotEligible(
                WalletError::WalletNotFound,
            ))?;
        if wallet.pay_method != Some(method) {
            return Err(PaymentWalletFailure::NotEligible(
                WalletError::WalletPayMethodInvalid,
            ));
        }
        return Ok(Some(wallet.id.as_str().to_owned()));
    }

    Err(PaymentWalletFailure::NotEligible(WalletError::WalletPayMethodInvalid))
}

/// The wallet numbers that can receive a sale paid with `method` (`ADR-040`).
///
/// A seller may read this: it is the choice the pay screen offers when one company holds more
/// than one number. Deliberately not `wallets_overview` — the POS hot path must not pull every
/// wallet's balances and period stats to name a number, so no totals are computed here.
pub async fn payment_wallet_candidates(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    method_raw: &str,
) -> Result<Vec<WalletRecord>, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::Sell)?;

    let method = WalletPayMethod::parse_optional(Some(method_raw))?
        .ok_or(WalletError::WalletPayMethodInvalid)?;

    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let wallets = repo::list_payment_wallets(&mut conn, method)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(wallets)
}

/// Update an existing shop wallet's configuration (owner only).
///
/// Changing the opening balance is the one edit here that moves money, so it
/// is documented like money: it needs a reason (`opening_reason`, else
/// `WALLET_OPENING_REASON_REQUIRED`) and a fresh owner PIN approval
/// (`Sensitivity::Sensitive`, spent in this transaction — without one the
/// answer is `OWNER_APPROVAL_REQUIRED` and the screen asks for the PIN and
/// retries, exactly as for every sensitive operation). The stored
/// `opening_balance_minor` stays the historical figure — a zero `adjust` row
/// is CHECK-forbidden (`0024`), and rewriting the column would erase what
/// the wallet opened with — so the difference posts as an `adjust` operation
/// noted «تعديل رصيد افتتاحي: {reason}». The balance moves by the same
/// difference, the history shows why, and the wallet this returns (like
/// `wallets_overview`) reads the effective opening: stored figure plus its
/// documented adjustments. An update that leaves the opening alone needs
/// neither reason nor PIN.
pub async fn update_wallet(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    input: UpdateWalletInput,
) -> Result<WalletRecord, WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageCatalog)?;
    session.require_owner_account()?;

    let name = WalletName::new(&input.name)?;
    let number = validate_wallet_number(&input.number)?;
    let color = validate_wallet_color(&input.color)?;
    let opening_balance_minor = validate_non_negative_minor(input.opening_balance_minor)?;
    let min_alert_minor = validate_non_negative_minor(input.min_alert_minor)?;
    let max_limit_minor = validate_non_negative_minor(input.max_limit_minor)?;
    let daily_limit_minor = validate_non_negative_minor(input.daily_limit_minor)?;
    let monthly_limit_minor = validate_non_negative_minor(input.monthly_limit_minor)?;
    let pay_method = WalletPayMethod::parse_optional(input.pay_method.as_deref())?;
    let company = validate_wallet_company(input.company.as_deref())?;
    if input.fee_mode.as_deref().is_some_and(|m| !matches!(m, ""|"global"|"fixed"|"percent"|"tiers"))
        || input.fee_fixed_minor.is_some_and(|v| v < 0)
        || input.fee_percent_bp.is_some_and(|v| !(0..=10_000).contains(&v))
        || input.fee_min_minor.is_some_and(|v| v < 0)
        || input.fee_tiers.as_deref().is_some_and(|t| crate::domain::settings::appearance::parse_service_fee_tiers(t).is_none())
        || (input.fee_mode.as_deref() == Some("tiers")
            && input.fee_tiers.as_deref().is_some_and(|t| t.trim().is_empty())) {
        return Err(WalletError::WalletOpFeeInvalid.into());
    }
    let actor = session.user_id();
    let now = Timestamp::now();

    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let mut existing = repo::find_wallet_by_id(&mut tx, input.wallet_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(WalletError::WalletNotFound)?;

    if let Some(clash) = repo::find_wallet_by_name(&mut tx, name.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
    {
        if clash.id != existing.id {
            return Err(WalletError::WalletNameDuplicate.into());
        }
    }

    // Effective fee rule after preserving absent fields must still be whole,
    // checked before any owner approval is spent below.
    let effective_fee_mode = input.fee_mode.as_deref()
        .map(|m| if m.is_empty() { "global" } else { m })
        .unwrap_or(existing.fee_mode.as_str());
    let effective_fee_tiers = input.fee_tiers.as_deref().unwrap_or(existing.fee_tiers.as_str());
    if effective_fee_mode == "tiers" && effective_fee_tiers.trim().is_empty() {
        return Err(WalletError::WalletOpFeeInvalid.into());
    }

    let effective_opening_minor = existing.opening_balance_minor
        + repo::opening_adjustments_sum_minor(&mut tx, existing.id.as_str())
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    let opening_diff_minor = opening_balance_minor - effective_opening_minor;

    let opening_op = if opening_diff_minor != 0 {
        let reason = input
            .opening_reason
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .ok_or(WalletError::WalletOpeningReasonRequired)?;
        let note = validate_optional_note(Some(&format!(
            "{OPENING_ADJUST_NOTE_PREFIX}{reason}"
        )))?;
        // Reason first, then the PIN: a missing reason is the screen's to fix
        // without spending an approval, and a refused approval rolls the
        // whole update back, configuration edits included.
        let approval = session.require_sensitivity_for(
            &ApprovalOperation::new(approval_kind::WALLET_OPENING_EDIT)
                .with_target(existing.id.as_str())
                .with_amount(opening_balance_minor),
            now,
        )?;
        approval_service::consume_in_tx(&mut tx, &session, approval).await?;
        Some(WalletOpRecord {
            id: WalletOpId::generate(),
            wallet_id: Some(existing.id.clone()),
            to_wallet_id: None,
            kind: WalletOpKind::Adjust,
            via: None,
            service_type: None,
            reference: None,
            customer_number: None,
            request_id: None,
            amount_minor: opening_diff_minor,
            fee_minor: 0,
            note,
            created_by: actor,
            created_at: now,
            voided_by: None,
            voided_at: None,
            void_reason: None,
        })
    } else {
        None
    };

    // No `pay_method` is taken away from another wallet here. Several numbers of one company
    // may receive the same method since `ADR-040`; clearing the link elsewhere would silently
    // re-point where tomorrow's money lands because someone edited an unrelated number.
    // `opening_balance_minor` is likewise not rewritten: it is the historical
    // figure, and the adjustment above is what moves the effective opening.
    existing.name = name;
    existing.number = number;
    existing.color = color;
    existing.min_alert_minor = min_alert_minor;
    existing.max_limit_minor = max_limit_minor;
    existing.daily_limit_minor = daily_limit_minor;
    existing.monthly_limit_minor = monthly_limit_minor;
    existing.pay_method = pay_method;
    existing.company = company;
    existing.sort = input.sort;
    existing.hidden = input.hidden;
    if let Some(mode) = &input.fee_mode {
        existing.fee_mode = if mode.is_empty() { "global".to_string() } else { mode.clone() };
    }
    if let Some(v) = input.fee_fixed_minor { existing.fee_fixed_minor = v; }
    if let Some(v) = input.fee_percent_bp { existing.fee_percent_bp = v; }
    if let Some(v) = input.fee_min_minor { existing.fee_min_minor = v; }
    if let Some(tiers) = &input.fee_tiers {
        existing.fee_tiers = crate::domain::settings::appearance::parse_service_fee_tiers(tiers).unwrap_or_default();
    }
    if existing.fee_mode == "tiers" && existing.fee_tiers.trim().is_empty() {
        return Err(WalletError::WalletOpFeeInvalid.into());
    }

    repo::update_wallet(&mut tx, &existing)
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    if let Some(op) = &opening_op {
        repo::insert_wallet_op(&mut tx, op)
            .await
            .map_err(|_| DomainError::StorageUnavailable)?;
    }

    let detail = format!(
        r#"{{"action":"updated","wallet_id":"{}","opening_diff_minor":{}}}"#,
        existing.id.as_str(),
        opening_diff_minor
    );
    audit::append(&mut tx, actor, audit::event::WALLET_CHANGED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    // The caller reads the effective opening it just set, not the stored
    // historical figure the adjustment now stands beside.
    existing.opening_balance_minor = opening_balance_minor;
    Ok(existing)
}

/// Delete a custom shop wallet that has no recorded operations (owner only).
pub async fn delete_wallet(
    pool: &SqlitePool,
    tokens: &dyn SecureTokenStore,
    wallet_id: &str,
) -> Result<(), WalletServiceError> {
    let session = identity_session::resolve(pool, tokens).await?;
    session.authorize(Permission::ManageCatalog)?;
    session.require_owner_account()?;
    let actor = session.user_id();
    let now = Timestamp::now();

    let mut tx = pool
        .begin()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let existing = repo::find_wallet_by_id(&mut tx, wallet_id.trim())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?
        .ok_or(WalletError::WalletNotFound)?;

    if !existing.is_custom {
        return Err(WalletError::WalletDeleteForbidden.into());
    }
    let has_ops = repo::wallet_has_ops(&mut tx, existing.id.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;
    if has_ops {
        return Err(WalletError::WalletDeleteForbidden.into());
    }

    repo::delete_wallet(&mut tx, existing.id.as_str())
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    let detail = format!(r#"{{"action":"deleted","wallet_id":"{}"}}"#, existing.id.as_str());
    audit::append(&mut tx, actor, audit::event::WALLET_CHANGED, now, Some(detail))
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    tx.commit()
        .await
        .map_err(|_| DomainError::StorageUnavailable)?;

    Ok(())
}

/// Fee for a future service op: explicit override (including 0 = «من غير
/// رسوم») wins; else per-wallet rule; else global settings tiers/single.
/// Posted ops keep their stored fee, so rule edits never rewrite history.
pub fn compute_fee_minor(wallet: &WalletRecord, amount_minor: i64, override_minor: Option<i64>, global_tiers: &str, global_pct: i64, global_min_minor: i64) -> i64 {
    if let Some(fee) = override_minor { return fee.max(0); }
    let tiers_fee = |raw: &str| -> Option<i64> {
        if raw.trim().is_empty() { return None; }
        for row in raw.split(',') {
            let mut p = row.split(':');
            let (ceil, pct, min) = (p.next()?, p.next()?, p.next()?);
            let pct: f64 = pct.parse().ok()?;
            let min_minor = (min.parse::<f64>().ok()? * 100.0).round() as i64;
            if ceil == "*" || amount_minor <= ceil.parse::<i64>().ok()? * 100 {
                return Some(((amount_minor as f64 * pct / 100.0).ceil() as i64).max(min_minor));
            }
        }
        None
    };
    match wallet.fee_mode.as_str() {
        "fixed" => wallet.fee_fixed_minor,
        "percent" => ((amount_minor * wallet.fee_percent_bp + 9_999) / 10_000).max(wallet.fee_min_minor),
        "tiers" => tiers_fee(&wallet.fee_tiers).unwrap_or(0),
        _ => tiers_fee(global_tiers).unwrap_or_else(|| ((amount_minor * global_pct + 99) / 100).max(global_min_minor)),
    }
}

#[cfg(test)]
mod fee_rule_tests {
    use super::compute_fee_minor;
    use crate::domain::identity::Timestamp;
    use crate::domain::wallet::{WalletId, WalletName, WalletRecord};

    fn wallet(mode: &str) -> WalletRecord {
        WalletRecord {
            id: WalletId::generate(),
            name: WalletName::new("تجريبية").expect("name"),
            company: None,
            number: String::new(),
            color: "#000000".to_string(),
            opening_balance_minor: 0,
            min_alert_minor: 0,
            max_limit_minor: 0,
            daily_limit_minor: 0,
            monthly_limit_minor: 0,
            pay_method: None,
            sort: 1,
            hidden: false,
            is_custom: true,
            created_at: Timestamp::from_millis(0),
            fee_mode: mode.to_string(),
            fee_fixed_minor: 700,
            fee_percent_bp: 150,
            fee_min_minor: 500,
            fee_tiers: "500:1:5,*:2:10".to_string(),
        }
    }

    #[test]
    fn fee_rules_fixed_percent_tiers_global_and_zero_override() {
        // Fixed rule ignores amount.
        assert_eq!(compute_fee_minor(&wallet("fixed"), 100_000, None, "", 1, 500), 700);
        // Percent 1.5% of 1000 EGP = 15 EGP, above the 5 EGP minimum.
        assert_eq!(compute_fee_minor(&wallet("percent"), 100_000, None, "", 1, 500), 1_500);
        // Percent minimum binds on a small amount.
        assert_eq!(compute_fee_minor(&wallet("percent"), 10_000, None, "", 1, 500), 500);
        // Per-wallet tiers: 400 EGP in the 1% tier, 1000 EGP in the 2% tier.
        assert_eq!(compute_fee_minor(&wallet("tiers"), 40_000, None, "", 1, 500), 500);
        assert_eq!(compute_fee_minor(&wallet("tiers"), 100_000, None, "", 1, 500), 2_000);
        // Global default: tiers when set, else percent+minimum.
        assert_eq!(compute_fee_minor(&wallet("global"), 100_000, None, "500:1:5,*:2:10", 1, 500), 2_000);
        assert_eq!(compute_fee_minor(&wallet("global"), 100_000, None, "", 1, 500), 1_000);
        // «من غير رسوم»: explicit zero override beats every rule.
        assert_eq!(compute_fee_minor(&wallet("fixed"), 100_000, Some(0), "", 1, 500), 0);
    }
}
