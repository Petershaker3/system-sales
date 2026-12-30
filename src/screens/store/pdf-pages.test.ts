import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MAX_PDF_PAGES, pdfNeedsRendering } from './pdf-pages.ts';

test('scanned PDF with no usable text renders pages instead of rejecting', () => {
  assert.equal(pdfNeedsRendering('', 0), true);
  assert.equal(pdfNeedsRendering('   ', 0), true);
  // Garbled text layer that parses to zero lines also renders.
  assert.equal(pdfNeedsRendering('garbled cid text', 0), true);
  assert.equal(pdfNeedsRendering('جراب 10 45', 1), false);
  assert.equal(MAX_PDF_PAGES, 10);
});
