// Pure domain helpers for Phase 2 Item 2.4: الجرد بالمسح (`Stock Count`) (`ADR-034`).
// Handles barcode & 15-digit IMEI scan resolution, missing-IMEI detection,
// discrepancy summaries, and reconciliation payload generation.

import type { StockCountItemInput } from '../../api/inventory.ts';
import { toLatinDigits } from '../../ui/format.ts';

export type StockCountScopeKind =
  | 'all'
  | 'category'
  | 'brand'
  | 'selected'
  | 'imei'
  | 'phones'
  | 'items'
  | 'shortages';

/**
 * The scope chosen BEFORE counting starts. It is the settlement boundary:
 * only rows inside it are ever counted or reconciled, so a search typed
 * during counting is a view filter and can never widen or narrow it.
 */
export interface StockCountScope {
  readonly kind: StockCountScopeKind;
  readonly categoryId?: string | null;
  readonly categoryLabel?: string;
  readonly brandId?: string | null;
  readonly brandLabel?: string;
  /** For `selected`: the exact products the search picked. */
  readonly productIds?: readonly string[];
  /** The search text that picked them, kept so a resumed draft can say so. */
  readonly query?: string;
}

export type StockCountFilterTab = 'all' | 'discrepancies' | 'missing_imeis' | 'matched';

export const STOCK_COUNT_REASONS: readonly string[] = [
  'جرد دوري للمخزن',
  'عجز ظهر في الجرد',
  'تالف أو مفقود على الرف',
  'بضاعة لقيناها في الجرد',
];

export interface StockCountUnitState {
  readonly id: string;
  readonly productId: string;
  readonly productName: string;
  readonly imei: string;
  readonly imei2: string | null;
  readonly color: string | null;
  readonly conditionGrade: string | null;
  readonly batteryHealthPct: number | null;
  readonly unitCostMinor: number;
  readonly scanned: boolean;
}

export interface StockCountRowState {
  readonly productId: string;
  readonly name: string;
  readonly categoryId: string | null;
  readonly categoryLabel: string;
  readonly brandId: string | null;
  readonly brandLabel: string;
  /** On the shortages list (manual or suggested) when the count started. */
  readonly isShortage: boolean;
  readonly barcode: string | null;
  readonly isSerialized: boolean;
  /** A phone by the shared classifier — the «الهواتف» count scope. */
  readonly isPhone: boolean;
  /** Stock movements for this product when the shelf was read (ABA guard). */
  readonly movementCount?: number;
  readonly expectedQty: number;
  readonly countedQty: number;
  readonly touched: boolean;
  readonly units: readonly StockCountUnitState[];
}

export type ScanResolution =
  | {
      readonly kind: 'matched_imei';
      readonly unit: StockCountUnitState;
      readonly row: StockCountRowState;
      readonly nextRows: readonly StockCountRowState[];
    }
  | {
      readonly kind: 'duplicate_imei';
      readonly unit: StockCountUnitState;
      readonly row: StockCountRowState;
    }
  | {
      readonly kind: 'unknown_imei';
      readonly query: string;
    }
  | {
      readonly kind: 'matched_barcode';
      readonly row: StockCountRowState;
      readonly nextRows: readonly StockCountRowState[];
    }
  | {
      readonly kind: 'not_found';
      readonly query: string;
    };

/**
 * Build initial Stock Count rows from active products and their `in_stock` IMEI units.
 *
 * - For products with registered `in_stock` IMEI units: each registered unit starts
 *   with `scanned = false` so scanning devices on the shelf immediately reveals which
 *   IMEIs are still missing (`countedQty` starts at any unregistered quantity on hand,
 *   and increments by +1 as each IMEI is scanned).
 * - For quantity-only products without registered IMEIs: `countedQty` starts equal to
 *   `expectedQty` (`touched = false`), and scanning a barcode or typing a count updates it.
 */
