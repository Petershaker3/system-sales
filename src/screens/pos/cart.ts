// The open invoices on the sales screen (docs/ui/mockup-v1/pos.js,
// «الفاتورة»). Pure state transitions, so every rule here is unit-tested
// without a browser: tests in cart.test.ts.
//
// Several invoices can be open at once: the current one and those put on
// «انتظار» (F8). Stock is checked across all of them, so two held invoices can
// never promise the same last unit twice.
//
// Prices are the catalogue's. The backend reads them again inside the sale's
// transaction and refuses a total that differs (`confirmedTotalMinor`), so this
// file only has to be right for the screen, never trusted for money.

export interface SellableProduct {
  readonly id: string;
  readonly name: string;
  readonly priceMinor: number | null;
  readonly onHand: number;
  readonly serial?: boolean;
  readonly defaultWarrantyMonths?: number;
  /** قطعة/خدمة سريعة بلا رصيد مخزون (`one_off`). */
  readonly oneOff?: boolean;
  /** تكلفتها المكتوبة بالقرش، لو المدير كتبها. */
  readonly unitCostMinor?: number;
}

export interface CartLine {
  readonly lineId?: string;
  readonly productId: string;
  name: string;
  /**
   * The price charged on this line.
   *
   * Taken from the catalogue when the line is added, and refreshed by `reprice`
   * — unless `priceIsManual`, because a price the operator typed for this invoice
   * is theirs and re-reading the catalogue must not quietly overwrite it (`0035`).
   */
  unitPriceMinor: number;
  /**
   * True when `unitPriceMinor` was typed on this invoice rather than read off the
   * model (`0035`). «السعر للفاتورة دي بس» sets it; «احفظه سعر الموديل» does not,
   * because that path writes the price on the product and reloads the catalogue.
   */
  priceIsManual?: boolean;
  quantity: number;
  /** Line-level discount in piastres (`ADR-021`). */
  discountMinor?: number;
  readonly serial?: boolean;
  /**
   * «قطعة / خدمة سريعة» (`one_off`): بتتباع من غير رصيد مخزون، فمفيش فحص
   * مخزون عليها ولا IMEI، ومرتجعها ما بيرجعش للمخزن.
   */
  readonly oneOff?: boolean;
  /**
   * تكلفة القطعة/الخدمة اللي اتكتبت وقت البيع بالقرش (للمدير بس، والباك إند
   * بيرفضها من البيّاع). غيابها أو صفرها يعني التكلفة صفر — المكسب بيتحسب
   * على كده صراحة، مش قيمة مخترعة.
   */
  unitCostMinor?: number;
  imei?: string | null;
  /** Warranty duration in months (`0..60`, `ADR-023`). */
  warrantyMonths?: number;
}

/** A line the shop cannot fulfil from what it holds. */
export interface StockShortfall {
  readonly name: string;
  readonly wanted: number;
  readonly onHand: number;
}

/**
 * The lines whose quantity is more than the shelf holds.
 *
 * The backend refuses such a sale at commit ("COST_INSUFFICIENT_STOCK"), which
 * arrives after the customer has paid and reads as a bug. Said before the payment
 * instead, with the number and where to fix it — a product registered a minute ago
 * has no stock yet, so this is the common case, not an edge one (owner, 2026-11-02).
 */
export function stockShortfalls(
  lines: readonly CartLine[],
  onHandOf: (productId: string) => number | null,
): StockShortfall[] {
  const out: StockShortfall[] = [];
  for (const line of lines) {
    if (line.oneOff === true) continue;
    const onHand = onHandOf(line.productId);
    if (onHand === null) continue;
    if (line.quantity > onHand) {
      out.push({ name: line.name, wanted: line.quantity, onHand: Math.max(0, onHand) });
    }
  }
  return out;
}

/** What one shortfall says, in the shop's words. */
export function stockShortfallText(shortfall: StockShortfall): string {
  return `«${shortfall.name}»: مطلوب ${shortfall.wanted} والمخزن فيه ${shortfall.onHand} — استلم الكمية من «المخزن ← الاستلام» الأول.`;
}

