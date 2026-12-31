/**
 * Pure domain helpers and presets for shop wallets and the services ledger
 * (Plan item 1.10, `ADR-025`, `docs/ui/mockup-v1/views/wallets.js`, `docs/ui/mockup-v1/pos.js`).
 */

import type { WalletAlertState, WalletOp, WalletPayMethod } from '../../api/wallet.ts';
import type { ServiceFeeMode } from '../../ui/appearance.ts';
import { fmtDate, fmtTime, money, parseMoney } from '../../ui/format.ts';
import { dayEnd, dayStart, monthStart, parseIsoDay, shopDayStart } from '../sales/analytics.ts';

/**
 * Quick names for the «ضيف محفظة تانية» row. `company` is the group the number is filed under
 * (`ADR-040`): a second Vodafone line picked from here lands beside the first one instead of
 * standing alone at the end of the list.
 */
export const WALLET_PRESETS = [
  { name: 'فودافون كاش', color: '#e60000', company: 'فودافون كاش' },
  { name: 'اتصالات كاش', color: '#5cb85c', company: 'اتصالات كاش' },
  { name: 'أورنج كاش', color: '#ff7900', company: 'أورنج كاش' },
  { name: 'وي باي', color: '#6b2fb5', company: 'وي باي' },
  { name: 'إنستاباي', color: '#6b3fa0', company: 'إنستاباي' },
  { name: 'حساب بنك', color: '#1d4f91' },
  { name: 'محفظة تانية', color: '#0d7377' },
] as const;

export const WALLET_PAY_OPTIONS: ReadonlyArray<{
  readonly id: WalletPayMethod | '';
  readonly name: string;
}> = [
  { id: '', name: 'لأ' },
  { id: 'vf', name: 'فودافون كاش' },
  { id: 'instapay', name: 'إنستاباي' },
  { id: 'et', name: 'اتصالات كاش' },
  { id: 'orange', name: 'أورنج كاش' },
  { id: 'we', name: 'وي باي' },
  { id: 'bank', name: 'محفظة بنكية' },
];

export const TELECOM_OPERATORS = [
  { id: 'vf', name: 'فودافون', color: '#e60000' },
  { id: 'or', name: 'أورنج', color: '#ff7900' },
  { id: 'et', name: 'اتصالات', color: '#5cb85c' },
  { id: 'we', name: 'WE', color: '#6b2fb5' },
] as const;

export const RECHARGE_CARD_VALUES = [10, 15, 25, 50, 100, 200] as const;

export const BILL_TYPES = [
  { id: 'net', name: 'إنترنت أرضي', icon: 'wifi' },
  { id: 'land', name: 'تليفون أرضي', icon: 'phone' },
  { id: 'elec', name: 'كهرباء', icon: 'zap' },
  { id: 'water', name: 'مياه', icon: 'droplets' },
  { id: 'gas', name: 'غاز', icon: 'flame' },
] as const;

export const SOFTWARE_PRESETS = [
  { name: 'فورمات وتحديث', feeEgp: '100' },
  { name: 'نقل بيانات', feeEgp: '100' },
  { name: 'تخطي حساب FRP', feeEgp: '200' },
  { name: 'تعريب وتفليش', feeEgp: '150' },
  { name: 'إنشاء حساب وضبط', feeEgp: '50' },
] as const;

export const RECONCILE_REASONS = [
  'رسوم الشبكة',
  'عملية ماتسجّلتش',
  'غلط في عملية',
  'سبب تاني',
] as const;

export type WalletPeriodKey = 'today' | 'yesterday' | 'last7' | 'month' | 'lastMonth' | 'custom';

export const WALLET_PERIODS: ReadonlyArray<{
  readonly k: WalletPeriodKey;
  readonly label: string;
}> = [
  { k: 'today', label: 'النهارده' },
  { k: 'yesterday', label: 'امبارح' },
  { k: 'last7', label: 'آخر 7 أيام' },
  { k: 'month', label: 'الشهر ده' },
  { k: 'lastMonth', label: 'الشهر اللي فات' },
  { k: 'custom', label: 'فترة مخصوصة' },
];


