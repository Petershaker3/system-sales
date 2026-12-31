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
  const img = new Image();
  await new Promise<void>((resolve, reject) => {
    img.onload = () => resolve();
    img.onerror = () => reject(new Error('image-load-failed'));
    img.src = image;
  });
  // Upscale small photos: Tesseract wants ~300dpi text.
  const scale = img.naturalWidth < 1800 ? Math.min(2.5, 1800 / Math.max(1, img.naturalWidth)) : 1;
  const width = Math.round(img.naturalWidth * scale);
  const height = Math.round(img.naturalHeight * scale);
  const canvas = document.createElement('canvas');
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
    rotated.width = width;
    rotated.height = height;
    const rctx = rotated.getContext('2d');
    if (rctx) {
      rctx.fillStyle = '#fff';
      rctx.fillRect(0, 0, width, height);
      rctx.translate(width / 2, height / 2);
      // estimateSkewDegrees reports the text tilt; correction is inverse.
      rctx.rotate((-skew * Math.PI) / 180);
      rctx.drawImage(canvas, -width / 2, -height / 2);
      return rotated.toDataURL('image/png');
    }
  }
  return canvas.toDataURL('image/png');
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
      const prepared = await preprocess(images[page]!).catch(() => images[page]!);
      if (cancelled) throw new OcrCancelled();
      const { data } = await worker.recognize(
        prepared,
        {},
        { text: true, blocks: true },
      );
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
