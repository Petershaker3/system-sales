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
  /** Supplier-table row number (م), when the layout carries one. */
  readonly rowIndex?: number | null;
  readonly unit?: string | null;
  /** عبوة: pieces per pack, when stated. */
  readonly packQuantity?: number | null;
  /** إجمالي: total pieces; `quantity` already carries this for stock. */
  readonly totalQuantity?: number | null;
  /** القيمة: line value in piastres, for qty×price=value validation. */
  readonly lineValueMinor?: number | null;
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
  let cleaned = raw.replace(/\s/g, '').trim();
  // Supplier tables write Arabic-Indic decimals as «٢٥٠,٠٠»: a trailing
  // comma + 1-2 digits is the decimal mark, not a thousands separator.
  // «1,250.00» / «1,250» keep the comma as thousands.
  if (/^\d+,\d{1,2}$/.test(cleaned)) cleaned = cleaned.replace(',', '.');
  else cleaned = cleaned.replace(/,/g, '');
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
  if (isSupplierTableText(text)) return parseInvoiceOcrDocument(text).lines;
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

// ---------------------------------------------------------------------------
// Supplier RTL table layout (trained on one real format, synthetic fixtures):
//   م | اسم الصنف | وحدة عدد | الكمية | عبوة | إجمالي | السعر | القيمة
// Name on the right, value on the left; Arabic-Indic digits with «,00»
// decimals; English model codes inside Arabic names; names wrap over two
// lines; header carries invoice number/date/supplier/customer; page 1/2
// repeats the header. OCR may emit the row in logical RTL order (م first)
// or visual LTR order (القيمة first) — both are accepted, and the
// qty×price=value equation decides whether the reading is trustworthy.
// ---------------------------------------------------------------------------

export interface InvoiceOcrHeader {
  readonly documentRef: string | null;
  readonly purchaseDate: string | null;
  readonly supplierName: string | null;
  readonly customerName: string | null;
  readonly page: number | null;
  readonly pageCount: number | null;
  /** A later page named a different invoice number. */
  readonly headerConflict: boolean;
}

export interface InvoiceOcrDocument {
  readonly header: InvoiceOcrHeader;
  readonly lines: OcrLine[];
}

const EMPTY_HEADER: InvoiceOcrHeader = {
  documentRef: null, purchaseDate: null, supplierName: null,
  customerName: null, page: null, pageCount: null, headerConflict: false,
};

export function isSupplierTableText(text: string): boolean {
  const normalized = normalizeOcrDigits(text);
  return normalized.includes('اسم الصنف') && normalized.includes('القيمة');
}

const cellInt = (raw: string): number | null => {
  const cleaned = normalizeOcrDigits(raw).replace(/[\s,]/g, '');
  return /^\d+$/.test(cleaned) ? Number(cleaned) : null;
};

const splitCells = (raw: string): string[] =>
  normalizeOcrDigits(raw)
    .split(/\||\t| {2,}/)
    .map((cell) => cell.trim())
    .filter((cell) => cell !== '');

