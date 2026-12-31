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
  /** Per-line discount in piastres, when the layout carries one. */
  readonly discountMinor?: number | null;
  /** Per-line tax in piastres, when the layout carries one. */
  readonly taxMinor?: number | null;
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

const CURRENCY = /(?:جنيه(?:ات)?|ج\.?\s*م\.?|قرش|EGP|LE|L\.E\.|USD|EUR|SAR|AED|[$€£])/gi;

const moneyToMinor = (raw: string): number | null => {
  let cleaned = normalizeOcrDigits(raw)
    .replace(CURRENCY, '')
    .replace(/['’\s_]/g, '')
    .trim();
  const negative = /^\(.*\)$/.test(cleaned) || cleaned.startsWith('-');
  cleaned = cleaned.replace(/[()\-+]/g, '');
  // Varied merchant separators: «250,00» / «250.00» decimal comma or dot,
  // «1,250.00» US thousands, «1.250,00» European thousands. The last
  // separator followed by 1-2 digits is the decimal mark.
  const lastComma = cleaned.lastIndexOf(',');
  const lastDot = cleaned.lastIndexOf('.');
  if (lastComma > lastDot && /,\d{1,2}$/.test(cleaned)) {
    cleaned = cleaned.replace(/\./g, '').replace(',', '.');
  } else if (lastDot > lastComma && /\.\d{1,2}$/.test(cleaned)) {
    cleaned = cleaned.replace(/,/g, '');
  } else {
    cleaned = cleaned.replace(/[,.]/g, '');
  }
  if (!/^\d+(?:\.\d{1,2})?$/.test(cleaned)) return null;
  const [whole, frac = ''] = cleaned.split('.');
  const minor = Number(whole) * 100 + Number(frac.padEnd(2, '0'));
  if (!Number.isSafeInteger(minor)) return null;
  return negative ? -minor : minor;
};

const SKIP = /(الإجمالي|اجمالي|المجموع|الصافي|خصم|ضريبة|القيمة المضافة|\btotal\b|\bsubtotal\b|\bdiscount\b|\bvat\b|\btax\b|فاتورة|invoice\s*no|التاريخ|\bdate\b|تليفون|\bphone\s*:|شكرا|thank)/i;
const MESSY = /[?؟~�]|غير واضح|مش واضح|illegible|unclear|خط يد/i;

/**
 * Parse OCR text lines. Accepted shapes (Arabic or English, any digit set):
 *   «جراب سيليكون 10 × 45»   «كابل USB-C ٢٠ ٣٥٫٥٠ ٧١٠»
 *   «Charger 25W 5 180.00 900»  «6221234567890 سماعة 3 250»
 * A trailing total that disagrees with qty×cost lowers confidence instead of
 * silently trusting either number.
 */
export function parseInvoiceOcrText(text: string): OcrLine[] {
  if (isSupplierTableText(text) || hasGenericTableHeader(text)) {
    return parseInvoiceOcrDocument(text).lines;
  }
  const lines: OcrLine[] = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const raw = rawLine.trim();
    if (raw === '' || SKIP.test(normalizeOcrDigits(raw))) continue;
    const line = normalizeOcrDigits(raw)
      .replace(CURRENCY, ' ')
      .replace(/[;؛|]/g, ' ')
      .replace(/[×xX*]/g, ' × ');
    const numbers = [...line.matchAll(/\d+(?:[.,]\d+)*/g)].map((m) => m[0]);
    const barcodeMatch = line.match(/\b\d{8,14}\b/);
    const barcode = barcodeMatch ? barcodeMatch[0] : null;
    if (numbers.filter((n) => n !== barcode).length < 2) continue;
    // Qty/cost(/total) are the trailing numbers; digits inside the item name
    // («Charger 25W», «A55») stay in the name instead of becoming the quantity.
    const matches = [...line.matchAll(/\d+(?:[.,]\d+)*/g)]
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
    } else {
      // No line total: qty×price was never verified against anything, so
      // the line is never auto-reviewed (review P0) — owner eyes first.
      confidence = Math.min(confidence, 0.65);
    }
    if (MESSY.test(raw)) confidence = Math.min(confidence, 0.5);
    // Handwritten-style mess: stray symbols inside the name.
    if ((name.match(/[#@\\^_=+<>]/g) ?? []).length >= 2) {
      confidence = Math.min(confidence, 0.6);
    }
    lines.push({
      key: `ocr-${lines.length}-${name}`,
      raw,
      name,
      barcode,
      quantity,
      unitCostMinor,
      confidence,
      reviewed: false,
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
/**
 * Fold the OCR engine's per-line confidence into parsed lines: a line is
 * only as trustworthy as the weaker of (parser equation check, engine
 * reading). Engine lines match parsed raws by normalized containment;
 * unmatched parsed lines take the page's weakest engine line, never a
 * free pass. Reviewed is recomputed, so a weak engine reading blocks
 * for owner review exactly like a disagreeing total.
 */
export function applyEngineConfidence(
  lines: readonly OcrLine[],
  engineLines: readonly { text: string; confidence: number }[],
  sourceText?: string | null,
  currentText?: string,
): OcrLine[] {
  // Engine confidence is bound to the exact text the engine produced.
  // Any edit (or manual/PDF text) is a different source and must never
  // inherit it; the parser's own heuristic is all that remains.
  if (sourceText !== undefined && sourceText !== currentText) {
    return lines.map((line) => ({ ...line, reviewed: false }));
  }
  if (engineLines.length === 0) {
    return lines.map((line) => ({ ...line, confidence: Math.min(line.confidence, 0.5), reviewed: false }));
  }
  const norm = (s: string): string =>
    normalizeOcrDigits(s).replace(/\s+/g, ' ').trim().toLocaleLowerCase('ar');
  const weakest = Math.min(...engineLines.map((l) => l.confidence));
  return lines.map((line) => {
    const raw = norm(line.raw);
    const hits = engineLines.filter((engine) => {
      const text = norm(engine.text);
      return text !== '' && (raw.includes(text) || text.includes(raw));
    });
    const engineConfidence = hits.length > 0
      ? Math.min(...hits.map((h) => h.confidence))
      : weakest;
    const confidence = Math.min(line.confidence, engineConfidence);
    return { ...line, confidence, reviewed: false };
  });
}

export function ocrReviewProblem(lines: readonly OcrLine[]): string {
  if (lines.length === 0) return 'مفيش سطور مقروءة من الفاتورة.';
  // Any unreviewed line blocks, not only low-confidence ones: an owner
  // edit resets `reviewed` while confidence stays high, and that edit
  // must be re-approved before it can reach stock.
  const low = lines.filter((l) => !l.reviewed);
  if (low.length > 0) {
    return `راجع كل سطر وعلّم عليه بنفسك الأول (${low.length} لسه) — مفيش سطر بيعدي لوحده.`;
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
  /** Footer amounts captured, never turned into stock lines. */
  readonly subtotalMinor?: number | null;
  readonly discountMinor?: number | null;
  readonly taxMinor?: number | null;
  readonly grandTotalMinor?: number | null;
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
    .split(/\||\t|;|؛| {2,}/)
    .map((cell) => cell.trim())
    .filter((cell) => cell !== '');

// ---------------------------------------------------------------------------
// Generic merchant layouts: no fixed format. A header row is detected by
// Arabic/English column synonyms in ANY order (RTL logical or visual LTR —
// the header order itself is the map). Without a header, the line heuristics
// in parseInvoiceOcrText apply. Safety gates are layout-independent: owner
// review of low-confidence lines, qty×price=value check when a value column
// exists, footer discount/tax/total captured in the header, never as lines.
// ---------------------------------------------------------------------------

type ColumnKind =
  | 'index' | 'barcode' | 'name' | 'unit' | 'qty' | 'pack' | 'totalQty'
  | 'price' | 'value' | 'discount' | 'tax' | 'ignore';

const normHeaderCell = (raw: string): string =>
  normalizeOcrDigits(raw)
    .replace(/[ً-ٰٟـ]/g, '')
    .replace(/[إأآ]/g, 'ا')
    .replace(/ة/g, 'ه')
    .replace(/ى/g, 'ي')
    .replace(/[:：()\[\]%]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
    .toLowerCase();

const COLUMN_SYNONYMS: ReadonlyArray<readonly [ColumnKind, readonly string[]]> = [
  ['index', ['م', 'مسلسل', 'رقم', '#', 'no', 'num', 'serial', 's/n']],
  ['barcode', ['باركود', 'كود', 'كود الصنف', 'barcode', 'code', 'sku', 'ean']],
  ['name', ['اسم الصنف', 'الصنف', 'صنف', 'بيان', 'البيان', 'وصف', 'الوصف', 'المنتج', 'منتج',
    'item', 'item name', 'description', 'desc', 'product', 'name', 'particulars']],
  ['unit', ['وحده', 'الوحده', 'وحدة', 'unit', 'uom']],
  ['pack', ['عبوه', 'العبوه', 'عبوة', 'pack', 'pieces per pack']],
  ['totalQty', ['اجمالي الكميه', 'الكميه الاجماليه', 'total qty', 'total quantity']],
  ['qty', ['الكميه', 'كميه', 'عدد', 'العدد', 'qty', 'quantity', 'units', 'pcs', 'count']],
  ['price', ['السعر', 'سعر', 'سعر الوحده', 'ثمن', 'الثمن', 'قيمه الوحده', 'التكلفه', 'تكلفه',
    'price', 'unit price', 'rate', 'cost', 'unit cost']],
  ['discount', ['خصم', 'الخصم', 'discount', 'disc']],
  ['tax', ['ضريبه', 'الضريبه', 'قيمه مضافه', 'vat', 'tax']],
  ['value', ['القيمه', 'قيمه', 'المبلغ', 'مبلغ', 'الاجمالي', 'اجمالي', 'المجموع', 'الصافي',
    'amount', 'total', 'line total', 'net', 'value', 'subtotal']],
];

function columnKindOf(cell: string, seen: ReadonlySet<ColumnKind>): ColumnKind | null {
  const norm = normHeaderCell(cell);
  if (norm === '') return null;
  for (const [kind, words] of COLUMN_SYNONYMS) {
    if (words.some((w) => normHeaderCell(w) === norm)) {
      // «إجمالي» beside a value column means total pieces, not money.
      if (kind === 'value' && (norm === 'اجمالي' || norm === 'الاجمالي')
        && seen.has('value')) return 'totalQty';
      return kind;
    }
  }
  // Compound headers: «سعر القطعة», «إجمالي القيمة», «qty (pcs)»…
  if (/(صنف|بيان|وصف|item|description|product)/.test(norm)) return 'name';
  if (/(كميه|عدد|qty|quantity)/.test(norm)) {
    return /(اجمالي|total)/.test(norm) ? 'totalQty' : 'qty';
  }
  if (/(خصم|discount)/.test(norm)) return 'discount';
  if (/(ضريبه|vat|tax)/.test(norm)) return 'tax';
  if (/(سعر|ثمن|price|rate|cost)/.test(norm)) return 'price';
  if (/(قيمه|مبلغ|اجمالي|مجموع|صافي|amount|total|net)/.test(norm)) return 'value';
  if (/(باركود|كود|barcode|sku)/.test(norm)) return 'barcode';
  if (/(عبوه|pack)/.test(norm)) return 'pack';
  if (/(وحده|unit)/.test(norm)) return 'unit';
  return null;
}

/** Header map when a line names at least name + qty + (price or value). */
function detectHeaderColumns(raw: string): ColumnKind[] | null {
  const cells = splitCells(raw);
  if (cells.length < 3) return null;
  const seen = new Set<ColumnKind>();
  const kinds = cells.map((cell) => {
    const kind = columnKindOf(cell, seen) ?? 'ignore';
    if (kind !== 'ignore') seen.add(kind);
    return kind;
  });
  const known = kinds.filter((k) => k !== 'ignore').length;
  // Unknown extra columns do not reject the header (that would fall back
  // to guessing heuristics); the known columns still map by position and
  // every row is gated for owner review instead (review P1).
  if (known < 3) return null;
  if (!seen.has('name') || !(seen.has('qty') || seen.has('totalQty'))) return null;
  if (!seen.has('price') && !seen.has('value')) return null;
  return kinds;
}

export function hasGenericTableHeader(text: string): boolean {
  return text.split(/\r?\n/).some((line) => detectHeaderColumns(line) !== null);
}

const FOOTER_KIND: ReadonlyArray<readonly [keyof InvoiceOcrHeader, RegExp]> = [
  ['discountMinor', /(خصم|discount)/i],
  ['taxMinor', /(ضريبه|قيمه مضافه|vat|tax)/i],
  ['subtotalMinor', /(قبل الخصم|قبل الضريبه|subtotal|المجموع الفرعي)/i],
  ['grandTotalMinor', /(الاجمالي العام|اجمالي الفاتوره|الصافي|المستحق|grand total|total due|net total|الاجمالي|المجموع)/i],
];

/** Capture a footer money line into the header; true when it was one. */
function captureFooter(raw: string, header: InvoiceOcrHeader): InvoiceOcrHeader | null {
  const normalized = normalizeOcrDigits(raw);
  const norm = normHeaderCell(normalized);
  // Only short label+amount lines are footers, never item rows.
  if (splitCells(raw).length > 3) return null;
  for (const [field, pattern] of FOOTER_KIND) {
    if (!pattern.test(norm)) continue;
    const amounts = [...normalized.matchAll(/\d+(?:[.,]\d+)*/g)].map((m) => m[0]);
    const last = amounts[amounts.length - 1];
    if (last === undefined) return header;
    const minor = moneyToMinor(last);
    if (minor === null) return header;
    return { ...header, [field]: Math.abs(minor) };
  }
  return null;
}

function genericRowLine(
  cells: string[], kinds: readonly ColumnKind[], raw: string, seq: number,
): OcrLine | null {
  // Structural doubt is a cap applied AFTER the value check: an agreeing
  // total must never wash away an unknown column, a guessed cell merge,
  // or a pack equation that disagrees (review P0/P1).
  let row = [...cells];
  let confidence = 0.82;
  let gateCap = 1;
  if (row.length > kinds.length) {
    const nameAt = kinds.indexOf('name');
    const extra = row.length - kinds.length;
    row = [
      ...row.slice(0, nameAt),
      row.slice(nameAt, nameAt + extra + 1).join(' '),
      ...row.slice(nameAt + extra + 1),
    ];
    gateCap = Math.min(gateCap, 0.7);
  } else if (row.length < kinds.length) {
    gateCap = Math.min(gateCap, 0.6);
    row = [...row, ...Array<string>(kinds.length - row.length).fill('')];
  }
  // Unknown extra columns, or the same kind twice (جملة/قطاعي both read as
  // price): position mapping of the known columns is still the best read,
  // but which number the merchant meant is a guess — owner review.
  const knownKinds = kinds.filter((k) => k !== 'ignore');
  if (knownKinds.length !== kinds.length
    || new Set(knownKinds).size !== knownKinds.length) {
    gateCap = Math.min(gateCap, 0.65);
  }
  const get = (kind: ColumnKind): string => {
    const at = kinds.indexOf(kind);
    return at >= 0 ? (row[at] ?? '') : '';
  };
  const name = get('name').replace(/\s+/g, ' ').trim();
  if (name === '' || detectHeaderColumns(raw) !== null) return null;
  const qtyRaw = cellInt(get('qty'));
  const totalQty = cellInt(get('totalQty'));
  const pack = cellInt(get('pack'));
  // Stock quantity: إجمالي when stated, else الكمية×عبوة, else الكمية.
  const qty = totalQty ?? (qtyRaw === null ? null : qtyRaw * (pack !== null && pack > 1 ? pack : 1));
  if (qtyRaw !== null && pack !== null && totalQty !== null
    && qtyRaw * pack !== totalQty) {
    gateCap = Math.min(gateCap, 0.6); // الكمية×عبوة ≠ إجمالي: human must look
  }
  if (pack !== null && pack < 1) gateCap = Math.min(gateCap, 0.6);
  let priceMinor = get('price') === '' ? null : moneyToMinor(get('price'));
  const valueMinor = get('value') === '' ? null : moneyToMinor(get('value'));
  const discountRaw = get('discount');
  const taxRaw = get('tax');
  const pctOf = (cell: string, base: number): number | null => {
    const m = normalizeOcrDigits(cell).match(/(\d+(?:[.,]\d+)?)\s*%/);
    return m ? Math.round(base * Number(m[1]!.replace(',', '.')) / 100) : null;
  };
  if (qty === null || qty < 1 || qty > 100000) return null;
  if (priceMinor === null && valueMinor !== null && valueMinor % qty === 0) {
    priceMinor = valueMinor / qty; // value-only layout: derive, but gated
    gateCap = Math.min(gateCap, 0.65);
  } else if (priceMinor === null && valueMinor !== null) {
    priceMinor = 0; // keep the line visible for the owner to price, gated
    gateCap = Math.min(gateCap, 0.45);
  }
  if (priceMinor === null || priceMinor < 0) return null;
  const adjustments = (gross: number) => {
    const discountMinor = discountRaw === '' ? null
      : pctOf(discountRaw, gross) ?? moneyToMinor(discountRaw);
    const taxMinor = taxRaw === '' ? null
      : pctOf(taxRaw, gross - Math.abs(discountMinor ?? 0)) ?? moneyToMinor(taxRaw);
    return {
      discountMinor,
      taxMinor,
      expected: gross - Math.abs(discountMinor ?? 0) + Math.abs(taxMinor ?? 0),
    };
  };
  let { discountMinor, taxMinor } = adjustments(qty * priceMinor);
  if ((discountRaw !== '' && discountMinor === null)
    || (taxRaw !== '' && taxMinor === null)) {
    gateCap = Math.min(gateCap, 0.6); // unreadable discount/tax cell
  }
  if (valueMinor === null) {
    // No line total column/value: qty×price verified against nothing,
    // so never auto-reviewed (review P0).
    gateCap = Math.min(gateCap, 0.65);
  } else {
    const piece = adjustments(qty * priceMinor);
    const agrees = (expected: number) =>
      Math.abs(valueMinor - expected) <= Math.max(qty, 1);
    if (agrees(piece.expected)) {
      ({ discountMinor, taxMinor } = piece);
      // A derived/zero price agreeing with itself proves nothing: keep gate.
      confidence = get('price') === '' ? Math.min(confidence, 0.65) : 0.95;
    } else if (pack !== null && pack > 1 && qtyRaw !== null
      && priceMinor % pack === 0
      && agrees(adjustments(qtyRaw * priceMinor).expected)) {
      // الكمية × سعر العبوة = القيمة: price is per pack, derive per piece.
      ({ discountMinor, taxMinor } = adjustments(qtyRaw * priceMinor));
      priceMinor = priceMinor / pack;
      confidence = 0.9;
    } else {
      confidence = 0.45; // qty×price≠value: a human must look
    }
  }
  if (MESSY.test(raw)) gateCap = Math.min(gateCap, 0.5);
  confidence = Math.min(confidence, gateCap);
  const barcodeRaw = get('barcode').replace(/\D/g, '');
  return {
    key: `ocr-gen-${seq}-${name}`,
    raw,
    name,
    barcode: barcodeRaw.length >= 8 ? barcodeRaw : null,
    quantity: qty,
    unitCostMinor: priceMinor,
    confidence,
    reviewed: false,
    matchedProductId: null,
    rowIndex: cellInt(get('index')),
    unit: get('unit') === '' ? null : get('unit'),
    packQuantity: pack,
    totalQuantity: totalQty,
    lineValueMinor: valueMinor,
    discountMinor: discountMinor === null ? null : Math.abs(discountMinor),
    taxMinor: taxMinor === null ? null : Math.abs(taxMinor),
  };
}

/**
 * Page-level duplicate detection (review P0): the same page scanned or
 * sent twice must not duplicate stock even when rows carry no serial
 * (م). The fingerprint is the page's whole row sequence, so legitimate
 * repeated lines inside one page are kept; only a page whose entire
 * sequence repeats an earlier page is dropped.
 */
function pageFingerprint(lines: readonly OcrLine[]): string {
  return JSON.stringify(lines.map((l) => [
    l.rowIndex ?? null, l.name, l.barcode, l.quantity, l.unitCostMinor,
    l.lineValueMinor ?? null, l.discountMinor ?? null, l.taxMinor ?? null,
  ]));
}

function parseGenericPages(pages: readonly string[]): InvoiceOcrDocument {
  let header: InvoiceOcrHeader = { ...EMPTY_HEADER };
  const lines: OcrLine[] = [];
  const seenRows = new Set<string>();
  const seenPages = new Set<string>();
  for (const pageText of pages) {
    header = extractHeader(pageText, header);
    const pageLines: OcrLine[] = [];
    let kinds: ColumnKind[] | null = null;
    for (const rawLine of pageText.split(/\r?\n/)) {
      const raw = rawLine.trim();
      if (raw === '') continue;
      const detected = detectHeaderColumns(raw);
      if (detected) { kinds = detected; continue; }
      const footer = captureFooter(raw, header);
      if (footer) { header = footer; continue; }
      if (!kinds) continue;
      const line = genericRowLine(
        splitCells(raw), kinds, raw, lines.length + pageLines.length,
      );
      if (!line) {
        // Wrapped name continuation under a complete row: gated.
        if (pageLines.length > 0 && !/\d/.test(normalizeOcrDigits(raw))
          && /[A-Za-z\u0600-\u06FF]/.test(raw)) {
          const last = pageLines[pageLines.length - 1]!;
          pageLines[pageLines.length - 1] = {
            ...last,
            name: `${last.name} ${normalizeOcrDigits(raw)}`.replace(/\s+/g, ' ').trim(),
            confidence: Math.min(last.confidence, 0.7),
            reviewed: false,
          };
        }
        continue;
      }
      pageLines.push(line);
    }
    if (pageLines.length > 0) {
      const fingerprint = pageFingerprint(pageLines);
      if (seenPages.has(fingerprint)) continue; // repeated page: no stock twice
      seenPages.add(fingerprint);
    }
    for (const line of pageLines) {
      const identity = `${line.rowIndex}|${line.name}|${line.quantity}|${line.lineValueMinor}`;
      if (line.rowIndex === null || !seenRows.has(identity)) {
        seenRows.add(identity);
        lines.push(line);
      }
    }
  }
  return { header, lines };
}

function extractHeader(text: string, into: InvoiceOcrHeader): InvoiceOcrHeader {
  const normalized = normalizeOcrDigits(text);
  let header = { ...into };
  const ref = normalized.match(/(?:رقم\s*(?:الفاتورة)?|فاتورة\s*(?:رقم)?|invoice\s*(?:no\.?|number|#)?|inv\.?\s*#|document\s*no\.?)\s*[:：#]?\s*([A-Za-z0-9][A-Za-z0-9\-/]*)/i);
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
  const supplier = normalized.match(/(?:(?:اسم\s*)?المورد|البائع|التاجر|supplier|vendor|seller)\s*[:：]\s*([^\n|;]+)/i);
  if (supplier && !header.supplierName) {
    header = { ...header, supplierName: supplier[1]!.trim() };
  }
  const customer = normalized.match(/(?:(?:اسم\s*)?العميل|المشتري|customer|buyer|bill to)\s*[:：]\s*([^\n|;]+)/i);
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
  for (const rawLine of text.split(/\r?\n/)) {
    const footer = captureFooter(rawLine.trim(), header);
    if (footer) header = footer;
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
    key: `ocr-table-${seq}-${parts.rowIndex ?? ''}-${parts.name}`,
    raw,
    name: parts.name,
    barcode: null,
    quantity: totalQty,
    unitCostMinor,
    confidence,
    reviewed: false,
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
  if (isSupplierTableText(text) || hasGenericTableHeader(text)) {
    return parseInvoiceOcrPages(text.split('\f'));
  }
  return {
    header: extractHeader(text, { ...EMPTY_HEADER }),
    lines: parseInvoiceOcrText(text),
  };
}

/**
 * Merge pages of one invoice: repeated page/table headers are dropped,
 * rows keep page order, and an accidentally repeated page does not
 * duplicate its rows (same م + name + qty + value).
 */
export function parseInvoiceOcrPages(pages: readonly string[]): InvoiceOcrDocument {
  if (!pages.some((p) => isSupplierTableText(p))) {
    if (pages.some((p) => hasGenericTableHeader(p))) return parseGenericPages(pages);
    let header: InvoiceOcrHeader = { ...EMPTY_HEADER };
    const lines: OcrLine[] = [];
    const seenPages = new Set<string>();
    for (const pageText of pages) {
      header = extractHeader(pageText, header);
      const pageLines = parseInvoiceOcrText(pageText);
      if (pageLines.length > 0) {
        const fingerprint = pageFingerprint(pageLines);
        if (seenPages.has(fingerprint)) continue; // repeated page
        seenPages.add(fingerprint);
      }
      for (const line of pageLines) {
        lines.push({ ...line, key: `ocr-${lines.length}-${line.name}` });
      }
    }
    return { header, lines };
  }
  let header: InvoiceOcrHeader = { ...EMPTY_HEADER };
  const lines: OcrLine[] = [];
  const seenRows = new Set<string>();
  const seenPages = new Set<string>();

  for (const pageText of pages) {
    header = extractHeader(pageText, header);
    const pageLines: OcrLine[] = [];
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
        const line = partsToLine(parts, raw, lines.length + pageLines.length);
        if (line) pageLines.push(line);
        continue;
      }
      // Plain wrapped-name continuation under a complete row.
      if (!raw.includes('|') && /[A-Za-z\u0600-\u06FF]/.test(normalized)
        && !/(رقم|التاريخ|المورد|العميل|صفحة)/.test(normalized)
        && pageLines.length > 0) {
        const last = pageLines[pageLines.length - 1]!;
        pageLines[pageLines.length - 1] = {
          ...last,
          name: `${last.name} ${normalized}`.replace(/\s+/g, ' ').trim(),
          confidence: Math.min(last.confidence, 0.7),
          reviewed: false,
        };
      }
    }
    if (pageLines.length > 0) {
      const fingerprint = pageFingerprint(pageLines);
      if (seenPages.has(fingerprint)) continue; // repeated page, serial or not
      seenPages.add(fingerprint);
    }
    for (const line of pageLines) {
      const identity = `${line.rowIndex}|${line.name}|${line.quantity}|${line.lineValueMinor}`;
      if (line.rowIndex === null || !seenRows.has(identity)) {
        seenRows.add(identity);
        lines.push(line);
      }
    }
  }
  return { header, lines };
}
