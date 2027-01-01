import assert from 'node:assert/strict';
import test from 'node:test';
import { recordedDayNet } from './report-availability.ts';

test('recorded net distinguishes a real zero from missing, invalid or unsafe amounts', () => {
  assert.equal(recordedDayNet([0, 95000, 25000, 0, 0]), 120000);
  assert.equal(recordedDayNet([0, 0, 0, 0, 0]), 0);
  assert.equal(recordedDayNet([100, null, 0]), null);
  assert.equal(recordedDayNet([100, Number.NaN]), null);
  assert.equal(recordedDayNet([Number.MAX_SAFE_INTEGER, 1]), null);
});
import { affectedHistoryInWindow, missingHistoryEvidenceInWindow, repairNetProfitBlockers, reportAvailability, reportAvailabilityIssues, reportDetailsAvailability, reportWindowHasReversals, salesEventProfit, type ReportAvailabilityInput } from './report-availability.ts';
const ok: ReportAvailabilityInput = { base: 'ready', auxiliary: 'ready', historyLength: 0, historyLimit: 5000, salesCostsAvailable: true, hasReturnsOrCancellations: false, repairHardwareProfit: 0, repairSoftwareProfit: 0 };
test('real zero values remain valid', () => assert.equal(reportAvailability(ok), 'ready'));
test('net profit blockers distinguish pending repair parts and unresolved refunds', () => {
  assert.deepEqual(repairNetProfitBlockers([
    { netProfitMinor: null, pendingPartsCount: 1, unresolvedRefundCount: 0 },
    { netProfitMinor: 0, pendingPartsCount: 0, unresolvedRefundCount: 0 },
  ]), {
    unavailableBuckets: 1,
    pendingPartsCount: 1,
    unresolvedRefundCount: 0,
  });
  assert.deepEqual(repairNetProfitBlockers([
    { netProfitMinor: null, unresolvedRefundCount: 2 },
  ]), {
    unavailableBuckets: 1,
    pendingPartsCount: 0,
    unresolvedRefundCount: 2,
  });
});
test('failed, missing and redacted data cannot be trusted as zero', () => {
  for (const changes of [{ base: 'failed' as const }, { auxiliary: 'failed' as const }, { salesCostsAvailable: false }, { repairHardwareProfit: null }, { repairSoftwareProfit: undefined }]) {
    assert.equal(reportAvailability({ ...ok, ...changes }), 'incomplete');
  }
});
test('an at-limit history may be truncated and is not a complete report', () => {
  assert.equal(reportAvailability({ ...ok, historyLength: 4999 }), 'ready');
  assert.equal(reportAvailability({ ...ok, historyLength: 5000 }), 'incomplete');
});
test('in-flight requests do not show stale results', () => {
  assert.equal(reportAvailability({ ...ok, base: 'loading' }), 'loading');
  assert.equal(reportAvailability({ ...ok, auxiliary: 'loading' }), 'loading');
});

test('a rejected source retains its identity and original error', async () => {
  const { reportSource, sourceErrorParts } = await import('./report-availability.ts');
  const reason = { code: 'LOCAL_STORAGE_UNAVAILABLE' };
  await assert.rejects(reportSource('المحافظ', Promise.reject(reason)), err => {
    assert.deepEqual(sourceErrorParts(err), { source: 'المحافظ', cause: reason });
    return true;
  });
});

test('dated return and cancellation totals warn without hiding available report details', () => {
  const input = { ...ok, hasReturnsOrCancellations: true };
  assert.equal(reportAvailability(input), 'incomplete');
  assert.equal(reportDetailsAvailability(input), 'ready');
  assert.deepEqual(reportAvailabilityIssues(input), ['sales_reversals']);
});

test('unrelated history does not block, but a changed sale in the report window does', () => {
  const window = { from: 100, to: 200 };
  const sale = { occurredAt: 201, isCancelled: true, alreadyRefundedMinor: 10, returnCount: 1 };
  assert.equal(affectedHistoryInWindow([sale], window), false);
  // A later cancellation can change the representation of an earlier sale.
  assert.equal(affectedHistoryInWindow([{ ...sale, occurredAt: 100 }], window), true);
  assert.equal(affectedHistoryInWindow([{ ...sale, occurredAt: 200 }], window), false);
  assert.equal(affectedHistoryInWindow([{ ...sale, returnCount: null }], window), false);
  assert.equal(missingHistoryEvidenceInWindow([{ ...sale, occurredAt: 100, returnCount: null }], window), true);
  assert.equal(reportDetailsAvailability({ ...ok, hasIncompleteHistoryEvidence: true }), 'incomplete');
});

