// The shop's phones, as one section (`screens/phones/PhonesScreen.vue`).
//
// A phone shop does not think in «quantity products»: it thinks in handsets —
// this model, this IMEI, this cost, this one is used. The data for that exists
// already (`list_all_product_units` + the catalogue) but it lived inside «المخزن»
// and «وضع البيع», so the owner had to assemble the picture himself.
//
// Everything here is pure: the screen reads, these functions count. The two
// questions the owner asked for are both functions of one list — «الجرد بالعدد»
// and «الجرد بالفلوس» — so they cannot disagree with each other by a bug in the
// screen.

import { normalize } from '../../ui/arabic.ts';
import { toLatinDigits } from '../../ui/format.ts';

/** The part of a registered device this section needs (`api/inventory.ts`). */
export interface PhoneUnitLike {
  readonly id: string;
  readonly productId: string;
  readonly imei: string;
  readonly imei2?: string | null;
  readonly color?: string | null;
  readonly unitCostMinor?: number;
  readonly conditionGrade?: string | null;
  readonly batteryHealthPct?: number | null;
  readonly sellerName?: string | null;
  readonly createdAt: number;
}

/** The part of a product this section needs (`api/catalog.ts`). */
export interface PhoneProductLike {
  readonly id: string;
  readonly name: string;
  readonly salePriceMinor: number | null;
  readonly disposition: string;
  readonly categoryId?: string | null;
  readonly status?: string;
  /**
   * The stock counter (`pos_catalog`). A serialized product can hold stock whose
   * IMEIs were never registered — the shop received a box and typed the quantity
   * — so the model's shelf is `registered + unregistered`, never just the units.
   */
  readonly onHand?: number;
  /** Authoritative shelf cost (`stock_levels.total_cost_minor`), manager only. */
  readonly totalCostMinor?: number | null;
  /** `serial_optional` / `serial_required` for anything sold by IMEI (`ADR-019`). */
  readonly tracking?: string;
  /** `keypad` («زراير») or `touch` («سمارت») from the phone's own record. */
  readonly deviceType?: 'touch' | 'keypad' | null;
}

/** One model of phone, with what the shop has of it. */
export interface PhoneModelRow {
  readonly productId: string;
  readonly name: string;
  /** Sale price as the catalogue has it; `null` means «not priced yet», not zero. */
  readonly salePriceMinor: number | null;
  /** Handsets on the shelf right now: registered units plus unregistered stock. */
  readonly available: number;
  /**
   * Stock the stock counter holds but no handset row accounts for. Not an error —
   * a box of phones can be received by quantity — but an unregistered phone has no
   * IMEI to sell, so the screen says how many and where to fix it.
   */
  readonly unregistered: number;
  readonly usedCount: number;
  readonly newCount: number;
  /** What the shelf cost: the authoritative stock total when loaded. */
  readonly costMinor: number;
  /** Sum of registered handsets' own costs (per-IMEI detail). */
  readonly registeredCostMinor: number;
  /** What the shelf is expected to bring at the catalogue price (`null` with no price). */
  readonly saleMinor: number | null;
  /** Average cost per handset, rounded down to the piastre; zero when none is held. */
  readonly avgCostMinor: number;
  /** The newest handset, for «آخر استلام» — the shelf's freshness at a glance. */
  readonly newestAt: number;
  /** The oldest registered handset — «أقدم جهاز في الرف», never the newest. */
  readonly oldestAt: number;
  readonly categoryId: string | null;
  /** `keypad` («زراير») or `touch` («سمارت»); `null` when never typed. */
  readonly deviceType: 'touch' | 'keypad' | null;
}

/**
 * Is this handset used rather than new?
 *
 * A used phone is registered with its condition (and usually a battery health);
 * a new one has neither (`ADR-032` — the two registrations differ in exactly
 * those fields). Reading it from the fields rather than from the category keeps
 * the answer true even when a shop files a used phone under the new-phones tree.
 */
export function isUsedUnit(unit: PhoneUnitLike): boolean {
  if (unit.conditionGrade !== null && unit.conditionGrade !== undefined && unit.conditionGrade !== '') {
    return true;
  }
  return unit.batteryHealthPct !== null && unit.batteryHealthPct !== undefined;
}

