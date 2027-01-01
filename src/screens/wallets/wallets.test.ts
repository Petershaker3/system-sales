import assert from 'node:assert/strict';
import { test } from 'node:test';

import { setBusinessDayStartHour } from '../sales/analytics.ts';
import type { WalletOp } from '../../api/wallet.ts';
import {
  bindFrozenOpRequest,
  computeAutoWalletFeeMinor,
  computeTieredFeeMinor,
  feeTierForAmount,
  filterWalletOps,
  formatFeeTiers,
  parseFeeTiers,
  validateFeeTiers,
  walletOpSnapshot,
  walletOpSnapshotsEqual,
  walletReceiptFromServerOp,
  parseLastWalletDirection,
  readLastWalletDirection,
  rememberWalletDirection,
  resolveWalletPeriodBounds,
  computeWalletAlertState,
  drawerCashDeltaForCustomerOp,
  resolveServiceFeeMinor,
  resolveWalletMonthBounds,
  walletBalanceAfterCustomerOp,
  walletStateBadge,
} from './wallets.ts';

test('resolveServiceFeeMinor requires explicit typed fee in manual mode and accepts 0', () => {
  assert.equal(resolveServiceFeeMinor('', 'manual', 1_000), null);
  assert.equal(resolveServiceFeeMinor('   ', 'manual', 1_000), null);
  assert.equal(resolveServiceFeeMinor('0', 'manual', 1_000), 0);
  assert.equal(resolveServiceFeeMinor('15', 'manual', 1_000), 1_500);

  // In auto mode, empty input falls back to the computed default, while a typed value overrides it.
  assert.equal(resolveServiceFeeMinor('', 'auto', 1_000), 1_000);
  assert.equal(resolveServiceFeeMinor('0', 'auto', 1_000), 0);
  assert.equal(resolveServiceFeeMinor('20', 'auto', 1_000), 2_000);
});

test('computeAutoWalletFeeMinor applies percentage with minimum floor', () => {
  // 1,000 EGP at 1% = 10 EGP (1,000 minor) >= 5 EGP min (500 minor)
  assert.equal(computeAutoWalletFeeMinor(100_000, 1, 500), 1_000);
  // 200 EGP at 1% = 2 EGP (200 minor) < 5 EGP min -> 500 minor
  assert.equal(computeAutoWalletFeeMinor(20_000, 1, 500), 500);
  assert.equal(computeAutoWalletFeeMinor(0, 1, 500), 0);
});

test('deposit vs withdrawal direction for wallet balance and drawer cash', () => {
  // Deposit 1,000 EGP with 10 EGP fee from a 14,500 EGP wallet:
  // Wallet balance decreases by 1,000 EGP -> 13,500 EGP; drawer cash increases by 1,010 EGP.
  assert.equal(walletBalanceAfterCustomerOp(1_450_000, 'deposit', 100_000), 1_350_000);
  assert.equal(drawerCashDeltaForCustomerOp('deposit', 100_000, 1_000), 101_000);

  // Withdraw 500 EGP with 5 EGP fee into a 14,500 EGP wallet:
  // Wallet balance increases by 500 EGP -> 15,000 EGP; drawer cash decreases by 495 EGP.
  assert.equal(walletBalanceAfterCustomerOp(1_450_000, 'withdraw', 50_000), 1_500_000);
  assert.equal(drawerCashDeltaForCustomerOp('withdraw', 50_000, 500), -49_500);
});

test('computeWalletAlertState classifies ok, low, near, over, and neg', () => {
  assert.equal(computeWalletAlertState(1_000_000, 300_000, 9_000_000), 'ok');
  assert.equal(computeWalletAlertState(200_000, 300_000, 9_000_000), 'low');
  assert.equal(computeWalletAlertState(8_200_000, 300_000, 9_000_000), 'near');
  assert.equal(computeWalletAlertState(9_500_000, 300_000, 9_000_000), 'over');
  assert.equal(computeWalletAlertState(-100, 300_000, 9_000_000), 'neg');
  assert.equal(walletStateBadge('low')?.label, 'قربت تخلص');
});