test('return and cancellation events use actual half-open event times', async () => {
  const events = [{ at: 99, kind: 'return' }, { at: 200, kind: 'cancel' }];
  const load = async (from: number, to: number) => ({
    returnCount: events.filter(e => e.kind === 'return' && e.at >= from && e.at < to).length,
    cancellationCount: events.filter(e => e.kind === 'cancel' && e.at >= from && e.at < to).length,
  });
  assert.equal(await reportWindowHasReversals({ from: 100, to: 200 }, load), false);
  assert.equal(await reportWindowHasReversals({ from: 200, to: 300 }, load), true);
  assert.equal(await reportWindowHasReversals({ from: 0, to: 100 }, load), true);
});

test('missing event evidence stays unavailable, not zero', async () => {
  await assert.rejects(reportWindowHasReversals({ from: 1, to: 2 }, async () => { throw new Error('offline'); }));
  await assert.rejects(reportWindowHasReversals({ from: 1, to: 2 }, async () => ({ returnCount: NaN, cancellationCount: 0 })));
  assert.equal(reportAvailability({ ...ok, auxiliary: 'failed' }), 'incomplete');
  assert.equal(reportAvailability({ ...ok, historyLength: 5000 }), 'incomplete');
});

test('incomplete report lists each concrete blocker instead of a generic cause', () => {
  assert.deepEqual(reportAvailabilityIssues({ ...ok, hasReturnsOrCancellations: true }), ['sales_reversals']);
  assert.deepEqual(reportAvailabilityIssues({
    ...ok,
    base: 'failed',
    historyLength: 5000,
    salesCostsAvailable: false,
    hasReturnsOrCancellations: true,
    repairSoftwareProfit: null,
  }), ['base_failed', 'history_limit', 'sales_costs_missing', 'sales_reversals', 'repair_profit_missing']);
});

test('sales event gross profit reverses cancellation revenue and cost', () => {
  assert.deepEqual(salesEventProfit({
    saleTotalMinor: 22_714_500,
    saleCostMinor: 15_393_564,
    refundMinor: 0,
    intactCostMinor: 0,
    cancellationCount: 10,
    cancelledTotalMinor: 1_593_000,
    cancelledCostMinor: 122_520,
  }), { netSalesMinor: 21_121_500, grossProfitMinor: 5_850_456 });
});

test('only intact returns restore cost and invalid event totals stay unavailable', () => {
  assert.deepEqual(salesEventProfit({
    saleTotalMinor: 10_000,
    saleCostMinor: 6_000,
    refundMinor: 3_000,
    intactCostMinor: 1_200,
    cancellationCount: 0,
    cancelledTotalMinor: 0,
    cancelledCostMinor: 0,
  }), { netSalesMinor: 7_000, grossProfitMinor: 2_200 });
  assert.equal(salesEventProfit({
    saleTotalMinor: 10_000,
    saleCostMinor: 6_000,
    refundMinor: 3_000,
    intactCostMinor: 1_200,
    cancellationCount: 0,
    cancelledTotalMinor: 0,
    cancelledCostMinor: Number.MAX_SAFE_INTEGER + 1,
  }), null);
});

test('wallet commissions follow operation and void event dates', async () => {
  const { walletFeesInWindow } = await import('./report-availability.ts');
  const events = [
    { feeMinor: 500, createdAt: 100, voidedAt: 250 },
    { feeMinor: 300, createdAt: 150, voidedAt: null },
  ];
  assert.equal(walletFeesInWindow(events, 100, 200), 800);
  assert.equal(walletFeesInWindow(events, 200, 300), -500);
  assert.equal(walletFeesInWindow(events, 250, 300), -500);
  assert.equal(walletFeesInWindow([{ feeMinor: 400, createdAt: 100, voidedAt: 150 }], 100, 200), 0);
  assert.equal(walletFeesInWindow([{ feeMinor: 400, createdAt: 100, voidedAt: 200 }], 100, 200), 400);
  assert.equal(walletFeesInWindow([{ feeMinor: -1, createdAt: 100, voidedAt: null }], 100, 200), null);
  assert.equal(walletFeesInWindow(events, 200, 200), null);
});