/** A product id the backend can look up: the catalogue's UUID, nothing else. */
const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * The lines whose product id is not an identifier.
 *
 * The backend answered such a line with `SALE_NOT_FOUND`, which reads as «the
 * invoice does not exist» and sends the shopkeeper looking for a document that was
 * never missing. Checked here, before the call, so the operator is told what to do:
 * take the line out and add the item again.
 */
export function linesWithInvalidProductId(
  lines: readonly CartLine[],
): CartLine[] {
  return lines.filter((line) => !UUID_PATTERN.test(line.productId));
}

export interface Invoice {
  readonly id: string;
  lines: CartLine[];
  customerId: string | null;
  customerName: string;
  /** Invoice-level discount in piastres (`ADR-021`). */
  discountMinor?: number;
  /**
   * Money added above the net total (`0037`, owner 2026-11-09): delivery, a
   * fitted screen protector, a rounding the customer agreed to. Kept apart from
   * `discountMinor` so the receipt can show both and neither cancels the other.
   */
  surchargeMinor?: number;
  held: boolean;
}

export interface CartState {
  invoices: Invoice[];
  active: number;
  /** The selected line in the active invoice, or -1. */
  selected: number;
}

export type AddResult =
  | { readonly ok: true }
  | {
      readonly ok: false;
      readonly reason: 'no-price' | 'out-of-stock' | 'limit' | 'imei-taken';
      readonly available: number;
    };

let counter = 0;
function nextId(): string {
  counter += 1;
  return `inv-${Date.now().toString(36)}-${counter}`;
}

function nextLineId(): string {
  counter += 1;
  return `ln-${Date.now().toString(36)}-${counter}`;
}

export function newInvoice(id: string = nextId()): Invoice {
  return {
    id,
    lines: [],
    customerId: null,
    customerName: '',
    discountMinor: 0,
    surchargeMinor: 0,
    held: false,
  };
}

export function newCart(): CartState {
  return { invoices: [newInvoice()], active: 0, selected: -1 };
}

// Held invoices must survive leaving the sales screen and coming back:
// screens unmount on navigation (v-if in AppShell), so the cart lives here,
// outside the component. App restart still starts fresh.
let shared: CartState | null = null;
export function sharedCart(): CartState {
  if (shared === null) shared = newCart();
  return shared;
}
export function resetSharedCart(): void { shared = null; }
export function resetSharedCartForTests(): void { resetSharedCart(); }

export function current(state: CartState): Invoice {
  const inv = state.invoices[state.active];
  if (inv === undefined) throw new Error('cart has no active invoice');
  return inv;
}

/** Units of a product already promised on any open invoice. */
export function reserved(state: CartState, productId: string): number {
  let n = 0;
  for (const inv of state.invoices) for (const line of inv.lines) if (line.productId === productId) n += line.quantity;
  return n;
}

/** What is still free to sell of a product, after every open invoice. */
export function available(state: CartState, product: SellableProduct): number {
  return Math.max(0, product.onHand - reserved(state, product.id));
}

/** Every IMEI already promised on any open or held invoice. */
export function takenImeis(
  state: CartState,
  ignore?: { readonly invoiceIndex: number; readonly lineIndex: number }
): Set<string> {
  const out = new Set<string>();
  for (let i = 0; i < state.invoices.length; i++) {
    const inv = state.invoices[i];
    if (!inv) continue;
    for (let j = 0; j < inv.lines.length; j++) {
      if (ignore && ignore.invoiceIndex === i && ignore.lineIndex === j) continue;
      const imei = inv.lines[j]?.imei;
      if (imei) out.add(imei);
    }
  }
  return out;
}