export function createStockCountRows(
  products: readonly {
    readonly id: string;
    readonly name: string;
    readonly categoryId: string | null;
    readonly categoryLabel: string;
    readonly brandId?: string | null;
    readonly brandLabel?: string;
    readonly isShortage?: boolean;
    readonly barcode: string | null;
    readonly isSerialized: boolean;
    readonly isPhone?: boolean;
    readonly onHand: number;
    readonly movementCount?: number | undefined;
  }[],
  units: readonly {
    readonly id: string;
    readonly productId: string;
    readonly imei: string;
    readonly imei2: string | null;
    readonly color: string | null;
    readonly conditionGrade?: string | null;
    readonly batteryHealthPct?: number | null;
    readonly unitCostMinor?: number;
  }[]
): StockCountRowState[] {
  const unitsByProduct = new Map<string, StockCountUnitState[]>();
  const productNames = new Map<string, string>(products.map((p) => [p.id, p.name]));

  for (const u of units) {
    const list = unitsByProduct.get(u.productId) ?? [];
    list.push({
      id: u.id,
      productId: u.productId,
      productName: productNames.get(u.productId) ?? '',
      imei: u.imei,
      imei2: u.imei2 ?? null,
      color: u.color ?? null,
      conditionGrade: u.conditionGrade ?? null,
      batteryHealthPct: u.batteryHealthPct ?? null,
      unitCostMinor: u.unitCostMinor ?? 0,
      scanned: false,
    });
    unitsByProduct.set(u.productId, list);
  }

  return products.map((p) => {
    const pUnits = unitsByProduct.get(p.id) ?? [];
    const hasUnits = pUnits.length > 0;
    const unregQty = Math.max(0, p.onHand - pUnits.length);
    return {
      productId: p.id,
      name: p.name,
      categoryId: p.categoryId,
      categoryLabel: p.categoryLabel,
      brandId: p.brandId ?? null,
      brandLabel: p.brandLabel ?? '',
      isShortage: p.isShortage ?? false,
      barcode: p.barcode,
      isSerialized: p.isSerialized || hasUnits,
      isPhone: p.isPhone ?? p.isSerialized,
      ...(p.movementCount !== undefined ? { movementCount: p.movementCount } : {}),
      expectedQty: p.onHand,
      countedQty: hasUnits ? unregQty : p.onHand,
      touched: false,
      units: pUnits,
    };
  });
}

/**
 * Resolve a barcode or IMEI scan against the current Stock Count rows.
 */
export function resolveScanInput(
  rows: readonly StockCountRowState[],
  rawInput: string
): ScanResolution {
  const clean = toLatinDigits(rawInput).trim();
  if (!clean) {
    return { kind: 'not_found', query: '' };
  }

  // 1. Check exact IMEI / IMEI2 match across all in-stock units.
  const allUnits: { row: StockCountRowState; unit: StockCountUnitState }[] = [];
  for (const row of rows) {
    for (const unit of row.units) {
      allUnits.push({ row, unit });
    }
  }

  let matchedPair = allUnits.find(
    ({ unit }) => unit.imei === clean || (unit.imei2 !== null && unit.imei2 === clean)
  );

  // Also allow scanning/typing last 4..14 digits if they uniquely identify one in_stock IMEI unit.
  if (!matchedPair && /^\d{4,14}$/.test(clean)) {
    const suffixMatches = allUnits.filter(
      ({ unit }) =>
        unit.imei.endsWith(clean) || (unit.imei2 !== null && unit.imei2.endsWith(clean))
    );
    if (suffixMatches.length === 1) {
      matchedPair = suffixMatches[0];
    }
  }

  if (matchedPair) {
    if (matchedPair.unit.scanned) {
      return {
        kind: 'duplicate_imei',
        unit: matchedPair.unit,
        row: matchedPair.row,
      };
    }
    const nextRows = toggleUnitScanned(rows, matchedPair.unit.id, true);
    const updatedRow =
      nextRows.find((r) => r.productId === matchedPair.row.productId) ?? matchedPair.row;
    const updatedUnit =
      updatedRow.units.find((u) => u.id === matchedPair.unit.id) ?? matchedPair.unit;
    return {
      kind: 'matched_imei',
      unit: updatedUnit,
      row: updatedRow,
      nextRows,
    };
  }

  // 2. If the input is 15 digits (an IMEI) and didn't match any in_stock unit, report unknown IMEI.
  if (/^\d{15}$/.test(clean)) {
    return { kind: 'unknown_imei', query: clean };
  }

  // 3. Check product barcode match.
  const barcodeRow = rows.find(
    (r) => r.barcode !== null && toLatinDigits(r.barcode).trim() === clean
  );
  if (barcodeRow) {
    // If the counted item hasn't been scanned yet, start at 1 on first scan; otherwise +1.
    const nextCount = barcodeRow.touched ? barcodeRow.countedQty + 1 : 1;
    const nextRows = setRowCountedQty(rows, barcodeRow.productId, nextCount);
    const updatedRow =
      nextRows.find((r) => r.productId === barcodeRow.productId) ?? barcodeRow;
    return {
      kind: 'matched_barcode',
      row: updatedRow,
      nextRows,
    };
  }

  return { kind: 'not_found', query: clean };
}