/**
 * Which catalogue products are phones.
 *
 * Three ways a handset can be filed, and all three are the same thing to a shop:
 *   * `serialized` — the disposition that owns IMEIs;
 *   * `one_off` — the single-handset product a small shop makes when it buys one
 *     trade-in;
 *   * `serial_optional` / `serial_required` tracking — a phone that was registered
 *     as a tracked product and keeps a counter of its own.
 *
 * Reading tracking as well as disposition matters: a phone registered before the
 * dispositions split is still a phone. An archived product is not — nobody sells
 * it, so there is nothing to count.
 */
export function isPhoneProduct(product: PhoneProductLike): boolean {
  if (product.status === 'archived') return false;
  if (product.disposition === 'serialized' || product.disposition === 'one_off') return true;
  return product.tracking === 'serial_optional' || product.tracking === 'serial_required';
}

/** Group handsets under their models, biggest shelf value first. */
export function buildPhoneModels(
  products: readonly PhoneProductLike[],
  units: readonly PhoneUnitLike[],
): PhoneModelRow[] {
  const byId = new Map(products.filter(isPhoneProduct).map((p) => [p.id, p]));
  const rows = new Map<string, PhoneModelRow & { costMinor: number; saleMinor: number | null; registered: number }>();

  // Every phone model starts on the list, even with an empty shelf: «الرصيد صفر»
  // is a fact the owner wants to see, not a row that disappears.
  for (const product of byId.values()) {
    rows.set(product.id, {
      productId: product.id,
      name: product.name,
      salePriceMinor: product.salePriceMinor,
      available: 0,
      unregistered: 0,
      usedCount: 0,
      newCount: 0,
      costMinor: 0,
      registeredCostMinor: 0,
      saleMinor: 0,
      avgCostMinor: 0,
      newestAt: 0,
      oldestAt: 0,
      categoryId: product.categoryId ?? null,
      registered: 0,
      deviceType: product.deviceType ?? null,
    });
  }

  for (const unit of units) {
    const product = byId.get(unit.productId);
    // A handset whose product was archived (or is not a phone at all) still holds
    // money on the shelf, so it is counted under its own name rather than dropped.
    const row = rows.get(unit.productId) ?? {
      productId: unit.productId,
      name: product?.name ?? 'صنف مش في الكتالوج',
      salePriceMinor: product?.salePriceMinor ?? null,
      available: 0,
      unregistered: 0,
      usedCount: 0,
      newCount: 0,
      costMinor: 0,
      registeredCostMinor: 0,
      saleMinor: 0,
      avgCostMinor: 0,
      newestAt: 0,
      oldestAt: 0,
      categoryId: product?.categoryId ?? null,
      registered: 0,
      deviceType: product?.deviceType ?? null,
    };
    const used = isUsedUnit(unit);
    const cost = unit.unitCostMinor ?? 0;
    rows.set(unit.productId, {
      ...row,
      available: row.available + 1,
      registered: row.registered + 1,
      usedCount: row.usedCount + (used ? 1 : 0),
      newCount: row.newCount + (used ? 0 : 1),
      costMinor: row.costMinor + cost,
      registeredCostMinor: row.registeredCostMinor + cost,
      newestAt: Math.max(row.newestAt, unit.createdAt),
      oldestAt:
        unit.createdAt > 0 && (row.oldestAt === 0 || unit.createdAt < row.oldestAt)
          ? unit.createdAt
          : row.oldestAt,
    });
  }

  return [...rows.values()]
    .map(({ registered, ...row }) => {
      const product = byId.get(row.productId);
      const onHand = product?.onHand ?? registered;
      const available = Math.max(registered, onHand);
      // Authoritative total includes unregistered handsets received by
      // quantity; the registered sum alone under-reported purchase value.
      const costMinor =
        product?.totalCostMinor !== null && product?.totalCostMinor !== undefined
          ? product.totalCostMinor
          : row.registeredCostMinor;
      return {
        ...row,
        costMinor,
        available,
        unregistered: available - registered,
        // What the shelf would bring: every handset on it, at the catalogue price.
        // Computing it from the registered units alone under-reported the shelf of
        // a shop that received a box by quantity.
        saleMinor: row.salePriceMinor === null ? null : row.salePriceMinor * available,
        // The average is over the handsets whose cost is known — an unregistered
        // one has no cost figure anywhere, and inventing one would put a made-up
        // number in the owner's shelf value.
        // With the authoritative total the average covers every handset;
        // without it, only the registered ones whose cost is known.
        avgCostMinor:
          product?.totalCostMinor !== null && product?.totalCostMinor !== undefined
            ? available === 0
              ? 0
              : Math.floor(costMinor / available)
            : registered === 0
              ? 0
              : Math.floor(row.registeredCostMinor / registered),
      };
    })
    .sort((a, b) => {
      if (b.costMinor !== a.costMinor) return b.costMinor - a.costMinor;
      return a.name.localeCompare(b.name);
    });
}