/** Add units of a product to the current invoice, merging non-serial lines and keeping serial phones one line per unit. */
export function addProduct(
  state: CartState,
  product: SellableProduct,
  quantity = 1,
  imei: string | null = null,
  priceOverride: number | null = null
): AddResult {
  // A price typed on this invoice stands in for a missing model price (`0035`);
  // it does not replace the catalogue price of a model that has one.
  const price = priceOverride !== null && priceOverride > 0 ? priceOverride : product.priceMinor;
  if (price === null) return { ok: false, reason: 'no-price', available: 0 };
  if (product.oneOff === true) {
    // قطعة/خدمة سريعة: مفيش رصيد يتفحص، والسعر والتكلفة المكتوبين بيتثبتوا
    // على السطر. نفس الخدمة بنفس السعر والتكلفة بتندمج في سطر واحد؛ سعر أو
    // تكلفة مختلفة سطر لوحده عشان كل بيعة تفضل بحسابها.
    const inv = current(state);
    const at = inv.lines.findIndex(
      (line) =>
        line.productId === product.id &&
        line.oneOff === true &&
        line.unitPriceMinor === price &&
        (line.unitCostMinor ?? 0) === (product.unitCostMinor ?? 0),
    );
    if (at >= 0) {
      inv.lines[at]!.quantity += quantity;
      state.selected = at;
    } else {
      inv.lines.push({
        lineId: nextLineId(),
        productId: product.id,
        name: product.name,
        unitPriceMinor: price,
        priceIsManual: priceOverride !== null && priceOverride > 0,
        quantity,
        oneOff: true,
        unitCostMinor: product.unitCostMinor ?? 0,
        warrantyMonths: 0,
      });
      state.selected = inv.lines.length - 1;
    }
    return { ok: true };
  }
  const free = available(state, product);
  if (free <= 0) return { ok: false, reason: 'out-of-stock', available: 0 };
  if (quantity > free) return { ok: false, reason: 'limit', available: free };
  if (imei !== null && takenImeis(state).has(imei)) {
    return { ok: false, reason: 'imei-taken', available: free };
  }

  const inv = current(state);
  const defaultWarranty =
    typeof product.defaultWarrantyMonths === 'number'
      ? Math.max(0, Math.min(60, Math.floor(product.defaultWarrantyMonths)))
      : product.serial
        ? 12
        : 0;
  if (product.serial) {
    for (let k = 0; k < quantity; k++) {
      inv.lines.push({
        lineId: nextLineId(),
        productId: product.id,
        name: product.name,
        unitPriceMinor: price,
        priceIsManual: priceOverride !== null && priceOverride > 0,
        quantity: 1,
        serial: true,
        imei: k === 0 ? imei : null,
        warrantyMonths: defaultWarranty,
      });
    }
    state.selected = inv.lines.length - 1;
    return { ok: true };
  }

  const at = inv.lines.findIndex((line) => line.productId === product.id && !line.serial);
  if (at >= 0) {
    const line = inv.lines[at];
    if (line !== undefined) line.quantity += quantity;
    state.selected = at;
  } else {
    inv.lines.push({
      lineId: nextLineId(),
      productId: product.id,
      name: product.name,
      unitPriceMinor: price,
      priceIsManual: priceOverride !== null && priceOverride > 0,
      quantity,
      warrantyMonths: defaultWarranty,
    });
    state.selected = inv.lines.length - 1;
  }
  return { ok: true };
}

/**
 * Charge this line a different price, for this invoice only (`0035`).
 *
 * `minor === null` hands the line back to the model's price. A positive price
 * marks the line manual, so `reprice` leaves it alone until the invoice is
 * cleared — the catalogue changing underneath an open invoice is not a price the
 * operator agreed to.
 */
export function setLinePrice(
  state: CartState,
  lineIndex: number,
  minor: number | null
): boolean {
  const line = current(state).lines[lineIndex];
  if (line === undefined) return false;
  if (minor === null) {
    delete line.priceIsManual;
    return true;
  }
  if (!Number.isInteger(minor) || minor <= 0) return false;
  line.unitPriceMinor = minor;
  line.priceIsManual = true;
  return true;
}

/** Set or clear warranty months (`0..60`) on a line in the active invoice (`ADR-023`). */
export function setLineWarranty(
  state: CartState,
  lineIndex: number,
  warrantyMonths: number
): boolean {
  const inv = current(state);
  const line = inv.lines[lineIndex];
  if (!line) return false;
  if (!Number.isInteger(warrantyMonths) || warrantyMonths < 0 || warrantyMonths > 60) {
    return false;
  }
  line.warrantyMonths = warrantyMonths;
  return true;
}

