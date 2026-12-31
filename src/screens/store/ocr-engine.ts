// Bundled Tesseract OCR (ADR-063): ara+eng, fully offline after install.
// Worker, WASM core and traineddata are emitted into dist/ocr/ by the Vite
// plugin in vite.config.ts — no CDN is ever contacted. The engine only
// produces text + per-line confidence; parsing and every owner-review gate
// stay in invoice-ocr.ts, unchanged.

export interface EngineLine {
  readonly text: string;
  /** 0..1 engine confidence for this text line. */
  readonly confidence: number;
}

export interface EnginePage {
  readonly text: string;
  readonly confidence: number;
  readonly lines: EngineLine[];
}

export interface OcrProgress {
  readonly status: string;
  /** 0..1 across all pages. */
  readonly progress: number;
  readonly page: number;
  readonly pages: number;
}


/** Hard intake limits (review P1): a huge photo/PDF must never hang or
 * OOM the shop computer. Enforced before reading/decoding where possible
 * and again inside the engine, so no caller can bypass them. */
export const MAX_OCR_PAGES = 10;
export const MAX_OCR_FILE_BYTES = 20 * 1024 * 1024;
export const MAX_OCR_TOTAL_BYTES = 40 * 1024 * 1024;
export const MAX_OCR_IMAGE_PIXELS = 50_000_000;
export const MAX_OCR_IMAGE_DIMENSION = 12_000;
export const MAX_OCR_CANVAS_PIXELS = 12_000_000;
export const MAX_OCR_CANVAS_DIMENSION = 4_000;
/** Data-URL length cap per page (~20 MiB binary, base64-inflated). */
export const MAX_OCR_IMAGE_DATA_CHARS = 28_000_000;

export interface OcrFileMeta { readonly size: number; readonly type: string; readonly name: string }

/** Arabic problem for a file selection, or '' when it may proceed. */
export function ocrFileSelectionProblem(
  files: readonly OcrFileMeta[], existingPages: number,
): string {
  if (files.length === 0) return '';
  if (existingPages + files.length > MAX_OCR_PAGES) {
    return `أقصى عدد صفحات للفاتورة ${MAX_OCR_PAGES} — شيل الزيادة وجرّب تاني.`;
  }
  let total = 0;
  for (const file of files) {
    const isPdf = file.type === 'application/pdf' || file.name.toLowerCase().endsWith('.pdf');
    if (!isPdf && !file.type.startsWith('image/')) {
      return `«${file.name}» مش صورة ولا PDF — اختار صورة فاتورة أو ملف PDF.`;
    }
    if (file.size <= 0) return `«${file.name}» فاضي — اختار ملف تاني.`;
    if (file.size > MAX_OCR_FILE_BYTES) {
      return `«${file.name}» أكبر من ${Math.round(MAX_OCR_FILE_BYTES / 1024 / 1024)} ميجا — صغّر الصورة أو قسّم الـPDF.`;
    }
    total += file.size;
  }
  if (total > MAX_OCR_TOTAL_BYTES) {
    return `مجموع الملفات أكبر من ${Math.round(MAX_OCR_TOTAL_BYTES / 1024 / 1024)} ميجا — اختار صفحات أقل.`;
  }
  return '';
}

/** Arabic problem for decoded image dimensions, or ''. */
export function ocrImageDimensionProblem(width: number, height: number): string {
  if (!Number.isFinite(width) || !Number.isFinite(height) || width < 1 || height < 1) {
    return 'الصورة ما اتقرتش — جرّب صورة تانية.';
  }
  if (width > MAX_OCR_IMAGE_DIMENSION || height > MAX_OCR_IMAGE_DIMENSION
    || width * height > MAX_OCR_IMAGE_PIXELS) {
    return 'الصورة ضخمة زيادة — صوّرها بدقة أقل أو صغّرها وجرّب تاني.';
  }
  return '';
}

/**
 * Canvas size for OCR: small photos upscale toward ~1800px wide for
 * Tesseract, large ones downscale; either way the canvas is capped by
 * dimension and total pixels so memory stays bounded.
 */
export function ocrCanvasSize(width: number, height: number): { width: number; height: number } {
  const safeW = Math.max(1, Math.round(width));
  const safeH = Math.max(1, Math.round(height));
  let scale = safeW < 1800 ? Math.min(2.5, 1800 / safeW) : 1;
  scale = Math.min(
    scale,
    MAX_OCR_CANVAS_DIMENSION / safeW,
    MAX_OCR_CANVAS_DIMENSION / safeH,
    Math.sqrt(MAX_OCR_CANVAS_PIXELS / (safeW * safeH)),
  );
  return {
    width: Math.max(1, Math.round(safeW * scale)),
    height: Math.max(1, Math.round(safeH * scale)),
  };
}

