// Report totals must not masquerade as complete when a source failed or a
// bounded sales result may have omitted rows. `null` costs are unavailable,
// not zero. This guard does not establish that accounting formulas are correct.
export type SourceState = 'loading' | 'ready' | 'failed';

export function recordedDayNet(values: readonly (number | null | undefined)[]): number | null {
  if (values.some(value => value == null || !Number.isSafeInteger(value))) return null;
  const total = values.reduce<number>((sum, value) => sum + (value as number), 0);
  return Number.isSafeInteger(total) ? total : null;
}

/** A half-open window covering every period used by a displayed report. */
export interface ReportWindow { readonly from: number; readonly to: number }

export interface SalesCostEvidence {
  readonly occurredAt: number;
  readonly isCancelled?: boolean;
  readonly costTotalMinor?: number | null;
  readonly profitMinor?: number | null;
}

/**
 * Sales costs are judged inside the reported period only. A sale from an
 * earlier month whose cost was never recorded does not make this month's
 * profit unavailable — it was never part of this month's sum. Cancelled
 * sales are excluded for the same reason the profit sums exclude them.
 */
export function missingSalesCostsInWindow(
  history: readonly SalesCostEvidence[],
  window: ReportWindow,
): number {
  if (!Number.isSafeInteger(window.from) || !Number.isSafeInteger(window.to) || window.from >= window.to) {
    return history.length;
  }
  return history.filter(sale =>
    !sale.isCancelled &&
    sale.occurredAt >= window.from && sale.occurredAt < window.to &&
    (sale.costTotalMinor == null || sale.profitMinor == null),
  ).length;
}

export function salesCostsCompleteInWindow(
  history: readonly SalesCostEvidence[],
  window: ReportWindow,
): boolean {
  return Number.isSafeInteger(window.from) && Number.isSafeInteger(window.to) &&
    window.from < window.to && missingSalesCostsInWindow(history, window) === 0;
}

export interface RepairProfitBucket {
  readonly netProfitMinor: number | null;
  readonly recordedProfitMinor?: number | null;
}

export interface PeriodNetProfit {
  /** المكسب الكلي: مكسب كل الأقسام قبل المصاريف. */
  readonly totalProfitMinor: number;
  /** صافي المكسب: المكسب الكلي ناقص كل المصاريف المسجلة. */
  readonly netMinor: number;
  readonly goodsProfitMinor: number;
  readonly hardwareProfitMinor: number;
  readonly softwareProfitMinor: number;
  readonly walletFeesMinor: number;
  readonly expensesMinor: number;
  /** True when a repair bucket fell back to its recorded profit. */
  readonly recorded: boolean;
}

/**
 * A period's net the way the day already shows it: when a repair bucket's
 * final net is still open (pending parts or an unresolved refund), the
 * recorded profit stands in and the result is labelled «حسب المسجل»
 * instead of vanishing. The same for goods: a sale whose cost was never
 * recorded contributes its recorded profit (the aggregator sums what is
 * recorded) and flags the result recorded — «تكلفة ناقصة» is a warning
 * beside the number, never a reason to hide it (owner, 2026-12-31).
 * A bucket with neither value keeps the net unavailable — a source that
 * never loaded is not read as zero.
 */
export function periodNetProfit(input: {
  readonly goodsProfitMinor: number | null | undefined;
  readonly hardware: RepairProfitBucket | null | undefined;
  readonly software: RepairProfitBucket | null | undefined;
  readonly walletFeesMinor: number | null | undefined;
  readonly expensesMinor: number | null | undefined;
  /** False when a sale in the period has no recorded cost. */
  readonly goodsCostsComplete?: boolean;
}): PeriodNetProfit | null {
  const hardware = input.hardware?.netProfitMinor ?? input.hardware?.recordedProfitMinor;
  const software = input.software?.netProfitMinor ?? input.software?.recordedProfitMinor;
  if (input.expensesMinor == null) return null;
  const totalProfitMinor = recordedDayNet([
    input.goodsProfitMinor,
    hardware,
    software,
    input.walletFeesMinor,
  ]);
  if (totalProfitMinor === null) return null;
  const netMinor = recordedDayNet([totalProfitMinor, -input.expensesMinor]);
  if (netMinor === null) return null;
  return {
    totalProfitMinor,
    netMinor,
    goodsProfitMinor: input.goodsProfitMinor as number,
    hardwareProfitMinor: hardware as number,
    softwareProfitMinor: software as number,
    walletFeesMinor: input.walletFeesMinor as number,
    expensesMinor: input.expensesMinor,
    recorded:
      input.goodsCostsComplete === false ||
      (input.hardware?.netProfitMinor == null && input.hardware?.recordedProfitMinor != null) ||
      (input.software?.netProfitMinor == null && input.software?.recordedProfitMinor != null),
  };
}

