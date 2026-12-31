// Scanned-PDF page rendering (ADR-063). A supplier PDF may be a scan with
// no usable text layer: that is never a rejection. Pages render to images
// beside the draft for owner review and the OCR engine. PDF.js is
// lazy-loaded only on this path, so POS startup and bundle stay untouched.
// Intake is bounded (review P1): file size, page count and canvas pixels
// are capped, and every canvas/page/document is freed in `finally`.

import {
  MAX_OCR_CANVAS_DIMENSION,
  MAX_OCR_CANVAS_PIXELS,
  MAX_OCR_FILE_BYTES,
  MAX_OCR_PAGES,
} from './ocr-engine.ts';

export const MAX_PDF_PAGES = MAX_OCR_PAGES;

/** Render when text extraction produced nothing the parser can use. */
export function pdfNeedsRendering(extractedText: string, parsedLineCount: number): boolean {
  return extractedText.trim() === '' || parsedLineCount === 0;
}

/** Render scale capped by canvas dimension + total pixels (pure). */
export function pdfRenderScale(pageWidth: number, pageHeight: number): number {
  const w = Math.max(1, pageWidth);
  const h = Math.max(1, pageHeight);
  return Math.max(0.1, Math.min(
    2,
    MAX_OCR_CANVAS_DIMENSION / w,
    MAX_OCR_CANVAS_DIMENSION / h,
    Math.sqrt(MAX_OCR_CANVAS_PIXELS / (w * h)),
  ));
}

export interface RenderedPdf {
  readonly pages: string[];
  readonly totalPages: number;
  /** True when the PDF had more pages than the cap allowed rendering. */
  readonly truncated: boolean;
}

/**
 * Render up to `maxPages` pages (never more than MAX_PDF_PAGES) to PNG
 * data URLs for OCR/review. Browser/WebView only (canvas); throws a
 * plain error the wizard shows.
 */
export async function renderPdfPages(
  file: Blob, maxPages: number = MAX_PDF_PAGES,
): Promise<RenderedPdf> {
  if (file.size > MAX_OCR_FILE_BYTES) throw new Error('pdf-too-large');
  const cap = Math.max(0, Math.min(MAX_PDF_PAGES, Math.floor(maxPages)));
  if (cap === 0) return { pages: [], totalPages: 0, truncated: true };
  const pdfjs = await import('pdfjs-dist');
  const workerUrl = (await import('pdfjs-dist/build/pdf.worker.min.mjs?url')).default;
  pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;
  const data = new Uint8Array(await file.arrayBuffer());
  const loading = pdfjs.getDocument({ data });
  let doc: Awaited<typeof loading.promise> | null = null;
  try {
    doc = await loading.promise;
    const pages: string[] = [];
    const count = Math.min(doc.numPages, cap);
    for (let pageNo = 1; pageNo <= count; pageNo += 1) {
      const page = await doc.getPage(pageNo);
      const canvas = document.createElement('canvas');
      try {
        const base = page.getViewport({ scale: 1 });
        const viewport = page.getViewport({ scale: pdfRenderScale(base.width, base.height) });
        canvas.width = Math.ceil(viewport.width);
        canvas.height = Math.ceil(viewport.height);
        const context = canvas.getContext('2d');
        if (!context) throw new Error('canvas unavailable');
        await page.render({ canvasContext: context, viewport }).promise;
        pages.push(canvas.toDataURL('image/png'));
      } finally {
        canvas.width = 0;
        canvas.height = 0;
        page.cleanup();
      }
    }
    return { pages, totalPages: doc.numPages, truncated: doc.numPages > count };
  } finally {
    await doc?.destroy().catch(() => undefined);
    await loading.destroy().catch(() => undefined);
  }
}
