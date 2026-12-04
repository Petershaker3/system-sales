/**
 * Safe Sales API (Sales V1).
 *
 * A thin typed wrapper over `invoke`, mirroring `inventory.ts`. Every function
 * here is a use case that already exists in Rust; this file decides nothing
 * about permission, pricing or rounding.
 *
 * # Why a line carries no price
 *
 * `SaleLine` names a product and a quantity and nothing else. The price is read
 * from the catalogue inside the transaction that records the sale, so a stale
 * screen cannot commit a figure the catalogue no longer holds. The panel shows
 * a total the operator confirms; Rust recomputes it and refuses the sale with
 * `SALE_PRICE_CHANGED` if the two disagree.
 *
 * That is why `confirmedTotalMinor` exists and why it is optional: passing it
 * turns the call into refresh-then-confirm. Passing nothing records the sale at
 * whatever Rust currently holds, which is the right behaviour only for a caller
 * that never showed a total.
 */

import { invoke } from '@tauri-apps/api/core';

/**
 * One line of a sale: a product, how many of it, and the warranty the operator
 * typed for that item.
 *
 * `quantity` must be a positive integer. Anything else is refused with
 * `SALE_INVALID_QUANTITY`; a non-integer is refused at the transport boundary.
 *
 * `warrantyStart` / `warrantyEnd` are the operator's own dates (decision D4):
 * there is no default period and nothing is inferred. Each is an ISO calendar day
 * `YYYY-MM-DD` — a date, never an instant — and either may be omitted. A day that
 * does not exist is refused with `SALE_WARRANTY_DATE_INVALID`; a range that ends
 * before it starts is refused with `SALE_WARRANTY_RANGE_INVALID`. Both are
 * refused rather than corrected, because a warranty this software invented is a
 * promise the shop never made.
 */
export interface SaleLine {
  readonly productId: string;
  readonly quantity: number;
  readonly warrantyStart?: string;
  readonly warrantyEnd?: string;
  readonly imei?: string | null;
  readonly discountMinor?: number;
  /**
   * A price typed for THIS invoice only (`0035`).
   *
   * Absent means «the model's price». When present, Rust charges it, snapshots it
   * on the line, and leaves the model's own price alone — which is what «السعر
   * للفاتورة دي بس» means to the shopkeeper. Rust refuses it without
   * `ManageCatalog`, the same authority that may change a model's price.
   */
  readonly unitPriceMinor?: number | null;
}

/**
 * What recording or cancelling a sale produced.
 *
 * `saleId` is the document just written: the sale itself, or the reversal on a
 * cancellation. `reference` is its invoice number.
 *
 * `costTotalMinor` is present but the Sales panel never renders it. Cost is
 * `ViewCostAndProfit` territory, and the Rust service decides whether the
 * caller may see it — a figure the backend refuses to disclose must not be
 * rendered just because it arrived on the wire.
 */
export interface SaleOutcome {
  readonly saleId: string;
  readonly reference: string;
  readonly totalMinor: number;
  /** Present only when `Permission::ViewCostAndProfit` is granted. Absent otherwise — not zero. */
  readonly costTotalMinor?: number;
}

/**
 * Record one cash sale.
 *
 * Routine work: it needs no re-authentication and never waits for the owner's
 * approval (ADR-017 §3).
 *
 * `confirmedTotalMinor` is the total the operator saw on screen. When it is
 * present and Rust's authoritative total differs, the sale is refused with
 * `SALE_PRICE_CHANGED` and nothing is written — the operator must see the new
 * figure and confirm it again.
 *
 * Refusals worth distinguishing to an operator: `SALE_EMPTY`,
 * `SALE_PRODUCT_ARCHIVED`, `SALE_PRICE_NOT_SET`, `SALE_INVALID_QUANTITY`,
 * `SALE_DISPOSITION_NOT_SUPPORTED` (V1 sells nothing serialised or one-off),
 * `SALE_REFERENCE_CONFLICT`, `SALE_WARRANTY_DATE_INVALID` and
 * `SALE_WARRANTY_RANGE_INVALID`, and `SALE_BUSY` (retryable).
 */
