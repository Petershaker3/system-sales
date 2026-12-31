import assert from 'node:assert/strict';
import test from 'node:test';

import type { ReturnableSaleInspection, ReturnableSaleLine } from '../../api/sales.ts';
import {
  allocateDefaultRefundPayments,
  computeExchangeDifference,
  computePartialLineReturn,
  computeReturnSummaryPreview,
} from './returns.ts';

function makeLine(overrides: Partial<ReturnableSaleLine> = {}): ReturnableSaleLine {
  return {
    lineId: 'l-1',
    lineNo: 1,
    productId: 'p-1',
    productName: 'Anker Cable',
    disposition: 'quantity',
    quantity: 3,
    alreadyReturnedQty: 0,
    remainingQty: 3,
    unitSellingPriceMinor: 10_000,
    discountMinor: 1_000,
    lineTotalMinor: 29_000,
    unitCostMinor: 6_000,
    lineCostMinor: 18_000,
    warrantyStart: null,
    warrantyEnd: null,
    unitId: null,
    imei: null,
    ...overrides,
  };
}

test('computePartialLineReturn pro-rates partial return and preserves exact remainder on final return', () => {
  const line = makeLine();
  const r1 = computePartialLineReturn(line, 1, 'intact');
  assert.ok(r1);
  assert.equal(r1.quantity, 1);
  assert.equal(r1.discountMinor, 333);
  assert.equal(r1.lineTotalMinor, 9_667);
  assert.equal(r1.lineCostMinor, 6_000);

  const afterFirst = makeLine({
    alreadyReturnedQty: 1,
    remainingQty: 2,
  });
  const r2 = computePartialLineReturn(afterFirst, 2, 'damaged');
  assert.ok(r2);
  assert.equal(r1.discountMinor + r2.discountMinor, 1_000);
  assert.equal(r1.lineTotalMinor + r2.lineTotalMinor, 29_000);
  assert.equal(r1.lineCostMinor + r2.lineCostMinor, 18_000);
  assert.equal(r2.condition, 'damaged');
});

test('computeReturnSummaryPreview separates intact and damaged quantities and costs', () => {
  const l1 = makeLine({ lineId: 'l-1', quantity: 2, remainingQty: 2, discountMinor: 0, lineTotalMinor: 20_000, lineCostMinor: 12_000 });
  const l2 = makeLine({ lineId: 'l-2', quantity: 1, remainingQty: 1, unitSellingPriceMinor: 35_000, discountMinor: 0, lineTotalMinor: 35_000, lineCostMinor: 22_000 });
  const inspection: ReturnableSaleInspection = {
    saleId: 's-1',
    reference: '20261018-0001',
    occurredAt: 1_000,
    soldBy: 'u-1',
    customerId: null,
    customerName: null,
    customerPhone: null,
    totalMinor: 50_000, // 5,000 invoice discount off 55,000
    discountMinor: 5_000,
    alreadyRefundedMinor: 0,
    remainingRefundableMinor: 50_000,
    isCancelled: false,
    lines: [l1, l2],
    payments: [
      {
        method: 'cash',
        amountMinor: 50_000,
        reference: null,
        alreadyRefundedMinor: 0,
        remainingMinor: 50_000,
      },
    ],
    returns: [],
  };

  const summary = computeReturnSummaryPreview(inspection, {
    'l-1': { quantity: 1, condition: 'damaged' },
    'l-2': { quantity: 1, condition: 'intact' },
  });

  assert.equal(summary.totalQty, 2);
  assert.equal(summary.intactQty, 1);
  assert.equal(summary.damagedQty, 1);
  assert.equal(summary.intactCostMinor, 22_000);
  assert.equal(summary.damagedCostMinor, 6_000);
  assert.equal(summary.linesNetMinor, 45_000);
  assert.ok(summary.refundMinor > 0 && summary.refundMinor < 45_000);
});

test('allocateDefaultRefundPayments and computeExchangeDifference handle split payments and exchange directions', () => {
  const alloc = allocateDefaultRefundPayments(
    [
      { method: 'cash', amountMinor: 10_000, reference: null, alreadyRefundedMinor: 0, remainingMinor: 10_000 },
      { method: 'vf', amountMinor: 20_000, reference: 'VF-1', alreadyRefundedMinor: 0, remainingMinor: 20_000 },
    ],
    18_000
  );
  assert.equal(alloc.length, 2);
  assert.equal(alloc[0]?.method, 'cash');
  assert.equal(alloc[0]?.amountMinor, 10_000);
  assert.equal(alloc[1]?.method, 'vf');
  assert.equal(alloc[1]?.amountMinor, 8_000);

  const pays = computeExchangeDifference(20_000, 35_000);
  assert.equal(pays.direction, 'customer_pays');
  assert.equal(pays.absDifferenceMinor, 15_000);

  const receives = computeExchangeDifference(35_000, 20_000);
  assert.equal(receives.direction, 'customer_receives');
  assert.equal(receives.absDifferenceMinor, 15_000);

  const even = computeExchangeDifference(20_000, 20_000);
  assert.equal(even.direction, 'even');
  assert.equal(even.absDifferenceMinor, 0);
});

import {
  buildExchangeMovements,
  correctionReasonWithInspection,
  decideInvoiceCorrection,
  toBackendCondition,
  INSPECTION_CONDITION_LABEL,
} from './returns.ts';

test('decideInvoiceCorrection: replacement in cart is always an exchange', () => {
  for (const sameDay of [true, false]) {
    const d = decideInvoiceCorrection({
      sameDay,
      wholeInvoice: true,
      hasPriorReturn: false,
      hasReplacement: true,
      anyNonIntact: false,
    });
    assert.equal(d.kind, 'exchange');
    assert.equal(d.label, 'استبدال');
  }
});

