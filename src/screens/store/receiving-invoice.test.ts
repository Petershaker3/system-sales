// The receiving wizard's invoice arithmetic (`0060`), tested without a browser.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  addInvoiceLine,
  balanceMinor,
  EMPTY_DRAFT,
  invoicePieces,
  invoiceProblem,
  invoiceTotalMinor,
  lineTotalMinor,
  paidProblem,
  duplicateImeis,
  parseDraft,
  parseImeiList,
  resolvePaidMinor,
  serializeDraft,
  type InvoiceDraft,
  type InvoiceLine,
} from './receiving-invoice.ts';

const line = (over: Partial<InvoiceLine> = {}): InvoiceLine => ({
  key: 'k1',
  source: 'existing',
  productId: 'p-1',
  name: 'شاحن 25 وات',
  isPhone: false,
  quantity: 2,
  unitCostMinor: 25_000,
  salePriceMinor: null,
  imeis: [],
  categoryId: null,
  brandId: null,
  model: null,
  deviceType: null,
  storageGb: null,
  ramGb: null,
  ...over,
});

test('line and invoice totals are quantity × wholesale cost, in piastres', () => {
  const lines = [line(), line({ key: 'k2', productId: 'p-2', quantity: 3, unitCostMinor: 1_050 })];
  assert.equal(lineTotalMinor(lines[0]!), 50_000);
  assert.equal(invoiceTotalMinor(lines), 53_150);
  assert.equal(invoicePieces(lines), 5);
  assert.equal(invoiceTotalMinor([]), 0);
});

test('the same product at the same cost merges into one line', () => {
  const first = line({ quantity: 2, imeis: ['357111111111112'] });
  const again = line({ key: 'k2', quantity: 3, imeis: ['357222222222225', '357111111111112'] });
  const result = addInvoiceLine([first], again);
  assert.equal(result.merged, true);
  assert.equal(result.duplicate, true);
  assert.equal(result.lines.length, 1);
  assert.equal(result.lines[0]!.quantity, 5);
  assert.deepEqual(result.lines[0]!.imeis, ['357111111111112', '357222222222225']);
});

test('the same product at a different cost stays its own line, but is flagged', () => {
  const result = addInvoiceLine([line()], line({ key: 'k2', unitCostMinor: 24_000 }));
  assert.equal(result.merged, false);
  assert.equal(result.duplicate, true);
  assert.equal(result.lines.length, 2);
});

test('the same brand-new item typed twice merges into one line', () => {
  const fresh = line({ source: 'new-item', productId: null, name: 'جراب سيليكون', quantity: 5 });
  const again = line({
    key: 'k2',
    source: 'new-item',
    productId: null,
    name: '  جراب   سيليكون ',
    quantity: 10,
  });
  const result = addInvoiceLine([fresh], again);
  assert.equal(result.merged, true);
  assert.equal(result.duplicate, true);
  assert.equal(result.lines.length, 1);
  assert.equal(result.lines[0]!.quantity, 15);
});

test('the same brand-new phone typed twice merges; a different storage does not', () => {
  const phone = line({
    source: 'new-phone',
    productId: null,
    isPhone: true,
    brandId: 'b-1',
    model: 'Galaxy A16',
    deviceType: 'touch',
    storageGb: 128,
    ramGb: 6,
    quantity: 2,
  });
  const again = { ...phone, key: 'k2', quantity: 3 };
  const merged = addInvoiceLine([phone], again);
  assert.equal(merged.merged, true);
  assert.equal(merged.lines[0]!.quantity, 5);
  const other = addInvoiceLine([phone], { ...phone, key: 'k3', storageGb: 256 });
  assert.equal(other.merged, false);
  assert.equal(other.lines.length, 2);
});

test('a duplicate IMEI is named, never silently dropped', () => {
  assert.deepEqual(duplicateImeis('357111111111112, 357111111111112'), ['357111111111112']);
  assert.deepEqual(duplicateImeis('357111111111112 357222222222225'), []);
  const draft: InvoiceDraft = {
    ...EMPTY_DRAFT,
    lines: [
      line({ quantity: 2, imeis: ['357111111111112'] }),
      line({ key: 'k2', productId: 'p-2', quantity: 1, imeis: ['357111111111112'] }),
    ],
  };
  assert.match(invoiceProblem(draft), /مكرر/);
});

