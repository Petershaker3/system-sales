/**
 * Stock and costing API (SP-2, `ADR-013`, `ADR-015`).
 *
 * A thin typed wrapper over `invoke`, like the other `api/` files. Every function is a
 * use case that already exists in Rust; this file decides nothing about
 * permission, rounding or cost. In particular it never computes an average — the
 * ceiling rule lives in `domain/costing` and the value comes back from Rust
 * already rounded.
 *
 * Every product counted by quantity is costed by moving average (ADR-016 #7);
 * FIFO and switching the method were retired in plan item 1.3.
 *
 * `totalCostMinor` is nullable and the null is meaningful: `null` means the
 * product was never stocked, `0` would mean free stock. Nothing here collapses
 * them.
 */

import { invoke } from '@tauri-apps/api/core';

/**
 * A product's stock position.
 *
 * `effectiveCostMinor` comes from Rust: the moving-average total, or zero for a
 * product nobody has received yet.
 */
export interface StockPosition {
  readonly productId: string;
  readonly quantity: number;
  /** `null` when the product was never stocked. Not the same as zero. */
  readonly totalCostMinor: number | null;
  readonly effectiveCostMinor: number;
  /** The item's default merchant (`0060`); `null` when never sourced. */
  readonly supplierId: string | null;
  readonly supplierName: string | null;
  /** `null` means «no price yet» — never `0`. */
  readonly salePriceMinor: number | null;
  /** Pieces on hand carrying a registered IMEI — «منهم X برقم» (`0060`). */
  readonly registeredUnitCount: number;
  readonly brandId?: string | null;
  readonly model?: string | null;
  readonly deviceType?: 'touch' | 'keypad' | null;
  readonly storageGb?: number | null;
  readonly ramGb?: number | null;
}

/** What one movement changed. */
export interface StockOutcome {
  readonly productId: string;
  readonly quantity: number;
  /** Cost of the units removed; zero for a receipt. */
  readonly costMinor: number;
}

/** One registered `in_stock` device unit (`ADR-019`, `ADR-032`). */
export interface ProductUnit {
  readonly id: string;
  readonly productId: string;
  readonly imei: string;
  readonly imei2: string | null;
  readonly color: string | null;
  readonly unitCostMinor?: number;
  readonly conditionGrade?: 'A' | 'B' | 'C' | string | null;
  readonly batteryHealthPct?: number | null;
  readonly accessories?: string | null;
  readonly intakeNote?: string | null;
  readonly sellerName?: string | null;
  readonly sellerPhone?: string | null;
  readonly sellerNationalId?: string | null;
  readonly createdAt: number;
}

/**
 * Receive stock at a known unit cost. Routine work: no re-authentication.
 * Refuses a negative quantity or unit cost (`COST_*`).
 *
 * `supplierName` is the operator's own label for who delivered it (decision D1):
 * optional, and blank means nobody named one. There is no supplier registry and
 * no purchase document — the shop's supplier list is derived from the receipts
 * themselves, so this is a label on one delivery and nothing more.
 *
 * `imeis` is the optional list of 15-digit Luhn-checked IMEIs for serialized
 * products (`ADR-019`).
 */
export async function receiveStock(
  productId: string,
  quantity: number,
  unitCostMinor: number,
  supplierName?: string,
  imeis?: readonly string[]
): Promise<StockOutcome> {
  return invoke<StockOutcome>('receive_stock', {
    productId,
    quantity,
    unitCostMinor,
    supplierName: supplierName ?? null,
    imeis: imeis ? [...imeis] : null,
  });
}

/**
 * Receive first-time opening stock already on the shelf (`ADR-016` #30, `ADR-019`).
 * Sensitive: spends one owner PIN approval (`OWNER_APPROVAL_REQUIRED` without one)
 * and takes no supplier name.
 */
export async function receiveOpeningStock(
  productId: string,
  quantity: number,
  unitCostMinor: number,
  imeis?: readonly string[]
): Promise<StockOutcome> {
  return invoke<StockOutcome>('receive_opening_stock', {
    productId,
    quantity,
    unitCostMinor,
    imeis: imeis ? [...imeis] : null,
  });
}

/** List registered `in_stock` device units for a product (`ADR-019`). */
export async function listProductUnits(productId: string): Promise<ProductUnit[]> {
  return invoke<ProductUnit[]>('list_product_units', { productId });
}