test('sales event profit handles damaged returns, negative day net, and invalid counts', () => {
  // Damaged return refunds revenue without restoring cost to inventory
  assert.deepEqual(salesEventProfit({
    saleTotalMinor: 10_000,
    saleCostMinor: 6_000,
    refundMinor: 10_000,
    intactCostMinor: 0,
    cancellationCount: 0,
    cancelledTotalMinor: 0,
    cancelledCostMinor: 0,
  }), { netSalesMinor: 0, grossProfitMinor: -6_000 });

  // Return/cancellation on a day with zero new sales yields negative net sales
  assert.deepEqual(salesEventProfit({
    saleTotalMinor: 0,
    saleCostMinor: 0,
    refundMinor: 10_000,
    intactCostMinor: 6_000,
    cancellationCount: 0,
    cancelledTotalMinor: 0,
    cancelledCostMinor: 0,
  }), { netSalesMinor: -10_000, grossProfitMinor: -4_000 });

  assert.equal(salesEventProfit({
    saleTotalMinor: -1,
    saleCostMinor: 0,
    refundMinor: 0,
    intactCostMinor: 0,
    cancellationCount: 0,
    cancelledTotalMinor: 0,
    cancelledCostMinor: 0,
  }), null);
});

test('sales costs are judged inside the reported period, not all history', async () => {
  const { missingSalesCostsInWindow, salesCostsCompleteInWindow } = await import('./report-availability.ts');
  const month = { from: 1_000, to: 2_000 };
  const history = [
    // Earlier month, cost never recorded: not part of this month's profit.
    { occurredAt: 500, costTotalMinor: null, profitMinor: null },
    { occurredAt: 1_000, costTotalMinor: 4_000, profitMinor: 6_000 },
    { occurredAt: 1_999, costTotalMinor: 0, profitMinor: 0 },
    // Cancelled inside the period: excluded from the profit sum itself.
    { occurredAt: 1_500, isCancelled: true, costTotalMinor: null, profitMinor: null },
    // Next month has not happened for this report.
    { occurredAt: 2_000, costTotalMinor: null, profitMinor: null },
  ];
  assert.equal(missingSalesCostsInWindow(history, month), 0);
  assert.equal(salesCostsCompleteInWindow(history, month), true);
  // A missing cost inside the period still blocks, and only that sale counts.
  const withGap = [...history, { occurredAt: 1_200, costTotalMinor: null, profitMinor: 100 }];
  assert.equal(missingSalesCostsInWindow(withGap, month), 1);
  assert.equal(salesCostsCompleteInWindow(withGap, month), false);
  assert.equal(salesCostsCompleteInWindow(history, { from: 2_000, to: 2_000 }), false);
});