/**
 * Does an IMEI answer the digits typed? Exact, or by its tail — the last four
 * (or more) digits are what a person reads off a box. A run of digits from the
 * middle of some other IMEI is not a match: it names no device.
 */
export function imeiMatches(query: string, imei: string, imei2?: string | null): boolean {
  const digits = toLatinDigits(query).replace(/\D/g, '');
  if (digits.length < 4) return false;
  return [imei, imei2 ?? ''].some((value) => {
    const clean = toLatinDigits(value).replace(/\D/g, '');
    return clean !== '' && (clean === digits || clean.endsWith(digits));
  });
}

/** Is what was typed an IMEI search (digits only, at least the last four)? */
export function isImeiQuery(query: string): boolean {
  const trimmed = toLatinDigits(query.trim());
  return trimmed !== '' && /^[\d\s-]+$/.test(trimmed) && trimmed.replace(/\D/g, '').length >= 4;
}

/**
 * Does this handset match what was typed?
 *
 * The IMEI (either of the two) matches exact or by its tail; a model matches on
 * its name, a handset on its colour.
 */
export function matchesPhone(
  query: string,
  fields: {
    readonly name?: string;
    readonly imei?: string;
    readonly imei2?: string | null;
    readonly color?: string | null;
  },
): boolean {
  const q = normalize(query);
  if (q === '') return true;
  if (imeiMatches(query, fields.imei ?? '', fields.imei2)) return true;
  if (isImeiQuery(query)) return false;
  const haystack = normalize(`${fields.name ?? ''} ${fields.color ?? ''}`);
  return haystack.includes(q);
}

/** How many whole days a handset has been on the shelf. */
export function daysInStock(createdAt: number, nowMs: number): number {
  if (!Number.isFinite(createdAt) || createdAt <= 0) return 0;
  const days = Math.floor((nowMs - createdAt) / 86_400_000);
  return days < 0 ? 0 : days;
}

// --- new vs used: two shelves, never one mixed list ---------------------------
//
// The owner said it plainly (2026-10-23): «المستعمل ميتخلطش بالجديد، كل حاجة
// لوحدها». That is not a filter on a screen — it is the shape of the data. A used
// handset carries a condition, a new one does not, so every total below is a total
// of one kind only, and there is no function that returns their sum.

/** Which shelf a handset sits on. */
export type PhoneKind = 'new' | 'used';

/** One registered handset, as this section shows it. */
export interface PhoneHandset {
  readonly id: string;
  readonly productId: string;
  readonly name: string;
  readonly brand: string;
  readonly imei: string;
  readonly imei2?: string | null;
  readonly color: string;
  /** Who sold a used handset to the shop, when it was written down. */
  readonly sellerName?: string | null;
  readonly used: boolean;
  readonly costMinor: number;
  readonly salePriceMinor: number | null;
  readonly createdAt: number;
  readonly conditionGrade: string | null;
  readonly batteryHealthPct: number | null;
}

/**
 * Which shelf a *model* belongs to when its stock counter holds phones nobody
 * registered an IMEI for.
 *
 * A model that holds only used handsets is a used model; the moment it also holds
 * a new one it is a new-shelf model, and its unregistered stock is counted there.
 */
export function modelKind(row: PhoneModelRow): PhoneKind {
  return row.usedCount > 0 && row.newCount === 0 ? 'used' : 'new';
}

/** One model, with the handsets of a single kind under it. */
export interface PhoneShelfCard {
  readonly productId: string;
  readonly name: string;
  readonly brand: string;
  /** `keypad` («زراير») or `touch` («سمارت») — the model's own type. */
  readonly deviceType: 'touch' | 'keypad' | null;
  readonly salePriceMinor: number | null;
  /** The handsets themselves, newest first. */
  readonly handsets: readonly PhoneHandset[];
  /** Stock the counter holds with no IMEI row — counted, then named as a gap. */
  readonly unregistered: number;
  /** Handsets on the shelf: registered units plus unregistered stock. */
  readonly count: number;
  /** What those handsets cost; unregistered ones have no cost to add. */
  readonly costMinor: number;
  /** `count × salePrice`; `null` when the catalogue has no price for the model. */
  readonly saleMinor: number | null;
  /** Average cost over the handsets whose cost is known. */
  readonly avgCostMinor: number;
  /** Handsets carrying a registered IMEI — «منهم X برقم». */
  readonly registered: number;
  /** Oldest / newest registered handset (`0` when none is registered). */
  readonly oldestAt: number;
  readonly newestAt: number;
  readonly categoryId: string | null;
}

