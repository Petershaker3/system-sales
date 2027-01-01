<script setup lang="ts">
// شاشة «التقارير» للمالك: «النهارده» و«الشهر» بمقارناته وتقييمه (`docs/ui/mockup-v1/views/reports.js`,
// `docs/ui/mockup-v1/analytics.js`, `docs/ui/MONTHS-REPORTS-RECEIVING.md`, `docs/PLAN.md` §14 & §19, `ADR-035`).

import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';

import { listCategories, type Category } from '../../api/categories';
import { describeError } from '../../api/errors';
import { expensesOverview, type ExpenseOverview } from '../../api/expenses';
import { listUsers, type Session, type UserSummary } from '../../api/identity';
import { listAllProductUnits, type ProductUnit } from '../../api/inventory';
import { posCatalog, type PosProduct } from '../../api/pos';
import { repairsOverview, type RepairsOverview } from '../../api/repairs';
import { listSalesHistory, salesFinancialEventDetails, salesFinancialEvents, type SaleHistoryEntry, type SalesFinancialEventDetail, type SalesFinancialEvents } from '../../api/sales';
import { currentShiftSummary, type CurrentShiftState } from '../../api/shift';
import { shortagesOverview, type ShortagesOverview } from '../../api/shortages';
import { reportWalletFeeEvents, walletsOverview, type ReportWalletFeeEvent, type WalletsOverview } from '../../api/wallet';
import type { ScreenId } from '../../shell/nav';
import { appearance } from '../../ui/appearance';
import {
  countWord,
  dg,
  fmtDay,
  fmtDayDate,
  fmtLong,
  fmtMonth,
  fmtTime,
  money,
  monthName,
  num,
  pcsWord,
} from '../../ui/format';
import { copyWhatsAppMessage, openWhatsAppChat } from '../../ui/whatsapp';
import Icon from '../../ui/Icon.vue';
import InfoTip from '../../components/InfoTip.vue';
import type { PeriodSelection } from '../../ui/period';
import { affectedHistoryInWindow, missingHistoryEvidenceInWindow, missingSalesCostsInWindow, periodNetProfit, recordedDayNet, repairNetProfitBlockers, reportAvailability, reportAvailabilityIssues, reportDetailsAvailability, reportSource, reportWindowHasReversals, salesCostsCompleteInWindow, salesEventProfit, sourceErrorParts, walletFeesInWindow, type ReportAvailabilityInput, type ReportAvailabilityIssue, type ReportWindow, type SourceState } from './report-availability';
import { reportsCategories, reportsCategoryOf, resolveReportsSection, type ReportsCategory, type ReportsSectionId } from './reports-sections';
import { salesEventBreakdown } from './sales-event-breakdown';
import { toast } from '../../ui/toast';
import {
  addDays,
  byMonth,
  chgFormat,
  dayStart,
  EVALUATION_THRESHOLDS,
  isoDay,
  kShortMinor,
  monthEnd,
  monthKey,
  monthReport,
  monthStart,
  nMonthsLabel,
  parseIsoDay,
  pct,
  rateDay,
  rateMonthVerdict,
  sameDay,
  sameMonth,
  todayReport,
  type EvaluationNote,
} from '../sales/analytics';
import {
  buildSmartAlertsBundle,
  formatDailyWhatsAppSummary,
} from './smart-alerts';

defineProps<{
  session?: Session;
}>();

const emit = defineEmits<{
  openSalesDay: [iso: string];
  openSalesMonth: [monthKey: string];
  goScreen: [screen: ScreenId];
}>();

const activeTab = ref<'today' | 'month'>('today');
const periodSelection = ref<PeriodSelection>({ kind: 'today' });
const reportYears = Array.from({ length: 6 }, (_, i) => new Date().getFullYear() - i);
function pickReportsMonth(ev: Event): void {
  const select = ev.target as HTMLSelectElement; const val = select.value; select.value = '';
  if (val) onPeriodSelect({ kind: 'month-x', monthKey: val });
}
function pickReportsYear(ev: Event): void {
  const select = ev.target as HTMLSelectElement; const val = Number(select.value); select.value = '';
  if (val) onPeriodSelect(val === new Date().getFullYear() ? { kind: 'year' } : { kind: 'year-x', year: val });
}
function onPeriodSelect(sel: PeriodSelection): void {
  periodSelection.value = sel;
  const now = new Date();
  if (sel.kind === 'today') setReportDay(isoDay(now));
  else if (sel.kind === 'yesterday') setReportDay(isoDay(addDays(now, -1)));
  else if (sel.kind === 'day') setReportDay(sel.dayIso);
  else if (sel.kind === 'week') setReportDay(isoDay(now));
  else if (sel.kind === 'month') { selectedMonth.value = monthStart(now); activeTab.value = 'month'; }
  else if (sel.kind === 'month-x') {
    const m = /^(\d{4})-(\d{2})$/.exec(sel.monthKey);
    if (m) { selectedMonth.value = new Date(Number(m[1]), Number(m[2]) - 1, 1); activeTab.value = 'month'; }
  } else if (sel.kind === 'year' || sel.kind === 'year-x') {
    const y = sel.kind === 'year-x' ? sel.year : now.getFullYear();
    selectedMonth.value = y === now.getFullYear() ? monthStart(now) : new Date(y, 11, 1);
    activeTab.value = 'month';
  }
}
const selectedMonth = ref<Date>(monthStart(new Date()));
/** The real «now»: the month tab and every «حتى النهارده» bound read this. */
const nowDate = ref<Date>(new Date());
/**
 * The day the «يوم» tab reports on (owner, 2026-11-09: «أقدر أختار يوم معين»).
 *
 * A different ref from `nowDate` on purpose: the month report is bounded by
 * today, and moving it back to read last Tuesday's day would silently turn
 * «الشهر» into «الشهر ده لحد الثلاثاء اللي فات». The day report and its own
 * three loads (wallets, repairs, expenses) follow this one; everything that
 * means «now» keeps following the other.
 */
const dayDate = ref<Date>(new Date());
const isDayToday = computed(() => sameDay(dayDate.value, new Date()));

const history = ref<readonly SaleHistoryEntry[]>([]);
const categories = ref<readonly Category[]>([]);
const users = ref<readonly UserSummary[]>([]);
const shiftState = ref<CurrentShiftState | null>(null);
const todayWallets = ref<WalletsOverview | null>(null);
const monthWallets = ref<WalletsOverview | null>(null);
const todayWalletFeeEvents = ref<readonly ReportWalletFeeEvent[] | null>(null);
const monthWalletFeeEvents = ref<readonly ReportWalletFeeEvent[] | null>(null);
const dayWalletFeesByEvent = computed(() => {
  if (!todayWalletFeeEvents.value) return null;
  const from = dayStart(dayDate.value).getTime();
  return walletFeesInWindow(todayWalletFeeEvents.value, from, addDays(new Date(from), 1).getTime());
});
const monthWalletFeesByEvent = computed(() => {
  if (!monthWalletFeeEvents.value) return null;
  const from = monthStart(selectedMonth.value).getTime();
  return walletFeesInWindow(monthWalletFeeEvents.value, from, addDays(monthEnd(selectedMonth.value), 1).getTime());
});
const todayRepairs = ref<RepairsOverview | null>(null);
const todayExpenses = ref<ExpenseOverview | null>(null);
const monthRepairs = ref<RepairsOverview | null>(null);
const activeRepairReport = computed(() =>
  activeTab.value === 'month' ? monthRepairs.value : todayRepairs.value
);
const monthExpenses = ref<ExpenseOverview | null>(null);
const activeExpenses = computed(() => activeTab.value === 'month' ? monthExpenses.value : todayExpenses.value);
const shortagesData = ref<ShortagesOverview | null>(null);
const posProducts = ref<readonly PosProduct[]>([]);
const allUnits = ref<readonly ProductUnit[]>([]);
const showWaSummaryPreview = ref(false);
const HISTORY_LIMIT = 5000;
const baseState = ref<SourceState>('loading');
const dayState = ref<SourceState>('loading');
const monthState = ref<SourceState>('loading');
const reportError = ref('');
let dayRequest = 0;
let monthRequest = 0;
const dayReversalState = ref<SourceState>('loading');
const monthReversalState = ref<SourceState>('loading');
const dayReversals = ref(false);
const monthReversals = ref(false);
// تكلفة البيع بتتحكم فيها الفترة المعروضة بس: فاتورة قديمة تكلفتها مش
// مسجلة برّه اليوم/الشهر مش هتوقف مكسب الفترة اللي مش جزء منها.
const dayCostWindow = computed<ReportWindow>(() => {
  const from = dayStart(dayDate.value).getTime();
  return { from, to: addDays(new Date(from), 1).getTime() };
});
const monthCostWindow = computed<ReportWindow>(() => {
  const from = monthStart(selectedMonth.value).getTime();
  const last = Math.min(
    monthEnd(selectedMonth.value).getTime(),
    dayStart(nowDate.value).getTime(),
  );
  return { from, to: addDays(new Date(last), 1).getTime() };
});
const daySalesCostsComplete = computed(() =>
  baseState.value === 'ready' &&
  salesCostsCompleteInWindow(history.value, dayCostWindow.value),
);
const monthSalesCostsComplete = computed(() =>
  baseState.value === 'ready' &&
  salesCostsCompleteInWindow(history.value, monthCostWindow.value),
);

// تقسيمة الشاشة: تصنيفات يمين، عناصر في النص، محتوى شمال (reports-sections).
const activeSection = ref<ReportsSectionId>('day-overview');
const dayAvailabilityInput = computed<ReportAvailabilityInput>(() => ({
  base: baseState.value, auxiliary: dayState.value === 'ready' ? dayEventState.value !== 'ready' ? dayEventState.value : dayEventProfit.value === null || dayWalletFeesByEvent.value === null ? 'failed' : dayReversalState.value : dayState.value, historyLength: history.value.length,
  historyLimit: HISTORY_LIMIT, salesCostsAvailable: salesCostsCompleteInWindow(history.value, dayCostWindow.value),
  hasReturnsOrCancellations: dayReversals.value || Boolean(dayEventTotals.value && (dayEventTotals.value.returnCount > 0 || dayEventTotals.value.cancellationCount > 0)) || dayGuardWindows.value.some(window => affectedHistoryInWindow(history.value, window)),
  hasIncompleteHistoryEvidence: dayGuardWindows.value.some(window => missingHistoryEvidenceInWindow(history.value, window)),
  repairHardwareProfit: todayRepairs.value?.hardware.netProfitMinor,
  repairSoftwareProfit: todayRepairs.value?.software.netProfitMinor,
}));
const monthAvailabilityInput = computed<ReportAvailabilityInput>(() => ({
  base: baseState.value, auxiliary: monthState.value === 'ready' ? monthEventState.value !== 'ready' ? monthEventState.value : monthEventProfit.value === null || monthWalletFeesByEvent.value === null ? 'failed' : monthReversalState.value : monthState.value, historyLength: history.value.length,
  historyLimit: HISTORY_LIMIT, salesCostsAvailable: salesCostsCompleteInWindow(history.value, monthCostWindow.value),
  hasReturnsOrCancellations: monthReversals.value || Boolean(monthEventTotals.value && (monthEventTotals.value.returnCount > 0 || monthEventTotals.value.cancellationCount > 0)) || affectedHistoryInWindow(history.value, monthGuardWindow.value),
  hasIncompleteHistoryEvidence: missingHistoryEvidenceInWindow(history.value, monthGuardWindow.value),
  repairHardwareProfit: monthRepairs.value?.hardware.netProfitMinor,
  repairSoftwareProfit: monthRepairs.value?.software.netProfitMinor,
}));
const dayAvailability = computed(() => reportAvailability(dayAvailabilityInput.value));
const monthAvailability = computed(() => reportAvailability(monthAvailabilityInput.value));
const activeAvailability = computed(() => activeTab.value === 'today' ? dayAvailability.value : monthAvailability.value);
const activeDetailsAvailability = computed(() => reportDetailsAvailability(activeTab.value === 'today' ? dayAvailabilityInput.value : monthAvailabilityInput.value));
const reversalInvoiceRows = computed(() => {
  const from = activeTab.value === 'today' ? dayStart(dayDate.value).getTime() : monthStart(selectedMonth.value).getTime();
  const to = activeTab.value === 'today'
    ? addDays(new Date(from), 1).getTime()
    : addDays(monthEnd(selectedMonth.value), 1).getTime();
  return history.value
    .filter(sale => sale.occurredAt >= from && sale.occurredAt < to)
    .reverse();
});
function availabilityMessagesFor(input: ReportAvailabilityInput, periodProfit: ReturnType<typeof salesEventProfit>, costWindow: ReportWindow): string[] {
  return reportAvailabilityIssues(input).map((issue: ReportAvailabilityIssue) => {
    switch (issue) {
      case 'base_failed': return 'تعذّر تحميل مصدر أساسي للتقرير.';
      case 'auxiliary_failed': return 'تعذّر تحميل مصدر مساعد للتقرير أو التحقق من حركات البيع.';
      case 'history_limit': return `وصل سجل المبيعات إلى حد التحميل (${num(HISTORY_LIMIT)} سجل)، لذلك قد تكون هناك فواتير لم تدخل في التحليل.`;
      case 'sales_costs_missing': {
        const missing = missingSalesCostsInWindow(history.value, costWindow);
        return `تكلفة ناقصة في ${num(missing)} فاتورة داخل الفترة المعروضة؛ المكسب والصافي معروضان حسب المسجل.`;
      }
      case 'sales_reversals': return periodProfit
        ? 'توجد مرتجعات أو إلغاءات. الملخص المؤرخ يعرض أثرها، والتفاصيل والمقارنات تظهر مع تنبيه عند اختلاف مصدرها.'
        : 'توجد مرتجعات أو إلغاءات، وتعذّر تحميل ملخص الحركة؛ تعرض الأقسام المتاحة مع توضيح النقص.';
      case 'sales_history_evidence_missing': return 'دليل بعض الفواتير غير مكتمل. تظل تفاصيل السجل والمقارنات معروضة مع تنبيه، ولا تُستبدل القيم المفقودة بصفر.';
      case 'repair_profit_missing': return 'بيانات تكلفة أو مكسب الصيانة غير مكتملة؛ صافي الصيانة معروض حسب المسجل ويحتاج مراجعة.';
    }
  });
}
const activeAvailabilityMessages = computed(() => {
  const input = activeTab.value === 'today' ? dayAvailabilityInput.value : monthAvailabilityInput.value;
  const messages = availabilityMessagesFor(input, eventProfit.value, activeTab.value === 'today' ? dayCostWindow.value : monthCostWindow.value);
  const settled = (activeTab.value === 'today' ? dayState.value : monthState.value) !== 'loading';
  if (settled && activeExpenses.value === null) {
    messages.push('بيانات المصاريف لم تصل؛ صافي الفترة متوقف على مصدر المصاريف.');
  }
  return messages;
});
const monthAvailabilityMessages = computed(() =>
  availabilityMessagesFor(monthAvailabilityInput.value, monthEventProfit.value, monthCostWindow.value),
);
const activeReversalNotice = computed(() => {
  const input = activeTab.value === 'today' ? dayAvailabilityInput.value : monthAvailabilityInput.value;
  return input.hasReturnsOrCancellations && activeDetailsAvailability.value === 'ready'
    ? 'الفترة تحتوي على مرتجعات أو إلغاءات. تفاصيل السجل أدناه تظل ظاهرة للمراجعة، وقد تختلف مجاميعها عن ملخص الحركة المؤرخ أعلاه.'
    : '';
});

// Event-date gross profit is separate because it is not reconciled to cash,
// inventory, repairs or expenses.
const dayEventTotals = ref<SalesFinancialEvents | null>(null);
const monthEventTotals = ref<SalesFinancialEvents | null>(null);
const dayEventState = ref<SourceState>('loading');
const monthEventState = ref<SourceState>('loading');
const dayEventDetails = ref<readonly SalesFinancialEventDetail[] | null>(null);
const dayEventDetailsState = ref<SourceState>('loading');
const monthEventDetails = ref<readonly SalesFinancialEventDetail[] | null>(null);
const monthEventDetailsState = ref<SourceState>('loading');
const eventTotals = computed(() => activeTab.value === 'today' ? dayEventTotals.value : monthEventTotals.value);
const eventState = computed(() => activeTab.value === 'today' ? dayEventState.value : monthEventState.value);
const activePeriodState = computed(() => activeTab.value === 'today' ? dayState.value : monthState.value);
const activeEventDetails = computed(() => activeTab.value === 'today' ? dayEventDetails.value : monthEventDetails.value);
const activeEventDetailsState = computed(() => activeTab.value === 'today' ? dayEventDetailsState.value : monthEventDetailsState.value);
const activeSalesEventBreakdown = computed(() => activeEventDetails.value ? salesEventBreakdown(activeEventDetails.value) : null);
const dayEventProfit = computed(() => dayEventState.value === 'ready' && dayEventTotals.value ? salesEventProfit(dayEventTotals.value) : null);
const monthEventProfit = computed(() => monthEventState.value === 'ready' && monthEventTotals.value ? salesEventProfit(monthEventTotals.value) : null);
const eventProfit = computed(() => activeTab.value === 'today' ? dayEventProfit.value : monthEventProfit.value);
const activeWalletFeesByEvent = computed(() => activeTab.value === 'today' ? dayWalletFeesByEvent.value : monthWalletFeesByEvent.value);



function categoryNameById(id: string, fallback = ''): string {
  if (id === 'svc') return 'خدمات وصيانة';
  if (id === 'uncategorized') return 'بدون تصنيف';
  const found = categories.value.find((c) => c.id === id);
  return found ? found.name : fallback || 'بدون تصنيف';
}

function isUsedCategory(catId: string | null): boolean {
  if (!catId) return false;
  if (catId === '01a14728-8400-7000-8000-000000000002' || catId === 'used') return true;
  const found = categories.value.find((c) => c.id === catId);
  return found?.kind === 'used' || (found?.name.includes('مستعمل') ?? false);
}

function userNameById(id: string, fallback = ''): string {
  const u = users.value.find((x) => x.id === id);
  return u ? u.displayName : fallback || id;
}

function weekdayName(dayIndex: number): string {
  // Jan 7, 2024 was a Sunday (0)
  return fmtDay(new Date(2024, 0, 7 + dayIndex));
}

const todayData = computed(() => {
  return todayReport(
    history.value,
    dayDate.value,
    (d) => fmtDay(d),
    isDayToday.value ? 'النهارده' : 'اليوم المختار',
  );
});

const maxWeekSalesMinor = computed(() =>
  Math.max(1, ...todayData.value.week.map((w) => w.salesMinor)),
);

const currentMonthRep = computed(() =>
  monthReport(history.value, nowDate.value, nowDate.value, {
    categoryNameById,
    isUsedCategory,
  }),
);

const currentMonthVsPrev = computed(() =>
  currentMonthRep.value.PT.salesMinor
    ? pct(currentMonthRep.value.T.salesMinor, currentMonthRep.value.PT.salesMinor)
    : null,
);

const monthRep = computed(() =>
  monthReport(history.value, selectedMonth.value, nowDate.value, {
    categoryNameById,
    isUsedCategory,
  }),
);

// These screens display comparisons as well as the selected period. Guard a
// conservative window that includes those comparisons, not just the selected
// day/month. A sale in the window can also be changed by a later reversal.
const dayGuardWindows = computed<readonly ReportWindow[]>(() => [
  { from: addDays(dayStart(dayDate.value), -6).getTime(), to: addDays(dayStart(dayDate.value), 1).getTime() },
  { from: dayStart(currentMonthRep.value.P.from).getTime(), to: addDays(monthEnd(nowDate.value), 1).getTime() },
]);
const monthGuardWindow = computed<ReportWindow>(() => {
  const report = monthRep.value;
  const to = addDays(monthEnd(selectedMonth.value), 1).getTime();
  // Month trend/rank uses historical sale months. A cancelled-only month may
  // disappear from byMonth(), so include all loaded earlier sale dates.
  const earlierSales = history.value.filter(s => s.occurredAt < to).map(s => s.occurredAt);
  return { from: Math.min(dayStart(report.Y.from).getTime(), dayStart(report.P.from).getTime(), dayStart(report.from).getTime(), ...earlierSales), to };
});