test('month net falls back to recorded repair profit and says so', async () => {
  const { periodNetProfit } = await import('./report-availability.ts');
  const base = { goodsProfitMinor: 100_000, walletFeesMinor: 2_000, expensesMinor: 30_000 };
  // Final nets present: no recorded label.
  assert.deepEqual(periodNetProfit({
    ...base,
    hardware: { netProfitMinor: 20_000, recordedProfitMinor: 19_000 },
    software: { netProfitMinor: 5_000, recordedProfitMinor: 5_000 },
  }), { totalProfitMinor: 127_000, netMinor: 97_000, goodsProfitMinor: 100_000, hardwareProfitMinor: 20_000, softwareProfitMinor: 5_000, walletFeesMinor: 2_000, expensesMinor: 30_000, recorded: false });
  // Pending parts keep the hardware net open: recorded profit stands in,
  // labelled, instead of the whole month net disappearing.
  assert.deepEqual(periodNetProfit({
    ...base,
    hardware: { netProfitMinor: null, recordedProfitMinor: 18_000 },
    software: { netProfitMinor: 5_000, recordedProfitMinor: 5_000 },
  }), { totalProfitMinor: 125_000, netMinor: 95_000, goodsProfitMinor: 100_000, hardwareProfitMinor: 18_000, softwareProfitMinor: 5_000, walletFeesMinor: 2_000, expensesMinor: 30_000, recorded: true });
  // A real recorded zero is a value, not a gap.
  assert.deepEqual(periodNetProfit({
    ...base,
    hardware: { netProfitMinor: null, recordedProfitMinor: 0 },
    software: { netProfitMinor: null, recordedProfitMinor: 0 },
  }), { totalProfitMinor: 102_000, netMinor: 72_000, goodsProfitMinor: 100_000, hardwareProfitMinor: 0, softwareProfitMinor: 0, walletFeesMinor: 2_000, expensesMinor: 30_000, recorded: true });
  // Neither final nor recorded: unavailable, never zero-filled.
  assert.equal(periodNetProfit({
    ...base,
    hardware: { netProfitMinor: null, recordedProfitMinor: null },
    software: { netProfitMinor: 5_000 },
  }), null);
  // Screenshot scale: goods profit 38,521 over 597 invoices, repair net
  // still open — the month net must still show, labelled recorded.
  assert.deepEqual(periodNetProfit({
    goodsProfitMinor: 3_852_100, walletFeesMinor: 45_000, expensesMinor: 620_000,
    hardware: { netProfitMinor: null, recordedProfitMinor: 210_000 },
    software: { netProfitMinor: null, recordedProfitMinor: 95_000 },
  }), { totalProfitMinor: 4_202_100, netMinor: 3_582_100, goodsProfitMinor: 3_852_100, hardwareProfitMinor: 210_000, softwareProfitMinor: 95_000, walletFeesMinor: 45_000, expensesMinor: 620_000, recorded: true });
  assert.equal(periodNetProfit({
    ...base, expensesMinor: null,
    hardware: { netProfitMinor: 1 }, software: { netProfitMinor: 1 },
  }), null);
  // A sale with no recorded cost (owner, 2026-12-31): the recorded goods
  // profit still shows in the net, labelled recorded («تكلفة ناقصة» is a
  // warning beside the number) — never hidden as unavailable.
  assert.deepEqual(periodNetProfit({
    ...base, goodsCostsComplete: false,
    hardware: { netProfitMinor: 20_000, recordedProfitMinor: 20_000 },
    software: { netProfitMinor: 5_000, recordedProfitMinor: 5_000 },
  }), { totalProfitMinor: 127_000, netMinor: 97_000, goodsProfitMinor: 100_000, hardwareProfitMinor: 20_000, softwareProfitMinor: 5_000, walletFeesMinor: 2_000, expensesMinor: 30_000, recorded: true });
  // Incomplete costs plus an open repair bucket: one recorded net.
  assert.deepEqual(periodNetProfit({
    ...base, goodsCostsComplete: false,
    hardware: { netProfitMinor: null, recordedProfitMinor: 18_000 },
    software: { netProfitMinor: 5_000, recordedProfitMinor: 5_000 },
  }), { totalProfitMinor: 125_000, netMinor: 95_000, goodsProfitMinor: 100_000, hardwareProfitMinor: 18_000, softwareProfitMinor: 5_000, walletFeesMinor: 2_000, expensesMinor: 30_000, recorded: true });
});


test('masked month aggregates reconcile only with other profit sections', async () => {
  const { periodNetProfit } = await import('./report-availability.ts');
  const result = periodNetProfit({
    goodsProfitMinor: 3_902_507,
    hardware: { netProfitMinor: 1_000_000 },
    software: { netProfitMinor: 500_000 },
    walletFeesMinor: 304_100,
    expensesMinor: 3_060_300,
  });
  assert.equal(result?.totalProfitMinor, 5_706_607);
  assert.equal(result?.netMinor, 2_646_307);
  assert.equal((result?.hardwareProfitMinor ?? 0) + (result?.softwareProfitMinor ?? 0) + (result?.walletFeesMinor ?? 0), 1_804_100);
});


test('total profit minus all recorded expenses is net, including a personal recorded expense', async () => {
  const { periodNetProfit } = await import('./report-availability.ts');
  const result = periodNetProfit({
    goodsProfitMinor: 60_000,
    hardware: { netProfitMinor: 20_000 },
    software: { netProfitMinor: 10_000 },
    walletFeesMinor: 10_000,
    // Includes a personal amount recorded as an expense; Peter's definition
    // deducts every recorded expense, personal or operational.
    expensesMinor: 130_000,
  });
  assert.equal(result?.totalProfitMinor, 100_000);
  assert.equal(result?.netMinor, -30_000);
});
