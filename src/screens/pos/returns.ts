/**
 * Pure domain calculations for partial returns, exchanges, and damaged stock
 * (Plan item 1.11, `ADR-026`, `PLAN.md` §10, §19).
 */

import type {
  ReturnableSaleInspection,
  ReturnableSaleLine,
  ReturnableSalePayment,
  ReturnCondition,
  SalePaymentInput,
} from '../../api/sales.ts';

export const RETURN_REASON_PRESETS: readonly string[] = [
  'عيب صناعة',
  'غير مطابق للمطلوب',
  'استبدال بموديل أو مقاس تاني',
  'رغبة العميل',
];

export interface ReturnLineDraft {
  readonly lineId: string;
  readonly quantity: number;
  readonly condition: ReturnCondition;
}

export interface PartialLineReturnPreview {
  readonly lineId: string;
  readonly quantity: number;
  readonly condition: ReturnCondition;
  readonly unitSellingPriceMinor: number;
  readonly discountMinor: number;
  readonly lineTotalMinor: number;
  readonly lineCostMinor: number;
}

/**
 * Compute price, discount, net total, and original cost snapshot for returning
 * `returnQty` units from an original `sale_line` (`ADR-026` §3).
 */
export function computePartialLineReturn(
  line: ReturnableSaleLine,
  returnQty: number,
  condition: ReturnCondition
): PartialLineReturnPreview | null {
  const q = Math.trunc(returnQty);
  if (q <= 0 || line.remainingQty <= 0 || q > line.remainingQty) {
    return null;
  }

  const origQty = Math.max(1, line.quantity);
  const alreadyRetQty = Math.max(0, line.alreadyReturnedQty);
  const priorDiscount = Math.floor((line.discountMinor * alreadyRetQty) / origQty);
  const remainingDiscount = Math.max(0, line.discountMinor - priorDiscount);

  const discountMinor =
    q === line.remainingQty
      ? remainingDiscount
      : Math.min(
          remainingDiscount,
          Math.max(0, Math.floor((line.discountMinor * q) / origQty))
        );

  const grossMinor = q * line.unitSellingPriceMinor;
  const lineTotalMinor = Math.max(0, grossMinor - discountMinor);

  const origLineCost = line.lineCostMinor ?? 0;
  const priorCost = Math.floor((origLineCost * alreadyRetQty) / origQty);
  const remainingCost = Math.max(0, origLineCost - priorCost);
  const lineCostMinor =
    q === line.remainingQty
      ? remainingCost
      : Math.min(
          remainingCost,
          Math.max(0, Math.floor((origLineCost * q) / origQty))
        );

  return {
    lineId: line.lineId,
    quantity: q,
    condition,
    unitSellingPriceMinor: line.unitSellingPriceMinor,
    discountMinor,
    lineTotalMinor,
    lineCostMinor,
  };
}

export interface ReturnSummaryPreview {
  readonly lines: readonly PartialLineReturnPreview[];
  readonly totalQty: number;
  readonly intactQty: number;
  readonly damagedQty: number;
  readonly linesNetMinor: number;
  readonly invoiceDiscountShareMinor: number;
  readonly refundMinor: number;
  readonly intactCostMinor: number;
  readonly damagedCostMinor: number;
}

/**
 * Compute full return summary across selected lines on an inspected sale (`ADR-026` §3).
 */