let dayReversalRequest = 0;
let monthReversalRequest = 0;
watch(dayGuardWindows, async (windows) => {
  const request = ++dayReversalRequest;
  dayReversalState.value = 'loading';
  try {
    const found = await Promise.all(windows.map(window => reportWindowHasReversals(window, salesFinancialEvents)));
    if (request === dayReversalRequest) { dayReversals.value = found.some(Boolean); dayReversalState.value = 'ready'; }
  } catch {
    if (request === dayReversalRequest) dayReversalState.value = 'failed';
  }
}, { immediate: true, flush: 'sync' });
watch(monthGuardWindow, async (window) => {
  const request = ++monthReversalRequest;
  monthReversalState.value = 'loading';
  try {
    const found = await reportWindowHasReversals(window, salesFinancialEvents);
    if (request === monthReversalRequest) { monthReversals.value = found; monthReversalState.value = 'ready'; }
  } catch {
    if (request === monthReversalRequest) monthReversalState.value = 'failed';
  }
}, { immediate: true, flush: 'sync' });

const showInvoiceLedger = computed(() =>
  activeAvailability.value !== 'ready' && activeDetailsAvailability.value === 'ready',
);
const reportCategories = computed<readonly ReportsCategory[]>(() =>
  reportsCategories(activeTab.value, { showInvoiceLedger: showInvoiceLedger.value }),
);
const activeCategoryId = computed(() =>
  reportsCategoryOf(reportCategories.value, activeSection.value),
);
const activeCategorySections = computed(() =>
  reportCategories.value.find(category => category.id === activeCategoryId.value)?.sections ?? [],
);
function pickReportCategory(id: ReportsCategory['id']): void {
  const first = reportCategories.value.find(category => category.id === id)?.sections[0];
  if (first) scrollToReportSection(first.id);
}
// طلب المالك (2027-01-01): الصفحة كاملة ورا بعض، والاختيارات الأساسية
// توصّل لمكان القسم في الصفحة على طول بدل ما تخفي الباقي.
function sectionVisible(id: ReportsSectionId): boolean {
  return reportCategories.value.some(category =>
    category.sections.some(section => section.id === id),
  );
}
function scrollToReportSection(id: ReportsSectionId): void {
  activeSection.value = id;
  requestAnimationFrame(() => {
    document
      .querySelector(`[data-reports-panel="${id}"]`)
      ?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  });
}
// تبديل اليوم/الشهر أو قفل سجل الفواتير ما يسيبش المحتوى فاضي.
watch([activeTab, showInvoiceLedger], () => {
  activeSection.value = resolveReportsSection(
    activeTab.value,
    reportCategories.value,
    activeSection.value,
  );
});

const allMonthsAsc = computed(() => byMonth(history.value));
const allMonthsDesc = computed(() => [...allMonthsAsc.value].reverse());

const firstMonth = computed(() => {
  const first = allMonthsAsc.value[0];
  return first ? first.from : monthStart(nowDate.value);
});

const atFirstMonth = computed(
  () => monthRep.value.from.getTime() <= firstMonth.value.getTime(),
);
const atLastMonth = computed(() =>
  sameMonth(monthRep.value.from, dayStart(nowDate.value)),
);

const monthTitle = computed(
  () =>
    `${fmtMonth(monthRep.value.from)}${monthRep.value.live ? ' (لحد النهارده)' : ''}`,
);

const vsPrevLabel = computed(() =>
  monthRep.value.P.live
    ? `نفس الوقت من ${monthName(monthRep.value.P.from)}`
    : monthName(monthRep.value.P.from),
);

const vsYearLabel = computed(() =>
  monthRep.value.Y.live
    ? `نفس الوقت من ${fmtMonth(monthRep.value.Y.from)}`
    : fmtMonth(monthRep.value.Y.from),
);

const chSales = computed(() =>
  monthRep.value.PT.salesMinor
    ? pct(monthRep.value.T.salesMinor, monthRep.value.PT.salesMinor)
    : null,
);

const chProfit = computed(() =>
  monthRep.value.PT.profitMinor
    ? pct(monthRep.value.T.profitMinor, monthRep.value.PT.profitMinor)
    : null,
);

const chYoy = computed(() =>
  monthRep.value.YT && monthRep.value.YT.salesMinor
    ? pct(monthRep.value.T.salesMinor, monthRep.value.YT.salesMinor)
    : null,
);

const monthMarginPct = computed(() =>
  monthRep.value.T.salesMinor
    ? Math.round((monthRep.value.T.profitMinor / monthRep.value.T.salesMinor) * 100)
    : 0,
);

const monthRating = computed(() =>
  rateMonthVerdict(monthRep.value.verdict, monthRep.value.rank, monthRep.value.of),
);

const verdictText = computed(() => {
  const R = monthRep.value;
  const map: Record<typeof R.verdict.key, string> = {
    best: `أحسن شهر في آخر ${nMonthsLabel(R.of)}`,
    top3: `من أحسن 3 شهور في آخر ${nMonthsLabel(R.of)}: ترتيبه ${num(R.rank ?? 1)}`,
    low3: `من أضعف 3 شهور في آخر ${nMonthsLabel(R.of)}: ترتيبه ${num(R.rank ?? 1)}`,
    mid: `شهر متوسط: ترتيبه ${num(R.rank ?? 1)} من ${num(R.of)}`,
    early: 'لسه بدري نحكم على الشهر ده',
    few: 'مفيش شهور كفاية قبله نقارن بيها',
  };
  return map[R.verdict.key];
});

function notePrefixText(n: EvaluationNote): string {
  const near = (ch: number) => Math.abs(ch) < EVALUATION_THRESHOLDS.sales;
  switch (n.key) {
    case 'sales':
      return n.ch === null
        ? 'مفيش شهر قبله في السجل نقارن بيه'
        : near(n.ch)
          ? `المبيعات قريبة من ${vsPrevLabel.value}`
          : `المبيعات ${n.ch > 0 ? 'زادت' : 'قلّت'} ${num(Math.abs(n.ch))}% عن ${vsPrevLabel.value}`;
    case 'yoy':
      return n.ch === null || near(n.ch)
        ? `قريبة من ${vsYearLabel.value}`
        : `${n.ch > 0 ? 'وزادت' : 'وقلّت'} ${num(Math.abs(n.ch))}% عن ${vsYearLabel.value}`;
    case 'margin':
      return `هامش المكسب ${n.now > n.before ? 'طلع' : 'نزل'} من ${num(n.before)}% لـ ${num(n.now)}%${
        n.mix
          ? `، لأن الموبايلات بقت ${num(n.mix.now)}% من المبيعات (كانت ${num(n.mix.before)}%)`
          : ''
      }`;
    case 'avg':
      return `متوسط الفاتورة ${n.ch > 0 ? 'زاد' : 'قلّ'} ${num(Math.abs(n.ch))}%: بقى ${money(n.nowMinor)}`;
    case 'catUp':
      return `مبيعات «${categoryNameById(n.id, n.name)}» زادت ${num(n.ch)}%`;
    case 'catDown':
      return `مبيعات «${categoryNameById(n.id, n.name)}» قلّت ${num(Math.abs(n.ch))}%`;
    case 'disc':
      return `الخصومات زادت: ${money(n.nowMinor)} (كانت ${money(n.beforeMinor)})`;
    case 'credit':
      return `الآجل زاد: ${money(n.nowMinor)} (كان ${money(n.beforeMinor)})، يعني فلوس لسه برّه المحل`;
    case 'top':
      return 'أكتر صنف جاب فلوس: ';
    case 'bestDay':
      return `أعلى يوم: ${fmtDayDate(n.day)} (${money(n.salesMinor)})`;
    case 'weekdays':
      return `${weekdayName(n.days[0])} و${weekdayName(n.days[1])} عملوا ${num(n.share)}% من المبيعات`;
    case 'seller':
      return `${userNameById(n.id, n.name)} عمل ${num(n.share)}% من المبيعات`;
  }
}

interface CalendarDayCol {
  readonly date: Date;
  readonly iso: string;
  readonly dayNum: number;
  readonly active: boolean;
  readonly salesMinor: number;
  readonly isBest: boolean;
  readonly heightPct: number;
}

const monthDailyColumns = computed<CalendarDayCol[]>(() => {
  const R = monthRep.value;
  const byIso = new Map(R.days.map((x) => [x.iso, x]));
  const maxD = Math.max(1, ...R.days.map((x) => x.salesMinor));
  const best = R.days.reduce<(typeof R.days)[number] | undefined>(
    (a, x) => (!a || x.salesMinor > a.salesMinor ? x : a),
    R.days[0],
  );
  const cols: CalendarDayCol[] = [];
  for (let d = R.from; d.getTime() <= R.last.getTime(); d = addDays(d, 1)) {
    const iso = isoDay(d);
    const x = byIso.get(iso);
    if (x) {
      const isBest = Boolean(best && x.iso === best.iso && x.salesMinor > 0);
      cols.push({
        date: d,
        iso,
        dayNum: d.getDate(),
        active: true,
        salesMinor: x.salesMinor,
        isBest,
        heightPct: Math.max(2, Math.round((x.salesMinor / maxD) * 100)),
      });
    } else {
      cols.push({
        date: d,
        iso,
        dayNum: d.getDate(),
        active: false,
        salesMinor: 0,
        isBest: false,
        heightPct: 6,
      });
    }
  }
  return cols;
});

const totalCatsSalesMinor = computed(() =>
  monthRep.value.cats.reduce((a, e) => a + e.salesMinor, 0),
);

function sharePct(v: number, tot: number): number {
  return tot > 0 ? Math.round((v / tot) * 100) : 0;
}

const maxMonthBarMinor = computed(() => {
  const R = monthRep.value;
  return Math.max(
    1,
    ...R.months.map((m) =>
      m.live && R.projectionMinor ? R.projectionMinor : m.salesMinor,
    ),
  );
});

const monthsTableRows = computed(() => {
  const R = monthRep.value;
  const allM = allMonthsAsc.value;
  const prevOf = new Map(allM.map((m, i) => [m.key, i > 0 ? allM[i - 1] : undefined]));
  return [...R.months].reverse().map((m) => {
    const prevM = prevOf.get(m.key);
    const ch = m.live
      ? chSales.value
      : prevM && prevM.salesMinor > 0
        ? pct(m.salesMinor, prevM.salesMinor)
        : null;
    const hasPrev = Boolean(prevM || m.live);
    const margin = m.salesMinor ? Math.round((m.profitMinor / m.salesMinor) * 100) : 0;
    return {
      ...m,
      ch,
      hasPrev,
      margin,
      // مكسب كل شهر بيتحكم فيه شهره هو، مش تاريخ المحل كله.
      costsComplete: salesCostsCompleteInWindow(history.value, {
        from: m.from.getTime(),
        to: addDays(monthEnd(m.from), 1).getTime(),
      }),
    };
  });
});

// Today services & drawer helpers
const todayServicesCount = computed(() => {
  const wCount = todayWallets.value?.servicesWindow.servicesCount ?? 0;
  const rCount = todayRepairs.value?.combined.deliveredCount ?? 0;
  return wCount + rCount;
});

const todayServicesFeeMinor = computed(
  () => dayWalletFeesByEvent.value ?? 0,
);

const todayHardwareRevenueMinor = computed(
  () => todayRepairs.value?.hardware.totalRevenueMinor ?? 0,
);

const todaySoftwareRevenueMinor = computed(
  () => todayRepairs.value?.software.totalRevenueMinor ?? 0,
);

// --- كل اللي حصل النهارده، وتقييمه في كلمة (`ADR-047`) ---------------------
//
// The tab used to answer «كام بعت» only. The owner asked for the whole shop:
// goods, repairs, software, wallet commissions and the expenses that left it —
// then one word for the day, the way he would say it himself.
const todayGoodsProfitMinor = computed(() => todayData.value.profitMinor);

const todayServicesProfitMinor = computed(() => {
  const repairs = todayRepairs.value;
  if (!repairs) return null;
  if (repairs.hardware.netProfitMinor === null || repairs.software.netProfitMinor === null) {
    return null;
  }
  return (
    repairs.hardware.netProfitMinor + repairs.software.netProfitMinor
  );
});

/** Services profit as recorded: final net, else the recorded profit. */
const todayServicesRecordedProfitMinor = computed(() => {
  const repairs = todayRepairs.value;
  if (!repairs) return null;
  const hardware = repairs.hardware.netProfitMinor ?? repairs.hardware.recordedProfitMinor;
  const software = repairs.software.netProfitMinor ?? repairs.software.recordedProfitMinor;
  if (hardware == null || software == null) return null;
  return hardware + software;
});

const todayExpensesMinor = computed(() => todayExpenses.value?.totalMinor ?? 0);
const todayDrawerExpensesMinor = computed(() => todayExpenses.value?.drawerMinor ?? 0);
const todayOutsideExpensesMinor = computed(() => todayExpenses.value?.outsideMinor ?? 0);

const todayLegacyNetReady = computed(() =>
  daySalesCostsComplete.value &&
  dayState.value === 'ready' &&
  todayServicesProfitMinor.value !== null &&
  dayWalletFeesByEvent.value !== null &&
  todayExpenses.value !== null,
);

const todayRating = computed(() =>
  rateDay({
    salesMinor: todayData.value.salesMinor,
    goodsProfitMinor: todayGoodsProfitMinor.value,
    servicesProfitMinor: todayServicesRecordedProfitMinor.value,
    walletFeesMinor: todayServicesFeeMinor.value,
    expensesMinor: todayExpensesMinor.value,
    invoices: todayData.value.invoices,
    vsYesterday: todayData.value.vsYesterday,
  }),
);


/** One line that says the same thing as the word, in money. */
const todayRatingLine = computed(() => {
  const net = dayTopNetMinor.value;
  if (net === null) {
    return `صافي اليوم متوقف على مصدر ناقص: ${todayNetBlockerText.value}.`;
  }
  const r = todayRating.value;
  if (r.idle && !dayNetRecorded.value) return 'لسه مفيش حركة النهارده — التقييم بيبدأ أول ما تبيع أو تستلم شغل';
  const recorded = dayNetRecorded.value ? ' حسب المسجل' : '';
  const warning = !daySalesCostsComplete.value && baseState.value === 'ready'
    ? ' — تكلفة ناقصة في فاتورة مباعة النهارده'
    : '';
  if (net < 0) {
    return `صافي النهارده${recorded} ${money(net)} — المصاريف سبقت المكسب${warning}`;
  }
  return `صافي النهارده${recorded} ${money(net)} بعد ${money(todayExpensesMinor.value)} مصاريف${warning}`;
});

const dayEventSummaryReady = computed(() => {
  const repairs = todayRepairs.value;
  return dayState.value === 'ready' &&
    dayEventState.value === 'ready' &&
    dayEventProfit.value !== null &&
    dayWalletFeesByEvent.value !== null &&
    todayExpenses.value !== null &&
    repairs !== null &&
    repairs.hardware.netProfitMinor !== null &&
    repairs.software.netProfitMinor !== null;
});

const todayRepairNetBlockers = computed(() => {
  const repairs = todayRepairs.value;
  if (!repairs) return null;
  return repairNetProfitBlockers([repairs.hardware, repairs.software]);
});
const todayNetBlockerText = computed(() => {
  const reasons: string[] = [];
  const blockers = todayRepairNetBlockers.value;
  if (dayState.value === 'failed') reasons.push('تعذر تحميل بيانات اليوم');
  if (baseState.value !== 'ready') reasons.push('مصدر التقرير الأساسي لم يصل بعد');
  else if (!daySalesCostsComplete.value) reasons.push(`تكلفة ناقصة في ${num(missingSalesCostsInWindow(history.value, dayCostWindow.value))} فاتورة داخل اليوم`);
  if (todayRepairs.value === null) reasons.push('بيانات الصيانة لم تصل بعد');
  if (dayWalletFeesByEvent.value === null) reasons.push('رسوم المحافظ لم تصل بعد');
  if (todayExpenses.value === null) reasons.push('بيانات المصروفات لم تصل بعد');
  if (blockers && blockers.unavailableBuckets > 0) {
    const parts: string[] = [];
    if (blockers.pendingPartsCount > 0) parts.push(`تسوية قطع معلقة: ${num(blockers.pendingPartsCount)}`);
    if (blockers.unresolvedRefundCount > 0) parts.push(`استرداد معلّق: ${num(blockers.unresolvedRefundCount)}`);
    reasons.push(parts.length > 0 ? parts.join('، ') : 'بيانات مكسب الصيانة غير مكتملة');
  }
  return reasons.length > 0 ? reasons.join('، ') : 'بيانات اليوم لسه بتتحمّل';
});

const dayRecordedNet = computed<number | null>(() => {
  const repairs = todayRepairs.value;
  const goods = dayEventProfit.value;
  const fees = dayWalletFeesByEvent.value;
  const expenses = todayExpenses.value;
  if (dayState.value !== 'ready' || dayEventState.value !== 'ready' || !repairs || !goods || fees === null || !expenses) return null;
  const hardware = repairs.hardware.netProfitMinor ?? repairs.hardware.recordedProfitMinor;
  const software = repairs.software.netProfitMinor ?? repairs.software.recordedProfitMinor;
  if (hardware == null || software == null) return null;
  return recordedDayNet([goods.grossProfitMinor, hardware, software, fees, -expenses.totalMinor]);
});

const dayEventRating = computed(() => {
  if (!dayEventSummaryReady.value || !dayEventTotals.value || !dayEventProfit.value) return null;
  const repairs = todayRepairs.value;
  if (!repairs) return null;
  return rateDay({
    salesMinor: dayEventProfit.value.netSalesMinor,
    goodsProfitMinor: dayEventProfit.value.grossProfitMinor,
    servicesProfitMinor: repairs.hardware.netProfitMinor! + repairs.software.netProfitMinor!,
    walletFeesMinor: dayWalletFeesByEvent.value!,
    expensesMinor: todayExpensesMinor.value,
    invoices: dayEventTotals.value.saleCount,
    vsYesterday: null,
  });
});

const canSendDailySummary = computed(() =>
  dayAvailability.value === 'ready' || dayEventRating.value !== null || dayRecordedNet.value !== null,
);

const currentShiftNumber = computed(
  () =>
    shiftState.value?.openShift?.shift.shiftNumber ??
    shiftState.value?.lastClosedShift?.shiftNumber ??
    1,
);

const monthHardwareRevenueMinor = computed(
  () => monthRepairs.value?.hardware.totalRevenueMinor ?? 0,
);

const monthSoftwareRevenueMinor = computed(
  () => monthRepairs.value?.software.totalRevenueMinor ?? 0,
);

const monthWalletFeesMinor = computed(
  () => monthWalletFeesByEvent.value ?? 0,
);

const monthExpensesMinor = computed(() => monthExpenses.value?.totalMinor ?? 0);
const monthRepairNetBlockers = computed(() => {
  const repairs = monthRepairs.value;
  if (!repairs) return null;
  return repairNetProfitBlockers([repairs.hardware, repairs.software]);
});
const monthRepairNetBlockerText = computed(() => {
  const blockers = monthRepairNetBlockers.value;
  const reasons: string[] = [];
  if (baseState.value !== 'ready') reasons.push('مصدر التقرير الأساسي لم يصل بعد');
  else if (!monthSalesCostsComplete.value) reasons.push(`تكلفة ناقصة في ${num(missingSalesCostsInWindow(history.value, monthCostWindow.value))} فاتورة داخل الشهر`);
  if (monthState.value === 'failed') reasons.push('تعذر تحميل بيانات الشهر');
  if (monthRepairs.value === null) reasons.push('بيانات الصيانة لم تصل بعد');
  if (monthWalletFeesByEvent.value === null) reasons.push('رسوم المحافظ لم تصل بعد');
  if (monthExpenses.value === null) reasons.push('بيانات المصروفات لم تصل بعد');
  if (blockers && blockers.unavailableBuckets > 0) {
    const parts: string[] = [];
    if (blockers.pendingPartsCount > 0) {
      parts.push(`تسوية قطع معلقة: ${num(blockers.pendingPartsCount)}`);
    }
    if (blockers.unresolvedRefundCount > 0) {
      parts.push(`استرداد معلّق: ${num(blockers.unresolvedRefundCount)}`);
    }
    reasons.push(parts.length > 0 ? parts.join('، ') : 'بيانات مكسب الصيانة غير مكتملة');
  }
  return reasons.length > 0 ? reasons.join('، ') : 'بيانات الشهر لسه بتتحمّل';
});