/**
 * Mark a specific `in_stock` IMEI unit as scanned (`true`) or missing (`false`),
 * automatically recalculating its parent product's `countedQty`.
 */
export function toggleUnitScanned(
  rows: readonly StockCountRowState[],
  unitId: string,
  scanned: boolean
): StockCountRowState[] {
  return rows.map((row) => {
    const hasUnit = row.units.some((u) => u.id === unitId);
    if (!hasUnit) return row;

    const nextUnits = row.units.map((u) =>
      u.id === unitId ? { ...u, scanned } : u
    );
    const scannedCount = nextUnits.filter((u) => u.scanned).length;
    const unregQty = Math.max(0, row.expectedQty - nextUnits.length);
    return {
      ...row,
      units: nextUnits,
      countedQty: unregQty + scannedCount,
      touched: true,
    };
  });
}

/**
 * Update a product row's physical `countedQty`.
 * If `countedQty >= expectedQty` on a serialized product, all its units are marked `scanned = true`.
 */
export function setRowCountedQty(
  rows: readonly StockCountRowState[],
  productId: string,
  countedQty: number
): StockCountRowState[] {
  const safeQty = Math.max(0, Math.round(countedQty));
  return rows.map((row) => {
    if (row.productId !== productId) return row;
    if (row.units.length > 0 && safeQty >= row.expectedQty) {
      return {
        ...row,
        countedQty: safeQty,
        touched: true,
        units: row.units.map((u) => ({ ...u, scanned: true })),
      };
    }
    return {
      ...row,
      countedQty: safeQty,
      touched: true,
    };
  });
}

/**
 * Blank the counted quantity: back to «لسه ما اتعدّش» (untouched), never
 * zero. Zero is a real count the operator typed; blank is no count at all,
 * and approval must not book it as a total shortage.
 */
export function clearRowCountedQty(
  rows: readonly StockCountRowState[],
  productId: string
): StockCountRowState[] {
  return rows.map((row) => {
    if (row.productId !== productId) return row;
    const unregQty = Math.max(0, row.expectedQty - row.units.length);
    return {
      ...row,
      countedQty: row.units.length > 0 ? unregQty : row.expectedQty,
      touched: false,
      units: row.units.map((u) => ({ ...u, scanned: false })),
    };
  });
}

/**
 * Mark all unscanned IMEI units and untouched rows as matching system stock.
 */
export function markAllRowsMatched(
  rows: readonly StockCountRowState[]
): StockCountRowState[] {
  return rows.map((row) => ({
    ...row,
    countedQty: row.expectedQty,
    touched: true,
    units: row.units.map((u) => ({ ...u, scanned: true })),
  }));
}


