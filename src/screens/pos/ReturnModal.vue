<script setup lang="ts">
/**
 * «تصحيح فاتورة» — one door for cancel / return / exchange (owner,
 * 2026-12-29). The cashier picks the day, the invoice, what comes back and
 * its condition (سليم / تالف / محجوز ضمن التالف لحين الفحص), and whether the cart is the
 * replacement; `decideInvoiceCorrection` names the accounting path in the
 * summary, and the confirm calls the existing backend operation for it
 * (`cancelSale` / `recordSaleReturn` / `recordSaleExchange`, ADR-026).
 */
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref } from 'vue';

import { describeError } from '../../api/errors';
import WalletNumberChips from './WalletNumberChips.vue';
import {
  cancelSale,
  inspectSaleForReturn,
  listRecentSalesForReturn,
  recordSaleExchange,
  recordSaleReturn,
  type ReturnableSaleInspection,
  type ReturnableSaleSummary,
  type SaleExchangeOutcome,
  type SaleOutcome,
  type SaleLine,
  type SalePaymentInput,
  type SaleReturnLineInput,
  type SaleReturnOutcome,
} from '../../api/sales';
import { withOwnerApproval } from '../../shell/approval';
import { exchangeApproval } from './cart';
import { fmtDate, fmtTime, money, num } from '../../ui/format';
import Icon from '../../ui/Icon.vue';
import Modal from '../../ui/Modal.vue';
import { toast } from '../../ui/toast';
import { PAY_METHODS, type PayMethodId } from './payments';
import { paymentWalletCandidates } from '../../api/wallet';
import {
  allocateDefaultRefundPayments,
  buildExchangeMovements,
  computePartialLineReturn,
  computeReturnSummaryPreview,
  correctionReasonWithInspection,
  decideInvoiceCorrection,
  toBackendCondition,
  INSPECTION_CONDITION_LABEL,
  RETURN_REASON_PRESETS,
  type CorrectionCondition,
  type InvoiceCorrectionDecision,
} from './returns';

const props = withDefaults(
  defineProps<{
    initialSaleReference?: string | null;
    cartLines?: readonly SaleLine[];
    cartInvoiceDiscountMinor?: number;
    cartTotalMinor?: number;
    /** Net total of zero-cost quick-service lines in the cart; null = none. */
    cartZeroCostServiceTotalMinor?: number | null;
    cartTotalDiscountMinor?: number;
    cartDiscountNeedsApproval?: boolean;
    cartCustomerId?: string | null;
    isOwner?: boolean;
  }>(),
  {
    initialSaleReference: null,
    cartLines: () => [],
    cartInvoiceDiscountMinor: 0,
    cartTotalMinor: 0,
    cartZeroCostServiceTotalMinor: null,
    cartTotalDiscountMinor: 0,
    cartDiscountNeedsApproval: false,
    cartCustomerId: null,
    isOwner: false,
  }
);

const emit = defineEmits<{
  close: [];
  returned: [outcome: SaleReturnOutcome];
  exchanged: [outcome: SaleExchangeOutcome];
  cancelled: [outcome: SaleOutcome];
}>();

const searchQuery = ref(props.initialSaleReference ?? '');

/**
 * Step ١: the day first, then the invoice. «النهارده» is the default door;
 * opened from a specific invoice in «المبيعات» the day starts at «الكل» so
 * that invoice is in the list whatever day it was sold. A typed search
 * (number / customer / phone) looks across all days on purpose.
 */
type DayFilter = 'today' | 'yesterday' | 'all' | 'date';
const dayFilter = ref<DayFilter>(props.initialSaleReference ? 'all' : 'today');

