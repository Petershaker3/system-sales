<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import type { Session } from '../../api/identity';
import {
  addRepairFaultPreset,
  hideRepairFaultPreset,
  cancelRepair,
  createRepair,
  deliverRepair,
  repairsOverview,
  recordManualRepairCancellationDate,
  updateRepairStatus,
  updateRepair,
  issueRepairPart,
  repairPartIssues,
  repairPartProducts,
  repairDamagedStock,
  recordRepairPartDisposition,
  acknowledgeLegacyRepairPartsUsed,
  recordHistoricalCancelledRepairPartsCost,
  type RepairPartDisposition,
  type RepairPartIssue,
  type RepairPartProduct,
  type RepairDamagedStockEntry,
  type RepairKindFinancialBucket,
  type RepairPayMethod,
  type RepairServiceKind,
  type RepairStatusId,
  type RepairTechnicianSummary,
  type RepairTicket,
} from '../../api/repairs';
import { listCustomers, type Customer } from '../../api/customer';
import { listBrands, createBrand, type BrandEntry } from '../../api/brands';
import { listSuppliers, createSupplier, type Supplier } from '../../api/inventory';
import { appearance } from '../../ui/appearance';
import { withOwnerApproval } from '../../shell/approval';
import { describeError } from '../../api/errors';
import { fmtDate, fmtLong, money, moneyInputValue, moneyUnitWord, parseMoney } from '../../ui/format';
import WalletNumberChips from '../pos/WalletNumberChips.vue';
import CustomerPhoneField from '../../components/CustomerPhoneField.vue';
import { copyWhatsAppMessage, openWhatsAppChat } from '../../ui/whatsapp';
import Icon from '../../ui/Icon.vue';
import PeriodBar from '../../components/PeriodBar.vue';
import { periodBounds, type PeriodSelection } from '../../ui/period';
import CameraScanButton from '../../ui/CameraScanButton.vue';
import type { ScanReading } from '../../ui/scan';
import Modal from '../../ui/Modal.vue';
import {
  buildRepairWhatsAppMessage,
  filterRepairTickets,
  HARDWARE_QUICK_ISSUES,
  nextKanbanStatus,
  paginateRepairTickets,
  payMethodLabel,
  REPAIR_ACCESSORIES,
  REPAIR_KANBAN_STATUSES,
  REPAIR_PAY_METHODS,
  REPAIR_WARRANTY_OPTIONS,
  replaceRepairTicket,
  serviceKindLabel,
  SOFTWARE_QUICK_ISSUES,
} from './repairs';
import { partsCostForSubmission } from './cost-submission';

const props = defineProps<{
  session: Session;
}>();

const emit = defineEmits<{
  changed: [];
}>();

const egp = money;

/**
 * A ticket without a name is not incomplete — it is a walk-in (`ADR-044`). The card
 * says so instead of showing an empty line the shop would read as a bug.
 */
function customerLabel(t: { readonly customerName: string }): string {
  const name = t.customerName.trim();
  return name === '' ? 'بدون اسم' : name;
}

const loading = ref(false);
const errorBanner = ref('');
const okBanner = ref('');
const shopName = ref('محل النور للموبايلات');

/**
 * «الكل»، مش «النهارده» (قرار صاحب المحل، 2026-11-05).
 *
 * كل شاشة تانية بتفتح على النهارده، والاستثناء ده مقصود: شاشة الصيانة مش تقرير عن
 * مبيعات النهارده، هي قائمة شغل مفتوح — جهاز مستني قطعة من تلات أيام لازم يبان
 * وإنت فاتح الشاشة الصبح. «النهارده» موجود كزرار جنبه لو المالك عايز يقفل يومه.
 * ما تحوّلهاش لـ«النهارده» عشان «تبقى زي الباقي»: ده غلط مقصود، مش سهو.
 */
const period = ref<PeriodSelection>({ kind: 'all' });
function selectedRepairRange() {
  const b = periodBounds(period.value);
  return { fromTs: b.fromMs, toTs: b.toMs };
}
const kindFilter = ref<'all' | RepairServiceKind>('all');
const techFilter = ref<string>('all');
const searchQuery = ref('');
const partsRegisterOpen = ref(false);

const tickets = ref<readonly RepairTicket[]>([]);
const emptyBucket = (kind: string): RepairKindFinancialBucket => ({
  serviceKind: kind,
  ticketsCount: 0,
  openCount: 0,
  readyCount: 0,
  deliveredCount: 0,
  cancelledCount: 0,
  verifiedRefundMinor: 0,
  unresolvedRefundCount: 0,
  depositCollectedMinor: 0,
  deliveryCollectedMinor: 0,
  totalRevenueMinor: 0,
  cashCollectedMinor: 0,
  vfCollectedMinor: 0,
  instapayCollectedMinor: 0,
  cardCollectedMinor: 0,
  partsCostMinor: props.session.role === 'manager' ? 0 : null,
  netProfitMinor: props.session.role === 'manager' ? 0 : null,
});

const hardwareBucket = ref<RepairKindFinancialBucket>(emptyBucket('hardware'));
const softwareBucket = ref<RepairKindFinancialBucket>(emptyBucket('software'));
const combinedBucket = ref<RepairKindFinancialBucket>(emptyBucket('all'));
const technicians = ref<readonly RepairTechnicianSummary[]>([]);
const undatedCancellations = ref<readonly import('../../api/repairs').UndatedRepairCancellation[]>([]);
const damagedStockEntries = ref<readonly RepairDamagedStockEntry[]>([]);
const customers = ref<readonly Customer[]>([]);

// Intake modal state
const showIntake = ref(false);
const intakeSubmitting = ref(false);
const intakeError = ref('');
const intakeKind = ref<RepairServiceKind>('hardware');
const intakeDeliverNow = ref(false);
const intakePhone = ref('');
const intakeCustomerName = ref('');
const intakeDevice = ref('');
const intakeLock = ref('');
// A camera reading into the intake's IMEI field (`ADR-043`), same 15-digit rule as
// everywhere else.
function onIntakeScan(reading: ScanReading): void {
  intakeImei.value = reading.digits === '' ? reading.raw : reading.digits;
}

const intakeImei = ref('');
const intakeIssueChips = ref<string[]>([]);
const intakeIssueNote = ref('');
const savedIssuePresets = ref<Record<RepairServiceKind, string[]>>({ hardware: [], software: [] });
const savedIssueDraft = ref('');
const intakeIssuePick = ref('');
function pickIntakeIssue(): void { if (intakeIssuePick.value && intakeIssuePick.value !== '__new__') intakeIssueChips.value = [intakeIssuePick.value]; }
const intakeAccessories = ref<string[]>([]);
const intakeDue = ref<'today' | 'tomorrow' | 'custom'>('today');
const intakeCustomDueDate = ref('');
const intakeTech = ref('');
const intakePriceEgp = ref('');
const intakePartsCostEgp = ref('');
/** القطعة وموردها: ورق على التذكرة (`0036`، طلب المالك 2026-11-09). */
const intakePartName = ref('');
const intakePartSupplier = ref('');
const intakeDepositEgp = ref('0');
const intakePayMethod = ref<RepairPayMethod>('cash');
/** Which wallet number took the money collected at intake (`ADR-041`). */
const intakePayWalletId = ref<string | null>(null);
const intakeWarrantyDays = ref<number>(14);
const intakeBrandId = ref('');
const brands = ref<readonly BrandEntry[]>([]);
const newBrandName = ref('');
const intakeCondition = ref('');
const intakeAccessoriesOther = ref('');
const intakeOtherOpen = ref(false);
const intakeLockShow = ref(false);
const suppliers = ref<readonly Supplier[]>([]);
const intakeSupplierId = ref('');
const newSupplierName = ref('');
const receiptTicket = ref<RepairTicket | null>(null);
const receiptKind = ref<'intake' | 'delivered'>('intake');
const LAST_TECH_KEY = 'system-sales:last-repair-technician:v1';
function rememberedTech(): string {
  try { return localStorage.getItem(LAST_TECH_KEY) ?? ''; } catch { return ''; }
}
function rememberTech(name: string): void {
  if (!name.trim()) return;
  try { localStorage.setItem(LAST_TECH_KEY, name.trim()); } catch { /* optional */ }
}
const detailLockValue = ref('');
async function revealDetailLock(): Promise<void> {
  if (!detailTarget.value) return;
  try {
    const api = await import('../../api/repairs') as any;
    detailLockValue.value = await api.revealRepairLock(detailTarget.value.id);
  } catch (e) { detailError.value = describeError(e); }
}
async function confirmPartLine(line: any): Promise<void> {
  if (!detailTarget.value) return;
  try {
    const api = await import('../../api/repairs') as any;
    const outcome = await withOwnerApproval(
      () => api.confirmRepairPartLines(detailTarget.value!.id, [{ lineId: line.id, state: 'used' }]),
      'تأكيد قطعة مستخدمة في صيانة',
      { kind: 'repair_part_lines_confirm', target: detailTarget.value!.id }
    );
    if ((outcome as any)?.status === 'cancelled') return;
    await loadOverview();
    detailTarget.value = tickets.value.find((t) => t.id === detailTarget.value?.id) ?? detailTarget.value;
  } catch (e) { detailError.value = describeError(e); }
}
const intakeDepositOverConfirm = ref(false);
const intakeFreeConfirm = ref(false);
const intakeRemainingMinor = computed(() => Math.max(0, toMinorFromEgpInput(intakePriceEgp.value) - (intakeDeliverNow.value ? 0 : toMinorFromEgpInput(intakeDepositEgp.value))));
const overviewModels = ref<readonly string[]>([]);
const overviewFaults = ref<readonly any[]>([]);
const overviewTechs = ref<readonly string[]>([]);
const modelSuggestions = computed(() => [...new Set([...overviewModels.value, ...tickets.value.map((t) => (t as any).modelName || t.deviceName).filter(Boolean)])].slice(0, 80));
async function loadBrandsSuppliers(): Promise<void> {
  try { brands.value = await listBrands(); } catch { /* demo/legacy */ }
  try { suppliers.value = await listSuppliers(); } catch { /* seller may not list */ }
}
async function addBrand(): Promise<void> {
  const name = newBrandName.value.trim(); if (!name) return;
  try { const b = await createBrand(name, 'both'); await loadBrandsSuppliers(); intakeBrandId.value = b.id; newBrandName.value = ''; }
  catch (e) { intakeError.value = describeError(e); }
}
async function addSupplier(): Promise<void> {
  const name = newSupplierName.value.trim(); if (!name) return;
  try { const sup = await createSupplier(name); await loadBrandsSuppliers(); intakeSupplierId.value = sup.id; intakePartSupplier.value = sup.name; newSupplierName.value = ''; }
  catch (e) { intakeError.value = describeError(e); }
}
function printReceipt(): void { window.print(); }

// Deliver modal state
const deliverTarget = ref<RepairTicket | null>(null);
const deliverSubmitting = ref(false);
const deliverError = ref('');
const deliverFinalPriceEgp = ref('');
const deliverPartsCostEgp = ref('');
const deliverPayMethod = ref<RepairPayMethod>('cash');
/** Which wallet number takes the remaining amount at delivery (`ADR-041`). */
const deliverPayWalletId = ref<string | null>(null);
const deliverTech = ref('');
const deliverWarrantyDays = ref<number>(14);
const deliverNote = ref('');
const deliverApprovalMethod = ref<'whatsapp'|'call'|'in_shop'>('whatsapp');
const deliverCustomerApproved = ref(false);
const deliverConfirmStates = ref<Record<string, 'used'|'removed'>>({});
const deliverApprovalThreshold = computed(() => {
  const t = deliverTarget.value as any;
  if (!t) return 0;
  return Math.max(t.originalEstimatedPriceMinor ?? t.estimatedPriceMinor ?? 0, t.approvedPriceMinor ?? 0);
});
const deliverNeedsApproval = computed(() => !!deliverTarget.value && toMinorFromEgpInput(deliverFinalPriceEgp.value) > deliverApprovalThreshold.value);

// Detail / edit modal state
const detailTarget = ref<RepairTicket | null>(null);
const detailStatus = ref<RepairStatusId>('received');
const detailTech = ref('');
const detailEstPriceEgp = ref('');
const detailPartsCostEgp = ref('');
const detailPartName = ref('');
const detailPartSupplier = ref('');
const detailNote = ref('');
const detailCustomerName = ref(''); const detailCustomerPhone = ref('');
const detailBrandId = ref(''); const detailModel = ref(''); const detailDeviceName = ref('');
const detailIssue = ref(''); const detailAccessories = ref(''); const detailCondition = ref('');
const detailDueDate = ref(''); const detailDepositEgp = ref('0');
const detailDepositMethod = ref<RepairPayMethod>('cash'); const detailDepositWalletId = ref<string|null>(null);
const detailImei = ref(''); const detailNewLock = ref(''); const detailClearLock = ref(false);
const detailApprovalMethod = ref<'whatsapp'|'call'|'in_shop'>('whatsapp');
const detailWarrantyDays = ref<number>(14);
const detailKind = ref<RepairServiceKind>('hardware');
const detailCustomerApproved = ref(false);
type DetailLine = { id?: string|null; partName: string; priceEgp: string; supplierId: string; supplierName: string };
const detailLines = ref<DetailLine[]>([]);
const detailSubmitting = ref(false);
const detailError = ref('');
const detailReadError = ref('');
const detailPartIssues = ref<RepairPartIssue[]>([]);
const detailPartIssuesLoading = ref(false);
const detailPartIssuesRequestId = ref(0);
const detailSessionId = ref(0);
const repairPartProductOptions = ref<RepairPartProduct[]>([]);
const repairPartProductQuery = ref('');
const selectedRepairPartProduct = ref<RepairPartProduct | null>(null);
const repairPartEvidence = ref('');
const merchantRefundEgp = ref<Record<string, string>>({});
const repairPartSubmitting = ref(false);
const legacyPartsUsedConfirmed = ref(false);
const historicalPartsCostInput = ref('');
const historicalPartsCostEvidence = ref('');
const repairPartListOpen = ref(false);
const activeRepairPartOption = ref(0);
const pendingPartSettlementExpanded = ref(false);
const cancellationDateTarget = ref<import('../../api/repairs').UndatedRepairCancellation | null>(null);
const cancellationDateValue = ref('');
const cancellationDateSubmitting = ref(false);
const cancellationDateError = ref('');

const canSeeCost = computed(
  () =>
    props.session.role === 'manager' ||
    hardwareBucket.value.partsCostMinor !== null ||
    softwareBucket.value.partsCostMinor !== null
);

const matchingRepairPartProducts = computed(() => {
  const query = repairPartProductQuery.value.trim().toLocaleLowerCase('ar');
  return repairPartProductOptions.value
    .filter((product) => !query || product.name.toLocaleLowerCase('ar').includes(query))
    .slice(0, 8);
});

const openTicketsCount = computed(
  () =>
    tickets.value.filter(
      (t) => t.status !== 'delivered' && t.status !== 'cancelled'
    ).length
);

const readyTicketsCount = computed(
  () => tickets.value.filter((t) => t.status === 'ready').length
);

const filteredTickets = computed(() =>
  filterRepairTickets(
    tickets.value,
    searchQuery.value,
    kindFilter.value,
    techFilter.value
  )
);
const ticketsByStage = computed(() => {
  const groups: Record<RepairStatusId, RepairTicket[]> = {
    received: [], diagnosing: [], waiting: [], ready: [], delivered: [], cancelled: [],
  };
  for (const ticket of filteredTickets.value) groups[ticket.status].push(ticket);
  return groups;
});
const stageVisibleLimits = ref<Record<RepairStatusId, number>>({
  received: 15,
  diagnosing: 15,
  waiting: 15,
  ready: 15,
  delivered: 15,
  cancelled: 15,
});

const pendingPartSettlementTickets = computed(() =>
  tickets.value.filter(
    (ticket) => ticket.status === 'cancelled' && (
      ticket.cancelledPartsStatus == null ||
      (ticket.cancelledPartsStatus === 'used' && ticket.cancelledPartsCostMinor == null)
    ),
  ),
);

function ticketsInStage(stage: RepairStatusId): RepairTicket[] {
  return paginateRepairTickets(allTicketsInStage(stage), stageVisibleLimits.value[stage]);
}

function allTicketsInStage(stage: RepairStatusId): RepairTicket[] {
  return ticketsByStage.value[stage];
}

function showMoreStageTickets(stage: RepairStatusId): void {
  stageVisibleLimits.value[stage] += 15;
}

const knownTechNames = computed(() => {
  const set = new Set<string>(overviewTechs.value);
  for (const t of technicians.value) {
    if (t.technicianName.trim()) set.add(t.technicianName.trim());
  }
  for (const tk of tickets.value) {
    if (tk.technicianName && tk.technicianName.trim()) {
      set.add(tk.technicianName.trim());
    }
  }
  return Array.from(set);
});