test('the monthly meter runs on the shop month, which opens at 05:00 on the 1st', () => {
  // The owner's «بداية اليوم» choice is applied on boot; a unit test sets it itself
  // (the module default stays midnight so a calculation that never read it does not
  // invent a shift).
  setBusinessDayStartHour(5);
  try {
    assertMonthOpensAtFive();
  } finally {
    setBusinessDayStartHour(0);
  }
});

function assertMonthOpensAtFive(): void {
  // 5 November, mid-afternoon: the month opened on 1 November at 05:00.
  const now = new Date(2026, 10, 5, 14, 30);
  const { fromMs, toMs } = resolveWalletMonthBounds(now);
  assert.equal(fromMs, new Date(2026, 10, 1, 5, 0, 0, 0).getTime());
  assert.equal(toMs, now.getTime());

  // 3 AM on 1 November is still the night of 31 October in this shop, so the running
  // month is October: a wallet that spent its allowance last night has not got a
  // fresh one at midnight.
  const lateNight = new Date(2026, 10, 1, 3, 0);
  assert.equal(
    resolveWalletMonthBounds(lateNight).fromMs,
    new Date(2026, 9, 1, 5, 0, 0, 0).getTime(),
  );
}

test('last-used wallet direction is one default for every door', () => {
  assert.equal(parseLastWalletDirection('deposit'), 'deposit');
  assert.equal(parseLastWalletDirection('withdraw'), 'withdraw');
  assert.equal(parseLastWalletDirection(null), 'withdraw');
  assert.equal(parseLastWalletDirection('garbage'), 'withdraw');
  const store = new Map<string, string>();
  const storage = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => void store.set(k, v),
  };
  assert.equal(readLastWalletDirection(storage), 'withdraw');
  rememberWalletDirection('deposit', storage);
  assert.equal(readLastWalletDirection(storage), 'deposit');
  assert.equal(store.get('wallet-last-direction'), 'deposit');
});

test('fee tiers: empty keeps single rule, boundary 500, above, min floor', () => {
  assert.deepEqual(parseFeeTiers(''), []);
  assert.deepEqual(parseFeeTiers('nonsense'), []);
  const tiers = parseFeeTiers('500:1:5,*:2:10');
  assert.equal(formatFeeTiers(tiers), '500:1:5,*:2:10');
  // Empty tiers = single 1% / min 5 EGP.
  assert.equal(computeTieredFeeMinor(100_000, [], 1, 500), 1_000);
  // 200 EGP in first tier: 1% = 2 < min 5 -> 500 minor.
  assert.equal(computeTieredFeeMinor(20_000, tiers, 9, 9_900), 500);
  // Boundary: exactly 500 EGP stays in the first tier (1% = 5 EGP).
  assert.equal(feeTierForAmount(50_000, tiers)?.pct, 1);
  assert.equal(computeTieredFeeMinor(50_000, tiers, 9, 9_900), 500);
  // One piastre above the ceiling falls in the next tier.
  assert.equal(feeTierForAmount(50_001, tiers)?.pct, 2);
  // Above 500: open tier 2%, min 10 EGP. 501 EGP -> 10.02 EGP.
  assert.equal(feeTierForAmount(50_100, tiers)?.pct, 2);
  assert.equal(computeTieredFeeMinor(50_100, tiers, 9, 9_900), 1_002);
  assert.equal(computeTieredFeeMinor(100_000, tiers, 9, 9_900), 2_000);
});

function fakeOp(patch: Partial<WalletOp>): WalletOp {
  return {
    id: 'x', walletId: 'vf', toWalletId: null, kind: 'deposit', via: null,
    serviceType: null, reference: null, amountMinor: 100_000, feeMinor: 1_000,
    drawerDeltaMinor: 0, note: null, customerNumber: null, requestId: null, createdBy: 'u',
    createdAt: 0, voidedBy: null, voidedAt: null, voidReason: null, ...patch,
  };
}

