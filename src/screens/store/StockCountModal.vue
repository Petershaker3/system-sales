<script setup lang="ts">
// الجرد (`ADR-034`): one door, scope chosen BEFORE counting starts, a draft
// that survives closing, and approval that refuses when the balance moved
// during counting instead of booking a sale as a false shortage.
//
// Flow: اختار النطاق (الكل/تصنيف/شركة/أصناف محددة بالبحث/IMEI/بالعدد/
// النواقص أولًا) ← عدّ أو امسح ← راجع الفروق بالعدد والقيمة ← سبب ←
// PIN المالك ← اعتماد. Settlement only ever touches the scoped rows.

import { computed, nextTick, onMounted, ref, watch } from 'vue';
import { describeError } from '../../api/errors';
import {
  getPosition,
  listAllProductUnits,
  reconcileStockCount,
} from '../../api/inventory';
import { posCatalog, type PosBrand, type PosCategory } from '../../api/pos';
import { whoami } from '../../api/identity';
import { shortagesOverview } from '../../api/shortages';
import { withOwnerApproval } from '../../shell/approval';
import { isPhoneProduct } from '../../ui/phone-product';
import { fmtDate, fmtTime, money, moneyUnitWord, num, parseMoney, toLatinDigits } from '../../ui/format';
import CameraScanButton from '../../ui/CameraScanButton.vue';
import Icon from '../../ui/Icon.vue';
import CountShell from './CountShell.vue';
import type { ScanReading } from '../../ui/scan';
import { toast } from '../../ui/toast';
import {
  buildReconcilePayload,
  clearRowCountedQty,
  computeStockCountSummary,
  createStockCountRows,
  makeStockCountSessionId,
  markAllRowsMatched,
  parseStockCountDraft,
  resolveScanInput,
  rowsInScope,
  scopeLabel,
  scopeSize,
  searchScopeCandidates,
  serializeStockCountDraft,
  setRowCountedQty,
  sortShortagesFirst,
  stockCountDraftKey,
  STOCK_COUNT_REASONS,
  toggleUnitScanned,
  type StockCountDraft,
  type StockCountFilterTab,
  type StockCountRowState,
  type StockCountScope,
  type StockCountScopeKind,
} from './stock-count';

const props = defineProps<{ inline?: boolean; context?: 'store' | 'phones' }>();
const draftKey = stockCountDraftKey(props.context ?? 'store');
const emit = defineEmits<{
  close: [];
  reconciled: [];
}>();

const phase = ref<'setup' | 'counting'>('setup');
const loading = ref(true);
const busy = ref(false);
const error = ref('');
/** Source data failed to load: counting must not start on an empty fake shelf. */
const loadError = ref('');

/** Every product, for choosing the scope. Never settled directly. */
const allRows = ref<StockCountRowState[]>([]);
const categories = ref<readonly PosCategory[]>([]);
const brands = ref<readonly PosBrand[]>([]);
/** The scoped rows being counted — the only rows approval may touch. */
const rows = ref<StockCountRowState[]>([]);
const scope = ref<StockCountScope>({ kind: 'all' });
const sessionId = ref('');
const startedAt = ref(0);

const activeTab = ref<StockCountFilterTab>('all');
const searchQuery = ref('');
const shortagesFirst = ref(false);

const scanInput = ref('');
const scanEl = ref<HTMLInputElement | null>(null);
const scanFeedback = ref<{
  readonly kind: 'ok' | 'warn' | 'err';
  readonly text: string;
} | null>(null);

const selectedReason = ref<string>('');
const extraNote = ref('');
const surplusCostInputs = ref<Record<string, string>>({});
/** Weighted-average unit cost per differing product, loaded on demand. */
const unitCosts = ref<Record<string, number | null>>({});
const unitCostsTried = new Set<string>();

const draft = ref<StockCountDraft | null>(null);
/** Visible when the draft could not be saved — never silent. */
const draftSaveError = ref('');
/** Cost values are the manager's only; hidden until whoami proves it. */
const canSeeCost = ref(false);
const confirmDiscardDraft = ref(false);
const confirmMarkAll = ref(false);
/** خطوة المراجعة والاعتماد ما تظهرش أثناء العدّ — تفتح بزر «راجع الفرق». */
const showReview = ref(false);
/** زر «مطابق» بيطلب تأكيد الأول: عدّيت فعلًا ولا نسخت الرقم؟ */
const confirmMatchId = ref('');
/** Products the backend named as changed during counting, awaiting recount. */
const changedDuringCount = ref<string[]>([]);

// ---- scope choice (setup) -------------------------------------------------

const scopeKind = ref<StockCountScopeKind>(props.context === 'phones' ? 'phones' : 'all');
const chosenCategoryId = ref<string | null>(null);
const chosenBrandId = ref<string | null>(null);
const selectedSearch = ref('');
const selectedIds = ref<string[]>([]);

const SCOPE_KINDS: readonly { kind: StockCountScopeKind; label: string }[] = [
  { kind: 'all', label: 'الكل' },
  { kind: 'category', label: 'تصنيف' },
  { kind: 'brand', label: 'شركة' },
  { kind: 'selected', label: 'أصناف محددة' },
  { kind: 'imei', label: 'أجهزة IMEI' },
  { kind: 'phones', label: 'الهواتف' },
  { kind: 'items', label: 'بالعدد' },
  { kind: 'shortages', label: 'النواقص أولًا' },
];

/** الكروت متجمعة: هتعدّ إيه، جزء معين، وطريقة وترتيب — مش صف واحد ملخبط. */
const SCOPE_GROUPS: readonly { title: string; options: typeof SCOPE_KINDS }[] = [
  { title: 'هتعدّ إيه', options: SCOPE_KINDS.filter((o) => ['all', 'phones', 'imei'].includes(o.kind)) },
  { title: 'جزء معين من المخزون', options: SCOPE_KINDS.filter((o) => ['category', 'brand', 'selected'].includes(o.kind)) },
  { title: 'طريقة وترتيب', options: SCOPE_KINDS.filter((o) => ['items', 'shortages'].includes(o.kind)) },
];

/** A category plus its sub-categories: picking «موبايلات» counts all of it. */
function categoryTreeIds(categoryId: string): Set<string> {
  const ids = new Set<string>([categoryId]);
  for (const c of categories.value) {
    if (c.parentId === categoryId) ids.add(c.id);
  }
  return ids;
}

const categoryChoices = computed(() =>
  categories.value
    .map((c) => {
      const tree = categoryTreeIds(c.id);
      const items = allRows.value.filter(
        (r) => r.categoryId !== null && tree.has(r.categoryId)
      ).length;
      const parent = categories.value.find((p) => p.id === c.parentId);
      return {
        id: c.id,
        label: parent ? `${parent.name} ← ${c.name}` : c.name,
        items,
        sortOrder: c.sortOrder,
      };
    })
    .filter((c) => c.items > 0)
    .sort((a, b) => a.sortOrder - b.sortOrder)
);

const brandChoices = computed(() =>
  brands.value
    .map((b) => ({
      id: b.id,
      label: b.name,
      items: allRows.value.filter((r) => r.brandId === b.id).length,
      sortOrder: b.sortOrder,
    }))
    .filter((b) => b.items > 0)
    .sort((a, b) => a.sortOrder - b.sortOrder)
);

const selectedCandidates = computed(() =>
  searchScopeCandidates(allRows.value, selectedSearch.value)
);
const selectedRows = computed(() =>
  allRows.value.filter((r) => selectedIds.value.includes(r.productId))
);

function toggleSelected(productId: string): void {
  selectedIds.value = selectedIds.value.includes(productId)
    ? selectedIds.value.filter((id) => id !== productId)
    : [...selectedIds.value, productId];
}

/** The search results themselves become the scope — that is the point. */
function takeSearchResultsAsScope(): void {
  const found = selectedCandidates.value.map((r) => r.productId);
  selectedIds.value = [...new Set([...selectedIds.value, ...found])];
}