/** List all registered `in_stock` device units across all active products (`ADR-034`, Plan item 2.4). */
export async function listAllProductUnits(): Promise<ProductUnit[]> {
  return invoke<ProductUnit[]>('list_all_product_units');
}

/**
 * Give a device its real IMEI after it was registered without one.
 *
 * A used handset with no IMEI gets the shop's own stand-in number, shown as
 * «بدون IMEI». This replaces it with the number on the box, while the piece is
 * still in stock; the backend refuses a number another device already holds.
 */
export async function setUnitImei(unitId: string, imei: string): Promise<string> {
  return invoke<string>('set_unit_imei', { unitId, imei });
}

/** Update descriptive fields on an in-stock phone. Cost is intentionally immutable here. */
export async function updateUnitDetails(
  unitId: string,
  details: Omit<ProductUnit, 'id' | 'productId' | 'createdAt'> & { readonly reason?: string | null },
): Promise<void> {
  return invoke<void>('update_unit_details', { unitId, details });
}

/** One product's physical count input during a Stock Count reconciliation (`ADR-034`). */
export interface StockCountItemInput {
  readonly productId: string;
  readonly countedQuantity: number;
  /**
   * The balance when counting STARTED. When present, approval refuses the
   * whole count if the live balance moved since (a sale or receipt during
   * counting) instead of booking that movement as a false difference.
   * Absent keeps the old absolute behaviour (single-item corrections).
   */
  readonly expectedQuantity?: number | null;
  /**
   * Stock movements for this product when counting started. Approval refuses
   * when the count changed even if the balance returned to the same figure
   * (sale + return during counting — ABA).
   */
  readonly expectedMovementCount?: number | null;
  readonly missingUnitIds?: readonly string[];
  readonly unitCostMinor?: number | null;
}

/** The count session every movement of one approval is linked to. */
export interface StockCountSession {
  /** e.g. `SC-20261229-AB12`; stored as the movements' `document_id`. */
  readonly sessionId: string;
  /** Reason + note as written on each movement. */
  readonly note?: string | null;
}

/** Summary of what a Stock Count reconciliation changed (`ADR-034`). */
export interface StockCountReconcileOutcome {
  readonly adjustedProducts: number;
  readonly retiredUnits: number;
  readonly netQuantityDelta: number;
  readonly netCostDeltaMinor: number;
  /** The session the movements were linked to, when one was given. */
  readonly sessionId?: string | null;
}

/**
 * Reconcile physical stock count discrepancies and missing IMEI units (`ADR-034`, Plan item 2.4).
 * Sensitive: requires `Permission::ManageInventory` and spends one Owner PIN approval.
 */
export async function reconcileStockCount(
  reason: string,
  items: readonly StockCountItemInput[],
  session?: StockCountSession | null
): Promise<StockCountReconcileOutcome> {
  return invoke<StockCountReconcileOutcome>('reconcile_stock_count', {
    reason,
    sessionId: session?.sessionId ?? null,
    note: session?.note ?? null,
    items: items.map((item) => ({
      productId: item.productId,
      countedQuantity: item.countedQuantity,
      expectedQuantity: item.expectedQuantity ?? null,
      expectedMovementCount: item.expectedMovementCount ?? null,
      missingUnitIds: item.missingUnitIds ? [...item.missingUnitIds] : [],
      unitCostMinor: item.unitCostMinor ?? null,
    })),
  });
}

/**
 * Remove stock and report what it cost at the moving average.
 * Refused whole when there is not enough on hand (`COST_INSUFFICIENT_STOCK`) —
 * never partially applied.
 */
export async function removeStock(
  productId: string,
  quantity: number,
  reason = ''
): Promise<StockOutcome> {
  return invoke<StockOutcome>('remove_stock', { productId, quantity, reason });
}

/**
 * Register the IMEI of ONE piece already in stock (`0035`).
 *
 * The owner's rule is that an IMEI is never mandatory, so a phone can be received
 * as loose pieces. When the number turns up later, this gives one of those pieces
 * its identity without changing the balance or the cost: the piece was already
 * counted.
 */
export async function registerStockUnit(
  productId: string,
  imei: string,
  color?: string | null
): Promise<ProductUnit> {
  return invoke<ProductUnit>('register_stock_unit', {
    productId,
    imei,
    color: color ?? null,
  });
}