/** Attach or clear an IMEI on a phone line in the active invoice. */
export function setLineImei(state: CartState, lineIndex: number, imei: string | null): boolean {
  const inv = current(state);
  const line = inv.lines[lineIndex];
  if (!line || !line.serial) return false;
  if (
    imei !== null &&
    takenImeis(state, { invoiceIndex: state.active, lineIndex }).has(imei)
  ) {
    return false;
  }
  line.imei = imei;
  return true;
}

/** Set the selected line's quantity outright (F2). Zero removes the line. */
export function setQuantity(state: CartState, product: SellableProduct, quantity: number): AddResult {
  const inv = current(state);
  const line = inv.lines[state.selected];
  if (line === undefined || line.productId !== product.id) return { ok: false, reason: 'limit', available: 0 };
  if (quantity <= 0) {
    removeLine(state, state.selected);
    return { ok: true };
  }
  if (line.oneOff !== true) {
    const free = available(state, product) + line.quantity;
    if (quantity > free) return { ok: false, reason: 'limit', available: free };
  }
  line.quantity = quantity;
  clampInvoiceDiscounts(inv);
  return { ok: true };
}

/** + / − on the selected line. Going below one removes it. */
export function changeQuantity(state: CartState, product: SellableProduct, delta: number): AddResult {
  const line = current(state).lines[state.selected];
  if (line === undefined) return { ok: false, reason: 'limit', available: 0 };
  return setQuantity(state, product, line.quantity + delta);
}

export function removeLine(state: CartState, index: number = state.selected): CartLine | null {
  const inv = current(state);
  const at = index < 0 ? inv.lines.length - 1 : index;
  const [line] = inv.lines.splice(at, 1);
  state.selected = Math.min(at, inv.lines.length - 1);
  clampInvoiceDiscounts(inv);
  return line ?? null;
}

export function moveSelection(state: CartState, delta: number): void {
  const n = current(state).lines.length;
  if (n === 0) return;
  state.selected = state.selected < 0 ? (delta > 0 ? 0 : n - 1) : Math.max(0, Math.min(n - 1, state.selected + delta));
}

export function lineGrossMinor(line: CartLine): number {
  return line.unitPriceMinor * line.quantity;
}

export function lineDiscountMinor(line: CartLine): number {
  const gross = lineGrossMinor(line);
  const raw = line.discountMinor ?? 0;
  if (raw <= 0) return 0;
  return Math.min(gross, raw);
}

export function lineNetMinor(line: CartLine): number {
  return lineGrossMinor(line) - lineDiscountMinor(line);
}

export interface DiscountSummary {
  readonly grossSubtotalMinor: number;
  readonly linesDiscountMinor: number;
  readonly linesNetSubtotalMinor: number;
  readonly invoiceDiscountMinor: number;
  readonly totalDiscountMinor: number;
  /** Net after every discount, before the surcharge. */
  readonly netTotalMinor: number;
  /** The extra added above the net total (`0037`). */
  readonly surchargeMinor: number;
  /** What the customer pays: `netTotalMinor + surchargeMinor`. */
  readonly totalMinor: number;
}

export function discountSummary(inv: Invoice): DiscountSummary {
  let grossSubtotalMinor = 0;
  let linesDiscountMinor = 0;
  for (const line of inv.lines) {
    grossSubtotalMinor += lineGrossMinor(line);
    linesDiscountMinor += lineDiscountMinor(line);
  }
  const linesNetSubtotalMinor = grossSubtotalMinor - linesDiscountMinor;
  const rawInv = inv.discountMinor ?? 0;
  const invoiceDiscountMinor =
    rawInv <= 0 ? 0 : Math.min(linesNetSubtotalMinor, rawInv);
  const totalDiscountMinor = linesDiscountMinor + invoiceDiscountMinor;
  const netTotalMinor = linesNetSubtotalMinor - invoiceDiscountMinor;
  const rawSurcharge = inv.surchargeMinor ?? 0;
  const surchargeMinor =
    Number.isFinite(rawSurcharge) && rawSurcharge > 0
      ? Math.min(MAX_SURCHARGE_MINOR, Math.round(rawSurcharge))
      : 0;
  return {
    grossSubtotalMinor,
    linesDiscountMinor,
    linesNetSubtotalMinor,
    invoiceDiscountMinor,
    totalDiscountMinor,
    netTotalMinor,
    surchargeMinor,
    totalMinor: netTotalMinor + surchargeMinor,
  };
}