/**
 * What the month made after the money that left it (`ADR-047`). Like the
 * day, a repair bucket whose final net is still open (pending parts or an
 * unresolved refund) contributes its recorded profit and the result is
 * labelled «حسب المسجل» instead of the month net disappearing. A sale
 * with no recorded cost does the same (owner, 2026-12-31): the recorded
 * profit shows with a «تكلفة ناقصة» warning, never «غير محسوم». Only a
 * source that never loaded keeps the net null.
 */
const monthNet = computed(() => {
  if (baseState.value !== 'ready' || monthState.value !== 'ready') return null;
  return periodNetProfit({
    goodsProfitMinor: monthRep.value.T.profitMinor,
    hardware: monthRepairs.value?.hardware,
    software: monthRepairs.value?.software,
    walletFeesMinor: monthWalletFeesByEvent.value,
    expensesMinor: monthExpenses.value?.totalMinor,
    goodsCostsComplete: monthSalesCostsComplete.value,
  });
});
const monthNetMinor = computed(() => monthNet.value?.netMinor ?? null);
const monthNetRecorded = computed(() => monthNet.value?.recorded ?? false);

/**
 * Day net from the loaded sources alone, recorded profit included — the
 * last fallback so a missing cost or an open repair bucket never hides
 * the day's net behind «غير محسوم» (owner, 2026-12-31).
 */
const dayPeriodNet = computed(() => {
  if (baseState.value !== 'ready' || dayState.value !== 'ready') return null;
  return periodNetProfit({
    goodsProfitMinor: todayData.value.profitMinor,
    hardware: todayRepairs.value?.hardware,
    software: todayRepairs.value?.software,
    walletFeesMinor: dayWalletFeesByEvent.value,
    expensesMinor: todayExpenses.value?.totalMinor,
    goodsCostsComplete: daySalesCostsComplete.value,
  });
});

/**
 * One day breakdown for the top panel, summary and KPI cards. The normal
 * period sources win; dated-event sources are only the fallback when the
 * normal day source has not loaded. Either way the rows shown sum to the
 * same total profit and net profit.
 */
const dayProfitBreakdown = computed(() => {
  if (dayPeriodNet.value) return dayPeriodNet.value;
  if (!dayEventProfit.value || !todayRepairs.value) return null;
  return periodNetProfit({
    goodsProfitMinor: dayEventProfit.value.grossProfitMinor,
    hardware: todayRepairs.value.hardware,
    software: todayRepairs.value.software,
    walletFeesMinor: dayWalletFeesByEvent.value,
    expensesMinor: todayExpenses.value?.totalMinor,
    goodsCostsComplete: daySalesCostsComplete.value,
  });
});
const dayTopNetMinor = computed<number | null>(() => dayProfitBreakdown.value?.netMinor ?? null);
/** «حسب المسجل» whenever the shown day net is not the final legacy net. */
const dayNetRecorded = computed(() =>
  dayTopNetMinor.value !== null && !todayLegacyNetReady.value,
);


// تصور ChatGPT اللي اختاره المالك (2027-01-01): كارت مالي واحد للفترة
// المختارة + توزيع المكسب بأشرطة + 3 كروت صغيرة، من غير تكرار.
const activeBreakdown = computed(() =>
  activeTab.value === 'today' ? dayProfitBreakdown.value : monthNet.value,
);
const activeSalesMinor = computed(() =>
  activeTab.value === 'today' ? todayData.value.salesMinor : monthRep.value.T.salesMinor,
);
const activeInvoices = computed(() =>
  activeTab.value === 'today' ? todayData.value.invoices : monthRep.value.T.invoices,
);
const avgInvoiceMinor = computed(() =>
  activeInvoices.value > 0 ? Math.round(activeSalesMinor.value / activeInvoices.value) : null,
);
const profitDistribution = computed(() => {
  const b = activeBreakdown.value;
  if (!b) return [];
  const rows = [
    { key: 'goods', label: 'مكسب البضاعة', value: b.goodsProfitMinor },
    { key: 'hardware', label: 'مكسب الصيانة', value: b.hardwareProfitMinor },
    { key: 'software', label: 'مكسب السوفت وير', value: b.softwareProfitMinor },
    { key: 'wallet', label: 'عمولات المحافظ', value: b.walletFeesMinor },
  ];
  const max = Math.max(1, ...rows.map(r => Math.abs(r.value)));
  return rows.map(r => ({ ...r, pct: Math.round((Math.abs(r.value) / max) * 100) }));
});
const activePeriodLine = computed(() =>
  activeTab.value === 'today'
    ? `الفترة المعروضة: ${fmtLong(dayDate.value)}`
    : `الفترة المعروضة: ${monthTitle.value}`,
);

const smartAlerts = computed(() =>
  buildSmartAlertsBundle({
    shortages: shortagesData.value,
    repairTickets: todayRepairs.value?.tickets ?? [],
    posProducts: posProducts.value,
    units: allUnits.value,
    salesHistory: history.value,
    now: dayDate.value,
  }),
);

const dailyWhatsAppSummaryText = computed(() => {
  if (dayAvailability.value !== 'ready' && !dayEventRating.value && dayRecordedNet.value !== null && dayEventProfit.value && todayRepairs.value) {
    const repairs = todayRepairs.value;
    const hardware = repairs.hardware.netProfitMinor ?? repairs.hardware.recordedProfitMinor;
    const software = repairs.software.netProfitMinor ?? repairs.software.recordedProfitMinor;
    return [
      `ملخص اليوم حسب المسجل: ${fmtLong(dayDate.value)}، ${appearance.shopName || 'المحل'}`,
      `صافي مبيعات البضاعة: ${money(dayEventProfit.value.netSalesMinor)}.`,
      `مجمل مكسب البضاعة: ${money(dayEventProfit.value.grossProfitMinor)}.`,
      `مكسب الصيانة حسب المسجل: ${hardware == null ? 'لا يوجد مكسب مسجل' : money(hardware)}.`,
      `مكسب السوفت وير حسب المسجل: ${software == null ? 'لا يوجد مكسب مسجل' : money(software)}.`,
      `عمولات المحافظ: ${money(dayWalletFeesByEvent.value!)}.`,
      ...(dayProfitBreakdown.value ? [`المكسب الكلي: ${money(dayProfitBreakdown.value.totalProfitMinor)}.`] : []),
      `المصاريف الكلية اليوم: ${money(todayExpensesMinor.value)}.`,
      `صافي المكسب اليوم حسب المسجل: ${money(dayRecordedNet.value)}.`,
      `تسويات القطع المعلقة: ${(repairs.hardware.pendingPartsCount ?? 0) + (repairs.software.pendingPartsCount ?? 0)}، والاستردادات المعلقة: ${repairs.hardware.unresolvedRefundCount + repairs.software.unresolvedRefundCount}.`,
      'الأرقام قد تتغير بعد المراجعة، والتقييم النهائي غير مكتمل. لم تتم مطابقة النقدية والمخزون.',
    ].join('\n');
  }
  if (dayAvailability.value !== 'ready' && dayEventRating.value && dayEventTotals.value && dayEventProfit.value && todayRepairs.value) {
    const expensesText = `المصاريف الكلية اليوم: ${money(todayExpensesMinor.value)}.`;
    return [
      `ملخص اليوم حسب تاريخ الحركة: ${fmtLong(dayDate.value)}، ${appearance.shopName || 'المحل'}`,
      `فواتير أصلية: ${num(dayEventTotals.value.saleCount)} بإجمالي ${money(dayEventTotals.value.saleTotalMinor)}.`,
      `المرتجعات: ${num(dayEventTotals.value.returnCount)} بإجمالي ${money(dayEventTotals.value.refundMinor)}.`,
      `الإلغاءات: ${num(dayEventTotals.value.cancellationCount)} بإجمالي ${money(dayEventTotals.value.cancelledTotalMinor)}.`,
      `صافي مبيعات البضاعة: ${money(dayEventProfit.value.netSalesMinor)}.`,
      `مجمل مكسب البضاعة التقديري: ${money(dayEventProfit.value.grossProfitMinor)}.`,
      `صافي الصيانة: ${money(todayRepairs.value.hardware.netProfitMinor!)}.`,
      `صافي السوفت وير: ${money(todayRepairs.value.software.netProfitMinor!)}.`,
      `عمولات المحافظ: ${money(dayWalletFeesByEvent.value!)}.`,
      ...(dayProfitBreakdown.value ? [`المكسب الكلي: ${money(dayProfitBreakdown.value.totalProfitMinor)}.`] : []),
      expensesText,
      `صافي المكسب اليوم: ${money(dayEventRating.value.netMinor)}.`,
      `التقييم: ${dayEventRating.value.word}.`,
      'هذا ملخص تقديري حسب تاريخ الحركة، وليس مطابقة للنقدية أو المخزون. مقارنة الأداء وتفاصيل المنتجات وطرق الدفع تحتاج مراجعة مستقلة.',
    ].join('\n');
  }
  return formatDailyWhatsAppSummary({
    shopName: appearance.shopName || 'موبايل ستور',
    date: dayDate.value,
    shiftNumber: currentShiftNumber.value,
    salesMinor: todayData.value.salesMinor,
    invoicesCount: todayData.value.invoices,
    goodsProfitMinor: todayData.value.profitMinor,
    hardwareRevenueMinor: todayHardwareRevenueMinor.value,
    softwareRevenueMinor: todaySoftwareRevenueMinor.value,
    walletFeesMinor: todayServicesFeeMinor.value,
    hardwareProfitMinor: dayProfitBreakdown.value?.hardwareProfitMinor ?? null,
    softwareProfitMinor: dayProfitBreakdown.value?.softwareProfitMinor ?? null,
    totalProfitMinor: dayProfitBreakdown.value?.totalProfitMinor ?? null,
    expensesMinor: dayProfitBreakdown.value?.expensesMinor ?? null,
    netProfitMinor: dayProfitBreakdown.value?.netMinor ?? null,
    expectedDrawerCashMinor: null,
    alerts: smartAlerts.value,
  });
});

async function sendDailySummaryWhatsApp(): Promise<void> {
  if (!canSendDailySummary.value) return;
  showWaSummaryPreview.value = true;
  activeSection.value = 'day-overview';
  const msg = dailyWhatsAppSummaryText.value;
  // Open first: the browser door is clicked synchronously inside the call,
  // so the popup blocker still sees the click. The copy is awaited and its
  // real result is what the toast claims — never «اتنسخ» on hope.
  const outcomePromise = openWhatsAppChat({
    phone: appearance.ownerWhatsapp,
    message: msg,
    kind: 'owner_summary',
    reference: fmtLong(dayDate.value),
    owner: true,
  });
  const copied = await copyWhatsAppMessage(msg);
  const outcome = await outcomePromise;
  const copyNote = copied
    ? 'والنص الكامل اتنسخ للصق اليدوي.'
    : 'والنص ما اتنسخش — انسخه يدويًا من المعاينة.';
  toast(
    outcome.ok
      ? `ملخص اليوم للمالك: ${outcome.note}${outcome.truncated ? ' النص الكامل في المعاينة.' : ''} ${copyNote}`
      : `${outcome.note} المعاينة جاهزة ${copyNote}`,
    outcome.ok ? 'ok' : 'err',
    outcome.ok ? 3500 : 6000
  );
}

async function sendOverdueRepairWhatsApp(customerName: string, customerPhone: string, deviceName: string, ticketNo: string, isReady: boolean): Promise<void> {
  const msg = isReady
    ? `أهلاً ${customerName}، نذكرك إن جهازك (${deviceName} — تذكرة ${ticketNo}) جاهز للاستلام في ${appearance.shopName || 'المحل'}.`
    : `أهلاً ${customerName}، بخصوص جهازك (${deviceName} — تذكرة ${ticketNo}) في ${appearance.shopName || 'المحل'}، جاري استكمال الصيانة وهنبلغك فور انتهاء العمل.`;
  const outcome = await openWhatsAppChat({
    phone: customerPhone,
    message: msg,
    kind: 'overdue',
    reference: ticketNo,
  });
  // Success only when the conversation actually opened — an invalid number
  // or a blocked window must never read as «العميل اتبلغ».
  toast(
    outcome.ok
      ? `واتساب للعميل ${customerName}: ${outcome.note}`
      : outcome.note,
    outcome.ok ? 'ok' : 'err',
    outcome.ok ? 2800 : 5000
  );
}

function setReportMonth(d: Date): void {
  const t = monthStart(nowDate.value);
  const f = firstMonth.value;
  const m = monthStart(d);
  selectedMonth.value =
    m.getTime() > t.getTime() ? t : m.getTime() < f.getTime() ? f : m;
  activeTab.value = 'month';
}

function shiftMonth(delta: -1 | 1): void {
  const m = selectedMonth.value;
  setReportMonth(new Date(m.getFullYear(), m.getMonth() + delta, 1));
}

function onMonthSelectChange(e: Event): void {
  const sel = e.target as HTMLSelectElement;
  const val = sel.value;
  sel.value = '';
  const match = /^(\d{4})-(\d{2})$/.exec(val);
  if (!match) return;
  const y = Number(match[1]);
  const mo = Number(match[2]);
  if (y && mo) {
    setReportMonth(new Date(y, mo - 1, 1));
  }
}

function pickMonthKey(key: string): void {
  const match = /^(\d{4})-(\d{2})$/.exec(key);
  if (!match) return;
  const y = Number(match[1]);
  const mo = Number(match[2]);
  if (y && mo) {
    setReportMonth(new Date(y, mo - 1, 1));
  }
}

function openCurrentMonthReport(): void {
  selectedMonth.value = monthStart(nowDate.value);
  activeTab.value = 'month';
}

function openDayInSales(iso: string): void {
  emit('openSalesDay', iso);
}

function openMonthInSales(): void {
  emit('openSalesMonth', monthKey(monthRep.value.from));
}

function onKeydown(e: KeyboardEvent): void {
  if (activeTab.value !== 'month') return;
  const tg = e.target as HTMLElement | null;
  const typing =
    tg &&
    (tg.tagName === 'INPUT' ||
      tg.tagName === 'SELECT' ||
      tg.tagName === 'TEXTAREA' ||
      tg.isContentEditable);
  if (typing || e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.key === 'ArrowRight') {
    e.preventDefault();
    shiftMonth(-1);
  } else if (e.key === 'ArrowLeft') {
    e.preventDefault();
    shiftMonth(1);
  }
}

/** The three money flows that are not sales lines, for one reported day. */
async function loadDayAuxiliary(day: Date): Promise<void> {
  const fromMs = dayStart(day).getTime();
  const toMs = addDays(dayStart(day), 1).getTime() - 1;
  const toMsExclusive = toMs + 1;
  const request = ++dayRequest;
  dayState.value = 'loading';
  todayRepairs.value = null;
  todayExpenses.value = null;
  todayWallets.value = null;
  dayEventState.value = 'loading';
  dayEventTotals.value = null;
  dayEventDetails.value = null;
  dayEventDetailsState.value = 'loading';
  todayWalletFeeEvents.value = null;
  showWaSummaryPreview.value = false;
  let receivedTotals: SalesFinancialEvents | null = null;
  let receivedDetails: readonly SalesFinancialEventDetail[] | null = null;
  const reconcileDetails = () => {
    if (request !== dayRequest || receivedDetails === null || receivedTotals === null) return;
    if (!financialEventDetailsMatchTotals(receivedDetails, receivedTotals)) {
      dayEventDetails.value = null;
      dayEventDetailsState.value = 'failed';
      reportError.value = 'تفاصيل الحركات لا تطابق إجماليات الفترة';
      return;
    }
    dayEventDetails.value = receivedDetails;
    dayEventDetailsState.value = 'ready';
  };
  const eventLoad = reportSource('حركات المبيعات', salesFinancialEvents(fromMs, toMsExclusive))
    .then(salesEvents => {
      if (request !== dayRequest) return;
      receivedTotals = salesEvents;
      dayEventTotals.value = salesEvents;
      dayEventState.value = 'ready';
      reconcileDetails();
    })
    .catch(error => {
      if (request !== dayRequest) return;
      dayEventTotals.value = null;
      dayEventState.value = 'failed';
      dayEventDetails.value = null;
      dayEventDetailsState.value = 'failed';
      const failure = sourceErrorParts(error);
      reportError.value = `${failure.source}: ${describeError(failure.cause)}`;
    });
  const detailsLoad = reportSource('تفاصيل حركات المبيعات', salesFinancialEventDetails(fromMs, toMsExclusive))
    .then(rows => {
      if (request !== dayRequest) return;
      receivedDetails = rows;
      reconcileDetails();
    })
    .catch(error => {
      if (request !== dayRequest) return;
      dayEventDetails.value = null;
      dayEventDetailsState.value = 'failed';
      const failure = sourceErrorParts(error);
      reportError.value = `${failure.source}: ${describeError(failure.cause)}`;
    });
  // Each source stands alone: one failing source (wallets, say) must not
  // null the repairs/expenses/fees that did arrive and take the period
  // net down with it. Missing pieces stay null and are named as blockers.
  const auxiliaryLoad = (async () => {
    const [wOv, rOv, eOv, feeEvents] = await Promise.allSettled([
      reportSource('المحافظ والخدمات', walletsOverview(fromMs, fromMs, toMs)),
      reportSource('الصيانة', repairsOverview({ fromTs: fromMs, toTs: toMs })),
      reportSource('المصاريف', expensesOverview(fromMs, toMs)),
      reportSource('حركات عمولات المحافظ', reportWalletFeeEvents(fromMs, toMsExclusive)),
    ]);
    if (request !== dayRequest) return;
    todayWallets.value = wOv.status === 'fulfilled' ? wOv.value : null;
    todayRepairs.value = rOv.status === 'fulfilled' ? rOv.value : null;
    todayExpenses.value = eOv.status === 'fulfilled' ? eOv.value : null;
    todayWalletFeeEvents.value = feeEvents.status === 'fulfilled' ? feeEvents.value : null;
    const failed = [wOv, rOv, eOv, feeEvents].find(r => r.status === 'rejected');
    if (failed?.status === 'rejected') {
      const failure = sourceErrorParts(failed.reason);
      reportError.value = `${failure.source}: ${describeError(failure.cause)}`;
    }
    dayState.value =
      todayRepairs.value !== null && todayExpenses.value !== null &&
      todayWalletFeeEvents.value !== null ? 'ready' : 'failed';
  })();
  await Promise.all([eventLoad, detailsLoad, auxiliaryLoad]);
}

/**
 * Pick the day the report reads.
 *
 * Today keeps the current time, so «من أول اليوم لحد دلوقتي» and the
 * «عن امبارح لنفس الساعة» comparison stay honest. Any other day is read as a
 * finished day, so yesterday's comparison is the whole of yesterday and not
 * just the same hour of a day that is already over.
 */
function setReportDay(iso: string): void {
  const picked = parseIsoDay(iso);
  if (picked === null) return;
  const today = new Date();
  dayDate.value = sameDay(picked, today)
    ? today
    : new Date(picked.getFullYear(), picked.getMonth(), picked.getDate(), 23, 59, 59, 999);
  activeTab.value = 'today';
  void loadDayAuxiliary(dayDate.value);
}


function financialEventDetailsMatchTotals(rows: readonly SalesFinancialEventDetail[], totals: SalesFinancialEvents): boolean {
  const docs = rows.filter(row => row.detailKind === 'document');
  const sum = (kind: SalesFinancialEventDetail['eventKind'], field: 'amountMinor' | 'costMinor' | 'damagedCostMinor') =>
    docs.filter(row => row.eventKind === kind).reduce((value, row) => value + (row[field] ?? 0), 0);
  return docs.filter(row => row.eventKind === 'sale').length === totals.saleCount
    && sum('sale', 'amountMinor') === totals.saleTotalMinor
    && sum('sale', 'costMinor') === totals.saleCostMinor
    && docs.filter(row => row.eventKind === 'return').length === totals.returnCount
    && sum('return', 'amountMinor') === totals.refundMinor
    && sum('return', 'costMinor') === totals.intactCostMinor
    && sum('return', 'damagedCostMinor') === totals.damagedCostMinor
    && docs.filter(row => row.eventKind === 'cancellation').length === totals.cancellationCount
    && sum('cancellation', 'amountMinor') === totals.cancelledTotalMinor
    && sum('cancellation', 'costMinor') === totals.cancelledCostMinor;
}