/** One payment row on a sale (`ADR-020` §2). */
export interface SalePaymentInput {
  readonly method: string;
  readonly amountMinor: number;
  readonly reference?: string | null;
  /** The wallet number that took this money (`ADR-041`); null means the primary for the method. */
  readonly walletId?: string | null;
}

/**
 * Record one sale (single payment or split payments, with optional customer link).
 *
 * Routine work: it needs no re-authentication and never waits for the owner's
 * approval (ADR-017 §3).
 */
export async function recordSale(
  lines: readonly SaleLine[],
  confirmedTotalMinor?: number,
  payments?: readonly SalePaymentInput[],
  customerId?: string | null,
  invoiceDiscountMinor?: number,
  /**
   * Money added above the net total for this invoice (`0037`, owner 2026-11-09):
   * delivery, installation, a rounding the customer agreed to. Rust validates,
   * stores and includes it in `totalMinor`; it never folds into the discount.
   */
  surchargeMinor?: number
): Promise<SaleOutcome> {
  return invoke<SaleOutcome>('record_sale', {
    lines: lines.map((line) => ({
      productId: line.productId,
      quantity: line.quantity,
      warrantyStart: line.warrantyStart ?? null,
      warrantyEnd: line.warrantyEnd ?? null,
      imei: line.imei ?? null,
      discountMinor: line.discountMinor ?? 0,
      unitPriceMinor: line.unitPriceMinor ?? null,
    })),
    confirmedTotalMinor: confirmedTotalMinor ?? null,
    payments:
      payments && payments.length > 0
        ? payments.map((p) => ({
            method: p.method,
            amountMinor: p.amountMinor,
            reference: p.reference ?? null,
            walletId: p.walletId ?? null,
          }))
        : null,
    customerId: customerId ?? null,
    invoiceDiscountMinor: invoiceDiscountMinor ?? 0,
    surchargeMinor: surchargeMinor ?? 0,
  });
}

/**
 * Cancel a recorded sale by reversing it.
 *
 * A sale is never edited and never deleted: cancelling writes a reversal sale
 * that returns the stock and points at the movement it undoes, so the audit
 * trail shows both. A second cancellation is refused with
 * `SALE_ALREADY_CANCELLED` rather than reversing the reversal.
 *
 * Manager-only (`Permission::CancelTransaction`) and Sensitive: it restores
 * inventory value, so each cancellation spends one owner PIN approval and Rust
 * answers `OWNER_APPROVAL_REQUIRED` without one. Call it through
 * `withOwnerApproval` (`shell/approval.ts`), which asks for the PIN and retries
 * once.
 *
 * `reason` is recorded as written and is the operator's own account of why; it
 * is not validated into a fixed vocabulary.
 */
export async function cancelSale(saleId: string, reason: string): Promise<SaleOutcome> {
  return invoke<SaleOutcome>('cancel_sale', { saleId, reason });
}

/**
 * Attach an explicit customer link to a sale (`spec:178`, CUST-05).
 *
 * One-time and seller-gated (invoice-time): a linked sale keeps its
 * relation, and a second link is refused with
 * `SALE_CUSTOMER_ALREADY_LINKED`. Reversals take no link
 * (`SALE_LINK_NOT_ALLOWED`).
 */
export async function linkSaleCustomer(
  saleId: string,
  customerId: string,
): Promise<void> {
  return invoke<void>('link_sale_customer', { saleId, customerId });
}

/**
 * Keep a free-text customer name on an unlinked sale (`spec:178`).
 *
 * Only sales with no explicit link take a snapshot; a linked sale refuses
 * with `SALE_CUSTOMER_ALREADY_LINKED`.
 */
export async function setSaleCustomerName(
  saleId: string,
  name: string,
): Promise<void> {
  return invoke<void>('set_sale_customer_name', { saleId, name });
}