/** Does one row belong to the scope chosen before counting started? */
export function rowInScope(row: StockCountRowState, scope: StockCountScope): boolean {
  switch (scope.kind) {
    case 'all':
      return true;
    case 'category':
      // A snapshot of product ids (a main category expanded to its
      // sub-categories at start) wins over the single category id.
      return scope.productIds !== undefined && scope.productIds.length > 0
        ? scope.productIds.includes(row.productId)
        : scope.categoryId != null && row.categoryId === scope.categoryId;
    case 'brand':
      return scope.brandId != null && row.brandId === scope.brandId;
    case 'selected':
      return (scope.productIds ?? []).includes(row.productId);
    case 'imei':
      return row.isSerialized || row.units.length > 0;
    case 'phones':
      return row.isPhone;
    case 'items':
      return !row.isSerialized && row.units.length === 0;
    case 'shortages':
      return row.isShortage;
  }
}

/** The rows a scope actually counts — the only rows settlement may touch. */
export function rowsInScope(
  rows: readonly StockCountRowState[],
  scope: StockCountScope
): StockCountRowState[] {
  return rows.filter((row) => rowInScope(row, scope));
}

/** «كام صنف وكام قطعة» inside a scope, shown before the count starts. */
export function scopeSize(
  rows: readonly StockCountRowState[],
  scope: StockCountScope
): { readonly items: number; readonly pieces: number; readonly imeiUnits: number } {
  const scoped = rowsInScope(rows, scope);
  return {
    items: scoped.length,
    pieces: scoped.reduce((sum, row) => sum + row.expectedQty, 0),
    imeiUnits: scoped.reduce((sum, row) => sum + row.units.length, 0),
  };
}

/** Arabic label for a scope, for the header, the draft banner and the note. */
export function scopeLabel(scope: StockCountScope): string {
  switch (scope.kind) {
    case 'all':
      return 'كل المخزن';
    case 'category':
      return `تصنيف: ${scope.categoryLabel || '—'}`;
    case 'brand':
      return `شركة: ${scope.brandLabel || '—'}`;
    case 'selected':
      return `أصناف محددة (${(scope.productIds ?? []).length} صنف)`;
    case 'imei':
      return 'أجهزة الـ IMEI';
    case 'phones':
      return 'الهواتف';
    case 'items':
      return 'الأصناف بالعدد';
    case 'shortages':
      return 'النواقص أولًا';
  }
}

/**
 * Search used while CHOOSING a «selected» scope: name, barcode, category,
 * brand or IMEI. What it returns is what becomes the scope — unlike the
 * in-count search, which only filters the view.
 */
export function searchScopeCandidates(
  rows: readonly StockCountRowState[],
  rawQuery: string
): StockCountRowState[] {
  const q = toLatinDigits(rawQuery).trim().toLowerCase();
  if (!q) return [];
  return rows.filter(
    (row) =>
      row.name.toLowerCase().includes(q) ||
      (row.barcode !== null && toLatinDigits(row.barcode).toLowerCase().includes(q)) ||
      row.categoryLabel.toLowerCase().includes(q) ||
      row.brandLabel.toLowerCase().includes(q) ||
      row.units.some(
        (u) => u.imei.includes(q) || (u.imei2 !== null && u.imei2.includes(q))
      )
  );
}

/** Shortages first, then discrepancies, keeping the original order inside each. */
export function sortShortagesFirst(
  rows: readonly StockCountRowState[]
): StockCountRowState[] {
  const rank = (row: StockCountRowState): number =>
    row.isShortage ? 0 : row.countedQty !== row.expectedQty || row.units.some((u) => !u.scanned) ? 1 : 2;
  return rows
    .map((row, index) => ({ row, index }))
    .sort((a, b) => rank(a.row) - rank(b.row) || a.index - b.index)
    .map(({ row }) => row);
}

