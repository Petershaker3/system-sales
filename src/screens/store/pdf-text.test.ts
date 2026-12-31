import assert from 'node:assert/strict';
import { test } from 'node:test';

import { extractPdfText, pdfContentText } from './pdf-text.ts';
import { MAX_OCR_FILE_BYTES } from './ocr-engine.ts';
import { parseInvoiceOcrText } from './invoice-ocr.ts';

test('extracts Tj/TJ text lines from a content stream', () => {
  const content = 'BT (Charger Anker 25W 8 240) Tj [(Case Samsung) 20 ( A55 12 60)] TJ ET';
  assert.equal(pdfContentText(content), 'Charger Anker 25W 8 240\nCase Samsung A55 12 60');
});

test('multi-page PDF text layer feeds the same invoice parser', async () => {
  const page = (line: string) =>
    `<< /Length ${line.length + 20} >>\nstream\nBT (${line}) Tj ET\nendstream`;
  const pdf = `%PDF-1.4\n${page('Charger Anker 8 240')}\n${page('Case Samsung A55 12 60')}\n%%EOF`;
  const text = await extractPdfText(new Blob([pdf], { type: 'application/pdf' }));
  const lines = parseInvoiceOcrText(text);
  assert.equal(lines.length, 2);
  assert.equal(lines[0]!.quantity, 8);
  assert.equal(lines[1]!.unitCostMinor, 6000);
});

test('scanned PDF with no text layer extracts nothing (OCR fallback)', async () => {
  const pdf = '%PDF-1.4\n<< /Subtype /Image >>\nstream\n\x00\x01\x02binary\nendstream\n%%EOF';
  assert.equal(await extractPdfText(new Blob([pdf])), '');
});

test('oversize PDF is rejected before reading it', async () => {
  const big = new Blob([new Uint8Array(MAX_OCR_FILE_BYTES + 1)], { type: 'application/pdf' });
  await assert.rejects(extractPdfText(big), /pdf-too-large/);
});