const chosenScope = computed<StockCountScope>(() => {
  switch (scopeKind.value) {
    case 'category': {
      const choice = categoryChoices.value.find((c) => c.id === chosenCategoryId.value);
      const tree =
        chosenCategoryId.value === null
          ? new Set<string>()
          : categoryTreeIds(chosenCategoryId.value);
      return {
        kind: 'category',
        categoryId: chosenCategoryId.value,
        categoryLabel: choice?.label ?? '',
        productIds: allRows.value
          .filter((r) => r.categoryId !== null && tree.has(r.categoryId))
          .map((r) => r.productId),
      };
    }
    case 'brand': {
      const choice = brandChoices.value.find((b) => b.id === chosenBrandId.value);
      return {
        kind: 'brand',
        brandId: chosenBrandId.value,
        brandLabel: choice?.label ?? '',
      };
    }
    case 'selected':
      return {
        kind: 'selected',
        productIds: [...selectedIds.value],
        query: selectedSearch.value.trim(),
      };
    default:
      return { kind: scopeKind.value };
  }
});

const chosenSize = computed(() => scopeSize(allRows.value, chosenScope.value));

/** Card subtitle: a real size where the kind alone decides it, else a prompt. */
function scopeCardHint(kind: StockCountScopeKind): string {
  if (kind === 'category') return `${num(categoryChoices.value.length)} تصنيف — اختار واحد`;
  if (kind === 'brand') return `${num(brandChoices.value.length)} شركة — اختار واحدة`;
  if (kind === 'selected') return 'ابحث وعلّم على الأصناف';
  const size = scopeSize(allRows.value, { kind });
  return `${num(size.items)} صنف · ${num(size.pieces)} قطعة`;
}
const canStart = computed(
  () => !loading.value && loadError.value === '' && draft.value === null && chosenSize.value.items > 0
);

function startCount(): void {
  if (!canStart.value) return;
  scope.value = chosenScope.value;
  rows.value = rowsInScope(allRows.value, scope.value);
  sessionId.value = makeStockCountSessionId(Date.now(), Math.random());
  startedAt.value = Date.now();
  selectedReason.value = '';
  extraNote.value = '';
  surplusCostInputs.value = {};
  unitCosts.value = {};
  unitCostsTried.clear();
  changedDuringCount.value = [];
  confirmMarkAll.value = false;
  phase.value = 'counting';
  saveDraft();
  void nextTick(() => scanEl.value?.focus());
}

// ---- draft ----------------------------------------------------------------

function readStoredDraft(): void {
  try {
    draft.value = parseStockCountDraft(window.localStorage.getItem(draftKey));
  } catch {
    draft.value = null;
  }
}

function saveDraft(): void {
  if (phase.value !== 'counting' || sessionId.value === '') return;
  if (loadError.value !== '') {
    // A failed source load must never autosave over a good draft.
    draftSaveError.value = 'المسودة مش بتتحفظ دلوقتي عشان قراءة المخزن فشلت — المسودة القديمة محفوظة زي ما هي.';
    return;
  }
  const value: StockCountDraft = {
    version: 1,
    sessionId: sessionId.value,
    startedAt: startedAt.value,
    scope: scope.value,
    rows: rows.value,
    reason: selectedReason.value,
    note: extraNote.value,
    surplusCostInputs: surplusCostInputs.value,
  };
  try {
    window.localStorage.setItem(draftKey, serializeStockCountDraft(value));
    draft.value = value;
    draftSaveError.value = '';
  } catch {
    draftSaveError.value =
      'معرفناش نحفظ مسودة الجرد على الجهاز — العدّ شغال بس لو قفلت النافذة هيضيع. فضّي مساحة أو كمّل الجرد دلوقتي.';
  }
}

function clearDraft(): void {
  try {
    window.localStorage.removeItem(draftKey);
  } catch {
    // Nothing to clear if storage is unavailable.
  }
  draft.value = null;
  draftSaveError.value = '';
  confirmDiscardDraft.value = false;
}

function resumeDraft(): void {
  const stored = draft.value;
  if (stored === null) return;
  scope.value = stored.scope;
  rows.value = stored.rows.map((row) => ({
    ...row,
    brandId: row.brandId ?? null,
    brandLabel: row.brandLabel ?? '',
    isShortage: row.isShortage ?? false,
    units: row.units.map((u) => ({ ...u })),
  }));
  sessionId.value = stored.sessionId;
  startedAt.value = stored.startedAt;
  selectedReason.value = stored.reason;
  extraNote.value = stored.note;
  surplusCostInputs.value = { ...stored.surplusCostInputs };
  unitCosts.value = {};
  unitCostsTried.clear();
  changedDuringCount.value = [];
  confirmMarkAll.value = false;
  phase.value = 'counting';
  void nextTick(() => scanEl.value?.focus());
}

watch([rows, selectedReason, extraNote, surplusCostInputs], saveDraft, { deep: true });

// ---- loading ---------------------------------------------------------------

async function loadData(): Promise<void> {
  loading.value = true;
  loadError.value = '';
  try {
    // All three sources or none: a failed load must stop the count, never
    // present an empty shelf that approval would book as a total shortage.
    const [catalog, units, shortages] = await Promise.all([
      posCatalog(),
      listAllProductUnits(),
      shortagesOverview(),
    ]);
    categories.value = catalog.categories;
    brands.value = catalog.brands;
    const catNames = new Map<string, string>(catalog.categories.map((c) => [c.id, c.name]));
    const brandNames = new Map<string, string>(catalog.brands.map((b) => [b.id, b.name]));
    const shortageIds = new Set<string>([
      ...shortages.suggestions.map((s) => s.productId),
      ...shortages.items
        .filter((i) => i.resolvedAt === null && i.productId !== null)
        .map((i) => i.productId as string),
    ]);
    allRows.value = createStockCountRows(
      catalog.products.filter((p) => p.disposition !== 'one_off').map((p) => ({
        id: p.id,
        name: p.name,
        categoryId: p.categoryId,
        categoryLabel: (p.categoryId && catNames.get(p.categoryId)) || 'عام',
        brandId: p.brandId,
        brandLabel: (p.brandId && brandNames.get(p.brandId)) || '',
        isShortage: shortageIds.has(p.id),
        barcode: p.barcode,
        // Brand alone does not make a product IMEI-tracked: a branded
        // accessory belongs to the by-count scope, not the IMEI scope.
        isSerialized: isPhoneProduct(p),
        isPhone: isPhoneProduct(p),
        onHand: p.onHand,
        movementCount: p.movementCount,
      })),
      units
    );
  } catch (e) {
    // Keep any previously loaded shelf (a failed refresh mid-count must not
    // blank it); on first load allRows is already empty and setup is blocked.
    loadError.value = describeError(e);
  } finally {
    loading.value = false;
  }
}

onMounted(() => {
  readStoredDraft();
  void loadData();
  void whoami()
    .then((me) => {
      canSeeCost.value = me?.role === 'manager';
    })
    .catch(() => {
      canSeeCost.value = false;
    });
});

// ---- counting --------------------------------------------------------------

const surplusCostsMinor = computed<Record<string, number | null>>(() =>
  Object.fromEntries(
    rows.value.map((row) => [
      row.productId,
      parseMoney(surplusCostInputs.value[row.productId] ?? ''),
    ])
  )
);

const summary = computed(() =>
  computeStockCountSummary(rows.value, unitCosts.value, surplusCostsMinor.value)
);

const filteredRows = computed<readonly StockCountRowState[]>(() => {
  const q = toLatinDigits(searchQuery.value).trim().toLowerCase();
  const visible = rows.value.filter((row) => {
    const missingInRow = row.units.some((u) => !u.scanned);
    const hasDiff = row.countedQty !== row.expectedQty || missingInRow;
    if (activeTab.value === 'discrepancies' && !hasDiff) return false;
    if (activeTab.value === 'matched' && hasDiff) return false;
    if (activeTab.value === 'missing_imeis' && !missingInRow) return false;
    if (!q) return true;
    if (row.name.toLowerCase().includes(q)) return true;
    if (row.barcode && toLatinDigits(row.barcode).toLowerCase().includes(q)) return true;
    if (row.categoryLabel.toLowerCase().includes(q)) return true;
    if (row.brandLabel.toLowerCase().includes(q)) return true;
    return row.units.some(
      (u) => u.imei.includes(q) || (u.imei2 !== null && u.imei2.includes(q))
    );
  });
  return shortagesFirst.value ? sortShortagesFirst(visible) : visible;
});