function extractHeader(text: string, into: InvoiceOcrHeader): InvoiceOcrHeader {
  const normalized = normalizeOcrDigits(text);
  let header = { ...into };
  const ref = normalized.match(/رقم\s*(?:الفاتورة)?\s*[:：]?\s*([A-Za-z0-9][A-Za-z0-9\-/]*)/);
  if (ref) {
    if (header.documentRef && header.documentRef !== ref[1]) {
      header = { ...header, headerConflict: true };
    } else if (!header.documentRef) {
      header = { ...header, documentRef: ref[1]! };
    }
  }
  const date = normalized.match(/(\d{4})[/-](\d{1,2})[/-](\d{1,2})|(\d{1,2})[/-](\d{1,2})[/-](\d{4})/);
  if (date && !header.purchaseDate) {
    const [y, m, d] = date[1]
      ? [date[1], date[2]!, date[3]!]
      : [date[6]!, date[5]!, date[4]!];
    header = {
      ...header,
      purchaseDate: `${y}-${m.padStart(2, '0')}-${d.padStart(2, '0')}`,
    };
  }
  const supplier = normalized.match(/(?:اسم\s*)?المورد\s*[:：]\s*([^\n|]+)/)
    ?? normalized.match(/البائع\s*[:：]\s*([^\n|]+)/);
  if (supplier && !header.supplierName) {
    header = { ...header, supplierName: supplier[1]!.trim() };
  }
  const customer = normalized.match(/(?:اسم\s*)?العميل\s*[:：]\s*([^\n|]+)/);
  if (customer && !header.customerName) {
    header = { ...header, customerName: customer[1]!.trim() };
  }
  const page = normalized.match(/صفحة\s*(\d+)\s*(?:من|\/)\s*(\d+)/)
    ?? normalized.match(/\bpage\s*(\d+)\s*(?:of|\/)\s*(\d+)/i);
  if (page) {
    header = {
      ...header,
      page: header.page ?? Number(page[1]),
      pageCount: Number(page[2]),
    };
  }
  return header;
}

interface TableRowParts {
  rowIndex: number | null;
  name: string;
  unit: string | null;
  qty: number | null;
  pack: number | null;
  totalQty: number | null;
  priceMinor: number | null;
  valueMinor: number | null;
  wrapped: boolean;
}

/** Map 8 cells (either order) to parts; null when the shape is not a row. */
function tableRowParts(cells: string[], visualOrder: boolean): TableRowParts | null {
  if (cells.length < 7) return null;
  const ordered = visualOrder ? [...cells].reverse() : cells;
  // Extra cells belong to a wrapped/multi-cell name between index and unit.
  const tail = ordered.slice(-6);
  const head = ordered.slice(0, ordered.length - 6);
  const rowIndex = head.length > 0 ? cellInt(head[0]!) : null;
  const nameCells = rowIndex !== null ? head.slice(1) : head;
  const name = nameCells.join(' ').replace(/\s+/g, ' ').trim();
  if (name === '' || /اسم الصنف/.test(name)) return null;
  const [unit, qtyRaw, packRaw, totalRaw, priceRaw, valueRaw] = tail as
    [string, string, string, string, string, string];
  return {
    rowIndex,
    name,
    unit: unit === '' ? null : unit,
    qty: cellInt(qtyRaw),
    pack: cellInt(packRaw),
    totalQty: cellInt(totalRaw),
    priceMinor: moneyToMinor(priceRaw),
    valueMinor: moneyToMinor(valueRaw),
    wrapped: false,
  };
}

function partsToLine(parts: TableRowParts, raw: string, seq: number): OcrLine | null {
  const totalQty = parts.totalQty ?? parts.qty;
  if (totalQty === null || totalQty < 1 || parts.priceMinor === null) return null;
  const qty = parts.qty ?? totalQty;
  const pack = parts.pack ?? 1;
  let unitCostMinor = parts.priceMinor;
  let confidence = 0.5;
  const value = parts.valueMinor;
  const close = (a: number, b: number) => Math.abs(a - b) <= Math.max(qty, totalQty);
  if (value !== null && close(totalQty * parts.priceMinor, value)) {
    // إجمالي × السعر = القيمة: price is per piece.
    confidence = 0.95;
  } else if (
    value !== null && pack > 1 && close(qty * parts.priceMinor, value)
    && parts.priceMinor % pack === 0
  ) {
    // الكمية × سعر العبوة = القيمة: derive per-piece cost.
    unitCostMinor = parts.priceMinor / pack;
    confidence = 0.85;
  } else {
    confidence = 0.45; // qty×price≠value: a human must look
  }
  if (parts.totalQty !== null && parts.qty !== null && totalQty !== qty * pack) {
    // إجمالي disagrees with الكمية×عبوة (duplicate columns should agree).
    confidence = Math.min(confidence, 0.6);
  }
  if (parts.wrapped) confidence = Math.min(confidence, 0.7);
  return {
    key: `ocr-table-${parts.rowIndex ?? seq}-${parts.name}`,
    raw,
    name: parts.name,
    barcode: null,
    quantity: totalQty,
    unitCostMinor,
    confidence,
    reviewed: confidence >= LOW_CONFIDENCE,
    matchedProductId: null,
    rowIndex: parts.rowIndex,
    unit: parts.unit,
    packQuantity: parts.pack,
    totalQuantity: parts.totalQty,
    lineValueMinor: parts.valueMinor,
  };
}