// ---------------------------------------------------------------------------
// Plan item 1.11 — Partial returns, exchanges, and damaged stock (`ADR-026`)
// ---------------------------------------------------------------------------

export type ReturnCondition = 'intact' | 'damaged';

export interface SaleReturnLineInput {
  readonly saleLineId: string;
  readonly quantity: number;
  readonly condition: ReturnCondition;
}

export interface SaleReturnOutcome {
  readonly returnId: string;
  readonly returnSaleId: string;
  readonly returnReference: string;
  readonly originalSaleId: string;
  readonly originalReference: string;
  readonly refundMinor: number;
  readonly costReturnedMinor?: number;
  readonly damagedCostMinor?: number;
}

export interface SaleExchangeOutcome {
  readonly returnOutcome: SaleReturnOutcome;
  readonly saleOutcome: SaleOutcome;
  readonly netDifferenceMinor: number;
}

export interface ReturnableSaleLine {
  readonly lineId: string;
  readonly lineNo: number;
  readonly productId: string;
  readonly productName: string;
  readonly quantity: number;
  readonly alreadyReturnedQty: number;
  readonly remainingQty: number;
  readonly unitSellingPriceMinor: number;
  readonly discountMinor: number;
  readonly lineTotalMinor: number;
  readonly unitCostMinor?: number;
  readonly lineCostMinor?: number;
  readonly warrantyStart: string | null;
  readonly warrantyEnd: string | null;
  readonly unitId: string | null;
  readonly imei: string | null;
}

export interface ReturnableSalePayment {
  readonly method: string;
  readonly amountMinor: number;
  readonly reference: string | null;
  readonly alreadyRefundedMinor: number;
  readonly remainingMinor: number;
}

export interface SaleReturnSummary {
  readonly id: string;
  readonly originalSaleId: string;
  readonly returnSaleId: string;
  readonly returnReference: string;
  readonly exchangeSaleId: string | null;
  readonly exchangeReference: string | null;
  readonly refundMinor: number;
  readonly reason: string;
  readonly occurredAt: number;
}

export interface ReturnableSaleInspection {
  readonly saleId: string;
  readonly reference: string;
  readonly occurredAt: number;
  readonly soldBy: string;
  readonly customerId: string | null;
  readonly customerName: string | null;
  readonly customerPhone: string | null;
  readonly totalMinor: number;
  readonly discountMinor: number;
  readonly alreadyRefundedMinor: number;
  readonly remainingRefundableMinor: number;
  readonly isCancelled: boolean;
  readonly lines: readonly ReturnableSaleLine[];
  readonly payments: readonly ReturnableSalePayment[];
  readonly returns: readonly SaleReturnSummary[];
}

export interface ReturnableSaleSummary {
  readonly saleId: string;
  readonly reference: string;
  readonly occurredAt: number;
  readonly customerId: string | null;
  readonly customerName: string | null;
  readonly customerPhone: string | null;
  readonly firstProductName: string;
  readonly lineCount: number;
  readonly totalMinor: number;
  readonly alreadyRefundedMinor: number;
  readonly isCancelled: boolean;
}

export interface DamagedStockRow {
  readonly id: string;
  readonly productId: string;
  readonly productName: string;
  readonly saleId: string;
  readonly saleReference: string;
  readonly returnSaleId: string;
  readonly returnReference: string;
  readonly saleLineId: string;
  readonly returnLineId: string;
  readonly unitId: string | null;
  readonly imei: string | null;
  readonly quantity: number;
  readonly unitCostMinor: number;
  readonly totalCostMinor: number;
  readonly reason: string;
  readonly occurredAt: number;
}

export async function inspectSaleForReturn(
  saleIdOrReference: string,
): Promise<ReturnableSaleInspection> {
  return invoke<ReturnableSaleInspection>('inspect_sale_for_return', {
    saleIdOrReference,
  });
}