export function computeReturnSummaryPreview(
  inspection: ReturnableSaleInspection,
  drafts: Readonly<Record<string, { quantity: number; condition: ReturnCondition }>>
): ReturnSummaryPreview {
  const previews: PartialLineReturnPreview[] = [];
  let totalQty = 0;
  let intactQty = 0;
  let damagedQty = 0;
  let linesNetMinor = 0;
  let intactCostMinor = 0;
  let damagedCostMinor = 0;

  let origLinesNetSubtotal = 0;
  let remainingLinesNetSubtotal = 0;

  for (const line of inspection.lines) {
    origLinesNetSubtotal += line.lineTotalMinor;
    if (line.remainingQty > 0) {
      const remPreview = computePartialLineReturn(
        line,
        line.remainingQty,
        'intact'
      );
      if (remPreview) {
        remainingLinesNetSubtotal += remPreview.lineTotalMinor;
      }
    }

    const draft = drafts[line.lineId];
    if (!draft || draft.quantity <= 0) continue;
    const p = computePartialLineReturn(line, draft.quantity, draft.condition);
    if (!p) continue;
    previews.push(p);
    totalQty += p.quantity;
    linesNetMinor += p.lineTotalMinor;
    if (p.condition === 'intact') {
      intactQty += p.quantity;
      intactCostMinor += p.lineCostMinor;
    } else {
      damagedQty += p.quantity;
      damagedCostMinor += p.lineCostMinor;
    }
  }

  if (previews.length === 0) {
    return {
      lines: [],
      totalQty: 0,
      intactQty: 0,
      damagedQty: 0,
      linesNetMinor: 0,
      invoiceDiscountShareMinor: 0,
      refundMinor: 0,
      intactCostMinor: 0,
      damagedCostMinor: 0,
    };
  }

  const origInvoiceDiscount = Math.max(
    0,
    origLinesNetSubtotal - inspection.totalMinor
  );

  let refundMinor = 0;
  let invoiceDiscountShareMinor = 0;
  if (linesNetMinor >= remainingLinesNetSubtotal && remainingLinesNetSubtotal > 0) {
    refundMinor = Math.max(0, inspection.remainingRefundableMinor);
    invoiceDiscountShareMinor = Math.max(0, linesNetMinor - refundMinor);
  } else {
    invoiceDiscountShareMinor =
      origLinesNetSubtotal > 0
        ? Math.floor((origInvoiceDiscount * linesNetMinor) / origLinesNetSubtotal)
        : 0;
    refundMinor = Math.max(0, linesNetMinor - invoiceDiscountShareMinor);
  }

  return {
    lines: previews,
    totalQty,
    intactQty,
    damagedQty,
    linesNetMinor,
    invoiceDiscountShareMinor,
    refundMinor,
    intactCostMinor,
    damagedCostMinor,
  };
}

/**
 * Allocate `refundMinor` across the original sale's payment methods by default (`PLAN.md` §10).
 */
export function allocateDefaultRefundPayments(
  payments: readonly ReturnableSalePayment[],
  refundMinor: number
): SalePaymentInput[] {
  const fallback = payments[0]?.method ?? 'cash';
  if (refundMinor <= 0) {
    return [
      {
        method: fallback,
        amountMinor: 0,
        reference: null,
        walletId: payments[0]?.walletId ?? null,
      },
    ];
  }

  const out: {
    method: string;
    amountMinor: number;
    reference: string | null;
    walletId: string | null;
  }[] = [];
  let left = refundMinor;

  for (const p of payments) {
    if (left <= 0) break;
    const avail = Math.max(0, p.remainingMinor);
    const take = Math.min(left, avail);
    if (take > 0) {
      out.push({
        method: p.method,
        amountMinor: take,
        reference: p.reference ?? null,
        // The refund leaves the same wallet the sale put the money in.
        walletId: p.walletId ?? null,
      });
      left -= take;
    }
  }

  if (left > 0) {
    const first = out[0];
    if (first !== undefined) {
      first.amountMinor += left;
    } else {
      out.push({
        method: fallback,
        amountMinor: left,
        reference: null,
        walletId: payments[0]?.walletId ?? null,
      });
    }
  }

  return out;
}

/**
 * Compute exchange net difference (`newSaleTotalMinor - refundMinor`):
 * - `> 0`: customer pays difference («فرق يدفعُه العميل»)
 * - `< 0`: customer receives difference («فرق يرجع للعميل»)
 * - `= 0`: even exchange («استبدال بدون فرق»)
 */