const TABLE_FOOTER = /(الإجمالي العام|اجمالي الفاتورة|المجموع|ضريبة|الخصم|المدفوع|الباقي)/;

/** Parse one or more pages (`\f` separated) of the supplier RTL table. */
export function parseInvoiceOcrDocument(text: string): InvoiceOcrDocument {
  if (!isSupplierTableText(text)) {
    return {
      header: extractHeader(text, { ...EMPTY_HEADER }),
      lines: parseInvoiceOcrText(text),
    };
  }
  return parseInvoiceOcrPages(text.split('\f'));
}

/**
 * Merge pages of one invoice: repeated page/table headers are dropped,
 * rows keep page order, and an accidentally repeated page does not
 * duplicate its rows (same م + name + qty + value).
 */
export function parseInvoiceOcrPages(pages: readonly string[]): InvoiceOcrDocument {
  let header: InvoiceOcrHeader = { ...EMPTY_HEADER };
  const lines: OcrLine[] = [];
  const seenRows = new Set<string>();

  for (const pageText of pages) {
    header = extractHeader(pageText, header);
    let inTable = false;
    let visualOrder = false;
    let pending: { rowIndex: number | null; name: string } | null = null;

    for (const rawLine of pageText.split(/\r?\n/)) {
      const raw = rawLine.trim();
      if (raw === '') continue;
      const normalized = normalizeOcrDigits(raw);
      if (normalized.includes('اسم الصنف') && normalized.includes('القيمة')) {
        inTable = true;
        visualOrder = normalized.indexOf('القيمة') < normalized.indexOf('اسم الصنف');
        pending = null;
        continue;
      }
      if (!inTable) continue;
      if (TABLE_FOOTER.test(normalized) && !raw.includes('|')) continue;

      const cells = splitCells(raw);
      // Wrapped name, first half: «٣ | جراب حماية شفاف» then the rest next line.
      if (cells.length === 2 && cellInt(cells[0]!) !== null && !/^\d/.test(cells[1]!)) {
        pending = { rowIndex: cellInt(cells[0]!), name: cells[1]! };
        continue;
      }
      let parts = pending ? null : tableRowParts(cells, visualOrder);
      if (!parts && pending && cells.length >= 6) {
        // Continuation line: name tail + unit/qty/pack/total/price/value.
        const joined = visualOrder
          ? [...cells, pending.name, String(pending.rowIndex ?? '')]
          : [String(pending.rowIndex ?? ''), pending.name, ...cells];
        parts = tableRowParts(joined.filter((c) => c !== ''), visualOrder);
        if (parts) parts = { ...parts, wrapped: true };
        pending = null;
      }
      if (parts) {
        const line = partsToLine(parts, raw, lines.length);
        if (line) {
          const identity = `${line.rowIndex}|${line.name}|${line.quantity}|${line.lineValueMinor}`;
          if (line.rowIndex === null || !seenRows.has(identity)) {
            seenRows.add(identity);
            lines.push(line);
          }
        }
        continue;
      }
      // Plain wrapped-name continuation under a complete row.
      if (!raw.includes('|') && /[A-Za-z\u0600-\u06FF]/.test(normalized)
        && !/(رقم|التاريخ|المورد|العميل|صفحة)/.test(normalized)
        && lines.length > 0) {
        const last = lines[lines.length - 1]!;
        lines[lines.length - 1] = {
          ...last,
          name: `${last.name} ${normalized}`.replace(/\s+/g, ' ').trim(),
          confidence: Math.min(last.confidence, 0.7),
          reviewed: false,
        };
      }
    }
  }
  return { header, lines };
}