/**
 * Read a position. Costs money, so it is gated behind a freshly proven password
 * exactly like the wholesale figures are; expect `REAUTHENTICATION_REQUIRED`.
 */
/** Authoritative shelf cost per product (`stock_levels.total_cost_minor`). Manager only. */
export interface StockTotal {
  readonly productId: string;
  readonly quantity: number;
  readonly totalCostMinor: number | null;
}

export async function listStockTotals(): Promise<StockTotal[]> {
  return invoke<StockTotal[]>('list_stock_totals');
}

export async function getPosition(productId: string): Promise<StockPosition> {
  return invoke<StockPosition>('get_position', { productId });
}

/** What the whole stock is worth at cost, and how many pieces it holds. */
export interface StockValue {
  /** Cost of everything on hand, in piastres. Devices and items together. */
  readonly valueMinor: number;
  readonly quantity: number;
  readonly products: number;
}

/**
 * One answer for «قيمة المخزن بالجملة» — cost, never the sale price.
 *
 * Spends `ManageInventory` and `ViewCostAndProfit`, like `getPosition`, but asks
 * for the whole shop at once instead of one product at a time.
 */
export async function stockValue(): Promise<StockValue> {
  return invoke<StockValue>('stock_value');
}

/** One delivery in the receiving log. */
export interface ReceiptRow {
  readonly id: string;
  readonly productId: string;
  readonly productName: string;
  readonly quantity: number;
  readonly unitCostMinor: number;
  /** The label the operator typed when it came in, if he typed one. */
  readonly supplierName: string | null;
  readonly occurredAt: number;
  /** `supplier` for a purchase, `opening` for stock already on the shelf. */
  readonly receiptKind?: 'supplier' | 'opening' | null;
  /** The delivery this line belongs to: several lines share one (`0035`). */
  readonly documentId?: string | null;
  /** The supplier's own invoice/reference number, as typed (`0035`). */
  readonly documentRef?: string | null;
  /** The day the goods were bought, `YYYY-MM-DD`, when the operator said (`0035`). */
  readonly purchaseDate?: string | null;
  /** The note typed on the delivery (`0035`). */
  readonly note?: string | null;
}

/**
 * The receiving log, newest first.
 *
 * `productId` narrows it to one product's purchase history — the question a
 * shopkeeper asks at the shelf: «الصنف ده جالي إمتى ومن مين وبكام».
 */
export async function listReceipts(limit = 100, productId?: string): Promise<ReceiptRow[]> {
  return invoke<ReceiptRow[]>('list_receipts', { limit, productId: productId ?? null });
}

/** A new counted product created by the delivery itself (`0035`). */
export interface NewItemLine {
  readonly name: string;
  readonly categoryId?: string | null;
  /** `null` means «no price yet» — never `0`. */
  readonly salePriceMinor?: number | null;
}

/** A new phone model created by the delivery itself (`0035`). */
export interface NewPhoneLine {
  readonly categoryId: string;
  readonly brandId: string;
  readonly model: string;
  readonly deviceType: 'touch' | 'keypad';
  readonly storageGb?: number | null;
  readonly ramGb?: number | null;
  readonly salePriceMinor?: number | null;
}

/**
 * One line of a delivery: an existing product, or the new one it is receiving for
 * the first time. Exactly one of `productId` / `newItem` / `newPhone`.
 */
export interface ReceiveLineInput {
  readonly productId?: string | null;
  readonly newItem?: NewItemLine | null;
  readonly newPhone?: NewPhoneLine | null;
  readonly quantity: number;
  readonly unitCostMinor: number;
  readonly imeis?: readonly string[];
}

/** The paperwork typed on one delivery (`0035`). All of it is optional. */
export interface ReceiptPaperwork {
  readonly supplierName?: string | null;
  readonly supplierId?: string | null;
  readonly paidMinor?: number | null;
  /** The supplier's own invoice/reference number. */
  readonly documentRef?: string | null;
  /** The day the goods were bought, `YYYY-MM-DD`. */
  readonly purchaseDate?: string | null;
  readonly note?: string | null;
  /**
   * The draft's own identity (`0061`): saving the same draft twice returns
   * the document that already landed instead of receiving it again.
   */
  readonly requestId?: string | null;
}

