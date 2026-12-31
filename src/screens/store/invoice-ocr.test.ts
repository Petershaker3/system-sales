import assert from 'node:assert/strict';
import { test } from 'node:test';

import { matchOcrLines, ocrReviewProblem, parseInvoiceOcrText, patchOcrLine } from './invoice-ocr.ts';

const SAMPLE = `فاتورة شراء رقم ٤٥١
جراب سيليكون 10 × 45
كابل USB-C ٢٠ ٣٥٫٥٠ ٧١٠
Charger 25W 5 180.00 900
6221234567890 سماعة بلوتوث 3 250
الإجمالي ٢٨٦٠`;

test('parses Arabic and English lines, Arabic-Indic digits normalized', () => {
  const lines = parseInvoiceOcrText(SAMPLE);
  assert.equal(lines.length, 4);
  assert.deepEqual(
    lines.map((l) => [l.name, l.quantity, l.unitCostMinor]),
    [
      ['جراب سيليكون', 10, 4500],
      ['كابل USB-C', 20, 3550],
      ['Charger 25W', 5, 18000],
      ['سماعة بلوتوث', 3, 25000],
    ],
  );
  assert.equal(lines[3]!.barcode, '6221234567890');
});

test('a disagreeing line total is low confidence and blocks until reviewed', () => {
  const lines = parseInvoiceOcrText('جراب 10 45 999');
  assert.equal(lines[0]!.confidence < 0.75, true);
  assert.match(ocrReviewProblem(lines), /راجع كل سطر/);
  assert.equal(ocrReviewProblem([{ ...lines[0]!, reviewed: true }]), '');
});

test('catalog match by barcode then exact name; unmatched stays new', () => {
  const lines = matchOcrLines(parseInvoiceOcrText(SAMPLE), [
    { id: 'p1', name: 'سماعة مختلفة', barcode: '6221234567890' },
    { id: 'p2', name: 'جراب سيليكون', barcode: null },
  ]);
  assert.equal(lines[3]!.matchedProductId, 'p1');
  assert.equal(lines[0]!.matchedProductId, 'p2');
  assert.equal(lines[1]!.matchedProductId, null);
});

test('mixed invoice: Arabic names, English models, both digit sets together', () => {
  const lines = parseInvoiceOcrText([
    'جراب Samsung A55 شفاف ١٢ 60 720',
    'شاحن Anker 25W سريع 8 ٢٤٠٫٥٠ 1924',
    'سماعة AirPods Pro ٢ ٣ 1450 ٤٣٥٠',
    'كابل iPhone USB-C مضفر 15 ٩٥',
  ].join('\n'));
  assert.deepEqual(
    lines.map((l) => [l.name, l.quantity, l.unitCostMinor]),
    [
      ['جراب Samsung A55 شفاف', 12, 6000],
      ['شاحن Anker 25W سريع', 8, 24050],
      ['سماعة AirPods Pro 2', 3, 145000],
      ['كابل iPhone USB-C مضفر', 15, 9500],
    ],
  );
  // High confidence is not approval: every OCR line starts unreviewed
  // and only the owner's explicit tick lets it through (Peter safety).
  assert.equal(lines.slice(0, 3).every((l) => l.confidence >= 0.75 && !l.reviewed), true);
  assert.equal(lines[3]!.reviewed, false);
  assert.match(ocrReviewProblem(lines), /راجع كل سطر/);
});

test('garbage and totals produce no lines', () => {
  assert.equal(parseInvoiceOcrText('الإجمالي 500\n---\nشكرا').length, 0);
  assert.match(ocrReviewProblem([]), /مفيش سطور/);
});

test('catalog match never raises confidence or reviews a low-confidence line', () => {
  const parsed = parseInvoiceOcrText('جراب سيليكون 10 45 999');
  assert.equal(parsed[0]!.confidence < 0.75, true);
  assert.equal(parsed[0]!.reviewed, false);
  const matched = matchOcrLines(parsed, [{ id: 'p2', name: 'جراب سيليكون', barcode: null }]);
  assert.equal(matched[0]!.matchedProductId, 'p2');
  assert.equal(matched[0]!.confidence, parsed[0]!.confidence);
  assert.equal(matched[0]!.reviewed, false);
  assert.match(ocrReviewProblem(matched), /راجع كل سطر/);
});