function eventKindLabel(kind: SalesFinancialEventDetail['eventKind']): string {
  return ({ sale: 'بيع أصلي', return: 'مرتجع', cancellation: 'إلغاء' })[kind];
}

function eventDetailKindLabel(kind: SalesFinancialEventDetail['detailKind']): string {
  return ({
    document: 'إجمالي المستند',
    line: 'بند',
    payment: 'دفعة مسجلة',
    payment_allocation: 'ربط دفعة المرتجع بمصدرها',
  })[kind];
}

async function loadMonthAuxiliary(monthDate: Date): Promise<void> {
  const fromMs = monthStart(monthDate).getTime();
  const toMs = addDays(monthEnd(monthDate), 1).getTime() - 1;
  const toMsExclusive = toMs + 1;
  const todayStartMs = dayStart(nowDate.value).getTime();
  const request = ++monthRequest;
  monthState.value = 'loading';
  monthRepairs.value = null;
  monthExpenses.value = null;
  monthWallets.value = null;
  monthEventState.value = 'loading';
  monthEventTotals.value = null;
  monthEventDetails.value = null;
  monthEventDetailsState.value = 'loading';
  monthWalletFeeEvents.value = null;
  let receivedTotals: SalesFinancialEvents | null = null;
  let receivedDetails: readonly SalesFinancialEventDetail[] | null = null;
  const reconcileDetails = () => {
    if (request !== monthRequest || receivedDetails === null || receivedTotals === null) return;
    if (!financialEventDetailsMatchTotals(receivedDetails, receivedTotals)) {
      monthEventDetails.value = null;
      monthEventDetailsState.value = 'failed';
      reportError.value = 'تفاصيل الحركات لا تطابق إجماليات الفترة';
      return;
    }
    monthEventDetails.value = receivedDetails;
    monthEventDetailsState.value = 'ready';
  };
  const eventLoad = reportSource('حركات المبيعات', salesFinancialEvents(fromMs, toMsExclusive))
    .then(salesEvents => {
      if (request !== monthRequest) return;
      receivedTotals = salesEvents;
      monthEventTotals.value = salesEvents;
      monthEventState.value = 'ready';
      reconcileDetails();
    })
    .catch(error => {
      if (request !== monthRequest) return;
      monthEventTotals.value = null;
      monthEventState.value = 'failed';
      monthEventDetails.value = null;
      monthEventDetailsState.value = 'failed';
      const failure = sourceErrorParts(error);
      reportError.value = `${failure.source}: ${describeError(failure.cause)}`;
    });
  const detailsLoad = reportSource('تفاصيل حركات المبيعات', salesFinancialEventDetails(fromMs, toMsExclusive))
    .then(rows => {
      if (request !== monthRequest) return;
      receivedDetails = rows;
      reconcileDetails();
    })
    .catch(error => {
      if (request !== monthRequest) return;
      monthEventDetails.value = null;
      monthEventDetailsState.value = 'failed';
      const failure = sourceErrorParts(error);
      reportError.value = `${failure.source}: ${describeError(failure.cause)}`;
    });
  // Same per-source isolation as the day: a wallets failure must not
  // erase a month net whose repairs/expenses/fees all arrived.
  const auxiliaryLoad = (async () => {
    const [wOv, rOv, eOv, feeEvents] = await Promise.allSettled([
      reportSource('المحافظ والخدمات', walletsOverview(todayStartMs, fromMs, toMs)),
      reportSource('الصيانة', repairsOverview({ fromTs: fromMs, toTs: toMs })),
      reportSource('المصاريف', expensesOverview(fromMs, toMs)),
      reportSource('حركات عمولات المحافظ', reportWalletFeeEvents(fromMs, toMsExclusive)),
    ]);
    if (request !== monthRequest) return;
    monthWallets.value = wOv.status === 'fulfilled' ? wOv.value : null;
    monthRepairs.value = rOv.status === 'fulfilled' ? rOv.value : null;
    monthExpenses.value = eOv.status === 'fulfilled' ? eOv.value : null;
    monthWalletFeeEvents.value = feeEvents.status === 'fulfilled' ? feeEvents.value : null;
    const failed = [wOv, rOv, eOv, feeEvents].find(r => r.status === 'rejected');
    if (failed?.status === 'rejected') {
      const failure = sourceErrorParts(failed.reason);
      reportError.value = `${failure.source}: ${describeError(failure.cause)}`;
    }
    monthState.value =
      monthRepairs.value !== null && monthExpenses.value !== null &&
      monthWalletFeeEvents.value !== null ? 'ready' : 'failed';
  })();
  await Promise.all([eventLoad, detailsLoad, auxiliaryLoad]);
}

function retryActiveEvents(): void {
  if (activeTab.value === 'today') void loadDayAuxiliary(dayDate.value);
  else void loadMonthAuxiliary(selectedMonth.value);
}

async function loadAll(): Promise<void> {
  baseState.value = 'loading';
  reportError.value = '';
  nowDate.value = new Date();
  const dayEventsLoad = loadDayAuxiliary(dayDate.value);
  const monthEventsLoad = loadMonthAuxiliary(selectedMonth.value);
  try {
    const [
      salesData,
      catsData,
      usersData,
      shiftData,
      shOv,
      posCat,
      unitsList,
    ] = await Promise.all([
      reportSource('المبيعات', listSalesHistory(HISTORY_LIMIT)),
      reportSource('التصنيفات', listCategories()),
      reportSource('المستخدمين', listUsers()),
      reportSource('الوردية', currentShiftSummary()),
      reportSource('النواقص', shortagesOverview()),
      reportSource('الأصناف', posCatalog()),
      reportSource('وحدات المخزون', listAllProductUnits()),
    ]);
    history.value = salesData;
    categories.value = catsData;
    users.value = usersData;
    shiftState.value = shiftData;
    shortagesData.value = shOv;
    posProducts.value = posCat.products;
    allUnits.value = unitsList;
    baseState.value = 'ready';
  } catch (err) {
    baseState.value = 'failed';
    const failure = sourceErrorParts(err);
    reportError.value = `${failure.source}: ${describeError(failure.cause)}`;
  }
  await Promise.all([dayEventsLoad, monthEventsLoad]);
}

watch(selectedMonth, (next) => {
  void loadMonthAuxiliary(next);
});