export function computeExchangeDifference(
  refundMinor: number,
  newSaleTotalMinor: number
): {
  readonly netDifferenceMinor: number;
  readonly direction: 'customer_pays' | 'customer_receives' | 'even';
  readonly absDifferenceMinor: number;
} {
  const netDifferenceMinor = newSaleTotalMinor - refundMinor;
  if (netDifferenceMinor > 0) {
    return {
      netDifferenceMinor,
      direction: 'customer_pays',
      absDifferenceMinor: netDifferenceMinor,
    };
  }
  if (netDifferenceMinor < 0) {
    return {
      netDifferenceMinor,
      direction: 'customer_receives',
      absDifferenceMinor: -netDifferenceMinor,
    };
  }
  return {
    netDifferenceMinor: 0,
    direction: 'even',
    absDifferenceMinor: 0,
  };
}

export interface ExchangeMovements {
  /** The actual refund rows that will be recorded (full refund amount). */
  readonly refundMovements: readonly SalePaymentInput[];
  /** What to send as `refundPayments`: null under «بنفس طريقة الدفع» (backend allocates). */
  readonly refundPaymentsInput: readonly SalePaymentInput[] | null;
  /** The actual new-sale payment row (full replacement total, wallet included). */
  readonly newPayments: readonly SalePaymentInput[];
  readonly netDifferenceMinor: number;
  readonly direction: 'customer_pays' | 'customer_receives' | 'even';
  readonly absDifferenceMinor: number;
}

/**
 * An exchange is two real money movements, not one net movement: the full
 * refund goes back to the customer and the full replacement total is taken
 * as a new sale; the net difference is only their arithmetic. The summary
 * shows both movements (amount / method / wallet) and the net separately,
 * and the submit sends exactly these rows — including the chosen wallet on
 * the new sale, which the refund-method selector also names.
 */
export function buildExchangeMovements(input: {
  readonly refundMinor: number;
  /** 'default' = بنفس طريقة الدفع الأصلية; otherwise the chosen method. */
  readonly refundMode: string;
  readonly refundWalletId: string | null;
  readonly defaultRefundAllocation: readonly SalePaymentInput[];
  readonly cartTotalMinor: number;
}): ExchangeMovements {
  const electronic = (method: string): boolean =>
    ['vf','instapay','et','orange','we','bank'].includes(method);
  const customRefund: SalePaymentInput[] = [
    {
      method: input.refundMode,
      amountMinor: input.refundMinor,
      reference: null,
      walletId: electronic(input.refundMode) ? input.refundWalletId : null,
    },
  ];
  const isDefault = input.refundMode === 'default';
  const newMethod = isDefault ? 'cash' : input.refundMode;
  const diff = computeExchangeDifference(input.refundMinor, input.cartTotalMinor);
  return {
    refundMovements: isDefault ? input.defaultRefundAllocation : customRefund,
    refundPaymentsInput: isDefault ? null : customRefund,
    newPayments: [
      {
        method: newMethod,
        amountMinor: input.cartTotalMinor,
        reference: null,
        walletId: electronic(newMethod) ? input.refundWalletId : null,
      },
    ],
    netDifferenceMinor: diff.netDifferenceMinor,
    direction: diff.direction,
    absDifferenceMinor: diff.absDifferenceMinor,
  };
}

/**
 * «تصحيح فاتورة» — one door in the UI, three separate accounting paths behind
 * it (owner, 2026-12-29). The cashier picks the day, the invoice, what comes
 * back and its condition; this pure decision says which existing backend
 * operation records it, so the summary can name it before the owner PIN:
 *
 * - a replacement in the cart → exchange (return + linked new sale);
 * - today's invoice coming back whole and all intact → cancel (reversal
 *   document, stock back sellable, money back the same way it came);
 * - anything else — part of the invoice, a past day, or a damaged /
 *   needs-inspection unit → return (damaged stock never re-enters sellable).
 */
export type InvoiceCorrectionKind = 'cancel' | 'return' | 'exchange';

/** Condition as the cashier sees it; needs-inspection is not sellable, like damaged. */
export type CorrectionCondition = ReturnCondition | 'inspection';

