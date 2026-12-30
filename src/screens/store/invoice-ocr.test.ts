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
  assert.match(ocrReviewProblem(lines), /راجع السطور/);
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
  assert.equal(lines.every((l) => l.confidence >= 0.75), true);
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
  assert.match(ocrReviewProblem(matched), /راجع السطور/);
});

test('editing a reviewed OCR line resets reviewed until owner reviews again', () => {
  const lines = parseInvoiceOcrText('جراب 10 45 999');
  const reviewed = patchOcrLine(lines, lines[0]!.key, { reviewed: true });
  assert.equal(ocrReviewProblem(reviewed), '');
  const edited = patchOcrLine(reviewed, lines[0]!.key, { quantity: 11 });
  assert.equal(edited[0]!.reviewed, false);
  assert.match(ocrReviewProblem(edited), /راجع السطور/);
  const editedWithReviewed = patchOcrLine(reviewed, lines[0]!.key, { unitCostMinor: 4600, reviewed: true });
  assert.equal(editedWithReviewed[0]!.reviewed, false);
});