/** A readable count-session number: `SC-20261229-AB12`. */
export function makeStockCountSessionId(nowMs: number, random: number): string {
  const d = new Date(nowMs);
  const pad = (n: number): string => String(n).padStart(2, '0');
  const stamp = `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}`;
  const suffix = Math.floor(Math.abs(random) * 36 ** 4)
    .toString(36)
    .toUpperCase()
    .padStart(4, '0')
    .slice(-4);
  return `SC-${stamp}-${suffix}`;
}

/** Where the in-progress count draft lives on this device. */
export const STOCK_COUNT_DRAFT_KEY = 'system-sales:stock-count-draft:v1';
/** Phones count keeps its own draft: it never collides with a store count. */
export const STOCK_COUNT_PHONES_DRAFT_KEY = 'system-sales:stock-count-draft:phones:v1';
export function stockCountDraftKey(context: 'store' | 'phones'): string {
  return context === 'phones' ? STOCK_COUNT_PHONES_DRAFT_KEY : STOCK_COUNT_DRAFT_KEY;
}

/**
 * A count in progress, saved on every change so closing the modal (or a
 * crash) never loses an hour of counting. `rows` are the SCOPED rows only,
 * with `expectedQty` frozen at the moment the count started — that frozen
 * expectation is what approval checks the live balance against, so a sale
 * during counting is caught instead of becoming a false shortage.
 */
export interface StockCountDraft {
  readonly version: 1;
  readonly sessionId: string;
  readonly startedAt: number;
  readonly scope: StockCountScope;
  readonly rows: readonly StockCountRowState[];
  readonly reason: string;
  readonly note: string;
  readonly surplusCostInputs: Readonly<Record<string, string>>;
}

export function serializeStockCountDraft(draft: StockCountDraft): string {
  return JSON.stringify(draft);
}

/** Parse a stored draft; anything malformed is «no draft», never a half count. */
export function parseStockCountDraft(raw: string | null): StockCountDraft | null {
  if (!raw) return null;
  try {
    const value = JSON.parse(raw) as Partial<StockCountDraft> | null;
    if (
      value === null ||
      typeof value !== 'object' ||
      value.version !== 1 ||
      typeof value.sessionId !== 'string' ||
      value.sessionId === '' ||
      typeof value.startedAt !== 'number' ||
      value.scope === undefined ||
      typeof value.scope !== 'object' ||
      value.scope === null ||
      !Array.isArray(value.rows)
    ) {
      return null;
    }
    const kinds: readonly string[] = [
      'all', 'category', 'brand', 'selected', 'imei', 'phones', 'items', 'shortages',
    ];
    if (!kinds.includes(value.scope.kind)) return null;
    for (const row of value.rows) {
      if (
        row === null ||
        typeof row !== 'object' ||
        typeof row.productId !== 'string' ||
        typeof row.expectedQty !== 'number' ||
        typeof row.countedQty !== 'number' ||
        !Array.isArray(row.units)
      ) {
        return null;
      }
    }
    return {
      version: 1,
      sessionId: value.sessionId,
      startedAt: value.startedAt,
      scope: value.scope,
      rows: value.rows.map((row) => ({ ...row, isPhone: row.isPhone ?? row.isSerialized ?? false })),
      reason: typeof value.reason === 'string' ? value.reason : '',
      note: typeof value.note === 'string' ? value.note : '',
      surplusCostInputs:
        value.surplusCostInputs !== null &&
        typeof value.surplusCostInputs === 'object' &&
        !Array.isArray(value.surplusCostInputs)
          ? value.surplusCostInputs
          : {},
    };
  } catch {
    return null;
  }
}

export interface StockCountDifferenceLine {
  readonly productId: string;
  readonly name: string;
  /** Pieces short (shortage) or over (surplus), always positive. */
  readonly qty: number;
  /** Value at cost in piastres, or `null` when the unit cost is not known yet. */
  readonly valueMinor: number | null;
}

export interface StockCountConflictLine {
  readonly productId: string;
  readonly name: string;
  readonly countedQty: number;
  readonly missingUnits: number;
  /** Most that can physically be there while those devices are missing. */
  readonly maxConsistentQty: number;
}

