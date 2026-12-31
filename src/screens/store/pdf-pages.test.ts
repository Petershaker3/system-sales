import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MAX_PDF_PAGES, pdfNeedsRendering, pdfRenderScale, renderPdfPages } from './pdf-pages.ts';
import { MAX_OCR_CANVAS_DIMENSION, MAX_OCR_CANVAS_PIXELS, MAX_OCR_FILE_BYTES } from './ocr-engine.ts';

test('scanned PDF with no usable text renders pages instead of rejecting', () => {
  assert.equal(pdfNeedsRendering('', 0), true);
  assert.equal(pdfNeedsRendering('   ', 0), true);
  // Garbled text layer that parses to zero lines also renders.
  assert.equal(pdfNeedsRendering('garbled cid text', 0), true);
  assert.equal(pdfNeedsRendering('جراب 10 45', 1), false);
  assert.equal(MAX_PDF_PAGES, 10);
});

test('PDF render scale caps canvas dimension and pixels', () => {
  for (const [w, h] of [[612, 792], [5000, 7000], [20000, 1000]] as const) {
    const scale = pdfRenderScale(w, h);
    assert.ok(w * scale <= MAX_OCR_CANVAS_DIMENSION * 1.01, `${w}x${h} width`);
    assert.ok(h * scale <= MAX_OCR_CANVAS_DIMENSION * 1.01, `${w}x${h} height`);
    assert.ok(w * scale * h * scale <= MAX_OCR_CANVAS_PIXELS * 1.02, `${w}x${h} pixels`);
  }
  assert.equal(pdfRenderScale(612, 792), 2); // normal page still 2x
});

test('oversize PDF render is rejected before loading PDF.js', async () => {
  const big = new Blob([new Uint8Array(MAX_OCR_FILE_BYTES + 1)], { type: 'application/pdf' });
  await assert.rejects(renderPdfPages(big), /pdf-too-large/);
});
