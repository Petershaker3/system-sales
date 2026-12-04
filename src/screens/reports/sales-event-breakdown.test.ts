import assert from 'node:assert/strict';
import test from 'node:test';
import type { SalesFinancialEventDetail } from '../../api/sales';
import { salesEventBreakdown } from './sales-event-breakdown.ts';

function row(input: Partial<SalesFinancialEventDetail> & Pick<SalesFinancialEventDetail, 'eventKind' | 'detailKind'>): SalesFinancialEventDetail {
  return {
    occurredAt: 1, eventReference: 'doc', originalReference: null, productName: null,
    quantity: null, amountMinor: null, costMinor: null, damagedCostMinor: null,
    returnCondition: null, paymentMethod: null, paymentAmountMinor: null,
    linkedProductName: null, productKind: null, ...input,
  };
}

test('groups signed phone and accessory amounts while leaving invoice adjustment visible', () => {
  const result = salesEventBreakdown([
    row({ eventKind: 'sale', detailKind: 'document', amountMinor: 15000 }),
    row({ eventKind: 'sale', detailKind: 'line', productKind: 'phone', amountMinor: 10000, costMinor: 7000 }),
    row({ eventKind: 'sale', detailKind: 'line', productKind: 'item', amountMinor: 4000, costMinor: 2000 }),
    row({ eventKind: 'return', detailKind: 'document', eventReference: 'ret', amountMinor: 3000 }),
    row({ eventKind: 'return', detailKind: 'line', eventReference: 'ret', productKind: 'item', amountMinor: 2000, costMinor: 1000, returnCondition: 'intact' }),
  ]);
  assert.deepEqual(result.categories.map(x => [x.productKind, x.netSalesMinor, x.netCostMinor, x.estimatedGrossProfitMinor]), [
    ['phone', 10000, 7000, 3000], ['item', 2000, 1000, 1000], ['unclassified', 0, 0, 0],
  ]);
  assert.equal(result.unallocatedAdjustmentMinor, 0);
});

test('damaged return does not credit cost back to inventory cost', () => {
  const result = salesEventBreakdown([
    row({ eventKind: 'sale', detailKind: 'line', productKind: 'item', amountMinor: 5000, costMinor: 3000 }),
    row({ eventKind: 'return', detailKind: 'line', eventReference: 'ret', productKind: 'item', amountMinor: 5000, costMinor: 0, returnCondition: 'damaged' }),
  ]);
  const item = result.categories.find(x => x.productKind === 'item')!;
  assert.equal(item.netSalesMinor, 0);
  assert.equal(item.netCostMinor, 3000);
  assert.equal(item.estimatedGrossProfitMinor, -3000);
});

test('a later cancellation reverses its own phone revenue and cost once', () => {
  const result = salesEventBreakdown([
    row({ eventKind: 'sale', detailKind: 'document', eventReference: 'sale-1', amountMinor: 12000 }),
    row({ eventKind: 'sale', detailKind: 'line', eventReference: 'sale-1', productKind: 'phone', amountMinor: 12000, costMinor: 9000 }),
    row({ eventKind: 'cancellation', detailKind: 'document', eventReference: 'cancel-1', amountMinor: 12000 }),
    row({ eventKind: 'cancellation', detailKind: 'line', eventReference: 'cancel-1', productKind: 'phone', amountMinor: 12000, costMinor: 9000 }),
  ]);
  const phone = result.categories.find(x => x.productKind === 'phone')!;
  assert.equal(phone.netSalesMinor, 0);
  assert.equal(phone.netCostMinor, 0);
  assert.equal(phone.estimatedGrossProfitMinor, 0);
  assert.equal(result.unallocatedAdjustmentMinor, 0);
});

test('keeps invoice-level discount separate and reverses it when cancelled', () => {
  const discountedSale = [
    row({ eventKind: 'sale', detailKind: 'document', eventReference: 's1', amountMinor: 11500 }),
    row({ eventKind: 'sale', detailKind: 'line', eventReference: 's1', productKind: 'phone', amountMinor: 10000, costMinor: 8000 }),
    row({ eventKind: 'sale', detailKind: 'line', eventReference: 's1', productKind: 'item', amountMinor: 2000, costMinor: 1000 }),
  ];
  const r1 = salesEventBreakdown(discountedSale);
  assert.equal(r1.unallocatedAdjustmentMinor, -500);
  assert.equal(r1.categories.find(x => x.productKind === 'phone')!.estimatedGrossProfitMinor, 2000);
  assert.equal(r1.categories.find(x => x.productKind === 'item')!.estimatedGrossProfitMinor, 1000);

  const r2 = salesEventBreakdown([
    ...discountedSale,
    row({ eventKind: 'cancellation', detailKind: 'document', eventReference: 'c1', amountMinor: 11500 }),
    row({ eventKind: 'cancellation', detailKind: 'line', eventReference: 'c1', productKind: 'phone', amountMinor: 10000, costMinor: 8000 }),
    row({ eventKind: 'cancellation', detailKind: 'line', eventReference: 'c1', productKind: 'item', amountMinor: 2000, costMinor: 1000 }),
  ]);
  assert.equal(r2.unallocatedAdjustmentMinor, 0);
  assert.deepEqual(r2.categories.map(x => [x.netSalesMinor, x.netCostMinor, x.estimatedGrossProfitMinor]), [
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
  ]);
});