export class OcrCancelled extends Error {
  constructor() { super('ocr-cancelled'); }
}

/** Contrast-stretch grayscale in place on RGBA pixels (pure, testable). */
export function contrastStretch(data: Uint8ClampedArray): void {
  let lo = 255;
  let hi = 0;
  for (let i = 0; i < data.length; i += 4) {
    const g = Math.round(0.299 * data[i]! + 0.587 * data[i + 1]! + 0.114 * data[i + 2]!);
    data[i] = data[i + 1] = data[i + 2] = g;
    if (g < lo) lo = g;
    if (g > hi) hi = g;
  }
  if (hi - lo < 30) return; // already flat; stretching would amplify noise
  const scale = 255 / (hi - lo);
  for (let i = 0; i < data.length; i += 4) {
    const v = Math.max(0, Math.min(255, Math.round((data[i]! - lo) * scale)));
    data[i] = data[i + 1] = data[i + 2] = v;
  }
}

/**
 * Estimate skew (-6..6 degrees) by projection profile on a downscaled
 * binarized copy: the angle whose row sums vary most is the text baseline.
 * Pure over a grayscale buffer so it is unit-testable without a canvas.
 */
export function estimateSkewDegrees(
  gray: Uint8Array, width: number, height: number,
): number {
  const step = Math.max(1, Math.floor(Math.max(width, height) / 400));
  const pts: Array<[number, number]> = [];
  for (let y = 0; y < height; y += step) {
    for (let x = 0; x < width; x += step) {
      if (gray[y * width + x]! < 140) pts.push([x, y]);
    }
  }
  if (pts.length < 200) return 0;
  let best = 0;
  let bestScore = -1;
  for (let deg = -6; deg <= 6; deg += 0.5) {
    const rad = (deg * Math.PI) / 180;
    const sin = Math.sin(rad);
    const cos = Math.cos(rad);
    const rows = new Map<number, number>();
    for (const [x, y] of pts) {
      const row = Math.round((y * cos - x * sin) / step);
      rows.set(row, (rows.get(row) ?? 0) + 1);
    }
    let score = 0;
    for (const count of rows.values()) score += count * count;
    if (score > bestScore) { bestScore = score; best = deg; }
  }
  return Math.abs(best) < 0.5 ? 0 : best;
}

async function preprocess(image: string): Promise<string> {
  if (image.length > MAX_OCR_IMAGE_DATA_CHARS) throw new Error('ocr-image-too-large');
  const img = new Image();
  try {
    await new Promise<void>((resolve, reject) => {
      img.onload = () => resolve();
      img.onerror = () => reject(new Error('image-load-failed'));
      img.src = image;
    });
    if (ocrImageDimensionProblem(img.naturalWidth, img.naturalHeight) !== '') {
      throw new Error('ocr-image-too-large');
    }
    const { width, height } = ocrCanvasSize(img.naturalWidth, img.naturalHeight);
    const canvas = document.createElement('canvas');
    try {
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext('2d');
      if (!ctx) return image;
      ctx.fillStyle = '#fff';
      ctx.fillRect(0, 0, width, height);
      ctx.drawImage(img, 0, 0, width, height);
      const frame = ctx.getImageData(0, 0, width, height);
      contrastStretch(frame.data);
      ctx.putImageData(frame, 0, 0);
      const gray = new Uint8Array(width * height);
      for (let i = 0, p = 0; i < frame.data.length; i += 4, p += 1) gray[p] = frame.data[i]!;
      const skew = estimateSkewDegrees(gray, width, height);
      if (skew !== 0) {
        const rotated = document.createElement('canvas');
        try {
          rotated.width = width;
          rotated.height = height;
          const rctx = rotated.getContext('2d');
          if (rctx) {
            rctx.fillStyle = '#fff';
            rctx.fillRect(0, 0, width, height);
            rctx.translate(width / 2, height / 2);
            rctx.rotate((-skew * Math.PI) / 180);
            rctx.drawImage(canvas, -width / 2, -height / 2);
            return rotated.toDataURL('image/png');
          }
        } finally {
          rotated.width = 0;
          rotated.height = 0;
        }
      }
      return canvas.toDataURL('image/png');
    } finally {
      canvas.width = 0;
      canvas.height = 0;
    }
  } finally {
    img.onload = null;
    img.onerror = null;
    img.src = '';
  }
}

const asset = (path: string): string =>
  new URL(path, document.baseURI).toString();