test('decideInvoiceCorrection: same-day whole intact invoice cancels', () => {
  const d = decideInvoiceCorrection({
    sameDay: true,
    wholeInvoice: true,
    hasPriorReturn: false,
    hasReplacement: false,
    anyNonIntact: false,
  });
  assert.equal(d.kind, 'cancel');
  assert.equal(d.label, 'إلغاء فاتورة');
  assert.ok(d.explanation.includes('النهارده'));
});

test('decideInvoiceCorrection: part, past day, or non-intact is a return', () => {
  const cases = [
    { sameDay: true, wholeInvoice: false, hasPriorReturn: false, hasReplacement: false, anyNonIntact: false },
    { sameDay: false, wholeInvoice: true, hasPriorReturn: false, hasReplacement: false, anyNonIntact: false },
    { sameDay: true, wholeInvoice: true, hasPriorReturn: false, hasReplacement: false, anyNonIntact: true },
    { sameDay: false, wholeInvoice: false, hasPriorReturn: false, hasReplacement: false, anyNonIntact: true },
    // A prior return blocks cancel by existence, even if it refunded zero:
    // the whole remainder coming back today is a return, never a cancel.
    { sameDay: true, wholeInvoice: true, hasPriorReturn: true, hasReplacement: false, anyNonIntact: false },
  ] as const;
  for (const input of cases) {
    const d = decideInvoiceCorrection(input);
    assert.equal(d.kind, 'return', JSON.stringify(input));
    assert.equal(d.label, 'مرتجع');
    assert.ok(d.explanation.length > 0);
  }
  // The past-day and damaged explanations name their own reason.
  assert.ok(
    decideInvoiceCorrection(cases[1]).explanation.includes('مش من النهارده')
  );
  assert.ok(
    decideInvoiceCorrection(cases[2]).explanation.includes(
      `تالف أو ${INSPECTION_CONDITION_LABEL}`
    )
  );
  assert.ok(
    decideInvoiceCorrection(cases[4]).explanation.includes('مرتجع سابق')
  );
});

test('toBackendCondition: inspection maps to damaged (not sellable)', () => {
  assert.equal(toBackendCondition('intact'), 'intact');
  assert.equal(toBackendCondition('damaged'), 'damaged');
  assert.equal(toBackendCondition('inspection'), 'damaged');
});

test('inspection label is one name in summary and recorded reason', () => {
  assert.equal(INSPECTION_CONDITION_LABEL, 'محجوز ضمن التالف لحين الفحص');
  assert.equal(
    correctionReasonWithInspection('عيب صناعة', 2),
    'عيب صناعة — محجوز ضمن التالف لحين الفحص'
  );
  // Already named: never appended twice; no held units: reason untouched.
  assert.equal(
    correctionReasonWithInspection('عيب — محجوز ضمن التالف لحين الفحص', 1),
    'عيب — محجوز ضمن التالف لحين الفحص'
  );
  assert.equal(correctionReasonWithInspection('رغبة العميل', 0), 'رغبة العميل');
});

test('allocateDefaultRefundPayments keeps the wallet each refund row leaves', () => {
  const alloc = allocateDefaultRefundPayments(
    [
      { method: 'vf', amountMinor: 20_000, reference: null, walletId: 'vf-2', alreadyRefundedMinor: 0, remainingMinor: 20_000 },
      { method: 'cash', amountMinor: 10_000, reference: null, walletId: null, alreadyRefundedMinor: 0, remainingMinor: 10_000 },
    ],
    25_000
  );
  assert.deepEqual(
    alloc.map((p) => [p.method, p.amountMinor, p.walletId]),
    [
      ['vf', 20_000, 'vf-2'],
      ['cash', 5_000, null],
    ]
  );
});

test('buildExchangeMovements: two full movements, wallet on both, net separate', () => {
  const custom = buildExchangeMovements({
    refundMinor: 20_000,
    refundMode: 'vf',
    refundWalletId: 'vf-2',
    defaultRefundAllocation: [],
    cartTotalMinor: 35_000,
  });
  assert.deepEqual(custom.refundMovements, [
    { method: 'vf', amountMinor: 20_000, reference: null, walletId: 'vf-2' },
  ]);
  assert.deepEqual(custom.refundPaymentsInput, custom.refundMovements);
  // The chosen wallet is named on the new sale too, not dropped.
  assert.deepEqual(custom.newPayments, [
    { method: 'vf', amountMinor: 35_000, reference: null, walletId: 'vf-2' },
  ]);
  assert.equal(custom.netDifferenceMinor, 15_000);
  assert.equal(custom.direction, 'customer_pays');

  const byDefault = buildExchangeMovements({
    refundMinor: 35_000,
    refundMode: 'default',
    refundWalletId: 'vf-2',
    defaultRefundAllocation: [
      { method: 'instapay', amountMinor: 35_000, reference: null, walletId: 'ip-1' },
    ],
    cartTotalMinor: 20_000,
  });
  // Default: backend allocates the refund (null input), summary still shows
  // the actual original wallet; the new sale is cash with no wallet.
  assert.equal(byDefault.refundPaymentsInput, null);
  assert.equal(byDefault.refundMovements[0]?.walletId, 'ip-1');
  assert.deepEqual(byDefault.newPayments, [
    { method: 'cash', amountMinor: 20_000, reference: null, walletId: null },
  ]);
  assert.equal(byDefault.netDifferenceMinor, -15_000);
  assert.equal(byDefault.direction, 'customer_receives');
});