/** One saved line: where it landed, and the balance afterwards. */
export interface ReceivedLine {
  readonly productId: string;
  readonly quantity: number;
}

/** What one saved delivery wrote back. */
export interface ReceivedDocument {
  readonly documentId: string;
  readonly totalQuantity: number;
  readonly lines: readonly ReceivedLine[];
  /** The purchase invoice saved with the delivery (`0060`); `null` for opening. */
  readonly purchaseInvoiceId: string | null;
  readonly totalMinor: number;
  readonly paidMinor: number;
  /** Still owed on this invoice; `0` for opening stock. */
  readonly balanceMinor: number;
  readonly supplierId: string | null;
}

/**
 * Save a whole delivery in ONE transaction (`0035`).
 *
 * Every line commits or none does. A line may name an existing product or
 * describe a new one, which is how «موديل جديد + أول كمية» stops being two
 * screens and two writes.
 *
 * `opening` spends one owner PIN for the whole document; the caller collects it
 * first, exactly as `receiveOpeningStock` does.
 */
export async function receiveDocument(
  receiptKind: 'supplier' | 'opening',
  paperwork: ReceiptPaperwork,
  lines: readonly ReceiveLineInput[]
): Promise<ReceivedDocument> {
  return invoke<ReceivedDocument>('receive_document', {
    receiptKind,
    supplierName: paperwork.supplierName ?? null,
    supplierId: paperwork.supplierId ?? null,
    paidMinor: paperwork.paidMinor ?? null,
    documentRef: paperwork.documentRef ?? null,
    purchaseDate: paperwork.purchaseDate ?? null,
    note: paperwork.note ?? null,
    requestId: paperwork.requestId ?? null,
    lines: lines.map((line) => ({
      productId: line.productId ?? null,
      newItem: line.newItem ?? null,
      newPhone: line.newPhone ?? null,
      quantity: line.quantity,
      unitCostMinor: line.unitCostMinor,
      imeis: line.imeis ?? [],
    })),
  });
}

/** One merchant on the quick list, with what is owed to them (`0060`). */
export interface Supplier {
  readonly id: string;
  readonly name: string;
  readonly phone: string | null;
  readonly note: string | null;
  readonly invoiceCount: number;
  readonly totalMinor: number;
  readonly paidMinor: number;
  /** Derived in Rust, never stored: `totalMinor - paidMinor`. */
  readonly balanceMinor: number;
  /** `YYYY-MM-DD`, or `null` when the merchant has no invoice yet. */
  readonly lastPurchaseDate: string | null;
}

/**
 * The merchant quick list, most recently bought from first (`0060`).
 * Money figures come back zeroed for an operator who may not see cost.
 */
export async function listSuppliers(): Promise<Supplier[]> {
  return invoke<Supplier[]>('list_suppliers');
}

/**
 * Add a merchant to the quick list (`0060`). Idempotent by normalised name:
 * adding the same merchant again returns the existing row with its balance.
 */
export async function createSupplier(
  name: string,
  phone?: string | null,
  note?: string | null
): Promise<Supplier> {
  return invoke<Supplier>('create_supplier', {
    name,
    phone: phone ?? null,
    note: note ?? null,
  });
}

/** One line of a purchase invoice (`0060`). */
export interface PurchaseInvoiceLine {
  readonly productId: string;
  readonly productName: string;
  readonly quantity: number;
  readonly unitCostMinor: number;
  readonly lineTotalMinor: number;
}

/** One purchase invoice with its lines (`0060`). */
export interface PurchaseInvoice {
  readonly id: string;
  readonly supplierId: string | null;
  readonly supplierName: string | null;
  readonly documentRef: string | null;
  /** `YYYY-MM-DD` as typed on the supplier's paper, or `null`. */
  readonly purchaseDate: string | null;
  readonly totalMinor: number;
  readonly paidMinor: number;
  /** Derived in Rust, never stored: `totalMinor - paidMinor`. */
  readonly balanceMinor: number;
  readonly note: string | null;
  readonly createdAt: number;
  readonly lineCount: number;
  readonly totalQuantity: number;
  readonly lines: readonly PurchaseInvoiceLine[];
  /** Later payments against this invoice (`0061`), oldest first. */
  readonly payments: readonly SupplierPayment[];
}

/** One later payment against a purchase invoice (`0061`). */
export interface SupplierPayment {
  readonly id: string;
  readonly amountMinor: number;
  readonly method: string | null;
  readonly note: string | null;
  readonly createdAt: number;
}