test('editing a reviewed OCR line resets reviewed until owner reviews again', () => {
  const lines = parseInvoiceOcrText('جراب 10 45 999');
  const reviewed = patchOcrLine(lines, lines[0]!.key, { reviewed: true });
  assert.equal(ocrReviewProblem(reviewed), '');
  const edited = patchOcrLine(reviewed, lines[0]!.key, { quantity: 11 });
  assert.equal(edited[0]!.reviewed, false);
  assert.match(ocrReviewProblem(edited), /راجع كل سطر/);
  const editedWithReviewed = patchOcrLine(reviewed, lines[0]!.key, { unitCostMinor: 4600, reviewed: true });
  assert.equal(editedWithReviewed[0]!.reviewed, false);
});

// --- Supplier RTL table layout: synthetic masked fixture, same structure ---
import { parseInvoiceOcrDocument, parseInvoiceOcrPages } from './invoice-ocr.ts';

const TABLE_PAGE_1 = `فاتورة شراء رقم ٩٨٧٦
التاريخ: ٢٠٢٦/١٢/٣٠
المورد: شركة تجريبية للتجارة
العميل: محل تجريبي
صفحة ١ من ٢
م | اسم الصنف | وحدة عدد | الكمية | عبوة | إجمالي | السعر | القيمة
١ | سماعة بلوتوث X100 عزل ضوضاء | قطعة | ١٠ | ١ | ١٠ | ٢٥٠,٠٠ | ٢٥٠٠,٠٠
٢ | كابل شحن سريع Q200 مضفر | قطعة | ٢٠ | ١ | ٢٠ | ٤٥,٥٠ | ٩١٠,٠٠
٣ | جراب حماية شفاف
لموديل Z300 ضد الصدمات | قطعة | ٥ | ١ | ٥ | ٦٠,٠٠ | ٣٠٠,٠٠`;

const TABLE_PAGE_2 = `فاتورة شراء رقم ٩٨٧٦
المورد: شركة تجريبية للتجارة
صفحة ٢ من ٢
م | اسم الصنف | وحدة عدد | الكمية | عبوة | إجمالي | السعر | القيمة
٤ | شاحن حائط سريع W400 | علبة | ٤ | ٥ | ٢٠ | ٩٠,٠٠ | ١٨٠٠,٠٠
٥ | وصلة تحويل صغيرة T500 | قطعة | ٨ | ١ | ٨ | ٣٠,٠٠ | ٩٩٩,٠٠
الإجمالي العام ٦٥٠٩,٠٠`;

test('supplier RTL table: header, Arabic-Indic decimals, model codes, wrapped name', () => {
  const doc = parseInvoiceOcrDocument(TABLE_PAGE_1);
  assert.equal(doc.header.documentRef, '9876');
  assert.equal(doc.header.purchaseDate, '2026-12-30');
  assert.equal(doc.header.supplierName, 'شركة تجريبية للتجارة');
  assert.equal(doc.header.customerName, 'محل تجريبي');
  assert.equal(doc.header.page, 1);
  assert.equal(doc.header.pageCount, 2);
  assert.deepEqual(
    doc.lines.map((l) => [l.rowIndex, l.name, l.quantity, l.unitCostMinor, l.lineValueMinor]),
    [
      [1, 'سماعة بلوتوث X100 عزل ضوضاء', 10, 25000, 250000],
      [2, 'كابل شحن سريع Q200 مضفر', 20, 4550, 91000],
      [3, 'جراب حماية شفاف لموديل Z300 ضد الصدمات', 5, 6000, 30000],
    ],
  );
  // qty×price=value validates; wrapped name stays unreviewed for the owner.
  assert.equal(doc.lines[0]!.confidence >= 0.75, true);
  assert.equal(doc.lines[2]!.reviewed, false);
  assert.match(ocrReviewProblem(doc.lines), /راجع كل سطر/);
  // parseInvoiceOcrText dispatches to the table parser too.
  assert.equal(parseInvoiceOcrText(TABLE_PAGE_1).length, 3);
});