/**
 * Build the shelf of one kind: every model that had a handset of that kind, with
 * those handsets under it. The other kind never appears — not as a column, not in
 * a total, not as a zero.
 */
export function buildShelfCards(
  models: readonly PhoneModelRow[],
  handsets: readonly PhoneHandset[],
  kind: PhoneKind,
): PhoneShelfCard[] {
  const used = kind === 'used';
  const out: PhoneShelfCard[] = [];

  for (const model of models) {
    const mine = handsets
      .filter((h) => h.productId === model.productId && h.used === used)
      .sort((a, b) => b.createdAt - a.createdAt);
    const unregistered = modelKind(model) === kind ? model.unregistered : 0;

    // A used-only model has no shelf here, and a new-only model has none on the
    // used screen — the two lists are never the same list with a filter on it.
    if (mine.length === 0 && unregistered === 0) continue;

    const count = mine.length + unregistered;
    const registeredKindCost = mine.reduce((sum, h) => sum + h.costMinor, 0);
    // The unregistered remainder of the authoritative total sits on the
    // shelf that holds the unregistered stock, so new+used still sum to
    // the model's purchase value exactly once.
    const remainder =
      modelKind(model) === kind ? model.costMinor - model.registeredCostMinor : 0;
    const costMinor = registeredKindCost + remainder;
    const brand =
      mine[0]?.brand ?? handsets.find((h) => h.productId === model.productId)?.brand ?? '';

    out.push({
      productId: model.productId,
      name: model.name,
      brand,
      deviceType: model.deviceType,
      salePriceMinor: model.salePriceMinor,
      handsets: mine,
      unregistered,
      count,
      costMinor,
      saleMinor: model.salePriceMinor === null ? null : model.salePriceMinor * count,
      avgCostMinor:
        remainder !== 0
          ? count === 0
            ? 0
            : Math.floor(costMinor / count)
          : mine.length === 0
            ? 0
            : Math.floor(registeredKindCost / mine.length),
      registered: mine.length,
      oldestAt: mine.reduce(
        (oldest, h) => (h.createdAt > 0 && (oldest === 0 || h.createdAt < oldest) ? h.createdAt : oldest),
        0,
      ),
      newestAt: mine.reduce((newest, h) => Math.max(newest, h.createdAt), 0),
      categoryId: model.categoryId,
    });
  }

  return out.sort((a, b) => b.costMinor - a.costMinor || a.name.localeCompare(b.name));
}

/** What one kind of shelf holds. Never mixed with the other kind. */
export interface PhoneKindTotals {
  readonly models: number;
  readonly units: number;
  readonly unregistered: number;
  readonly costMinor: number;
  /** `null` while a model on this shelf has no price. */
  readonly saleMinor: number | null;
}

export function cardsTotals(cards: readonly PhoneShelfCard[]): PhoneKindTotals {
  let models = 0;
  let units = 0;
  let unregistered = 0;
  let costMinor = 0;
  let saleMinor = 0;
  let priced = true;

  for (const card of cards) {
    models += 1;
    units += card.count;
    unregistered += card.unregistered;
    costMinor += card.costMinor;
    if (card.saleMinor === null) priced = false;
    else saleMinor += card.saleMinor;
  }

  return {
    models,
    units,
    unregistered,
    costMinor,
    saleMinor: priced ? saleMinor : null,
  };
}

/** One company's share of a shelf, for the count strip. */
export interface PhoneCompanyCount {
  readonly name: string;
  readonly units: number;
  readonly costMinor: number;
  readonly saleMinor: number | null;
  /** Share of the shelf by number, 0–100, rounded. */
  readonly sharePct: number;
}