/**
 * The one name for a needs-inspection unit, everywhere it is written: the
 * condition button, the summary, and the recorded reason. It says where the
 * unit actually sits — held inside damaged stock until inspected — so nobody
 * reads «محتاج فحص» as a shelf it can be sold from.
 */
export const INSPECTION_CONDITION_LABEL = 'محجوز ضمن التالف لحين الفحص';

/** The recorded reason, naming held-for-inspection units when there are any. */
export function correctionReasonWithInspection(
  reason: string,
  inspectionQty: number
): string {
  const clean = reason.trim();
  if (inspectionQty > 0 && !clean.includes(INSPECTION_CONDITION_LABEL)) {
    return `${clean} — ${INSPECTION_CONDITION_LABEL}`;
  }
  return clean;
}

export interface InvoiceCorrectionInput {
  /** The invoice was sold today (local calendar day). */
  readonly sameDay: boolean;
  /** Every remaining unit of every line is coming back. */
  readonly wholeInvoice: boolean;
  /**
   * A return was already recorded on this invoice. Existence, not money:
   * a prior zero-refund return (free / fully discounted line) still blocks
   * the cancel path, exactly as the backend refuses it.
   */
  readonly hasPriorReturn: boolean;
  /** The current cart is the replacement the customer takes instead. */
  readonly hasReplacement: boolean;
  /** Any returning unit is damaged or needs inspection. */
  readonly anyNonIntact: boolean;
}

export interface InvoiceCorrectionDecision {
  readonly kind: InvoiceCorrectionKind;
  /** «إلغاء فاتورة» / «مرتجع» / «استبدال». */
  readonly label: string;
  /** Why this path, in the cashier's words, for the summary step. */
  readonly explanation: string;
  /** The one primary confirm button's label. */
  readonly confirmLabel: string;
}

export function decideInvoiceCorrection(
  input: InvoiceCorrectionInput
): InvoiceCorrectionDecision {
  if (input.hasReplacement) {
    return {
      kind: 'exchange',
      label: 'استبدال',
      explanation:
        'في بديل في السلة، فهتتسجل مرتجع + بيع بديل مربوطين ببعض والفرق يتحسب للعميل أو عليه.',
      confirmLabel: 'تأكيد الاستبدال (بـPIN المالك)',
    };
  }
  if (
    input.sameDay &&
    input.wholeInvoice &&
    !input.hasPriorReturn &&
    !input.anyNonIntact
  ) {
    return {
      kind: 'cancel',
      label: 'إلغاء فاتورة',
      explanation:
        'فاتورة النهارده وراجعة كلها سليمة، فهتتلغي بمستند عكسي: البضاعة ترجع للمخزن والفلوس ترجع بنفس طريقة الدفع.',
      confirmLabel: 'تأكيد إلغاء الفاتورة (بـPIN المالك)',
    };
  }
  const explanation = !input.sameDay
    ? 'الفاتورة مش من النهارده، فهتتسجل مرتجع بتاريخ النهارده وحسابات يوم البيع ما تتغيرش.'
    : input.hasPriorReturn
      ? 'في مرتجع سابق متسجل على الفاتورة دي، فالإلغاء ما ينفعش وهتتسجل مرتجع بالباقي.'
      : input.anyNonIntact
        ? `في صنف تالف أو ${INSPECTION_CONDITION_LABEL}، فهتتسجل مرتجع عشان ما يرجعش للمخزن سليم قابل للبيع.`
        : 'راجع جزء من الفاتورة بس، فهتتسجل مرتجع بالجزء ده والباقي يفضل زي ما هو.';
  return {
    kind: 'return',
    label: 'مرتجع',
    explanation,
    confirmLabel: 'تأكيد المرتجع (بـPIN المالك)',
  };
}

/** Backend condition for a correction condition: inspection is not sellable. */
export function toBackendCondition(condition: CorrectionCondition): ReturnCondition {
  return condition === 'intact' ? 'intact' : 'damaged';
}
