import assert from 'node:assert/strict';
import test from 'node:test';
import {
  buildReconcilePayload,
  clearRowCountedQty,
  computeStockCountSummary,
  createStockCountRows,
  makeStockCountSessionId,
  markAllRowsMatched,
  parseStockCountDraft,
  resolveScanInput,
  rowsInScope,
  scopeLabel,
  scopeSize,
  searchScopeCandidates,
  serializeStockCountDraft,
  stockCountDraftKey,
  setRowCountedQty,
  sortShortagesFirst,
  toggleUnitScanned,
  type StockCountDraft,
} from './stock-count.ts';

const SAMPLE_PRODUCTS = [
  {
    id: 'p-phone',
    name: 'Samsung Galaxy A54 128GB مستعمل فئة A',
    categoryId: 'cat-used',
    categoryLabel: 'مستعمل',
    barcode: null,
    isSerialized: true,
    onHand: 2,
  },
  {
    id: 'p-charger',
    name: 'شاحن سامسونج 25 وات أصلي',
    categoryId: 'cat-acc',
    categoryLabel: 'شواحن',
    barcode: '8806090000011',
    isSerialized: false,
    onHand: 5,
  },
] as const;

const SAMPLE_UNITS = [
  {
    id: 'u-1',
    productId: 'p-phone',
    imei: '352099001761481',
    imei2: null,
    color: 'أسود',
    conditionGrade: 'A',
    batteryHealthPct: 92,
    unitCostMinor: 900_000,
  },
  {
    id: 'u-2',
    productId: 'p-phone',
    imei: '864219042345679',
    imei2: null,
    color: 'أبيض',
    conditionGrade: 'A',
    batteryHealthPct: 89,
    unitCostMinor: 850_000,
  },
] as const;

test('createStockCountRows starts IMEI units unscanned to reveal missing IMEIs', () => {
  const rows = createStockCountRows(SAMPLE_PRODUCTS, SAMPLE_UNITS);
  assert.equal(rows.length, 2);

  const phoneRow = rows[0]!;
  assert.equal(phoneRow.expectedQty, 2);
  assert.equal(phoneRow.countedQty, 0);
  assert.equal(phoneRow.units.length, 2);

  const summary = computeStockCountSummary(rows);
  assert.equal(summary.totalUnits, 2);
  assert.equal(summary.scannedUnits, 0);
  assert.equal(summary.missingUnits.length, 2);
  assert.equal(summary.shortageQtyTotal, 2);
});

test('buildReconcilePayload includes a positive cost for a zero-stock surplus', () => {
  const rows = createStockCountRows(
    [
      {
        id: 'p-zero',
        name: 'Cable',
        categoryId: null,
        categoryLabel: 'Accessories',
        barcode: null,
        isSerialized: false,
        onHand: 0,
      },
    ],
    []
  );
  const counted = setRowCountedQty(rows, 'p-zero', 2);
  assert.deepEqual(buildReconcilePayload(counted, { 'p-zero': 1_250 }), [
    {
      productId: 'p-zero',
      countedQuantity: 2,
      expectedQuantity: 0,
      expectedMovementCount: null,
      missingUnitIds: [],
      unitCostMinor: 1_250,
    },
  ]);
  assert.equal(buildReconcilePayload(counted)[0]?.unitCostMinor, null);
});

test('resolveScanInput matches 15-digit IMEI, prevents duplicate scan, and leaves remaining IMEI missing', () => {
  let rows = createStockCountRows(SAMPLE_PRODUCTS, SAMPLE_UNITS);

  // Scan first IMEI (with Arabic digits to verify normalization)
  const res1 = resolveScanInput(rows, '٣٥٢٠٩٩٠٠١٧٦١٤٨١');
  assert.equal(res1.kind, 'matched_imei');
  if (res1.kind === 'matched_imei') {
    rows = [...res1.nextRows];
  }

  // Duplicate scan of the same IMEI is detected
  const resDup = resolveScanInput(rows, '352099001761481');
  assert.equal(resDup.kind, 'duplicate_imei');

  // Unknown 15-digit IMEI is flagged
  const resUnknown = resolveScanInput(rows, '490154203237518');
  assert.equal(resUnknown.kind, 'unknown_imei');

  const summary = computeStockCountSummary(rows);
  assert.equal(summary.scannedUnits, 1);
  assert.equal(summary.missingUnits.length, 1);
  assert.equal(summary.missingUnits[0]?.id, 'u-2');
  assert.equal(summary.missingUnits[0]?.imei, '864219042345679');

  const payload = buildReconcilePayload(rows);
  assert.equal(payload.length, 1);
  assert.deepEqual(payload[0], {
    productId: 'p-phone',
    countedQuantity: 1,
    // Frozen at count start, so a sale during counting is caught at approval.
    expectedQuantity: 2,
    expectedMovementCount: null,
    missingUnitIds: ['u-2'],
  });
});

