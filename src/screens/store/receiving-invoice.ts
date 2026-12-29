// Pure rules for the receiving wizard's purchase invoice (`0060`).
//
// The wizard is one invoice, not one delivery form per item: lines are added,
// merged and totalled here, the paid/balance split is decided here, and the
// half-typed invoice survives closing the wizard as a draft. All of it is
// plain data so it can be tested without a browser; the screen only renders
// it and Rust remains the authority that refuses a bad invoice on save.

/** Where one invoice line lands: an existing product, or the new one it creates. */
export type InvoiceLineSource = 'existing' | 'new-item' | 'new-phone';

/** One line of the invoice being built. Money is piastres, as everywhere. */
export interface InvoiceLine {
  readonly key: string;
  readonly source: InvoiceLineSource;
  /** Existing product id; `null` for a line that creates its product. */
  readonly productId: string | null;
  /** What the line is called on screen (the product's name, or the new name). */
  readonly name: string;
  /** A phone line may carry IMEIs; an accessory line never does. */
  readonly isPhone: boolean;
  readonly quantity: number;
  readonly unitCostMinor: number;
  /** Sale price for a product this line creates; `null` = «no price yet». */
  readonly salePriceMinor: number | null;
  readonly imeis: readonly string[];
  // New-product description, kept flat so a draft is plain JSON.
  readonly categoryId: string | null;
  readonly brandId: string | null;
  readonly model: string | null;
  readonly deviceType: 'touch' | 'keypad' | null;
  readonly storageGb: number | null;
  readonly ramGb: number | null;
}

/** «مدفوعة بالكامل» or «دفعة جزئية» — the only two ways an invoice is settled. */
export type PayMode = 'full' | 'partial';

/** The half-typed invoice, as it is kept between wizard openings. */
export interface InvoiceDraft {
  readonly version: 1;
  readonly mode: 'supplier' | 'opening';
  readonly supplierId: string | null;
  readonly documentRef: string;
  readonly purchaseDate: string;
  readonly note: string;
  readonly payMode: PayMode;
  /** What was typed as paid, in piastres; `null` = nothing typed yet. */
  readonly paidMinor: number | null;
  readonly lines: readonly InvoiceLine[];
}

export const EMPTY_DRAFT: InvoiceDraft = {
  version: 1,
  mode: 'supplier',
  supplierId: null,
  documentRef: '',
  purchaseDate: '',
  note: '',
  payMode: 'full',
  paidMinor: null,
  lines: [],
};

/** One line's money: quantity × wholesale unit cost. */
export function lineTotalMinor(line: Pick<InvoiceLine, 'quantity' | 'unitCostMinor'>): number {
  return line.quantity * line.unitCostMinor;
}

/** The invoice total the shopkeeper checks against the merchant's paper. */
export function invoiceTotalMinor(lines: readonly InvoiceLine[]): number {
  return lines.reduce((sum, line) => sum + lineTotalMinor(line), 0);
}

/** Pieces on the invoice, for «٥ أصناف · ٢٣ قطعة». */
export function invoicePieces(lines: readonly InvoiceLine[]): number {
  return lines.reduce((sum, line) => sum + line.quantity, 0);
}

/**
 * Add a line, merging a duplicate of the same existing product at the same
 * wholesale cost into one line with the quantities (and IMEIs) added — the
 * same item typed twice on one invoice is one line on the merchant's paper.
 *
 * The same product at a *different* cost stays its own line: merging it would
 * invent a unit cost neither delivery had. `duplicate` still reports it so the
 * screen can warn either way.
 */
export function addInvoiceLine(
  lines: readonly InvoiceLine[],
  incoming: InvoiceLine
): { lines: InvoiceLine[]; merged: boolean; duplicate: boolean } {
  const sameProduct = (line: InvoiceLine): boolean =>
    incoming.productId !== null && line.productId === incoming.productId;
  const duplicate = lines.some(sameProduct);
  const index = lines.findIndex(
    (line) => sameProduct(line) && line.unitCostMinor === incoming.unitCostMinor
  );
  if (index === -1) return { lines: [...lines, incoming], merged: false, duplicate };
  const existing = lines[index]!;
  const mergedLine: InvoiceLine = {
    ...existing,
    quantity: existing.quantity + incoming.quantity,
    imeis: [...new Set([...existing.imeis, ...incoming.imeis])],
  };
  return {
    lines: lines.map((line, i) => (i === index ? mergedLine : line)),
    merged: true,
    duplicate: true,
  };
}

/** What will be recorded as paid: the whole total, or the typed part. */
export function resolvePaidMinor(totalMinor: number, payMode: PayMode, paidMinor: number | null): number {
  return payMode === 'full' ? totalMinor : (paidMinor ?? 0);
}

/** Still owed to the merchant after this invoice: total − paid, never below 0. */
export function balanceMinor(totalMinor: number, paidMinor: number): number {
  return Math.max(0, totalMinor - paidMinor);
}