/** The ceiling Rust enforces (`MAX_SURCHARGE_MINOR` in `0037`): 1,000,000 EGP. */
export const MAX_SURCHARGE_MINOR = 100_000_000;

function clampInvoiceDiscounts(inv: Invoice): void {
  let netLines = 0;
  for (const line of inv.lines) {
    const gross = lineGrossMinor(line);
    if ((line.discountMinor ?? 0) > gross) line.discountMinor = gross;
    if ((line.discountMinor ?? 0) < 0) line.discountMinor = 0;
    netLines += lineNetMinor(line);
  }
  if ((inv.discountMinor ?? 0) > netLines) inv.discountMinor = netLines;
  if ((inv.discountMinor ?? 0) < 0) inv.discountMinor = 0;
}

/**
 * Compute a discount in piastres from either a fixed piastre amount or a
 * percentage (`0..=100`), returning `null` when out of range (`ADR-021`).
 */
export function computeDiscountMinor(
  baseMinor: number,
  mode: 'amount' | 'percent',
  value: number
): number | null {
  if (!Number.isFinite(value) || value < 0 || baseMinor < 0) return null;
  if (mode === 'amount') {
    const rounded = Math.round(value);
    if (rounded < 0 || rounded > baseMinor) return null;
    return rounded;
  }
  if (value > 100) return null;
  const computed = Math.round((baseMinor * value) / 100);
  return Math.min(baseMinor, Math.max(0, computed));
}

/**
 * Exact integer comparison matching Rust's `discount_exceeds_limit`:
 * `totalDiscountMinor * 100 > grossSubtotalMinor * limitPct`.
 */
export function discountExceedsSellerLimit(
  grossSubtotalMinor: number,
  totalDiscountMinor: number,
  limitPct: number
): boolean {
  if (totalDiscountMinor <= 0) return false;
  if (grossSubtotalMinor <= 0) return true;
  return totalDiscountMinor * 100 > grossSubtotalMinor * limitPct;
}

/** Apply or clear a discount on a line in the active invoice (`ADR-021`). */
export function setLineDiscount(
  state: CartState,
  lineIndex: number,
  discountMinor: number
): boolean {
  const inv = current(state);
  const line = inv.lines[lineIndex];
  if (!line) return false;
  const gross = lineGrossMinor(line);
  if (!Number.isInteger(discountMinor) || discountMinor < 0 || discountMinor > gross) {
    return false;
  }
  line.discountMinor = discountMinor;
  clampInvoiceDiscounts(inv);
  return true;
}

/** Apply or clear the amount added above the net total (`0037`). */
export function setInvoiceSurcharge(state: CartState, surchargeMinor: number): boolean {
  const inv = current(state);
  if (
    !Number.isInteger(surchargeMinor) ||
    surchargeMinor < 0 ||
    surchargeMinor > MAX_SURCHARGE_MINOR
  ) {
    return false;
  }
  inv.surchargeMinor = surchargeMinor;
  return true;
}

/** Apply or clear an invoice-level discount on the active invoice (`ADR-021`). */
export function setInvoiceDiscount(
  state: CartState,
  discountMinor: number
): boolean {
  const inv = current(state);
  const { linesNetSubtotalMinor } = discountSummary(inv);
  if (
    !Number.isInteger(discountMinor) ||
    discountMinor < 0 ||
    discountMinor > linesNetSubtotalMinor
  ) {
    return false;
  }
  inv.discountMinor = discountMinor;
  return true;
}

export interface Totals {
  readonly totalMinor: number;
  readonly count: number;
}

export function totals(inv: Invoice): Totals {
  let count = 0;
  for (const line of inv.lines) {
    count += line.quantity;
  }
  const { totalMinor } = discountSummary(inv);
  return { totalMinor, count };
}