export async function listRecentSalesForReturn(
  query?: string | null,
  limit?: number,
  offset?: number,
): Promise<readonly ReturnableSaleSummary[]> {
  return invoke<readonly ReturnableSaleSummary[]>(
    'list_recent_sales_for_return',
    {
      query: query ?? null,
      limit: limit ?? 25,
      offset: offset ?? 0,
    },
  );
}

export async function recordSaleReturn(
  originalSaleId: string,
  returnLines: readonly SaleReturnLineInput[],
  reason: string,
  refundPayments?: readonly SalePaymentInput[] | null,
): Promise<SaleReturnOutcome> {
  return invoke<SaleReturnOutcome>('record_sale_return', {
    originalSaleId,
    returnLines: returnLines.map((l) => ({
      saleLineId: l.saleLineId,
      quantity: l.quantity,
      condition: l.condition,
    })),
    reason,
    refundPayments:
      refundPayments && refundPayments.length > 0
        ? refundPayments.map((p) => ({
            method: p.method,
            amountMinor: p.amountMinor,
            reference: p.reference ?? null,
            walletId: p.walletId ?? null,
          }))
        : null,
  });
}

export async function recordSaleExchange(
  originalSaleId: string,
  returnLines: readonly SaleReturnLineInput[],
  reason: string,
  newLines: readonly SaleLine[],
  newInvoiceDiscountMinor?: number,
  refundPayments?: readonly SalePaymentInput[] | null,
  newPayments?: readonly SalePaymentInput[] | null,
  customerId?: string | null,
  /**
   * Money added above the replacement invoice's net total (`0037`). Used when
   * an invoice is edited and the original carried a delivery/installation extra.
   */
  newSurchargeMinor?: number,
): Promise<SaleExchangeOutcome> {
  return invoke<SaleExchangeOutcome>('record_sale_exchange', {
    originalSaleId,
    returnLines: returnLines.map((l) => ({
      saleLineId: l.saleLineId,
      quantity: l.quantity,
      condition: l.condition,
    })),
    reason,
    refundPayments:
      refundPayments && refundPayments.length > 0
        ? refundPayments.map((p) => ({
            method: p.method,
            amountMinor: p.amountMinor,
            reference: p.reference ?? null,
            walletId: p.walletId ?? null,
          }))
        : null,
    newLines: newLines.map((line) => ({
      productId: line.productId,
      quantity: line.quantity,
      warrantyStart: line.warrantyStart ?? null,
      warrantyEnd: line.warrantyEnd ?? null,
      imei: line.imei ?? null,
      discountMinor: line.discountMinor ?? 0,
      unitPriceMinor: line.unitPriceMinor ?? null,
    })),
    newInvoiceDiscountMinor: newInvoiceDiscountMinor ?? 0,
    newSurchargeMinor: newSurchargeMinor ?? 0,
    newPayments:
      newPayments && newPayments.length > 0
        ? newPayments.map((p) => ({
            method: p.method,
            amountMinor: p.amountMinor,
            reference: p.reference ?? null,
            walletId: p.walletId ?? null,
          }))
        : null,
    customerId: customerId ?? null,
  });
}

export async function listDamagedStock(
  limit?: number,
): Promise<readonly DamagedStockRow[]> {
  return invoke<readonly DamagedStockRow[]>('list_damaged_stock', {
    limit: limit ?? 100,
  });
}

// ---------------------------------------------------------------------------
// Plan item 1.14 — Sales history & analytics screen (`ADR-029`)
// ---------------------------------------------------------------------------

export interface SaleHistoryLine {
  readonly lineId: string;
  readonly lineNo: number;
  readonly productId: string;
  readonly productName: string;
  readonly categoryId: string | null;
  readonly categoryName: string | null;
  readonly parentCategoryId: string | null;
  readonly quantity: number;
  readonly unitSellingPriceMinor: number;
  readonly discountMinor: number;
  readonly lineTotalMinor: number;
  readonly unitCostMinor?: number;
  readonly lineCostMinor?: number;
  readonly lineProfitMinor?: number;
  readonly warrantyStart: string | null;
  readonly warrantyEnd: string | null;
  readonly unitId: string | null;
  readonly imei: string | null;
}