test('resolveScanInput increments counted items on barcode scan and markAllRowsMatched clears discrepancies', () => {
  let rows = createStockCountRows(SAMPLE_PRODUCTS, SAMPLE_UNITS);

  // First barcode scan on untouched counted item sets countedQty to 1, second scan to 2
  const scan1 = resolveScanInput(rows, '8806090000011');
  assert.equal(scan1.kind, 'matched_barcode');
  if (scan1.kind === 'matched_barcode') {
    assert.equal(scan1.row.countedQty, 1);
    rows = [...scan1.nextRows];
  }
  const scan2 = resolveScanInput(rows, '8806090000011');
  if (scan2.kind === 'matched_barcode') {
    assert.equal(scan2.row.countedQty, 2);
    rows = [...scan2.nextRows];
  }

  // Toggle second phone unit scanned and set charger count to 6 (surplus +1)
  rows = toggleUnitScanned(rows, 'u-1', true);
  rows = toggleUnitScanned(rows, 'u-2', true);
  rows = setRowCountedQty(rows, 'p-charger', 6);

  const summary = computeStockCountSummary(rows);
  assert.equal(summary.missingUnits.length, 0);
  assert.equal(summary.surplusQtyTotal, 1);
  assert.equal(summary.shortageQtyTotal, 0);

  // Mark all matched clears all discrepancies
  const matched = markAllRowsMatched(rows);
  assert.equal(buildReconcilePayload(matched).length, 0);
});

const SCOPED_PRODUCTS = [
  { id: 'p-a', name: 'Samsung A16', categoryId: 'cat-phone', categoryLabel: 'موبايلات', brandId: 'b-samsung', brandLabel: 'Samsung', isShortage: false, barcode: '111', isSerialized: true, onHand: 3 },
  { id: 'p-b', name: 'Xiaomi Redmi', categoryId: 'cat-phone', categoryLabel: 'موبايلات', brandId: 'b-xiaomi', brandLabel: 'Xiaomi', isShortage: true, barcode: '222', isSerialized: true, onHand: 1 },
  { id: 'p-c', name: 'جراب سيليكون', categoryId: 'cat-acc', categoryLabel: 'جرابات', brandId: null, brandLabel: '', isShortage: true, barcode: '333', isSerialized: false, onHand: 10 },
  { id: 'p-d', name: 'شاحن سريع', categoryId: 'cat-acc', categoryLabel: 'شواحن', brandId: null, brandLabel: '', isShortage: false, barcode: '444', isSerialized: false, onHand: 0 },
] as const;

test('scope choice bounds the count: category, brand, imei, items, shortages', () => {
  const rows = createStockCountRows(SCOPED_PRODUCTS, []);
  const ids = (scope: Parameters<typeof rowsInScope>[1]) =>
    rowsInScope(rows, scope).map((r) => r.productId);
  assert.deepEqual(ids({ kind: 'all' }), ['p-a', 'p-b', 'p-c', 'p-d']);
  assert.deepEqual(ids({ kind: 'category', categoryId: 'cat-acc' }), ['p-c', 'p-d']);
  assert.deepEqual(ids({ kind: 'brand', brandId: 'b-samsung' }), ['p-a']);
  assert.deepEqual(ids({ kind: 'imei' }), ['p-a', 'p-b']);
  assert.deepEqual(ids({ kind: 'items' }), ['p-c', 'p-d']);
  assert.deepEqual(ids({ kind: 'shortages' }), ['p-b', 'p-c']);
  assert.deepEqual(scopeSize(rows, { kind: 'category', categoryId: 'cat-acc' }), {
    items: 2,
    pieces: 10,
    imeiUnits: 0,
  });
  assert.equal(scopeLabel({ kind: 'brand', brandId: 'b-samsung', brandLabel: 'Samsung' }), 'شركة: Samsung');
});