/** Which way the customer op goes; one last-used default for every door (POS, wallets, F9). */
export type WalletDirection = 'deposit' | 'withdraw';
export const WALLET_LAST_DIRECTION_KEY = 'wallet-last-direction';

export function parseLastWalletDirection(raw: string | null | undefined): WalletDirection {
  return raw === 'deposit' ? 'deposit' : 'withdraw';
}

interface DirectionStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function defaultStorage(): DirectionStorage | null {
  try {
    return typeof localStorage !== 'undefined' ? localStorage : null;
  } catch {
    return null;
  }
}

export function readLastWalletDirection(
  storage: DirectionStorage | null = defaultStorage()
): WalletDirection {
  try {
    return parseLastWalletDirection(storage?.getItem(WALLET_LAST_DIRECTION_KEY));
  } catch {
    return 'withdraw';
  }
}

export function rememberWalletDirection(
  direction: WalletDirection,
  storage: DirectionStorage | null = defaultStorage()
): void {
  try {
    storage?.setItem(WALLET_LAST_DIRECTION_KEY, direction);
  } catch {
    // A storage refusal must never block recording the op.
  }
}

/** One idempotency key per submit attempt; reused on retry of the same form. */
export function newRequestId(): string {
  const c = typeof crypto !== 'undefined' ? crypto : undefined;
  if (c && typeof c.randomUUID === 'function') return c.randomUUID();
  return `req-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
}

/**
 * The exact payload one submit sends, frozen at submit time.
 *
 * The idempotency key is bound to this snapshot, never to the live form: a retry
 * of the unchanged form reuses the key AND the frozen payload, so a save whose
 * answer was lost returns the original op instead of recording a second one.
 * Changing any field after a failure is a different operation, so it gets a
 * fresh key — reusing the old key with different data would silently return
 * the first op while the screen showed the new numbers (the wrong-receipt bug).
 * The caller warns then, because the first attempt may in fact have saved.
 */
export interface WalletOpSnapshot {
  readonly walletId: string | null;
  readonly toWalletId: string | null;
  readonly kind: string;
  readonly via: string | null;
  readonly serviceType: string | null;
  readonly reference: string | null;
  readonly customerNumber: string | null;
  readonly amountMinor: number;
  readonly feeMinor: number;
  readonly note: string | null;
  /** Reconcile only: the counted balance the request asks the server to match. */
  readonly realBalanceMinor: number | null;
  /** Reconcile only. */
  readonly reason: string | null;
}

export function walletOpSnapshot(
  partial: Partial<WalletOpSnapshot> & { readonly kind: string }
): WalletOpSnapshot {
  return Object.freeze({
    walletId: null,
    toWalletId: null,
    via: null,
    serviceType: null,
    reference: null,
    customerNumber: null,
    amountMinor: 0,
    feeMinor: 0,
    note: null,
    realBalanceMinor: null,
    reason: null,
    ...partial,
  });
}

export function walletOpSnapshotsEqual(
  a: WalletOpSnapshot,
  b: WalletOpSnapshot
): boolean {
  return (
    a.walletId === b.walletId &&
    a.toWalletId === b.toWalletId &&
    a.kind === b.kind &&
    a.via === b.via &&
    a.serviceType === b.serviceType &&
    a.reference === b.reference &&
    a.customerNumber === b.customerNumber &&
    a.amountMinor === b.amountMinor &&
    a.feeMinor === b.feeMinor &&
    a.note === b.note &&
    a.realBalanceMinor === b.realBalanceMinor &&
    a.reason === b.reason
  );
}

export interface FrozenOpRequest {
  readonly requestId: string;
  readonly snapshot: WalletOpSnapshot;
}

export interface BoundOpRequest {
  readonly request: FrozenOpRequest;
  /** Same key and same frozen payload as the previous attempt. */
  readonly reused: boolean;
  /** A previous attempt exists and this payload differs from it: fresh key. */
  readonly changed: boolean;
}

/**
 * Bind a submit to an idempotency key: unchanged retry reuses the previous
 * frozen request verbatim; any change mints a new key for the new snapshot.
 */
export function bindFrozenOpRequest(
  previous: FrozenOpRequest | null,
  snapshot: WalletOpSnapshot,
  makeId: () => string = newRequestId
): BoundOpRequest {
  if (previous && walletOpSnapshotsEqual(previous.snapshot, snapshot)) {
    return { request: previous, reused: true, changed: false };
  }
  return {
    request: { requestId: makeId(), snapshot },
    reused: false,
    changed: previous !== null,
  };
}

/** Arabic warning shown when the form changed after a failed (maybe saved) submit. */
export const CHANGED_AFTER_FAILURE_WARNING =
  'غيّرت بيانات العملية بعد محاولة ما وصلش ردّها. لو المحاولة الأولى كانت اتسجّلت فعلًا، التسجيل ده هيعمل عملية تانية — راجع سجل العمليات الأول لو مش متأكد.';

/**
 * The WhatsApp receipt for a wallet op, built from the SERVER's op — the row
 * that actually saved — never from the current form. On a recovered retry the
 * form may show different numbers than the op that was recorded; the customer
 * must receive the recorded ones. Returns null when the saved op carries no
 * customer number. `walletName` is resolved by the caller from `op.walletId`.
 */
export function walletReceiptFromServerOp(
  op: WalletOp,
  walletName: string,
  shopName: string
): { readonly number: string; readonly text: string } | null {
  const number = op.customerNumber?.trim();
  if (!number) return null;
  const kindLabel = op.kind === 'deposit' ? 'إيداع' : op.kind === 'withdraw' ? 'سحب' : op.kind;
  const when = new Date(op.createdAt || Date.now());
  const text = [
    shopName,
    `${kindLabel} محفظة ${walletName}: ${money(Math.abs(op.amountMinor))}`,
    op.feeMinor > 0 ? `العمولة: ${money(op.feeMinor)}` : '',
    `${fmtDate(when)} ${fmtTime(when)}`,
  ]
    .filter(Boolean)
    .join('\n');
  return { number, text };
}

/** One commission tier: amounts up to `upToEgp` (null = «*», no ceiling) pay `pct`%, at least `minEgp`. */
export interface FeeTier {
  readonly upToEgp: number | null;
  readonly pct: number;
  readonly minEgp: number;
}

export type FeeTiersValidation =
  | { readonly ok: true }
  | { readonly ok: false; readonly row: number; readonly message: string };

/**
 * A tier set is only meaningful in order: ceilings strictly ascending, the open
 * «*» tier last (and only there), no duplicate ceilings, sane pct/min. Anything
 * else is rejected whole — silently sorting or dropping a row would charge a
 * commission the owner never agreed to. `row` is 1-based, for the Arabic error.
 */
export function validateFeeTiers(tiers: readonly FeeTier[]): FeeTiersValidation {
  let prevCeiling: number | null = null;
  for (let i = 0; i < tiers.length; i++) {
    const tier = tiers[i] as FeeTier;
    const row = i + 1;
    if (!Number.isFinite(tier.pct) || tier.pct < 0 || tier.pct > 20) {
      return { ok: false, row, message: `الشريحة رقم ${row}: العمولة ٪ لازم تكون رقم من 0 لـ 20` };
    }
    if (!Number.isFinite(tier.minEgp) || tier.minEgp < 0) {
      return { ok: false, row, message: `الشريحة رقم ${row}: أقل عمولة لازم تكون رقم صفر أو أكتر` };
    }
    if (tier.upToEgp === null) {
      if (i !== tiers.length - 1) {
        return {
          ok: false,
          row,
          message: `الشريحة رقم ${row}: «*» (لما فوق) لازم تكون آخر شريحة، مش في النص`,
        };
      }
    } else {
      if (!Number.isFinite(tier.upToEgp) || tier.upToEgp <= 0) {
        return { ok: false, row, message: `الشريحة رقم ${row}: حد المبلغ لازم يكون رقم أكبر من صفر أو *` };
      }
      if (prevCeiling !== null && tier.upToEgp === prevCeiling) {
        return { ok: false, row, message: `الشريحة رقم ${row}: حد المبلغ مكرر مع الشريحة اللي قبلها` };
      }
      if (prevCeiling !== null && tier.upToEgp < prevCeiling) {
        return {
          ok: false,
          row,
          message: `الشريحة رقم ${row}: حدود المبالغ لازم تطلع بالترتيب من الصغير للكبير`,
        };
      }
      prevCeiling = tier.upToEgp;
    }
  }
  return { ok: true };
}

/**
 * Parse `500:1:5,*:2:10`. An invalid set — a malformed row, out-of-order or
 * duplicate ceilings, «*» in the middle — is rejected WHOLE (`[]`, the single
 * pct/min rule), never silently repaired: a fee computed from a half-understood
 * tier set is a wrong commission. Empty/garbage = no tiers.
 */
export function parseFeeTiers(raw: string | null | undefined): FeeTier[] {
  if (!raw) return [];
  const tiers: FeeTier[] = [];
  for (const part of raw.split(',')) {
    if (part.trim() === '') continue;
    const bits = part.trim().split(':');
    if (bits.length !== 3) return [];
    const [upRaw, pctRaw, minRaw] = bits as [string, string, string];
    const pct = Number(pctRaw);
    const minEgp = Number(minRaw);
    if (pctRaw.trim() === '' || minRaw.trim() === '') return [];
    if (upRaw.trim() === '*') {
      tiers.push({ upToEgp: null, pct, minEgp });
    } else {
      if (upRaw.trim() === '') return [];
      tiers.push({ upToEgp: Number(upRaw), pct, minEgp });
    }
  }
  return validateFeeTiers(tiers).ok ? tiers : [];
}

export function formatFeeTiers(tiers: readonly FeeTier[]): string {
  return tiers
    .map((t) => `${t.upToEgp === null ? '*' : t.upToEgp}:${t.pct}:${t.minEgp}`)
    .join(',');
}

/** The tier an amount falls in: first ceiling it fits (boundary included), else the open/last tier. */
export function feeTierForAmount(amountMinor: number, tiers: readonly FeeTier[]): FeeTier | null {
  if (tiers.length === 0) return null;
  for (const tier of tiers) {
    if (tier.upToEgp === null || amountMinor <= tier.upToEgp * 100) return tier;
  }
  return tiers[tiers.length - 1] ?? null;
}

/** Auto commission with tiers when set; empty tiers keep the single pct/min rule. */
export function computeTieredFeeMinor(
  amountMinor: number,
  tiers: readonly FeeTier[],
  fallbackPct: number,
  fallbackMinMinor: number
): number {
  const tier = feeTierForAmount(amountMinor, tiers);
  if (!tier) return computeAutoWalletFeeMinor(amountMinor, fallbackPct, fallbackMinMinor);
  return computeAutoWalletFeeMinor(amountMinor, tier.pct, Math.round(tier.minEgp * 100));
}

/** Client-side log search: customer number, note, reference, or the amount/fee typed in EGP. */
export function filterWalletOps(ops: readonly WalletOp[], query: string): WalletOp[] {
  const q = query.trim().toLowerCase().replace(/[٠-٩]/g, (d) => String('٠١٢٣٤٥٦٧٨٩'.indexOf(d)));
  if (!q) return [...ops];
  const qDigits = q.replace(/\D/g, '');
  return ops.filter((op) => {
    const hay = [op.customerNumber ?? '', op.note ?? '', op.reference ?? '', op.serviceType ?? '']
      .join(' ')
      .toLowerCase();
    if (hay.includes(q)) return true;
    if (!qDigits) return false;
    const amountEgp = String(Math.abs(op.amountMinor) / 100);
    const feeEgp = String(op.feeMinor / 100);
    return (
      (op.customerNumber ?? '').replace(/\D/g, '').includes(qDigits) ||
      amountEgp === qDigits ||
      feeEgp === qDigits ||
      String(Math.abs(op.amountMinor)) === qDigits
    );
  });
}

/** Compute automatic wallet commission in minor units (`max(feeMinMinor, round(amountMinor * feePct / 100))`). */
export function computeAutoWalletFeeMinor(
  amountMinor: number,
  feePct: number,
  feeMinMinor: number
): number {
  if (amountMinor <= 0) return 0;
  const pct = Math.max(0, Math.min(20, feePct || 0));
  const minMinor = Math.max(0, Math.floor(feeMinMinor || 0));
  const pctFee = Math.round((amountMinor * pct) / 100);
  return Math.max(minMinor, pctFee);
}

/**
 * Parse the typed commission input according to the shop's `serviceFeeMode`.
 * - In `'manual'` mode, an empty string returns `null` (must be typed explicitly; `'0'` is valid).
 * - In `'auto'` mode, an empty string falls back to `autoDefaultMinor`.
 */
export function resolveServiceFeeMinor(
  rawInput: string,
  mode: ServiceFeeMode,
  autoDefaultMinor: number
): number | null {
  const trimmed = rawInput.trim();
  if (trimmed === '') {
    return mode === 'auto' ? Math.max(0, autoDefaultMinor) : null;
  }
  const parsed = parseMoney(trimmed);
  if (parsed === null || parsed < 0) {
    return null;
  }
  return parsed;
}

/** Compute wallet balance after a customer deposit or withdrawal (`deposit` subtracts, `withdraw` adds). */
export function walletBalanceAfterCustomerOp(
  currentBalanceMinor: number,
  kind: 'deposit' | 'withdraw',
  amountMinor: number
): number {
  const amt = Math.max(0, amountMinor);
  return kind === 'deposit' ? currentBalanceMinor - amt : currentBalanceMinor + amt;
}

/** Compute drawer cash movement for a customer deposit or withdrawal (`deposit` -> `+(amount + fee)`, `withdraw` -> `-(amount - fee)`). */
export function drawerCashDeltaForCustomerOp(
  kind: 'deposit' | 'withdraw',
  amountMinor: number,
  feeMinor: number
): number {
  const amt = Math.max(0, amountMinor);
  const fee = Math.max(0, feeMinor);
  return kind === 'deposit' ? amt + fee : -(amt - fee);
}

/** Classify a wallet's balance against its configured `minAlertMinor` and `maxLimitMinor`. */
export function computeWalletAlertState(
  balanceMinor: number,
  minAlertMinor: number,
  maxLimitMinor: number
): WalletAlertState {
  if (balanceMinor < 0) return 'neg';
  if (maxLimitMinor > 0 && balanceMinor > maxLimitMinor) return 'over';
  if (maxLimitMinor > 0 && balanceMinor >= Math.floor((maxLimitMinor * 9) / 10)) {
    return 'near';
  }
  if (minAlertMinor > 0 && balanceMinor < minAlertMinor) return 'low';
  return 'ok';
}

export function walletStateBadge(state: WalletAlertState): {
  readonly label: string;
  readonly cls: 'danger' | 'warn';
} | null {
  switch (state) {
    case 'neg':
      return { label: 'بالسالب', cls: 'danger' };
    case 'over':
      return { label: 'عدّت أقصى رصيد', cls: 'danger' };
    case 'near':
      return { label: 'قرّبت من أقصى رصيد', cls: 'warn' };
    case 'low':
      return { label: 'قربت تخلص', cls: 'warn' };
    default:
      return null;
  }
}

/** Signed wallet balance delta for displaying a row in `.wl-log`. */
export function opWalletDeltaMinor(
  op: WalletOp,
  selectedWalletId: string | null = null
): number | null {
  switch (op.kind) {
    case 'deposit':
    case 'unload':
      return -op.amountMinor;
    case 'withdraw':
    case 'topup':
      return op.amountMinor;
    case 'adjust':
      return op.amountMinor;
    case 'move':
      if (selectedWalletId && op.toWalletId === selectedWalletId) {
        return op.amountMinor;
      }
      if (selectedWalletId && op.walletId === selectedWalletId) {
        return -op.amountMinor;
      }
      return -op.amountMinor;
    default:
      return null;
  }
}

/** Compute millisecond boundaries (`todayFromMs`, `periodFromMs`, `periodToMs`) for a period key. */
/**
 * The running month, for the monthly ceiling (`0034`).
 *
 * A monthly limit is a figure of the month the provider bills on, not of the period
 * the screen happens to be showing — so this window never follows the period chips.
 *
 * The month is the **shop's** month, not the calendar's: it opens on the 1st at the
 * business hour (05:00 through `monthStart()`), exactly like the reports do. A window
 * that started at midnight would hand the previous month's last evening — a shift that
 * ends at 5 in the morning — to this month's allowance, and the meter would disagree
 * with the month totals one screen away.
 */
export function resolveWalletMonthBounds(now: Date = new Date()): {
  readonly fromMs: number;
  readonly toMs: number;
} {
  return {
    fromMs: monthStart(now).getTime(),
    toMs: now.getTime(),
  };
}

export function resolveWalletPeriodBounds(
  period: WalletPeriodKey,
  now: Date = new Date(),
  custom: { readonly fromIso: string; readonly toIso: string } | null = null
): {
  readonly todayFromMs: number;
  readonly periodFromMs: number;
  readonly periodToMs: number;
} {
  // Every window runs on the shop's business day (`ui.day_start`, default 05:00):
  // an op at 2 AM belongs to the day that is ending, exactly like the reports.
  const todayStart = dayStart(now);
  const todayFromMs = todayStart.getTime();
  const todayEndMs = dayEnd(now).getTime();
  const shiftDays = (base: Date, days: number): Date =>
    new Date(base.getFullYear(), base.getMonth(), base.getDate() + days, base.getHours());

  switch (period) {
    case 'yesterday': {
      const yStart = shiftDays(todayStart, -1);
      return { todayFromMs, periodFromMs: yStart.getTime(), periodToMs: todayFromMs - 1 };
    }
    case 'last7':
      return {
        todayFromMs,
        periodFromMs: shiftDays(todayStart, -6).getTime(),
        periodToMs: todayEndMs,
      };
    case 'month':
      return { todayFromMs, periodFromMs: monthStart(now).getTime(), periodToMs: todayEndMs };
    case 'lastMonth': {
      const thisMonth = monthStart(now);
      const prev = new Date(thisMonth.getFullYear(), thisMonth.getMonth() - 1, 1, thisMonth.getHours());
      return { todayFromMs, periodFromMs: prev.getTime(), periodToMs: thisMonth.getTime() - 1 };
    }
    case 'custom': {
      const from = custom ? parseIsoDay(custom.fromIso) : null;
      const to = custom ? parseIsoDay(custom.toIso) : null;
      if (from && to) {
        const [lo, hi] = from.getTime() <= to.getTime() ? [from, to] : [to, from];
        const hiStart = shopDayStart(hi);
        return {
          todayFromMs,
          periodFromMs: shopDayStart(lo).getTime(),
          periodToMs: dayEnd(new Date(hiStart.getTime() + 3_600_000)).getTime(),
        };
      }
      return { todayFromMs, periodFromMs: todayFromMs, periodToMs: todayEndMs };
    }
    default:
      return { todayFromMs, periodFromMs: todayFromMs, periodToMs: todayEndMs };
  }
}