export interface SalesEventTotals {
  readonly saleTotalMinor: number;
  readonly saleCostMinor: number;
  readonly refundMinor: number;
  readonly intactCostMinor: number;
  readonly cancellationCount: number;
  readonly cancelledTotalMinor: number;
  readonly cancelledCostMinor: number;
}

export interface SalesEventProfit {
  readonly netSalesMinor: number;
  readonly grossProfitMinor: number;
}

/**
 * Estimate merchandise gross profit by event date. A verified cancellation
 * reverses both its revenue and its recorded cost; an intact return restores
 * cost, while a damaged return leaves that cost in cost of goods sold.
 * This is not reconciled net profit and does not verify that stock was counted.
 */
export function salesEventProfit(events: SalesEventTotals): SalesEventProfit | null {
  const values = [
    events.saleTotalMinor,
    events.saleCostMinor,
    events.refundMinor,
    events.intactCostMinor,
    events.cancellationCount,
    events.cancelledTotalMinor,
    events.cancelledCostMinor,
  ];
  if (values.some(value => !Number.isSafeInteger(value) || value < 0)) return null;

  const netSalesMinor = events.saleTotalMinor - events.refundMinor - events.cancelledTotalMinor;
  const grossProfitMinor = netSalesMinor - events.saleCostMinor + events.intactCostMinor + events.cancelledCostMinor;
  if (!Number.isSafeInteger(netSalesMinor) || !Number.isSafeInteger(grossProfitMinor)) return null;
  return { netSalesMinor, grossProfitMinor };
}

export interface WalletFeeEvent {
  readonly feeMinor: number;
  readonly createdAt: number;
  readonly voidedAt: number | null;
}

/** Attribute wallet commissions to the day each operation or void was recorded. */
export function walletFeesInWindow(events: readonly WalletFeeEvent[], from: number, to: number): number | null {
  if (!Number.isSafeInteger(from) || !Number.isSafeInteger(to) || from >= to) return null;
  let total = 0;
  for (const event of events) {
    if (!Number.isSafeInteger(event.feeMinor) || event.feeMinor < 0 ||
        !Number.isSafeInteger(event.createdAt) ||
        (event.voidedAt !== null && !Number.isSafeInteger(event.voidedAt))) return null;
    if (event.createdAt >= from && event.createdAt < to) total += event.feeMinor;
    if (event.voidedAt !== null && event.voidedAt >= from && event.voidedAt < to) total -= event.feeMinor;
    if (!Number.isSafeInteger(total)) return null;
  }
  return total;
}

export interface ReportHistoryEvidence {
  readonly occurredAt: number;
  readonly isCancelled: boolean;
  readonly alreadyRefundedMinor: number;
  readonly returnCount?: number | null | undefined;
}

/** A later reversal can change the legacy representation of an earlier sale. */
export function affectedHistoryInWindow(history: readonly ReportHistoryEvidence[], window: ReportWindow): boolean {
  return history.some(s => s.returnCount != null && s.occurredAt >= window.from && s.occurredAt < window.to &&
      (s.isCancelled || s.alreadyRefundedMinor > 0 || s.returnCount > 0));
}

export function missingHistoryEvidenceInWindow(history: readonly ReportHistoryEvidence[], window: ReportWindow): boolean {
  return history.some(s => s.occurredAt >= window.from && s.occurredAt < window.to && s.returnCount == null);
}