const reconcileItems = computed(() =>
  buildReconcilePayload(rows.value, surplusCostsMinor.value)
);

/**
 * Value the differences before the PIN: load the weighted-average unit cost
 * only for products that actually differ. A failure leaves the value
 * «unknown» in the summary — never a fake zero.
 */
watch(
  () =>
    rows.value
      .filter(
        (row) =>
          row.countedQty !== row.expectedQty || row.units.some((u) => !u.scanned)
      )
      .map((row) => row.productId)
      .join(','),
  (key) => {
    if (!canSeeCost.value) return;
    for (const productId of key.split(',').filter(Boolean)) {
      if (unitCostsTried.has(productId)) continue;
      unitCostsTried.add(productId);
      void getPosition(productId)
        .then((position) => {
          const avg =
            position.quantity > 0 && position.totalCostMinor !== null
              ? Math.ceil(position.totalCostMinor / position.quantity)
              : null;
          unitCosts.value = { ...unitCosts.value, [productId]: avg };
        })
        .catch(() => {
          unitCosts.value = { ...unitCosts.value, [productId]: null };
        });
    }
  },
  { immediate: true }
);

function handleSurplusCostInput(productId: string, event: Event): void {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) return;
  surplusCostInputs.value = { ...surplusCostInputs.value, [productId]: target.value };
}

/** A camera reading is submitted exactly like a scanner wedge's Enter. */
function onScan(reading: ScanReading): void {
  scanInput.value = reading.digits === '' ? reading.raw : reading.digits;
  handleScanSubmit();
}

function handleScanSubmit(): void {
  const raw = scanInput.value.trim();
  if (!raw) return;
  // Scans resolve against the SCOPED rows only; a known product outside the
  // scope is named as such instead of silently widening the count.
  const res = resolveScanInput(rows.value, raw);
  if (res.kind === 'matched_imei') {
    rows.value = [...res.nextRows];
    scanFeedback.value = {
      kind: 'ok',
      text: `اتمسح الموبايل ✓: ${res.row.name} — IMEI ${res.unit.imei}`,
    };
    scanInput.value = '';
  } else if (res.kind === 'duplicate_imei') {
    scanFeedback.value = {
      kind: 'warn',
      text: `الجهاز ده اتمسح قبل كده في الجرد الحالي: ${res.row.name} (${res.unit.imei})`,
    };
    scanInput.value = '';
  } else if (res.kind === 'matched_barcode') {
    rows.value = [...res.nextRows];
    scanFeedback.value = {
      kind: 'ok',
      text: `اتمسح الصنف ✓: ${res.row.name} — الفعلي دلوقتي ${num(res.row.countedQty)} (في السيستم ${num(res.row.expectedQty)})`,
    };
    scanInput.value = '';
  } else {
    const outside = resolveScanInput(allRows.value, raw);
    if (outside.kind === 'matched_imei' || outside.kind === 'duplicate_imei' || outside.kind === 'matched_barcode') {
      scanFeedback.value = {
        kind: 'warn',
        text: `«${outside.row.name}» موجود في المخزن بس برّه نطاق الجرد الحالي (${scopeLabel(scope.value)}) — ما اتحسبش.`,
      };
      scanInput.value = '';
    } else if (res.kind === 'unknown_imei') {
      scanFeedback.value = {
        kind: 'err',
        text: `الـ IMEI (${res.query}) مش موجود في رصيد المخزن الحالي!`,
      };
    } else {
      scanFeedback.value = {
        kind: 'err',
        text: `ملقيناش صنف أو IMEI بالكود ده (${res.query}).`,
      };
    }
  }
  scanEl.value?.focus();
}

function handleToggleUnit(unitId: string, scanned: boolean): void {
  rows.value = toggleUnitScanned(rows.value, unitId, scanned);
}

function handleQtyChange(productId: string, qty: number): void {
  rows.value = setRowCountedQty(rows.value, productId, qty);
}

/** Blank input = لسه ما اتعدّش (untouched), never zero. Arabic digits count. */
function handleQtyInput(productId: string, event: Event): void {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) return;
  const raw = toLatinDigits(target.value).trim();
  if (raw === '') {
    rows.value = clearRowCountedQty(rows.value, productId);
    return;
  }
  const qty = Number(raw);
  if (Number.isFinite(qty)) handleQtyChange(productId, qty);
}

/** Explicit, with the numbers: how many unscanned/uncounted are assumed matching. */
function handleMatchAll(): void {
  rows.value = markAllRowsMatched(rows.value);
  confirmMarkAll.value = false;
  scanFeedback.value = {
    kind: 'ok',
    text: 'اتعلّم على باقي نطاق الجرد إنه مطابق لرصيد السيستم.',
  };
}

/**
 * After a changed-during-count refusal: reload the shelf, keep every
 * unchanged row's counting, and reset ONLY the changed products to a fresh
 * expectation so they are recounted. The draft is kept throughout.
 */
async function refreshChangedRows(): Promise<void> {
  busy.value = true;
  error.value = '';
  try {
    await loadData();
    if (loadError.value !== '') {
      error.value = `معرفناش نحدّث الرصيد: ${loadError.value} — المسودة محفوظة زي ما هي.`;
      return;
    }
    const fresh = new Map(allRows.value.map((r) => [r.productId, r]));
    const resetNames: string[] = [];
    const next: StockCountRowState[] = [];
    for (const row of rows.value) {
      const current = fresh.get(row.productId);
      if (current === undefined) {
        resetNames.push(row.name);
        continue;
      }
      const missingGone = row.units.some(
        (u) => !u.scanned && !current.units.some((cu) => cu.id === u.id)
      );
      if (
        current.expectedQty !== row.expectedQty ||
        missingGone ||
        (row.movementCount !== undefined &&
          current.movementCount !== undefined &&
          current.movementCount !== row.movementCount)
      ) {
        resetNames.push(row.name);
        next.push(current);
      } else {
        next.push(row);
      }
    }
    rows.value = next;
    changedDuringCount.value = [];
    unitCosts.value = {};
    unitCostsTried.clear();
    scanFeedback.value = {
      kind: 'warn',
      text:
        resetNames.length > 0
          ? `اتحدّث المتوقع، ودي الأصناف اللي محتاجة عدّ من جديد: ${resetNames.join('، ')}. باقي عدّك زي ما هو.`
          : 'اتحدّث المتوقع وباقي عدّك زي ما هو.',
    };
    saveDraft();
  } finally {
    busy.value = false;
  }
}

async function submitReconciliation(): Promise<void> {
  error.value = '';
  if (loadError.value !== '' && phase.value === 'setup') return;
  if (summary.value.conflictItems.length > 0) {
    error.value =
      'فيه تعارض بين العدّ اليدوي وأجهزة IMEI ما اتمسحتش: امسح الأجهزة أو علّمها موجودة، أو صحّح العدّ اليدوي، قبل الاعتماد.';
    return;
  }
  if (summary.value.untouchedRows > 0) {
    error.value = `لسه فيه ${num(summary.value.untouchedRows)} صنف ما اتعدّش — عدّهم أو دوس «سيب اللي ما اتعدّش زي ما هو» صراحة.`;
    return;
  }
  const payload = reconcileItems.value;
  if (payload.length === 0) {
    error.value = 'مفيش أي فروق أو لسه ما اتمسحش عشان تتسجّل تسوية جرد.';
    return;
  }
  const missingSurplusCost = rows.value.find(
    (row) =>
      row.expectedQty === 0 &&
      row.countedQty > 0 &&
      (parseMoney(surplusCostInputs.value[row.productId] ?? '') ?? 0) <= 0
  );
  if (missingSurplusCost) {
    error.value = `اكتب تكلفة موجبة للوحدات الزيادة في صنف ${missingSurplusCost.name}.`;
    return;
  }
  const baseReason = selectedReason.value.trim();
  if (!baseReason) {
    error.value = 'اختار سبب التعديل عشان يتسجل مع حركة المخزون.';
    return;
  }

  busy.value = true;
  try {
    const outcome = await withOwnerApproval(
      () =>
        reconcileStockCount(baseReason, payload, {
          sessionId: sessionId.value,
          note: extraNote.value.trim() || null,
        }),
      `اعتماد تسوية الجرد ${sessionId.value} (${baseReason})`,
      { kind: 'stock_count_reconcile', target: sessionId.value }
    );
    if (outcome.status === 'cancelled') return;
    const res = outcome.value;
    toast(
      `اتسجّلت تسوية الجرد ${res.sessionId ?? sessionId.value}: ${num(res.adjustedProducts)} صنف${
        res.retiredUnits > 0 ? ` · استبعاد ${num(res.retiredUnits)} جهاز لسه ما اتمسحش` : ''
      }`,
      'ok'
    );
    clearDraft();
    emit('reconciled');
    emit('close');
  } catch (e) {
    const code =
      typeof e === 'object' && e !== null && 'code' in e
        ? String((e as { code?: unknown }).code ?? '')
        : '';
    if (code === 'STOCK_COUNT_CHANGED_DURING_COUNT') {
      const detail =
        typeof e === 'object' && e !== null && 'detail' in e
          ? String((e as { detail?: unknown }).detail ?? '')
          : '';
      changedDuringCount.value = detail ? detail.split('، ') : [];
      error.value =
        `الرصيد اتغيّر أثناء الجرد (بيع أو استلام وانت بتعدّ)${detail ? ` في: ${detail}` : ''}. ` +
        'الاعتماد اترفض ومفيش حاجة اتسجّلت، ومسودتك محفوظة. حدّث المتوقع وعدّ الأصناف دي من جديد.';
    } else {
      error.value = describeError(e);
    }
  } finally {
    busy.value = false;
  }
}