async function simdSupported(): Promise<boolean> {
  try {
    // Minimal SIMD probe module (v128.const + drop).
    const bytes = new Uint8Array([
      0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123,
      3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0, 253, 15, 253, 98, 11,
    ]);
    return WebAssembly.validate(bytes);
  } catch {
    return false;
  }
}

interface TesseractWorker {
  setParameters(params: Record<string, string>): Promise<unknown>;
  recognize(image: string, options?: object, output?: object): Promise<{
    data: {
      text: string;
      confidence: number;
      blocks?: Array<{
        paragraphs: Array<{
          lines: Array<{ text: string; confidence: number }>;
        }>;
      }> | null;
    };
  }>;
  terminate(): Promise<unknown>;
}

/**
 * Recognize invoice images (data URLs: photo, gallery, rendered PDF pages)
 * one page at a time. `cancel()` terminates the worker; the promise then
 * rejects with OcrCancelled and no partial text is applied by callers.
 */
export function recognizeInvoiceImages(
  images: readonly string[],
  onProgress: (progress: OcrProgress) => void,
): { promise: Promise<EnginePage[]>; cancel: () => void } {
  let worker: TesseractWorker | null = null;
  let cancelled = false;
  const promise = (async (): Promise<EnginePage[]> => {
    if (images.length > MAX_OCR_PAGES) throw new Error('ocr-too-many-pages');
    let totalChars = 0;
    for (const image of images) {
      if (image.length > MAX_OCR_IMAGE_DATA_CHARS) throw new Error('ocr-image-too-large');
      totalChars += image.length;
    }
    if (totalChars > MAX_OCR_IMAGE_DATA_CHARS * 2) throw new Error('ocr-images-too-large');
    const tesseract = await import('tesseract.js');
    const createWorker = (tesseract as { createWorker: unknown }).createWorker as (
      langs: string[], oem: number, options: object,
    ) => Promise<TesseractWorker>;
    const core = (await simdSupported())
      ? 'ocr/core/tesseract-core-simd-lstm.wasm.js'
      : 'ocr/core/tesseract-core-lstm.wasm.js';
    let page = 0;
    worker = await createWorker(['ara', 'eng'], 1, {
      workerPath: asset('ocr/worker.min.js'),
      corePath: asset(core),
      langPath: asset('ocr/lang'),
      cacheMethod: 'none',
      gzip: true,
      workerBlobURL: false,
      logger: (m: { status: string; progress: number }) => {
        if (cancelled) return;
        onProgress({
          status: m.status,
          progress: images.length === 0 ? 1
            : (page + Math.min(1, Math.max(0, m.progress))) / images.length,
          page: page + 1,
          pages: images.length,
        });
      },
    });
    if (cancelled) throw new OcrCancelled();
    // Single uniform block keeps invoice rows together (auto fragments
    // RTL tables into columns); interword spaces preserve column gaps.
    await worker.setParameters({
      tessedit_pageseg_mode: '6',
      preserve_interword_spaces: '1',
      user_defined_dpi: '300',
    }).catch(() => undefined);
    const pages: EnginePage[] = [];
    for (page = 0; page < images.length; page += 1) {
      if (cancelled) throw new OcrCancelled();
      const prepared = await preprocess(images[page]!).catch((err: unknown) => {
        if (cancelled) throw new OcrCancelled();
        if (err instanceof Error && err.message.startsWith('ocr-image')) throw err;
        return images[page]!;
      });
      if (cancelled) throw new OcrCancelled();
      let data: Awaited<ReturnType<TesseractWorker['recognize']>>['data'];
      try {
        ({ data } = await worker.recognize(
          prepared,
          {},
          { text: true, blocks: true },
        ));
      } catch (err) {
        // Terminate-on-cancel rejects recognize; that is a cancel, not a failure.
        if (cancelled) throw new OcrCancelled();
        throw err;
      }
      if (cancelled) throw new OcrCancelled();
      const lines: EngineLine[] = [];
      for (const block of data.blocks ?? []) {
        for (const paragraph of block.paragraphs) {
          for (const line of paragraph.lines) {
            const text = line.text.trim();
            if (text !== '') {
              lines.push({ text, confidence: Math.max(0, Math.min(1, line.confidence / 100)) });
            }
          }
        }
      }
      pages.push({
        text: data.text,
        confidence: Math.max(0, Math.min(1, data.confidence / 100)),
        lines,
      });
    }
    return pages;
  })().finally(async () => {
    const current = worker;
    worker = null;
    await current?.terminate().catch(() => undefined);
  });
  return {
    promise,
    cancel: () => {
      cancelled = true;
      const current = worker;
      void current?.terminate().catch(() => undefined);
    },
  };
}