const quickIssueChipsForIntake = computed(() => {
  // Single source: the DB preset list (seeded/synced by the backend).
  // Hardcoded defaults are only a fallback before the overview loads;
  // legacy local presets stay visible until removed.
  const defaults = intakeKind.value === 'software' ? SOFTWARE_QUICK_ISSUES : HARDWARE_QUICK_ISSUES;
  const fromDb = overviewFaults.value.filter((f) => f.serviceKind === intakeKind.value && !f.hidden).map((f) => f.label);
  return [...new Set([...(fromDb.length ? fromDb : defaults), ...savedIssuePresets.value[intakeKind.value]])];
});
const dueLabelForSubmission = computed(() => {
  if (intakeDue.value === 'today') return 'النهارده';
  if (intakeDue.value === 'tomorrow') return 'بكره';
  return intakeCustomDueDate.value || '';
});

const defaultIssuePresets: Record<RepairServiceKind, readonly string[]> = {
  hardware: HARDWARE_QUICK_ISSUES,
  software: SOFTWARE_QUICK_ISSUES,
};

function loadSavedIssuePresets(): void {
  try {
    const raw = localStorage.getItem('system-sales:repair-issue-presets:v1');
    if (!raw) return;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return;
    const value = parsed as Record<string, unknown>;
    const clean = (kind: RepairServiceKind): string[] =>
      Array.isArray(value[kind])
        ? [...new Set((value[kind] as unknown[])
            .filter((item): item is string => typeof item === 'string')
            .map((item) => item.trim())
            .filter((item) => item.length > 0 && item.length <= 80 && !defaultIssuePresets[kind].includes(item)))]
        : [];
    savedIssuePresets.value = { hardware: clean('hardware'), software: clean('software') };
  } catch {
    savedIssuePresets.value = { hardware: [], software: [] };
  }
}

function persistSavedIssuePresets(): void {
  try {
    localStorage.setItem('system-sales:repair-issue-presets:v1', JSON.stringify(savedIssuePresets.value));
  } catch {
    intakeError.value = 'تعذر حفظ قائمة الأعطال على هذا الجهاز. جرّب مساحة تخزين متاحة ثم أعد المحاولة.';
  }
}

async function saveIssuePreset(): Promise<void> {
  const issue = savedIssueDraft.value.trim();
  if (!issue || issue.length > 80) {
    intakeError.value = 'اكتب عطلًا محفوظًا لا يزيد عن 80 حرفًا.';
    return;
  }
  if (quickIssueChipsForIntake.value.includes(issue)) {
    intakeError.value = 'العطل موجود بالفعل في القائمة.';
    return;
  }
  try {
    const preset = await addRepairFaultPreset(issue, intakeKind.value);
    overviewFaults.value = [...overviewFaults.value.filter((f) => f.id !== preset.id), preset];
  } catch {
    // Offline/demo fallback: keep it on this device rather than losing it.
    savedIssuePresets.value[intakeKind.value] = [...savedIssuePresets.value[intakeKind.value], issue];
    persistSavedIssuePresets();
  }
  toggleIssueChip(issue);
  savedIssueDraft.value = '';
  intakeError.value = '';
}

async function removeIssuePreset(issue: string): Promise<void> {
  if (!window.confirm(`حذف العطل المحفوظ «${issue}» من القائمة؟`)) return;
  const preset = overviewFaults.value.find(
    (f) => f.serviceKind === intakeKind.value && f.label === issue && !f.hidden,
  );
  if (preset) {
    try {
      await hideRepairFaultPreset(preset.id);
      overviewFaults.value = overviewFaults.value.map((f) =>
        f.id === preset.id ? { ...f, hidden: true } : f);
    } catch (e) { intakeError.value = describeError(e); return; }
  }
  savedIssuePresets.value[intakeKind.value] = savedIssuePresets.value[intakeKind.value].filter((item) => item !== issue);
  intakeIssueChips.value = intakeIssueChips.value.filter((item) => item !== issue);
  persistSavedIssuePresets();
}

let overviewRequestId = 0;
async function loadOverview(): Promise<void> {
  const requestId = ++overviewRequestId;
  loading.value = true;
  errorBanner.value = '';
  try {
    const range = selectedRepairRange();
    const [res, damagedEntries] = await Promise.all([
      repairsOverview({ fromTs: range.fromTs, toTs: range.toTs }),
      props.session.role === 'manager' ? repairDamagedStock() : Promise.resolve([]),
    ]);
    if (requestId !== overviewRequestId) return;
    tickets.value = res.tickets;
    hardwareBucket.value = res.hardware;
    softwareBucket.value = res.software;
    combinedBucket.value = res.combined;
    technicians.value = res.technicians;
    undatedCancellations.value = res.undatedCancellations;
    damagedStockEntries.value = damagedEntries;
    if ((res as any).brands?.length) brands.value = (res as any).brands;
    overviewModels.value = (res as any).modelSuggestions ?? [];
    overviewFaults.value = (res as any).faultPresets ?? [];
    overviewTechs.value = (res as any).technicianSuggestions ?? [];
  } catch (e) {
    if (requestId !== overviewRequestId) return;
    errorBanner.value = describeError(e);
  } finally {
    if (requestId === overviewRequestId) loading.value = false;
  }
}

function localDateInput(timestamp: number): string {
  const date = new Date(timestamp);
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `${year}-${month}-${day}`;
}

async function reviewDamagedStockRepair(entry: RepairDamagedStockEntry): Promise<void> {
  period.value = { kind: 'all' };
  kindFilter.value = 'all';
  techFilter.value = 'all';
  searchQuery.value = '';
  await loadOverview();
  const ticket = tickets.value.find((row) => row.id === entry.repairId);
  if (ticket) await openDetailModal(ticket);
}

function openCancellationDateReview(item: (typeof undatedCancellations.value)[number]): void {
  cancellationDateTarget.value = item;
  cancellationDateValue.value = '';
  cancellationDateError.value = '';
}

async function saveCancellationDate(): Promise<void> {
  const item = cancellationDateTarget.value;
  if (!item || !cancellationDateValue.value) {
    cancellationDateError.value = 'اختار تاريخ الإلغاء المؤكد قبل الحفظ.';
    return;
  }
  const selectedAt = new Date(`${cancellationDateValue.value}T12:00:00`).getTime();
  if (!Number.isFinite(selectedAt)) {
    cancellationDateError.value = 'تاريخ الإلغاء غير صالح.';
    return;
  }
  cancellationDateSubmitting.value = true;
  cancellationDateError.value = '';
  try {
    const outcome = await withOwnerApproval(
      () => recordManualRepairCancellationDate(item.id, selectedAt, cancellationDateValue.value),
      `توثيق تاريخ إلغاء ${item.ticketNo}`,
      { kind: 'repair_manual_cancellation_date', target: item.id }
    );
    if (outcome.status === 'cancelled') return;
    cancellationDateTarget.value = null;
    okBanner.value = `تم توثيق تاريخ إلغاء ${item.ticketNo} يدويًا. راجع الفترة الصحيحة في التقرير.`;
    await loadOverview();
  } catch (e) {
    cancellationDateError.value = describeError(e);
  } finally {
    cancellationDateSubmitting.value = false;
  }
}

function applyIntakeLocally(ticket: RepairTicket): void {
  const range = selectedRepairRange();
  const isInRange = (at: number | null): boolean => at !== null &&
    (range.fromTs === null || at >= range.fromTs) &&
    (range.toTs === null || at <= range.toTs);
  const open = ['received', 'diagnosing', 'waiting', 'ready'].includes(ticket.status);
  const createdInPeriod = isInRange(ticket.createdAt);
  const deliveredInPeriod = ticket.status === 'delivered' && isInRange(ticket.deliveredAt);
  const includeTicket = open || createdInPeriod || deliveredInPeriod;
  if (includeTicket) tickets.value = [ticket, ...tickets.value.filter((row) => row.id !== ticket.id)];

  const updateBucket = (bucket: RepairKindFinancialBucket): RepairKindFinancialBucket => {
    if (bucket.serviceKind !== 'all' && bucket.serviceKind !== ticket.serviceKind) return bucket;
    const deposit = createdInPeriod ? ticket.depositMinor : 0;
    const delivery = deliveredInPeriod ? Math.max(0, ticket.finalPriceMinor - ticket.depositMinor) : 0;
    const revenue = deposit + delivery;
    const cost = deliveredInPeriod ? (ticket.partsCostMinor ?? 0) : 0;
    return {
      ...bucket,
      ticketsCount: bucket.ticketsCount + (includeTicket ? 1 : 0),
      openCount: bucket.openCount + (open ? 1 : 0),
      readyCount: bucket.readyCount + (ticket.status === 'ready' ? 1 : 0),
      deliveredCount: bucket.deliveredCount + (deliveredInPeriod ? 1 : 0),
      depositCollectedMinor: bucket.depositCollectedMinor + deposit,
      deliveryCollectedMinor: bucket.deliveryCollectedMinor + delivery,
      totalRevenueMinor: bucket.totalRevenueMinor + revenue,
      cashCollectedMinor: bucket.cashCollectedMinor + deposit + (ticket.payMethod === 'cash' ? delivery : 0),
      vfCollectedMinor: bucket.vfCollectedMinor + (ticket.payMethod === 'vf' ? delivery : 0),
      instapayCollectedMinor: bucket.instapayCollectedMinor + (ticket.payMethod === 'instapay' ? delivery : 0),
      cardCollectedMinor: bucket.cardCollectedMinor + (ticket.payMethod === 'card' ? delivery : 0),
      partsCostMinor: bucket.partsCostMinor === null ? null : bucket.partsCostMinor + cost,
      netProfitMinor: bucket.netProfitMinor === null ? null : bucket.netProfitMinor + revenue - cost,
    };
  };
  hardwareBucket.value = updateBucket(hardwareBucket.value);
  softwareBucket.value = updateBucket(softwareBucket.value);
  combinedBucket.value = updateBucket(combinedBucket.value);

  const technician = ticket.technicianName?.trim();
  if (technician && includeTicket) {
    const existing = technicians.value.find((row) => row.technicianName === technician);
    const revenue = (createdInPeriod ? ticket.depositMinor : 0) +
      (deliveredInPeriod ? Math.max(0, ticket.finalPriceMinor - ticket.depositMinor) : 0);
    const cost = deliveredInPeriod ? (ticket.partsCostMinor ?? 0) : 0;
    const base = existing ?? {
      technicianName: technician,
      hardwareCount: 0,
      softwareCount: 0,
      deliveredCount: 0,
      hardwareRevenueMinor: 0,
      softwareRevenueMinor: 0,
      totalRevenueMinor: 0,
      partsCostMinor: 0,
      netProfitMinor: 0,
    };
    const updated: RepairTechnicianSummary = {
      ...base,
      hardwareCount: base.hardwareCount + (ticket.serviceKind === 'hardware' ? 1 : 0),
      softwareCount: base.softwareCount + (ticket.serviceKind === 'software' ? 1 : 0),
      deliveredCount: base.deliveredCount + (deliveredInPeriod ? 1 : 0),
      hardwareRevenueMinor: base.hardwareRevenueMinor + (ticket.serviceKind === 'hardware' ? revenue : 0),
      softwareRevenueMinor: base.softwareRevenueMinor + (ticket.serviceKind === 'software' ? revenue : 0),
      totalRevenueMinor: base.totalRevenueMinor + revenue,
      partsCostMinor: base.partsCostMinor === null ? null : base.partsCostMinor + cost,
      netProfitMinor: base.netProfitMinor === null ? null : base.netProfitMinor + revenue - cost,
    };
    technicians.value = [updated, ...technicians.value.filter((row) => row.technicianName !== technician)]
      .sort((a, b) => b.totalRevenueMinor - a.totalRevenueMinor || a.technicianName.localeCompare(b.technicianName));
  }
}

async function selectPeriod(next: PeriodSelection): Promise<void> {
  period.value = next;
  await loadOverview();
}

function openIntakeModal(defaultKind: RepairServiceKind = 'hardware'): void {
  intakeError.value = '';
  intakeKind.value = defaultKind;
  intakeDeliverNow.value = defaultKind === 'software';
  intakePhone.value = '';
  intakeCustomerName.value = '';
  intakeDevice.value = '';
  intakeLock.value = '';
  intakeImei.value = '';
  intakeIssueChips.value = [];
  intakeIssueNote.value = '';
  intakeAccessories.value = [];
  intakeDue.value = 'today';
  intakeCustomDueDate.value = '';
  intakeTech.value = rememberedTech();
  intakePriceEgp.value = '';
  intakePartsCostEgp.value = '0';
  intakePartName.value = '';
  intakePartSupplier.value = '';
  intakeDepositEgp.value = '0';
  intakePayMethod.value = 'cash';
  intakePayWalletId.value = null;
  intakeWarrantyDays.value = defaultKind === 'software' ? 0 : 14;
  intakeBrandId.value = ''; intakeCondition.value = ''; intakeAccessoriesOther.value = '';
  intakeOtherOpen.value = false; intakeSupplierId.value = ''; intakeDepositOverConfirm.value = false; intakeFreeConfirm.value = false;
  void loadBrandsSuppliers();
  showIntake.value = true;
}

function switchIntakeKind(kind: RepairServiceKind): void {
  if (intakeKind.value === kind) return;
  intakeKind.value = kind;
  // A fault description from the other track never carries over.
  intakeIssueChips.value = [];
  intakeIssueNote.value = '';
  intakeDepositOverConfirm.value = false;
  intakeFreeConfirm.value = false;
  if (kind === 'software') {
    // Software is done at the counter: immediate delivery by default.
    intakeDeliverNow.value = true;
    intakeDue.value = 'today';
    intakeWarrantyDays.value = 0;
  } else {
    intakeDeliverNow.value = false;
    intakeWarrantyDays.value = 14;
  }
}

function onIntakePhoneInput(): void {
  const digits = intakePhone.value.replace(/\D+/g, '');
  if (digits.length >= 10 && !intakeCustomerName.value.trim()) {
    const match = customers.value.find(
      (c) => (c.contact ?? '').replace(/\D+/g, '') === digits
    );
    if (match) {
      intakeCustomerName.value = match.name;
    }
  }
}

function toggleIssueChip(chip: string): void {
  const idx = intakeIssueChips.value.indexOf(chip);
  if (idx >= 0) {
    intakeIssueChips.value.splice(idx, 1);
  } else {
    intakeIssueChips.value.push(chip);
  }
}

function toggleAccessoryChip(acc: string): void {
  const idx = intakeAccessories.value.indexOf(acc);
  if (idx >= 0) {
    intakeAccessories.value.splice(idx, 1);
  } else {
    intakeAccessories.value.push(acc);
  }
}

function toMinorFromEgpInput(raw: string | number): number {
  const cleaned = String(raw ?? '').trim();
  if (!cleaned) return 0;
  const num = Number(cleaned);
  if (!Number.isFinite(num) || num < 0) return -1;
  return Math.round(num * 100);
}

async function submitIntake(): Promise<void> {
  intakeError.value = '';
  const combinedIssue = [
    ...intakeIssueChips.value,
    intakeIssueNote.value.trim(),
  ]
    .filter(Boolean)
    .join(' + ');

  if (!intakeDevice.value.trim()) {
    intakeError.value = 'اكتب موديل الجهاز الأول.';
    return;
  }
  if (!combinedIssue) {
    intakeError.value =
      intakeKind.value === 'software'
        ? 'اختار عملية السوفت وير أو اكتب البيان.'
        : 'اختار العطل أو اكتب وصف المشكلة.';
    return;
  }
  if (intakeDue.value === 'custom' && !intakeCustomDueDate.value) {
    intakeError.value = 'اختار تاريخ التسليم المتوقع.';
    return;
  }

  const priceMinor = toMinorFromEgpInput(intakePriceEgp.value);
  const partsMinor = toMinorFromEgpInput(intakePartsCostEgp.value);
  const depositMinor = intakeDeliverNow.value
    ? 0
    : toMinorFromEgpInput(intakeDepositEgp.value);
  if (priceMinor < 0 || partsMinor < 0 || depositMinor < 0) {
    intakeError.value = 'تأكد إن الأسعار أرقام صحيحة.';
    return;
  }

  if (!intakeDeliverNow.value && depositMinor > priceMinor && !intakeDepositOverConfirm.value) {
    intakeError.value = 'العربون أكبر من سعر البيع — أكّد لو ده مقصود.';
    return;
  }
  if (intakeDeliverNow.value && priceMinor === 0 && !intakeFreeConfirm.value) {
    intakeError.value = 'السعر صفر والتذكرة هتتقفل متسلّمة — أكّد إنها خدمة مجانية أو اكتب السعر.';
    return;
  }
  const brand = brands.value.find((b) => b.id === intakeBrandId.value);
  const modelName = intakeDevice.value.trim();
  const deviceName = brand && !modelName.toLowerCase().startsWith(brand.name.toLowerCase()) ? `${brand.name} ${modelName}` : modelName;
  const dueAt = intakeDue.value === 'custom' && intakeCustomDueDate.value
    ? new Date(`${intakeCustomDueDate.value}T20:00:00`).getTime()
    : Date.now() + (intakeDue.value === 'tomorrow' ? 86_400_000 : 0);
  const accessoriesAll = [...intakeAccessories.value, intakeAccessoriesOther.value.trim()].filter(Boolean).join(' + ');
  intakeSubmitting.value = true;
  try {
    const created = await createRepair({
      serviceKind: intakeKind.value,
      customerName: intakeCustomerName.value.trim(),
      customerPhone: intakePhone.value.trim(),
      deviceName,
      imei: intakeImei.value.trim() || null,
      deviceLock: intakeLock.value.trim() || null,
      issue: combinedIssue,
      accessories: accessoriesAll || null,
      dueLabel: dueLabelForSubmission.value,
      estimatedPriceMinor: priceMinor,
      // Software: «تكلفة كريدت/شير» is a plain cost on the ticket (no
      // expected part line to confirm later), and «المصدر/السيرفر» rides
      // the part-name field. Hardware keeps expected-line semantics.
      partsCostMinor: intakeKind.value === 'software' || intakeDeliverNow.value
        ? partsCostForSubmission(canSeeCost.value, partsMinor)
        : null,
      partName: intakeKind.value === 'software' || intakeDeliverNow.value
        ? (intakePartName.value.trim() || null)
        : null,
      partSupplier: intakeKind.value === 'hardware' && intakeDeliverNow.value
        ? (intakePartSupplier.value.trim() || null)
        : null,
      brandId: intakeBrandId.value && intakeBrandId.value !== '__new__' ? intakeBrandId.value : null,
      modelName,
      deviceCondition: intakeCondition.value.trim() || null,
      dueAt,
      expectedPart: intakeKind.value === 'hardware' && !intakeDeliverNow.value && intakePartName.value.trim() ? {
        partName: intakePartName.value.trim(),
        priceMinor: canSeeCost.value ? Math.max(0, partsMinor) : 0,
        supplierId: intakeSupplierId.value && intakeSupplierId.value !== '__new__' ? intakeSupplierId.value : null,
        supplierName: intakePartSupplier.value.trim() || null,
      } : null,
      depositMinor,
      payMethod: intakePayMethod.value,
      payWalletId: intakePayWalletId.value,
      technicianName: intakeTech.value.trim() || null,
      warrantyDays: intakeWarrantyDays.value,
      note: null,
      deliverNow: intakeDeliverNow.value,
    });
    showIntake.value = false;
    rememberTech(intakeTech.value);
    receiptKind.value = intakeDeliverNow.value ? 'delivered' : 'intake';
    receiptTicket.value = created;
    okBanner.value = intakeDeliverNow.value
      ? `تم تسجيل وتحصيل تذكرة ${created.ticketNo} (${serviceKindLabel(created.serviceKind)}) بنجاح`
      : `تم فتح تذكرة ${created.ticketNo} (${serviceKindLabel(created.serviceKind)}) بنجاح`;
    applyIntakeLocally(created);
    emit('changed');
  } catch (e) {
    intakeError.value = describeError(e);
  } finally {
    intakeSubmitting.value = false;
  }
}