export interface StockCountSummary {
  readonly totalProducts: number;
  readonly matchedProducts: number;
  readonly discrepancyProducts: number;
  readonly totalUnits: number;
  readonly scannedUnits: number;
  readonly missingUnits: readonly StockCountUnitState[];
  readonly shortageQtyTotal: number;
  readonly surplusQtyTotal: number;
  readonly missingUnitsCostMinor: number;
  /** Shortage value at cost: missing IMEIs at their actual cost, the rest at average. */
  readonly shortageValueMinor: number;
  /** Surplus value at cost: average cost, or the typed cost on a zero-stock find. */
  readonly surplusValueMinor: number;
  /** True when some difference could not be valued (cost not loaded / not visible). */
  readonly valueIncomplete: boolean;
  readonly shortageItems: readonly StockCountDifferenceLine[];
  readonly surplusItems: readonly StockCountDifferenceLine[];
  /** Rows never touched and units never scanned — what «اعتبر الباقي مطابق» assumes. */
  readonly untouchedRows: number;
  /** Manual count contradicts unscanned IMEIs: approval is blocked. */
  readonly conflictItems: readonly StockCountConflictLine[];
}

/**
 * Compute live KPIs, the missing IMEI units and the difference VALUES for
 * the review shown before the owner PIN.
 *
 * `unitCostMinorByProduct` is the weighted-average unit cost per product
 * (loaded only for rows that actually differ); a missing entry values that
 * line as unknown (`valueIncomplete`) rather than inventing a zero.
 * `surplusCostMinorByProduct` is the typed unit cost for a zero-stock find.
 * Missing IMEI units always value at their own actual cost.
 */