/** F8: put the current invoice on hold and open a fresh one. */
export function hold(state: CartState): boolean {
  const inv = current(state);
  if (inv.lines.length === 0) return false;
  inv.held = true;
  state.invoices.push(newInvoice());
  state.active = state.invoices.length - 1;
  state.selected = -1;
  return true;
}

/** `+` tab button: open a new invoice (holding the current one if it has items). */
export function openNewInvoice(state: CartState): boolean {
  const inv = current(state);
  if (inv.lines.length === 0) return false;
  return hold(state);
}

/** Switch to another open invoice; an empty current one is dropped, not held. */
export function switchTo(state: CartState, index: number): void {
  if (index === state.active) return;
  const now = current(state);
  const target = state.invoices[index];
  if (target === undefined) return;
  if (now.lines.length === 0 && now.customerName === '' && now.customerId === null)
    state.invoices.splice(state.active, 1);
  else now.held = true;
  target.held = false;
  state.active = state.invoices.indexOf(target);
  state.selected = target.lines.length - 1;
}

/** Cancel a held invoice. The current one is cleared instead (see `clear`). */
export function drop(state: CartState, index: number): void {
  if (index === state.active) return;
  const keep = current(state);
  state.invoices.splice(index, 1);
  state.active = state.invoices.indexOf(keep);
}

export function clear(state: CartState): void {
  const inv = current(state);
  inv.lines = [];
  inv.customerId = null;
  inv.customerName = '';
  inv.discountMinor = 0;
  state.selected = -1;
}

/** Attach or clear a customer on the current invoice (`ADR-020` §3). */
export function setInvoiceCustomer(
  state: CartState,
  customerId: string | null,
  customerName = ''
): void {
  const inv = current(state);
  inv.customerId = customerId;
  inv.customerName = customerName;
}

/** After a sale: the paid invoice closes and the next held one (or a fresh one) opens. */
export function closePaid(state: CartState): void {
  state.invoices.splice(state.active, 1);
  if (state.invoices.length === 0) state.invoices.push(newInvoice());
  const fresh = state.invoices.findIndex((inv) => !inv.held);
  if (fresh >= 0) state.active = fresh;
  else {
    state.invoices.push(newInvoice());
    state.active = state.invoices.length - 1;
  }
  state.selected = -1;
}

/** Change for a cash payment, or `null` when the cash does not cover the total. */
export function changeDue(totalMinor: number, cashMinor: number): number | null {
  return cashMinor >= totalMinor ? cashMinor - totalMinor : null;
}

/**
 * Bring every open invoice in line with a freshly read catalogue: new prices
 * and names are taken, and lines whose product can no longer be sold (archived,
 * or its price removed) are dropped. Returns the names of the dropped lines.
 */
export function reprice(state: CartState, catalogue: readonly SellableProduct[]): string[] {
  const byId = new Map(catalogue.map((product) => [product.id, product]));
  const dropped: string[] = [];
  for (const inv of state.invoices) {
    inv.lines = inv.lines.filter((line) => {
      // سطر القطعة/الخدمة السريعة مش في كتالوج البيع أصلًا (مخفي من البحث)،
      // وسعره وتكلفته متثبتين عليه — إعادة قراءة الكتالوج ما تمسحوش.
      if (line.oneOff === true) return true;
      const product = byId.get(line.productId);
      if (product === undefined) {
        dropped.push(line.name);
        return false;
      }
      if (product.priceMinor === null && line.priceIsManual !== true) {
        dropped.push(line.name);
        return false;
      }
      // A manual price survives a catalogue reload: it was typed for this
      // invoice, and «السعر للفاتورة دي بس» means the next reload is not its
      // owner (`0035`).
      if (line.priceIsManual !== true && product.priceMinor !== null) {
        line.unitPriceMinor = product.priceMinor;
      }
      line.name = product.name;
      return true;
    });
    clampInvoiceDiscounts(inv);
  }
  state.selected = Math.min(state.selected, current(state).lines.length - 1);
  return dropped;
}