/** Event totals cover actual event times, even when the original sale is outside the window. */
export async function reportWindowHasReversals(
  window: ReportWindow,
  load: (from: number, to: number) => Promise<{ readonly returnCount: number; readonly cancellationCount: number }>,
): Promise<boolean> {
  const events = await load(window.from, window.to);
  if (!Number.isSafeInteger(events.returnCount) || events.returnCount < 0 ||
      !Number.isSafeInteger(events.cancellationCount) || events.cancellationCount < 0) {
    throw new Error('SALES_REPORT_UNSAFE_OR_MISSING_DATA');
  }
  return events.returnCount > 0 || events.cancellationCount > 0;
}
export interface ReportAvailabilityInput {
  base: SourceState;
  auxiliary: SourceState;
  historyLength: number;
  historyLimit: number;
  salesCostsAvailable: boolean;
  hasReturnsOrCancellations: boolean;
  hasIncompleteHistoryEvidence?: boolean;
  repairHardwareProfit: number | null | undefined;
  repairSoftwareProfit: number | null | undefined;
}

export type ReportAvailabilityIssue =
  | 'base_failed'
  | 'auxiliary_failed'
  | 'history_limit'
  | 'sales_costs_missing'
  | 'sales_reversals'
  | 'sales_history_evidence_missing'
  | 'repair_profit_missing';

/** Return every concrete reason the legacy report cannot be trusted. */
export function reportAvailabilityIssues(input: ReportAvailabilityInput): readonly ReportAvailabilityIssue[] {
  const issues: ReportAvailabilityIssue[] = [];
  if (input.base === 'failed') issues.push('base_failed');
  if (input.auxiliary === 'failed') issues.push('auxiliary_failed');
  if (input.historyLength >= input.historyLimit) issues.push('history_limit');
  if (!input.salesCostsAvailable) issues.push('sales_costs_missing');
  if (input.hasReturnsOrCancellations) issues.push('sales_reversals');
  if (input.hasIncompleteHistoryEvidence) issues.push('sales_history_evidence_missing');
  if (input.repairHardwareProfit == null || input.repairSoftwareProfit == null) {
    issues.push('repair_profit_missing');
  }
  return issues;
}

export function reportAvailability(input: ReportAvailabilityInput): 'loading' | 'incomplete' | 'ready' {
  if (input.base === 'loading' || input.auxiliary === 'loading') return 'loading';
  if (reportAvailabilityIssues(input).length > 0) return 'incomplete';
  return 'ready';
}

/** Allow source-backed detail to remain visible when only net legacy totals are unsafe. */
export function reportDetailsAvailability(input: ReportAvailabilityInput): 'loading' | 'incomplete' | 'ready' {
  if (input.base === 'loading' || input.auxiliary === 'loading') return 'loading';
  if (reportAvailabilityIssues(input).some(issue => issue !== 'sales_reversals')) return 'incomplete';
  return 'ready';
}

export interface RepairNetProfitBucketStatus {
  readonly netProfitMinor: number | null;
  readonly pendingPartsCount?: number;
  readonly unresolvedRefundCount: number;
}

export interface RepairNetProfitBlockers {
  readonly unavailableBuckets: number;
  readonly pendingPartsCount: number;
  readonly unresolvedRefundCount: number;
}

/** Explain which repair buckets prevent a whole shop net total from being final. */
export function repairNetProfitBlockers(
  buckets: readonly RepairNetProfitBucketStatus[],
): RepairNetProfitBlockers {
  return {
    unavailableBuckets: buckets.filter(bucket => bucket.netProfitMinor === null).length,
    pendingPartsCount: buckets.reduce((total, bucket) => total + (bucket.pendingPartsCount ?? 0), 0),
    unresolvedRefundCount: buckets.reduce((total, bucket) => total + bucket.unresolvedRefundCount, 0),
  };
}

export interface ReportSourceError { readonly source: string; readonly cause: unknown }
export async function reportSource<T>(source: string, request: Promise<T>): Promise<T> {
  try { return await request; } catch (cause) { throw { source, cause } satisfies ReportSourceError; }
}
export function sourceErrorParts(error: unknown): ReportSourceError {
  if (typeof error === 'object' && error !== null && 'source' in error && typeof error.source === 'string' && 'cause' in error) {
    return { source: error.source, cause: error.cause };
  }
  return { source: 'التقرير', cause: error };
}