/** How a later supplier payment was made; absent means «not written down». */
export type SupplierPaymentMethod =
  | 'cash'
  | 'vodafone_cash'
  | 'instapay'
  | 'card'
  | 'bank'
  | 'other';

/**
 * Purchase invoices, newest first, each with its lines (`0060`).
 * Money figures come back zeroed for an operator who may not see cost.
 */
export async function listPurchaseInvoices(
  limit = 100,
  offset = 0
): Promise<PurchaseInvoice[]> {
  return invoke<PurchaseInvoice[]>('list_purchase_invoices', { limit, offset });
}

/**
 * Record a later payment against a purchase invoice (`0061`): the balance
 * drops by exactly this amount, overpayment is refused, and no drawer or
 * shift is involved. Returns the invoice as the list now shows it.
 */
export async function recordSupplierPayment(
  purchaseInvoiceId: string,
  amountMinor: number,
  method?: SupplierPaymentMethod | null,
  note?: string | null
): Promise<PurchaseInvoice> {
  return invoke<PurchaseInvoice>('record_supplier_payment', {
    purchaseInvoiceId,
    amountMinor,
    method: method ?? null,
    note: note ?? null,
  });
}

/**
 * What the owner is changing about one item (`0060`). Absent means «leave
 * it». Clearing is an explicit flag: `salePriceMinor: 0` is «free»,
 * `clearSalePrice: true` is «no price yet». `reason` is required.
 *
 * `unitCostMinor` with a quantity increase prices only the added pieces;
 * with no quantity change it revalues the whole shelf; on an empty shelf it
 * becomes the item's default cost.
 */
export interface OwnerEditStockInput {
  readonly quantity?: number | null;
  readonly unitCostMinor?: number | null;
  readonly salePriceMinor?: number | null;
  readonly clearSalePrice?: boolean;
  readonly supplierId?: string | null;
  readonly clearSupplier?: boolean;
  readonly reason: string;
  /**
   * The descriptive half of the same form — saved in the SAME commit as
   * quantity, cost, price and merchant, never as a second save behind it.
   * Absent means «leave it»; `barcode: null` with `clearBarcode` clears it.
   */
  readonly name?: string | null;
  readonly disposition?: string | null;
  readonly barcode?: string | null;
  readonly clearBarcode?: boolean;
  readonly categoryId?: string | null;
  readonly clearCategory?: boolean;
  readonly phone?: {
    readonly brandId: string | null;
    readonly model: string | null;
    readonly deviceType: 'touch' | 'keypad' | null;
    readonly storageGb: number | null;
    readonly ramGb: number | null;
  } | null;
}

/** The item's position after an owner edit (`0060`). */
export interface OwnerEditStockOutcome {
  readonly productId: string;
  /** The name after the edit. */
  readonly name: string;
  readonly quantity: number;
  readonly totalCostMinor: number | null;
  readonly effectiveCostMinor: number;
  readonly supplierId: string | null;
  readonly supplierName: string | null;
  readonly salePriceMinor: number | null;
  readonly registeredUnitCount: number;
}

/**
 * The owner edits one item directly (`0060`): quantity, wholesale cost, sale
 * price, merchant. Sensitive — collect one owner PIN approval first, exactly
 * as `receiveOpeningStock` does. A seller is refused (`PERMISSION_DENIED`).
 */
export async function ownerEditStock(
  productId: string,
  edit: OwnerEditStockInput
): Promise<OwnerEditStockOutcome> {
  return invoke<OwnerEditStockOutcome>('owner_edit_stock', {
    productId,
    edit: {
      quantity: edit.quantity ?? null,
      unitCostMinor: edit.unitCostMinor ?? null,
      salePriceMinor: edit.salePriceMinor ?? null,
      clearSalePrice: edit.clearSalePrice ?? false,
      supplierId: edit.supplierId ?? null,
      clearSupplier: edit.clearSupplier ?? false,
      reason: edit.reason,
      name: edit.name ?? null,
      disposition: edit.disposition ?? null,
      barcode: edit.barcode ?? null,
      clearBarcode: edit.clearBarcode ?? false,
      categoryId: edit.categoryId ?? null,
      clearCategory: edit.clearCategory ?? false,
    },
  });
}