function localDayKey(ts: number): string {
  const d = new Date(ts);
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${d.getFullYear()}-${m}-${day}`;
}

const pickedDate = ref(localDayKey(Date.now()));

const visibleSales = computed<readonly ReturnableSaleSummary[]>(() => {
  if (searchQuery.value.trim() || dayFilter.value === 'all') {
    return recentSales.value;
  }
  const wanted =
    dayFilter.value === 'today'
      ? localDayKey(Date.now())
      : dayFilter.value === 'yesterday'
        ? localDayKey(Date.now() - 24 * 60 * 60 * 1000)
        : pickedDate.value;
  return recentSales.value.filter((s) => localDayKey(s.occurredAt) === wanted);
});

function pickDay(filter: DayFilter): void {
  dayFilter.value = filter;
}
const searchInput = ref<HTMLInputElement | null>(null);
const recentSales = ref<readonly ReturnableSaleSummary[]>([]);
const loadingList = ref(false);
const loadingMoreSales = ref(false);
const hasMoreSales = ref(false);
let recentSalesRequest = 0;
let searchDebounceTimer: ReturnType<typeof setTimeout> | null = null;
const loadingSale = ref(false);
const busy = ref(false);

const inspection = ref<ReturnableSaleInspection | null>(null);
const lineDrafts = reactive<
  Record<string, { quantity: number; condition: CorrectionCondition }>
>({});
const reasonText = ref<string>(RETURN_REASON_PRESETS[0] ?? 'عدول العميل');
const refundMode = ref<'default' | PayMethodId>('default');
/** Which number pays the refund out, for a shop holding several for that method (`ADR-041`). */
const refundWalletId = ref<string | null>(null);

const hasCartItems = computed<boolean>(() => props.cartLines.length > 0);
/**
 * The cart is the replacement by default when it holds something; the
 * cashier can untick it when the cart is the next customer's sale and this
 * correction is a plain return/cancel.
 */
const useCartAsReplacement = ref(true);

function payMethodLabel(method: string): string {
  const m = PAY_METHODS.find((x) => x.id === method);
  return m ? m.name : method;
}

async function loadRecentSales(append = false): Promise<void> {
  if (!append && searchDebounceTimer !== null) {
    clearTimeout(searchDebounceTimer);
    searchDebounceTimer = null;
  }
  const requestId = ++recentSalesRequest;
  if (append) loadingMoreSales.value = true;
  else {
    loadingList.value = true;
    recentSales.value = [];
  }
  try {
    const rows = await listRecentSalesForReturn(
      searchQuery.value.trim() || null,
      51,
      append ? recentSales.value.length : 0,
    );
    if (requestId !== recentSalesRequest) return;
    const page = rows.slice(0, 50);
    recentSales.value = append ? [...recentSales.value, ...page] : page;
    hasMoreSales.value = rows.length > 50;
  } catch (err) {
    if (requestId !== recentSalesRequest) return;
    toast(describeError(err), 'err');
  } finally {
    if (requestId === recentSalesRequest) {
      loadingList.value = false;
      loadingMoreSales.value = false;
    }
  }
}

function scheduleRecentSalesSearch(): void {
  if (searchDebounceTimer !== null) {
    clearTimeout(searchDebounceTimer);
  }
  searchDebounceTimer = setTimeout(() => {
    searchDebounceTimer = null;
    void loadRecentSales();
  }, 180);
}

onBeforeUnmount(() => {
  if (searchDebounceTimer !== null) {
    clearTimeout(searchDebounceTimer);
    searchDebounceTimer = null;
  }
});

async function selectSale(idOrRef: string): Promise<void> {
  const target = idOrRef.trim();
  if (!target) return;
  loadingSale.value = true;
  try {
    const info = await inspectSaleForReturn(target);
    inspection.value = info;
    for (const k of Object.keys(lineDrafts)) {
      delete lineDrafts[k];
    }
    for (const l of info.lines) {
      lineDrafts[l.lineId] = {
        quantity: 0,
        condition: 'intact',
      };
    }
    refundMode.value = 'default';
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    loadingSale.value = false;
  }
}

function selectAllRemaining(): void {
  const info = inspection.value;
  if (!info) return;
  for (const l of info.lines) {
    const cur = lineDrafts[l.lineId];
    lineDrafts[l.lineId] = {
      quantity: l.remainingQty,
      condition: cur?.condition ?? 'intact',
    };
  }
}

function setLineQty(lineId: string, maxQty: number, nextQty: number): void {
  const clamped = Math.max(0, Math.min(maxQty, Math.trunc(nextQty) || 0));
  const cur = lineDrafts[lineId];
  lineDrafts[lineId] = {
    quantity: clamped,
    condition: cur?.condition ?? 'intact',
  };
}

function setLineCondition(lineId: string, condition: CorrectionCondition): void {
  const cur = lineDrafts[lineId];
  lineDrafts[lineId] = {
    quantity: cur?.quantity ?? 0,
    condition,
  };
}

const summary = computed(() => {
  if (!inspection.value) {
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
  const mapped: Record<string, { quantity: number; condition: 'intact' | 'damaged' }> = {};
  for (const [lineId, draft] of Object.entries(lineDrafts)) {
    mapped[lineId] = {
      quantity: draft.quantity,
      condition: toBackendCondition(draft.condition),
    };
  }
  return computeReturnSummaryPreview(inspection.value, mapped);
});

/** Held-for-inspection units: recorded as damaged (not sellable), counted on their own. */
const inspectionQty = computed<number>(() =>
  Object.values(lineDrafts)
    .filter((d) => d.condition === 'inspection')
    .reduce((sum, d) => sum + Math.max(0, d.quantity), 0)
);
const damagedOnlyQty = computed<number>(() =>
  Math.max(0, summary.value.damagedQty - inspectionQty.value)
);

const defaultRefundAllocation = computed<readonly SalePaymentInput[]>(() => {
  if (!inspection.value) return [];
  return allocateDefaultRefundPayments(
    inspection.value.payments,
    summary.value.refundMinor
  );
});

/**
 * Wallet names/numbers by id, so the summary names the actual wallet each
 * movement uses. Original payments carry their wallet name from inspection;
 * a wallet the cashier picks here is resolved from the candidates.
 */
const walletLabels = ref<Record<string, string>>({});

async function loadWalletLabels(): Promise<void> {
  try {
    const [vf, instapay] = await Promise.all([
      paymentWalletCandidates('vf'),
      paymentWalletCandidates('instapay'),
    ]);
    const labels: Record<string, string> = {};
    for (const w of [...vf, ...instapay]) {
      labels[w.id] = w.number ? `${w.name} ${w.number}` : w.name;
    }
    walletLabels.value = labels;
  } catch {
    // The movements still show amount and method; a failed label lookup
    // must not block the correction itself.
  }
}

function walletLabel(walletId: string | null | undefined): string | null {
  if (!walletId) return null;
  const known = walletLabels.value[walletId];
  if (known) return known;
  const original = inspection.value?.payments.find((p) => p.walletId === walletId);
  if (original?.walletName) {
    return original.walletNumber
      ? `${original.walletName} ${original.walletNumber}`
      : original.walletName;
  }
  return 'محفظة مسجلة على الفاتورة';
}

/** Both real exchange movements plus the net, exactly as they will be sent. */
const exchangeMovements = computed(() =>
  buildExchangeMovements({
    refundMinor: summary.value.refundMinor,
    refundMode: refundMode.value,
    refundWalletId: refundWalletId.value,
    defaultRefundAllocation: defaultRefundAllocation.value,
    cartTotalMinor: props.cartTotalMinor,
  })
);

/**
 * Which accounting path this correction takes, named in the summary before
 * the owner PIN. Whole = every remaining unit of every line; a prior return
 * blocks cancel by its existence, even when it refunded zero.
 */
const decision = computed<InvoiceCorrectionDecision>(() => {
  const info = inspection.value;
  const wholeInvoice =
    info !== null &&
    summary.value.totalQty > 0 &&
    info.lines.every(
      (l) => (lineDrafts[l.lineId]?.quantity ?? 0) >= l.remainingQty
    );
  const decided = decideInvoiceCorrection({
    sameDay: info !== null && localDayKey(info.occurredAt) === localDayKey(Date.now()),
    wholeInvoice,
    hasPriorReturn: info !== null && info.returns.length > 0,
    hasReplacement: hasCartItems.value && useCartAsReplacement.value && summary.value.totalQty > 0,
    anyNonIntact: summary.value.damagedQty > 0,
  });
  // Cancelling needs the manager's own permission (`CancelTransaction`);
  // a seller correcting the same invoice whole records a full return
  // instead — same money and stock, still under the owner PIN.
  if (decided.kind === 'cancel' && !props.isOwner) {
    return {
      kind: 'return',
      label: 'مرتجع كلي',
      explanation:
        'فاتورة النهارده وراجعة كلها سليمة، والإلغاء محتاج حساب المالك، فهتتسجل مرتجع كلي بنفس النتيجة وبـPIN المالك.',
      confirmLabel: 'تأكيد المرتجع (بـPIN المالك)',
    };
  }
  return decided;
});

const canSubmit = computed<boolean>(() => {
  const info = inspection.value;
  if (!info || info.isCancelled || busy.value) return false;
  return summary.value.totalQty > 0 && reasonText.value.trim().length > 0;
});

function buildReturnLinesInput(): SaleReturnLineInput[] {
  return summary.value.lines.map((l) => ({
    saleLineId: l.lineId,
    quantity: l.quantity,
    condition: l.condition,
  }));
}

function reasonForRecord(): string {
  return correctionReasonWithInspection(reasonText.value, inspectionQty.value);
}

function buildRefundPaymentsInput(): SalePaymentInput[] | null {
  // Which number pays it out. Under «بنفس طريقة الدفع» this stays null on purpose: the
  // backend sends every refund row back out of the wallet the sale put it in (`ADR-041`).
  return exchangeMovements.value.refundPaymentsInput
    ? [...exchangeMovements.value.refundPaymentsInput]
    : null;
}

async function submitCorrection(): Promise<void> {
  if (decision.value.kind === 'exchange') return submitExchange();
  if (decision.value.kind === 'cancel') return submitCancel();
  return submitReturn();
}

async function submitCancel(): Promise<void> {
  const info = inspection.value;
  if (!info || !canSubmit.value) return;
  busy.value = true;
  try {
    const approval = await withOwnerApproval(
      () => cancelSale(info.saleId, reasonForRecord()),
      `موافقة المالك على إلغاء فاتورة ${info.reference}`,
      { kind: 'sale_cancel', target: info.saleId }
    );
    if (approval.status === 'cancelled') return;
    toast(
      `اتلغت الفاتورة ${info.reference} ورجعت البضاعة للمخزن والفلوس بنفس طريقة الدفع`,
      'ok'
    );
    emit('cancelled', approval.value);
    emit('close');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

async function submitReturn(): Promise<void> {
  const info = inspection.value;
  if (!info || !canSubmit.value) {
    if (summary.value.totalQty <= 0) {
      toast('اختار صنف واحد على الأقل راجع من الفاتورة', 'err');
    } else if (!reasonText.value.trim()) {
      toast('اكتب سبب تصحيح الفاتورة قبل الحفظ', 'err');
    }
    return;
  }

  const returnLines = buildReturnLinesInput();
  const refundPayments = buildRefundPaymentsInput();
  const cleanReason = reasonForRecord();

  busy.value = true;
  try {
    const approval = await withOwnerApproval(
      () =>
        recordSaleReturn(
          info.saleId,
          returnLines,
          cleanReason,
          refundPayments
        ),
      `موافقة المالك على مرتجع فاتورة ${info.reference}`,
      { kind: 'sale_return', target: info.saleId }
    );
    if (approval.status === 'cancelled') return;
    const outcome = approval.value;
    toast(
      `اتسجّل المرتجع (${outcome.returnReference}) — استرداد ${money(outcome.refundMinor)}`,
      'ok'
    );
    emit('returned', outcome);
    emit('close');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

async function submitExchange(): Promise<void> {
  const info = inspection.value;
  if (!info || !canSubmit.value || !hasCartItems.value) return;

  const returnLines = buildReturnLinesInput();
  const refundPayments = buildRefundPaymentsInput();
  const cleanReason = reasonForRecord();
  // The new sale is its own movement: full cart total, same chosen method,
  // and the chosen wallet named on it too — not dropped.
  const newPayments: SalePaymentInput[] = [...exchangeMovements.value.newPayments];

  const exchangeGate = exchangeApproval(
    info.saleId,
    props.cartZeroCostServiceTotalMinor,
    props.cartTotalDiscountMinor,
    props.cartDiscountNeedsApproval
  );
  busy.value = true;
  try {
    const approval = await withOwnerApproval(
      () =>
        recordSaleExchange(
          info.saleId,
          returnLines,
          cleanReason,
          props.cartLines,
          props.cartInvoiceDiscountMinor,
          refundPayments,
          newPayments,
          props.cartCustomerId ?? info.customerId
        ),
      `${exchangeGate.label} — فاتورة ${info.reference}`,
      exchangeGate.operation
    );
    if (approval.status === 'cancelled') return;
    const outcome = approval.value;
    const diff = outcome.netDifferenceMinor;
    const diffLabel =
      diff > 0
        ? `حصّل فرق ${money(diff)}`
        : diff < 0
          ? `رد للعميل فرق ${money(-diff)}`
          : 'بدون فرق';
    toast(
      `تم الاستبدال: فاتورة ${outcome.saleOutcome.reference} (${diffLabel})`,
      'ok'
    );
    emit('exchanged', outcome);
    emit('close');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

onMounted(async () => {
  void loadWalletLabels();
  await loadRecentSales();
  if (props.initialSaleReference?.trim()) {
    await selectSale(props.initialSaleReference.trim());
  } else if (visibleSales.value.length > 0) {
    const firstOpen =
      visibleSales.value.find(
        (s) => !s.isCancelled && s.alreadyRefundedMinor < s.totalMinor
      ) ?? visibleSales.value[0];
    if (firstOpen) {
      await selectSale(firstOpen.saleId);
    }
  }
  await nextTick();
  searchInput.value?.focus();
});
</script>

<template>
  <Modal
    title="تصحيح فاتورة"
    sub="باب واحد: اختار اليوم والفاتورة وإيه راجع وحالته، والنظام يقرر إلغاء ولا مرتجع ولا استبدال ويوريك الملخص قبل PIN المالك"
    size="wide"
    @close="emit('close')"
  >
    <div data-return-modal data-correction-modal>
      <ol class="correction-steps" data-correction-steps>
        <li>١ اليوم والفاتورة</li>
        <li>٢ الأصناف وحالتها</li>
        <li>٣ البديل والفلوس</li>
        <li>٤ الملخص</li>
      </ol>

      <h3 class="correction-step-title">١ اليوم والفاتورة</h3>
      <div class="row" style="gap: 8px; margin-bottom: 10px; flex-wrap: wrap">
        <div class="chips" data-correction-day-chips>
          <button
            type="button"
            class="chip"
            :class="{ on: dayFilter === 'today' }"
            data-correction-day="today"
            @click="pickDay('today')"
          >النهارده</button>
          <button
            type="button"
            class="chip"
            :class="{ on: dayFilter === 'yesterday' }"
            data-correction-day="yesterday"
            @click="pickDay('yesterday')"
          >امبارح</button>
          <button
            type="button"
            class="chip"
            :class="{ on: dayFilter === 'all' }"
            data-correction-day="all"
            @click="pickDay('all')"
          >الكل</button>
        </div>
        <input
          v-model="pickedDate"
          type="date"
          class="in"
          style="width: auto"
          aria-label="يوم الفاتورة"
          data-correction-date
          @change="pickDay('date')"
        />
        <small v-if="searchQuery.trim()" class="hint">
          البحث برقم الفاتورة أو العميل أو التليفون بيجيب من كل الأيام
        </small>
      </div>
      <!-- Search & Invoice Picker -->
      <form
        class="row"
        style="gap: 8px; margin-bottom: 12px"
        @submit.prevent="
          loadRecentSales().then(() => {
            if (visibleSales[0]) selectSale(visibleSales[0].saleId);
          })
        "
      >
        <input
          ref="searchInput"
          v-model="searchQuery"
          class="in"
          :class="{ mono: searchQuery !== '' }"
          :dir="searchQuery ? 'ltr' : 'rtl'"
          placeholder="ابحث برقم الفاتورة أو اسم العميل أو التليفون أو الصنف أو IMEI..."
          data-return-search
          @input="scheduleRecentSalesSearch()"
        />
        <button
          type="button"
          class="btn ghost"
          data-return-search-btn
          @click="
            loadRecentSales().then(() => {
              if (visibleSales[0]) selectSale(visibleSales[0].saleId);
            })
          "
        >
          <Icon name="search" />
          <span>بحث</span>
        </button>
      </form>

      <!-- Recent Sales Strip -->
      <div v-if="visibleSales.length > 0 || loadingList || recentSales.length > 0" class="return-sales-picker">
      <div
        v-if="visibleSales.length > 0"
        class="chips return-sales-list"
        data-return-recent-list
      >
        <button
          v-for="s in visibleSales"
          :key="s.saleId"
          type="button"
          class="chip"
          :class="{ on: inspection?.saleId === s.saleId }"
          :data-return-sale-row="s.reference"
          @click="selectSale(s.saleId)"
        >
          <b class="mono" dir="ltr">{{ s.reference }}</b>
          <span>· <bdi dir="auto">{{ s.firstProductName }}</bdi></span>
          <span class="num">({{ money(s.totalMinor) }})</span>
          <span
            v-if="s.isCancelled || s.alreadyRefundedMinor >= s.totalMinor"
            class="tag danger"
            style="margin-inline-start: 4px"
          >
            مرتجع بالكامل
          </span>
          <span
            v-else-if="s.alreadyRefundedMinor > 0"
            class="tag warn"
            style="margin-inline-start: 4px"
          >
            مرتجع جزئي
          </span>
        </button>
      </div>
      <div class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap">
        <span class="muted small">الفواتير الظاهرة: {{ visibleSales.length }}</span>
        <span
          v-if="!loadingList && visibleSales.length === 0 && recentSales.length > 0"
          class="muted small"
          data-correction-day-empty
        >مفيش فواتير في اليوم ده — جرّب «الكل» أو ابحث برقم الفاتورة</span>
        <button
          v-if="hasMoreSales"
          type="button"
          class="btn sm"
          :disabled="loadingMoreSales"
          data-return-load-more
          @click="loadRecentSales(true)"
        >{{ loadingMoreSales ? 'جاري تحميل فواتير أقدم...' : 'تحميل فواتير أقدم' }}</button>
      </div>
      </div>

      <div v-if="!inspection && !loadingSale" class="empty">
        <Icon name="receipt" />
        <p>اختار فاتورة من القايمة أو ابحث برقم الفاتورة</p>
      </div>

      <div v-else-if="inspection" data-return-inspection>
        <!-- Invoice Header Summary -->
        <div
          class="card"
          style="
            padding: 10px 14px;
            margin-bottom: 12px;
            display: flex;
            align-items: center;
            justify-content: space-between;
            flex-wrap: wrap;
            gap: 10px;
          "
        >
          <div>
            <b>فاتورة <span class="mono" dir="ltr">{{ inspection.reference }}</span></b>
            <small class="muted" style="margin-inline-start: 8px">
              {{ fmtDate(new Date(inspection.occurredAt)) }} ·
              {{ fmtTime(new Date(inspection.occurredAt)) }}
            </small>
            <div style="margin-top: 4px">
              <span class="tag">
                <Icon name="user" />
                <bdi dir="auto">{{ inspection.customerName ?? 'عميل نقدي' }}</bdi>
              </span>
              <span
                v-for="(p, idx) in inspection.payments"
                :key="idx"
                class="tag"
                style="margin-inline-start: 6px"
              >
                {{ payMethodLabel(p.method) }}:
                <b class="num">{{ money(p.amountMinor) }}</b>
              </span>
            </div>
          </div>

          <div style="text-align: end">
            <div>
              <small class="muted">إجمالي الفاتورة:</small>
              <b class="num" style="margin-inline-start: 6px">{{
                money(inspection.totalMinor)
              }}</b>
            </div>
            <div v-if="inspection.alreadyRefundedMinor > 0">
              <small class="muted">مرتجع سابق:</small>
              <b class="num" style="margin-inline-start: 6px; color: var(--warn)">
                {{ money(inspection.alreadyRefundedMinor) }}
              </b>
              <small class="muted" style="margin-inline-start: 6px">متبقي:</small>
              <b class="num" style="margin-inline-start: 4px">
                {{ money(inspection.remainingRefundableMinor) }}
              </b>
            </div>
            <button
              v-if="
                !inspection.isCancelled &&
                inspection.lines.some((l) => l.remainingQty > 0)
              "
              type="button"
              class="btn sm ghost"
              style="margin-top: 4px"
              data-return-select-all
              @click="selectAllRemaining"
            >
              رجّع كل المتبقي من الفاتورة
            </button>
          </div>
        </div>


        <h3 class="correction-step-title">٢ الأصناف وحالتها</h3>
        <!-- Invoice Lines Table -->
        <div class="table-wrap" style="margin-bottom: 12px">
          <table class="t">
            <thead>
              <tr>
                <th>الصنف</th>
                <th class="ta-n">المباع</th>
                <th class="ta-n">المتاح يرجع</th>
                <th class="ta-n">سعر الوحدة</th>
                <th class="ta-n">الكمية الراجعة</th>
                <th>حالة الصنف الراجع</th>
                <th class="ta-n">قيمة الراجع</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="l in inspection.lines"
                :key="l.lineId"
                :data-return-line-row="l.lineNo"
              >
                <td>
                  <b><bdi dir="auto">{{ l.productName }}</bdi></b>
                  <div v-if="l.imei" style="margin-top: 2px">
                    <span class="tag mono" dir="ltr">IMEI: {{ l.imei }}</span>
                  </div>
                  <div
                    v-if="isOwner && l.unitCostMinor !== undefined"
                    class="muted"
                    style="font-size: 0.78rem"
                  >
                    تكلفة السطر الأصلية:
                    <span class="num">{{ money(l.unitCostMinor) }}</span> / قطعة
                  </div>
                </td>
                <td class="ta-n num">{{ num(l.quantity) }}</td>
                <td class="ta-n num">
                  <b :style="{ color: l.remainingQty > 0 ? '' : 'var(--muted)' }">
                    {{ num(l.remainingQty) }}
                  </b>
                </td>
                <td class="ta-n num">{{ money(l.unitSellingPriceMinor) }}</td>
                <td class="ta-n">
                  <div
                    v-if="l.remainingQty > 0 && !inspection.isCancelled"
                    class="row"
                    style="gap: 4px; justify-content: flex-end"
                  >
                    <button
                      type="button"
                      class="btn sm ghost"
                      :data-return-qty-dec="l.lineNo"
                      @click="
                        setLineQty(
                          l.lineId,
                          l.remainingQty,
                          (lineDrafts[l.lineId]?.quantity ?? 0) - 1
                        )
                      "
                    >
                      −
                    </button>
                    <input
                      type="number"
                      min="0"
                      :max="l.remainingQty"
                      :value="lineDrafts[l.lineId]?.quantity ?? 0"
                      class="in sm num"
                      style="width: 60px; text-align: center"
                      :data-return-qty="l.lineNo"
                      @input="
                        setLineQty(
                          l.lineId,
                          l.remainingQty,
                          Number(($event.target as HTMLInputElement).value)
                        )
                      "
                    />
                    <button
                      type="button"
                      class="btn sm ghost"
                      :data-return-qty-inc="l.lineNo"
                      @click="
                        setLineQty(
                          l.lineId,
                          l.remainingQty,
                          (lineDrafts[l.lineId]?.quantity ?? 0) + 1
                        )
                      "
                    >
                      +
                    </button>
                  </div>
                  <span v-else class="muted">مرتجع بالكامل</span>
                </td>
                <td>
                  <div
                    v-if="l.remainingQty > 0 && !inspection.isCancelled"
                    class="seg"
                  >
                    <button
                      type="button"
                      :class="{
                        on: (lineDrafts[l.lineId]?.condition ?? 'intact') === 'intact',
                      }"
                      :data-return-cond-intact="l.lineNo"
                      @click="setLineCondition(l.lineId, 'intact')"
                    >
                      سليم
                    </button>
                    <button
                      type="button"
                      :class="{
                        on: lineDrafts[l.lineId]?.condition === 'damaged',
                      }"
                      :data-return-cond-damaged="l.lineNo"
                      @click="setLineCondition(l.lineId, 'damaged')"
                    >
                      تالف
                    </button>
                    <button
                      type="button"
                      :class="{
                        on: lineDrafts[l.lineId]?.condition === 'inspection',
                      }"
                      :data-return-cond-inspection="l.lineNo"
                      @click="setLineCondition(l.lineId, 'inspection')"
                    >
                      {{ INSPECTION_CONDITION_LABEL }}
                    </button>
                  </div>
                  <span v-else class="muted">—</span>
                </td>
                <td class="ta-n num">
                  <b v-if="(lineDrafts[l.lineId]?.quantity ?? 0) > 0">
                    {{
                      money(
                        computePartialLineReturn(
                          l,
                          lineDrafts[l.lineId]?.quantity ?? 0,
                          toBackendCondition(lineDrafts[l.lineId]?.condition ?? 'intact')
                        )?.lineTotalMinor ?? 0
                      )
                    }}
                  </b>
                  <span v-else class="muted">—</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>

        <h3 class="correction-step-title">٣ البديل والفلوس</h3>
        <div
          v-if="hasCartItems"
          class="card"
          style="padding: 10px 14px; margin-bottom: 12px"
          data-correction-replacement
        >
          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              v-model="useCartAsReplacement"
              type="checkbox"
              data-correction-use-cart
            />
            <span>
              السلة الحالية ({{ money(cartTotalMinor) }}) هي البديل — استبدال
              <small class="muted" style="display: block">
                شيل العلامة لو السلة دي بيعة عميل تاني والتصحيح مرتجع أو إلغاء بس
              </small>
            </span>
          </label>
        </div>
        <p v-else class="hint" style="margin-bottom: 12px" data-correction-exchange-hint>
          للاستبدال ضيف البديل في سلة البيع الأول، وبعدين افتح «تصحيح فاتورة» تاني
        </p>
<section class="card return-reason" aria-labelledby="ret-reason-title">
          <div class="field">
            <label id="ret-reason-title" class="lbl" for="ret-reason">سبب تصحيح الفاتورة *</label>
            <div class="chips" style="margin-bottom: 6px">
              <button
                v-for="preset in RETURN_REASON_PRESETS"
                :key="preset"
                type="button"
                class="chip"
                :class="{ on: reasonText === preset }"
                :data-return-reason-chip="preset"
                @click="reasonText = preset"
              >{{ preset }}</button>
            </div>
            <input
              id="ret-reason"
              v-model="reasonText"
              class="in"
              placeholder="اكتب سبب تصحيح الفاتورة..."
              data-return-reason
            />
          </div>
        </section>
        <!-- Refund method: a cancel reverses the original payments itself -->
        <div v-if="decision.kind === 'cancel'" class="hint" style="margin-bottom: 12px">
          الفلوس هترجع بنفس طريقة الدفع الأصلية تلقائيًا مع الإلغاء
        </div>
        <div v-else style="margin-bottom: 12px">
          <div class="field">
            <span class="lbl">طريقة رد الفلوس</span>
            <div class="chips" style="margin-bottom: 6px">
              <button
                type="button"
                class="chip"
                :class="{ on: refundMode === 'default' }"
                data-return-method="default"
                @click="refundMode = 'default'"
              >
                بنفس طريقة الدفع الأصلية (افتراضي)
              </button>
              <button
                type="button"
                class="chip"
                :class="{ on: refundMode === 'cash' }"
                data-return-method="cash"
                @click="refundMode = 'cash'"
              >
                كاش من الدرج
              </button>
              <button
                type="button"
                class="chip"
                :class="{ on: refundMode === 'vf' }"
                data-return-method="vf"
                @click="refundMode = 'vf'"
              >
                فودافون كاش
              </button>
              <button
                type="button"
                class="chip"
                :class="{ on: refundMode === 'instapay' }"
                data-return-method="instapay"
                @click="refundMode = 'instapay'"
              >
                إنستاباي
              </button>
              <button
                v-if="inspection.customerId"
                type="button"
                class="chip"
                :class="{ on: refundMode === 'credit' }"
                data-return-method="credit"
                @click="refundMode = 'credit'"
              >
                خصم من حساب الآجل
              </button>
            </div>
            <WalletNumberChips
              v-if="refundMode !== 'default'"
              :method="refundMode"
              v-model="refundWalletId"
            />
            <small v-if="refundMode === 'default'" class="hint">
              الرد الافتراضي:
              <span
                v-for="(rp, idx) in defaultRefundAllocation"
                :key="idx"
                style="margin-inline-end: 8px"
              >
                {{ payMethodLabel(rp.method) }}:
                <b class="num">{{ money(rp.amountMinor) }}</b>
              </span>
            </small>
          </div>
        </div>

        <h3 class="correction-step-title">٤ الملخص</h3>
        <div
          class="due-box"
          style="justify-content: space-between; flex-wrap: wrap; gap: 12px"
          data-return-summary-box
        >
          <div style="flex: 1; min-width: 260px">
            <div data-correction-decision>
              <b style="font-size: 1.1rem">اللي هيتسجل: {{ decision.label }}</b>
              <div style="font-size: 0.88rem; margin-top: 2px">
                {{ summary.totalQty > 0 ? decision.explanation : 'اختار الأصناف الراجعة وحالتها، وهنا هيبان إلغاء ولا مرتجع ولا استبدال وليه.' }}
              </div>
            </div>
            <div style="margin-top: 8px; font-size: 0.85rem">
              <span v-if="summary.intactQty > 0" class="tag ok">
                سليم للمخزن: {{ num(summary.intactQty) }} قطعة
              </span>
              <span
                v-if="damagedOnlyQty > 0"
                class="tag danger"
                style="margin-inline-start: 6px"
              >
                تالف (مخزون تالف): {{ num(damagedOnlyQty) }} قطعة
              </span>
              <span
                v-if="inspectionQty > 0"
                class="tag warn"
                style="margin-inline-start: 6px"
                data-correction-inspection-qty
              >
                {{ INSPECTION_CONDITION_LABEL }}: {{ num(inspectionQty) }} قطعة
              </span>
            </div>
            <div
              v-if="summary.totalQty > 0 && decision.kind !== 'exchange'"
              style="margin-top: 6px; font-size: 0.88rem"
              data-correction-wallet
            >
              <template v-if="decision.kind === 'cancel'">
                الفلوس ترجع بنفس طريقة الدفع الأصلية
              </template>
              <template v-else-if="refundMode === 'default'">
                رد الفلوس بنفس طريقة الدفع:
                <span
                  v-for="(rp, idx) in defaultRefundAllocation"
                  :key="idx"
                  style="margin-inline-end: 8px"
                >{{ payMethodLabel(rp.method) }}<template v-if="walletLabel(rp.walletId)"> ({{ walletLabel(rp.walletId) }})</template>: <b class="num">{{ money(rp.amountMinor) }}</b></span>
              </template>
              <template v-else>
                رد الفلوس: {{ payMethodLabel(refundMode) }}<template v-if="walletLabel(refundWalletId)"> ({{ walletLabel(refundWalletId) }})</template>
              </template>
            </div>
          </div>

          <div style="text-align: end">
            <small>
              {{ decision.kind === 'cancel' ? 'إجمالي الفاتورة يرجع للعميل' : 'قيمة الراجع للعميل' }}
            </small>
            <b
              class="num"
              style="font-size: 1.35rem; display: block"
              data-return-refund-total
            >
              {{ money(decision.kind === 'cancel' ? inspection.totalMinor : summary.refundMinor) }}
            </b>
            <div
              v-if="decision.kind === 'exchange'"
              style="margin-top: 6px; font-size: 0.92rem"
              data-return-exchange-box
            >
              <div data-exchange-refund-movement>
                <small>حركة ١ — رد للعميل (مرتجع):</small>
                <span
                  v-for="(rp, idx) in exchangeMovements.refundMovements"
                  :key="idx"
                  style="display: block"
                >
                  <b class="num">{{ money(rp.amountMinor) }}</b>
                  {{ payMethodLabel(rp.method) }}<template v-if="walletLabel(rp.walletId)"> — {{ walletLabel(rp.walletId) }}</template>
                </span>
              </div>
              <div data-exchange-new-sale-movement style="margin-top: 4px">
                <small>حركة ٢ — بيع البديل من السلة:</small>
                <span
                  v-for="(np, idx) in exchangeMovements.newPayments"
                  :key="idx"
                  style="display: block"
                >
                  <b class="num">{{ money(np.amountMinor) }}</b>
                  {{ payMethodLabel(np.method) }}<template v-if="walletLabel(np.walletId)"> — {{ walletLabel(np.walletId) }}</template>
                </span>
              </div>
              <b
                class="num"
                style="font-size: 1.15rem; display: block; margin-top: 6px"
                data-return-exchange-diff
              >
                <template v-if="exchangeMovements.direction === 'customer_pays'">
                  الفرق الصافي لوحده — تحصّل من العميل: {{ money(exchangeMovements.absDifferenceMinor) }}
                </template>
                <template v-else-if="exchangeMovements.direction === 'customer_receives'">
                  الفرق الصافي لوحده — ترد للعميل: {{ money(exchangeMovements.absDifferenceMinor) }}
                </template>
                <template v-else>الفرق الصافي لوحده — استبدال بدون فرق ({{ money(0) }})</template>
              </b>
            </div>
          </div>
        </div>

        <!-- Prior Returns History on this Invoice -->
        <div
          v-if="inspection.returns.length > 0"
          style="margin-top: 12px"
          data-return-history
        >
          <small class="muted">عمليات مرتجع سابقة على الفاتورة دي:</small>
          <div class="chips" style="margin-top: 4px">
            <span
              v-for="r in inspection.returns"
              :key="r.id"
              class="tag"
            >
              <span class="mono" dir="ltr">{{ r.returnReference }}</span>
              · <b class="num">{{ money(r.refundMinor) }}</b>
              · <bdi dir="auto">{{ r.reason }}</bdi>
              <template v-if="r.exchangeReference">
                (استبدال بـ <span class="mono" dir="ltr">{{ r.exchangeReference }}</span>)
              </template>
            </span>
          </div>
        </div>
      </div>
    </div>

    <template #foot>
      <button type="button" class="btn ghost" @click="emit('close')">
        اقفل
      </button>
      <button
        type="button"
        class="btn primary lg"
        :disabled="!canSubmit"
        data-correction-submit
        :data-return-submit="decision.kind === 'return' ? '' : undefined"
        :data-exchange-submit="decision.kind === 'exchange' ? '' : undefined"
        :data-cancel-submit="decision.kind === 'cancel' ? '' : undefined"
        @click="submitCorrection"
      >
        <Icon name="check" />
        <span>{{ decision.confirmLabel }}</span>
      </button>
    </template>
  </Modal>
</template>

<style scoped>
.return-sales-list {
  max-height: 40vh;
  overflow-y: auto;
  align-content: start;
  margin-block-end: 0.5rem;
  padding: 0.25rem;
}

.return-reason {
  display: grid;
  gap: 0.5rem;
  margin-block: 0.75rem;
}

.correction-steps {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 18px;
  margin: 0 0 14px;
  padding: 0;
  list-style: none;
  font-weight: 700;
  font-size: 0.92rem;
}

.correction-step-title {
  margin: 16px 0 10px;
  font-size: 1rem;
}

.chip.on .tag {
  background: rgba(255, 255, 255, 0.22);
  color: #fff;
  border-color: rgba(255, 255, 255, 0.35);
}
</style>