test('search-as-scope: settlement only ever comes from the scoped rows', () => {
  const rows = createStockCountRows(SCOPED_PRODUCTS, []);
  // The operator searched «جراب» while choosing the scope: that search IS the scope.
  const found = searchScopeCandidates(rows, 'جراب');
  assert.deepEqual(found.map((r) => r.productId), ['p-c']);
  const scope = { kind: 'selected', productIds: found.map((r) => r.productId), query: 'جراب' } as const;
  let scoped = rowsInScope(rows, scope);
  scoped = setRowCountedQty(scoped, 'p-c', 7);
  // Even if an out-of-scope row differs in the full list, the payload built
  // from the scoped rows cannot contain it.
  const payload = buildReconcilePayload(scoped);
  assert.deepEqual(payload, [
    { productId: 'p-c', countedQuantity: 7, expectedQuantity: 10, expectedMovementCount: null, missingUnitIds: [] },
  ]);
  // Searching by barcode/brand works for picking the scope too.
  assert.deepEqual(searchScopeCandidates(rows, '222').map((r) => r.productId), ['p-b']);
  assert.deepEqual(searchScopeCandidates(rows, 'xiaomi').map((r) => r.productId), ['p-b']);
  assert.deepEqual(searchScopeCandidates(rows, '  '), []);
});

test('difference summary values shortage and surplus in piastres before the PIN', () => {
  let rows = createStockCountRows(SAMPLE_PRODUCTS, SAMPLE_UNITS);
  // Phone: one of two IMEIs scanned -> shortage 1 at that device's actual cost.
  rows = toggleUnitScanned(rows, 'u-1', true);
  // Charger: counted 7 of 5 -> surplus 2 at the average unit cost.
  rows = setRowCountedQty(rows, 'p-charger', 7);
  const summary = computeStockCountSummary(rows, { 'p-charger': 40_000 });
  assert.equal(summary.shortageQtyTotal, 1);
  assert.equal(summary.shortageValueMinor, 850_000);
  assert.equal(summary.surplusQtyTotal, 2);
  assert.equal(summary.surplusValueMinor, 80_000);
  assert.equal(summary.valueIncomplete, false);
  assert.deepEqual(summary.surplusItems, [
    { productId: 'p-charger', name: 'شاحن سامسونج 25 وات أصلي', qty: 2, valueMinor: 80_000 },
  ]);
  assert.equal(summary.missingUnits[0]?.unitCostMinor, 850_000);

  // Without a loaded average cost the value is flagged incomplete, not zeroed.
  const unknown = computeStockCountSummary(rows);
  assert.equal(unknown.valueIncomplete, true);
  assert.equal(unknown.surplusItems[0]?.valueMinor, null);
  // The missing device still values at its actual cost.
  assert.equal(unknown.shortageValueMinor, 850_000);
});

test('untracked shortage beyond missing IMEIs values at the average cost', () => {
  let rows = createStockCountRows(
    [{ id: 'p-mix', name: 'موبايل', categoryId: null, categoryLabel: 'موبايلات', barcode: null, isSerialized: true, onHand: 4 }],
    [{ id: 'u-9', productId: 'p-mix', imei: '352099001761481', imei2: null, color: null, unitCostMinor: 500_000 }]
  );
  // Counted 1: shortage 3 = the missing device (actual) + 2 untracked (average).
  rows = setRowCountedQty(rows, 'p-mix', 1);
  const summary = computeStockCountSummary(rows, { 'p-mix': 450_000 });
  assert.equal(summary.shortageQtyTotal, 3);
  assert.equal(summary.shortageValueMinor, 500_000 + 2 * 450_000);
});

test('draft serialize/parse round-trips scope, counted, scanned, reason and session', () => {
  let rows = createStockCountRows(SAMPLE_PRODUCTS, SAMPLE_UNITS);
  rows = toggleUnitScanned(rows, 'u-1', true);
  rows = setRowCountedQty(rows, 'p-charger', 4);
  const draft: StockCountDraft = {
    version: 1,
    sessionId: 'SC-20261229-AB12',
    startedAt: 1_767_000_000_000,
    scope: { kind: 'selected', productIds: ['p-phone', 'p-charger'], query: 'سامسونج' },
    rows,
    reason: 'جرد دوري للمخزن',
    note: 'رف المستعمل',
    surplusCostInputs: {},
  };
  const parsed = parseStockCountDraft(serializeStockCountDraft(draft));
  assert.deepEqual(parsed, draft);
  assert.equal(parsed?.rows[0]?.units[0]?.scanned, true);
  assert.equal(parsed?.rows[0]?.expectedQty, 2);

  assert.equal(parseStockCountDraft(null), null);
  assert.equal(parseStockCountDraft('not json'), null);
  assert.equal(parseStockCountDraft('{"version":2}'), null);
  assert.equal(
    parseStockCountDraft(JSON.stringify({ ...draft, scope: { kind: 'bogus' } })),
    null
  );
  assert.equal(
    parseStockCountDraft(JSON.stringify({ ...draft, rows: [{ productId: 7 }] })),
    null
  );
});