/** The same shelf, grouped by the company that made the phones. */
export function companyCounts(cards: readonly PhoneShelfCard[]): PhoneCompanyCount[] {
  const map = new Map<string, { units: number; costMinor: number; sale: number; priced: boolean }>();
  let total = 0;

  for (const card of cards) {
    const name = card.brand === '' ? 'بدون شركة' : card.brand;
    const current = map.get(name) ?? { units: 0, costMinor: 0, sale: 0, priced: true };
    total += card.count;
    map.set(name, {
      units: current.units + card.count,
      costMinor: current.costMinor + card.costMinor,
      sale: current.sale + (card.saleMinor ?? 0),
      priced: current.priced && card.saleMinor !== null,
    });
  }

  return [...map.entries()]
    .map(([name, v]) => ({
      name,
      units: v.units,
      costMinor: v.costMinor,
      saleMinor: v.priced ? v.sale : null,
      sharePct: total === 0 ? 0 : Math.round((v.units / total) * 100),
    }))
    .sort((a, b) => b.units - a.units || b.costMinor - a.costMinor || a.name.localeCompare(b.name));
}

/**
 * «زراير» or «سمارت» (`ADR-019`): the type a phone's own record carries.
 *
 * A model whose type was never typed is counted as a smartphone — every phone
 * the shop has today is one — so a shelf can be read by type without a hole in
 * it. The unknown stays `null` in the data; only the word is a default.
 */
export function phoneKindOf(deviceType: 'touch' | 'keypad' | null | undefined): 'touch' | 'keypad' {
  return deviceType === 'keypad' ? 'keypad' : 'touch';
}

/** The word the owner uses for a kind of phone. */
export function phoneKindWord(deviceType: 'touch' | 'keypad' | null | undefined): string {
  return phoneKindOf(deviceType) === 'keypad' ? 'زراير' : 'سمارت';
}

/** How many of this shelf's models are of each kind, for the filter buttons. */
export function kindCounts(
  cards: readonly { readonly deviceType: 'touch' | 'keypad' | null }[]
): { readonly touch: number; readonly keypad: number } {
  let touch = 0;
  let keypad = 0;
  for (const card of cards) {
    if (phoneKindOf(card.deviceType) === 'keypad') keypad += 1;
    else touch += 1;
  }
  return { touch, keypad };
}

// --- collapsed details, search, sorting (display only) -----------------------
//
// The model row is always visible; the IMEI lines live under «باقي التفاصيل»,
// collapsed by default. These helpers decide what a search shows and in what
// order the models sit, so the screen only renders the answer.

/** Cost figures are the owner's: a seller reads counts and sale prices only. */
export function canSeePhoneCost(role: string | null | undefined): boolean {
  return role === 'manager';
}

/** How long the oldest (and newest) registered handset has sat on the shelf. */
export function shelfAgeDays(
  card: Pick<PhoneShelfCard, 'oldestAt' | 'newestAt'>,
  nowMs: number,
): { readonly oldestDays: number; readonly newestDays: number } | null {
  if (card.oldestAt <= 0) return null;
  return {
    oldestDays: daysInStock(card.oldestAt, nowMs),
    newestDays: daysInStock(card.newestAt, nowMs),
  };
}

export type PhoneSort = 'default' | 'name' | 'newest' | 'oldest' | 'value';

export const PHONE_SORT_LABELS: Record<PhoneSort, string> = {
  default: 'الافتراضي (بالعدد)',
  name: 'بالاسم',
  newest: 'أحدث استلام',
  oldest: 'أقدم في الرف',
  value: 'أعلى قيمة',
};

const byBrandName = (a: PhoneShelfCard, b: PhoneShelfCard): number =>
  (a.brand || '\uffff').localeCompare(b.brand || '\uffff', 'ar') ||
  a.name.localeCompare(b.name, 'ar');

/** Order the models of one shelf. Never mutates the input. */
export function sortShelfCards<T extends PhoneShelfCard>(
  cards: readonly T[],
  sort: PhoneSort,
): T[] {
  const out = [...cards];
  switch (sort) {
    case 'name':
      return out.sort(byBrandName);
    case 'newest':
      return out.sort((a, b) => b.newestAt - a.newestAt || byBrandName(a, b));
    case 'oldest':
      // The model whose oldest device has waited longest first; a model with
      // no registered device has no age to rank, so it goes last.
      return out.sort((a, b) => {
        if (a.oldestAt === 0 && b.oldestAt === 0) return byBrandName(a, b);
        if (a.oldestAt === 0) return 1;
        if (b.oldestAt === 0) return -1;
        return a.oldestAt - b.oldestAt || byBrandName(a, b);
      });
    case 'value':
      // Sale value, not cost: the order itself must not leak cost to a seller.
      return out.sort(
        (a, b) => (b.saleMinor ?? -1) - (a.saleMinor ?? -1) || b.count - a.count || byBrandName(a, b),
      );
    default:
      return out.sort((a, b) => b.count - a.count || byBrandName(a, b));
  }
}