export interface SaleHistoryPayment {
  readonly method: string;
  readonly walletId?: string | null;
  readonly amountMinor: number;
  readonly reference: string | null;
}

export interface SaleHistoryEntry {
  readonly saleId: string;
  readonly reference: string;
  readonly occurredAt: number;
  readonly soldBy: string;
  readonly sellerName: string;
  readonly customerId: string | null;
  readonly customerName: string | null;
  readonly customerPhone: string | null;
  readonly linesSubtotalMinor: number;
  readonly discountMinor: number;
  /** Money added above the lines' net total (`0037`); `totalMinor` includes it. */
  readonly surchargeMinor?: number;
  readonly totalMinor: number;
  readonly costTotalMinor?: number;
  readonly profitMinor?: number;
  readonly alreadyRefundedMinor: number;
  /** Absent on older backends; zero-value returns still increment this count. */
  readonly returnCount?: number;
  readonly isCancelled: boolean;
  readonly lines: readonly SaleHistoryLine[];
  readonly payments: readonly SaleHistoryPayment[];
}

export async function listSalesHistory(
  limit?: number,
): Promise<readonly SaleHistoryEntry[]> {
  return invoke<readonly SaleHistoryEntry[]>('list_sales_history', {
    limit: limit ?? 500,
  });
}
/** Raw period events; costs and refunds are not a reconciled profit figure. */
export interface SalesFinancialEvents {
  readonly saleCount: number;
  readonly saleTotalMinor: number;
  readonly saleCostMinor: number;
  readonly returnCount: number;
  readonly refundMinor: number;
  readonly intactCostMinor: number;
  readonly damagedCostMinor: number;
  readonly cancellationCount: number;
  readonly cancelledTotalMinor: number;
  readonly cancelledCostMinor: number;
  readonly inconsistentCancellationCount: number;
}

export async function salesFinancialEvents(fromMs: number, toMsExclusive: number): Promise<SalesFinancialEvents> {
  if (!Number.isSafeInteger(fromMs) || !Number.isSafeInteger(toMsExclusive) || fromMs >= toMsExclusive) {
    throw new Error('SALES_REPORT_PERIOD_INVALID');
  }
  const result = await invoke<SalesFinancialEvents>('sales_financial_event_totals', { fromMs, toMsExclusive });
  const keys: readonly (keyof SalesFinancialEvents)[] = ['saleCount', 'saleTotalMinor', 'saleCostMinor', 'returnCount', 'refundMinor', 'intactCostMinor', 'damagedCostMinor', 'cancellationCount', 'cancelledTotalMinor', 'cancelledCostMinor', 'inconsistentCancellationCount'];
  if (!result || keys.some(key => !Number.isSafeInteger(result[key]) || result[key] < 0)) {
    throw new Error('SALES_REPORT_UNSAFE_OR_MISSING_DATA');
  }
  if (result.inconsistentCancellationCount !== 0) throw new Error('SALES_REPORT_INCONSISTENT_CANCELLATION');
  return result;
}

export interface SalesFinancialEventDetail {
  readonly eventKind: 'sale' | 'return' | 'cancellation';
  readonly detailKind: 'document' | 'line' | 'payment' | 'payment_allocation';
  readonly occurredAt: number;
  readonly eventReference: string | null;
  readonly originalReference: string | null;
  readonly productName: string | null;
  readonly quantity: number | null;
  readonly amountMinor: number | null;
  readonly costMinor: number | null;
  readonly damagedCostMinor: number | null;
  readonly returnCondition: string | null;
  readonly paymentMethod: string | null;
  readonly paymentAmountMinor: number | null;
  readonly linkedProductName: string | null;
  readonly productKind: 'phone' | 'item' | null;
}