test('supplier table multi-page merge: repeated headers dropped, pack math, bad value gated', () => {
  const doc = parseInvoiceOcrPages([TABLE_PAGE_1, TABLE_PAGE_2]);
  assert.equal(doc.lines.length, 5);
  assert.deepEqual(doc.lines.map((l) => l.rowIndex), [1, 2, 3, 4, 5]);
  assert.equal(doc.header.documentRef, '9876');
  assert.equal(doc.header.headerConflict, false);
  // Row 4: 4 packs × 5 = إجمالي 20 pieces, 20 × 90 = 1800 value.
  assert.equal(doc.lines[3]!.quantity, 20);
  assert.equal(doc.lines[3]!.packQuantity, 5);
  assert.equal(doc.lines[3]!.unitCostMinor, 9000);
  // Row 5: 8 × 30 ≠ 999 value — low confidence, blocks until reviewed.
  assert.equal(doc.lines[4]!.confidence < 0.75, true);
  assert.equal(doc.lines[4]!.reviewed, false);
  // Repeating page 1 does not duplicate its rows.
  assert.equal(parseInvoiceOcrPages([TABLE_PAGE_1, TABLE_PAGE_1]).lines.length, 3);
  // A different invoice number on page 2 is a stated conflict.
  const conflict = parseInvoiceOcrPages([
    TABLE_PAGE_1,
    TABLE_PAGE_2.replace('٩٨٧٦', '١١١١'),
  ]);
  assert.equal(conflict.header.headerConflict, true);
});

test('supplier table visual LTR order (value leftmost) parses the same row', () => {
  // Visual-order OCR emits the header reversed too (value leftmost).
  const visualHeader = `القيمة | السعر | إجمالي | عبوة | الكمية | وحدة عدد | اسم الصنف | م
٢٥٠٠,٠٠ | ٢٥٠,٠٠ | ١٠ | ١ | ١٠ | قطعة | سماعة بلوتوث X100 عزل ضوضاء | ١`;
  for (const text of [visualHeader]) {
    const doc = parseInvoiceOcrDocument(text);
    assert.equal(doc.lines.length, 1);
    assert.equal(doc.lines[0]!.name, 'سماعة بلوتوث X100 عزل ضوضاء');
    assert.equal(doc.lines[0]!.quantity, 10);
    assert.equal(doc.lines[0]!.unitCostMinor, 25000);
    assert.equal(doc.lines[0]!.lineValueMinor, 250000);
  }
});

// --- Generic merchant layouts: no fixed format (synthetic fixtures) ---

test('layout 1 English LTR: Item|Qty|Unit Price|Amount, $ and footer tax/discount', () => {
  const doc = parseInvoiceOcrDocument([
    'Invoice No: INV-778', 'Supplier: Demo Trading Co', 'Date: 2026-12-30',
    'Item | Qty | Unit Price | Amount',
    'USB Cable 1m | 20 | $2.50 | $50.00',
    'Phone Case A55 | 10 | $4.00 | $41.00',
    'Subtotal $91.00', 'Discount $5.00', 'VAT $12.04', 'Grand Total $98.04',
  ].join('\n'));
  assert.equal(doc.header.documentRef, 'INV-778');
  assert.equal(doc.header.supplierName, 'Demo Trading Co');
  assert.equal(doc.lines.length, 2);
  assert.deepEqual(doc.lines.map((l) => [l.name, l.quantity, l.unitCostMinor]),
    [['USB Cable 1m', 20, 250], ['Phone Case A55', 10, 400]]);
  assert.equal(doc.lines[0]!.confidence >= 0.75, true);
  assert.equal(doc.lines[1]!.reviewed, false); // 10x4 != 41
  assert.equal(doc.header.discountMinor, 500);
  assert.equal(doc.header.taxMinor, 1204);
  assert.equal(doc.header.grandTotalMinor, 9804);
});