/** What one model shows under a search, and whether it opens by itself. */
export interface PhoneSearchView {
  /** Handsets to show when the details are open. */
  readonly handsets: readonly PhoneHandset[];
  /** How many of the model's handsets the search picked out. */
  readonly matched: number;
  /** The model's whole count, quantity included — «matched من total بالبحث». */
  readonly total: number;
  /** True when the search narrowed to devices: open the model unasked. */
  readonly autoExpand: boolean;
  /** True when the search narrowed the model, so the count needs explaining. */
  readonly narrowed: boolean;
}

/**
 * Apply a search to one model card. `null` means the model is not in the
 * results at all.
 *
 * An IMEI search (exact or last digits, either IMEI) picks devices, opens the
 * model, and says «1 من 10 بالبحث». A model/brand search keeps the whole model
 * (details stay collapsed until asked). A colour search picks devices like an
 * IMEI search does.
 */
export function searchShelfCard(card: PhoneShelfCard, query: string): PhoneSearchView | null {
  const q = query.trim();
  if (q === '') {
    return { handsets: card.handsets, matched: card.count, total: card.count, autoExpand: false, narrowed: false };
  }
  if (isImeiQuery(q)) {
    const handsets = card.handsets.filter((h) => imeiMatches(q, h.imei, h.imei2));
    if (handsets.length === 0) return null;
    return { handsets, matched: handsets.length, total: card.count, autoExpand: true, narrowed: true };
  }
  if (matchesPhone(q, { name: `${card.name} ${card.brand}` })) {
    return { handsets: card.handsets, matched: card.count, total: card.count, autoExpand: false, narrowed: false };
  }
  const handsets = card.handsets.filter((h) => matchesPhone(q, { color: h.color }));
  if (handsets.length === 0) return null;
  return { handsets, matched: handsets.length, total: card.count, autoExpand: true, narrowed: true };
}

// Collapse state: two sets, because a search-opened model must still be
// closable by hand without forgetting what the owner opened himself.
export interface PhoneExpansion {
  readonly opened: ReadonlySet<string>;
  readonly searchClosed: ReadonlySet<string>;
}

export function phoneCardKey(kind: PhoneKind, productId: string): string {
  return `${kind}:${productId}`;
}

export function isCardExpanded(key: string, state: PhoneExpansion, autoExpand: boolean): boolean {
  return autoExpand ? !state.searchClosed.has(key) : state.opened.has(key);
}

export function toggleCardExpansion(
  key: string,
  state: PhoneExpansion,
  autoExpand: boolean,
): PhoneExpansion {
  const opened = new Set(state.opened);
  const searchClosed = new Set(state.searchClosed);
  if (autoExpand) {
    if (searchClosed.has(key)) searchClosed.delete(key);
    else searchClosed.add(key);
  } else if (opened.has(key)) {
    opened.delete(key);
  } else {
    opened.add(key);
  }
  return { opened, searchClosed };
}

export function expandAllCards(
  keys: readonly string[],
  state: PhoneExpansion,
): PhoneExpansion {
  return { opened: new Set([...state.opened, ...keys]), searchClosed: new Set() };
}

export function collapseAllCards(
  keys: readonly string[],
  state: PhoneExpansion,
): PhoneExpansion {
  const opened = new Set(state.opened);
  for (const key of keys) opened.delete(key);
  return { opened, searchClosed: new Set([...state.searchClosed, ...keys]) };
}

/**
 * The last merchant each model was received from, from the receiving log
 * (newest first). A model nobody named a merchant for is simply absent —
 * the screen shows nothing rather than inventing one.
 */
export function latestMerchantByProduct(
  receipts: readonly { readonly productId: string; readonly supplierName: string | null }[],
): Map<string, string> {
  const out = new Map<string, string>();
  for (const receipt of receipts) {
    const name = receipt.supplierName?.trim();
    if (name && !out.has(receipt.productId)) out.set(receipt.productId, name);
  }
  return out;
}

/** «ضمان 12 شهر» from the shop's warranty setting (months); `null` when unset. */
export function warrantyText(monthsRaw: string | number | null | undefined): string | null {
  const months = typeof monthsRaw === 'number' ? monthsRaw : Number.parseInt(monthsRaw ?? '', 10);
  if (!Number.isFinite(months) || months <= 0) return null;
  if (months === 1) return 'ضمان شهر';
  if (months === 2) return 'ضمان شهرين';
  return `ضمان ${months} شهر`;
}