/** Fully matching count: finish the session, clear the draft, no PIN. */
const canFinishMatching = computed(
  () =>
    phase.value === 'counting' &&
    reconcileItems.value.length === 0 &&
    summary.value.conflictItems.length === 0 &&
    summary.value.untouchedRows === 0 &&
    summary.value.missingUnits.length === 0
);

function finishMatching(): void {
  if (!canFinishMatching.value) return;
  clearDraft();
  toast(`خلص الجرد ${sessionId.value} — لا توجد فروق، ومفيش تسوية اتسجّلت.`, 'ok');
  emit('close');
}

const draftStartedLabel = computed(() =>
  draft.value === null
    ? ''
    : `${fmtDate(new Date(draft.value.startedAt))} ${fmtTime(new Date(draft.value.startedAt))}`
);
const startedLabel = computed(() =>
  startedAt.value === 0
    ? ''
    : `${fmtDate(new Date(startedAt.value))} ${fmtTime(new Date(startedAt.value))}`
);
</script>

<template>
  <CountShell
    :inline="props.inline"
    title="الجرد"
    sub="نعدّ اللي موجود فعلًا في المحل ونقارنه بالسيستم — ومفيش حاجة بتتعدّل غير بعد مراجعتك واعتمادك"
    @close="emit('close')"
  >
    <ol class="sc-steps" aria-label="خطوات الجرد">
      <li :class="{ on: phase === 'setup' }"><b>١</b> اختار هتعدّ إيه</li>
      <li :class="{ on: phase !== 'setup' && !showReview }"><b>٢</b> عدّ اللي موجود</li>
      <li :class="{ on: phase !== 'setup' && showReview }"><b>٣</b> راجع الفرق</li>
      <li><b>٤</b> اعتمد</li>
    </ol>

    <!-- مسودة محفوظة: كمّلها أو امسحها صراحة، مفيش بداية جديدة فوقها -->
    <div v-if="phase === 'setup' && draft !== null" class="sc-draft-banner" data-sc-draft-banner>
      <div>
        <b>فيه جرد ما كمّلش</b>
        <span class="muted">
          {{ scopeLabel(draft.scope) }} · جلسة <span class="mono" dir="ltr">{{ draft.sessionId }}</span>
          · بدأ {{ draftStartedLabel }} · {{ num(draft.rows.length) }} صنف
        </span>
      </div>
      <span class="sp"></span>
      <template v-if="!confirmDiscardDraft">
        <button type="button" class="btn primary sm" data-sc-draft-resume @click="resumeDraft">
          كمّل الجرد
        </button>
        <button
          type="button"
          class="btn ghost sm"
          data-sc-draft-discard
          @click="confirmDiscardDraft = true"
        >
          امسح المسودة
        </button>
      </template>
      <template v-else>
        <span class="sc-confirm-text">متأكد؟ العدّ المحفوظ هيضيع.</span>
        <button type="button" class="btn sm sc-danger" data-sc-draft-discard-confirm @click="clearDraft">
          أيوه، امسحها
        </button>
        <button type="button" class="btn ghost sm" @click="confirmDiscardDraft = false">
          لا، خليها
        </button>
      </template>
    </div>

    <div v-if="loading" class="sc-empty" data-sc-loading>بنقرا المخزن…</div>

    <!-- فشل تحميل المصدر يوقف الجرد: مفيش رف فاضي وهمي يتحسب عجز كلي -->
    <div v-else-if="loadError !== '' && phase === 'setup'" class="sc-load-error" data-sc-load-error>
      <b>معرفناش نقرا بيانات المخزن، فالجرد ما بدأش.</b>
      <p class="muted">{{ loadError }}</p>
      <p class="muted">مفيش حاجة اتسجّلت. صلّح السبب وجرّب تاني.</p>
      <button type="button" class="btn primary sm" data-sc-load-retry @click="loadData">
        جرّب تاني
      </button>
    </div>

    <!-- اختيار النطاق قبل ما العدّ يبدأ -->
    <div v-else-if="phase === 'setup'" class="sc-setup" data-sc-setup>
      <p class="sc-setup-lead"><b>هتعدّ إيه النهاردة؟</b> <span class="muted">اللي تختاره هنا بس هو اللي هيتعدّ — اللي برّاه مش هيتلمس خالص.</span></p>
      <div v-for="group in SCOPE_GROUPS" :key="group.title" class="sc-scope-group">
        <p class="sc-scope-group-title">{{ group.title }}</p>
        <div class="sc-scope-grid" role="radiogroup" aria-label="نطاق الجرد">
        <button
          v-for="option in group.options"
          :key="option.kind"
          type="button"
          class="sc-scope-card"
          :class="{ on: scopeKind === option.kind }"
          :data-sc-scope-kind="option.kind"
          @click="scopeKind = option.kind"
        >
          <b>{{ option.label }}</b>
          <span class="muted">{{ scopeCardHint(option.kind) }}</span>
        </button>
        </div>
      </div>

      <div v-if="scopeKind === 'category'" class="sc-scope-pick" data-sc-category-pick>
        <label class="field">
          <span class="fl">اختار التصنيف</span>
          <select v-model="chosenCategoryId" data-sc-category-select>
            <option value="">— اختار —</option>
            <option v-for="choice in categoryChoices" :key="choice.id" :value="choice.id">
              {{ choice.label }} ({{ num(choice.items) }})
            </option>
          </select>
        </label>
        <span v-if="categoryChoices.length === 0" class="muted">مفيش تصنيفات فيها أصناف.</span>
      </div>

      <div v-if="scopeKind === 'brand'" class="sc-scope-pick" data-sc-brand-pick>
        <label class="field">
          <span class="fl">اختار الشركة</span>
          <select v-model="chosenBrandId" data-sc-brand-select>
            <option value="">— اختار —</option>
            <option v-for="choice in brandChoices" :key="choice.id" :value="choice.id">
              {{ choice.label }} ({{ num(choice.items) }})
            </option>
          </select>
        </label>
        <span v-if="brandChoices.length === 0" class="muted">مفيش شركات ليها أصناف.</span>
      </div>

      <div v-if="scopeKind === 'selected'" class="sc-scope-pick" data-sc-selected-pick>
        <span class="fl">ابحث وعلّم على الأصناف — البحث هنا بيحدد نطاق الجرد فعلًا</span>
        <div class="sc-scan-row">
          <input
            v-model="selectedSearch"
            type="text"
            class="input"
            placeholder="ابحث بالاسم أو الباركود أو الشركة أو الـ IMEI..."
            data-sc-selected-search
          />
          <button
            type="button"
            class="btn sm"
            :disabled="selectedCandidates.length === 0"
            data-sc-selected-take-search
            @click="takeSearchResultsAsScope"
          >
            خد نتائج البحث كلها ({{ num(selectedCandidates.length) }})
          </button>
        </div>
        <div v-if="selectedSearch.trim() !== ''" class="sc-candidates" data-sc-selected-candidates>
          <div v-if="selectedCandidates.length === 0" class="sc-empty">مفيش أصناف مطابقة للبحث.</div>
          <label
            v-for="row in selectedCandidates.slice(0, 50)"
            :key="row.productId"
            class="sc-candidate"
            :data-sc-candidate="row.productId"
          >
            <input
              type="checkbox"
              :checked="selectedIds.includes(row.productId)"
              @change="toggleSelected(row.productId)"
            />
            <bdi dir="rtl">{{ row.name }}</bdi>
            <span class="muted">({{ row.categoryLabel }}) · في السيستم {{ num(row.expectedQty) }}</span>
          </label>
        </div>
        <div v-if="selectedRows.length > 0" class="sc-chip-row" data-sc-selected-chosen>
          <button
            v-for="row in selectedRows"
            :key="row.productId"
            type="button"
            class="chip on"
            :data-sc-selected-remove="row.productId"
            title="شيل من النطاق"
            @click="toggleSelected(row.productId)"
          >
            <bdi dir="rtl">{{ row.name }}</bdi> ✕
          </button>
        </div>
      </div>

      <p class="sc-scope-size" data-sc-scope-size>
        هتعدّ: <b>{{ scopeLabel(chosenScope) }}</b> —
        <b>{{ num(chosenSize.items) }} صنف</b> ·
        <b>{{ num(chosenSize.pieces) }} قطعة</b>
        <template v-if="chosenSize.imeiUnits > 0">
          · منهم {{ num(chosenSize.imeiUnits) }} جهاز بـ IMEI
        </template>
      </p>
      <p v-if="draft !== null" class="muted">فيه مسودة جرد محفوظة فوق — كمّلها أو امسحها قبل ما تبدأ جرد جديد.</p>
      <p v-else-if="chosenSize.items === 0" class="muted">اختار نطاق فيه أصناف عشان تبدأ.</p>
    </div>

    <div v-else class="intake sc-modal" :class="{ 'sc-counting-only': !showReview }" data-stock-count-modal>
      <!-- Right Column: Scan Input + Filter Tabs + Stock & Missing IMEI List -->
      <div class="sc-col">
        <!-- Scope / session bar: fixed at start, never widened by search -->
        <div class="sc-top-bar">
          <div class="sc-session" data-sc-session>
            <b>{{ scopeLabel(scope) }}</b>
            <span class="muted">
              · جلسة <span class="mono" dir="ltr">{{ sessionId }}</span>
              · بدأ {{ startedLabel }} · المسودة بتتحفظ تلقائيًا
            </span>
          </div>
          <div class="sc-progress" data-sc-progress>
            <span>اتعدّ <b>{{ num(rows.length - summary.untouchedRows) }}</b> من <b>{{ num(rows.length) }}</b> صنف</span>
            <span class="sc-progress-bar"><span :style="{ width: `${rows.length === 0 ? 0 : Math.round(((rows.length - summary.untouchedRows) / rows.length) * 100)}%` }"></span></span>
          </div>
          <label class="sc-toggle">
            <input v-model="shortagesFirst" type="checkbox" data-sc-shortages-first />
            النواقص أولًا
          </label>
          <button
            type="button"
            class="btn sm ghost"
            data-sc-mark-all-matched
            @click="confirmMarkAll = true"
          >
            <Icon name="check" /> سيب اللي ما اتعدّش زي ما هو
          </button>
          <button
            type="button"
            class="btn sm primary"
            data-sc-toggle-review
            @click="showReview = !showReview"
          >
            {{ showReview ? 'ارجع للعدّ' : 'خلصت العدّ — راجع الفرق' }}
          </button>
        </div>

        <div v-if="draftSaveError !== ''" class="sc-confirm sc-changed" role="alert" data-sc-draft-save-error>
          <span><b>تحذير:</b> {{ draftSaveError }}</span>
        </div>

        <div v-if="confirmMarkAll" class="sc-confirm" data-sc-mark-all-confirm>
          <span>
            هيتعلّم <b>{{ num(summary.missingUnits.length) }} جهاز IMEI ما اتمسحش</b>
            و<b>{{ num(summary.untouchedRows) }} صنف ما اتعدّش</b>
            إنهم يفضلوا زي ما هما في السيستم من غير أي تعديل — يعني إنت ما عدّتهمش، ومش هنسجّل عليهم فرق. متأكد؟
          </span>
          <span class="sp"></span>
          <button type="button" class="btn primary sm" data-sc-mark-all-yes @click="handleMatchAll">
            أيوه، سيبهم زي ما هما
          </button>
          <button type="button" class="btn ghost sm" @click="confirmMarkAll = false">إلغاء</button>
        </div>

        <div v-if="changedDuringCount.length > 0" class="sc-confirm sc-changed" data-sc-changed>
          <span>
            الرصيد اتغيّر أثناء الجرد في: <b>{{ changedDuringCount.join('، ') }}</b>.
            حدّث المتوقع وعدّ الأصناف دي من جديد — باقي عدّك محفوظ.
          </span>
          <span class="sp"></span>
          <button
            type="button"
            class="btn primary sm"
            :disabled="busy"
            data-sc-refresh-changed
            @click="refreshChangedRows"
          >
            حدّث المتوقع وعدّ من جديد
          </button>
        </div>

        <!-- Barcode / IMEI Scan Input -->
        <div class="sc-scan-box">
          <label class="fl" for="sc-scan-input">
            امسح باركود الصنف أو الـ IMEI (15 رقم أو آخر 4 أرقام) واضغط Enter
          </label>
          <div class="sc-scan-row">
            <input
              id="sc-scan-input"
              ref="scanEl"
              v-model="scanInput"
              type="text"
              class="input"
              :class="{ mono: scanInput !== '' }"
              :dir="scanInput ? 'ltr' : 'rtl'"
              placeholder="امسح بالاسكانر أو اكتب الباركود / الـ IMEI..."
              data-sc-scan-input
              @keydown.enter.prevent="handleScanSubmit"
            />
            <CameraScanButton :compact="true" data-sc-scan-camera @scan="onScan" />
            <button
              type="button"
              class="btn primary"
              data-sc-scan-submit
              @click="handleScanSubmit"
            >
              <Icon name="scan-line" /> سجل المسح
            </button>
          </div>
          <div
            v-if="scanFeedback"
            class="sc-feedback"
            :class="`sc-fb-${scanFeedback.kind}`"
            data-sc-scan-feedback
          >
            <bdi dir="rtl">{{ scanFeedback.text }}</bdi>
          </div>
        </div>

        <!-- Filter Tabs & Search (view filter only — never the scope) -->
        <div class="sc-filter-row">
          <div class="seg">
            <button
              type="button"
              :class="{ on: activeTab === 'all' }"
              data-sc-tab="all"
              @click="activeTab = 'all'"
            >
              الكل ({{ num(rows.length) }})
            </button>
            <button
              type="button"
              :class="{ on: activeTab === 'missing_imeis' }"
              data-sc-tab="missing_imeis"
              @click="activeTab = 'missing_imeis'"
            >
              لسه ما اتمسحش ({{ num(summary.missingUnits.length) }})
            </button>
            <button
              type="button"
              :class="{ on: activeTab === 'discrepancies' }"
              data-sc-tab="discrepancies"
              @click="activeTab = 'discrepancies'"
            >
              فروق وعجز ({{ num(summary.discrepancyProducts) }})
            </button>
            <button
              type="button"
              :class="{ on: activeTab === 'matched' }"
              data-sc-tab="matched"
              @click="activeTab = 'matched'"
            >
              مطابق ({{ num(summary.matchedProducts) }})
            </button>
          </div>
          <input
            v-model="searchQuery"
            type="text"
            class="input sm sc-search"
            placeholder="فلتر عرض بالاسم أو الباركود..."
            title="ده فلتر عرض بس، مش بيغيّر نطاق الجرد"
            data-sc-search
          />
        </div>

        <!-- Dedicated Missing IMEIs View -->
        <div
          v-if="activeTab === 'missing_imeis'"
          class="sc-list"
          data-sc-missing-list
        >
          <div v-if="summary.missingUnits.length === 0" class="sc-empty ok">
            كل أجهزة الـ IMEI في نطاق الجرد اتمسحت وموجودة على الرف ✓
          </div>
          <div
            v-for="u in summary.missingUnits"
            :key="u.id"
            class="sc-missing-card"
            :data-sc-missing-unit="u.id"
          >
            <div class="sc-missing-info">
              <div class="sc-row-title">
                <span class="tag err">لسه ما اتمسحش</span>
                <b><bdi dir="rtl">{{ u.productName }}</bdi></b>
                <span v-if="u.conditionGrade" class="tag info">فئة {{ u.conditionGrade }}</span>
                <span v-if="u.batteryHealthPct" class="tag">بطارية {{ num(u.batteryHealthPct) }}%</span>
                <span v-if="u.color" class="tag">{{ u.color }}</span>
              </div>
              <div class="sc-missing-meta">
                <span class="mono" dir="ltr">IMEI: {{ u.imei }}</span>
                <span v-if="canSeeCost && u.unitCostMinor > 0" class="muted">
                  · التكلفة: {{ money(u.unitCostMinor) }}
                </span>
              </div>
            </div>
            <button
              type="button"
              class="btn sm"
              :data-sc-mark-unit-present="u.id"
              @click="handleToggleUnit(u.id, true)"
            >
              <Icon name="check" /> موجود على الرف ✓
            </button>
          </div>
        </div>

        <!-- Product Rows View -->
        <div v-else class="sc-list" data-sc-rows-list>
          <div class="sc-row-head sc-table-head" aria-hidden="true">
            <span>الصنف</span><span>العدد المسجل</span><span>اللي لقيته</span><span>الفرق</span>
          </div>
          <div v-if="filteredRows.length === 0" class="sc-empty">
            مفيش أصناف مطابقة للفلتر الحالي.
          </div>
          <div
            v-for="row in filteredRows"
            :key="row.productId"
            class="sc-row-card"
            :class="{
              'has-diff': row.countedQty !== row.expectedQty || row.units.some((u) => !u.scanned),
            }"
            :data-sc-row="row.productId"
          >
            <div class="sc-row-head">
              <div class="sc-row-info">
                <div class="sc-row-title">
                  <b><bdi dir="rtl">{{ row.name }}</bdi></b>
                  <span class="muted">({{ row.categoryLabel }})</span>
                  <span v-if="row.isShortage" class="tag warn">من النواقص</span>
                  <span v-if="!row.touched" class="tag warn" :data-sc-row-untouched="row.productId">
                    لسه ما اتعدّش
                  </span>
                  <span
                    v-else-if="row.countedQty === row.expectedQty && !row.units.some((u) => !u.scanned)"
                    class="tag ok"
                  >
                    مطابق ✓
                  </span>
                </div>
                <div class="sc-row-sub">
                  <span v-if="row.barcode" class="mono muted" dir="ltr">· {{ row.barcode }}</span>
                </div>
              </div>

              <b class="sc-cell-num">{{ num(row.expectedQty) }}</b>
              <div class="sc-qty-ctrl">
                <button
                  type="button"
                  class="btn sm ghost"
                  :disabled="row.countedQty <= 0"
                  @click="handleQtyChange(row.productId, row.countedQty - 1)"
                >
                  −
                </button>
                <input
                  type="text"
                  inputmode="numeric"
                  class="input sm mono sc-qty-in"
                  :value="row.touched ? row.countedQty : ''"
                  :placeholder="String(row.expectedQty)"
                  :aria-label="`العدد الفعلي لصنف ${row.name} — فاضي يعني لسه ما اتعدّش، وصفر يعني مفيش`"
                  :data-sc-qty-input="row.productId"
                  @change="handleQtyInput(row.productId, $event)"
                />
                <button
                  type="button"
                  class="btn sm ghost"
                  @click="handleQtyChange(row.productId, row.countedQty + 1)"
                >
                  +
                </button>
                <button
                  v-if="row.countedQty !== row.expectedQty || row.units.some((u) => !u.scanned)"
                  type="button"
                  class="btn sm"
                  :data-sc-row-match="row.productId"
                  @click="confirmMatchId === row.productId ? (handleQtyChange(row.productId, row.expectedQty), confirmMatchId = '') : confirmMatchId = row.productId"
                >
                  {{ confirmMatchId === row.productId ? 'متأكد؟ عدّيت فعلًا' : 'مطابق' }}
                </button>
              </div>
              <span class="sc-cell-diff">
                <span v-if="!row.touched" class="muted">—</span>
                <span v-else-if="row.countedQty === row.expectedQty" :class="showReview ? 'tag ok' : 'muted'">{{ showReview ? 'مطابق ✓' : '٠' }}</span>
                <span v-else-if="row.countedQty < row.expectedQty" :class="showReview ? 'tag err' : 'muted'" :data-sc-row-diff="row.productId">{{ showReview ? `عجز ${num(row.expectedQty - row.countedQty)}` : `−${num(row.expectedQty - row.countedQty)}` }}</span>
                <span v-else :class="showReview ? 'tag warn' : 'muted'" :data-sc-row-diff="row.productId">{{ showReview ? `زيادة +${num(row.countedQty - row.expectedQty)}` : `+${num(row.countedQty - row.expectedQty)}` }}</span>
              </span>
            </div>

            <label
              v-if="row.expectedQty === 0 && row.countedQty > 0"
              class="sc-surplus-cost"
              :for="`sc-surplus-cost-${row.productId}`"
            >
              <span>تكلفة الوحدة الزيادة، {{ moneyUnitWord() }}</span>
              <input
                :id="`sc-surplus-cost-${row.productId}`"
                type="text"
                inputmode="decimal"
                class="input sm mono"
                :value="surplusCostInputs[row.productId] ?? ''"
                :aria-label="`تكلفة وحدة الزيادة لصنف ${row.name} بـ${moneyUnitWord()}`"
                :data-sc-surplus-cost="row.productId"
                @input="handleSurplusCostInput(row.productId, $event)"
              />
            </label>

            <!-- Registered IMEI units inside this product row -->
            <div v-if="row.units.length > 0" class="sc-unit-chips">
              <button
                v-for="u in row.units"
                :key="u.id"
                type="button"
                class="sc-unit-chip"
                :class="u.scanned ? 'scanned' : 'missing'"
                :data-sc-unit-chip="u.id"
                @click="handleToggleUnit(u.id, !u.scanned)"
              >
                <span class="chip-status">{{ u.scanned ? '✓ موجود' : 'لسه ما اتمسحش' }}</span>
                <span class="mono" dir="ltr">{{ u.imei }}</span>
                <span v-if="u.conditionGrade" class="chip-grade">فئة {{ u.conditionGrade }}</span>
                <span v-if="u.color" class="chip-color">{{ u.color }}</span>
              </button>
            </div>
          </div>
        </div>
      </div>

      <!-- Left Column: difference summary before the PIN + reason -->
      <div v-if="showReview" class="sc-col">
        <div class="sc-kpi-grid">
          <div class="sc-kpi-card" data-sc-kpi-scanned-units>
            <span class="muted">أجهزة IMEI الممسوحة</span>
            <b>{{ num(summary.scannedUnits) }} / {{ num(summary.totalUnits) }}</b>
          </div>
          <div
            class="sc-kpi-card"
            :class="summary.missingUnits.length > 0 ? 'err' : 'ok'"
            data-sc-kpi-missing-units
          >
            <span class="muted">أجهزة لسه ما اتمسحتش</span>
            <b>{{ num(summary.missingUnits.length) }} جهاز</b>
          </div>
          <div
            class="sc-kpi-card"
            :class="{ err: summary.shortageQtyTotal > 0 }"
            data-sc-kpi-shortage
          >
            <span class="muted">إجمالي العجز</span>
            <b>
              {{ num(summary.shortageQtyTotal) }} قطعة
              <span v-if="canSeeCost && summary.shortageQtyTotal > 0" class="sc-kpi-value" data-sc-shortage-value>
                · {{ money(summary.shortageValueMinor) }}{{ summary.valueIncomplete ? ' +؟' : '' }}
              </span>
            </b>
          </div>
          <div
            class="sc-kpi-card"
            :class="{ warn: summary.surplusQtyTotal > 0 }"
            data-sc-kpi-surplus
          >
            <span class="muted">إجمالي الزيادة</span>
            <b>
              {{ num(summary.surplusQtyTotal) }} قطعة
              <span v-if="canSeeCost && summary.surplusQtyTotal > 0" class="sc-kpi-value" data-sc-surplus-value>
                · {{ money(summary.surplusValueMinor) }}{{ summary.valueIncomplete ? ' +؟' : '' }}
              </span>
            </b>
          </div>
        </div>

        <!-- Difference summary before the owner PIN -->
        <div class="sc-summary-box" data-sc-difference-summary>
          <div class="sc-summary-head">
            <b>مراجعة الفرق قبل أي تعديل</b>
            <span v-if="canSeeCost && summary.valueIncomplete" class="tag warn">فيه قيمة لسه مش معروفة</span>
          </div>
          <ul v-if="summary.conflictItems.length > 0" class="sc-diff-ul" data-sc-conflict-items>
            <li v-for="line in summary.conflictItems" :key="`conflict-${line.productId}`">
              <span class="tag err">تعارض عدّ</span>
              <bdi dir="rtl">{{ line.name }}</bdi>
              <span class="muted">
                · عدّيت يدوي {{ num(line.countedQty) }} وفيه {{ num(line.missingUnits) }} جهاز IMEI
                ما اتمسحش، فأقصى عدد ممكن {{ num(line.maxConsistentQty) }}.
                امسح الأجهزة أو علّمها موجودة أو صحّح العدّ — الاعتماد واقف لحد ما يتحل.
              </span>
            </li>
          </ul>
          <p v-if="summary.shortageQtyTotal === 0 && summary.surplusQtyTotal === 0 && summary.conflictItems.length === 0" class="muted">
            مفيش فروق لحد دلوقتي — اللي اتعدّ مطابق للسيستم.
          </p>
          <ul v-if="summary.shortageItems.length > 0" class="sc-diff-ul" data-sc-shortage-items>
            <li v-for="line in summary.shortageItems" :key="`short-${line.productId}`">
              <span class="tag err">عجز {{ num(line.qty) }}</span>
              <bdi dir="rtl">{{ line.name }}</bdi>
              <span v-if="canSeeCost" class="muted">
                · {{ line.valueMinor === null ? 'القيمة مش معروفة' : money(line.valueMinor) }}
              </span>
            </li>
          </ul>
          <ul v-if="summary.surplusItems.length > 0" class="sc-diff-ul" data-sc-surplus-items>
            <li v-for="line in summary.surplusItems" :key="`surplus-${line.productId}`">
              <span class="tag warn">زيادة +{{ num(line.qty) }}</span>
              <bdi dir="rtl">{{ line.name }}</bdi>
              <span v-if="canSeeCost" class="muted">
                · {{ line.valueMinor === null ? 'القيمة مش معروفة' : money(line.valueMinor) }}
              </span>
            </li>
          </ul>
          <small v-if="canSeeCost" class="muted">
            العجز بيتحسب بتكلفة الجهاز الفعلية لأجهزة الـ IMEI وبالمتوسط المرجح لباقي الأصناف،
            والزيادة بالمتوسط المرجح (أو التكلفة اللي كتبتها لو الصنف كان صفر).
          </small>
          <small v-else class="muted">قيم الفروق بالجنيه للمدير بس.</small>
        </div>

        <!-- Missing IMEI Alert Box -->
        <div
          class="sc-summary-box"
          :class="summary.missingUnits.length > 0 ? 'has-missing' : 'all-ok'"
          data-sc-missing-summary
        >
          <div class="sc-summary-head">
            <b>
              {{
                summary.missingUnits.length > 0
                  ? `تنبيه: فيه ${num(summary.missingUnits.length)} جهاز بالـ IMEI متسجّل في السيستم وماتمسحش`
                  : 'ممتاز: كل أجهزة الـ IMEI في نطاق الجرد موجودة ومطابقة'
              }}
            </b>
            <span v-if="canSeeCost && summary.missingUnitsCostMinor > 0" class="tag err">
              تكلفة الناقص: {{ money(summary.missingUnitsCostMinor) }}
            </span>
          </div>
          <ul v-if="summary.missingUnits.length > 0" class="sc-missing-ul">
            <li v-for="u in summary.missingUnits.slice(0, 6)" :key="u.id">
              <bdi dir="rtl">{{ u.productName }}</bdi> —
              <span class="mono" dir="ltr">IMEI {{ u.imei }}</span>
              <span v-if="u.conditionGrade"> (فئة {{ u.conditionGrade }})</span>
              <span v-if="canSeeCost && u.unitCostMinor > 0" class="muted">· {{ money(u.unitCostMinor) }}</span>
            </li>
            <li v-if="summary.missingUnits.length > 6" class="muted">
              و{{ num(summary.missingUnits.length - 6) }} جهاز تاني في تبويب «لسه ما اتمسحش».
            </li>
          </ul>
          <small class="muted">
            لو الجهاز موجود على الرف امسح الـ IMEI بتاعه أو دوس «موجود على الرف ✓»، ولو مفقود فعلاً اعتمد التسوية عشان يتشال من الرصيد المتاح للبيع بـ PIN المالك.
          </small>
        </div>

        <!-- Reconciliation Reason & Note -->
        <div class="sc-reason-box">
          <label class="fl">سبب الفرق (لازم، مع تأكيدك برقمك السري)</label>
          <p class="hint" data-sc-ledger-help>
            كل فرق يتسجل كحركة زيادة أو نقص مربوطة بجلسة الجرد
            <span class="mono" dir="ltr">{{ sessionId }}</span>،
            وبيتحفظ عليها السبب والملاحظة واسم المعتمد ووقتها.
          </p>
          <div class="sc-reason-chips">
            <button
              v-for="r in STOCK_COUNT_REASONS"
              :key="r"
              type="button"
              class="chip"
              :class="{ on: selectedReason === r }"
              :data-sc-reason-chip="r"
              @click="selectedReason = r"
            >
              {{ r }}
            </button>
          </div>
          <div class="f" style="margin-top: 8px">
            <label class="fl" for="sc-note">ملاحظة إضافية (اختياري)</label>
            <input
              id="sc-note"
              v-model="extraNote"
              type="text"
              class="input"
              maxlength="240"
              placeholder="مثال: جرد رف الموبايلات المستعملة والاسكرينات..."
              data-sc-note
            />
            <small class="muted">{{ extraNote.length }}/240</small>
          </div>
        </div>

        <p v-if="error" class="err-msg" role="alert">{{ error }}</p>
      </div>
    </div>

    <template #foot>
      <template v-if="phase === 'setup'">
        <span class="muted">
          <template v-if="!loading && loadError === ''">
            النطاق: <b>{{ num(chosenSize.items) }} صنف</b> · <b>{{ num(chosenSize.pieces) }} قطعة</b>
          </template>
        </span>
        <span class="sp"></span>
        <button type="button" class="btn ghost" @click="emit('close')">
          إغلاق <kbd>Esc</kbd>
        </button>
        <button
          type="button"
          class="btn primary"
          data-sc-start
          :disabled="!canStart"
          @click="startCount"
        >
          <Icon name="scan-line" /> ابدأ الجرد
        </button>
      </template>
      <template v-else>
        <span class="muted">
          الأصناف اللي فيها فرق: <b>{{ num(reconcileItems.length) }}</b> صنف
          <template v-if="summary.untouchedRows > 0">
            · لسه ما اتعدّش: <b>{{ num(summary.untouchedRows) }}</b>
          </template>
          · إغلاق الجرد بيحفظ المسودة
        </span>
        <span class="sp"></span>
        <button type="button" class="btn ghost" @click="emit('close')">
          إغلاق <kbd>Esc</kbd>
        </button>
        <button
          v-if="canFinishMatching"
          type="button"
          class="btn primary"
          data-sc-finish-matching
          :disabled="busy"
          @click="finishMatching"
        >
          <Icon name="check" /> إنهاء الجرد — لا توجد فروق
        </button>
        <button
          v-else
          type="button"
          class="btn primary"
          data-sc-submit
          :disabled="
            busy ||
            reconcileItems.length === 0 ||
            selectedReason === '' ||
            summary.conflictItems.length > 0 ||
            summary.untouchedRows > 0
          "
          @click="submitReconciliation"
        >
          <Icon name="check" /> اعتمد تسوية الجرد ({{ num(reconcileItems.length) }})
        </button>
      </template>
    </template>
  </CountShell>
