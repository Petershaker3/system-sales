// Minimal PDF text-layer extraction for purchase invoices (ADR-063).
// Supplier PDFs usually carry a real text layer; extracting it beats OCR.
// Scanned PDFs (no text layer) fall back to the photo/OCR path in the wizard.
// No dependency: FlateDecode streams inflate via DecompressionStream.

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
  return new Response(stream).text();
}

/** All pages' text layer, page by page. '' when the PDF is a pure scan. */
export async function extractPdfText(file: Blob): Promise<string> {
  const buf = new Uint8Array(await file.arrayBuffer());
  const latin = new TextDecoder('latin1').decode(buf);
  const pages: string[] = [];
  for (const m of latin.matchAll(/stream\r?\n([\s\S]*?)\r?\nendstream/g)) {
    const body = m[1]!;
    let text = pdfContentText(body);
    if (!text) {
      try {
        const start = latin.indexOf(body);
        text = pdfContentText(await inflate(buf.slice(start, start + body.length)));
      } catch { /* not a flate stream */ }
    }
    if (text) pages.push(text);
  }
  return pages.join('\n\f\n'); // page break: multi-page merge drops repeated headers
}