test('validateFeeTiers: ascending ceilings, * only last, no duplicates, sane pct/min', () => {
  assert.deepEqual(validateFeeTiers([]), { ok: true });
  assert.equal(validateFeeTiers(parseFeeTiers('500:1:5,1000:1.5:7,*:2:10')).ok, true);
  const outOfOrder = validateFeeTiers([
    { upToEgp: 1000, pct: 1, minEgp: 5 },
    { upToEgp: 500, pct: 2, minEgp: 10 },
  ]);
  assert.equal(outOfOrder.ok, false);
  if (!outOfOrder.ok) {
    assert.equal(outOfOrder.row, 2);
    assert.match(outOfOrder.message, /الشريحة رقم 2/);
  }
  const starMiddle = validateFeeTiers([
    { upToEgp: null, pct: 1, minEgp: 5 },
    { upToEgp: 500, pct: 2, minEgp: 10 },
  ]);
  assert.equal(starMiddle.ok, false);
  if (!starMiddle.ok) assert.equal(starMiddle.row, 1);
  const duplicate = validateFeeTiers([
    { upToEgp: 500, pct: 1, minEgp: 5 },
    { upToEgp: 500, pct: 2, minEgp: 10 },
  ]);
  assert.equal(duplicate.ok, false);
  if (!duplicate.ok) assert.match(duplicate.message, /مكرر/);
  assert.equal(validateFeeTiers([{ upToEgp: 500, pct: 21, minEgp: 5 }]).ok, false);
  assert.equal(validateFeeTiers([{ upToEgp: 500, pct: Number.NaN, minEgp: 5 }]).ok, false);
  assert.equal(validateFeeTiers([{ upToEgp: 500, pct: 1, minEgp: -1 }]).ok, false);
  assert.equal(validateFeeTiers([{ upToEgp: 0, pct: 1, minEgp: 5 }]).ok, false);
});

test('parseFeeTiers rejects an invalid set whole instead of repairing it', () => {
  // Out of order, * in the middle, duplicate ceilings, a malformed row, an
  // out-of-range pct: all fall back to the single rule, never a sorted subset.
  assert.deepEqual(parseFeeTiers('1000:1:5,500:2:10'), []);
  assert.deepEqual(parseFeeTiers('*:1:5,500:2:10'), []);
  assert.deepEqual(parseFeeTiers('500:1:5,500:2:10'), []);
  assert.deepEqual(parseFeeTiers('500:1:5,garbage,*:2:10'), []);
  assert.deepEqual(parseFeeTiers('500:99:5,*:2:10'), []);
  assert.deepEqual(parseFeeTiers('500::5'), []);
});

test('frozen request: unchanged retry reuses id + snapshot, any change mints a new id', () => {
  let seq = 0;
  const makeId = () => `id-${++seq}`;
  const snap = walletOpSnapshot({
    walletId: 'vf', kind: 'deposit', amountMinor: 100_000, feeMinor: 1_000,
    customerNumber: '01001234567', note: null,
  });
  const first = bindFrozenOpRequest(null, snap, makeId);
  assert.equal(first.reused, false);
  assert.equal(first.changed, false);
  // Retry with an equal (but distinct) snapshot: same id, same frozen payload.
  const retry = bindFrozenOpRequest(first.request, walletOpSnapshot({ ...snap }), makeId);
  assert.equal(retry.reused, true);
  assert.equal(retry.changed, false);
  assert.equal(retry.request.requestId, first.request.requestId);
  assert.equal(retry.request.snapshot, first.request.snapshot);
  // Changing amount / wallet / kind / fee / customer after a failure: new id.
  for (const patch of [
    { amountMinor: 200_000 },
    { walletId: 'et' },
    { kind: 'withdraw' },
    { feeMinor: 2_000 },
    { customerNumber: '01007654321' },
    { note: 'اتغيّرت' },
  ]) {
    const changed = bindFrozenOpRequest(
      first.request,
      walletOpSnapshot({ ...snap, ...patch }),
      makeId
    );
    assert.equal(changed.reused, false, JSON.stringify(patch));
    assert.equal(changed.changed, true, JSON.stringify(patch));
    assert.notEqual(changed.request.requestId, first.request.requestId);
  }
  assert.equal(walletOpSnapshotsEqual(snap, walletOpSnapshot({ ...snap })), true);
  assert.equal(
    walletOpSnapshotsEqual(snap, walletOpSnapshot({ ...snap, amountMinor: 1 })),
    false
  );
});