async function advanceStage(ticket: RepairTicket): Promise<void> {
  const next = nextKanbanStatus(ticket.status, ticket.serviceKind);
  if (!next) return;
  errorBanner.value = '';
  try {
    const updated = await updateRepairStatus({
      id: ticket.id,
      status: next,
    });
    okBanner.value = `اتنقلت تذكرة ${updated.ticketNo} لمرحلة «${REPAIR_KANBAN_STATUSES.find((s) => s.id === next)?.name ?? next}»`;
    tickets.value = replaceRepairTicket(tickets.value, updated);
  } catch (e) {
    errorBanner.value = describeError(e);
  }
}

async function moveTicketToReady(ticket: RepairTicket): Promise<void> {
  if (!['received', 'diagnosing', 'waiting'].includes(ticket.status)) return;
  errorBanner.value = '';
  try {
    const updated = await updateRepairStatus({ id: ticket.id, status: 'ready' });
    okBanner.value = `أصبحت التذكرة ${updated.ticketNo} جاهزة للتسليم. لم يتم تسجيل تحصيل أو تسليم.`;
    tickets.value = replaceRepairTicket(tickets.value, updated);
  } catch (e) {
    errorBanner.value = describeError(e);
  }
}

async function openDeliverModal(ticket: RepairTicket): Promise<void> {
  deliverError.value = '';
  deliverTarget.value = ticket;
  const defaultFinal =
    ticket.finalPriceMinor > 0
      ? ticket.finalPriceMinor
      : ticket.estimatedPriceMinor;
  deliverFinalPriceEgp.value = moneyInputValue(defaultFinal);
  deliverPartsCostEgp.value =
    ticket.partsCostMinor !== null
      ? moneyInputValue(ticket.partsCostMinor)
      : '0';
  if (props.session.role === 'manager') {
    try {
      const issues = await repairPartIssues(ticket.id);
      if (deliverTarget.value?.id === ticket.id && issues.length) {
        deliverPartsCostEgp.value = moneyInputValue(
          issues.reduce((sum, issue) => sum + issue.unitCostMinor, 0),
        );
      }
    } catch (error) {
      deliverError.value = describeError(error);
    }
  }
  deliverPayMethod.value = ticket.payMethod || 'cash';
  deliverPayWalletId.value = null;
  deliverTech.value = ticket.technicianName ?? '';
  deliverWarrantyDays.value =
    ticket.warrantyDays > 0
      ? ticket.warrantyDays
      : ticket.serviceKind === 'software'
        ? 0
        : 14;
  deliverNote.value = ticket.note ?? '';
  deliverCustomerApproved.value = false;
  deliverConfirmStates.value = {};
  if (ticket.serviceKind === 'hardware') for (const line of ((ticket as any).partLines ?? [])) if (line.state === 'expected') deliverConfirmStates.value[line.id] = 'used';
}

const deliverRemainingMinor = computed(() => {
  if (!deliverTarget.value) return 0;
  const finalMinor = Math.max(0, toMinorFromEgpInput(deliverFinalPriceEgp.value));
  return Math.max(0, finalMinor - deliverTarget.value.depositMinor);
});

const deliverNetProfitMinor = computed(() => {
  const finalMinor = Math.max(0, toMinorFromEgpInput(deliverFinalPriceEgp.value));
  const partsMinor = Math.max(0, toMinorFromEgpInput(deliverPartsCostEgp.value));
  return finalMinor - partsMinor;
});

async function submitDeliver(): Promise<void> {
  if (!deliverTarget.value) return;
  deliverError.value = '';
  const finalMinor = toMinorFromEgpInput(deliverFinalPriceEgp.value);
  const partsMinor = toMinorFromEgpInput(deliverPartsCostEgp.value);
  if (finalMinor < 0 || partsMinor < 0) {
    deliverError.value = 'تأكد إن السعر النهائي وتكلفة القطع أرقام صحيحة.';
    return;
  }

  if (deliverNeedsApproval.value && !deliverCustomerApproved.value) {
    deliverError.value = 'السعر النهائي أكبر من المتفق عليه — سجّل موافقة العميل الأول.';
    return;
  }
  deliverSubmitting.value = true;
  try {
    const confirmations = deliverTarget.value.serviceKind === 'hardware'
      ? Object.entries(deliverConfirmStates.value).map(([lineId, state]) => ({ lineId, state }))
      : [];
    const hasExpected = deliverTarget.value.serviceKind === 'hardware' &&
      ((deliverTarget.value as any).partLines ?? []).some((l: any) => l.state === 'expected');
    const save = () => deliverRepair({
      id: deliverTarget.value!.id,
      finalPriceMinor: finalMinor,
      partsCostMinor: hasExpected ? null : partsCostForSubmission(canSeeCost.value, partsMinor),
      payMethod: deliverPayMethod.value,
      payWalletId: deliverPayWalletId.value,
      technicianName: deliverTech.value.trim() || null,
      warrantyDays: deliverWarrantyDays.value,
      note: deliverNote.value.trim() || null,
      confirmPartLines: confirmations.length ? confirmations : null,
      customerApproval: deliverNeedsApproval.value ? { approvedPriceMinor: finalMinor, approvalMethod: deliverApprovalMethod.value } : null,
    });
    const outcome = confirmations.length
      ? await withOwnerApproval(save, 'تأكيد قطع مستخدمة عند تسليم صيانة', {
          kind: 'repair_deliver',
          target: deliverTarget.value!.id,
          amountMinor: finalMinor,
        })
      : { status: 'done' as const, value: await save() };
    if ((outcome as any).status === 'cancelled') return;
    const delivered = (outcome as any).value;
    deliverTarget.value = null;
    rememberTech(deliverTech.value);
    okBanner.value = `تم تسليم جهاز ${delivered.deviceName} (${delivered.ticketNo}) وتحصيل الحساب بنجاح`;
    await loadOverview();
    receiptKind.value = 'delivered';
    receiptTicket.value = delivered;
    emit('changed');
  } catch (e) {
    deliverError.value = describeError(e);
  } finally {
    deliverSubmitting.value = false;
  }
}

async function openDetailModal(ticket: RepairTicket): Promise<void> {
  detailSessionId.value += 1;
  detailError.value = '';
  detailReadError.value = '';
  repairPartSubmitting.value = false;
  detailTarget.value = ticket;
  detailLockValue.value = '';
  detailStatus.value = ticket.status;
  detailTech.value = ticket.technicianName ?? '';
  detailEstPriceEgp.value = moneyInputValue(ticket.estimatedPriceMinor);
  detailPartsCostEgp.value =
    ticket.partsCostMinor !== null
      ? moneyInputValue(ticket.partsCostMinor)
      : '0';
  detailPartName.value = ticket.partName ?? '';
  detailPartSupplier.value = ticket.partSupplier ?? '';
  detailNote.value = ticket.note ?? '';
  detailCustomerName.value = ticket.customerName ?? ''; detailCustomerPhone.value = ticket.customerPhone ?? '';
  detailBrandId.value = (ticket as any).brandId ?? ''; detailModel.value = (ticket as any).modelName ?? '';
  detailDeviceName.value = ticket.deviceName ?? ''; detailIssue.value = ticket.issue ?? '';
  detailAccessories.value = ticket.accessories ?? ''; detailCondition.value = (ticket as any).deviceCondition ?? '';
  detailDueDate.value = (ticket as any).dueAt ? new Date((ticket as any).dueAt).toISOString().slice(0,10) : '';
  detailDepositEgp.value = moneyInputValue(ticket.depositMinor);
  detailDepositMethod.value = ((ticket as any).depositPayMethod ?? ticket.payMethod ?? 'cash') as RepairPayMethod;
  detailDepositWalletId.value = (ticket as any).depositWalletId ?? null;
  detailImei.value = ticket.imei ?? ''; detailNewLock.value = ''; detailClearLock.value = false;
  detailCustomerApproved.value = false;
  detailWarrantyDays.value = ticket.warrantyDays;
  detailKind.value = ticket.serviceKind;
  detailLines.value = ((ticket as any).partLines ?? []).filter((l:any)=>l.state==='expected').map((l:any)=>({ id:l.id, partName:l.partName, priceEgp: moneyInputValue(l.priceMinor ?? 0), supplierId:l.supplierId ?? '', supplierName:l.supplierName ?? '' }));
  void loadBrandsSuppliers();
  detailPartIssues.value = [];
  repairPartProductOptions.value = [];
  repairPartEvidence.value = '';
  legacyPartsUsedConfirmed.value = false;
  historicalPartsCostInput.value = '';
  historicalPartsCostEvidence.value = '';
  selectedRepairPartProduct.value = null;
  repairPartProductQuery.value = '';
  if (props.session.role === 'manager') {
    await loadRepairPartDetails(ticket);
  }
}

async function loadRepairPartDetails(ticket: RepairTicket): Promise<void> {
  const requestId = ++detailPartIssuesRequestId.value;
  detailPartIssuesLoading.value = true;
  detailReadError.value = '';

  const issueRequest = repairPartIssues(ticket.id);
  const productRequest = ticket.status === 'cancelled'
    ? Promise.resolve<RepairPartProduct[]>([])
    : repairPartProducts();
  const [issuesResult, productsResult] = await Promise.allSettled([issueRequest, productRequest]);

  if (requestId !== detailPartIssuesRequestId.value || detailTarget.value?.id !== ticket.id) return;

  if (issuesResult.status === 'fulfilled') {
    detailPartIssues.value = issuesResult.value;
    if (issuesResult.value.length > 0) {
      detailPartsCostEgp.value = moneyInputValue(
        issuesResult.value.reduce((total, issue) => total + issue.unitCostMinor, 0),
      );
    }
  } else {
    detailReadError.value = describeError(issuesResult.reason);
  }

  if (productsResult.status === 'fulfilled') {
    repairPartProductOptions.value = productsResult.value;
  } else if (!detailReadError.value) {
    detailReadError.value = describeError(productsResult.reason);
  }

  detailPartIssuesLoading.value = false;
}

async function retryRepairPartDetails(): Promise<void> {
  if (detailTarget.value && props.session.role === 'manager') {
    await loadRepairPartDetails(detailTarget.value);
  }
}

async function saveRepairPartIssue(): Promise<void> {
  const ticket = detailTarget.value;
  const product = selectedRepairPartProduct.value;
  if (!ticket || !product) return;
  const requestStorageKey = `system-sales:repair-part-issue:${ticket.id}:${product.id}`;
  repairPartSubmitting.value = true;
  detailError.value = '';
  try {
    let requestKey = localStorage.getItem(requestStorageKey);
    if (!requestKey) {
      requestKey = crypto.randomUUID();
      localStorage.setItem(requestStorageKey, requestKey);
    }
    await issueRepairPart(ticket.id, product.id, requestKey);
    detailPartIssues.value = await repairPartIssues(ticket.id);
    localStorage.removeItem(requestStorageKey);
    selectedRepairPartProduct.value = null;
    repairPartProductQuery.value = '';
    await loadOverview();
  } catch (error) {
    detailError.value = describeError(error);
  } finally {
    repairPartSubmitting.value = false;
  }
}

function chooseRepairPartProduct(product: RepairPartProduct): void {
  selectedRepairPartProduct.value = product;
  repairPartProductQuery.value = product.name;
  repairPartListOpen.value = false;
}

function handleRepairPartQueryKeydown(event: KeyboardEvent): void {
  const count = matchingRepairPartProducts.value.length;
  if (event.key === 'Escape') {
    repairPartListOpen.value = false;
    activeRepairPartOption.value = 0;
  } else if (event.key === 'ArrowDown' && count > 0) {
    event.preventDefault();
    repairPartListOpen.value = true;
    activeRepairPartOption.value = Math.min(activeRepairPartOption.value + 1, count - 1);
  } else if (event.key === 'ArrowUp' && count > 0) {
    event.preventDefault();
    repairPartListOpen.value = true;
    activeRepairPartOption.value = Math.max(activeRepairPartOption.value - 1, 0);
  } else if (event.key === 'Home' && count > 0) {
    event.preventDefault();
    activeRepairPartOption.value = 0;
  } else if (event.key === 'End' && count > 0) {
    event.preventDefault();
    activeRepairPartOption.value = count - 1;
  } else if (event.key === 'Enter' && repairPartListOpen.value && count > 0) {
    event.preventDefault();
    chooseRepairPartProduct(matchingRepairPartProducts.value[activeRepairPartOption.value]!);
  }
}

function repairPartDispositionLabel(disposition: RepairPartDisposition): string {
  switch (disposition) {
    case 'sellable_return':
      return 'سليمة، أُعيدت للمخزون';
    case 'damaged':
      return 'تالفة، سُجلت خسارتها';
    case 'consumed':
      return 'مستهلكة أو مركبة';
    case 'merchant_return':
      return 'رجعت للتاجر، وفلوسها رجعت';
  }
}

async function saveRepairPartDisposition(
  issue: RepairPartIssue,
  disposition: RepairPartDisposition,
): Promise<void> {
  if (!repairPartEvidence.value.trim()) {
    detailError.value = 'اكتب الدليل الذي راجعته قبل حفظ مصير القطعة.';
    return;
  }
  const ticketId = detailTarget.value?.id;
  const sessionId = detailSessionId.value;
  const requestId = detailPartIssuesRequestId.value;
  const evidence = repairPartEvidence.value.trim();
  repairPartSubmitting.value = true;
  detailError.value = '';
  try {
    const outcome = await withOwnerApproval(
      () => recordRepairPartDisposition(issue.id, disposition, evidence, disposition === 'merchant_return' ? Math.min(issue.unitCostMinor, Math.max(0, merchantRefundEgp.value[issue.id]?.trim() ? toMinorFromEgpInput(merchantRefundEgp.value[issue.id]!) : issue.unitCostMinor)) : null),
      `توثيق مصير قطعة ${issue.productName}`,
      { kind: 'repair_part_disposition', target: issue.id }
    );
    if (outcome.status === 'cancelled') return;
    if (detailTarget.value?.id === ticketId && detailSessionId.value === sessionId && detailPartIssuesRequestId.value === requestId) {
      detailPartIssues.value = outcome.value;
      repairPartEvidence.value = '';
    }
    await loadOverview();
    emit('changed');
  } catch (error) {
    if (detailTarget.value?.id === ticketId && detailSessionId.value === sessionId) {
      detailError.value = describeError(error);
    }
  } finally {
    if (detailSessionId.value === sessionId) repairPartSubmitting.value = false;
  }
}