</template>

<style scoped>
.sc-col {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
}
.sc-top-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.sc-scan-box {
  padding: 10px 12px;
  background: var(--surface-2);
  border: 1px solid var(--line);
  border-radius: var(--r);
}
.sc-scan-row {
  display: flex;
  gap: 8px;
}
.sc-scan-row .input {
  flex: 1;
}
.sc-feedback {
  margin-top: 6px;
  padding: 6px 10px;
  border-radius: var(--r);
  font-size: 12.5px;
  font-weight: 600;
}
.sc-fb-ok {
  background: var(--ok-soft);
  color: var(--ok);
}
.sc-fb-warn {
  background: var(--warn-soft);
  color: var(--warn);
}
.sc-fb-err {
  background: var(--err-soft);
  color: var(--err);
}
.sc-filter-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.sc-search {
  max-width: 190px;
}
.sc-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: 300px;
  overflow-y: auto;
  padding: 4px;
  border: 1px solid var(--line);
  border-radius: var(--r);
  background: var(--surface-2);
}
.sc-empty {
  padding: 22px 12px;
  text-align: center;
  color: var(--muted);
  font-size: 13px;
}
.sc-empty.ok {
  color: var(--ok);
  font-weight: 600;
}
.sc-row-card,
.sc-missing-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 10px;
  background: var(--surface);
  border: 1px solid var(--line);
  border-radius: var(--r);
}
.sc-missing-card {
  flex-direction: row;
  align-items: center;
  justify-content: space-between;
  border-color: var(--err);
}
.sc-row-card.has-diff {
  border-color: var(--brand);
}
.sc-row-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.sc-row-title {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  font-size: 13px;
}
.sc-row-sub,
.sc-missing-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  margin-top: 2px;
}
.sc-qty-ctrl {
  display: flex;
  align-items: center;
  gap: 4px;
}
.sc-surplus-cost {
  display: grid;
  grid-template-columns: 1fr minmax(96px, 132px);
  align-items: center;
  gap: 8px;
  color: var(--muted);
  font-size: 12px;
}
.sc-qty-in::placeholder {
  color: var(--muted);
  font-style: italic;
  opacity: 0.65;
}
.sc-qty-in {
  width: 56px;
  text-align: center;
  padding: 3px 4px;
}
.sc-unit-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  padding-top: 4px;
  border-top: 1px dashed var(--line);
}
.sc-unit-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 8px;
  border-radius: 6px;
  font-size: 11.5px;
  cursor: pointer;
  border: 1px solid var(--line);
  background: var(--surface-2);
}
.sc-unit-chip.scanned {
  border-color: var(--ok);
  background: var(--ok-soft);
  color: var(--ok);
}
.sc-unit-chip.missing {
  border-color: var(--err);
  background: var(--err-soft);
  color: var(--err);
}
.chip-status {
  font-weight: 700;
}
.sc-kpi-grid {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 8px;
}
.sc-kpi-card {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 8px 10px;
  background: var(--surface-2);
  border: 1px solid var(--line);
  border-radius: var(--r);
}
.sc-kpi-card b {
  font-size: 15px;
}
.sc-kpi-card.err {
  border-color: var(--err);
}
.sc-kpi-card.ok {
  border-color: var(--ok);
}
.sc-summary-box {
  padding: 10px 12px;
  border-radius: var(--r);
  border: 1px solid var(--line);
  background: var(--surface-2);
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.sc-summary-box.has-missing {
  border-color: var(--err);
}
.sc-summary-box.all-ok {
  border-color: var(--ok);
}
.sc-summary-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 13px;
}
.sc-missing-ul {
  margin: 0;
  padding-inline-start: 18px;
  font-size: 12px;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.sc-reason-box {
  padding: 10px 12px;
  border: 1px solid var(--line);
  border-radius: var(--r);
  background: var(--surface-2);
}
.sc-reason-box .f {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.sc-reason-box .f .input {
  width: 100%;
}
.sc-reason-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.sp {
  flex: 1;
}

.sc-draft-banner,
.sc-confirm {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding: 10px 12px;
  margin-bottom: 10px;
  border: 1px solid var(--brand);
  border-radius: var(--r);
  background: var(--surface-2);
  font-size: 13px;
}
.sc-confirm.sc-changed {
  border-color: var(--err);
}
.sc-danger {
  border-color: var(--err);
  color: var(--err);
}
.sc-load-error {
  padding: 18px 14px;
  border: 1px solid var(--err);
  border-radius: var(--r);
  background: var(--surface-2);
  display: flex;
  flex-direction: column;
  gap: 6px;
  align-items: flex-start;
}
.sc-setup {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.sc-setup-lead {
  margin: 0;
  font-size: 14px;
}
.sc-scope-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(140px, 1fr));
  gap: 8px;
}
.sc-scope-card {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 2px;
  padding: 10px 12px;
  border: 1px solid var(--line);
  border-radius: var(--r);
  background: var(--surface-2);
  cursor: pointer;
  font-size: 13px;
  text-align: start;
}
.sc-scope-card.on {
  border-color: var(--brand);
  background: var(--surface);
  box-shadow: inset 0 0 0 1px var(--brand);
}
.sc-scope-pick {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.sc-chip-row {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.sc-candidates {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 220px;
  overflow-y: auto;
  padding: 6px;
  border: 1px solid var(--line);
  border-radius: var(--r);
  background: var(--surface-2);
}
.sc-candidate {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 8px;
  border-radius: 6px;
  background: var(--surface);
  font-size: 13px;
  cursor: pointer;
}
.sc-scope-size {
  margin: 0;
  padding: 10px 12px;
  border: 1px solid var(--line);
  border-radius: var(--r);
  background: var(--surface-2);
  font-size: 13.5px;
}
.sc-session {
  font-size: 13px;
}
.sc-toggle {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12.5px;
  cursor: pointer;
}
.sc-kpi-value {
  font-size: 12.5px;
}
.sc-diff-ul {
  margin: 0;
  padding: 0;
  list-style: none;
  font-size: 12.5px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 150px;
  overflow-y: auto;
}

.sc-steps { display: flex; gap: 8px; list-style: none; margin: 0 0 14px; padding: 0; flex-wrap: wrap; }
.sc-steps li { display: inline-flex; align-items: center; gap: 7px; padding: 7px 14px; border: 1px solid var(--border); border-radius: 999px; color: var(--text-2, var(--text)); font-weight: 600; }
.sc-steps li b { display: inline-grid; place-items: center; width: 22px; height: 22px; border-radius: 50%; background: var(--surface); border: 1px solid var(--border); }
.sc-steps li.on { background: var(--accent); border-color: var(--accent); color: var(--on-accent); }
.sc-steps li.on b { background: transparent; border-color: currentColor; }
.sc-progress { display: flex; align-items: center; gap: 10px; }
.sc-progress-bar { width: 160px; height: 8px; border-radius: 999px; background: var(--border); overflow: hidden; }
.sc-progress-bar > span { display: block; height: 100%; background: var(--accent); border-radius: 999px; }

.sc-counting-only { grid-template-columns: 1fr !important; }

.sc-row-head { display: grid; grid-template-columns: 1fr 110px 240px 120px; align-items: center; gap: 12px; }
.sc-table-head { padding: 8px 12px; font-weight: 700; color: var(--text-2, var(--text)); border-bottom: 2px solid var(--border-strong, var(--border)); }
.sc-cell-num { text-align: center; font-size: 1.05rem; }
.sc-cell-diff { text-align: center; }
.sc-qty-ctrl { justify-content: center; }

.sc-scope-group { margin-bottom: 10px; }
.sc-scope-group-title { margin: 0 0 6px; font-weight: 700; color: var(--text-2, var(--text)); }
</style>