test('receipt is built from the server op, not the current form', () => {
  // The saved op (recovered on retry) differs from whatever the form now shows.
  const serverOp = fakeOp({
    walletId: 'et', kind: 'withdraw', amountMinor: 70_000, feeMinor: 700,
    customerNumber: '01001234567', createdAt: new Date(2026, 10, 5, 14, 30).getTime(),
  });
  const receipt = walletReceiptFromServerOp(serverOp, 'اتصالات كاش', 'محل النور');
  assert.equal(receipt?.number, '01001234567');
  assert.match(receipt?.text ?? '', /سحب محفظة اتصالات كاش: ج\.م 700/);
  assert.match(receipt?.text ?? '', /العمولة: ج\.م 7/);
  assert.equal(
    walletReceiptFromServerOp(fakeOp({ customerNumber: null }), 'فودافون كاش', 'محل'),
    null
  );
});

test('filterWalletOps searches number, amount, note, reference', () => {
  const ops = [
    fakeOp({ id: 'a', customerNumber: '01001234567', amountMinor: 50_000, note: 'تحويل' }),
    fakeOp({ id: 'b', customerNumber: null, amountMinor: 100_000, reference: 'ACC-9' }),
  ];
  assert.deepEqual(filterWalletOps(ops, '0100123').map((o) => o.id), ['a']);
  assert.deepEqual(filterWalletOps(ops, '1000').map((o) => o.id), ['b']);
  assert.deepEqual(filterWalletOps(ops, 'ACC-9').map((o) => o.id), ['b']);
  assert.deepEqual(filterWalletOps(ops, '').length, 2);
});

test('period bounds run on the business day, incl. after midnight before day-start', () => {
  setBusinessDayStartHour(5);
  try {
    // 2 AM on 6 Nov is still 5 Nov's business day (opens 05:00).
    const late = new Date(2026, 10, 6, 2, 0);
    const today = resolveWalletPeriodBounds('today', late);
    assert.equal(today.todayFromMs, new Date(2026, 10, 5, 5).getTime());
    assert.equal(today.periodFromMs, today.todayFromMs);
    assert.equal(today.periodToMs, new Date(2026, 10, 6, 5).getTime() - 1);
    const yesterday = resolveWalletPeriodBounds('yesterday', late);
    assert.equal(yesterday.periodFromMs, new Date(2026, 10, 4, 5).getTime());
    assert.equal(yesterday.periodToMs, today.todayFromMs - 1);
    const last7 = resolveWalletPeriodBounds('last7', late);
    assert.equal(last7.periodFromMs, new Date(2026, 9, 30, 5).getTime());
    assert.equal(last7.periodToMs, today.periodToMs);
    const month = resolveWalletPeriodBounds('month', late);
    assert.equal(month.periodFromMs, new Date(2026, 10, 1, 5).getTime());
    const lastMonth = resolveWalletPeriodBounds('lastMonth', late);
    assert.equal(lastMonth.periodFromMs, new Date(2026, 9, 1, 5).getTime());
    assert.equal(lastMonth.periodToMs, new Date(2026, 10, 1, 5).getTime() - 1);
    const custom = resolveWalletPeriodBounds('custom', late, {
      fromIso: '2026-11-02',
      toIso: '2026-11-03',
    });
    assert.equal(custom.periodFromMs, new Date(2026, 10, 2, 5).getTime());
    assert.equal(custom.periodToMs, new Date(2026, 10, 4, 5).getTime() - 1);
  } finally {
    setBusinessDayStartHour(0);
  }
});