function exportCsv(): void {
  const R = monthRep.value;
  if (monthAvailability.value !== 'ready' || monthEventState.value === 'ready') {
    const totals = monthEventTotals.value;
    const profit = monthEventProfit.value;

    const escapeCsv = (value: unknown): string => {
      const raw = String(value ?? '');
      const safe = /^[=+\-@]/.test(raw) ? `'${raw}` : raw;
      return `"${safe.replaceAll('"', '""')}"`;
    };
    const eventRows: unknown[][] = [
      ['نوع السجل', 'البند', 'القيمة', 'ملاحظة'],
      ['ملخص حركة مؤرخ', 'الشهر', fmtMonth(selectedMonth.value), 'معاينة غير مراجعة'],
      ...monthAvailabilityMessages.value.map(message => ['تحذير التقرير', message, '', 'القيمة المعنية لم تُخفَ، راجع التنبيه']),
      ...(monthEventDetailsState.value === 'ready' ? [] : [['تفاصيل الحركة', 'غير متاحة', '', 'تعذر تحميل التفاصيل، لم نستبدلها بصفر']]),
      ['ملخص حركة مؤرخ', 'عدد فواتير البيع الأصلية', totals?.saleCount ?? '', totals ? 'حسب تاريخ البيع' : 'غير متاح: تعذر تحميل ملخص الحركة'],
      ['ملخص حركة مؤرخ', 'إجمالي فواتير البيع الأصلية بالجنيه', totals ? totals.saleTotalMinor / 100 : '', 'قبل المرتجعات والإلغاءات'],
      ['ملخص حركة مؤرخ', 'تكلفة فواتير البيع الأصلية بالجنيه', totals ? totals.saleCostMinor / 100 : '', 'حسب تكلفة مستند البيع'],
      ['ملخص حركة مؤرخ', 'عدد المرتجعات', totals?.returnCount ?? '', 'حسب تاريخ حركة المرتجع'],
      ['ملخص حركة مؤرخ', 'مبالغ المرتجعات بالجنيه', totals ? totals.refundMinor / 100 : '', 'حسب سجل المرتجعات'],
      ['ملخص حركة مؤرخ', 'تكلفة المرتجع السليم بالجنيه', totals ? totals.intactCostMinor / 100 : '', 'تعود للمخزون وفق السجل'],
      ['ملخص حركة مؤرخ', 'تكلفة المرتجع التالف بالجنيه', totals ? totals.damagedCostMinor / 100 : '', 'لا تعود للمخزون'],
      ['ملخص حركة مؤرخ', 'عدد الإلغاءات', totals?.cancellationCount ?? '', 'حسب تاريخ حركة الإلغاء'],
      ['ملخص حركة مؤرخ', 'مبالغ الإلغاءات بالجنيه', totals ? totals.cancelledTotalMinor / 100 : '', 'حسب سجل الإلغاءات'],
      ['ملخص حركة مؤرخ', 'تكلفة الإلغاءات بالجنيه', totals ? totals.cancelledCostMinor / 100 : '', 'حسب تكلفة مستند الإلغاء'],
      ['ملخص حركة مؤرخ', 'صافي المبيعات بعد العكس بالجنيه', profit ? profit.netSalesMinor / 100 : '', 'تقديري، لا يثبت مطابقة النقدية'],
      ['ملخص حركة مؤرخ', 'مجمل مكسب البضاعة التقديري بالجنيه', profit ? profit.grossProfitMinor / 100 : '', 'لا يثبت مطابقة المخزون'],
      ...(monthEventDetailsState.value === 'ready' && monthEventDetails.value
        ? salesEventBreakdown(monthEventDetails.value).categories.map(category => [
          'تقسيم حسب نوع الصنف', category.label, category.netSalesMinor / 100,
          `تكلفة صافية ${category.netCostMinor / 100}، مكسب بضاعة تقديري ${category.estimatedGrossProfitMinor / 100}`,
        ])
        : [['تقسيم حسب نوع الصنف', 'غير متاح', '', 'تعذر تحميل التفاصيل']]),
      ['تقسيم حسب نوع الصنف', 'فرق خصم أو زيادة غير موزع على البنود', monthEventDetails.value ? salesEventBreakdown(monthEventDetails.value).unallocatedAdjustmentMinor / 100 : '',
        monthEventDetails.value ? 'يبقى منفصلًا عن مكسب نوع الصنف' : 'التفاصيل غير متاحة'],
      ...([['هاردوير', monthRepairs.value?.hardware], ['سوفت وير', monthRepairs.value?.software]] as const).flatMap(([name, bucket]) => [
        ['نشاط الصيانة', `${name}: التحصيل المسجل`, bucket == null ? '' : bucket.totalRevenueMinor / 100, bucket == null ? (monthState.value === 'loading' ? 'المصدر قيد التحميل' : 'المصدر غير متاح') : 'بعد الاسترداد الموثق'],
        ['نشاط الصيانة', `${name}: تكلفة مسجلة`, bucket?.recordedPartsCostMinor == null ? '' : bucket.recordedPartsCostMinor / 100, bucket == null && monthState.value === 'loading' ? 'المصدر قيد التحميل' : 'التكلفة المسجلة، وقد تحتاج تسوية'],
        ['نشاط الصيانة', `${name}: مكسب حسب المسجل`, bucket?.recordedProfitMinor == null ? '' : bucket.recordedProfitMinor / 100, bucket == null ? (monthState.value === 'loading' ? 'المصدر قيد التحميل' : 'المصدر غير متاح') : `تسويات قطع معلقة ${bucket.pendingPartsCount ?? 0}، استردادات معلقة ${bucket.unresolvedRefundCount}`],
      ]),
      ['تنبيه الصيانة', 'إلغاءات بدون تاريخ', monthRepairs.value == null ? '' : monthRepairs.value.undatedCancellations.length, monthRepairs.value == null ? (monthState.value === 'loading' ? 'المصدر قيد التحميل' : 'المصدر غير متاح') : 'لا يُفترض تاريخ للإلغاء'],
      ['نشاط المحفظة', 'عمولات صافية', monthWalletFeesByEvent.value == null ? '' : monthWalletFeesByEvent.value / 100,
        monthWalletFeesByEvent.value == null ? (monthState.value === 'loading' ? 'المصدر قيد التحميل' : 'المصدر غير متاح') : 'إضافة عند التسجيل وخصم عند الإلغاء'],
      ['المصروفات', 'إجمالي المصروفات', monthExpenses.value == null ? '' : -monthExpenses.value.totalMinor / 100,
        monthExpenses.value == null ? (monthState.value === 'loading' ? 'المصدر قيد التحميل' : 'مصدر المصروفات غير متاح') : `${monthExpenses.value.count} بند، درج ${monthExpenses.value.drawerMinor / 100}، خارج الدرج ${monthExpenses.value.outsideMinor / 100}`],
      [],
    ];
    eventRows.push([]);
    eventRows.push(['تفاصيل الحركة', 'النوع', 'تاريخ الحركة', 'المستند', 'الفاتورة الأصلية', 'الصنف', 'تصنيف الصنف', 'الصنف الأصلي المرتبط', 'الكمية', 'المبلغ ج.م', 'التكلفة ج.م', 'تكلفة التالف ج.م', 'حالة المرتجع', 'وسيلة الدفع', 'مبلغ الدفع ج.م', 'ملاحظة المطابقة']);
    const details = monthEventDetails.value ?? [];
    const kindLabel = (kind: SalesFinancialEventDetail['eventKind']) => ({ sale: 'بيع', return: 'مرتجع', cancellation: 'إلغاء' }[kind]);
    const detailLabel = (kind: SalesFinancialEventDetail['detailKind']) => ({ document: 'مستند', line: 'بند', payment: 'دفعة', payment_allocation: 'ربط دفعة المرتجع بمصدرها' }[kind]);
    for (const row of details) {
      eventRows.push([
        detailLabel(row.detailKind), kindLabel(row.eventKind), fmtLong(new Date(row.occurredAt)),
        row.eventReference ?? 'رابط المستند غير موجود', row.originalReference ?? '', row.productName ?? '',
        row.productKind === 'phone' ? 'هاتف' : row.productKind === 'item' ? 'إكسسوار' : row.detailKind === 'line' ? 'غير مصنف' : '',
        row.linkedProductName ?? '', row.quantity ?? '', row.amountMinor == null ? '' : row.amountMinor / 100,
        row.costMinor == null ? '' : row.costMinor / 100,
        row.damagedCostMinor == null ? '' : row.damagedCostMinor / 100,
        row.returnCondition ?? '', row.paymentMethod ?? '',
        row.paymentAmountMinor == null ? '' : row.paymentAmountMinor / 100, '',
      ]);
    }
    const documents = details.filter(row => row.detailKind === 'document');
    for (const doc of documents) {
      const matching = details.filter(row => row.eventKind === doc.eventKind && row.eventReference === doc.eventReference);
      const linesTotal = matching.filter(row => row.detailKind === 'line').reduce((sum, row) => sum + (row.amountMinor ?? 0), 0);
      const paymentsTotal = matching.filter(row => row.detailKind === 'payment').reduce((sum, row) => sum + (row.paymentAmountMinor ?? 0), 0);
      const headerAmount = doc.amountMinor ?? 0;
      const lineDifference = headerAmount - linesTotal;
      const paymentDifference = headerAmount - paymentsTotal;
      if (lineDifference !== 0) eventRows.push(['مطابقة المستند', kindLabel(doc.eventKind), fmtLong(new Date(doc.occurredAt)), doc.eventReference ?? '', doc.originalReference ?? '', '', '', '', '', lineDifference / 100, '', '', '', '', '', 'فرق إجمالي المستند عن مجموع البنود، يظل فرقًا على مستوى الفاتورة']);
      if (paymentDifference !== 0) eventRows.push(['مطابقة الدفع', kindLabel(doc.eventKind), fmtLong(new Date(doc.occurredAt)), doc.eventReference ?? '', doc.originalReference ?? '', '', '', '', '', paymentDifference / 100, '', '', '', '', '', 'فرق إجمالي المستند عن الدفعات المسجلة، يحتاج مراجعة مصدر الدفع']);
    }
    const adjustmentRows = details.filter(row => row.detailKind === 'payment_allocation');
    if (adjustmentRows.length === 0 && (totals?.returnCount ?? 0) > 0) {
      eventRows.push(['مراجعة توزيع الدفع', '', '', '', '', '', '', '', '', '', '', '', '', '', '', 'لم تسجل روابط موثقة بين دفعات المرتجع ودفعات البيع الأصلية']);
    }
    const csv = eventRows.map(row => row.map(escapeCsv).join(',')).join('\n');
    if (typeof window !== 'undefined' && !(typeof navigator !== 'undefined' && navigator.webdriver === true)) {
      const blob = new Blob(['\uFEFF' + csv], { type: 'text/csv;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `report-${monthKey(selectedMonth.value)}-event-ledger.csv`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    }
    toast('تم تصدير ملخص الحركة وسجل الفواتير الأصلية', 'ok');
    return;
  }
  const lines = [
    ['تنبيه', 'تقديرات غير مُطابَقة وغير معتمدة مالياً'],
    ['الشهر', fmtMonth(R.from)],
    ['المبيعات (ج.م)', String(R.T.salesMinor / 100)],
    ['مكسب البضاعة التقديري غير المُطابَق (ج.م)', String(R.T.profitMinor / 100)],
    ['عدد الفواتير', String(R.T.invoices)],
    ...monthAvailabilityMessages.value.map(message => ['تحذير التقرير', message]),
    ['إيراد الصيانة (ج.م)', String(monthHardwareRevenueMinor.value / 100)],
    ['إيراد السوفت وير (ج.م)', String(monthSoftwareRevenueMinor.value / 100)],
    ['مكسب الصيانة (ج.م)', monthNet.value ? String(monthNet.value.hardwareProfitMinor / 100) : 'مصدر ناقص'],
    ['مكسب السوفت وير (ج.م)', monthNet.value ? String(monthNet.value.softwareProfitMinor / 100) : 'مصدر ناقص'],
    ['عمولات المحافظ (ج.م)', String(monthWalletFeesMinor.value / 100)],
    ['المكسب الكلي (ج.م)', monthNet.value ? String(monthNet.value.totalProfitMinor / 100) : 'مصدر ناقص'],
    ['المصاريف الكلية في الشهر (ج.م)', String(monthExpensesMinor.value / 100)],
    [monthNetRecorded.value ? 'صافي الشهر حسب المسجل التقديري غير المُطابَق (ج.م)' : 'صافي الشهر التقديري غير المُطابَق (ج.م)', monthNetMinor.value === null ? 'مصدر ناقص' : String(monthNetMinor.value / 100)],
  ];
  const csv = lines.map((row) => row.join(',')).join('\n');
  if (
    typeof window !== 'undefined' &&
    !(typeof navigator !== 'undefined' && navigator.webdriver === true)
  ) {
    const blob = new Blob(['\uFEFF' + csv], { type: 'text/csv;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `report-${monthKey(R.from)}.csv`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
  toast('اتصدّر ملف التقرير بنجاح', 'ok');
}

function printReport(): void {
  if (activeAvailability.value === 'loading') {
    toast('انتظر اكتمال تحميل التقرير قبل الطباعة', 'info');
    return;
  }
  if (
    typeof window !== 'undefined' &&
    typeof window.print === 'function' &&
    !(typeof navigator !== 'undefined' && navigator.webdriver === true)
  ) {
    window.print();
  }
  toast('تم تجهيز التقرير للطباعة', 'ok');
}

onMounted(() => {
  void loadAll();
  window.addEventListener('keydown', onKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown);
});
</script>

<template>
  <div class="page" data-reports-screen>
    <div class="note warn" role="alert" data-reports-unverified>
      أرقام المكسب والصافي والتقييمات تقديرية وغير مُطابَقة أو معتمدة مالياً؛ مصادر النقدية والتكاليف لم تكتمل مراجعتها. لا تستخدمها كمكسب مؤكد.
    </div>
    <div class="reports-head-row">
      <div class="reports-period-groups" data-reports-period-groups>
        <div class="seg period-seg" role="group" aria-label="يوم أو أسبوع">
          <button type="button" :class="{ on: periodSelection.kind === 'today' }" data-reports-preset="today" @click="onPeriodSelect({ kind: 'today' })">النهارده</button>
          <button type="button" :class="{ on: periodSelection.kind === 'yesterday' }" data-reports-preset="yesterday" @click="onPeriodSelect({ kind: 'yesterday' })">امبارح</button>
          <button type="button" :class="{ on: periodSelection.kind === 'week' }" data-reports-preset="week" @click="onPeriodSelect({ kind: 'week' })">آخر 7 أيام</button>
        </div>
        <div class="seg period-seg" role="group" aria-label="شهر أو سنة">
          <button type="button" :class="{ on: periodSelection.kind === 'month' || periodSelection.kind === 'month-x' }" data-reports-preset="month" @click="onPeriodSelect({ kind: 'month' })">الشهر ده</button>
          <button type="button" :class="{ on: periodSelection.kind === 'year' || periodSelection.kind === 'year-x' }" data-reports-preset="year" @click="onPeriodSelect({ kind: 'year' })">السنة دي</button>
        </div>
        <select class="sv-sel sv-month" aria-label="اختار شهر" :value="''" data-reports-pick-month @change="pickReportsMonth">
          <option value="" selected>اختار شهر</option>
          <option v-for="m in allMonthsDesc" :key="m.key" :value="m.key">{{ fmtMonth(m.from) }}</option>
        </select>
        <select class="sv-sel sv-month" aria-label="اختار سنة" :value="''" data-reports-pick-year @change="pickReportsYear">
          <option value="" selected>اختار سنة</option>
          <option v-for="y in reportYears" :key="y" :value="y">{{ y }}</option>
        </select>
      </div>
      <span class="sp"></span>
      <button
        type="button"
        class="btn primary"
        data-reports-wa-summary
        :disabled="!canSendDailySummary"
        :title="dayAvailability === 'ready' ? 'ملخص اليوم المعتاد' : 'ملخص يومي مبني على حركات البيع والمرتجع والإلغاء'"
        @click="sendDailySummaryWhatsApp"
      >
        <Icon name="message-circle" /> ملخص واتساب
      </button>
      <button type="button" class="btn" data-reports-export @click="exportCsv">
        <Icon name="download" /> تصدير Excel
      </button>
      <button type="button" class="btn" data-reports-print :disabled="activeAvailability === 'loading'" @click="printReport">
        <Icon name="printer" /> طباعة
      </button>
    </div>

    <!-- ملخص المكاسب فوق: إطار مميز اللون فيه صافي اليوم وصافي الشهر
         جنب بعض (طلب المالك)، قبل أي تقسيمة أو تفاصيل. -->
    <p class="reports-period-line" data-reports-period-line>{{ activePeriodLine }}</p>
    <section class="reports-main-grid" data-reports-summary aria-label="الملخص المالي للفترة">
      <div class="card reports-main-card" data-reports-main-card>
        <div class="rts-head"><span>صافي المكسب</span><small>{{ activeTab === 'today' ? fmtLong(dayDate) : monthTitle }}</small></div>
        <strong class="rts-net num" :class="{ 'danger-t': activeBreakdown && activeBreakdown.netMinor < 0 }" data-reports-main-net>
          {{ activeBreakdown ? money(activeBreakdown.netMinor) : (baseState === 'loading' ? 'جاري التحميل…' : 'مصدر ناقص') }}
        </strong>
        <div v-if="activeBreakdown" class="rts-breakdown">
          <div class="rts-total"><span>المكسب الكلي</span><b class="num">{{ money(activeBreakdown.totalProfitMinor) }}</b></div>
          <div><span>المصاريف الكلية</span><b class="num danger-t">− {{ money(activeBreakdown.expensesMinor) }}</b></div>
          <div class="rts-total"><span>صافي المكسب</span><b class="num">{{ money(activeBreakdown.netMinor) }}</b></div>
        </div>
      </div>
      <div class="card reports-dist-card" data-reports-distribution>
        <h3>توزيع المكسب</h3>
        <div v-for="row in profitDistribution" :key="row.key" class="dist-row" :data-reports-dist="row.key">
          <div class="dist-head"><span>{{ row.label }}</span><b class="num">{{ money(row.value) }}</b></div>
          <div class="dist-bar"><i :style="{ width: row.pct + '%' }"></i></div>
        </div>
        <p v-if="!profitDistribution.length" class="muted">مصدر ناقص</p>
      </div>
    </section>
    <section class="reports-small-cards" data-reports-small-cards>
      <div class="card rts-item" data-reports-summary-item="sales"><span>المبيعات</span><b class="num">{{ money(activeSalesMinor) }}</b></div>
      <div class="card rts-item" data-reports-summary-item="invoices"><span>عدد الفواتير</span><b class="num">{{ num(activeInvoices) }}</b></div>
      <div class="card rts-item" data-reports-summary-item="avg-invoice"><span>متوسط الفاتورة</span><b class="num">{{ avgInvoiceMinor === null ? '—' : money(avgInvoiceMinor) }}</b></div>
    </section>

    <div v-if="activeAvailability !== 'ready'" class="card" role="alert" data-reports-incomplete>
      <p v-if="activeAvailability === 'loading'">بيتحمّل التقرير…</p>
      <template v-else>
        <p v-if="activeTab === 'today' && dayEventRating">تفاصيل المنتجات وطرق الدفع والمقارنات التاريخية غير مكتملة. صافي اليوم والتقييم وملخص واتساب أدناه محسوبة من الحركات المؤرخة، ولم نستبدل أي قيمة مفقودة بصفر:</p>
        <p v-else>التقرير يعرض البيانات المتاحة، والمكسب والصافي حسب المسجل، والتحذيرات التالية تشرح النقص. التصدير والطباعة يظلان متاحين، والقيمة التي لم يصل مصدرها تظهر «مصدر ناقص» بدل الصفر:</p>
        <ul data-reports-unavailable-reasons>
          <li v-for="message in activeAvailabilityMessages" :key="message">{{ message }}</li>
        </ul>
        <p v-if="reportError">{{ reportError }}</p>
        <button type="button" class="btn" @click="loadAll">حاول تاني</button>
      </template>
    </div>
    <div v-if="activeReversalNotice" class="note warn" role="status" data-reports-reversal-notice>
      {{ activeReversalNotice }}
    </div>
    <section
      v-if="activeRepairReport?.undatedCancellations.length"
      class="card"
      aria-live="polite"
      data-reports-undated-cancellations
    >
      <p>
        يوجد {{ num(activeRepairReport.undatedCancellations.length) }} عملية صيانة ملغاة بدون تاريخ موثق،
        مستبعدة من صافي الفترة المعروض.
      </p>
      <button type="button" class="btn" data-reports-review-undated-cancellations @click="emit('goScreen', 'repairs')">
        مراجعة تواريخ الإلغاء
      </button>
    </section>
    <!-- تقسيمة التقارير: تصنيفات على اليمين، عناصر في النص، والمحتوى
         على الشمال؛ على الموبايل بيترصّوا فوق بعض. -->
  <div v-if="activeTab === 'month'" class="sv-bar" data-reports-month-nav>
      <div class="day-nav">
        <button
          type="button"
          class="icon-btn"
          data-reports-shift="-1"
          :disabled="atFirstMonth"
          title="الشهر اللي قبله (السهم يمين)"
          aria-label="الشهر اللي قبله"
          @click="shiftMonth(-1)"
        >
          <Icon name="chevron-right" />
        </button>
        <span class="day-pick static">
          <Icon name="calendar" />
          <span class="dl" data-reports-month-title>{{ monthTitle }}</span>
        </span>
        <button
          type="button"
          class="icon-btn"
          data-reports-shift="1"
          :disabled="atLastMonth"
          title="الشهر اللي بعده (السهم شمال)"
          aria-label="الشهر اللي بعده"
          @click="shiftMonth(1)"
        >
          <Icon name="chevron-left" />
        </button>
      </div>
      <select
        class="sv-sel sv-month"
        data-reports-month-select
        aria-label="اختار شهر"
        @change="onMonthSelectChange"
      >
        <option value="" selected>اختار شهر</option>
        <option
          v-for="m in allMonthsDesc"
          :key="m.key"
          :value="m.key"
        >
          {{ fmtMonth(m.from)
          }}{{ monthKey(monthRep.from) === m.key ? ' (المعروض)' : '' }}
        </option>
      </select>

      <span class="sp"></span>

      <button
        type="button"
        class="btn ghost"
        data-reports-open-sales
        @click="openMonthInSales"
      >
        <Icon name="receipt-text" /> فواتير الشهر
      </button>
      </div>
    <div class="reports-layout" data-reports-layout>
      <nav class="reports-categories" aria-label="تصنيفات التقارير" data-reports-categories>
        <button
          v-for="category in reportCategories"
          :key="category.id"
          type="button"
          :class="{ on: activeCategoryId === category.id }"
          :aria-pressed="activeCategoryId === category.id"
          :data-reports-category="category.id"
          @click="pickReportCategory(category.id)"
        >
          {{ category.label }}
        </button>
      </nav>
      <nav class="reports-items" aria-label="عناصر التقرير" data-reports-items>
        <button
          v-for="item in activeCategorySections"
          :key="item.id"
          type="button"
          :class="{ on: activeSection === item.id }"
          :aria-pressed="activeSection === item.id"
          :data-reports-menu="item.id"
          @click="scrollToReportSection(item.id)"
        >
          {{ item.label }}
        </button>
      </nav>
      <div class="reports-content" data-reports-content>
    <div v-show="sectionVisible('event-summary')" class="reports-panel" data-reports-panel="event-summary">
    <section v-if="eventTotals && eventProfit" class="card" data-reports-event-profit>
      <h3>ملخص المبيعات حسب تاريخ الحركة</h3>
      <div class="cards no-chip" data-reports-event-summary-kpis>
        <div class="card kpi" data-reports-event-kpi="sales">
          <div class="label">صافي المبيعات بعد المرتجعات والإلغاءات</div>
          <div class="value num">{{ money(eventProfit.netSalesMinor) }}</div>
          <div class="sub muted">فواتير أصلية في الفترة: {{ num(eventTotals.saleCount) }}</div>
        </div>
        <div class="card kpi" data-reports-event-kpi="gross-profit">
          <div class="label">مجمل مكسب البضاعة التقديري</div>
          <div class="value num">{{ money(eventProfit.grossProfitMinor) }}</div>
          <div class="sub muted">بعد تكلفة الإلغاءات والمرتجعات السليمة</div>
        </div>
        <div v-if="activeWalletFeesByEvent !== null" class="card kpi" data-reports-event-kpi="wallet-fees">
          <div class="label">صافي عمولات المحافظ في الفترة</div>
          <div class="value num">{{ money(activeWalletFeesByEvent) }}</div>
          <div class="sub muted">العملية في يوم تسجيلها، وإلغاؤها في يوم حدوثه</div>
        </div>
      </div>
      <section v-if="activeSalesEventBreakdown" class="event-kind-breakdown" data-reports-event-kind-breakdown>
        <h4>المبيعات حسب نوع الصنف</h4>
        <div class="table-wrap">
          <table class="t" aria-label="صافي المبيعات والتكلفة حسب نوع الصنف">
            <thead><tr><th scope="col">النوع</th><th scope="col">صافي المبيعات</th><th scope="col">صافي التكلفة</th><th scope="col">مجمل مكسب البضاعة التقديري</th></tr></thead>
            <tbody>
              <tr v-for="category in activeSalesEventBreakdown.categories" :key="category.productKind">
                <th scope="row">{{ category.label }}</th>
                <td>{{ money(category.netSalesMinor) }}</td>
                <td>{{ money(category.netCostMinor) }}</td>
                <td>{{ money(category.estimatedGrossProfitMinor) }}</td>
              </tr>
              <tr><th scope="row">خصم أو زيادة غير موزعة</th><td colspan="3">{{ money(activeSalesEventBreakdown.unallocatedAdjustmentMinor) }}</td></tr>
            </tbody>
          </table>
        </div>
        <p class="muted">الخصم أو الزيادة على مستوى الفاتورة تظهر منفصلة، ولا نوزعها تخمينًا على الهواتف أو الإكسسوارات.</p>
      </section>
      <section class="event-kind-breakdown" data-reports-activity-breakdown>
        <h4>الصيانة والخدمات والمصروفات</h4>
        <div class="table-wrap">
          <table class="t" aria-label="إيرادات ومكسب الصيانة والعمولات والمصروفات">
            <thead><tr><th scope="col">القسم</th><th scope="col">الإيراد أو المبلغ</th><th scope="col">المكسب المسجل</th><th scope="col">الحركة</th></tr></thead>
            <tbody>
              <tr>
                <th scope="row">صيانة هاردوير</th>
                <td>{{ activeRepairReport == null ? (activePeriodState === 'loading' ? 'جاري التحميل…' : 'غير متاح') : money(activeRepairReport.hardware.totalRevenueMinor) }}</td>
                <td>{{ activeRepairReport?.hardware.recordedProfitMinor == null ? (activeRepairReport == null ? (activePeriodState === 'loading' ? 'جاري التحميل…' : 'مصدر ناقص') : 'لا يوجد مكسب مسجل') : money(activeRepairReport.hardware.recordedProfitMinor) }}<span v-if="activeRepairReport?.hardware.netProfitMinor === null">، حسب المسجل ويحتاج مراجعة</span></td>
                <td>{{ activeRepairReport == null ? (activePeriodState === 'loading' ? 'بيتحمّل المصدر…' : 'تعذر تحميل المصدر') : `${num(activeRepairReport.hardware.deliveredCount)} تسليم` }}</td>
              </tr>
              <tr>
                <th scope="row">سوفت وير</th>
                <td>{{ activeRepairReport == null ? (activePeriodState === 'loading' ? 'جاري التحميل…' : 'غير متاح') : money(activeRepairReport.software.totalRevenueMinor) }}</td>
                <td>{{ activeRepairReport?.software.recordedProfitMinor == null ? (activeRepairReport == null ? (activePeriodState === 'loading' ? 'جاري التحميل…' : 'مصدر ناقص') : 'لا يوجد مكسب مسجل') : money(activeRepairReport.software.recordedProfitMinor) }}<span v-if="activeRepairReport?.software.netProfitMinor === null">، حسب المسجل ويحتاج مراجعة</span></td>
                <td>{{ activeRepairReport == null ? (activePeriodState === 'loading' ? 'بيتحمّل المصدر…' : 'تعذر تحميل المصدر') : `${num(activeRepairReport.software.deliveredCount)} تسليم` }}</td>
              </tr>
              <tr>
                <th scope="row">عمولات المحافظ</th>
                <td>{{ activeWalletFeesByEvent == null ? (activePeriodState === 'loading' ? 'جاري التحميل…' : 'غير متاح') : money(activeWalletFeesByEvent) }}</td>
                <td>{{ activeWalletFeesByEvent == null ? (activePeriodState === 'loading' ? 'جاري التحميل…' : 'غير متاح') : money(activeWalletFeesByEvent) }}</td>
                <td>{{ activeWalletFeesByEvent == null ? (activePeriodState === 'loading' ? 'بيتحمّل المصدر…' : 'تعذر تحميل المصدر') : 'صافي الإضافات والإلغاءات في الفترة' }}</td>
              </tr>
              <tr>
                <th scope="row">المصروفات</th>
                <td>{{ activeExpenses == null ? (activePeriodState === 'loading' ? 'جاري التحميل…' : 'غير متاح') : `− ${money(activeExpenses.totalMinor)}` }}</td>
                <td>تُخصم من صافي الفترة</td>
                <td>{{ activeExpenses == null ? (activePeriodState === 'loading' ? 'بيتحمّل المصدر…' : 'تعذر تحميل المصدر') : `${num(activeExpenses.count)} بند، درج ${money(activeExpenses.drawerMinor)}، خارج الدرج ${money(activeExpenses.outsideMinor)}` }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <p class="muted">المكسب معروض حسب المسجل، و«تكلفة ناقصة» تحذير جنب الرقم. التقرير معاينة تشغيلية، ولا يثبت مطابقة النقدية أو المخزون.</p>
      </section>
      <p>الجدول يعرض البضاعة والصيانة والسوفت وير وعمولات المحافظ والمصروفات كل قسم على حدة. الأرقام لا تثبت مطابقة النقدية أو المخزون. تفاصيل المنتجات والرسوم البيانية القديمة تعرض سجل الفواتير، وقد تختلف عن صافي الحركات المؤرخة عند وجود مرتجع أو إلغاء.</p>
    </section>
    <p v-else-if="eventState === 'ready'" role="alert" data-reports-event-profit-error>
      لا يمكن حساب مجمل مكسب حركة البضاعة بأمان من هذه البيانات؛ راجع قيم الحركات والتكاليف.
    </p>
    </div>
    <section v-show="sectionVisible('day-overview')" v-if="activeTab === 'today' && !dayEventSummaryReady && dayRecordedNet !== null" class="card" data-reports-recorded-day-net>
      <h3>صافي اليوم حسب المسجّل</h3>
      <strong class="num">{{ money(dayRecordedNet) }}</strong>
      <p>الرقم يشمل الحركات والتكاليف المسجّلة، وقد يتغير بعد مراجعة تسويات قطع الصيانة والاستردادات المعلّقة. تقييم اليوم النهائي يحتاج اكتمال البيانات.</p>
    </section>
    <section
      v-show="sectionVisible('day-overview')"
      v-if="activeTab === 'today' && activeAvailability !== 'ready' && dayEventRating"
      class="card"
      data-reports-day-event-summary
    >
      <h3>ملخص اليوم وصافيه حسب تاريخ الحركة</h3>
      <div
        class="card day-rating-summary"
        :class="dayEventRating.tone"
        data-reports-day-rating
        data-day-rating="event-based"
      >
        <div class="dr-word">
          <small>تقييم اليوم من الحركات المؤرخة</small>
          <strong data-day-rating-word>{{ dayEventRating.word }}</strong>
        </div>
        <div class="dr-body">
          <p class="dr-line" data-day-rating-line>التقييم لا يعتمد مقارنة الأمس لأن سجل الفواتير يتأثر بحركات العكس.</p>
          <ul v-if="dayEventRating.reasons.length" class="dr-reasons">
            <li v-for="(reason, index) in dayEventRating.reasons" :key="index">{{ reason }}</li>
          </ul>
        </div>
      </div>
      <dl class="dl" data-reports-day-event-totals>
        <div class="li"><span>صافي مبيعات البضاعة</span><span class="sp"></span><strong class="num">{{ money(dayEventProfit?.netSalesMinor ?? 0) }}</strong></div>
        <div class="li"><span>مجمل مكسب البضاعة التقديري</span><span class="sp"></span><strong class="num">{{ money(dayEventProfit?.grossProfitMinor ?? 0) }}</strong></div>
        <div class="li"><span>صافي الصيانة والبرمجيات</span><span class="sp"></span><strong class="num">{{ money(todayServicesProfitMinor ?? 0) }}</strong></div>
        <div class="li"><span>صافي عمولات المحافظ</span><span class="sp"></span><strong class="num">{{ money(dayWalletFeesByEvent ?? 0) }}</strong></div>
        <div class="li"><span>المصاريف الكلية اليوم</span><span class="sp"></span><strong class="num">− {{ money(todayExpensesMinor) }}</strong></div>
        <div class="li dr-total"><span data-day-net-label>صافي اليوم بعد المصاريف الكلية</span><span class="sp"></span><strong class="num" data-day-net>{{ money(dayEventRating.netMinor) }}</strong></div>
      </dl>
      <p class="muted">الأرقام معروضة من سجل الحركات، لذلك لا تختفي عند وجود مرتجع. التقييم وصافي المكسب تقديريان، ولا يثبتان مطابقة النقدية أو المخزون. تفاصيل المنتجات وطرق الدفع ومقارنة الأمس تحتاج مراجعة منفصلة.</p>
    </section>
    <section
      v-show="sectionVisible('day-overview')"
      v-if="showWaSummaryPreview && dayAvailability !== 'ready' && (dayEventRating || dayRecordedNet !== null)"
      class="card"
      data-reports-wa-preview
    >
      <div class="card-h">
        <h3><Icon name="message-circle" /> معاينة ملخص الحركات قبل واتساب</h3>
        <button type="button" class="btn sm ghost" @click="showWaSummaryPreview = false">إغلاق</button>
      </div>
      <pre class="muted" style="margin:0;white-space:pre-wrap;font-family:inherit">{{ dailyWhatsAppSummaryText }}</pre>
    </section>
<div v-show="sectionVisible('event-ledger')" class="reports-panel" data-reports-panel="event-ledger">
<section class="card" data-reports-event-components aria-label="حركات المبيعات حسب التاريخ">
      <h3>حركات المبيعات حسب تاريخها — معاينة غير مُراجَعة <InfoTip below label="عن حركات المبيعات حسب تاريخها">الفترة يوم أو شهر عمل كامل وفق ساعة بداية اليوم وإعدادات التوقيت المحلية. المبيعات الأصلية تُسجّل في تاريخها، والمرتجعات والإلغاءات في تاريخ حركتها. يظهر مجمل مكسب تقديري للبضاعة من هذه الحركات، وليس مكسبًاً مالياً معتمداً؛ لم تتم مطابقة مصادر الدفع والمخزون بعد.</InfoTip></h3>
      <p v-if="eventState === 'loading'">بيتحمّل ملخص الحركات…</p>
      <p v-else-if="eventState === 'failed'" role="alert">ملخص الحركات غير متاح أو غير متسق؛ لم تُستبدل البيانات بأصفار. <button type="button" class="btn" @click="retryActiveEvents">حاول تاني</button></p>
      <dl v-else-if="eventTotals">
        <dt>فواتير البيع الأصلية</dt><dd>{{ num(eventTotals.saleCount) }} — {{ money(eventTotals.saleTotalMinor) }}</dd>
        <dt>تكلفة فواتير البيع الأصلية</dt><dd>{{ money(eventTotals.saleCostMinor) }}</dd>
        <dt>حركات المرتجع ومبالغها</dt><dd>{{ num(eventTotals.returnCount) }} — {{ money(eventTotals.refundMinor) }}</dd>
        <dt>تكلفة المرتجع السليم إلى المخزون</dt><dd>{{ money(eventTotals.intactCostMinor) }}</dd>
        <dt>تكلفة المرتجع التالف</dt><dd>{{ money(eventTotals.damagedCostMinor) }}</dd>
        <dt>حركات الإلغاء ومبالغها</dt><dd>{{ num(eventTotals.cancellationCount) }} — {{ money(eventTotals.cancelledTotalMinor) }}</dd>
        <dt>تكلفة فواتير الإلغاء</dt><dd>{{ money(eventTotals.cancelledCostMinor) }}</dd>
      </dl>
      <p v-if="activeEventDetailsState === 'loading'" role="status">بيتحمّل سجل المستندات والبنود والدفعات للفترة…</p>
      <p v-else-if="activeEventDetailsState === 'failed'" role="alert">
        تعذّر تحميل تفاصيل الحركات أو لم تطابق إجمالي الفترة. لم نعرض سجلًا قديمًا مكانها.
        <button type="button" class="btn" @click="retryActiveEvents">حاول تاني</button>
      </p>
      <details v-else-if="activeEventDetailsState === 'ready' && activeEventDetails" class="event-ledger" data-reports-event-ledger>
        <summary>عرض سجل الحركات التفصيلي ({{ num(activeEventDetails.length) }} صف)</summary>
        <p class="muted"><InfoTip below label="عن سجل الحركات التفصيلي">كل مستند وبند ودفعة يظهر في صف مستقل. صفوف الإجمالي والتفاصيل أدلة مختلفة، فلا تجمع مبالغها معًا. لو قيمة غير موجودة هتظهر فارغة، مش صفر.</InfoTip></p>
        <div class="table-wrap">
          <table class="t" aria-label="تفاصيل مستندات وبنود ودفعات المبيعات">
            <thead>
              <tr>
                <th scope="col">نوع الحركة</th><th scope="col">نوع الصف</th><th scope="col">التاريخ والوقت</th>
                <th scope="col">المستند</th><th scope="col">المستند الأصلي</th><th scope="col">الصنف</th>
                <th scope="col">الصنف المرتبط</th><th scope="col">الكمية</th><th scope="col">المبلغ</th>
                <th scope="col">التكلفة</th><th scope="col">وسيلة الدفع</th><th scope="col">مبلغ الدفعة</th>
                <th scope="col">حالة المرتجع</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="(row, index) in activeEventDetails" :key="`${row.eventKind}:${row.detailKind}:${row.eventReference}:${index}`">
                <td>{{ eventKindLabel(row.eventKind) }}</td><td>{{ eventDetailKindLabel(row.detailKind) }}</td>
                <td>{{ fmtLong(new Date(row.occurredAt)) }}</td><td>{{ row.eventReference ?? 'غير مسجل' }}</td>
                <td>{{ row.originalReference ?? '—' }}</td><td>{{ row.productName ?? '—' }}</td>
                <td>{{ row.linkedProductName ?? '—' }}</td><td>{{ row.quantity ?? '—' }}</td>
                <td>{{ row.amountMinor == null ? '—' : money(row.amountMinor) }}</td>
                <td>{{ row.costMinor == null ? '—' : money(row.costMinor) }}</td>
                <td>{{ row.paymentMethod ?? '—' }}</td><td>{{ row.paymentAmountMinor == null ? '—' : money(row.paymentAmountMinor) }}</td>
                <td>{{ row.returnCondition ?? '—' }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </details>
    </section>
    </div>
    <template v-if="activeAvailability !== 'loading'">
    <!-- معاينة رسالة ملخص اليوم واتساب للمالك -->
    <div
      v-show="sectionVisible('day-overview')"
      v-if="showWaSummaryPreview && canSendDailySummary"
      class="card"
      data-reports-wa-preview
      style="border-color: var(--ok)"
    >
      <div class="card-h">
        <h3>
          <Icon name="message-circle" /> ملخص اليوم الجاهز للإرسال على واتساب المالك
        </h3>
        <button
          type="button"
          class="btn sm ghost"
          @click="showWaSummaryPreview = false"
        >
          إغلاق
        </button>
      </div>
      <pre
        style="
          margin: 0;
          white-space: pre-wrap;
          font-family: inherit;
          font-size: 0.88rem;
          line-height: 1.65;
          background: var(--surface-2);
          padding: 10px 12px;
          border-radius: var(--r-s);
        "
      >{{ dailyWhatsAppSummaryText }}</pre>
    </div>

    <!-- ======================= تبويب النهارده ======================= -->
    <template v-if="activeTab === 'today'">
      <!-- تقييم النهارده في كلمة، فوق كل حاجة (`ADR-047`) -->
      <section
        v-show="sectionVisible('day-overview')"
        class="card day-rating"
        :class="dayNetRecorded || dayTopNetMinor === null ? 'warn' : todayRating.tone"
        data-reports-day-rating
        :data-day-rating="dayTopNetMinor === null ? 'incomplete' : todayRating.key"
      >
        <div class="dr-word">
          <small>تقييم النهارده</small>
          <strong data-day-rating-word>{{ dayTopNetMinor === null ? (baseState === 'loading' || dayState === 'loading' ? 'جاري التحميل…' : 'مصدر ناقص') : todayRating.word }}</strong>
        </div>
        <div class="dr-body">
          <p class="dr-line" data-day-rating-line>{{ todayRatingLine }}</p>
          <ul v-if="dayTopNetMinor !== null && todayRating.reasons.length" class="dr-reasons">
            <li v-for="(why, i) in todayRating.reasons" :key="i">{{ why }}</li>
          </ul>
        </div>
      </section>

      <div
        v-show="sectionVisible('day-overview')"
        v-if="!todayLegacyNetReady && dayState !== 'loading' && baseState !== 'loading'"
        class="note warn reports-net-blocker"
        role="status"
        data-reports-day-net-blocker
      >
        <p>{{ dayTopNetMinor !== null ? `صافي اليوم حسب المسجل وقد يتغير بعد المراجعة: ${todayNetBlockerText}.` : `صافي اليوم متوقف على مصدر ناقص: ${todayNetBlockerText}.` }}</p>
        <button
          v-if="(todayRepairNetBlockers?.pendingPartsCount ?? 0) > 0"
          type="button"
          class="btn sm"
          data-reports-review-day-repair-net
          @click="emit('goScreen', 'repairs')"
        >
          راجع تسويات الصيانة
        </button>
        <span v-if="(todayRepairNetBlockers?.unresolvedRefundCount ?? 0) > 0" class="sub muted">
          راجع إثبات الاسترداد من شاشة الوردية.
        </span>
      </div>

      <!-- كل اللي حصل النهارده: كل قسم وفلوسه، والمصاريف اللي خرجت، والصافي -->
<div v-show="sectionVisible('day-overview')" class="reports-panel" data-reports-panel="day-overview">
<section class="card today-frame" data-reports-day-sections data-reports-day-frame>
        <div class="card-h">
          <h3><Icon name="receipt" /> كل اللي حصل النهارده</h3>
          <span class="muted small">{{ isDayToday ? 'من أول اليوم لحد دلوقتي' : 'اليوم كله' }}</span>
        </div>
        <div class="dl">
          <div class="li" data-day-section="goods">
            <span>
              بيع بضاعة ({{ todayData.invoices ? countWord(todayData.invoices, 'فاتورة', 'فاتورتين', 'فواتير') : 'مفيش فواتير' }})
            </span>
            <span class="sp"></span>
            <b class="num">{{ money(todayData.salesMinor) }}</b>
            <small class="muted">مكسب {{ money(todayGoodsProfitMinor) }}<template v-if="baseState === 'ready' && !daySalesCostsComplete"> حسب المسجل — تكلفة ناقصة</template></small>
          </div>
          <div class="li" data-day-section="hardware">
            <span>صيانة</span>
            <span class="sp"></span>
            <b class="num">{{ todayRepairs == null ? 'غير متاح' : money(todayHardwareRevenueMinor) }}</b>
            <small class="muted">
              صافي
              {{ todayRepairs == null ? 'مصدر ناقص' : (todayRepairs.hardware.netProfitMinor ?? todayRepairs.hardware.recordedProfitMinor) == null ? 'لا يوجد مكسب مسجل' : money((todayRepairs.hardware.netProfitMinor ?? todayRepairs.hardware.recordedProfitMinor)!) }}<template v-if="todayRepairs?.hardware.netProfitMinor == null && todayRepairs?.hardware.recordedProfitMinor != null"> حسب المسجل</template>
            </small>
          </div>
          <div class="li" data-day-section="software">
            <span>سوفت وير</span>
            <span class="sp"></span>
            <b class="num">{{ todayRepairs == null ? 'غير متاح' : money(todaySoftwareRevenueMinor) }}</b>
            <small class="muted">
              صافي
              {{ todayRepairs == null ? 'مصدر ناقص' : (todayRepairs.software.netProfitMinor ?? todayRepairs.software.recordedProfitMinor) == null ? 'لا يوجد مكسب مسجل' : money((todayRepairs.software.netProfitMinor ?? todayRepairs.software.recordedProfitMinor)!) }}<template v-if="todayRepairs?.software.netProfitMinor == null && todayRepairs?.software.recordedProfitMinor != null"> حسب المسجل</template>
            </small>
          </div>
          <div class="li" data-day-section="wallets">
            <span>عمولات محافظ وخدمات</span>
            <span class="sp"></span>
            <b class="num">{{ dayWalletFeesByEvent == null ? 'غير متاح' : money(todayServicesFeeMinor) }}</b>
          </div>
          <div class="li danger-t" data-day-section="expenses">
            <span>المصاريف الكلية ({{ todayExpenses == null ? 'غير متاح' : `${num(todayExpenses.count)} بند` }})</span>
            <span class="sp"></span>
            <b class="num">{{ todayExpenses == null ? 'غير متاح' : `− ${money(todayExpensesMinor)}` }}</b>
            <small class="muted">
              <template v-if="todayExpenses == null">تعذر تحميل المصدر</template>
              <template v-else>
                من الدرج {{ money(todayDrawerExpensesMinor) }} · من برّه
                {{ money(todayOutsideExpensesMinor) }}
              </template>
            </small>
          </div>
        </div>
        <div v-if="dayProfitBreakdown" class="dr-total">
          <span>المكسب الكلي (كل الأقسام)<template v-if="dayNetRecorded"> — حسب المسجل</template></span>
          <strong class="num" data-reports-day-total-profit>{{ money(dayProfitBreakdown.totalProfitMinor) }}</strong>
        </div>
        <div class="dr-total" :class="dayTopNetMinor === null || dayNetRecorded ? 'warn' : dayTopNetMinor < 0 ? 'danger-t' : 'ok-t'">
          <span data-day-net-label>
            صافي النهارده بعد المصاريف الكلية<template v-if="dayNetRecorded"> — حسب المسجل</template>
          </span>
          <strong class="num" data-day-net>{{ dayTopNetMinor === null ? (baseState === 'loading' || dayState === 'loading' ? 'جاري التحميل…' : 'مصدر ناقص') : money(dayTopNetMinor) }}</strong>
        </div>
      </section>

            </div>
<div v-show="sectionVisible('day-kpis')" class="reports-panel" data-reports-panel="day-kpis">
<div class="cards today-frame no-chip" data-reports-today-kpis data-reports-today-frame>
        <div class="card kpi" data-reports-today-kpi="sales">
          <div class="label">مبيعات النهارده</div>
          <div class="value num">{{ money(todayData.salesMinor) }}</div>
          <div
            v-if="todayData.vsYesterday !== null"
            class="sub"
            :class="todayData.vsYesterday >= 0 ? 'ok-t' : 'danger-t'"
          >
            <Icon :name="todayData.vsYesterday >= 0 ? 'trending-up' : 'trending-down'" />
            {{ num(Math.abs(todayData.vsYesterday)) }}% {{ isDayToday ? 'عن امبارح لنفس الساعة' : 'عن اليوم اللي قبله' }}
          </div>
        </div>

        <div class="card kpi" data-reports-today-kpi="invoices">
          <div class="label">عدد الفواتير</div>
          <div class="value num">{{ num(todayData.invoices) }}</div>
          <div class="sub muted">
            متوسط الفاتورة
            {{
              money(
                todayData.invoices
                  ? Math.round(todayData.salesMinor / todayData.invoices)
                  : 0,
              )
            }}
          </div>
        </div>

        <div class="card kpi" data-reports-today-kpi="profit">
          <div class="label">المكسب الكلي<template v-if="dayNetRecorded"> حسب المسجل</template></div>
          <div class="value num">{{ dayProfitBreakdown ? money(dayProfitBreakdown.totalProfitMinor) : 'مصدر ناقص' }}</div>
          <div class="sub muted">
            مكسب البضاعة {{ money(todayData.profitMinor) }} · هامش البضاعة {{ num(todayData.salesMinor ? Math.round((todayData.profitMinor / todayData.salesMinor) * 100) : 0) }}%<template v-if="baseState === 'ready' && !daySalesCostsComplete"> — تكلفة ناقصة</template>
          </div>
        </div>

        <div class="card kpi" data-reports-today-kpi="net-profit">
          <div class="label">صافي المكسب<template v-if="dayNetRecorded"> حسب المسجل</template></div>
          <div class="value num" :class="{ 'danger-t': dayTopNetMinor !== null && dayTopNetMinor < 0 }">
            {{ dayTopNetMinor === null ? (baseState === 'loading' || dayState === 'loading' ? 'جاري التحميل…' : 'مصدر ناقص') : money(dayTopNetMinor) }}
          </div>
          <div class="sub muted" data-today-net-sub>
            {{ todayExpenses == null ? 'مصدر المصروفات لم يصل بعد' : `بعد ${money(todayExpensesMinor)} مصاريف كلية النهارده` }}
          </div>
        </div>

        <div class="card kpi" data-reports-today-kpi="services">
          <div class="label">خدمات المحافظ والصيانة</div>
          <div class="value num">{{ todayWallets == null || todayRepairs == null ? 'غير متاح' : num(todayServicesCount) }}</div>
          <div class="sub muted">
            عمولات {{ dayWalletFeesByEvent == null ? 'غير متاح' : money(todayServicesFeeMinor) }} · صيانة
            {{ todayRepairs == null ? 'غير متاح' : money(todayHardwareRevenueMinor) }} · سوفت
            {{ todayRepairs == null ? 'غير متاح' : money(todaySoftwareRevenueMinor) }}
          </div>
        </div>

        <div class="card kpi" data-reports-today-kpi="drawer">
          <div class="label">رصيد الدرج</div>
          <div class="value">غير متاح لحين مطابقة مصادر النقدية</div>
          <div class="sub muted">وردية #{{ num(currentShiftNumber) }}</div>
        </div>
      </div>

      </div>
      <!-- التنبيهات الذكية (Plan item 3.1 / ADR-036: نواقص، وصيانة متأخرة فعلاً، وأصناف راكدة) -->
<div v-show="sectionVisible('alerts')" class="reports-panel" data-reports-panel="alerts">
<div class="cards" data-reports-smart-alerts>
        <!-- 1. النواقص والعملاء المنتظرين -->
        <div class="card" data-smart-alert-shortages>
          <div class="card-h">
            <h3>
              <Icon name="bell" /> النواقص والعملاء المنتظرين
              <span class="tag warn">{{ num(smartAlerts.shortages.openItems.length) }}</span>
            </h3>
            <button
              type="button"
              class="btn sm ghost"
              data-smart-alert-go-store
              @click="emit('goScreen', 'store')"
            >
              افتح النواقص
            </button>
          </div>
          <div
            v-for="sh in smartAlerts.shortages.openItems.slice(0, 4)"
            :key="sh.id"
            class="li"
          >
            <bdi dir="rtl" class="ell">{{ sh.name }}</bdi>
            <span class="sp"></span>
            <span v-if="sh.customerName || sh.customerPhone" class="tag ok">
              عميل منتظر: {{ sh.customerName || sh.customerPhone }}
            </span>
            <span class="muted num">{{ pcsWord(sh.qty) }}</span>
          </div>
          <div
            v-if="smartAlerts.shortages.suggestions.length > 0"
            class="li muted"
          >
            مقترح إعادة طلب من المخزن
            <span class="sp"></span>
            <b class="num">{{ num(smartAlerts.shortages.suggestions.length) }} صنف</b>
          </div>
          <div
            v-if="
              smartAlerts.shortages.openItems.length === 0 &&
              smartAlerts.shortages.suggestions.length === 0
            "
            class="muted"
          >
            مفيش نواقص مفتوحة حالياً
          </div>
        </div>

        <!-- 2. صيانة متأخرة فعلاً -->
        <div class="card" data-smart-alert-repairs>
          <div class="card-h">
            <h3>
              <Icon name="wrench" /> صيانة متأخرة فعلاً
              <span
                class="tag"
                :class="smartAlerts.overdueRepairs.length > 0 ? 'warn' : 'ok'"
              >
                {{ num(smartAlerts.overdueRepairs.length) }}
              </span>
            </h3>
            <button
              type="button"
              class="btn sm ghost"
              data-smart-alert-go-repairs
              @click="emit('goScreen', 'repairs')"
            >
              افتح الصيانة
            </button>
          </div>
          <div
            v-for="ov in smartAlerts.overdueRepairs.slice(0, 4)"
            :key="ov.ticket.id"
            class="li"
            data-smart-alert-overdue-row
          >
            <div style="min-width: 0; flex: 1">
              <div>
                <b>{{ ov.ticket.ticketNo }}</b> ·
                <bdi dir="rtl">{{ ov.ticket.deviceName }}</bdi> ({{
                  ov.ticket.customerName
                }})
              </div>
              <small class="warn-t">{{ ov.reasonLabel }}</small>
            </div>
            <button
              type="button"
              class="btn sm ghost"
              data-smart-alert-repair-wa
              @click="
                sendOverdueRepairWhatsApp(
                  ov.ticket.customerName,
                  ov.ticket.customerPhone,
                  ov.ticket.deviceName,
                  ov.ticket.ticketNo,
                  ov.kind === 'ready_unclaimed',
                )
              "
            >
              <Icon name="message-circle" /> واتساب
            </button>
          </div>
          <div v-if="smartAlerts.overdueRepairs.length === 0" class="muted">
            مفيش تذاكر صيانة متأخرة عن ميعادها
          </div>
        </div>

        <!-- 3. أصناف وأجهزة راكدة (+30 يوم) -->
        <div class="card" data-smart-alert-stagnant>
          <div class="card-h">
            <h3>
              <Icon name="boxes" /> أصناف راكدة (+30 يوم)
              <span class="tag">{{ num(smartAlerts.stagnantProducts.length) }}</span>
            </h3>
            <span class="muted num" style="font-size: 0.8rem">
              رأس مال مجمد: <b>{{ money(smartAlerts.totalStagnantCostMinor) }}</b>
            </span>
          </div>
          <div
            v-for="st in smartAlerts.stagnantProducts.slice(0, 4)"
            :key="st.productId"
            class="li"
            data-smart-alert-stagnant-row
          >
            <div style="min-width: 0; flex: 1">
              <bdi dir="rtl" class="ell">{{ st.name }}</bdi>
              <small class="muted" style="display: block">
                {{ pcsWord(st.onHand) }} في المخزن ·
                {{
                  st.daysSinceLastSale !== null
                    ? `آخر بيع من ${num(st.daysSinceLastSale)} يوم`
                    : 'ماتحركش في آخر 30 يوم'
                }}
              </small>
            </div>
            <b class="num">{{ money(st.frozenCostMinor) }}</b>
          </div>
          <div v-if="smartAlerts.stagnantProducts.length === 0" class="muted">
            كل الأصناف المتاحة في المخزن اتحركت خلال آخر 30 يوم
          </div>
        </div>
      </div>

            </div>
<div v-show="sectionVisible('week-pay')" class="reports-panel" data-reports-panel="week-pay">
<div class="dash-grid">
        <div class="card">
          <h3>المبيعات آخر 7 أيام</h3>
          <div class="bars">
            <div
              v-for="col in todayData.week"
              :key="col.iso"
              class="bar-col"
            >
              <span class="bv num">{{ kShortMinor(col.salesMinor) }}</span>
              <div
                class="bar"
                :class="{ today: col.isToday }"
                :style="{
                  height: `${Math.max(4, Math.round((col.salesMinor / maxWeekSalesMinor) * 100))}%`,
                }"
              ></div>
              <span class="bl">{{ col.label }}</span>
            </div>
          </div>
        </div>

        <div class="card">
          <h3>طرق الدفع النهارده</h3>
          <template v-if="todayData.pay.length > 0">
            <div class="split">
              <i
                v-for="(p, i) in todayData.pay"
                :key="p.name"
                :style="{ width: `${p.v}%`, background: `var(--c${i})` }"
              ></i>
            </div>
            <div
              v-for="(p, i) in todayData.pay"
              :key="p.name"
              class="li"
            >
              <span class="dot" :style="{ background: `var(--c${i})` }"></span>
              {{ p.name }}
              <span class="sp"></span>
              <b class="num">{{ num(p.v) }}%</b>
            </div>
          </template>
          <div v-else class="muted">لسه مفيش مدفوعات النهارده</div>
        </div>
      </div>

            </div>
<div v-show="sectionVisible('recent')" class="reports-panel" data-reports-panel="recent">
<div class="dash-grid">
        <div class="card">
          <h3>آخر الفواتير</h3>
          <div class="table-wrap" style="border: 0">
            <table class="t">
              <thead>
                <tr>
                  <th>رقم</th>
                  <th>الوقت</th>
                  <th>البيّاع</th>
                  <th>العميل</th>
                  <th>الدفع</th>
                  <th>المبلغ</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="r in todayData.recent.slice(0, 7)"
                  :key="r.saleId"
                  class="hov"
                >
                  <td class="num">{{ dg(r.no) }}</td>
                  <td>{{ dg(fmtTime(new Date(r.occurredAt))) }}</td>
                  <td>{{ r.seller }}</td>
                  <td>{{ r.customer }}</td>
                  <td>{{ r.method }}</td>
                  <td><b class="num">{{ money(r.totalMinor) }}</b></td>
                </tr>
                <tr v-if="todayData.recent.length === 0">
                  <td colspan="6" class="muted">لسه مفيش فواتير النهارده</td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>

        <div class="stack">
          <div class="card">
            <h3>الأكثر مبيعًا النهارده</h3>
            <template v-if="todayData.top.length > 0">
              <div
                v-for="(item, i) in todayData.top"
                :key="item.name"
                class="li"
              >
                <span class="rank">{{ num(i + 1) }}</span>
                <bdi dir="rtl" class="ell">{{ item.name }}</bdi>
                <span class="sp"></span>
                <span class="muted num">{{ pcsWord(item.qty) }}</span>
                <b class="num">{{ money(item.salesMinor) }}</b>
              </div>
            </template>
            <div v-else class="muted">لسه مفيش مبيعات النهارده</div>
          </div>

          <div class="card">
            <h3>{{ fmtMonth(currentMonthRep.from) }} لحد النهارده</h3>
            <div class="li">
              المبيعات
              <span class="sp"></span>
              <b class="num">{{ money(currentMonthRep.T.salesMinor) }}</b>
            </div>
            <div class="li">
              عن نفس الوقت من {{ monthName(currentMonthRep.P.from) }}
              <span class="sp"></span>
              <span
                v-if="chgFormat(currentMonthVsPrev).kind === 'new'"
                class="muted"
              >
                جديد
              </span>
              <span
                v-else-if="chgFormat(currentMonthVsPrev).kind === 'zero'"
                class="ch muted"
              >
                0%
              </span>
              <span
                v-else
                class="ch"
                :class="chgFormat(currentMonthVsPrev).kind === 'up' ? 'ok-t' : 'danger-t'"
              >
                <Icon
                  :name="
                    chgFormat(currentMonthVsPrev).kind === 'up'
                      ? 'trending-up'
                      : 'trending-down'
                  "
                />
                {{ chgFormat(currentMonthVsPrev).text }}
              </span>
            </div>
            <div class="li">
              المتوقع لآخر الشهر
              <span class="sp"></span>
              <b class="num">
                {{
                  currentMonthRep.projectionMinor
                    ? money(currentMonthRep.projectionMinor)
                    : '—'
                }}
              </b>
            </div>
            <button
              type="button"
              class="btn ghost rep-more"
              data-reports-open-month
              @click="openCurrentMonthReport"
            >
              <Icon name="chart-column" /> تقرير الشهر كامل
            </button>
          </div>
        </div>
      </div>
      </div>
    </template>

    <!-- ======================= تبويب الشهر ======================= -->
    <template v-else>


<div v-show="sectionVisible('month-overview')" class="reports-panel" data-reports-panel="month-overview">
<div class="cards" data-reports-month-kpis>
        <div class="card kpi" data-reports-kpi="sales">
          <div class="label">المبيعات</div>
          <div class="value num">{{ money(monthRep.T.salesMinor) }}</div>
          <div
            v-if="chSales !== null"
            class="sub"
            :class="chSales >= 0 ? 'ok-t' : 'danger-t'"
          >
            <Icon :name="chSales >= 0 ? 'trending-up' : 'trending-down'" />
            {{ num(Math.abs(chSales)) }}% عن {{ vsPrevLabel }}
          </div>
          <div
            v-if="chYoy !== null"
            class="sub"
            :class="chYoy >= 0 ? 'ok-t' : 'danger-t'"
          >
            <Icon :name="chYoy >= 0 ? 'trending-up' : 'trending-down'" />
            {{ num(Math.abs(chYoy)) }}% عن {{ vsYearLabel }}
          </div>
        </div>

        <div class="card kpi" data-reports-kpi="profit">
          <div class="label">المكسب الكلي<template v-if="monthNetRecorded"> حسب المسجل</template></div>
          <div class="value num">{{ monthNet ? money(monthNet.totalProfitMinor) : 'مصدر ناقص' }}</div>
          <div class="sub muted">مكسب البضاعة {{ money(monthRep.T.profitMinor) }} · هامش البضاعة {{ num(monthMarginPct) }}%<template v-if="baseState === 'ready' && !monthSalesCostsComplete"> — تكلفة ناقصة</template></div>
          <div
            v-if="chProfit !== null"
            class="sub"
            :class="chProfit >= 0 ? 'ok-t' : 'danger-t'"
          >
            <Icon :name="chProfit >= 0 ? 'trending-up' : 'trending-down'" />
            {{ num(Math.abs(chProfit)) }}% عن {{ vsPrevLabel }}
          </div>
        </div>

        <div class="card kpi" data-reports-kpi="net-profit">
          <div class="label">صافي المكسب<template v-if="monthNetRecorded"> حسب المسجل</template></div>
          <div class="value num" :class="{ 'danger-t': monthNetMinor !== null && monthNetMinor < 0 }">
            {{ monthNetMinor === null ? (baseState === 'loading' || monthState === 'loading' ? 'جاري التحميل…' : 'مصدر ناقص') : money(monthNetMinor) }}
          </div>
          <div class="sub muted">{{ monthExpenses == null ? 'مصدر المصروفات لم يصل بعد' : `بعد ${money(monthExpensesMinor)} مصاريف كلية في الشهر` }}<template v-if="monthNetRecorded"> · حسب المسجل</template><template v-if="baseState === 'ready' && !monthSalesCostsComplete"> — تكلفة ناقصة</template></div>
        </div>

        <div
          v-if="monthState !== 'loading' && baseState !== 'loading' && monthNetRecorded"
          class="note warn reports-net-blocker"
          data-reports-net-profit-recorded
        >
          <p>صافي الشهر حسب المسجل وقد يتغير بعد المراجعة: {{ monthRepairNetBlockerText }}.</p>
          <button
            v-if="(monthRepairNetBlockers?.pendingPartsCount ?? 0) > 0"
            type="button"
            class="btn sm"
            data-reports-review-repair-net
            @click="emit('goScreen', 'repairs')"
          >
            راجع تسويات الصيانة
          </button>
        </div>

        <div
          v-if="monthState !== 'loading' && baseState !== 'loading' && monthNetMinor === null && monthRepairNetBlockerText"
          class="note warn reports-net-blocker"
          data-reports-net-profit-blocker
        >
          <p>الصافي متوقف بسبب {{ monthRepairNetBlockerText }}.</p>
          <button
            v-if="(monthRepairNetBlockers?.pendingPartsCount ?? 0) > 0"
            type="button"
            class="btn sm"
            data-reports-review-repair-net
            @click="emit('goScreen', 'repairs')"
          >
            راجع تسويات الصيانة
          </button>
          <span v-if="(monthRepairNetBlockers?.unresolvedRefundCount ?? 0) > 0" class="sub muted">
            راجع إثبات الاسترداد من شاشة الوردية.
          </span>
        </div>

        <div class="card kpi" data-reports-kpi="invoices">
          <div class="label">عدد الفواتير</div>
          <div class="value num">{{ num(monthRep.T.invoices) }}</div>
          <div class="sub muted">متوسط الفاتورة {{ money(monthRep.T.avgMinor) }}</div>
        </div>

        <div class="card kpi" data-reports-kpi="phones">
          <div class="label">الموبايلات</div>
          <div class="value num">{{ num(monthRep.phones.all) }}</div>
          <div class="sub muted">
            جديد {{ num(monthRep.phones.fresh) }} · مستعمل
            {{ num(monthRep.phones.used) }}
          </div>
        </div>

        <div
          v-if="monthRep.live"
          class="card kpi"
          data-reports-kpi="projection"
        >
          <div class="label">المتوقع لآخر الشهر</div>
          <div class="value num">
            {{
              monthRep.projectionMinor
                ? money(monthRep.projectionMinor)
                : '—'
            }}
          </div>
          <div class="sub muted">
            {{
              monthRep.projectionMinor
                ? `لو فضل متوسط اليوم ${money(monthRep.perDayMinor)}`
                : 'بيبان بعد أول يوم'
            }}
          </div>
        </div>
        <div
          v-else
          class="card kpi"
          data-reports-kpi="projection"
        >
          <div class="label">متوسط اليوم</div>
          <div class="value num">{{ money(monthRep.perDayMinor) }}</div>
          <div class="sub muted">في {{ num(monthRep.days.length) }} يوم</div>
        </div>
      </div>

      </div>
      <!-- التقييم + التصنيفات والبيّاعين -->
<div v-show="sectionVisible('evaluation')" class="reports-panel" data-reports-panel="evaluation">
<div class="dash-grid">
        <div class="card ev" data-reports-evaluation>
          <h3>التقييم</h3>
          <div
            class="ev-verdict"
            :class="monthRep.verdict.tone"
            data-reports-verdict
          >
            <Icon
              :name="
                monthRep.verdict.tone === 'good'
                  ? 'trending-up'
                  : monthRep.verdict.tone === 'warn'
                    ? 'trending-down'
                    : 'chart-column'
              "
            />
            <div>
              <b data-reports-verdict-word>{{ monthRating.word }}</b>
              <small>{{ verdictText }}</small>
              <small v-if="monthRep.rank">
                الترتيب بمتوسط مبيعات اليوم{{
                  monthRep.live ? '، من غير النهارده' : ''
                }}
              </small>
            </div>
          </div>

          <div
            v-for="n in monthRep.notes"
            :key="n.key"
            class="ev-li"
            :data-note="n.key"
            :data-tone="n.tone"
          >
            <span
              class="tag"
              :class="
                n.tone === 'good'
                  ? 'ok'
                  : n.tone === 'warn'
                    ? 'warn'
                    : ''
              "
            >
              {{
                n.tone === 'good'
                  ? 'كويس'
                  : n.tone === 'warn'
                    ? 'خلي بالك'
                    : 'معلومة'
              }}
            </span>
            <span v-if="n.key === 'top'">
              أكتر صنف جاب فلوس:
              <bdi dir="rtl">{{ n.name }}</bdi>
              ({{ pcsWord(n.qty) }}، {{ money(n.salesMinor) }})
            </span>
            <span v-else>{{ notePrefixText(n) }}</span>
          </div>
        </div>

        <div class="stack">
          <div class="card narrow" data-reports-cats>
            <h3>التصنيفات</h3>
            <div class="table-wrap" style="border: 0">
              <table class="t sv-t">
                <thead>
                  <tr>
                    <th>التصنيف</th>
                    <th class="ta-n">المبيعات</th>
                    <th>النسبة</th>
                    <th class="ta-n">التغيير</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="c in monthRep.cats" :key="c.id">
                    <td>{{ categoryNameById(c.id, c.name) }}</td>
                    <td class="ta-n num"><b>{{ money(c.salesMinor) }}</b></td>
                    <td>
                      <span class="sv-share">
                        <i :style="{ width: `${sharePct(c.salesMinor, totalCatsSalesMinor)}%` }"></i>
                      </span>
                      <span class="num">{{ num(sharePct(c.salesMinor, totalCatsSalesMinor)) }}%</span>
                    </td>
                    <td class="ta-n">
                      <span v-if="chgFormat(c.ch).kind === 'new'" class="muted">جديد</span>
                      <span v-else-if="chgFormat(c.ch).kind === 'zero'" class="ch muted">0%</span>
                      <span
                        v-else
                        class="ch"
                        :class="chgFormat(c.ch).kind === 'up' ? 'ok-t' : 'danger-t'"
                      >
                        <Icon
                          :name="
                            chgFormat(c.ch).kind === 'up'
                              ? 'trending-up'
                              : 'trending-down'
                          "
                        />
                        {{ chgFormat(c.ch).text }}
                      </span>
                    </td>
                  </tr>
                  <tr v-if="monthRep.cats.length === 0">
                    <td colspan="4" class="muted">لسه مفيش مبيعات في الشهر ده</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>

          <div class="card narrow" data-reports-sellers>
            <h3>البيّاعين</h3>
            <div class="table-wrap" style="border: 0">
              <table class="t sv-t">
                <thead>
                  <tr>
                    <th>البيّاع</th>
                    <th class="ta-n">الفواتير</th>
                    <th class="ta-n">المبيعات</th>
                    <th class="ta-n">متوسط الفاتورة</th>
                    <th class="ta-n">التغيير</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="u in monthRep.sellers" :key="u.id">
                    <td>{{ userNameById(u.id, u.name) }}</td>
                    <td class="ta-n num">{{ num(u.invoices) }}</td>
                    <td class="ta-n num"><b>{{ money(u.salesMinor) }}</b></td>
                    <td class="ta-n num">{{ money(u.avgMinor) }}</td>
                    <td class="ta-n">
                      <span v-if="chgFormat(u.ch).kind === 'new'" class="muted">جديد</span>
                      <span v-else-if="chgFormat(u.ch).kind === 'zero'" class="ch muted">0%</span>
                      <span
                        v-else
                        class="ch"
                        :class="chgFormat(u.ch).kind === 'up' ? 'ok-t' : 'danger-t'"
                      >
                        <Icon
                          :name="
                            chgFormat(u.ch).kind === 'up'
                              ? 'trending-up'
                              : 'trending-down'
                          "
                        />
                        {{ chgFormat(u.ch).text }}
                      </span>
                    </td>
                  </tr>
                  <tr v-if="monthRep.sellers.length === 0">
                    <td colspan="5" class="muted">لسه مفيش مبيعات في الشهر ده</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>
        </div>
      </div>

      <!-- يوم بيوم -->
            </div>
<div v-show="sectionVisible('daily')" class="reports-panel" data-reports-panel="daily">
<div class="card" data-reports-daily>
        <h3>
          يوم بيوم
          <span class="sp"></span>
          <span class="muted rep-hint">دوس على أي يوم تشوف فواتيره</span>
        </h3>
        <div class="bars dense">
          <template v-for="col in monthDailyColumns" :key="col.iso">
            <button
              v-if="col.active"
              type="button"
              class="bar-col"
              data-reports-day-bar
              :data-d="col.iso"
              :title="`${fmtDayDate(col.date)}: ${money(col.salesMinor)} — افتح فواتيره`"
              :aria-label="`${fmtDayDate(col.date)}: ${money(col.salesMinor)}`"
              @click="openDayInSales(col.iso)"
            >
              <span class="bv num">
                {{ col.isBest ? kShortMinor(col.salesMinor) : '' }}
              </span>
              <div
                class="bar"
                :class="{ today: col.isBest }"
                :style="{ height: `${col.heightPct}%` }"
              ></div>
              <span class="bl num">{{ num(col.dayNum) }}</span>
            </button>
            <div
              v-else
              class="bar-col later"
              aria-hidden="true"
            >
              <span class="bv"></span>
              <div class="bar ghost" style="height: 6%"></div>
              <span class="bl num">{{ num(col.dayNum) }}</span>
            </div>
          </template>
        </div>
      </div>

      <!-- الأصناف الأكتر مبيعًا + طرق الدفع -->
            </div>
<div v-show="sectionVisible('products-pay')" class="reports-panel" data-reports-panel="products-pay">
<div class="dash-grid">
        <div class="card" data-reports-products>
          <h3>الأصناف الأكتر مبيعًا</h3>
          <div class="table-wrap" style="border: 0">
            <table class="t sv-t">
              <thead>
                <tr>
                  <th>الصنف</th>
                  <th class="ta-n">القطع</th>
                  <th class="ta-n">المبيعات</th>
                  <th class="ta-n">التغيير</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="p in monthRep.products.slice(0, 8)"
                  :key="p.key"
                >
                  <td><bdi dir="rtl">{{ p.name }}</bdi></td>
                  <td class="ta-n num">{{ num(p.qty) }}</td>
                  <td class="ta-n num"><b>{{ money(p.salesMinor) }}</b></td>
                  <td class="ta-n">
                    <span v-if="chgFormat(p.ch).kind === 'new'" class="muted">جديد</span>
                    <span v-else-if="chgFormat(p.ch).kind === 'zero'" class="ch muted">0%</span>
                    <span
                      v-else
                      class="ch"
                      :class="chgFormat(p.ch).kind === 'up' ? 'ok-t' : 'danger-t'"
                    >
                      <Icon
                        :name="
                          chgFormat(p.ch).kind === 'up'
                            ? 'trending-up'
                            : 'trending-down'
                        "
                      />
                      {{ chgFormat(p.ch).text }}
                    </span>
                  </td>
                </tr>
                <tr v-if="monthRep.products.length === 0">
                  <td colspan="4" class="muted">لسه مفيش مبيعات في الشهر ده</td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>

        <div class="card narrow" data-reports-methods>
          <h3>طرق الدفع</h3>
          <div class="table-wrap" style="border: 0">
            <table class="t sv-t">
              <thead>
                <tr>
                  <th>الطريقة</th>
                  <th class="ta-n">المبلغ</th>
                  <th>النسبة</th>
                  <th class="ta-n">التغيير</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="m in monthRep.methods" :key="m.id">
                  <td>{{ m.name }}</td>
                  <td class="ta-n num"><b>{{ money(m.amountMinor) }}</b></td>
                  <td>
                    <span class="sv-share">
                      <i :style="{ width: `${sharePct(m.amountMinor, monthRep.T.salesMinor)}%` }"></i>
                    </span>
                    <span class="num">{{ num(sharePct(m.amountMinor, monthRep.T.salesMinor)) }}%</span>
                  </td>
                  <td class="ta-n">
                    <span v-if="chgFormat(m.ch).kind === 'new'" class="muted">جديد</span>
                    <span v-else-if="chgFormat(m.ch).kind === 'zero'" class="ch muted">0%</span>
                    <span
                      v-else
                      class="ch"
                      :class="chgFormat(m.ch).kind === 'up' ? 'ok-t' : 'danger-t'"
                    >
                      <Icon
                        :name="
                          chgFormat(m.ch).kind === 'up'
                            ? 'trending-up'
                            : 'trending-down'
                        "
                      />
                      {{ chgFormat(m.ch).text }}
                    </span>
                  </td>
                </tr>
                <tr v-if="monthRep.methods.length === 0">
                  <td colspan="4" class="muted">لسه مفيش مبيعات في الشهر ده</td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>

      <!-- إيراد الصيانة لوحده والسوفت وير لوحده والخدمات في الشهر -->
            </div>
<div v-show="sectionVisible('services-expenses')" class="reports-panel" data-reports-panel="services-expenses">
<div class="card" data-reports-repairs-summary>
        <h3>الصيانة والسوفت وير وعمولات المحافظ في الشهر</h3>
        <div class="cards">
          <div class="card kpi" data-reports-month-hardware>
            <div class="label"><Icon name="wrench" /> فلوس الصيانة لوحدها</div>
            <div class="value num">{{ monthRepairs == null ? 'غير متاح' : money(monthHardwareRevenueMinor) }}</div>
            <div class="sub muted">
              <template v-if="monthRepairs == null">تعذر تحميل المصدر</template>
              <template v-else>
                {{ num(monthRepairs.hardware.deliveredCount) }} جهاز مُسلّم ·
                صافي مكسب
                {{ (monthRepairs.hardware.netProfitMinor ?? monthRepairs.hardware.recordedProfitMinor) == null ? 'لا يوجد مكسب مسجل' : money((monthRepairs.hardware.netProfitMinor ?? monthRepairs.hardware.recordedProfitMinor)!) }}<template v-if="monthRepairs.hardware.netProfitMinor == null && monthRepairs.hardware.recordedProfitMinor != null"> حسب المسجل</template>
              </template>
            </div>
          </div>

          <div class="card kpi" data-reports-month-software>
            <div class="label"><Icon name="smartphone" /> فلوس السوفت وير لوحدها</div>
            <div class="value num">{{ monthRepairs == null ? 'غير متاح' : money(monthSoftwareRevenueMinor) }}</div>
            <div class="sub muted">
              <template v-if="monthRepairs == null">تعذر تحميل المصدر</template>
              <template v-else>
                {{ num(monthRepairs.software.deliveredCount) }} عملية سوفت ·
                صافي مكسب
                {{ (monthRepairs.software.netProfitMinor ?? monthRepairs.software.recordedProfitMinor) == null ? 'لا يوجد مكسب مسجل' : money((monthRepairs.software.netProfitMinor ?? monthRepairs.software.recordedProfitMinor)!) }}<template v-if="monthRepairs.software.netProfitMinor == null && monthRepairs.software.recordedProfitMinor != null"> حسب المسجل</template>
              </template>
            </div>
          </div>

          <div class="card kpi" data-reports-month-wallet-fees>
            <div class="label"><Icon name="wallet" /> عمولات المحافظ والفواتير</div>
            <div class="value num">{{ monthWalletFeesByEvent == null ? 'غير متاح' : money(monthWalletFeesMinor) }}</div>
            <div class="sub muted">
              {{ monthWallets == null ? 'تعذر تحميل المصدر' : `${num(monthWallets.servicesWindow.servicesCount)} عملية خدمة` }}
            </div>
          </div>

          <div class="card kpi" data-reports-month-expenses>
            <div class="label"><Icon name="hand-coins" /> المصاريف الكلية في الشهر</div>
            <div class="value num danger-t">{{ monthExpenses == null ? 'غير متاح' : money(monthExpensesMinor) }}</div>
            <div class="sub muted">
              <template v-if="monthExpenses == null">تعذر تحميل المصدر</template>
              <template v-else>
                من الدرج {{ money(monthExpenses.drawerMinor) }} · من برّه
                {{ money(monthExpenses.outsideMinor) }}
              </template>
            </div>
          </div>
        </div>

        <div v-if="monthNet" class="dr-total">
          <span>المكسب الكلي (كل الأقسام)<template v-if="monthNetRecorded"> — حسب المسجل</template></span>
          <strong class="num" data-reports-month-total-profit>{{ money(monthNet.totalProfitMinor) }}</strong>
        </div>
        <div class="dr-total" :class="monthNetMinor === null ? 'warn' : monthNetMinor < 0 ? 'danger-t' : 'ok-t'">
          <span>صافي الشهر بعد المصاريف الكلية<template v-if="monthNetRecorded"> — حسب المسجل</template></span>
          <strong class="num" data-reports-month-net>{{ monthNetMinor === null ? (baseState === 'loading' || monthState === 'loading' ? 'جاري التحميل…' : 'مصدر ناقص') : money(monthNetMinor) }}</strong>
        </div>
      </div>

      <!-- آخر N شهور -->
            </div>
<div v-show="sectionVisible('months-history')" class="reports-panel" data-reports-panel="months-history">
<div class="card" data-reports-months-history>
        <h3>آخر {{ nMonthsLabel(monthRep.months.length) }}</h3>
        <div class="bars months">
          <button
            v-for="m in monthRep.months"
            :key="m.key"
            type="button"
            class="bar-col"
            data-reports-month-bar
            :data-m="m.key"
            :title="`${fmtMonth(m.from)}: ${money(m.salesMinor)}${
              m.live && monthRep.projectionMinor
                ? ` — المتوقع ${money(monthRep.projectionMinor)}`
                : ''
            }`"
            :aria-label="`${fmtMonth(m.from)}: ${money(m.salesMinor)}`"
            @click="pickMonthKey(m.key)"
          >
            <span class="bv num">
              {{
                kShortMinor(
                  m.live && monthRep.projectionMinor
                    ? monthRep.projectionMinor
                    : m.salesMinor,
                )
              }}
            </span>
            <div
              class="bar-stack"
              :style="{
                height: `${Math.max(
                  3,
                  Math.round(
                    (((m.live && monthRep.projectionMinor
                      ? Math.max(m.salesMinor, monthRep.projectionMinor)
                      : m.salesMinor) /
                      maxMonthBarMinor) *
                      100),
                  ),
                )}%`,
              }"
            >
              <div
                v-if="
                  m.live &&
                  monthRep.projectionMinor &&
                  monthRep.projectionMinor > m.salesMinor
                "
                class="bar ghost"
                :style="{ flex: monthRep.projectionMinor - m.salesMinor }"
              ></div>
              <div
                class="bar"
                :class="{ today: m.key === monthKey(monthRep.from) }"
                :style="{ flex: m.salesMinor || 1 }"
              ></div>
            </div>
            <span class="bl">{{ monthName(m.from) }}</span>
          </button>
        </div>

        <div class="table-wrap" style="border: 0">
          <table class="t sv-t">
            <thead>
              <tr>
                <th>الشهر</th>
                <th class="ta-n">المبيعات</th>
                <th class="ta-n">عن اللي قبله</th>
                <th class="ta-n">مكسب البضاعة</th>
                <th class="ta-n">هامش البضاعة</th>
                <th class="ta-n">الفواتير</th>
                <th class="ta-n">متوسط اليوم</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="m in monthsTableRows"
                :key="m.key"
                class="hov click"
                :class="{ on: m.key === monthKey(monthRep.from) }"
                data-reports-month-row
                :data-m="m.key"
                @click="pickMonthKey(m.key)"
              >
                <td>
                  {{ fmtMonth(m.from) }}
                  <span v-if="m.live" class="muted">(لحد النهارده)</span>
                </td>
                <td class="ta-n num"><b>{{ money(m.salesMinor) }}</b></td>
                <td class="ta-n">
                  <span v-if="!m.hasPrev" class="muted">—</span>
                  <span v-else-if="chgFormat(m.ch).kind === 'new'" class="muted">جديد</span>
                  <span v-else-if="chgFormat(m.ch).kind === 'zero'" class="ch muted">0%</span>
                  <span
                    v-else
                    class="ch"
                    :class="chgFormat(m.ch).kind === 'up' ? 'ok-t' : 'danger-t'"
                  >
                    <Icon
                      :name="
                        chgFormat(m.ch).kind === 'up'
                          ? 'trending-up'
                          : 'trending-down'
                      "
                    />
                    {{ chgFormat(m.ch).text }}
                  </span>
                </td>
                <td class="ta-n num">{{ money(m.profitMinor) }}<small v-if="!m.costsComplete" class="muted"> حسب المسجل — تكلفة ناقصة</small></td>
                <td class="ta-n num">{{ num(m.margin) }}%</td>
                <td class="ta-n num">{{ num(m.invoices) }}</td>
                <td class="ta-n num">{{ money(m.perDayMinor) }}</td>
              </tr>
              <tr v-if="monthsTableRows.length === 0">
                <td colspan="7" class="muted">لسه مفيش مبيعات في السجل</td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
      </div>
    </template>
    </template>
<div v-show="sectionVisible('invoice-ledger')" class="reports-panel" data-reports-panel="invoice-ledger">
<section v-if="activeAvailability !== 'ready' && activeDetailsAvailability === 'ready'" class="card" data-reports-reversal-ledger>
      <h3>سجل فواتير البيع للفترة <InfoTip below label="عن سجل فواتير الفترة">هذه فواتيرها الأصلية، وليست صافي المبيعات بعد المرتجعات والإلغاءات. التفاصيل المتاحة ظاهرة للمراجعة، وأي نقص موضح في التحذير أعلى التقرير.</InfoTip></h3>
      <div class="table-wrap">
        <table class="t">
          <thead><tr><th>الفاتورة</th><th>الوقت</th><th>البائع</th><th>العميل</th><th>المبلغ الأصلي</th><th>حالة السجل</th></tr></thead>
          <tbody>
            <tr v-for="sale in reversalInvoiceRows" :key="sale.saleId" data-reports-reversal-invoice>
              <td class="num">{{ sale.reference }}</td>
              <td>{{ fmtLong(new Date(sale.occurredAt)) }} {{ fmtTime(new Date(sale.occurredAt)) }}</td>
              <td>{{ sale.sellerName }}</td>
              <td>{{ sale.customerName || 'بدون عميل مسجل' }}</td>
              <td class="num">{{ money(sale.totalMinor) }}</td>
              <td>{{ sale.isCancelled ? 'ملغاة' : (sale.returnCount ?? 0) > 0 || sale.alreadyRefundedMinor > 0 ? 'لها مرتجع مسجل' : 'بيع أصلي' }}</td>
            </tr>
            <tr v-if="reversalInvoiceRows.length === 0"><td colspan="6" class="muted">لا توجد فواتير بيع مسجلة في الفترة.</td></tr>
          </tbody>
        </table>
      </div>
    </section>
    </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* تقييم النهارده (`ADR-047`): كلمة واحدة كبيرة، والسبب جنبها. */
.day-rating {
  display: flex;
  align-items: stretch;
  gap: 16px;
  margin-bottom: 14px;
  border-inline-start: 5px solid var(--border);
}

.day-rating-summary {
  display: flex;
  align-items: stretch;
  gap: 16px;
  margin-bottom: 14px;
  border: 1px solid var(--border);
}

.day-rating.good { border-inline-start-color: var(--ok); }
.day-rating.ok { border-inline-start-color: var(--accent-text); }
.day-rating.warn { border-inline-start-color: var(--warn); }
.day-rating.danger { border-inline-start-color: var(--danger); }

.dr-word {
  display: grid;
  align-content: center;
  justify-items: center;
  gap: 2px;
  min-width: 130px;
  padding-inline-end: 16px;
  border-inline-end: 1px solid var(--border);
}

.dr-word small {
  color: var(--muted);
  font-size: 0.8rem;
}

.dr-word strong {
  font-size: 1.6rem;
  line-height: 1.2;
}

.day-rating.good .dr-word strong { color: var(--ok); }
.day-rating.ok .dr-word strong { color: var(--accent-text); }
.day-rating.warn .dr-word strong { color: var(--warn); }
.day-rating.danger .dr-word strong { color: var(--danger); }
.day-rating-summary.good .dr-word strong { color: var(--ok); }
.day-rating-summary.ok .dr-word strong { color: var(--accent-text); }
.day-rating-summary.warn .dr-word strong { color: var(--warn); }
.day-rating-summary.danger .dr-word strong { color: var(--danger); }

.dr-body {
  display: grid;
  gap: 6px;
  align-content: center;
}

.dr-line {
  margin: 0;
  font-weight: 600;
}

.dr-reasons {
  margin: 0;
  padding-inline-start: 18px;
  color: var(--muted);
  font-size: 0.85rem;
  display: grid;
  gap: 2px;
}

.dr-total {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  margin-top: 10px;
  padding-top: 10px;
  border-top: 1px dashed var(--border);
  font-weight: 700;
}

.dr-total strong { font-size: 1.15rem; }

.reports-net-blocker {
  grid-column: 1 / -1;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  flex-wrap: wrap;
}

/* ملخص المكاسب فوق: إطار مميز اللون (لون المحل) فيه صافي اليوم وصافي
   الشهر، وتحته تقسيمة يمين/نص/شمال بنفس هوية السيستم. */
.reports-top-summary {
  border: 2px solid var(--accent-text);
  background: color-mix(in srgb, var(--accent-text) 10%, var(--surface));
  border-radius: var(--r-l);
  padding: 14px;
  display: grid;
  grid-template-columns: 1fr 1fr 1fr;
  gap: 12px;
}
.rts-panel {
  border: 1px solid var(--border);
  border-radius: var(--r-l);
  padding: 12px 14px;
  display: grid;
  gap: 2px;
  align-content: start;
}
.rts-panel.day { background: var(--accent-weak); }
.rts-panel.month { background: color-mix(in srgb, var(--ok) 12%, var(--surface)); }
.rts-panel.year { background: var(--surface); }
.rts-head {
  display: flex; align-items: baseline; justify-content: space-between; gap: 10px;
  font-weight: 700; font-size: 1.02rem;
}
.rts-head small { color: var(--muted); font-weight: 500; font-size: .82rem; }
.rts-net { font-size: 1.9rem; line-height: 1.25; color: var(--ok); }
.rts-net.danger-t { color: var(--danger); }
.rts-sub { color: var(--text-2); font-size: .88rem; }
.rts-breakdown { display: grid; gap: 3px; margin-top: 8px; padding-top: 8px; border-top: 1px solid var(--border); }
.rts-breakdown > div { display: grid; grid-template-columns: 130px auto; align-items: baseline; gap: 12px; }
.rts-breakdown span { color: var(--text-2); font-size: .88rem; }
.rts-breakdown b { font-size: .95rem; }
.rts-breakdown .rts-total { padding-top: 5px; border-top: 1px solid var(--border); }
.rts-breakdown .rts-total span, .rts-breakdown .rts-total b { color: var(--text); font-weight: 800; }
.rts-items {
  grid-column: 1 / -1;
  display: grid; grid-template-columns: repeat(5, 1fr); gap: 10px;
}
.rts-item {
  background: var(--surface); border: 1px solid var(--border);
  border-radius: var(--r-m); padding: 8px 12px;
  display: flex; align-items: baseline; justify-content: space-between; gap: 8px;
}
.rts-item span { color: var(--muted); font-size: .85rem; }
.rts-item b { font-size: 1.05rem; }

/* تصور ChatGPT: تبويبات فوق المحتوى بدل الأعمدة الثلاثة (طلب المالك
   2027-01-01). التصنيفات تبويبات، وعناصرها صف اختيارات تحتها،
   والمحتوى بعرض الشاشة كله. */
.reports-layout {
  display: grid;
  grid-template-columns: 1fr;
  gap: 10px;
  align-items: start;
  margin-top: 14px;
}
.reports-categories {
  display: flex; gap: 6px; flex-wrap: wrap;
  position: sticky; top: 0; z-index: 5; background: var(--bg, var(--surface)); padding: 8px 0;
}
.reports-items {
  display: flex; gap: 6px; flex-wrap: wrap;
}
.reports-categories button, .reports-items button {
  border: 1px solid var(--border); background: var(--surface-3); color: var(--text);
  font: inherit; font-weight: 600; text-align: center; cursor: pointer;
  padding: 10px 18px; border-radius: var(--r-m) var(--r-m) 0 0; width: auto;
}
.reports-items button {
  border-radius: 999px; padding: 7px 14px; background: var(--surface);
}
.reports-categories button:hover, .reports-items button:hover { background: var(--surface-3); }
.reports-categories button.on {
  background: var(--accent-fill); color: var(--on-accent);
}
.reports-items button.on {
  background: var(--accent-weak); border-color: var(--accent-text); color: var(--accent-text);
}
.reports-content { min-width: 0; display: grid; gap: 14px; align-content: start; }
.reports-panel { min-width: 0; }
/* ترتيب الصفحة الكاملة: نظرة، تفاصيل، سجلات — زي ترتيب الاختيارات. */
.reports-content > [data-reports-panel="day-overview"],
.reports-content > [data-reports-panel="month-overview"] { order: 1; }
.reports-content > [data-reports-panel="day-kpis"],
.reports-content > [data-reports-panel="evaluation"] { order: 2; }
.reports-content > [data-reports-panel="alerts"],
.reports-content > [data-reports-panel="daily"] { order: 3; }
.reports-content > [data-reports-panel="week-pay"],
.reports-content > [data-reports-panel="products-pay"] { order: 4; }
.reports-content > [data-reports-panel="recent"],
.reports-content > [data-reports-panel="services-expenses"] { order: 5; }
.reports-content > [data-reports-panel="months-history"] { order: 6; }
.reports-content > [data-reports-panel="event-summary"] { order: 7; }
.reports-content > [data-reports-panel="event-ledger"] { order: 8; }
.reports-content > [data-reports-panel="invoice-ledger"] { order: 9; }

.event-ledger > summary { cursor: pointer; font-weight: 600; padding: 8px 0; }

@media (max-width: 900px) {
  .reports-top-summary { grid-template-columns: 1fr; }
  .rts-items { grid-template-columns: repeat(2, 1fr); }
  .reports-layout { grid-template-columns: 1fr; }
  .reports-categories, .reports-items {
    display: flex; overflow-x: auto; position: static; padding: 6px;
  }
  .reports-categories button, .reports-items button {
    width: auto; flex: none; white-space: nowrap; padding: 8px 12px;
  }
}

/* الطباعة بتطبع التقرير كله: كل الأقسام تظهر في الورق، والقوائم تختفي. */
@media print {
  .reports-categories, .reports-items { display: none !important; }
  .reports-layout { display: block; }
  .reports-panel { display: block !important; margin-bottom: 14px; }
  .event-ledger:not([open]) > *:not(summary) { display: block !important; }
  .event-ledger > summary { border: 0; padding-inline: 0; }
  .event-ledger::details-content { content-visibility: visible; }
}

.reports-head-row { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; margin-bottom: 12px; }
.reports-period-groups { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; }

.reports-period-line { margin: 8px 2px; color: var(--muted); font-size: 13px; }
.reports-main-grid { display: grid; grid-template-columns: 1.2fr .8fr; gap: 12px; }
.reports-dist-card h3 { margin: 0 0 10px; }
.dist-head { display: grid; grid-template-columns: 150px 130px; gap: 14px; justify-content: start; }
.dist-bar { height: 12px; border-radius: 6px; background: var(--border); overflow: hidden; margin: 4px 0 12px; }
.dist-bar i { display: block; height: 100%; background: var(--accent); }
.reports-small-cards { display: grid; grid-template-columns: repeat(3, 1fr); gap: 12px; margin-top: 12px; }
@media (max-width: 900px) { .reports-main-grid, .reports-small-cards { grid-template-columns: 1fr; } }
.rts-panel { text-align: start; cursor: pointer; font: inherit; }
.rts-panel.on { outline: 2px solid var(--accent); outline-offset: -2px; }
</style>
