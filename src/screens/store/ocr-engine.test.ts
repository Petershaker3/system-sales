import assert from 'node:assert/strict';
import test from 'node:test';
import { contrastStretch, estimateSkewDegrees } from './ocr-engine.ts';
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
  assert.equal(lines[0]!.reviewed, true);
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