test('money past the safe-integer edge is refused before it can mis-total', () => {
  const draft: InvoiceDraft = {
    ...EMPTY_DRAFT,
    lines: [line({ quantity: Number.MAX_SAFE_INTEGER, unitCostMinor: 100 })],
  };
  assert.notEqual(invoiceProblem(draft), '');
  assert.notEqual(paidProblem(1_000, 'partial', Number.MAX_SAFE_INTEGER + 1), '');
});

test('paid in full means the total; a part payment leaves the rest owed', () => {
  assert.equal(resolvePaidMinor(53_150, 'full', null), 53_150);
  assert.equal(resolvePaidMinor(53_150, 'full', 100), 53_150);
  assert.equal(resolvePaidMinor(53_150, 'partial', 20_000), 20_000);
  assert.equal(resolvePaidMinor(53_150, 'partial', null), 0);
  assert.equal(balanceMinor(53_150, 20_000), 33_150);
  assert.equal(balanceMinor(53_150, 53_150), 0);
  assert.equal(balanceMinor(100, 150), 0, 'never a negative debt');
});

test('a part payment must be typed, whole, and not more than the invoice', () => {
  assert.equal(paidProblem(1_000, 'full', null), '');
  assert.notEqual(paidProblem(1_000, 'partial', null), '');
  assert.equal(paidProblem(1_000, 'partial', 0), '', 'nothing paid yet is a real state');
  assert.equal(paidProblem(1_000, 'partial', 1_000), '');
  assert.notEqual(paidProblem(1_000, 'partial', 1_001), '');
  assert.notEqual(paidProblem(1_000, 'partial', -5), '');
  assert.notEqual(paidProblem(1_000, 'partial', 10.5), '');
});

test('IMEIs are an optional list: commas, lines, spaces, Arabic digits', () => {
  assert.deepEqual(parseImeiList(''), []);
  assert.deepEqual(
    parseImeiList('357111111111112, 357222222222225\n357333333333338'),
    ['357111111111112', '357222222222225', '357333333333338']
  );
  assert.deepEqual(parseImeiList('٣٥٧١١١١١١١١١١١٢'), ['357111111111112']);
  assert.deepEqual(parseImeiList('357111111111112 357111111111112'), ['357111111111112']);
});

test('an invoice needs a line, sane lines, and a settled paid split', () => {
  assert.notEqual(invoiceProblem(EMPTY_DRAFT), '');
  const ok: InvoiceDraft = { ...EMPTY_DRAFT, lines: [line()] };
  assert.equal(invoiceProblem(ok), '');
  assert.notEqual(invoiceProblem({ ...ok, lines: [line({ quantity: 0 })] }), '');
  assert.notEqual(
    invoiceProblem({ ...ok, lines: [line({ quantity: 1, imeis: ['1', '2'] })] }),
    '',
    'more IMEIs than pieces'
  );
  assert.notEqual(invoiceProblem({ ...ok, payMode: 'partial', paidMinor: null }), '');
  assert.equal(
    invoiceProblem({ ...ok, mode: 'opening', payMode: 'partial', paidMinor: null }),
    '',
    'opening stock has no merchant to owe'
  );
});

test('a draft survives a round trip, and a broken one restores nothing', () => {
  const draft: InvoiceDraft = {
    ...EMPTY_DRAFT,
    requestId: 'req-123',
    supplierId: 's-1',
    documentRef: '442',
    purchaseDate: '2026-12-20',
    payMode: 'partial',
    paidMinor: 20_000,
    lines: [line(), line({ key: 'k2', source: 'new-phone', productId: null, isPhone: true, brandId: 'b-1', model: 'A16' })],
  };
  assert.deepEqual(parseDraft(serializeDraft(draft)), draft);
  assert.equal(parseDraft(null), null);
  assert.equal(parseDraft(''), null);
  assert.equal(parseDraft('not json'), null);
  assert.equal(parseDraft(JSON.stringify({ version: 2, lines: [] })), null);
  assert.equal(parseDraft(serializeDraft(EMPTY_DRAFT)), null, 'an empty draft is no draft');
  assert.equal(
    parseDraft(JSON.stringify({ version: 1, lines: [{ name: 'x', quantity: 0 }] })),
    null,
    'one bad line drops the whole draft'
  );
});
