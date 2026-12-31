/**
 * Tauri command bindings for shop wallets and the services ledger
 * (Plan item 1.10, `ADR-025`, `PLAN.md` §9, §12, §16, §19).
 */

import { invoke } from '@tauri-apps/api/core';

export type WalletPayMethod = 'vf' | 'instapay' | 'et' | 'orange' | 'we' | 'bank';
export type WalletAlertState = 'ok' | 'low' | 'near' | 'over' | 'neg';
export type WalletOpKind =
  | 'deposit'
  | 'withdraw'
  | 'topup'
  | 'unload'
  | 'move'
  | 'adjust'
  | 'bill'
  | 'card'
  | 'software';
export type WalletVia = 'drawer' | 'out';

export interface ReportWalletFeeEvent {
  readonly feeMinor: number;
  readonly createdAt: number;
  readonly voidedAt: number | null;
}

export function reportWalletFeeEvents(fromMs: number, toMsExclusive: number): Promise<ReportWalletFeeEvent[]> {
  if (!Number.isSafeInteger(fromMs) || !Number.isSafeInteger(toMsExclusive) || fromMs >= toMsExclusive) {
    return Promise.reject(new Error('WALLET_REPORT_PERIOD_INVALID'));
  }
  return invoke<ReportWalletFeeEvent[]>('report_wallet_fee_events', { fromMs, toMsExclusive }).then(events => {
    if (!Array.isArray(events) || events.some(event =>
      !Number.isSafeInteger(event.feeMinor) || event.feeMinor < 0 ||
      !Number.isSafeInteger(event.createdAt) ||
      (event.voidedAt !== null && !Number.isSafeInteger(event.voidedAt)),
    )) throw new Error('WALLET_REPORT_EVENT_DATA_INVALID');
    return events;
  });
}

export interface WalletRecord {
  readonly id: string;
  readonly name: string;
  /** The company several wallet numbers are filed under (`ADR-040`). */
  readonly company: string | null;
  readonly number: string;
  readonly color: string;
  readonly openingBalanceMinor: number;
  readonly minAlertMinor: number;
  readonly maxLimitMinor: number;
  readonly dailyLimitMinor: number;
  /** The month's ceiling for this number; 0 means «no limit» (`0034`). */
  readonly monthlyLimitMinor: number;
  readonly payMethod: WalletPayMethod | null;
  readonly sort: number;
  readonly hidden: boolean;
  readonly isCustom: boolean;
  readonly createdAt: number;
  readonly feeMode: 'global'|'fixed'|'percent'|'tiers';
  readonly feeFixedMinor: number;
  readonly feePercentBp: number;
  readonly feeMinMinor: number;
  readonly feeTiers: string;
}

export interface WalletPeriodStats {
  readonly walletId: string;
  readonly opsCount: number;
  readonly depCount: number;
  readonly depMinor: number;
  readonly witCount: number;
  readonly witMinor: number;
  readonly feesMinor: number;
  readonly usedMinor: number;
  readonly salesInMinor: number;
}

export interface WalletSummary {
  readonly wallet: WalletRecord;
  /** Legacy-derived estimate, not evidence of a reconciled wallet. */
  readonly balanceReconciled?: boolean;
  readonly balanceMinor: number;
  readonly state: WalletAlertState;
  readonly today: WalletPeriodStats;
  readonly period: WalletPeriodStats;
}

export interface WalletOp {
  readonly id: string;
  readonly walletId: string | null;
  readonly toWalletId: string | null;
  readonly kind: WalletOpKind;
  readonly via: WalletVia | null;
  readonly serviceType: string | null;
  readonly reference: string | null;
  /** The customer's number on a deposit/withdrawal, when taken (`0065`). */
  readonly customerNumber: string | null;
  /** The client request identity that recorded this op, when sent (`0065`). */
  readonly requestId: string | null;
  readonly amountMinor: number;
  readonly feeMinor: number;
  readonly drawerDeltaMinor: number;
  readonly note: string | null;
  readonly createdBy: string;
  readonly createdAt: number;
  readonly voidedBy: string | null;
  readonly voidedAt: number | null;
  readonly voidReason: string | null;
}

export interface ServicesWindowTotals {
  readonly servicesCount: number;
  readonly servicesFeeMinor: number;
  readonly servicesCashInMinor: number;
  readonly servicesCashOutMinor: number;
  readonly walletDrawerNetMinor: number;
}

export interface WalletsOverview {
  readonly wallets: readonly WalletSummary[];
  readonly ops: readonly WalletOp[];
  readonly servicesWindow: ServicesWindowTotals;
}