export function computeStockCountSummary(
  rows: readonly StockCountRowState[],
  unitCostMinorByProduct: Readonly<Record<string, number | null>> = {},
  surplusCostMinorByProduct: Readonly<Record<string, number | null>> = {}
): StockCountSummary {
  let matchedProducts = 0;
  let discrepancyProducts = 0;
  let totalUnits = 0;
  let scannedUnits = 0;
  const missingUnits: StockCountUnitState[] = [];
  let shortageQtyTotal = 0;
  let surplusQtyTotal = 0;
  let missingUnitsCostMinor = 0;
  let shortageValueMinor = 0;
  let surplusValueMinor = 0;
  let valueIncomplete = false;
  const shortageItems: StockCountDifferenceLine[] = [];
  const surplusItems: StockCountDifferenceLine[] = [];
  const conflictItems: StockCountConflictLine[] = [];
  let untouchedRows = 0;

  for (const row of rows) {
    if (!row.touched) untouchedRows += 1;
    let rowMissingUnits = 0;
    let rowMissingCostMinor = 0;
    for (const u of row.units) {
      totalUnits += 1;
      if (u.scanned) {
        scannedUnits += 1;
      } else {
        rowMissingUnits += 1;
        missingUnits.push(u);
        missingUnitsCostMinor += u.unitCostMinor;
        rowMissingCostMinor += u.unitCostMinor;
        if (u.unitCostMinor <= 0) valueIncomplete = true;
      }
    }

    // Manual/IMEI conflict: counted more than can be there while those
    // registered devices are missing (e.g. counted 9 of 10, 5 registered
    // unscanned). The old summary said shortage 1 while Rust clamped the
    // settlement to shortage 5. Neither number is recordable until the
    // operator scans/marks the devices or corrects the manual count, so
    // the row is a conflict — excluded from shortage/surplus entirely.
    const maxConsistentQty = row.expectedQty - rowMissingUnits;
    if (rowMissingUnits > 0 && row.countedQty > maxConsistentQty) {
      discrepancyProducts += 1;
      conflictItems.push({
        productId: row.productId,
        name: row.name,
        countedQty: row.countedQty,
        missingUnits: rowMissingUnits,
        maxConsistentQty,
      });
      continue;
    }
    const diff = row.countedQty - row.expectedQty;
    if (diff === 0 && rowMissingUnits === 0) {
      matchedProducts += 1;
      continue;
    }
    discrepancyProducts += 1;
    const avgUnitCost = unitCostMinorByProduct[row.productId] ?? null;
    if (diff < 0) {
      const shortQty = -diff;
      shortageQtyTotal += shortQty;
      // The missing devices are part of the shortage and carry their actual
      // cost; only the untracked remainder values at the average.
      const untrackedShort = Math.max(0, shortQty - rowMissingUnits);
      let lineValue: number | null = rowMissingCostMinor;
      if (untrackedShort > 0) {
        if (avgUnitCost !== null && avgUnitCost > 0) {
          lineValue += untrackedShort * avgUnitCost;
        } else {
          lineValue = null;
          valueIncomplete = true;
        }
      }
      if (lineValue !== null) shortageValueMinor += lineValue;
      else shortageValueMinor += rowMissingCostMinor;
      shortageItems.push({
        productId: row.productId,
        name: row.name,
        qty: shortQty,
        valueMinor: lineValue,
      });
    } else if (diff > 0) {
      surplusQtyTotal += diff;
      const typedCost = surplusCostMinorByProduct[row.productId] ?? null;
      const unitCost =
        row.expectedQty === 0
          ? typedCost !== null && typedCost > 0
            ? typedCost
            : null
          : avgUnitCost !== null && avgUnitCost > 0
            ? avgUnitCost
            : null;
      const lineValue = unitCost === null ? null : diff * unitCost;
      if (lineValue === null) valueIncomplete = true;
      else surplusValueMinor += lineValue;
      surplusItems.push({
        productId: row.productId,
        name: row.name,
        qty: diff,
        valueMinor: lineValue,
      });
    } else if (rowMissingUnits > 0) {
      // Counted quantity matches but specific devices were never scanned:
      // approval retires them, so they are a shortage of those devices.
      shortageQtyTotal += rowMissingUnits;
      shortageValueMinor += rowMissingCostMinor;
      shortageItems.push({
        productId: row.productId,
        name: row.name,
        qty: rowMissingUnits,
        valueMinor: rowMissingCostMinor,
      });
    }
  }

  return {
    totalProducts: rows.length,
    matchedProducts,
    discrepancyProducts,
    totalUnits,
    scannedUnits,
    missingUnits,
    shortageQtyTotal,
    surplusQtyTotal,
    missingUnitsCostMinor,
    shortageValueMinor,
    surplusValueMinor,
    valueIncomplete,
    shortageItems,
    surplusItems,
    untouchedRows,
    conflictItems,
  };
}

/**
 * Build the reconciliation items payload for `reconcile_stock_count`.
 * Only rows with a quantity discrepancy or missing IMEI units are included,
 * and only from the rows handed in — the caller passes the SCOPED rows, so
 * settlement can never reach outside the chosen scope.
 */
export function buildReconcilePayload(
  rows: readonly StockCountRowState[],
  zeroStockSurplusCosts: Readonly<Record<string, number | null>> = {}
): StockCountItemInput[] {
  const items: StockCountItemInput[] = [];
  for (const row of rows) {
    const missingUnitIds = row.units.filter((u) => !u.scanned).map((u) => u.id);
    if (row.countedQty !== row.expectedQty || missingUnitIds.length > 0) {
      const item: StockCountItemInput = {
        productId: row.productId,
        countedQuantity: row.countedQty,
        // Frozen at count start: approval refuses if the live balance moved
        // since (a sale/receipt during counting), instead of booking the
        // movement as a false shortage or surplus.
        expectedQuantity: row.expectedQty,
        expectedMovementCount: row.movementCount ?? null,
        missingUnitIds,
      };
      const unitCostMinor = zeroStockSurplusCosts[row.productId];
      items.push(
        row.expectedQty === 0 && row.countedQty > 0
          ? { ...item, unitCostMinor: unitCostMinor ?? null }
          : item
      );
    }
  }
  return items;
}