async function acknowledgeLegacyPartsUsed(): Promise<void> {
  const ticket = detailTarget.value;
  if (!ticket || ticket.status !== 'cancelled' || detailReadError.value || detailPartIssuesLoading.value ||
      detailPartIssues.value.length > 0 || ticket.cancelledPartsStatus != null || !legacyPartsUsedConfirmed.value) return;
  const ticketId = ticket.id;
  const sessionId = detailSessionId.value;
  repairPartSubmitting.value = true;
  detailError.value = '';
  try {
    const outcome = await withOwnerApproval(
      () => acknowledgeLegacyRepairPartsUsed(ticketId),
      `إقرار استخدام القطع للتذكرة ${ticket.ticketNo}`,
      { kind: 'repair_legacy_parts_ack', target: ticketId }
    );
    if (outcome.status === 'cancelled') return;
    if (detailTarget.value?.id === ticketId && detailSessionId.value === sessionId) {
      detailTarget.value = { ...ticket, cancelledPartsStatus: 'used_acknowledged' };
      legacyPartsUsedConfirmed.value = false;
    }
    await loadOverview();
    emit('changed');
  } catch (error) {
    if (detailTarget.value?.id === ticketId && detailSessionId.value === sessionId) {
      detailError.value = describeError(error);
    }
  } finally {
    if (detailSessionId.value === sessionId) repairPartSubmitting.value = false;
  }
}

async function saveHistoricalPartsCost(): Promise<void> {
  const ticket = detailTarget.value;
  const costMinor = parseMoney(historicalPartsCostInput.value);
  const evidenceReference = historicalPartsCostEvidence.value.trim();
  if (!ticket || ticket.status !== 'cancelled' || ticket.cancelledPartsStatus !== 'used' ||
      ticket.cancelledPartsCostMinor != null || costMinor == null || evidenceReference.length === 0 ||
      props.session.role !== 'manager' || repairPartSubmitting.value) return;
  const ticketId = ticket.id;
  const sessionId = detailSessionId.value;
  repairPartSubmitting.value = true;
  detailError.value = '';
  try {
    const outcome = await withOwnerApproval(
      () => recordHistoricalCancelledRepairPartsCost(ticketId, costMinor, evidenceReference),
      `تسجيل تكلفة تاريخية موثقة للتذكرة ${ticket.ticketNo}`,
      { kind: 'repair_historical_cost', target: ticketId, amountMinor: costMinor }
    );
    if (outcome.status === 'cancelled') return;
    if (detailTarget.value?.id === ticketId && detailSessionId.value === sessionId) {
      detailTarget.value = { ...ticket, cancelledPartsCostMinor: costMinor };
      historicalPartsCostInput.value = '';
      historicalPartsCostEvidence.value = '';
    }
    await loadOverview();
    emit('changed');
  } catch (error) {
    if (detailTarget.value?.id === ticketId && detailSessionId.value === sessionId) {
      detailError.value = describeError(error);
    }
  } finally {
    if (detailSessionId.value === sessionId) repairPartSubmitting.value = false;
  }
}

async function saveDetailChanges(): Promise<void> {
  if (!detailTarget.value) return;
  detailError.value = '';
  const t = detailTarget.value as any;
  const estMinor = toMinorFromEgpInput(detailEstPriceEgp.value);
  const partsMinor = toMinorFromEgpInput(detailPartsCostEgp.value);
  const depositMinor = toMinorFromEgpInput(detailDepositEgp.value);
  if (estMinor < 0 || partsMinor < 0 || depositMinor < 0) { detailError.value = 'تأكد من صحة الأسعار المدخلة.'; return; }
  const threshold = Math.max(t.originalEstimatedPriceMinor ?? t.estimatedPriceMinor ?? 0, t.approvedPriceMinor ?? 0);
  const needsApproval = estMinor > threshold && estMinor !== t.estimatedPriceMinor;
  if (needsApproval && !detailCustomerApproved.value) { detailError.value = 'السعر أكبر من المتفق عليه — سجّل موافقة العميل.'; return; }
  const isSoftwareDetail = detailKind.value === 'software';
  const lines = isSoftwareDetail ? [] : detailLines.value.filter(l=>l.partName.trim()).map(l=>({ id:l.id ?? null, partName:l.partName.trim(), priceMinor: canSeeCost.value ? Math.max(0,toMinorFromEgpInput(l.priceEgp)) : (oldLinePrice(l.id)), supplierId:l.supplierId || null, supplierName: suppliers.value.find(x=>x.id===l.supplierId)?.name ?? (l.supplierName.trim() || null) }));
  function oldLinePrice(id?: string | null): number {
    const old = ((t.partLines ?? []) as any[]).find((l:any)=>l.id===id);
    return old?.priceMinor ?? 0;
  }
  const oldLines = (t.partLines ?? []).filter((l:any)=>l.state==='expected');
  const linesChanged = !isSoftwareDetail && JSON.stringify(lines.map(l=>[l.id,l.partName,l.priceMinor,l.supplierId])) !== JSON.stringify(oldLines.map((l:any)=>[l.id,l.partName,l.priceMinor ?? 0,l.supplierId ?? null]));
  const moneyPartChanged = estMinor !== t.estimatedPriceMinor || depositMinor !== t.depositMinor ||
    detailKind.value !== t.serviceKind ||
    (depositMinor>0 && (detailDepositMethod.value !== (t.depositPayMethod ?? t.payMethod) || detailDepositWalletId.value !== (t.depositWalletId ?? null))) ||
    linesChanged || !!detailNewLock.value.trim() || detailClearLock.value ||
    ((isSoftwareDetail || oldLines.length===0) && ((t.partsCostMinor !== null && canSeeCost.value && partsMinor !== t.partsCostMinor) || detailPartName.value.trim() !== (t.partName ?? '') || detailPartSupplier.value.trim() !== (t.partSupplier ?? '')));
  detailSubmitting.value = true;
  try {
    const ticketId = t.id;
    const brand = brands.value.find(b=>b.id===detailBrandId.value);
    const model = detailModel.value.trim();
    const save = async () => {
      // Status/technician/note ride the status endpoint only when changed;
      // everything else is one classified updateRepair patch (atomic).
      let updated = await updateRepair({
        id: ticketId,
        customerName: detailCustomerName.value.trim(), customerPhone: detailCustomerPhone.value.trim(),
        brandId: detailBrandId.value || null, clearBrand: !detailBrandId.value,
        modelName: model || null, clearModel: !model,
        deviceName: detailDeviceName.value.trim() || (brand && model ? `${brand.name} ${model}` : model),
        issue: detailIssue.value.trim(), accessories: detailAccessories.value.trim(),
        deviceCondition: detailCondition.value.trim(),
        dueAt: detailDueDate.value ? new Date(`${detailDueDate.value}T20:00:00`).getTime() : null,
        clearDueAt: !detailDueDate.value,
        technicianName: detailTech.value.trim() || null, clearTechnician: !detailTech.value.trim(),
        note: detailNote.value.trim(),
        estimatedPriceMinor: estMinor,
        partsCostMinor: !isSoftwareDetail && (oldLines.length || lines.length) ? null : partsCostForSubmission(canSeeCost.value, partsMinor),
        depositMinor, depositPayMethod: depositMinor>0 ? detailDepositMethod.value : null,
        depositWalletId: detailDepositWalletId.value, clearDepositWallet: !detailDepositWalletId.value,
        partLines: !isSoftwareDetail && (oldLines.length || lines.length) ? lines : null,
        customerApproval: needsApproval ? { approvedPriceMinor: estMinor, approvalMethod: detailApprovalMethod.value } : null,
        imei: detailImei.value.trim() || null, clearImei: !detailImei.value.trim(),
        deviceLock: detailNewLock.value.trim() || null, clearDeviceLock: detailClearLock.value,
        warrantyDays: detailWarrantyDays.value,
        serviceKind: detailKind.value,
        partName: detailPartName.value.trim(),
        partSupplier: detailPartSupplier.value.trim(),
      });
      if (detailStatus.value !== t.status) {
        updated = await updateRepairStatus({ id: ticketId, status: detailStatus.value });
      }
      return updated;
    };
    const outcome = moneyPartChanged
      ? await withOwnerApproval(
          save,
          detailKind.value !== t.serviceKind ? 'تصحيح نوع الخدمة في صيانة' : 'تعديل فلوس أو قطعة في صيانة',
          { kind: 'repair_update', target: ticketId }
        )
      : { status: 'done' as const, value: await save() };
    if ((outcome as any).status === 'cancelled') return;
    const updated = (outcome as any).value;
    detailTarget.value = null;
    okBanner.value = `تم تحديث بيانات تذكرة ${updated.ticketNo}`;
    await loadOverview();
  } catch (e) { detailError.value = describeError(e); }
  finally { detailSubmitting.value = false; }
}

// --- One press undo (`ADR-046`) ---------------------------------------------
//
// Every repair number — the drawer, the wallet balance, today's revenue and
// profit — is summed from the ticket row, so a delivered ticket is undone by
// leaving `delivered`: the money it brought in stops counting, which is exactly
// the refund. Nothing here edits or deletes a row; the audit log keeps who
// undid what, when, and how much went back.
const undoTarget = ref<RepairTicket | null>(null);
const undoReason = ref('');
const undoCashConfirmed = ref(false);
const undoRefundMethod = ref<RepairPayMethod>('cash');
const undoRefundWalletId = ref<string|null>(null);
const undoSubmitting = ref(false);

/** What the customer gets back if this ticket is undone, in money. */
const undoRefundMinor = computed<number>(() => {
  const ticket = undoTarget.value;
  if (!ticket) return 0;
  return ticket.status === 'delivered' ? ticket.finalPriceMinor : ticket.depositMinor;
});

function askUndo(ticket: RepairTicket): void {
  undoTarget.value = ticket;
  undoReason.value = '';
  undoCashConfirmed.value = false;
  undoRefundMethod.value = (((ticket as any).depositPayMethod ?? ticket.payMethod ?? 'cash') as RepairPayMethod);
  undoRefundWalletId.value = (ticket as any).depositWalletId ?? null;
  errorBanner.value = '';
  detailTarget.value = null;
}

async function confirmUndo(): Promise<void> {
  const ticket = undoTarget.value;
  if (!ticket) return;
  undoSubmitting.value = true;
  try {
    const refund = undoRefundMinor.value;
    const outcome = await withOwnerApproval(
      () => cancelRepair(
        ticket.id,
        undoReason.value.trim() || 'تراجع عن العملية',
        undoCashConfirmed.value || undoRefundMethod.value === 'cash',
        undoRefundMethod.value,
        undoRefundWalletId.value,
      ),
      `التراجع عن تذكرة ${ticket.ticketNo}`,
      { kind: 'repair_cancel_refund', target: ticket.id }
    );
    if (outcome.status === 'cancelled') return;
    undoTarget.value = null;
    okBanner.value = refund > 0
      ? `تم التراجع عن تذكرة ${outcome.value.ticketNo}. راجع تسجيل طريقة رد ${money(refund)}؛ قد تحتاج إثباتاً.`
      : `تم التراجع عن تذكرة ${outcome.value.ticketNo}`;
    await loadOverview();
    emit('changed');
  } catch (e) {
    errorBanner.value = describeError(e);
  } finally {
    undoSubmitting.value = false;
  }
}

async function sendTicketWhatsApp(
  ticket: RepairTicket,
  kind: 'intake' | 'ready' | 'delivered'
): Promise<void> {
  const outcome = await openWhatsAppChat({
    phone: ticket.customerPhone,
    message: buildRepairWhatsAppMessage(ticket, shopName.value, kind),
    kind:
      kind === 'ready'
        ? 'repair_ready'
        : kind === 'delivered'
          ? 'repair_delivered'
          : 'repair_intake',
    reference: ticket.ticketNo,
  });
  // Success only when the conversation actually opened.
  if (outcome.ok) {
    errorBanner.value = '';
    okBanner.value =
      kind === 'ready'
        ? `واتساب للعميل ${ticket.customerName} إن الجهاز جاهز للاستلام: ${outcome.note}`
        : `واتساب لتذكرة ${ticket.ticketNo}: ${outcome.note}`;
  } else {
    okBanner.value = '';
    errorBanner.value = outcome.note;
  }
}

async function copyTicketWhatsApp(
  ticket: RepairTicket,
  kind: 'intake' | 'ready' | 'delivered'
): Promise<void> {
  const copied = await copyWhatsAppMessage(
    buildRepairWhatsAppMessage(ticket, shopName.value, kind)
  );
  if (copied) {
    errorBanner.value = '';
    okBanner.value = 'رسالة الواتساب اتنسخت، الصقها في المحادثة وابعت.';
  } else {
    okBanner.value = '';
    errorBanner.value = 'الرسالة ما اتنسختش — انسخها يدويًا من الشاشة.';
  }
}

onMounted(async () => {
  loadSavedIssuePresets();
  await loadOverview();
  if (appearance.shopName?.trim()) {
    shopName.value = appearance.shopName.trim();
  }
  try {
    customers.value = await listCustomers();
  } catch {
    // Non-fatal (e.g. seller role)
  }
});
</script>