test('layout 2 Arabic visual order: value first, بيان/عدد/ثمن synonyms', () => {
  const doc = parseInvoiceOcrDocument([
    'المبلغ | الثمن | العدد | البيان',
    '٩٠٠,٠٠ | ٤٥,٠٠ | ٢٠ | كابل شحن سريع',
    '١٢٥٠,٠٠ | ٢٥٠,٠٠ | ٥ | سماعة بلوتوث',
    'الإجمالي ٢١٥٠,٠٠',
  ].join('\n'));
  assert.deepEqual(doc.lines.map((l) => [l.name, l.quantity, l.unitCostMinor, l.lineValueMinor]),
    [['كابل شحن سريع', 20, 4500, 90000], ['سماعة بلوتوث', 5, 25000, 125000]]);
  assert.equal(doc.header.grandTotalMinor, 215000);
});

test('layout 3 semicolons, European decimals, per-line discount % and tax', () => {
  const doc = parseInvoiceOcrDocument([
    'الصنف; الكمية; السعر; خصم; ضريبة; القيمة',
    'شاحن سريع; 10; 1.250,00; 10%; 0; 11.250,00',
    'جراب; 4; 50,00; 20,00; 25,20; 205,20',
  ].join('\n'));
  assert.equal(doc.lines.length, 2);
  assert.equal(doc.lines[0]!.unitCostMinor, 125000);
  assert.equal(doc.lines[0]!.discountMinor, 125000);
  assert.equal(doc.lines[0]!.confidence >= 0.75, true);
  assert.equal(doc.lines[1]!.confidence >= 0.75, true);
});

test('layout 4 no header, handwritten-style messy lines stay gated, footer captured', () => {
  const doc = parseInvoiceOcrDocument([
    'جراب سيليكون 10 × 45 جنيه',
    'كابل ??? 20 35',
    'سماعة بلوتوث ~ 3 × 250 ج.م',
    'خصم 50', 'ضريبة 14', 'الإجمالي 1900',
  ].join('\n'));
  assert.equal(doc.lines.length, 3);
  // No line totals anywhere: nothing is auto-reviewed (P0).
  assert.equal(doc.lines[0]!.reviewed, false);
  assert.equal(doc.lines[1]!.reviewed, false);
  assert.equal(doc.lines[2]!.reviewed, false);
  assert.match(ocrReviewProblem(doc.lines), /راجع كل سطر/);
  assert.equal(doc.header.discountMinor, 5000);
  assert.equal(doc.header.taxMinor, 1400);
  assert.equal(doc.header.grandTotalMinor, 190000);
});

test('layout 5 tabs, barcode column, Description/Units/Rate/Line Total', () => {
  const doc = parseInvoiceOcrDocument([
    'Barcode\tDescription\tUnits\tRate\tLine Total',
    '6221234567890\tBluetooth Speaker X9\t6\t300.00\t1,800.00',
    '6221234567891\tCharger 25W\t12\t180.50\t2,166.00',
  ].join('\n'));
  assert.deepEqual(doc.lines.map((l) => [l.barcode, l.name, l.quantity, l.unitCostMinor]),
    [['6221234567890', 'Bluetooth Speaker X9', 6, 30000],
     ['6221234567891', 'Charger 25W', 12, 18050]]);
  assert.equal(doc.lines.every((l) => l.confidence >= 0.75), true);
});

test('layout 6 Arabic two-space columns, value-only derives gated price', () => {
  const doc = parseInvoiceOcrDocument([
    'البيان  الكمية  المبلغ',
    'هولدر سيارة  8  640',
    'رينج لايت  3  1000',
  ].join('\n'));
  assert.equal(doc.lines.length, 2);
  assert.equal(doc.lines[0]!.unitCostMinor, 8000);
  assert.equal(doc.lines[0]!.reviewed, false); // derived price needs owner eyes
  assert.equal(doc.lines[1]!.unitCostMinor, 0);
});

// --- Review fixes: no auto-review without verification (P0/P1) ---

