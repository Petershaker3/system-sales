import type { SalesFinancialEventDetail } from '../../api/sales';

export interface SalesEventCategoryTotal {
  readonly productKind: 'phone' | 'item' | 'unclassified';
  readonly label: string;
  readonly netSalesMinor: number;
  readonly netCostMinor: number;
  readonly estimatedGrossProfitMinor: number;
}

export interface SalesEventBreakdown {
  readonly categories: readonly SalesEventCategoryTotal[];
  /** Document-level discounts, surcharges, or other differences not allocated to lines. */
  readonly unallocatedAdjustmentMinor: number;
}

/**
 * Build category totals only from line events. Document rows supply the
 * authoritative total; any difference stays visible as an unallocated invoice
 * adjustment instead of being guessed onto a phone or an accessory.
 */
export function salesEventBreakdown(rows: readonly SalesFinancialEventDetail[]): SalesEventBreakdown {
  const kinds = ['phone', 'item', 'unclassified'] as const;
  const totals = new Map<
    typeof kinds[number],
    { netSalesMinor: number; netCostMinor: number }
  >(kinds.map(kind => [kind, { netSalesMinor: 0, netCostMinor: 0 }]));
  const signedDocumentTotals = new Map<string, number>();
  const signedLineTotals = new Map<string, number>();

  for (const row of rows) {
    const direction = row.eventKind === 'sale' ? 1 : -1;
    if (row.detailKind === 'document') {
      const key = `${row.eventKind}:${row.eventReference ?? ''}`;
      signedDocumentTotals.set(key, (signedDocumentTotals.get(key) ?? 0) + direction * (row.amountMinor ?? 0));
    } else if (row.detailKind === 'line') {
      const kind = row.productKind ?? 'unclassified';
      const current = totals.get(kind)!;
      const signedAmount = direction * (row.amountMinor ?? 0);
      // For a damaged return the cost remains charged. The API reports zero
      // cost reversal for that line, so subtracting the signed value is safe.
      const signedCost = direction * (row.costMinor ?? 0);
      totals.set(kind, {
        netSalesMinor: current.netSalesMinor + signedAmount,
        netCostMinor: current.netCostMinor + signedCost,
      });
      const key = `${row.eventKind}:${row.eventReference ?? ''}`;
      signedLineTotals.set(key, (signedLineTotals.get(key) ?? 0) + signedAmount);
    }
  }

  let unallocatedAdjustmentMinor = 0;
  for (const [key, amount] of signedDocumentTotals) {
    unallocatedAdjustmentMinor += amount - (signedLineTotals.get(key) ?? 0);
  }

  const labels = { phone: 'مبيعات الهواتف', item: 'مبيعات الإكسسوارات', unclassified: 'أصناف غير مصنفة' };
  return {
    categories: kinds.map(productKind => {
      const value = totals.get(productKind)!;
      return {
        productKind,
        label: labels[productKind],
        netSalesMinor: value.netSalesMinor,
        netCostMinor: value.netCostMinor,
        estimatedGrossProfitMinor: value.netSalesMinor - value.netCostMinor,
      };
    }),
    unallocatedAdjustmentMinor,
  };
}
