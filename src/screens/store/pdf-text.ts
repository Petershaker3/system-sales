// Minimal PDF text-layer extraction for purchase invoices (ADR-063).
// Supplier PDFs usually carry a real text layer; extracting it beats OCR.
// Scanned PDFs (no text layer) fall back to the photo/OCR path in the wizard.
// No dependency: FlateDecode streams inflate via DecompressionStream.
// Bounded intake (review P1): oversize files and zip-bomb text layers
// are rejected/capped before they can hang the shop computer.

import { MAX_OCR_FILE_BYTES } from './ocr-engine.ts';

export const MAX_PDF_TEXT_CHARS = 1_000_000;
const MAX_PDF_STREAMS = 64;

function decodePdfString(raw: string): string {
  return raw.replace(/\\([nrtbf()\\])/g, (_m, c: string) =>
    ({ n: '\n', r: '\r', t: '\t', b: '\b', f: '\f', '(': '(', ')': ')', '\\': '\\' })[c] ?? c);
}

/** Text shown by Tj / TJ operators in one content stream, line per operator. */
export function pdfContentText(content: string): string {
  const lines: string[] = [];
  for (const m of content.matchAll(/\((?:\\.|[^()\\])*\)\s*Tj|\[(?:[^\]])*\]\s*TJ/g)) {
    const parts = [...m[0].matchAll(/\((?:\\.|[^()\\])*\)/g)]
      .map((p) => decodePdfString(p[0].slice(1, -1)));
    const line = parts.join('').trim();
    if (line) lines.push(line);
  }
  return lines.join('\n');
}

async function inflate(bytes: Uint8Array): Promise<string> {
  const stream = new Blob([bytes as BlobPart]).stream()
    .pipeThrough(new DecompressionStream('deflate'));
  const reader = stream.getReader();
  const decoder = new TextDecoder();
  let out = '';
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      out += decoder.decode(value, { stream: true });
      if (out.length > MAX_PDF_TEXT_CHARS) throw new Error('pdf-text-too-large');
    }
    out += decoder.decode();
    return out;
  } finally {
    await reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
}

/** All pages' text layer, page by page. '' when the PDF is a pure scan. */
export async function extractPdfText(file: Blob): Promise<string> {
  if (file.size > MAX_OCR_FILE_BYTES) throw new Error('pdf-too-large');
  const buf = new Uint8Array(await file.arrayBuffer());
  const latin = new TextDecoder('latin1').decode(buf);
  const pages: string[] = [];
  let streams = 0;
  let totalChars = 0;
  for (const m of latin.matchAll(/stream\r?\n([\s\S]*?)\r?\nendstream/g)) {
    streams += 1;
    if (streams > MAX_PDF_STREAMS) break;
    const body = m[1]!;
    let text = pdfContentText(body);
    if (!text) {
      try {
        const start = latin.indexOf(body);
        text = pdfContentText(await inflate(buf.slice(start, start + body.length)));
      } catch (err) {
        if (err instanceof Error && err.message === 'pdf-text-too-large') throw err;
        /* not a flate stream */
      }
    }
    if (text) {
      totalChars += text.length;
      if (totalChars > MAX_PDF_TEXT_CHARS) throw new Error('pdf-text-too-large');
      pages.push(text);
    }
  }
  return pages.join('\n\f\n'); // page break: multi-page merge drops repeated headers
}
