import assert from 'node:assert/strict';
import test from 'node:test';
import {
  MAX_OCR_CANVAS_DIMENSION, MAX_OCR_CANVAS_PIXELS, MAX_OCR_FILE_BYTES,
  MAX_OCR_PAGES, contrastStretch, estimateSkewDegrees, ocrCanvasSize,
  ocrFileSelectionProblem, ocrImageDimensionProblem, recognizeInvoiceImages,
} from './ocr-engine.ts';
import { applyEngineConfidence, parseInvoiceOcrText } from './invoice-ocr.ts';

test('contrast stretch grayscales and spreads a washed-out photo', () => {
  const data = new Uint8ClampedArray([
    100, 100, 100, 255, 200, 200, 200, 255, 150, 150, 150, 255,
  ]);
  contrastStretch(data);
  assert.equal(data[0], 0);
  assert.equal(data[4], 255);
  assert.ok(data[8]! > 100 && data[8]! < 160);
});

test('skew estimate finds tilted text rows and leaves straight ones', () => {
  const width = 400;
  const height = 200;
  const straight = new Uint8Array(width * height).fill(255);
  const tilted = new Uint8Array(width * height).fill(255);
  for (const y0 of [40, 90, 140]) {
    for (let x = 20; x < 380; x += 1) {
      straight[y0 * width + x] = 0;
      const y = Math.round(y0 + x * Math.tan((3 * Math.PI) / 180));
      if (y < height) tilted[y * width + x] = 0;
    }
  }
  assert.equal(estimateSkewDegrees(straight, width, height), 0);
  const found = estimateSkewDegrees(tilted, width, height);
  assert.ok(Math.abs(found - 3) <= 0.5, `expected about 3, got ${found}`);
});

test('weak engine reading blocks a line whose numbers agree', () => {
  const lines = parseInvoiceOcrText('جراب Samsung A55 10 45 450');
  assert.equal(lines.length, 1);
  assert.equal(lines[0]!.reviewed, false); // owner tick always required
  const gated = applyEngineConfidence(lines, [
    { text: 'جراب Samsung A55 10 45 450', confidence: 0.4 },
  ]);
  assert.equal(gated[0]!.confidence, 0.4);
  assert.equal(gated[0]!.reviewed, false);
});

test('strong engine reading never rescues a disagreeing total', () => {
  const lines = parseInvoiceOcrText('كابل USB 10 45 999');
  const gated = applyEngineConfidence(lines, [
    { text: 'كابل USB 10 45 999', confidence: 0.99 },
  ]);
  assert.equal(gated[0]!.reviewed, false);
});

test('no engine lines at all gates everything for owner review', () => {
  const lines = parseInvoiceOcrText('جراب Samsung A55 10 45 450');
  const gated = applyEngineConfidence(lines, []);
  assert.equal(gated[0]!.reviewed, false);
});

test('strong engine reading still starts unreviewed (explicit owner tick only)', () => {
  const lines = parseInvoiceOcrText('جراب Samsung A55 10 45 450');
  const gated = applyEngineConfidence(lines, [
    { text: 'جراب Samsung A55 10 45 450', confidence: 0.99 },
  ], 'جراب Samsung A55 10 45 450', 'جراب Samsung A55 10 45 450');
  assert.equal(gated[0]!.confidence >= 0.75, true);
  assert.equal(gated[0]!.reviewed, false);
});

test('editing ocrText invalidates engine confidence; manual text never inherits', () => {
  const engineText = 'جراب Samsung A55 10 45 450';
  const edited = parseInvoiceOcrText('جراب Samsung A55 99 45 4455');
  const gated = applyEngineConfidence(edited, [
    { text: engineText, confidence: 0.99 },
  ], engineText, 'جراب Samsung A55 99 45 4455');
  // Parser heuristic only: the 0.99 engine score must not leak across.
  assert.equal(gated[0]!.confidence, edited[0]!.confidence);
  assert.equal(gated[0]!.reviewed, false);
  const manual = applyEngineConfidence(edited, [
    { text: engineText, confidence: 0.99 },
  ], null, 'جراب Samsung A55 99 45 4455');
  assert.equal(manual[0]!.confidence, edited[0]!.confidence);
});

test('file selection limits: count, size, total, type', () => {
  const img = (size: number) => ({ size, type: 'image/jpeg', name: 'a.jpg' });
  assert.equal(ocrFileSelectionProblem([img(1024)], 0), '');
  assert.match(ocrFileSelectionProblem([img(1024)], MAX_OCR_PAGES), /أقصى عدد/);
  assert.match(ocrFileSelectionProblem([img(MAX_OCR_FILE_BYTES + 1)], 0), /أكبر من/);
  assert.match(
    ocrFileSelectionProblem([img(MAX_OCR_FILE_BYTES), img(MAX_OCR_FILE_BYTES), img(1)], 0),
    /مجموع الملفات/,
  );
  assert.match(
    ocrFileSelectionProblem([{ size: 10, type: 'text/plain', name: 'x.txt' }], 0),
    /مش صورة ولا PDF/,
  );
  assert.equal(
    ocrFileSelectionProblem([{ size: 10, type: '', name: 'invoice.PDF' }], 0), '',
  );
});

test('image pixel limits and canvas cap bound memory', () => {
  assert.equal(ocrImageDimensionProblem(4000, 3000), '');
  assert.match(ocrImageDimensionProblem(12001, 100), /ضخمة/);
  assert.match(ocrImageDimensionProblem(10000, 6000), /ضخمة/); // 60MP
  assert.match(ocrImageDimensionProblem(0, 100), /ما اتقرتش/);
  const huge = ocrCanvasSize(10000, 6000);
  assert.ok(huge.width <= MAX_OCR_CANVAS_DIMENSION);
  assert.ok(huge.height <= MAX_OCR_CANVAS_DIMENSION);
  assert.ok(huge.width * huge.height <= MAX_OCR_CANVAS_PIXELS * 1.01);
  const small = ocrCanvasSize(900, 1200);
  assert.equal(small.width, 1800); // upscaled for Tesseract
  const tall = ocrCanvasSize(1000, 12000);
  assert.ok(tall.height <= MAX_OCR_CANVAS_DIMENSION);
  assert.ok(tall.width * tall.height <= MAX_OCR_CANVAS_PIXELS * 1.01);
});

test('engine refuses too many pages before loading anything', async () => {
  const run = recognizeInvoiceImages(
    Array.from({ length: MAX_OCR_PAGES + 1 }, () => 'data:image/png;base64,x'),
    () => undefined,
  );
  await assert.rejects(run.promise, /ocr-too-many-pages/);
});