export interface UpdateWalletPayload {
  readonly walletId: string;
  readonly name: string;
  readonly number: string;
  readonly color: string;
  readonly openingBalanceMinor: number;
  readonly minAlertMinor: number;
  readonly maxLimitMinor: number;
  readonly dailyLimitMinor: number;
  readonly monthlyLimitMinor: number;
  readonly payMethod: WalletPayMethod | null;
  readonly company: string | null;
  readonly sort: number;
  readonly hidden: boolean;
  /**
   * Why the opening balance is changing. Required — with a fresh owner PIN
   * approval (`OWNER_APPROVAL_REQUIRED` without one, then retry) — only when
   * `openingBalanceMinor` differs from the wallet's effective opening.
   */
  readonly openingReason?: string | null;
  readonly feeMode?: string;
  readonly feeFixedMinor?: number;
  readonly feePercentBp?: number;
  readonly feeMinMinor?: number;
  readonly feeTiers?: string;
}

export function walletsOverview(
  todayFromMs: number,
  periodFromMs: number,
  periodToMs: number,
  walletId: string | null = null,
  limit = 100
): Promise<WalletsOverview> {
  return invoke<WalletsOverview>('wallets_overview', {
    todayFromMs,
    periodFromMs,
    periodToMs,
    walletId,
    limit,
  });
}

/** One commission value's use over a period, aggregated by the backend. */
export interface WalletFeeStat {
  readonly feeMinor: number;
  readonly count: number;
  readonly totalFeeMinor: number;
  readonly totalAmountMinor: number;
  /** Effective rate actually charged, percent of the amounts those fees rode on. */
  readonly effectivePct: number;
}

/**
 * The commissions charged most often in the period (non-voided, fee > 0), top
 * `limit` by count, for one wallet or all (`walletId: null`). Aggregated over
 * the whole period by the backend — not over the page of ops the screen loaded.
 * A seller gets `[]`: fees are the manager's numbers.
 */
export function walletFeeStats(
  periodFromMs: number,
  periodToMs: number,
  walletId: string | null = null,
  limit = 3
): Promise<WalletFeeStat[]> {
  return invoke<WalletFeeStat[]>('wallet_fee_stats', {
    periodFromMs,
    periodToMs,
    walletId,
    limit,
  });
}

export function recordWalletOp(
  walletId: string,
  kind: 'deposit' | 'withdraw',
  amountMinor: number,
  feeMinor: number,
  note: string | null = null,
  customerNumber: string | null = null,
  requestId: string | null = null
): Promise<WalletOp> {
  return invoke<WalletOp>('record_wallet_op', {
    walletId,
    kind,
    amountMinor,
    feeMinor,
    note,
    customerNumber,
    requestId,
  });
}

export function recordServiceOp(
  kind: 'bill' | 'card' | 'software',
  serviceType: string,
  reference: string | null,
  amountMinor: number,
  feeMinor: number,
  note: string | null = null,
  requestId: string | null = null
): Promise<WalletOp> {
  return invoke<WalletOp>('record_service_op', {
    kind,
    serviceType,
    reference,
    amountMinor,
    feeMinor,
    note,
    requestId,
  });
}

export function recordWalletMovement(
  kind: 'topup' | 'unload' | 'move',
  walletId: string,
  toWalletId: string | null,
  via: WalletVia | null,
  amountMinor: number,
  note: string | null = null,
  requestId: string | null = null
): Promise<WalletOp> {
  return invoke<WalletOp>('record_wallet_movement', {
    kind,
    walletId,
    toWalletId,
    via,
    amountMinor,
    note,
    requestId,
  });
}

export function reconcileWallet(
  walletId: string,
  realBalanceMinor: number,
  reason: string,
  note: string | null = null,
  requestId: string | null = null
): Promise<WalletOp | null> {
  return invoke<WalletOp | null>('reconcile_wallet', {
    walletId,
    realBalanceMinor,
    reason,
    note,
    requestId,
  });
}

export function voidWalletOp(opId: string, reason: string): Promise<WalletOp> {
  return invoke<WalletOp>('void_wallet_op', { opId, reason });
}

export function createWallet(
  name: string,
  color: string,
  number: string | null = null,
  company: string | null = null
): Promise<WalletRecord> {
  return invoke<WalletRecord>('create_wallet', { name, color, number, company });
}

export function updateWallet(payload: UpdateWalletPayload): Promise<WalletRecord> {
  return invoke<WalletRecord>('update_wallet', { ...payload });
}

export function deleteWallet(walletId: string): Promise<void> {
  return invoke<void>('delete_wallet', { walletId });
}

/** One of the numbers the till can name for a method (`ADR-041`). */
export interface PaymentWalletOption {
  readonly id: string;
  readonly name: string;
  readonly number: string;
}

/**
 * The wallet numbers that can take money paid with `method` (`ADR-040`, `ADR-041`).
 *
 * One entry means there is nothing to choose, which is how every shop except a multi-number one
 * sees it; a picker shows itself only when the list is longer than that. Deliberately not
 * `walletsOverview` — naming a number at the till must not cost the whole shop's balances, and
 * this answers with the numbers alone.
 */
export function paymentWalletCandidates(
  method: string
): Promise<PaymentWalletOption[]> {
  return invoke<PaymentWalletOption[]>('payment_wallet_candidates', { method });
}