/** Why the paid amount cannot be saved, or `''`. */
export function paidProblem(totalMinor: number, payMode: PayMode, paidMinor: number | null): string {
  if (payMode === 'full') return '';
  if (paidMinor === null) return 'اكتب المدفوع، أو اختار «مدفوعة بالكامل».';
  if (!Number.isInteger(paidMinor) || paidMinor < 0) return 'المدفوع لازم يكون مبلغ صحيح.';
  if (paidMinor > totalMinor) return 'المدفوع أكبر من إجمالي الفاتورة.';
  return '';
}

/**
 * IMEIs typed as one optional list — commas, spaces or one per line.
 * Arabic-Indic digits are read as Latin; anything else is dropped here and
 * the count/validity refusal stays with the form and Rust.
 */
export function parseImeiList(raw: string): string[] {
  const latin = raw
    .replace(/[٠-٩]/g, (d) => String(d.charCodeAt(0) - 0x0660))
    .replace(/[۰-۹]/g, (d) => String(d.charCodeAt(0) - 0x06f0));
  return [...new Set(latin.split(/[\s,،;]+/).map((part) => part.replace(/\D/g, '')).filter((part) => part !== ''))];
}

/** The first thing wrong with the whole invoice, in reading order, or `''`. */
export function invoiceProblem(draft: InvoiceDraft): string {
  if (draft.lines.length === 0) return 'ضيف صنف واحد على الأقل للفاتورة.';
  for (const line of draft.lines) {
    if (!Number.isInteger(line.quantity) || line.quantity < 1) {
      return `كمية «${line.name}» لازم تكون قطعة واحدة على الأقل.`;
    }
    if (!Number.isInteger(line.unitCostMinor) || line.unitCostMinor < 0) {
      return `سعر جملة «${line.name}» مش صحيح.`;
    }
    if (line.imeis.length > line.quantity) {
      return `أرقام IMEI «${line.name}» أكتر من الكمية.`;
    }
  }
  if (draft.mode === 'supplier') {
    return paidProblem(invoiceTotalMinor(draft.lines), draft.payMode, draft.paidMinor);
  }
  return '';
}

/** A draft as stored text. */
export function serializeDraft(draft: InvoiceDraft): string {
  return JSON.stringify(draft);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function optString(value: unknown): string | null {
  return typeof value === 'string' && value !== '' ? value : null;
}

function optNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function parseLine(value: unknown): InvoiceLine | null {
  if (!isRecord(value)) return null;
  const source = value['source'];
  if (source !== 'existing' && source !== 'new-item' && source !== 'new-phone') return null;
  const name = typeof value['name'] === 'string' ? value['name'] : '';
  const quantity = optNumber(value['quantity']);
  const unitCostMinor = optNumber(value['unitCostMinor']);
  if (name.trim() === '' || quantity === null || quantity < 1 || unitCostMinor === null || unitCostMinor < 0) {
    return null;
  }
  const imeis = Array.isArray(value['imeis'])
    ? value['imeis'].filter((imei): imei is string => typeof imei === 'string')
    : [];
  return {
    key: typeof value['key'] === 'string' && value['key'] !== '' ? value['key'] : name,
    source,
    productId: optString(value['productId']),
    name,
    isPhone: value['isPhone'] === true,
    quantity: Math.trunc(quantity),
    unitCostMinor: Math.trunc(unitCostMinor),
    salePriceMinor: optNumber(value['salePriceMinor']),
    imeis,
    categoryId: optString(value['categoryId']),
    brandId: optString(value['brandId']),
    model: optString(value['model']),
    deviceType: value['deviceType'] === 'keypad' ? 'keypad' : value['deviceType'] === 'touch' ? 'touch' : null,
    storageGb: optNumber(value['storageGb']),
    ramGb: optNumber(value['ramGb']),
  };
}

/**
 * A stored draft back, or `null` when there is none worth restoring.
 * Anything malformed is dropped whole rather than half-restored: a draft is a
 * convenience, never a record, and a wrong line restored silently is worse
 * than starting the invoice again.
 */
export function parseDraft(raw: string | null): InvoiceDraft | null {
  if (raw === null || raw.trim() === '') return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!isRecord(parsed) || parsed['version'] !== 1) return null;
  const rawLines = Array.isArray(parsed['lines']) ? parsed['lines'] : [];
  const lines: InvoiceLine[] = [];
  for (const rawLine of rawLines) {
    const line = parseLine(rawLine);
    if (line === null) return null;
    lines.push(line);
  }
  const supplierId = optString(parsed['supplierId']);
  if (lines.length === 0 && supplierId === null) return null;
  return {
    version: 1,
    mode: parsed['mode'] === 'opening' ? 'opening' : 'supplier',
    supplierId,
    documentRef: typeof parsed['documentRef'] === 'string' ? parsed['documentRef'] : '',
    purchaseDate: typeof parsed['purchaseDate'] === 'string' ? parsed['purchaseDate'] : '',
    note: typeof parsed['note'] === 'string' ? parsed['note'] : '',
    payMode: parsed['payMode'] === 'partial' ? 'partial' : 'full',
    paidMinor: optNumber(parsed['paidMinor']),
    lines,
  };
}