export async function salesFinancialEventDetails(
  fromMs: number,
  toMsExclusive: number,
): Promise<readonly SalesFinancialEventDetail[]> {
  if (!Number.isSafeInteger(fromMs) || !Number.isSafeInteger(toMsExclusive) || fromMs >= toMsExclusive) {
    throw new Error('SALES_REPORT_PERIOD_INVALID');
  }
  const rows = await invoke<readonly SalesFinancialEventDetail[]>('sales_financial_event_details', {
    fromMs,
    toMsExclusive,
  });
  if (!Array.isArray(rows) || rows.some(row =>
    !row || !['sale', 'return', 'cancellation'].includes(row.eventKind)
    || !['document', 'line', 'payment', 'payment_allocation'].includes(row.detailKind)
    || !Number.isSafeInteger(row.occurredAt)
    || (row.productKind !== null && row.productKind !== 'phone' && row.productKind !== 'item')
  )) {
    throw new Error('SALES_REPORT_EVENT_DETAILS_INVALID');
  }
  return rows;
}

/** Historical electronic payments; a recorded wallet is not proof of receipt. */
export interface WalletReviewCase {
  readonly paymentId: string;
  readonly saleId: string;
  readonly saleReference: string;
  readonly method: string;
  readonly amountMinor: number;
  readonly recordedWalletId: string | null;
  readonly recordedWalletName: string | null;
  readonly occurredAt: number;
  readonly reviewAction: 'confirm' | 'revoke' | null;
  readonly reviewWalletId: string | null;
  readonly reviewReason: string | null;
  readonly reviewEvidence: string | null;
  readonly reviewActorId: string | null;
  readonly reviewOccurredAt: number | null;
}
export function walletReviewCases(saleId: string): Promise<WalletReviewCase[]> {
  return invoke('wallet_review_cases', { saleId });
}
export function reviewHistoricalWallet(paymentId: string, walletId: string, action: 'confirm' | 'revoke', reason: string, evidence: string, requestId: string): Promise<void> {
  return invoke('review_historical_wallet', { paymentId, walletId, action, reason, evidence, requestId });
}

export interface WalletReviewEvent {
  readonly sequence: number;
  readonly paymentId: string;
  readonly walletId: string;
  readonly action: 'confirm' | 'revoke';
  readonly reason: string;
  readonly evidence: string;
  readonly actorId: string;
  readonly occurredAt: number;
  readonly requestId: string;
  readonly recordedWalletId: string | null;
  readonly previousWalletId: string | null;
  readonly resultingWalletId: string | null;
}
export function walletReviewHistory(paymentId: string): Promise<WalletReviewEvent[]> {
  return invoke('wallet_review_history', { paymentId });
}

export interface RefundRepairPayment {
  readonly paymentId: string;
  readonly saleId: string;
  readonly kind: 'sale' | 'reversal';
  readonly method: string;
  readonly recordedWalletId: string | null;
  readonly effectiveWalletId: string | null;
  readonly amountMinor: number;
  readonly allocatedMinor: number;
  readonly occurredAt: number;
}
export interface RefundRepairEvent {
  readonly requestId: string;
  readonly reversalPaymentId: string;
  readonly originalPaymentId: string;
  readonly amountMinor: number;
  readonly reason: string;
  readonly evidence: string;
  readonly actorId: string;
  readonly occurredAt: number;
}
export interface RefundRepairCase {
  readonly payments: RefundRepairPayment[];
  readonly repairs: RefundRepairEvent[];
  readonly unresolved: boolean;
}
export function refundRepairCase(saleId: string): Promise<RefundRepairCase> {
  return invoke('refund_repair_case', { saleId });
}
export function repairRefundAllocation(reversalPaymentId: string, originalPaymentId: string, amountMinor: number, reason: string, evidence: string, requestId: string): Promise<void> {
  return invoke('repair_refund_allocation', { reversalPaymentId, originalPaymentId, amountMinor, reason, evidence, requestId });
}