test('session id is readable and shortages-first sorting is stable', () => {
  const id = makeStockCountSessionId(new Date(2026, 11, 29, 10, 0).getTime(), 0.5);
  assert.match(id, /^SC-20261229-[0-9A-Z]{4}$/);
  const rows = createStockCountRows(SCOPED_PRODUCTS, []);
  assert.deepEqual(
    sortShortagesFirst(rows).map((r) => r.productId),
    ['p-b', 'p-c', 'p-a', 'p-d']
  );
});

test('manual count conflicting with unscanned IMEIs is blocked, not clamped (9 and 12 of 10, 5 registered)', () => {
  const units = Array.from({ length: 5 }, (_, i) => ({
    id: `u-c${i}`, productId: 'p-m', imei: `35209900176148${i}`, imei2: null,
    color: null, unitCostMinor: 100_000,
  }));
  const base = createStockCountRows(
    [{ id: 'p-m', name: 'موديل', categoryId: null, categoryLabel: 'موبايلات', barcode: null, isSerialized: true, onHand: 10, movementCount: 7 }],
    units,
  );
  // Counted 9 by hand, none of the 5 registered scanned: the old summary
  // said shortage 1 while Rust recorded shortage 5 (clamped to 10-5).
  const nine = setRowCountedQty(base, 'p-m', 9);
  const s9 = computeStockCountSummary(nine);
  assert.equal(s9.conflictItems.length, 1);
  assert.equal(s9.conflictItems[0]?.maxConsistentQty, 5);
  assert.equal(s9.shortageQtyTotal, 0, 'a conflict is not a recordable shortage');
  // Counted 12 marks every unit scanned in the UI, so no conflict remains
  // and the surplus is exactly 2 — summary and settlement agree.
  const twelve = setRowCountedQty(base, 'p-m', 12);
  const s12 = computeStockCountSummary(twelve);
  assert.equal(s12.conflictItems.length, 0);
  assert.equal(s12.surplusQtyTotal, 2);
  // Consistent manual count at the ceiling: shortage is the 5 missing.
  const five = setRowCountedQty(base, 'p-m', 5);
  assert.equal(computeStockCountSummary(five).shortageQtyTotal, 5);
  // Payload carries the movement snapshot for ABA detection.
  assert.equal(buildReconcilePayload(five)[0]?.expectedMovementCount, 7);
});

test('branded accessory is by-count, not IMEI scope; blank count is uncounted, not zero', () => {
  const rows = createStockCountRows(
    [{ id: 'p-acc', name: 'جراب سامسونج', categoryId: null, categoryLabel: 'جرابات', brandId: 'b-samsung', brandLabel: 'Samsung', barcode: '999', isSerialized: false, onHand: 4 }],
    [],
  );
  assert.deepEqual(rowsInScope(rows, { kind: 'imei' }), []);
  assert.equal(rowsInScope(rows, { kind: 'items' }).length, 1);
  const zeroed = setRowCountedQty(rows, 'p-acc', 0);
  assert.equal(zeroed[0]?.touched, true);
  const cleared = clearRowCountedQty(zeroed, 'p-acc');
  assert.equal(cleared[0]?.touched, false, 'blank means لسه ما اتعدّش');
  assert.equal(computeStockCountSummary(cleared).untouchedRows, 1);
  assert.equal(computeStockCountSummary(cleared).shortageQtyTotal, 0);
});


test('phones scope counts phones only and keeps a separate draft key', () => {
  const rows = createStockCountRows(
    [
      { id: 'ph', name: 'A16', categoryId: null, categoryLabel: '', barcode: null, isSerialized: true, isPhone: true, onHand: 3 },
      { id: 'ac', name: 'كفر', categoryId: null, categoryLabel: '', barcode: null, isSerialized: false, isPhone: false, onHand: 5 },
    ],
    [],
  );
  assert.deepEqual(rowsInScope(rows, { kind: 'phones' }).map((r) => r.productId), ['ph']);
  assert.equal(scopeLabel({ kind: 'phones' }), 'الهواتف');
  assert.notEqual(stockCountDraftKey('phones'), stockCountDraftKey('store'));
});