<template>
  <div class="page" data-repairs-screen>
    <div class="page-h repairs-head">
      <div>
        <h2>الصيانة والسوفت وير</h2>
        <p class="sub">
          {{ openTicketsCount }} تذكرة مفتوحة في الورشة ·
          {{ readyTicketsCount }} جاهز للتسليم ·
          حساب الصيانة مفصول بالكامل عن حساب السوفت وير
        </p>
      </div>
      <div class="row repairs-top-row">
        <PeriodBar :selection="period" allow-all data-prefix="repairs" @select="selectPeriod" />

        <button
          type="button"
          class="btn"
          data-repairs-new-software
          @click="openIntakeModal('software')"
        >
          <Icon name="zap" />
          <span>+ عملية سوفت وير</span>
        </button>

        <button
          type="button"
          class="btn primary"
          data-repairs-new
          @click="openIntakeModal('hardware')"
        >
          <Icon name="plus" />
          <span>استلام جهاز صيانة</span>
        </button>
      </div>
    </div>

    <div v-if="errorBanner" class="banner err" role="alert">
      <span>{{ errorBanner }}</span>
      <button type="button" class="btn ghost sm" @click="errorBanner = ''">إغلاق</button>
    </div>

    <div v-if="okBanner" class="banner ok" data-repairs-ok-banner>
      <span>{{ okBanner }}</span>
      <button type="button" class="btn ghost sm" @click="okBanner = ''">إغلاق</button>
    </div>

    <section
      v-if="undatedCancellations.length"
      class="card"
      aria-live="polite"
      data-undated-cancellation-alert
      style="display: grid; gap: 10px"
    >
      <strong>يوجد {{ undatedCancellations.length }} عملية ملغاة بدون تاريخ، مستبعدة من صافي الفترة.</strong>
      <p class="sub">صافي الفترات المؤرخة محسوب من العمليات الموثقة فقط. راجع كل عملية واختر تاريخها بنفسك.</p>
      <div class="row" style="gap: 8px; flex-wrap: wrap">
        <button
          v-for="item in undatedCancellations"
          :key="item.id"
          type="button"
          class="btn sm"
          :data-undated-cancellation-review="item.ticketNo"
          @click="openCancellationDateReview(item)"
        >
          مراجعة {{ item.ticketNo }}
        </button>
      </div>
    </section>

    <!-- شريط الحساب المالي المنفصل: فلوس الصيانة لوحدها وفلوس السوفت وير لوحدها -->
    <div class="repairs-toolbar card">
      <div class="row" style="gap: 10px; flex: 1; flex-wrap: wrap">
        <input
          v-model="searchQuery"
          type="search"
          class="input"
          style="flex: 1; min-width: 260px"
          placeholder="ابحث برقم التذكرة أو التليفون أو العميل أو الموديل أو العطل..."
          data-repairs-search
        />

        <div class="seg" role="tablist" aria-label="فلتر نوع العملية">
          <button
            type="button"
            :class="{ active: kindFilter === 'all' }"
            data-repairs-kind="all"
            @click="kindFilter = 'all'"
          >
            كل الصيانة ({{ tickets.filter((t) => t.status !== 'cancelled').length }})
          </button>
          <button
            type="button"
            :class="{ active: kindFilter === 'hardware' }"
            data-repairs-kind="hardware"
            @click="kindFilter = 'hardware'"
          >
            صيانة هاردوير ({{
              tickets.filter((t) => t.serviceKind === 'hardware' && t.status !== 'cancelled').length
            }})
          </button>
          <button
            type="button"
            :class="{ active: kindFilter === 'software' }"
            data-repairs-kind="software"
            @click="kindFilter = 'software'"
          >
            سوفت وير ({{
              tickets.filter((t) => t.serviceKind === 'software' && t.status !== 'cancelled').length
            }})
          </button>
        </div>

        <select v-if="knownTechNames.length > 0" v-model="techFilter" class="sv-sel" aria-label="الفني" data-repairs-tech-filter>
          <option value="all">كل الفنيين</option>
          <option v-for="tech in knownTechNames" :key="tech" :value="tech">{{ tech }}</option>
        </select>
        <button v-if="props.session.role === 'manager'" type="button" class="btn" data-repairs-parts-register @click="partsRegisterOpen = true">
          سجل القطع التالفة والسليمة<span v-if="damagedStockEntries.length"> ({{ damagedStockEntries.length }})</span>
        </button>
      </div>
    </div>
    <div class="repairs-money-grid">
      <!-- 1. حساب الصيانة (هاردوير) لوحده -->
      <section class="card repair-bucket-card hw" data-repairs-hw-card>
        <div class="rb-head">
          <div class="row" style="gap: 8px">
            <span class="badge info">صيانة هاردوير</span>
            <strong>فلوس الصيانة لوحدها</strong>
          </div>
          <span class="muted small">
            {{ hardwareBucket.ticketsCount }} تذكرة · {{ hardwareBucket.deliveredCount }} اتسلّم
          </span>
        </div>
        <p v-if="hardwareBucket.cancelledCount || hardwareBucket.unresolvedRefundCount" class="sub muted small" data-repair-cancellation-summary>
          إلغاءات بالفترة: {{ hardwareBucket.cancelledCount }}، استردادات موثقة: {{ egp(hardwareBucket.verifiedRefundMinor) }}<template v-if="hardwareBucket.unresolvedRefundCount">، استرداد مصدره غير محسوم في {{ hardwareBucket.unresolvedRefundCount }} حالة</template>
        </p>
        <p v-if="hardwareBucket.partsCostMinor === null || hardwareBucket.netProfitMinor === null" class="sub muted small">الأرقام أدناه من الحركات المسجلة فقط وقد تتغير بعد تسوية {{ hardwareBucket.pendingPartsCount ?? 0 }} تذكرة ومراجعة {{ hardwareBucket.unresolvedRefundCount }} استرداد.</p>
        <div class="rb-metrics">
          <div class="rb-metric">
            <span class="lbl">المحصّل في الصيانة</span>
            <strong class="val num" data-hw-revenue>{{ egp(hardwareBucket.totalRevenueMinor) }}</strong>
            <span class="sub muted small">
              عربون {{ egp(hardwareBucket.depositCollectedMinor) }} + تسليم
              {{ egp(hardwareBucket.deliveryCollectedMinor) }}
            </span>
          </div>
          <div v-if="canSeeCost" class="rb-metric">
            <span class="lbl">تكلفة قطع الغيار</span>
            <strong class="val num" data-hw-cost>{{ hardwareBucket.partsCostMinor !== null ? egp(hardwareBucket.partsCostMinor) : hardwareBucket.recordedPartsCostMinor != null ? egp(hardwareBucket.recordedPartsCostMinor) : 'البيانات غير متاحة' }}</strong>
            <span class="sub muted small">{{ hardwareBucket.openCount }} جهاز مفتوح</span>
          </div>
          <div v-if="canSeeCost" class="rb-metric highlight">
            <span class="lbl">{{ hardwareBucket.netProfitMinor != null ? 'صافي فلوس الصيانة' : hardwareBucket.recordedProfitMinor != null ? 'المكسب المسجل (مؤقت)' : 'المكسب غير متاح' }}</span>
            <strong class="val num ok-txt" data-hw-profit>{{ hardwareBucket.netProfitMinor !== null ? egp(hardwareBucket.netProfitMinor) : hardwareBucket.recordedProfitMinor != null ? egp(hardwareBucket.recordedProfitMinor) : 'البيانات غير متاحة' }}</strong>
            <span class="sub muted small">{{ hardwareBucket.netProfitMinor != null ? 'بعد خصم قطع الغيار' : hardwareBucket.recordedProfitMinor != null ? 'حسب الحركات المسجلة فقط؛ يحتاج مراجعة قبل الاعتماد' : 'بيانات المكسب المسجل غير متاحة' }}</span>
          </div>
        </div>
      </section>

      <!-- 2. حساب السوفت وير لوحده -->
      <section class="card repair-bucket-card sw" data-repairs-sw-card>
        <div class="rb-head">
          <div class="row" style="gap: 8px">
            <span class="badge ok">سوفت وير</span>
            <strong>فلوس السوفت وير لوحدها</strong>
          </div>
          <span class="muted small">
            {{ softwareBucket.ticketsCount }} عملية · {{ softwareBucket.deliveredCount }} اتسلّم
          </span>
        </div>
        <p v-if="softwareBucket.cancelledCount || softwareBucket.unresolvedRefundCount" class="sub muted small" data-repair-cancellation-summary>
          إلغاءات بالفترة: {{ softwareBucket.cancelledCount }}، استردادات موثقة: {{ egp(softwareBucket.verifiedRefundMinor) }}<template v-if="softwareBucket.unresolvedRefundCount">، استرداد مصدره غير محسوم في {{ softwareBucket.unresolvedRefundCount }} حالة</template>
        </p>
        <p v-if="softwareBucket.partsCostMinor === null || softwareBucket.netProfitMinor === null" class="sub muted small">الأرقام أدناه من الحركات المسجلة فقط وقد تتغير بعد تسوية {{ softwareBucket.pendingPartsCount ?? 0 }} تذكرة ومراجعة {{ softwareBucket.unresolvedRefundCount }} استرداد.</p>
        <div class="rb-metrics">
          <div class="rb-metric">
            <span class="lbl">المحصّل في السوفت وير</span>
            <strong class="val num" data-sw-revenue>{{ egp(softwareBucket.totalRevenueMinor) }}</strong>
            <span class="sub muted small">
              فورمات · FRP · روم · فك رمز
            </span>
          </div>
          <div v-if="canSeeCost" class="rb-metric">
            <span class="lbl">تكلفة كريدت / شير</span>
            <strong class="val num" data-sw-cost>{{ softwareBucket.partsCostMinor !== null ? egp(softwareBucket.partsCostMinor) : softwareBucket.recordedPartsCostMinor != null ? egp(softwareBucket.recordedPartsCostMinor) : 'البيانات غير متاحة' }}</strong>
            <span class="sub muted small">{{ softwareBucket.openCount }} مفتوح حالياً</span>
          </div>
          <div v-if="canSeeCost" class="rb-metric highlight">
            <span class="lbl">{{ softwareBucket.netProfitMinor != null ? 'صافي فلوس السوفت وير' : softwareBucket.recordedProfitMinor != null ? 'المكسب المسجل (مؤقت)' : 'المكسب غير متاح' }}</span>
            <strong class="val num ok-txt" data-sw-profit>{{ softwareBucket.netProfitMinor !== null ? egp(softwareBucket.netProfitMinor) : softwareBucket.recordedProfitMinor != null ? egp(softwareBucket.recordedProfitMinor) : 'البيانات غير متاحة' }}</strong>
            <span class="sub muted small">{{ softwareBucket.netProfitMinor != null ? 'مكسب السوفت وير المستقل' : softwareBucket.recordedProfitMinor != null ? 'حسب الحركات المسجلة فقط؛ يحتاج مراجعة قبل الاعتماد' : 'بيانات المكسب المسجل غير متاحة' }}</span>
          </div>
        </div>
      </section>

      <!-- 3. حساب الفنيين (حد الصيانة وحد السوفت) وطرق التحصيل -->
      <section class="card repair-bucket-card tech" data-repairs-tech-card>
        <div class="rb-head">
          <strong>حساب الفنيين وطرق التحصيل</strong>
          <span class="muted small">إجمالي القسمين: {{ egp(combinedBucket.totalRevenueMinor) }}</span>
        </div>
        <div v-if="technicians.length > 0" class="tech-list">
          <div
            v-for="t in technicians"
            :key="t.technicianName"
            class="tech-row"
            :data-tech-row="t.technicianName"
          >
            <div>
              <strong><bdi dir="auto">{{ t.technicianName }}</bdi></strong>
              <span class="muted small" style="margin-inline-start: 6px">
                <template v-if="t.hardwareCount > 0">صيانة ({{ t.hardwareCount }})</template>
                <template v-if="t.hardwareCount > 0 && t.softwareCount > 0"> · </template>
                <template v-if="t.softwareCount > 0">سوفت ({{ t.softwareCount }})</template>
              </span>
            </div>
            <div class="row" style="gap: 10px">
              <span class="small muted">محصّل: <b class="num">{{ egp(t.totalRevenueMinor) }}</b></span>
              <span v-if="canSeeCost && t.netProfitMinor !== null" class="badge ok num">
                صافي {{ egp(t.netProfitMinor) }}
              </span>
              <span v-else-if="canSeeCost && t.recordedProfitMinor != null" class="small num">
                المسجل {{ egp(t.recordedProfitMinor) }}، يحتاج مراجعة
              </span>
            </div>
          </div>
        </div>
        <div v-else class="muted small" style="padding: 6px 0">
          لم يتم تحديد اسم فني على التذاكر بعد
        </div>
        <div class="pay-split-strip muted small">
          <span>كاش: <b class="num">{{ egp(combinedBucket.cashCollectedMinor) }}</b></span>
          <span>· فودافون: <b class="num">{{ egp(combinedBucket.vfCollectedMinor) }}</b></span>
          <span>· إنستاباي: <b class="num">{{ egp(combinedBucket.instapayCollectedMinor) }}</b></span>
          <span v-if="combinedBucket.cardCollectedMinor > 0">
            · كارت: <b class="num">{{ egp(combinedBucket.cardCollectedMinor) }}</b>
          </span>
        </div>
      </section>
    </div>

    <!-- شريط الفلترة والبحث -->
    <Modal v-if="partsRegisterOpen" title="سجل القطع التالفة والسليمة" size="wide" @close="partsRegisterOpen = false">
      <div data-repair-damaged-stock-register>
      <p class="sub muted small">السليمة رجعت للمخزن وتقدر تختارها في تذكرة صيانة، والتالفة مستبعدة من البيع ومسجلة خسارة، واللي رجعت للتاجر فلوسها رجعت وتكلفتها مش خسارة.</p>
      <div v-if="damagedStockEntries.length" class="list">
        <div v-for="entry in damagedStockEntries" :key="entry.dispositionId" class="list-item" data-damaged-stock-entry>
          <div class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap">
            <strong>{{ entry.productName }} · {{ entry.quantity }}</strong>
            <span class="badge">{{ repairPartDispositionLabel(entry.disposition) }}</span>
            <span v-if="canSeeCost && entry.disposition === 'damaged'">قيمة الخسارة: {{ egp(entry.unitCostMinor * entry.quantity) }}</span>
            <span v-if="canSeeCost && entry.disposition === 'merchant_return'">رجع من التاجر: {{ egp((entry.refundMinor ?? entry.unitCostMinor) * entry.quantity) }}<template v-if="(entry.refundMinor ?? entry.unitCostMinor) < entry.unitCostMinor"> · الفرق خسارة: {{ egp((entry.unitCostMinor - (entry.refundMinor ?? entry.unitCostMinor)) * entry.quantity) }}</template></span>
            <span>تذكرة {{ entry.ticketNo }} · {{ localDateInput(entry.recordedAt) }}</span>
            <button type="button" class="btn sm" @click="partsRegisterOpen = false; reviewDamagedStockRepair(entry)">مراجعة التذكرة</button>
          </div>
          <p class="sub small">إثبات المدير: {{ entry.evidence }}</p>
        </div>
      </div>
      <p v-else class="sub muted small">لا توجد قطع مرتجعة مسجلة.</p>
      </div>
    </Modal>


    <!-- لوحة الكانبان ذات الـ 5 مراحل -->
    <section
      v-if="pendingPartSettlementTickets.length > 0"
      class="card"
      data-pending-repair-part-settlements
      style="display: grid; gap: 10px"
    >
      <div class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap">
        <div>
          <h2 class="lbl">تسويات قطع صيانة معلّقة ({{ pendingPartSettlementTickets.length }})</h2>
          <p class="sub muted small">التسوية غير محسومة، لكنها لا توقف عرض الحسابات والتقارير. راجع حركة كل قطعة، ولو الدليل مش موجود اتركها تنبيهًا مفتوحًا من غير تخمين.</p>
        </div>
        <button
          type="button"
          class="btn sm"
          aria-controls="pending-repair-part-list"
          :aria-expanded="pendingPartSettlementExpanded"
          data-toggle-pending-part-list
          @click="pendingPartSettlementExpanded = !pendingPartSettlementExpanded"
        >
          {{ pendingPartSettlementExpanded ? 'طي قائمة التسويات' : 'عرض قائمة التسويات' }}
        </button>
      </div>
      <div v-show="pendingPartSettlementExpanded" id="pending-repair-part-list" class="list" aria-label="تذاكر تسوية قطع الصيانة">
        <div class="list-item"><strong>سليمة ورجعت للمحل:</strong> أعدها للمخزون بعد مراجعة الدليل.</div>
        <div class="list-item"><strong>تالفة:</strong> سجّل التلف لتبقى تكلفتها ضمن الخسارة.</div>
        <div class="list-item"><strong>مستهلكة أو مركبة:</strong> أبقِ تكلفتها على الصيانة. لا تخمّن إذا غاب الدليل.</div>
        <div v-for="ticket in pendingPartSettlementTickets" :key="ticket.id" class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap">
          <span><b>{{ ticket.ticketNo }}</b> · {{ ticket.deviceName }} · تسوية القطع تحتاج مراجعة الدليل</span>
          <button type="button" class="btn sm" :aria-label="`مراجعة قطع التذكرة ${ticket.ticketNo}`" :data-pending-part-review="ticket.ticketNo" @click="openDetailModal(ticket)">{{ props.session.role === 'manager' ? (ticket.cancelledPartsStatus === 'used' ? 'سجّل التكلفة الموثقة' : 'راجع وأقر الاستخدام') : 'عرض تفاصيل التذكرة' }}</button>
        </div>
      </div>
    </section>

    <div class="kanban" data-repairs-kanban>
      <div
        v-for="st in REPAIR_KANBAN_STATUSES"
        :key="st.id"
        class="kcol"
        :data-kanban-col="st.id"
      >
        <div class="kh">
          <span class="row" style="gap: 6px">
            <span class="dot" :class="st.tone"></span>
            <b>{{ st.name }}</b>
          </span>
          <span class="badge" :class="st.tone">{{ allTicketsInStage(st.id).length }}</span>
        </div>

        <div class="kb">
          <div v-if="ticketsInStage(st.id).length === 0" class="k-empty">
            فاضي
          </div>

          <div
            v-for="r in ticketsInStage(st.id)"
            :key="r.id"
            class="ticket"
            :data-ticket-no="r.ticketNo"
            :data-ticket-kind="r.serviceKind"
          >
            <div class="tk-h">
              <div class="row" style="gap: 6px">
                <span class="mono">{{ r.ticketNo }}</span>
                <span
                  class="badge"
                  :class="r.serviceKind === 'software' ? 'ok' : 'info'"
                >
                  {{ r.serviceKind === 'software' ? 'سوفت وير' : 'صيانة' }}
                </span>
              </div>
              <span class="muted small">{{ r.dueLabel }}</span>
              <span v-if="r.status === 'waiting' && (r as any).waitingReason" class="badge warn">{{ (r as any).waitingReason === 'approval' ? 'مستني موافقة العميل' : 'مستني قطعة' }}</span>
            </div>

            <div class="row" style="justify-content: space-between; align-items: baseline">
              <div class="device"><bdi dir="auto">{{ r.deviceName }}</bdi></div>
              <span v-if="r.technicianName" class="tech-tag">
                <bdi dir="auto">{{ r.technicianName }}</bdi>
              </span>
            </div>

            <div class="issue"><bdi dir="auto">{{ r.issue }}</bdi></div>
            <div v-if="r.accessories" class="muted small">
              معاه: <bdi dir="auto">{{ r.accessories }}</bdi>
            </div>

            <div class="cust">
              <Icon name="user" />
              <span><bdi dir="auto">{{ customerLabel(r) }}</bdi></span>
              <span
                v-if="r.customerPhone"
                class="mono"
                dir="ltr"
                style="margin-inline-start: auto"
              >{{ r.customerPhone }}</span>
            </div>

            <div class="tk-f">
              <div>
                <div class="muted small">
                  {{ r.status === 'delivered' ? 'تم تحصيل' : 'متوقع' }}:
                  <b class="num" style="color: var(--ink)">{{
                    egp(r.finalPriceMinor || r.estimatedPriceMinor)
                  }}</b>
                </div>
                <div v-if="r.depositMinor > 0 && r.status !== 'delivered'" class="small muted">
                  عربون {{ egp(r.depositMinor) }} · باقي {{ egp(r.remainingMinor) }}
                </div>
                <div
                  v-if="canSeeCost && r.netProfitMinor !== null && r.status === 'delivered'"
                  class="small ok-txt num"
                >
                  صافي: {{ egp(r.netProfitMinor) }} ({{ payMethodLabel(r.payMethod) }})
                </div>
              </div>

              <div class="row" style="gap: 4px; flex-wrap: wrap">
                <button type="button" class="btn sm ghost" title="تعديل / تفاصيل" :data-repair-detail="r.ticketNo" @click="openDetailModal(r)">تفاصيل</button>
                <template v-if="r.status === 'ready'">
                  <button
                    v-if="r.customerPhone"
                    type="button"
                    class="btn sm ok"
                    title="ابعت للعميل إن الجهاز جاهز على واتساب"
                    :data-repair-wa-ready="r.ticketNo"
                    @click="sendTicketWhatsApp(r, 'ready')"
                  >
                    <Icon name="message-circle" /> واتساب جاهز
                  </button>
                  <button
                    type="button"
                    class="btn sm primary"
                    :data-repair-deliver-open="r.ticketNo"
                    @click="openDeliverModal(r)"
                  >
                    سلّم وحصّل
                  </button>
                </template>

                <template v-else-if="r.status === 'delivered'">
                  <button
                    v-if="r.customerPhone"
                    type="button"
                    class="btn sm ghost"
                    title="إيصال واتساب"
                    :data-repair-wa-delivered="r.ticketNo"
                    @click="sendTicketWhatsApp(r, 'delivered')"
                  >
                    <Icon name="message-circle" /> إيصال واتساب
                  </button>
                </template>

                <template v-else>
                  <button
                    type="button"
                    class="btn sm"
                    :data-repair-advance="r.ticketNo"
                    @click="advanceStage(r)"
                  >
                    المرحلة الجاية ←
                  </button>
                  <button
                    type="button"
                    class="btn sm ok"
                    :aria-label="`نقل التذكرة ${r.ticketNo} إلى جاهز للتسليم`"
                    title="ينقل التذكرة إلى جاهز للتسليم فقط، بدون تسجيل تحصيل أو تسليم"
                    :data-repair-ready-shortcut="r.ticketNo"
                    @click="moveTicketToReady(r)"
                  >
                    <Icon name="check" />
                    جاهز للتسليم
                  </button>
                </template>

                <!-- One press, every stage (`ADR-046`) -->
                <button
                  type="button"
                  class="btn sm danger ghost"
                  title="تراجع عن العملية — يرجّع الفلوس والحسابات زي ما كانت"
                  :data-repair-undo="r.ticketNo"
                  @click="askUndo(r)"
                >
                  <Icon name="rotate-ccw" />
                </button>
              </div>
            </div>
          </div>
          <button
            v-if="allTicketsInStage(st.id).length > ticketsInStage(st.id).length"
            type="button"
            class="btn sm"
            :data-repair-show-more="st.id"
            @click="showMoreStageTickets(st.id)"
          >
            عرض {{ Math.min(15, allTicketsInStage(st.id).length - ticketsInStage(st.id).length) }} تذكرة إضافية من {{ allTicketsInStage(st.id).length }}
          </button>
        </div>
      </div>
    </div>

    <!-- نافذة استلام جهاز صيانة أو عملية سوفت وير -->
    <Modal
      v-if="cancellationDateTarget"
      :title="`توثيق تاريخ إلغاء ${cancellationDateTarget.ticketNo}`"
      sub="الاقتراح للمراجعة فقط. التاريخ المختار سيحفظ كتاريخ يدوي موثق في سجل التدقيق."
      size="sm"
      @close="cancellationDateTarget = null"
    >
      <div style="display: grid; gap: 12px">
        <p class="sub">
          تاريخ استرشادي من سجل التذكرة: <bdi class="num">{{ fmtDate(new Date(cancellationDateTarget.suggestedAt)) }}</bdi>.
          لم يتم اعتماده تلقائيًا.
        </p>
        <label class="field">
          <span class="lbl">تاريخ الإلغاء الذي راجعته *</span>
          <input
            v-model="cancellationDateValue"
            type="date"
            class="input"
            :min="localDateInput(cancellationDateTarget.createdAt)"
            :max="localDateInput(Date.now())"
            required
            data-manual-cancellation-date
          />
        </label>
        <div v-if="cancellationDateError" class="banner err" role="alert">
          {{ cancellationDateError }}
        </div>
      </div>
      <template #foot>
        <button type="button" class="btn" :disabled="cancellationDateSubmitting" @click="cancellationDateTarget = null">إلغاء</button>
        <button
          type="button"
          class="btn primary"
          :disabled="cancellationDateSubmitting || !cancellationDateValue"
          data-save-manual-cancellation-date
          @click="saveCancellationDate"
        >
          {{ cancellationDateSubmitting ? 'جارٍ الحفظ...' : 'تأكيد التاريخ وحفظه' }}
        </button>
      </template>
    </Modal>

    <Modal
      v-if="showIntake"
      :title="intakeKind === 'software' ? 'تسجيل عملية سوفت وير' : 'استلام جهاز صيانة'"
      sub="الأساسيات باينة، والباقي في «أخرى»"
      size="wide"
      @close="showIntake = false"
    >
     <div class="repair-form">
      <div v-if="intakeError" class="banner err" role="alert" style="margin-bottom: 12px">{{ intakeError }}</div>
      <div class="row" style="justify-content: space-between; gap: 10px; flex-wrap: wrap; margin-bottom: 12px">
        <div class="seg" role="tablist" aria-label="مسار التذكرة">
          <button type="button" :class="{ active: intakeKind === 'hardware' }" data-intake-kind="hardware" @click="switchIntakeKind('hardware')"><Icon name="wrench" /> صيانة هاردوير</button>
          <button type="button" :class="{ active: intakeKind === 'software' }" data-intake-kind="software" @click="switchIntakeKind('software')"><Icon name="zap" /> سوفت وير</button>
        </div>
        <label class="switch-field" data-intake-deliver-now>
          <span class="switch"><input v-model="intakeDeliverNow" type="checkbox" /><span></span></span>
          <span class="cap">اتسلّمت في ساعتها (تحصيل فوري)</span>
        </label>
      </div>

      <!-- الأساسيات: السعر والعربون فوق خالص -->
      <div class="form-grid" :class="{ 'cols-3': !intakeDeliverNow }" data-intake-basics>
        <label class="field">
          <span class="lbl">{{ intakeDeliverNow ? 'السعر النهائي' : 'سعر البيع المتفق عليه' }} ({{ moneyUnitWord() }})</span>
          <input v-model="intakePriceEgp" type="number" min="0" class="input" placeholder="0" data-intake-price data-autofocus />
        </label>
        <label v-if="!intakeDeliverNow" class="field">
          <span class="lbl">العربون ({{ moneyUnitWord() }})</span>
          <input v-model="intakeDepositEgp" type="number" min="0" class="input" placeholder="0" data-intake-deposit />
        </label>
        <div v-if="!intakeDeliverNow" class="field">
          <span class="lbl">الباقي على العميل</span>
          <strong class="readout num" data-intake-remaining>{{ egp(intakeRemainingMinor) }}</strong>
        </div>
        <label class="field">
          <span class="lbl">طريقة الدفع</span>
          <select v-model="intakePayMethod" class="input" data-intake-pay-method>
            <option v-for="m in REPAIR_PAY_METHODS" :key="m.id" :value="m.id">{{ m.label }}</option>
          </select>
        </label>
      </div>
      <label v-if="!intakeDeliverNow && toMinorFromEgpInput(intakeDepositEgp) > toMinorFromEgpInput(intakePriceEgp)" class="row" style="gap: 8px; margin-top: 8px">
        <input v-model="intakeDepositOverConfirm" type="checkbox" data-intake-deposit-over />
        <span class="small">العربون أكبر من السعر، وده مقصود</span>
      </label>
      <label v-if="intakeDeliverNow && toMinorFromEgpInput(intakePriceEgp) === 0" class="row" style="gap: 8px; margin-top: 8px">
        <input v-model="intakeFreeConfirm" type="checkbox" data-intake-free />
        <span class="small">خدمة مجانية فعلًا (سعر صفر)</span>
      </label>
      <div v-if="intakeDeliverNow || toMinorFromEgpInput(intakeDepositEgp) > 0" style="margin-top: 10px">
        <WalletNumberChips :method="intakePayMethod" v-model="intakePayWalletId" data-intake-pay-wallet />
      </div>

      <div class="form-grid" style="margin-top: 12px">
        <CustomerPhoneField
          v-model:phone="intakePhone"
          v-model:name="intakeCustomerName"
          :customers="customers"
          phone-attr="data-intake-phone"
          picker-attr="data-intake-customer-picker"
          @typed="onIntakePhoneInput"
          @picked="intakeOtherOpen = true"
        />
        <label class="field">
          <span class="lbl">الشركة</span>
          <span class="row" style="gap: 6px">
            <select v-model="intakeBrandId" class="input" data-intake-brand>
              <option value="">من غير شركة</option>
              <option v-for="b in brands.filter((x) => !x.hidden)" :key="b.id" :value="b.id">{{ b.name }}</option>
              <option value="__new__">+ ضيف شركة جديدة</option>
            </select>
          </span>
          <span v-if="intakeBrandId === '__new__'" class="row" style="gap: 6px; margin-top: 6px">
            <input v-model="newBrandName" class="input" placeholder="اسم الشركة الجديدة" data-intake-new-brand @keydown.enter.prevent="addBrand" />
            <button type="button" class="btn sm" @click="addBrand">ضيف</button>
          </span>
        </label>
        <label class="field">
          <span class="lbl">الموديل *</span>
          <input v-model="intakeDevice" type="text" class="input" list="repair-model-history" placeholder="مثلاً: Galaxy A54" data-intake-device />
          <datalist id="repair-model-history"><option v-for="m in modelSuggestions" :key="m" :value="m" /></datalist>
        </label>
        <label class="field">
          <span class="lbl">حالة الجهاز</span>
          <input v-model="intakeCondition" type="text" class="input" placeholder="خدوش / كسر / شغال..." data-intake-condition />
        </label>
      </div>

      <div class="form-grid" style="margin-top: 12px">
        <label class="field">
          <span class="lbl">{{ intakeKind === 'software' ? 'المشكلة / العملية' : 'المشكلة / العيب' }}</span>
          <select v-model="intakeIssuePick" class="input" data-intake-issue-select @change="pickIntakeIssue">
            <option value="">اختار من القائمة</option>
            <option v-for="iss in quickIssueChipsForIntake" :key="iss" :value="iss">{{ iss }}</option>
            <option value="__new__">+ ضيف مشكلة جديدة</option>
          </select>
          <button v-if="intakeIssuePick && intakeIssuePick !== '__new__' && !(intakeKind === 'software' ? SOFTWARE_QUICK_ISSUES : HARDWARE_QUICK_ISSUES).includes(intakeIssuePick)" type="button" class="btn sm ghost" style="margin-top: 6px" :data-remove-issue-preset="intakeIssuePick" @click="removeIssuePreset(intakeIssuePick)">حذف «{{ intakeIssuePick }}» من القائمة</button>
          <span v-if="intakeIssuePick === '__new__'" class="row" style="gap: 6px; margin-top: 6px">
            <input v-model="savedIssueDraft" type="text" class="input" maxlength="80" placeholder="اسم المشكلة الجديدة" data-saved-issue-draft @keydown.enter.prevent="saveIssuePreset" />
            <button type="button" class="btn sm" data-save-issue-preset @click="saveIssuePreset">ضيف</button>
          </span>
        </label>
        <label class="field">
          <span class="lbl">بيان إضافي</span>
          <input v-model="intakeIssueNote" type="text" class="input" placeholder="وصف إضافي للعيب..." data-intake-issue />
        </label>
      </div>

      <div class="field" style="margin-top: 12px">
        <span class="lbl">الملحقات المستلمة (عشان محدش يقول سبت الشاحن)</span>
        <div class="chips">
          <button v-for="acc in REPAIR_ACCESSORIES" :key="acc" type="button" class="chip" :class="{ active: intakeAccessories.includes(acc) }" :data-intake-acc-chip="acc" @click="toggleAccessoryChip(acc)">{{ acc }}</button>
          <button type="button" class="chip" :class="{ active: intakeAccessories.includes('مفيش') }" data-intake-acc-none @click="toggleAccessoryChip('مفيش')">مفيش</button>
          <input v-model="intakeAccessoriesOther" type="text" class="input" placeholder="أخرى..." data-intake-acc-other />
        </div>
      </div>

      <div class="form-grid" style="margin-top: 12px">
        <label class="field">
          <span class="lbl">الفني المسؤول</span>
          <input v-model="intakeTech" type="text" class="input" placeholder="اسم الفني" list="repair-tech-history" data-intake-tech />
          <datalist id="repair-tech-history"><option v-for="t in knownTechNames" :key="t" :value="t" /></datalist>
        </label>
        <label class="field">
          <span class="lbl">مدة الضمان</span>
          <select v-model="intakeWarrantyDays" class="input" data-intake-warranty>
            <option v-for="w in REPAIR_WARRANTY_OPTIONS" :key="w.days" :value="w.days">{{ w.label }}</option>
          </select>
          <span v-if="intakeWarrantyDays > 0" class="hint">الضمان ينتهي <bdi class="num">{{ fmtDate(new Date(Date.now() + intakeWarrantyDays * 86400000)) }}</bdi></span>
        </label>
      </div>

      <div class="form-grid" :class="{ 'cols-3': intakeKind === 'hardware', 'basics-single': intakeKind === 'software' && !canSeeCost }" style="margin-top: 12px">
        <label class="field">
          <span class="lbl">{{ intakeKind === 'software' ? 'المصدر/السيرفر (اختياري)' : 'القطعة المتوقعة (اختياري)' }}</span>
          <input v-model="intakePartName" type="text" class="input" :placeholder="intakeKind === 'software' ? 'مثال: اسم السيرفر أو مصدر الكريدت' : 'مثال: شاشة أصلية'" data-intake-part-name />
        </label>
        <label v-if="canSeeCost" class="field">
          <span class="lbl">{{ intakeKind === 'software' ? 'تكلفة كريدت/شير' : 'سعر القطعة' }} ({{ moneyUnitWord() }})</span>
          <input v-model="intakePartsCostEgp" type="number" min="0" class="input" placeholder="0" data-intake-parts-cost />
          <span class="hint">{{ intakeKind === 'software' ? 'اللي اتصرف كريدت/شير على العملية — بيتحسب من المكسب عند التسليم.' : 'متوقعة بس — مش مصروف غير لما تتأكد إنها اتركبت.' }}</span>
        </label>
        <label v-if="intakeKind === 'hardware'" class="field">
          <span class="lbl">المورد</span>
          <span class="row" style="gap: 6px">
            <select v-model="intakeSupplierId" class="input" data-intake-supplier @change="intakePartSupplier = suppliers.find((x) => x.id === intakeSupplierId)?.name ?? ''">
              <option value="">من غير مورد</option>
              <option v-for="sup in suppliers" :key="sup.id" :value="sup.id">{{ sup.name }}</option>
              <option value="__new__">+ ضيف مورد جديد</option>
            </select>
          </span>
          <span v-if="intakeSupplierId === '__new__'" class="row" style="gap: 6px; margin-top: 6px">
            <input v-model="newSupplierName" class="input" placeholder="اسم المورد الجديد" data-intake-new-supplier @keydown.enter.prevent="addSupplier" />
            <button type="button" class="btn sm" @click="addSupplier">ضيف</button>
          </span>
        </label>
      </div>

      <button type="button" class="btn ghost" style="margin-top: 14px" :aria-expanded="intakeOtherOpen" data-intake-other-toggle @click="intakeOtherOpen = !intakeOtherOpen">
        {{ intakeOtherOpen ? 'طي «أخرى»' : 'أخرى: الاسم، موعد التسليم، رمز القفل، IMEI' }}
      </button>
      <div v-if="intakeOtherOpen" class="form-grid" style="margin-top: 10px" data-intake-other>
        <label class="field">
          <span class="lbl">اسم العميل (اختياري)</span>
          <input v-model="intakeCustomerName" type="text" class="input" placeholder="بيكمّل لوحده لو العميل مسجّل" data-intake-customer />
        </label>
        <label class="field">
          <span class="lbl">موعد التسليم</span>
          <div class="chips" role="group" aria-label="موعد التسليم" data-intake-due>
            <button type="button" class="chip" :class="{ active: intakeDue === 'today' }" @click="intakeDue = 'today'">النهارده</button>
            <button type="button" class="chip" :class="{ active: intakeDue === 'tomorrow' }" @click="intakeDue = 'tomorrow'">بكره</button>
            <button type="button" class="chip" :class="{ active: intakeDue === 'custom' }" @click="intakeDue = 'custom'">اختار تاريخ</button>
          </div>
          <input v-if="intakeDue === 'custom'" v-model="intakeCustomDueDate" type="date" class="input" :min="localDateInput(Date.now())" data-intake-custom-due />
        </label>
        <label class="field">
          <span class="lbl">رمز / باترن القفل (اختياري، مخفي)</span>
          <span class="row" style="gap: 6px">
            <input v-model="intakeLock" :type="intakeLockShow ? 'text' : 'password'" class="input" placeholder="1234 أو حرف L" data-intake-lock autocomplete="off" />
            <button type="button" class="btn sm ghost" @click="intakeLockShow = !intakeLockShow">{{ intakeLockShow ? 'اخفي' : 'إظهار' }}</button>
          </span>
        </label>
        <div class="field">
          <label class="lbl" for="repair-intake-imei">IMEI (اختياري)</label>
          <div class="row" style="gap: 6px; align-items: center">
            <input id="repair-intake-imei" v-model="intakeImei" type="text" dir="ltr" class="input" placeholder="اختياري" data-intake-imei />
            <CameraScanButton :compact="true" data-intake-scan-imei @scan="onIntakeScan" />
          </div>
        </div>
      </div>
     </div>

      <template #foot>
        <button type="button" class="btn" @click="showIntake = false">إلغاء</button>
        <button type="button" class="btn primary" :disabled="intakeSubmitting" data-intake-submit @click="submitIntake">
          {{ intakeDeliverNow ? 'تسجيل وتحصيل فوراً' : 'حفظ التذكرة واستلام الجهاز' }}
        </button>
      </template>
    </Modal>

    <Modal v-if="receiptTicket" :title="receiptKind === 'delivered' ? 'إيصال تسليم' : 'إيصال استلام'" :sub="`تذكرة ${receiptTicket.ticketNo} — ${receiptTicket.deviceName}`" size="sm" @close="receiptTicket = null">
      <p class="sub">{{ receiptKind === 'delivered' ? 'الجهاز اتسلّم والحساب اتحصّل. ابعت إيصال التسليم للعميل واتساب، الرسالة جاهزة للإرسال وانت اللي تدوس إرسال.' : 'التذكرة اتحفظت. ابعت الإيصال للعميل واتساب، الرسالة جاهزة للإرسال وانت اللي تدوس إرسال.' }}</p>
      <p v-if="!receiptTicket.customerPhone" class="sub muted">مفيش رقم عميل، فواتساب مش متاح. الطباعة موجودة لو عندك مكنة.</p>
      <template #foot>
        <button type="button" class="btn primary" :disabled="!receiptTicket.customerPhone" data-repair-receipt-wa @click="sendTicketWhatsApp(receiptTicket, receiptKind)">إيصال واتساب</button>
        <button type="button" class="btn" data-repair-receipt-copy @click="copyTicketWhatsApp(receiptTicket, receiptKind)">انسخ الرسالة</button>
        <button type="button" class="btn" data-repair-receipt-print @click="printReceipt">طباعة</button>
        <button type="button" class="btn ghost" @click="receiptTicket = null">إغلاق</button>
      </template>
    </Modal>

    <!-- نافذة تسليم الجهاز وتحصيل الباقي -->
    <Modal
      v-if="deliverTarget"
      :title="`تسليم وتحصيل — تذكرة ${deliverTarget.ticketNo}`"
      :sub="`${deliverTarget.deviceName} · ${customerLabel(deliverTarget)} (${serviceKindLabel(deliverTarget.serviceKind)})`"
      size="md"
      @close="deliverTarget = null"
    >
      <div style="display: grid; gap: 12px">
        <div v-if="deliverError" class="banner err" role="alert">
          {{ deliverError }}
        </div>

        <div class="form-grid">
          <label class="field">
            <span class="lbl">السعر النهائي للعميل ({{ moneyUnitWord() }}) *</span>
            <input
              v-model="deliverFinalPriceEgp"
              type="number"
              min="0"
              class="input"
              :class="{ mono: deliverFinalPriceEgp !== '' }"
              :dir="deliverFinalPriceEgp ? 'ltr' : 'rtl'"
              data-deliver-final-price
            />
          </label>

          <label v-if="canSeeCost" class="field">
            <span class="lbl">
              {{
                deliverTarget.serviceKind === 'software'
                  ? `تكلفة كريدت/شير (${moneyUnitWord()})`
                  : `تكلفة قطع الغيار (${moneyUnitWord()})`
              }}
            </span>
            <input
              v-model="deliverPartsCostEgp"
              type="number"
              min="0"
              class="input"
              :class="{ mono: deliverPartsCostEgp !== '' }"
              :dir="deliverPartsCostEgp ? 'ltr' : 'rtl'"
              data-deliver-parts-cost
            />
          </label>
        </div>

        <div class="card" style="padding: 12px; background: var(--surface-2)">
          <div class="row" style="justify-content: space-between">
            <span class="muted">عربون مدفوع مسبقاً:</span>
            <b class="num">{{ egp(deliverTarget.depositMinor) }}</b>
          </div>
          <div class="row" style="justify-content: space-between; margin-top: 6px">
            <span><b>المطلوب تحصيله دلوقتي:</b></span>
            <strong class="num" style="font-size: 16px" data-deliver-remaining>
              {{ egp(deliverRemainingMinor) }}
            </strong>
          </div>
          <div v-if="deliverTarget.depositMinor > Math.max(0, toMinorFromEgpInput(deliverFinalPriceEgp))" class="row" style="justify-content: space-between; margin-top: 6px" data-deliver-refund>
            <span><b>يُرد للعميل (العربون أكبر من النهائي):</b></span>
            <strong class="num">{{ egp(deliverTarget.depositMinor - Math.max(0, toMinorFromEgpInput(deliverFinalPriceEgp))) }}</strong>
          </div>
          <div
            v-if="canSeeCost"
            class="row"
            style="justify-content: space-between; margin-top: 6px"
          >
            <span class="muted">
              صافي مكسب
              {{ deliverTarget.serviceKind === 'software' ? 'السوفت وير' : 'الصيانة' }}:
            </span>
            <b class="num ok-txt" data-deliver-net-profit>{{ egp(deliverNetProfitMinor) }}</b>
          </div>
        </div>

        <div v-if="deliverNeedsApproval" class="card" style="padding:12px" data-deliver-approval>
          <label class="row" style="gap:8px"><input v-model="deliverCustomerApproved" type="checkbox" data-deliver-customer-approved /><span>العميل وافق على السعر النهائي الأكبر من المتفق عليه</span></label>
          <select v-model="deliverApprovalMethod" class="input" data-deliver-approval-method style="margin-top:8px">
            <option value="whatsapp">الموافقة واتساب</option><option value="call">الموافقة مكالمة</option><option value="in_shop">الموافقة في المحل</option>
          </select>
        </div>
        <div class="field">
          <span class="lbl">طريقة تحصيل الباقي</span>
          <div class="seg" role="radiogroup" aria-label="طريقة التحصيل">
            <button
              v-for="m in REPAIR_PAY_METHODS"
              :key="m.id"
              type="button"
              :class="{ active: deliverPayMethod === m.id }"
              :data-deliver-method="m.id"
              @click="deliverPayMethod = m.id"
            >
              {{ m.label }}
            </button>
          </div>
          <WalletNumberChips
            :method="deliverPayMethod"
            v-model="deliverPayWalletId"
            data-deliver-pay-wallet
          />
        </div>

        <div class="form-grid">
          <label class="field">
            <span class="lbl">الفني المسؤول</span>
            <input
              v-model="deliverTech"
              type="text"
              class="input"
              placeholder="اسم الفني"
              list="repair-tech-history"
              data-deliver-tech
            />
            <datalist id="repair-tech-history"><option v-for="t in knownTechNames" :key="t" :value="t" /></datalist>
          </label>

          <label class="field">
            <span class="lbl">مدة الضمان</span>
            <select v-model="deliverWarrantyDays" class="input" data-deliver-warranty>
              <option
                v-for="w in REPAIR_WARRANTY_OPTIONS"
                :key="w.days"
                :value="w.days"
              >
                {{ w.label }}
              </option>
            </select>
            <span v-if="deliverWarrantyDays > 0" class="hint" data-deliver-warranty-end>
              الضمان ينتهي <bdi class="num">{{ fmtDate(new Date(Date.now() + deliverWarrantyDays * 86400000)) }}</bdi>
            </span>
          </label>
        </div>

        <div v-if="deliverTarget.serviceKind === 'hardware' && (deliverTarget as any).partLines?.length" class="field" data-deliver-part-lines>
          <span class="lbl">القطع: أكّد المستخدمة فعلًا قبل التسليم</span>
          <div v-for="line in (deliverTarget as any).partLines" :key="line.id" class="row" style="justify-content: space-between; gap: 8px">
            <span><bdi dir="auto">{{ line.partName }}</bdi> · {{ line.state === 'used' ? 'مستخدمة' : line.state === 'removed' ? 'اتشالت' : 'متوقعة' }}</span>
            <span v-if="canSeeCost" class="num">{{ egp(line.priceMinor ?? 0) }}</span>
          </div>
          <span class="hint">تأكيد القطع هنا بموافقة المالك برقمه.</span>
          <div v-for="line in (deliverTarget as any).partLines.filter((l:any)=>l.state==='expected')" :key="'confirm-'+line.id" class="row" style="gap:6px;align-items:center">
            <span class="small">{{ line.partName }}:</span>
            <button type="button" class="btn sm" :class="{primary: deliverConfirmStates[line.id]==='used'}" :data-deliver-confirm-used="line.id" @click="deliverConfirmStates[line.id]='used'">اتركبت فعلًا</button>
            <button type="button" class="btn sm" :class="{primary: deliverConfirmStates[line.id]==='removed'}" :data-deliver-confirm-removed="line.id" @click="deliverConfirmStates[line.id]='removed'">ما اتركبتش</button>
          </div>
        </div>

        <label class="field">
          <span class="lbl">ملاحظات التسليم (اختياري)</span>
          <input
            v-model="deliverNote"
            type="text"
            class="input"
            placeholder="أي ملاحظة عند التسليم..."
            data-deliver-note
          />
        </label>
      </div>

      <template #foot>
        <button type="button" class="btn" @click="deliverTarget = null">إلغاء</button>
        <button
          type="button"
          class="btn primary"
          :disabled="deliverSubmitting"
          data-deliver-confirm
          @click="submitDeliver"
        >
          تأكيد التسليم والتحصيل
        </button>
      </template>
    </Modal>

    <!-- نافذة التراجع عن العملية (`ADR-046`): كل التذاكر، بضغطة واحدة -->
    <Modal
      v-if="undoTarget"
      :title="`تراجع عن تذكرة ${undoTarget.ticketNo}`"
      :sub="`${undoTarget.deviceName} · ${customerLabel(undoTarget)}`"
      size="md"
      @close="undoTarget = null"
    >
      <div style="display: grid; gap: 12px">
        <div class="note" style="margin: 0">
          <Icon name="info" />
          <span>
            التراجع بيقفل التذكرة، لكنه مش إثبات لوحده إن الفلوس اتردّت أو خرجت من درج معين.
            الرد المختلط أو غير المعروف يفضل معلّق للمراجعة، من غير تخمين طريقة الصرف.
          </span>
        </div>

        <div class="card" style="padding: 12px; background: var(--surface-2)">
          <div class="row" style="justify-content: space-between">
            <span class="muted">هيرجع للعميل:</span>
            <strong class="num" :class="{ 'danger-txt': undoRefundMinor > 0 }" data-undo-refund>
              {{ egp(undoRefundMinor) }}
            </strong>
          </div>
          <div
            v-if="undoTarget.status === 'delivered'"
            class="muted small"
            style="margin-top: 6px"
          >
            التذكرة دي كانت اتسلّمت — المبلغ المطلوب مراجعته للرد كله ({{ egp(undoTarget.finalPriceMinor) }})
            مش العربون بس.
          </div>
          <div
            v-else-if="undoRefundMinor > 0"
            class="muted small"
            style="margin-top: 6px"
          >
            راجع طريقة رد العربون الفعلية قبل تأكيد العملية.
          </div>
        </div>

        <label v-if="undoRefundMinor > 0 && undoTarget.payMethod === 'cash'" class="field">
          <span><input v-model="undoCashConfirmed" type="checkbox" data-undo-cash-confirmed /> أؤكد إني دفعت كامل المبلغ نقداً بالفعل</span>
          <span class="muted small">يُسجّل كاش فقط لو مصادر التحصيل تثبت إن المبلغ كله كان نقداً؛ وإلا تفضل طريقة الرد غير محسومة.</span>
        </label>
        <p class="muted small">ستبقى تسوية قطع الصيانة خارج التقرير حتى تُربط القطع المصروفة بالتذكرة ويُوثق مصير كل وحدة بدليل.</p>
        <div v-if="undoRefundMinor > 0" class="field" data-undo-refund-method>
          <span class="lbl">الفلوس هترجع للعميل إزاي فعلًا؟</span>
          <select v-model="undoRefundMethod" class="input">
            <option v-for="m in REPAIR_PAY_METHODS" :key="m.id" :value="m.id">{{ m.label }}</option>
          </select>
          <WalletNumberChips :method="undoRefundMethod" v-model="undoRefundWalletId" />
        </div>
        <label class="field">
          <span class="lbl">سبب التراجع (اختياري)</span>
          <input
            v-model="undoReason"
            type="text"
            class="input"
            placeholder="مثلًا: العميل رجع الجهاز أو غلطة في التسجيل"
            data-undo-reason
          />
        </label>

        <div v-if="errorBanner" class="banner err" role="alert">{{ errorBanner }}</div>
      </div>

      <template #foot>
        <button type="button" class="btn" @click="undoTarget = null">سيبها زي ما هي</button>
        <button
          type="button"
          class="btn danger"
          :disabled="undoSubmitting"
          data-undo-confirm
          @click="confirmUndo"
        >
          {{ undoSubmitting ? 'بيتراجع...' : 'أيوه، تراجع' }}
        </button>
      </template>
    </Modal>

    <!-- نافذة تفاصيل وتعديل التذكرة المفتوحة -->
    <Modal
      v-if="detailTarget"
      :title="`تفاصيل تذكرة ${detailTarget.ticketNo}`"
      :sub="`${detailTarget.deviceName} · ${customerLabel(detailTarget)}`"
      size="md"
      @close="detailTarget = null"
    >
      <div style="display: grid; gap: 12px">
        <div v-if="detailError" class="banner err" role="alert">
          {{ detailError }}
        </div>
        <div v-if="detailReadError" class="banner warn" role="alert">
          {{ detailReadError }}
        </div>

        <div v-if="detailTarget.status !== 'cancelled'" class="form-grid">
          <label class="field">
            <span class="lbl">المرحلة الحالية</span>
            <select v-model="detailStatus" class="input" data-detail-status>
              <option
                v-for="s in REPAIR_KANBAN_STATUSES.filter((st) => st.id !== 'delivered')"
                :key="s.id"
                :value="s.id"
              >
                {{ s.name }}
              </option>
            </select>
          </label>

          <label class="field">
            <span class="lbl">الفني المسؤول</span>
            <input
              v-model="detailTech"
              type="text"
              class="input"
              list="repair-tech-history"
              data-detail-tech
            />
            <datalist id="repair-tech-history"><option v-for="t in knownTechNames" :key="t" :value="t" /></datalist>
          </label>

          <label class="field">
            <span class="lbl">نوع الخدمة (تصحيحه بموافقة المالك)</span>
            <select v-model="detailKind" class="input" data-detail-kind>
              <option value="hardware">صيانة هاردوير</option>
              <option value="software">سوفت وير</option>
            </select>
          </label>

          <label class="field">
            <span class="lbl">مدة الضمان</span>
            <select v-model="detailWarrantyDays" class="input" data-detail-warranty>
              <option v-for="w in REPAIR_WARRANTY_OPTIONS" :key="w.days" :value="w.days">{{ w.label }}</option>
            </select>
            <span v-if="detailWarrantyDays > 0" class="hint">الضمان ينتهي <bdi class="num">{{ fmtDate(new Date((detailTarget.deliveredAt ?? Date.now()) + detailWarrantyDays * 86400000)) }}</bdi></span>
          </label>

          <label class="field">
            <span class="lbl">سعر البيع المتفق عليه ({{ moneyUnitWord() }})</span>
            <input
              v-model="detailEstPriceEgp"
              type="number"
              min="0"
              class="input"
              :class="{ mono: detailEstPriceEgp !== '' }"
              :dir="detailEstPriceEgp ? 'ltr' : 'rtl'"
              data-detail-price
            />
          </label>

          <label v-if="canSeeCost" class="field">
            <span class="lbl">
              {{ detailKind === 'software' ? 'تكلفة كريدت/شير' : (detailTarget.status === 'delivered' ? 'تكلفة القطع النهائية' : 'تكلفة القطع التقديرية') }} ({{ moneyUnitWord() }})
            </span>
            <input
              v-model="detailPartsCostEgp"
              type="number"
              min="0"
              class="input"
              :class="{ mono: detailPartsCostEgp !== '' }"
              :dir="detailPartsCostEgp ? 'ltr' : 'rtl'"
              :disabled="detailPartIssues.length > 0"
              data-detail-parts-cost
            />
            <span v-if="detailTarget.status !== 'delivered'" class="hint">لا تدخل صافي المكسب الفعلي إلا بعد التسليم.</span>
          </label>

          <label class="field">
            <span class="lbl">{{ detailKind === 'software' ? 'المصدر/السيرفر' : 'اسم القطعة' }}</span>
            <input
              v-model="detailPartName"
              type="text"
              class="input"
              :placeholder="detailKind === 'software' ? 'اسم السيرفر أو مصدر الكريدت' : 'مثال: شاشة A15 أصلية'"
              data-detail-part-name
            />
          </label>

          <label v-if="detailKind === 'hardware'" class="field">
            <span class="lbl">المورد</span>
            <input
              v-model="detailPartSupplier"
              type="text"
              class="input"
              placeholder="مين وارّد القطعة"
              data-detail-part-supplier
            />
          </label>
        </div>

        <div v-if="detailTarget.status !== 'cancelled'" class="form-grid" data-detail-full-edit>
          <CustomerPhoneField v-model:phone="detailCustomerPhone" v-model:name="detailCustomerName" :customers="customers" phone-attr="data-detail-phone" picker-attr="data-detail-customer-picker" />
          <label class="field"><span class="lbl">اسم العميل (اختياري)</span><input v-model="detailCustomerName" class="input" data-detail-customer /></label>
          <label class="field"><span class="lbl">الشركة</span><select v-model="detailBrandId" class="input" data-detail-brand><option value="">من غير شركة</option><option v-for="b in brands.filter(x=>!x.hidden)" :key="b.id" :value="b.id">{{ b.name }}</option></select></label>
          <label class="field"><span class="lbl">الموديل</span><input v-model="detailModel" class="input" list="repair-model-history" data-detail-model /></label>
          <label class="field"><span class="lbl">الجهاز</span><input v-model="detailDeviceName" class="input" data-detail-device /></label>
          <label class="field"><span class="lbl">العيب</span><input v-model="detailIssue" class="input" data-detail-issue /></label>
          <label class="field"><span class="lbl">الملحقات المستلمة</span><input v-model="detailAccessories" class="input" data-detail-accessories /></label>
          <label class="field"><span class="lbl">حالة الجهاز</span><input v-model="detailCondition" class="input" data-detail-condition /></label>
          <label class="field"><span class="lbl">موعد التسليم</span><input v-model="detailDueDate" type="date" class="input" data-detail-due /></label>
          <label class="field"><span class="lbl">العربون ({{ moneyUnitWord() }})</span><input v-model="detailDepositEgp" type="number" min="0" class="input" data-detail-deposit /></label>
          <label v-if="toMinorFromEgpInput(detailDepositEgp)>0" class="field"><span class="lbl">طريقة دفع العربون</span><select v-model="detailDepositMethod" class="input" data-detail-deposit-method><option v-for="m in REPAIR_PAY_METHODS" :key="m.id" :value="m.id">{{ m.label }}</option></select><WalletNumberChips :method="detailDepositMethod" v-model="detailDepositWalletId" /></label>
          <label class="field"><span class="lbl">IMEI (اختياري)</span><input v-model="detailImei" dir="ltr" class="input" data-detail-imei /></label>
          <label class="field"><span class="lbl">رمز قفل جديد (اختياري، بموافقة المالك)</span><input v-model="detailNewLock" type="password" autocomplete="off" class="input" data-detail-new-lock /></label>
          <label class="row" style="gap:8px;align-items:center"><input v-model="detailClearLock" type="checkbox" data-detail-clear-lock /><span>امسح رمز القفل</span></label>
        </div>
        <div v-if="detailTarget.status !== 'cancelled' && detailKind === 'hardware'" class="field" data-detail-lines-edit>
          <span class="lbl">القطع المتوقعة</span>
          <div v-for="(line,i) in detailLines" :key="line.id ?? i" class="row" style="gap:6px;flex-wrap:wrap">
            <input v-model="line.partName" class="input" placeholder="اسم القطعة" :data-detail-line-name="i" />
            <input v-if="canSeeCost" v-model="line.priceEgp" type="number" min="0" class="input" placeholder="سعرها" :data-detail-line-price="i" />
            <select v-model="line.supplierId" class="input" :data-detail-line-supplier="i"><option value="">من غير مورد</option><option v-for="sup in suppliers" :key="sup.id" :value="sup.id">{{ sup.name }}</option></select>
            <button type="button" class="btn sm ghost" @click="detailLines.splice(i,1)">شيل</button>
          </div>
          <button type="button" class="btn sm" data-detail-add-line @click="detailLines.push({id:null,partName:'',priceEgp:'0',supplierId:'',supplierName:''})">+ قطعة متوقعة</button>
        </div>
        <div v-if="toMinorFromEgpInput(detailEstPriceEgp) > Math.max((detailTarget as any).originalEstimatedPriceMinor ?? detailTarget.estimatedPriceMinor, (detailTarget as any).approvedPriceMinor ?? 0)" class="card" style="padding:12px" data-detail-approval>
          <label class="row" style="gap:8px"><input v-model="detailCustomerApproved" type="checkbox" data-detail-customer-approved /><span>العميل وافق على السعر الأكبر من المتفق عليه</span></label>
          <select v-model="detailApprovalMethod" class="input" style="margin-top:8px"><option value="whatsapp">الموافقة واتساب</option><option value="call">الموافقة مكالمة</option><option value="in_shop">الموافقة في المحل</option></select>
        </div>
        <div v-if="(detailTarget as any).hasDeviceLock" class="row" style="gap: 8px; align-items: center" data-detail-lock>
          <span class="lbl">رمز القفل:</span>
          <bdi dir="auto">{{ detailLockValue || '••••' }}</bdi>
          <button v-if="!detailLockValue" type="button" class="btn sm ghost" data-detail-lock-reveal @click="revealDetailLock">إظهار</button>
        </div>
        <div v-if="(detailTarget as any).partLines?.length" class="field" data-detail-part-lines>
          <span class="lbl">سطور القطع (متوقعة / مستخدمة)</span>
          <div v-for="line in (detailTarget as any).partLines" :key="line.id" class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap">
            <span><bdi dir="auto">{{ line.partName }}</bdi> · {{ line.state === 'used' ? 'مستخدمة فعلًا' : line.state === 'removed' ? 'اتشالت' : 'متوقعة' }}<template v-if="line.supplierName"> · {{ line.supplierName }}</template></span>
            <span class="row" style="gap: 6px">
              <b v-if="canSeeCost" class="num">{{ egp(line.priceMinor ?? 0) }}</b>
              <button v-if="line.state === 'expected'" type="button" class="btn sm ok" :data-confirm-part-line="line.id" @click="confirmPartLine(line)">اتركبت فعلًا</button>
            </span>
          </div>
        </div>

        <div v-if="detailTarget.status === 'cancelled' && detailTarget.cancelledPartsStatus == null && props.session.role !== 'manager'" class="banner warn" role="status">
          تسوية مصير القطع تحتاج حساب المالك أو المدير. افتح التذكرة بحساب المدير لتظهر الحركات وأزرار التسوية.
        </div>

        <section v-if="props.session.role === 'manager'" class="card" style="display: grid; gap: 10px">
          <h3 class="lbl">قطع المخزون المرتبطة بالتذكرة</h3>
          <p v-if="detailPartIssuesLoading" class="sub muted small" role="status" aria-live="polite">جاري تحميل حركات القطع المرتبطة بالتذكرة...</p>
          <div v-if="detailTarget.status === 'cancelled' && detailPartIssues.some((issue) => !issue.disposition)" class="sub muted small" data-part-disposition-help>
            راجع دليل كل قطعة أولًا. اكتب رقم حركة الصرف أو مرجع الفحص في خانة الدليل، وبعدها اختر مصير القطعة. كل قطعة تُحفظ وحدها.
          </div>
          <button
            v-if="detailReadError && !detailPartIssuesLoading"
            type="button"
            class="btn sm"
            data-retry-repair-part-details
            :disabled="repairPartSubmitting"
            @click="retryRepairPartDetails"
          >إعادة تحميل تفاصيل القطع</button>
          <template v-if="detailTarget.status !== 'cancelled' && detailTarget.status !== 'delivered'">
            <p v-if="detailTarget.partName?.trim() || (detailTarget.partsCostMinor ?? 0) > 0" class="sub muted small" data-legacy-parts-cost-warning>
              توجد تكلفة أو ملاحظة قطع قديمة غير مرتبطة بحركة مخزون. أوقفنا الصرف الجديد لهذه التذكرة حتى يراجع المدير التكلفة القديمة، كي لا تختفي أو تُجمع مرتين.
            </p>
            <p v-else-if="repairPartProductOptions.length === 0" class="sub muted small" data-no-eligible-repair-parts>
              لا توجد قطع كمية مؤهلة للصرف. المنتجات المسجلة برقم IMEI مستبعدة مؤقتًا، وكذلك القطع التي لا يتوفر منها رصيد.
            </p>
            <label class="field">
              <span class="lbl">ابحث عن قطعة كمية من المخزون</span>
              <input
                v-model="repairPartProductQuery"
                type="search"
                class="input"
                role="combobox"
                aria-autocomplete="list"
                aria-controls="repair-part-product-options"
                :aria-expanded="repairPartListOpen"
                :aria-activedescendant="repairPartListOpen && matchingRepairPartProducts[activeRepairPartOption] ? `repair-part-option-${activeRepairPartOption}` : undefined"
                data-repair-part-product-query
                @focus="repairPartListOpen = true"
                @input="selectedRepairPartProduct = null; activeRepairPartOption = 0; repairPartListOpen = true"
                @keydown="handleRepairPartQueryKeydown"
              />
            </label>
            <div v-if="repairPartListOpen && matchingRepairPartProducts.length" id="repair-part-product-options" role="listbox" class="list">
              <button
                v-for="(product, index) in matchingRepairPartProducts"
                :key="product.id"
                :id="`repair-part-option-${index}`"
                type="button"
                role="option"
                :aria-selected="selectedRepairPartProduct?.id === product.id"
                class="list-item"
                @click="chooseRepairPartProduct(product)"
              >{{ product.name }}</button>
            </div>
            <button type="button" class="btn sm" data-issue-repair-part :disabled="repairPartSubmitting || !selectedRepairPartProduct || Boolean(detailTarget.partName?.trim()) || (detailTarget.partsCostMinor ?? 0) > 0" @click="saveRepairPartIssue">
              {{ repairPartSubmitting ? 'جارٍ التسجيل...' : 'صرف وحدة للتذكرة' }}
            </button>
          </template>

          <p v-if="!detailPartIssuesLoading && !detailReadError && !detailPartIssues.length && detailTarget.status === 'cancelled' && detailTarget.cancelledPartsStatus == null" class="sub muted small" data-no-linked-repair-part-issue>لا توجد حركة صرف مخزني مرتبطة بهذه التذكرة. لا يمكن إرجاع قطعة للمخزون من غير حركة موثقة. إذا كنت المدير وتؤكد من السجلات أن القطع استُخدمت ولا توجد مشكلة، يمكنك تسجيل إقرار واضح أدناه. لن ينشئ الإقرار حركة مخزون.</p>
          <div v-if="detailTarget.status === 'cancelled' && detailTarget.cancelledPartsStatus === 'used_acknowledged'" class="banner warn" role="status" data-legacy-parts-acknowledged>
            سُجّل إقرار المدير بأن القطع استُخدمت. بقيت التكلفة المسجلة كما هي: {{ money(detailTarget.partsCostMinor ?? 0) }}. لم تتغير كمية المخزون.
          </div>
          <div v-if="detailTarget.status === 'cancelled' && !detailPartIssuesLoading && !detailReadError && !detailPartIssues.length && detailTarget.cancelledPartsStatus == null && props.session.role === 'manager'" class="card stack" data-legacy-parts-manager-ack>
            <label class="row">
              <input v-model="legacyPartsUsedConfirmed" type="checkbox" data-legacy-parts-used-confirm />
              <span>أقر بصفتي المدير أن القطع المسجلة لهذه التذكرة استُخدمت ولا توجد مشكلة. أفهم أن الإقرار سيُبقي التكلفة المسجلة كما هي ولن يغيّر المخزون.</span>
            </label>
            <p class="sub muted small">التكلفة المسجلة حاليًا: {{ money(detailTarget.partsCostMinor ?? 0) }}. إذا كانت صفرًا فسيظل التقرير على صفر، لأننا لا نضيف تكلفة من غير سجل.</p>
            <button type="button" class="btn primary" data-acknowledge-legacy-repair-parts :disabled="repairPartSubmitting || !legacyPartsUsedConfirmed" @click="acknowledgeLegacyPartsUsed">
              {{ repairPartSubmitting ? 'جارٍ حفظ الإقرار...' : 'تأكيد إقرار المدير' }}
            </button>
          </div>
          <div v-if="detailTarget.status === 'cancelled' && detailTarget.cancelledPartsStatus === 'used' && detailTarget.cancelledPartsCostMinor == null && props.session.role === 'manager'" class="card stack" data-legacy-parts-cost-review>
            <p>التذكرة مسجلة «القطعة استُخدمت» لكن تكلفتها التاريخية غير موجودة. أدخل التكلفة من المستند الأصلي أو مرجع موثوق. لا يُغيّر هذا الإجراء المخزون.</p>
            <label class="field">
              <span class="lbl">التكلفة التاريخية ({{ moneyUnitWord() }})</span>
              <input v-model="historicalPartsCostInput" class="input" inputmode="decimal" data-legacy-parts-cost />
            </label>
            <label class="field">
              <span class="lbl">مرجع مستند التكلفة (مطلوب)</span>
              <input v-model="historicalPartsCostEvidence" class="input" maxlength="1000" data-legacy-parts-cost-evidence placeholder="رقم فاتورة أو سند أو مرجع المستند" />
            </label>
            <button type="button" class="btn primary" data-save-legacy-parts-cost :disabled="repairPartSubmitting || parseMoney(historicalPartsCostInput) == null || !historicalPartsCostEvidence.trim()" @click="saveHistoricalPartsCost">
              {{ repairPartSubmitting ? 'جارٍ حفظ التكلفة...' : 'حفظ التكلفة بموافقة المالك' }}
            </button>
          </div>
          <p v-if="!detailPartIssuesLoading && !detailReadError && !detailPartIssues.length && detailTarget.status !== 'cancelled'" class="sub muted small">لا توجد وحدات مصروفة من المخزون لهذه التذكرة.</p>
          <label v-if="detailTarget.status === 'cancelled' && detailPartIssues.some((issue) => !issue.disposition)" class="field">
            <span class="lbl">الدليل الذي راجعته لهذه التسوية (مطلوب قبل الاختيار)</span>
            <input v-model="repairPartEvidence" type="text" class="input" maxlength="1000" placeholder="مثال: رقم حركة الصرف أو محضر فحص القطعة" data-repair-part-evidence />
          </label>
          <p v-if="detailTarget.status === 'cancelled' && detailPartIssues.some((issue) => !issue.disposition)" class="sub muted small">
            سليمة ورجعت للمحل: أعدها للمخزون. تالفة: سجّل خسارتها. مستهلكة أو مركبة: أبقِ تكلفتها على الصيانة.
          </p>
          <div v-for="issue in detailPartIssues" :key="issue.id" class="list-item" data-repair-part-issue>
            <div class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap">
              <strong>{{ issue.productName }}</strong>
              <span class="muted">حركة الصرف: {{ issue.stockMovementId }}</span>
              <span class="muted">وقت الصرف: {{ fmtLong(new Date(issue.issuedAt)) }}</span>
              <span v-if="canSeeCost">تكلفة الوحدة: {{ money(issue.unitCostMinor) }}</span>
              <span v-if="issue.disposition">{{ repairPartDispositionLabel(issue.disposition) }}</span>
              <span v-else-if="detailTarget.status === 'cancelled'">تسوية مطلوبة</span>
              <span v-else>مصروفة</span>
            </div>
            <p v-if="issue.evidence" class="sub small">الدليل: {{ issue.evidence }}</p>
            <div v-if="detailTarget.status === 'cancelled' && !issue.disposition" class="row" style="gap: 8px; flex-wrap: wrap">
              <button type="button" class="btn sm" :disabled="repairPartSubmitting || !repairPartEvidence.trim()" @click="saveRepairPartDisposition(issue, 'sellable_return')">سليمة، إرجاع للمخزون</button>
              <button type="button" class="btn sm" :disabled="repairPartSubmitting || !repairPartEvidence.trim()" @click="saveRepairPartDisposition(issue, 'damaged')">تالفة، تسجيل خسارة</button>
              <button type="button" class="btn sm" :disabled="repairPartSubmitting || !repairPartEvidence.trim()" @click="saveRepairPartDisposition(issue, 'consumed')">مستهلكة أو مركبة</button>
              <input v-model="merchantRefundEgp[issue.id]" type="text" inputmode="decimal" class="input" style="width: 170px" :placeholder="`رجع من التاجر: ${moneyInputValue(issue.unitCostMinor)}`" aria-label="المبلغ اللي رجع من التاجر" data-merchant-refund />
              <button type="button" class="btn sm" :disabled="repairPartSubmitting || !repairPartEvidence.trim()" @click="saveRepairPartDisposition(issue, 'merchant_return')">رجعت للتاجر، وفلوسها رجعت</button>
            </div>
          </div>
        </section>

        <label v-if="detailTarget.status !== 'cancelled'" class="field">
          <span class="lbl">ملاحظات الفحص</span>
          <input
            v-model="detailNote"
            type="text"
            class="input"
            placeholder="نتيجة الفحص أو القطعة المطلوبة..."
            data-detail-note
          />
        </label>
      </div>

      <template #foot>
        <button
          v-if="detailTarget.status !== 'cancelled'"
          type="button"
          class="btn danger ghost"
          :disabled="detailSubmitting"
          data-detail-cancel-ticket
          @click="detailTarget && askUndo(detailTarget)"
        >
          تراجع عن العملية
        </button>
        <div style="flex: 1"></div>
        <button
          v-if="detailTarget.status !== 'cancelled'"
          type="button"
          class="btn sm"
          @click="
            const tk = detailTarget;
            detailTarget = null;
            if (tk) openDeliverModal(tk);
          "
        >
          سلّم وحصّل...
        </button>
        <button
          v-if="detailTarget.status !== 'cancelled'"
          type="button"
          class="btn primary"
          :disabled="detailSubmitting"
          data-detail-save
          @click="saveDetailChanges"
        >
          حفظ التعديلات
        </button>
      </template>
    </Modal>
  </div>
</template>
