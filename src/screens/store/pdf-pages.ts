// Scanned-PDF page rendering (ADR-063). A supplier PDF may be a scan with
// no usable text layer: that is never a rejection. Pages render to images
// beside the draft for owner review and the OCR engine phase. PDF.js is
// lazy-loaded only on this path, so POS startup and bundle stay untouched.

export const MAX_PDF_PAGES = 10;

/** Render when text extraction produced nothing the parser can use. */
export function pdfNeedsRendering(extractedText: string, parsedLineCount: number): boolean {
  return extractedText.trim() === '' || parsedLineCount === 0;
}

/**
 * Render up to MAX_PDF_PAGES pages to PNG data URLs at 2x for OCR/review.
 * Browser/WebView only (canvas); throws a plain error the wizard shows.
 */
export async function renderPdfPages(file: Blob): Promise<string[]> {
  const pdfjs = await import('pdfjs-dist');
  const workerUrl = (await import('pdfjs-dist/build/pdf.worker.min.mjs?url')).default;
  pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;
  const data = new Uint8Array(await file.arrayBuffer());
  const doc = await pdfjs.getDocument({ data }).promise;
  const pages: string[] = [];
  const count = Math.min(doc.numPages, MAX_PDF_PAGES);
  for (let pageNo = 1; pageNo <= count; pageNo += 1) {
    const page = await doc.getPage(pageNo);
    const viewport = page.getViewport({ scale: 2 });
    const canvas = document.createElement('canvas');
    canvas.width = Math.ceil(viewport.width);
    canvas.height = Math.ceil(viewport.height);
    const context = canvas.getContext('2d');
    if (!context) throw new Error('canvas unavailable');
    await page.render({ canvasContext: context, viewport }).promise;
    pages.push(canvas.toDataURL('image/png'));
  }
  await doc.destroy();
  return pages;
}