test('generic layout without a total column: never auto-reviewed', () => {
  const doc = parseInvoiceOcrDocument([
    'Item | Qty | Unit Price',
    'USB Cable | 20 | 2.50',
    'Phone Case | 10 | 4.00',
  ].join('\n'));
  assert.equal(doc.lines.length, 2);
  assert.equal(doc.lines.every((l) => !l.reviewed && l.confidence < 0.75), true);
  assert.match(ocrReviewProblem(doc.lines), /راجع كل سطر/);
  const reviewed = doc.lines.map((l) => ({ ...l, reviewed: true }));
  assert.equal(ocrReviewProblem(reviewed), '');
});

test('repeated page without serial numbers does not duplicate stock lines', () => {
  const page = [
    'البيان | الكمية | السعر | المبلغ',
    'كابل شحن | 20 | 45 | 900',
    'كابل شحن | 20 | 45 | 900', // legitimate repeated line inside the page
    'سماعة بلوتوث | 5 | 250 | 1250',
  ].join('\n');
  const once = parseInvoiceOcrPages([page]);
  assert.equal(once.lines.length, 3); // repeated line inside page kept
  const twice = parseInvoiceOcrPages([page, page]);
  assert.equal(twice.lines.length, 3); // repeated page dropped, no serial needed
  assert.deepEqual(
    twice.lines.map((l) => [l.name, l.quantity]),
    once.lines.map((l) => [l.name, l.quantity]),
  );
  // A genuinely different second page still merges.
  const other = [
    'البيان | الكمية | السعر | المبلغ',
    'شاحن سريع | 8 | 180 | 1440',
  ].join('\n');
  assert.equal(parseInvoiceOcrPages([page, other]).lines.length, 4);
});

test('unknown extra columns: known columns map, but every row is gated', () => {
  const doc = parseInvoiceOcrDocument([
    'Item | Qty | Mystery | Other | Unit Price | Amount',
    'USB Cable | 20 | x1 | y2 | 2.50 | 50.00',
  ].join('\n'));
  assert.equal(doc.lines.length, 1);
  assert.deepEqual(
    [doc.lines[0]!.name, doc.lines[0]!.quantity, doc.lines[0]!.unitCostMinor],
    ['USB Cable', 20, 250],
  );
  // Total agrees, yet the unknown columns keep it unreviewed (P1).
  assert.equal(doc.lines[0]!.reviewed, false);
  assert.match(ocrReviewProblem(doc.lines), /راجع كل سطر/);
});

test('generic pack equation: qty×pack must equal total qty', () => {
  const header = 'البيان | الكمية | عبوة | إجمالي الكمية | السعر | القيمة';
  const good = parseInvoiceOcrDocument([
    header, 'شاحن حائط | 4 | 5 | 20 | 90 | 1800',
  ].join('\n'));
  assert.equal(good.lines[0]!.quantity, 20);
  assert.equal(good.lines[0]!.reviewed, false); // owner tick still required
  const bad = parseInvoiceOcrDocument([
    header, 'شاحن حائط | 4 | 5 | 18 | 90 | 1620', // 4×5≠18 though 18×90=1620
  ].join('\n'));
  assert.equal(bad.lines[0]!.reviewed, false);
  assert.match(ocrReviewProblem(bad.lines), /راجع كل سطر/);
  // Price per pack: 4 packs × 450 = 1800, per-piece cost derived.
  const perPack = parseInvoiceOcrDocument([
    header, 'شاحن حائط | 4 | 5 | 20 | 450 | 1800',
  ].join('\n'));
  assert.equal(perPack.lines[0]!.quantity, 20);
  assert.equal(perPack.lines[0]!.unitCostMinor, 9000);
  assert.equal(perPack.lines[0]!.reviewed, false);
});

test('editing a high-confidence line blocks until owner reviews again', () => {
  const parsed = parseInvoiceOcrText('جراب 10 45 450');
  assert.equal(parsed[0]!.reviewed, false); // never auto-reviewed
  const lines = patchOcrLine(parsed, parsed[0]!.key, { reviewed: true });
  const edited = patchOcrLine(lines, lines[0]!.key, { quantity: 11 });
  assert.equal(edited[0]!.reviewed, false);
  assert.match(ocrReviewProblem(edited), /راجع كل سطر/);
});
