// Purchase-invoice OCR draft parsing (ADR-063).
// OCR only ever produces a *draft*: lines carry a confidence, low-confidence
// lines must be explicitly reviewed, and nothing here touches stock or money.
// The reviewed lines join the ordinary receiving invoice and save through the
// same atomic, idempotent path as a hand-typed invoice.

export interface OcrLine {
  readonly key: string;
  readonly raw: string;
  readonly name: string;
  readonly barcode: string | null;
  readonly quantity: number;
  /** Unit cost in piastres. */
  readonly unitCostMinor: number;
  /** 0..1. Below LOW_CONFIDENCE the line is highlighted and gated. */
  readonly confidence: number;
  readonly reviewed: boolean;
  /** Suggested existing product, when the catalog clearly matches. */
  readonly matchedProductId: string | null;
}

export const LOW_CONFIDENCE = 0.75;

/** Arabic-Indic and Eastern digits to Latin; Arabic decimal/thousands marks too. */
export function normalizeOcrDigits(raw: string): string {
  return raw
    .replace(/[٠-٩]/g, (d) => String(d.charCodeAt(0) - 0x0660))
    .replace(/[۰-۹]/g, (d) => String(d.charCodeAt(0) - 0x06f0))
    .replace(/٫/g, '.')
    .replace(/٬/g, ',');
}

const moneyToMinor = (raw: string): number | null => {
  const cleaned = raw.replace(/,/g, '').trim();
  if (!/^\d+(?:\.\d{1,2})?$/.test(cleaned)) return null;
  const [whole, frac = ''] = cleaned.split('.');
  const minor = Number(whole) * 100 + Number(frac.padEnd(2, '0'));
  return Number.isSafeInteger(minor) ? minor : null;
};

const SKIP = /(الإجمالي|اجمالي|المجموع|\btotal\b|ضريبة|\bvat\b|فاتورة|invoice\s*no|التاريخ|\bdate\b|تليفون|\bphone\s*:)/i;

/**
 * Parse OCR text lines. Accepted shapes (Arabic or English, any digit set):
 *   «جراب سيليكون 10 × 45»   «كابل USB-C ٢٠ ٣٥٫٥٠ ٧١٠»
 *   «Charger 25W 5 180.00 900»  «6221234567890 سماعة 3 250»
 * A trailing total that disagrees with qty×cost lowers confidence instead of
 * silently trusting either number.
 */
export function parseInvoiceOcrText(text: string): OcrLine[] {
  const lines: OcrLine[] = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const raw = rawLine.trim();
    if (raw === '' || SKIP.test(normalizeOcrDigits(raw))) continue;
    const line = normalizeOcrDigits(raw).replace(/[×xX*]/g, ' × ');
    const numbers = [...line.matchAll(/\d+(?:[.,]\d+)?/g)].map((m) => m[0]);
    const barcodeMatch = line.match(/\b\d{8,14}\b/);
    const barcode = barcodeMatch ? barcodeMatch[0] : null;
    if (numbers.filter((n) => n !== barcode).length < 2) continue;
    // Qty/cost(/total) are the trailing numbers; digits inside the item name
    // («Charger 25W», «A55») stay in the name instead of becoming the quantity.
    const matches = [...line.matchAll(/\d+(?:[.,]\d+)?/g)]
      .filter((m) => m[0] !== barcode)
      .filter((m, i, all) => {
        const before = line[(m.index ?? 0) - 1] ?? ' ';
        const glued = /[A-Za-z\u0600-\u06FF]/.test(before);
        return !glued || all.length - i <= 2;
      });
    if (matches.length < 2) continue;
    const amounts = matches.slice(-3).map((m) => m[0]);
    const tailAt = matches[matches.length - amounts.length]?.index ?? line.length;
    const name = line
      .slice(0, tailAt > 0 ? tailAt : line.length)
      .replace(/\b\d{8,14}\b/g, ' ')
      .replace(/[×|:]/g, ' ')
      .replace(/\s+/g, ' ')
      .trim()
      .replace(/[-–—]+$/, '')
      .trim();
    if (name === '') continue;
    const quantity = Number(amounts[0]);
    const unitCostMinor = moneyToMinor(amounts[1]!);
    if (!Number.isInteger(quantity) || quantity < 1 || quantity > 100000) continue;
    if (unitCostMinor === null) continue;
    let confidence = barcode ? 0.92 : 0.82;
    if (amounts.length >= 3) {
      const totalMinor = moneyToMinor(amounts[2]!);
      if (totalMinor === null || Math.abs(totalMinor - quantity * unitCostMinor) > quantity) {
        confidence = 0.45; // numbers disagree: a human must look
      } else {
        confidence = Math.max(confidence, 0.95);
      }
    }
    if (/[?�]/.test(raw)) confidence = Math.min(confidence, 0.5);
    lines.push({
      key: `ocr-${lines.length}-${name}`,
      raw,
      name,
      barcode,
      quantity,
      unitCostMinor,
      confidence,
      reviewed: confidence >= LOW_CONFIDENCE,
      matchedProductId: null,
    });
  }
  return lines;
}

export interface CatalogEntry {
  readonly id: string;
  readonly name: string;
  readonly barcode: string | null;
}

const normName = (raw: string): string =>
  normalizeOcrDigits(raw).trim().replace(/\s+/g, ' ').toLocaleLowerCase('ar');

/** Exact barcode first, then exact normalized name. Never a fuzzy guess. */
export function matchOcrLines(
  lines: readonly OcrLine[],
  catalog: readonly CatalogEntry[],
): OcrLine[] {
  return lines.map((line) => {
    const byBarcode = line.barcode
      ? catalog.find((p) => p.barcode !== null && normalizeOcrDigits(p.barcode) === line.barcode)
      : undefined;
    const byName = catalog.find((p) => normName(p.name) === normName(line.name));
    const hit = byBarcode ?? byName;
    // A catalog hit only suggests which product this is. It says nothing
    // about whether OCR read the quantity/cost correctly, so it must never
    // raise confidence or mark the line reviewed (review P1).
    return hit ? { ...line, matchedProductId: hit.id } : line;
  });
}

/** Why these OCR lines may not join the invoice yet, or ''. */
export function ocrReviewProblem(lines: readonly OcrLine[]): string {
  if (lines.length === 0) return 'مفيش سطور مقروءة من الفاتورة.';
  const low = lines.filter((l) => l.confidence < LOW_CONFIDENCE && !l.reviewed);
  if (low.length > 0) {
    return `راجع السطور المميزة الأول (${low.length}) — القراءة مش متأكدة منها.`;
  }
  for (const line of lines) {
    if (line.name.trim() === '' || line.quantity < 1 || line.unitCostMinor < 0) {
      return `سطر «${line.raw}» ناقص أو غلط.`;
    }
  }
  return '';
}

/**
 * Apply an owner edit to one OCR line. Any content edit (name, quantity,
 * cost, barcode, catalog match) resets `reviewed`: the owner reviewed the
 * old values, not these. Only an explicit reviewed-only patch can set it.
 */
export function patchOcrLine(
  lines: readonly OcrLine[],
  key: string,
  patch: Partial<OcrLine>,
): OcrLine[] {
  const contentEdit = Object.keys(patch).some((field) => field !== 'reviewed');
  return lines.map((line) =>
    line.key === key
      ? { ...line, ...patch, reviewed: contentEdit ? false : (patch.reviewed ?? line.reviewed) }
      : line,
  );
}