/**
 * Net total of quick part/service lines sold at zero cost (absent cost is
 * zero). A seller may sell these only with the owner's approval — phone
 * biometric or PIN — bound to exactly this amount (Peter, 2026-12-31);
 * Rust enforces it, this only names the amount the prompt binds to.
 */
export function zeroCostServiceTotalMinor(lines: readonly CartLine[]): number {
  return lines
    .filter((line) => line.oneOff === true && (line.unitCostMinor ?? 0) === 0)
    .reduce(
      (sum, line) => sum + line.unitPriceMinor * line.quantity - (line.discountMinor ?? 0),
      0
    );
}

export function hasZeroCostService(lines: readonly CartLine[]): boolean {
  return lines.some((line) => line.oneOff === true && (line.unitCostMinor ?? 0) === 0);
}

/**
 * The one approval descriptor a sale may need. Seller + zero-cost service
 * binds to the service total; an over-limit discount riding the same
 * invoice is bound in the target (`sale_discount:<minor>`) so the single
 * owner approval covers both amounts exactly, mirroring Rust. A manager
 * keeps the plain discount descriptor, unchanged.
 */
export function saleApproval(
  lines: readonly CartLine[],
  totalDiscountMinor: number,
  discountNeedsApproval: boolean,
  isManager: boolean
): {
  label: string;
  operation:
    | { kind: 'seller_zero_cost_service'; amountMinor: number; target?: string }
    | { kind: 'sale_discount'; amountMinor: number };
} {
  if (!isManager && hasZeroCostService(lines)) {
    return {
      label:
        discountNeedsApproval
          ? 'موافقة المالك على خدمة بتكلفة صفر وخصم الفاتورة'
          : 'موافقة المالك على خدمة سريعة بتكلفة صفر',
      operation: {
        kind: 'seller_zero_cost_service',
        amountMinor: zeroCostServiceTotalMinor(lines),
        ...(discountNeedsApproval
          ? { target: `sale_discount:${totalDiscountMinor}` }
          : {}),
      },
    };
  }
  return {
    label: 'موافقة المالك على خصم الفاتورة',
    operation: { kind: 'sale_discount', amountMinor: totalDiscountMinor },
  };
}

/**
 * The exchange approval descriptor, mirroring Rust exactly. An ordinary
 * exchange binds only the original invoice. When the replacement carries a
 * zero-cost quick service (`zeroCostServiceTotalMinor` non-null, zero
 * included) and/or an over-limit discount, both amounts bind into the one
 * approval: amount = the zero-cost total when present, otherwise the
 * discount; target = original id plus `|seller_zero_cost_service:<minor>`
 * and/or `|sale_discount:<minor>`.
 */
export function exchangeApproval(
  originalSaleId: string,
  zeroCostServiceTotalMinor: number | null,
  totalDiscountMinor: number,
  discountNeedsApproval: boolean
): {
  label: string;
  operation: { kind: 'sale_exchange'; target: string; amountMinor?: number };
} {
  if (zeroCostServiceTotalMinor === null && !discountNeedsApproval) {
    return {
      label: 'موافقة المالك على استبدال الفاتورة',
      operation: { kind: 'sale_exchange', target: originalSaleId },
    };
  }
  let target = originalSaleId;
  if (zeroCostServiceTotalMinor !== null) {
    target += `|seller_zero_cost_service:${zeroCostServiceTotalMinor}`;
  }
  if (discountNeedsApproval) {
    target += `|sale_discount:${totalDiscountMinor}`;
  }
  const label =
    zeroCostServiceTotalMinor !== null && discountNeedsApproval
      ? 'موافقة المالك على الاستبدال وخدمة بتكلفة صفر وخصم الفاتورة'
      : zeroCostServiceTotalMinor !== null
        ? 'موافقة المالك على الاستبدال وخدمة سريعة بتكلفة صفر'
        : 'موافقة المالك على الاستبدال وخصم الفاتورة';
  return {
    label,
    operation: {
      kind: 'sale_exchange',
      target,
      amountMinor: zeroCostServiceTotalMinor ?? totalDiscountMinor,
    },
  };
}
