<script setup lang="ts">
// «الهواتف» — the shop's handsets as their own section (owner request, 2026-10-23).
//
// The screen is two shelves, not a list with a filter: **جديد** and **مستعمل**.
// The owner was clear — «المستعمل ميتخلطش بالجديد، كل حاجة لوحدها» — so the two
// never share a table, a total, or a heading. A used handset is one that carries a
// condition (or a battery health); everything else is new.
//
// There are no tabs. A tab makes the owner choose between «الأجهزة» and
// «الموديلات» to answer one question about one shelf, so each shelf answers both
// at once: the model row carries the count and the money, and the handsets sit
// under it with their IMEI, colour and cost.
//
// The count switch («بالعدد» ⇄ «بالفلوس») changes how the shelf is read, never
// what it holds: both readings come from the same two built lists.
//
// The phone settings are not a tab either: three buttons at the foot open the
// settings tab that owns each rule.

import { computed, onMounted, ref, watch } from 'vue';

import { describeError } from '../../api/errors';
import { listAllProductUnits, listReceipts, listStockTotals, type ProductUnit, type ReceiptRow } from '../../api/inventory';
import { readAppearance } from '../../api/appearance';
import { whoami, type Session } from '../../api/identity';
import { posCatalog, type PosCatalog, type PosProduct } from '../../api/pos';
import { money, num, pcsText } from '../../ui/format';
import { hiddenCount, LIST_PAGE, windowOf } from '../../ui/list-window';
import ImeiCheckModal from '../store/ImeiCheckModal.vue';
import NewUsedPhoneModal from '../store/NewUsedPhoneModal.vue';
import type { RegisteredUsedPhone } from '../../api/brands';
import { toast } from '../../ui/toast';
import { holdPendingTradeIn, pendingTradeIn } from '../pos/pendingTradeIn';
import { imeiLabel, isPlaceholderImei } from '../pos/imei';
import ImeiEditModal from './ImeiEditModal.vue';
import UnitEditModal from './UnitEditModal.vue';
import StockCountModal from '../store/StockCountModal.vue';
import ReceivingWizard from '../store/ReceivingWizard.vue';
import CatalogPanel from '../../components/CatalogPanel.vue';
import Icon from '../../ui/Icon.vue';
import Modal from '../../ui/Modal.vue';
import {
  buildPhoneModels,
  buildShelfCards,
  canSeePhoneCost,
  cardsTotals,
  companyCounts,
  daysInStock,
  isCardExpanded,
  isImeiQuery,
  isPhoneProduct,
  isUsedUnit,
  kindCounts,
  latestMerchantByProduct,
  phoneCardKey,
  phoneKindOf,
  phoneKindWord,
  searchShelfCard,
  shelfAgeDays,
  sortShelfCards,
  warrantyText,
  PHONE_SORT_LABELS,
  type PhoneExpansion,
  type PhoneHandset,
  type PhoneSort,
} from './phones';

/**
 * The session, when the shell passes it. Cost figures are the owner's only;
 * without a prop the screen asks Rust who is operating (`whoami`) rather than
 * guessing — and hides cost until it knows.
 */
const props = defineProps<{ session?: Session }>();
const fallbackRole = ref<string | null>(null);
const canSeeCost = computed(() => canSeePhoneCost(props.session?.role ?? fallbackRole.value));

/**
 * زراير الهواتف (طلب صاحب المحل، 2026-11-05):
 *
 * «خدمات» و«صيانة وسوفت وير» بقوا في قسم البيع — الجهاز اللي بيتصلح واقف على
 * الكاشير، والتذكرة بتتفتح من غير ما تسيب الفاتورة. اللي فضل هنا حاجتين بتخص
 * الجهاز نفسه: **فحص الآيمي**، و**استبدال مستعمل**.
 *
 * الاستبدال هنا لأن الجهاز المستعمل بيستقر على رف «مستعمل» في الشاشة دي، لكن
 * قيمته بتتخصم من فاتورة البيع. فالشاشة بتستلم الجهاز وتسيب «رصيد استبدال
 * مستني» (`pendingTradeIn`)، وبعدها بتودّي الكاشير على البيع عشان يكمّل البيعة
 * والرصيد نازل منها — نفس السطر `#pos-tradein-row` اللي كان بيظهرلما الزرار كان
 * هناك.
 */
const imeiCheckOpen = ref(false);
const tradeInOpen = ref(false);
const stockCountOpen = ref(false);

const loadState = ref<'loading' | 'ready' | 'error'>('loading');
const loadError = ref('');
const query = ref('');

const products = ref<readonly PosProduct[]>([]);
const brands = ref<PosCatalog['brands']>([]);
const categories = ref<PosCatalog['categories']>([]);
const units = ref<readonly ProductUnit[]>([]);
/** Last merchant per model, from the receiving log; absent means unnamed. */
const merchants = ref<ReadonlyMap<string, string>>(new Map());
const receipts = ref<readonly ReceiptRow[]>([]);
/** Authoritative shelf cost per model (`stock_levels.total_cost_minor`). */
const totalCostByProduct = ref<ReadonlyMap<string, number | null>>(new Map());
const warrantyMonths = ref<{ new?: string | undefined; used?: string | undefined }>({});
const now = Date.now();

async function load(): Promise<void> {
  try {
    const [catalog, all] = await Promise.all([posCatalog(), listAllProductUnits()]);
    products.value = catalog.products;
    brands.value = catalog.brands;
    categories.value = catalog.categories;
    units.value = all;
    loadState.value = 'ready';
    // Merchant, warranty and (without a prop) the operator's role are
    // decoration on top of the shelves: if one read is refused, the shelf
    // still stands and that fact is simply not shown.
    const [receiptRows, appearance, me] = await Promise.allSettled([
      listReceipts(500),
      readAppearance(),
      props.session ? Promise.resolve(null) : whoami(),
    ]);
    if (receiptRows.status === 'fulfilled') { merchants.value = latestMerchantByProduct(receiptRows.value); receipts.value = receiptRows.value; }
    if (appearance.status === 'fulfilled') {
      warrantyMonths.value = { new: appearance.value.warrantyNew, used: appearance.value.warrantyUsed };
    }
    if (me.status === 'fulfilled') fallbackRole.value = me.value?.role ?? null;
    if (canSeeCost.value) {
      try {
        const totals = await listStockTotals();
        totalCostByProduct.value = new Map(totals.map((t) => [t.productId, t.totalCostMinor]));
      } catch {
        // Fall back to the registered-handset sum rather than blanking cost.
        totalCostByProduct.value = new Map();
      }
    }
  } catch (err) {
    loadError.value = describeError(err);
    loadState.value = 'error';
  }
}

onMounted(load);

/** The handset whose stand-in number is being replaced by the real one. */
const editingImei = ref<PhoneHandset | null>(null);
const editingUnit = ref<ProductUnit | null>(null);
const editingModelId = ref<string | null>(null);
const editingModelNonce = ref(0);

function openImeiEdit(handset: PhoneHandset): void {
  editingImei.value = handset;
}

async function onImeiSaved(): Promise<void> {
  editingImei.value = null;
  await load();
}

function openUnitEdit(unitId: string): void {
  editingUnit.value = units.value.find((unit) => unit.id === unitId) ?? null;
}

async function onUnitSaved(): Promise<void> {
  editingUnit.value = null;
  await load();
}

const productById = computed(() => new Map(products.value.map((p) => [p.id, p])));
const brandById = computed(() => new Map(brands.value.map((b) => [b.id, b])));

/** Only handsets: a screen protector is stock, not a phone. */
const phoneProducts = computed(() => products.value.filter(isPhoneProduct));

const models = computed(() =>
  buildPhoneModels(
    phoneProducts.value.map((p) => ({
      id: p.id,
      name: p.name,
      salePriceMinor: p.salePriceMinor,
      disposition: p.disposition,
      categoryId: p.categoryId,
      status: 'active',
      onHand: p.onHand,
      totalCostMinor: totalCostByProduct.value.get(p.id) ?? null,
      tracking: p.tracking ?? 'none',
      deviceType: p.deviceType ?? null,
      brand: p.brandId ? (brandById.value.get(p.brandId)?.name ?? '') : '',
    })),
    units.value,
  ),
);

/** Every handset, with the model and company beside it. */
const handsets = computed<PhoneHandset[]>(() =>
  units.value.map((unit) => {
    const product = productById.value.get(unit.productId);
    const brand = product?.brandId ? brandById.value.get(product.brandId) : undefined;
    return {
      id: unit.id,
      productId: unit.productId,
      name: product?.name ?? 'صنف مش في الكتالوج',
      brand: brand?.name ?? '',
      imei: unit.imei,
      imei2: unit.imei2,
      color: unit.color ?? '',
      sellerName: unit.sellerName ?? null,
      used: isUsedUnit(unit),
      costMinor: unit.unitCostMinor ?? 0,
      salePriceMinor: product?.salePriceMinor ?? null,
      createdAt: unit.createdAt,
      conditionGrade: unit.conditionGrade ?? null,
      batteryHealthPct: unit.batteryHealthPct ?? null,
    };
  }),
);

/** The two shelves, each built from its own kind only. */
const newCards = computed(() => buildShelfCards(models.value, handsets.value, 'new'));
const usedCards = computed(() => buildShelfCards(models.value, handsets.value, 'used'));

const newTotals = computed(() => cardsTotals(newCards.value));
const usedTotals = computed(() => cardsTotals(usedCards.value));

/** The count switch. Same shelf, read the other way. */
const countMode = ref<'number' | 'money'>('number');

/**
 * Reading a shelf by company and by kind (owner, 2026-11-02): «تصنيف باسم
 * الشركة وتصنيف ب زراير او سمارت». Both narrow the same two shelves — they never
 * mix جديد with مستعمل.
 */
const conditionFilter = ref<'new' | 'used'>('new');
const brandFilter = ref<string>('all');
const typeFilter = ref<'all' | 'touch' | 'keypad'>('all');
const categoryFilter = ref<string>('all');
const sortMode = ref<PhoneSort>('default');
const sortOptions = computed(
  () =>
    (Object.entries(PHONE_SORT_LABELS) as [PhoneSort, string][]).filter(
      ([value]) => value !== 'value' || canSeeCost.value,
    ),
);
watch(canSeeCost, (allowed) => {
  if (!allowed && sortMode.value === 'value') sortMode.value = 'default';
});

/** IMEI lines are collapsed under «باقي التفاصيل» until asked (or searched). */
const expansion = ref<PhoneExpansion>({ opened: new Set(), searchClosed: new Set() });
watch(query, () => {
  expansion.value = { opened: expansion.value.opened, searchClosed: new Set() };
});
const companyOpen = ref<Record<'new' | 'used', boolean>>({ new: false, used: false });

/** Every company on both shelves, with how many models it has — the chips. */
const companyChips = computed(() => {
  const counts = new Map<string, number>();
  for (const card of [...newCards.value, ...usedCards.value]) {
    if (!card.brand) continue;
    counts.set(card.brand, (counts.get(card.brand) ?? 0) + 1);
  }
  return [...counts.entries()]
    .map(([name, models]) => ({ name, models }))
    .sort((a, b) => b.models - a.models || a.name.localeCompare(b.name, 'ar'));
});

const kindTotals = computed(() => kindCounts([...newCards.value, ...usedCards.value]));

/** Categories actually holding phones — a filter only when there is a choice. */
const categoryChips = computed(() => {
  const byId = new Map(categories.value.map((c) => [c.id, c.name]));
  const counts = new Map<string, number>();
  for (const card of [...newCards.value, ...usedCards.value]) {
    if (card.categoryId) counts.set(card.categoryId, (counts.get(card.categoryId) ?? 0) + 1);
  }
  return [...counts.entries()]
    .map(([id, models]) => ({ id, name: byId.get(id) ?? id, models }))
    .sort((a, b) => b.models - a.models || a.name.localeCompare(b.name, 'ar'));
});
const categoryName = (id: string | null): string =>
  id ? (categories.value.find((c) => c.id === id)?.name ?? '') : '';

function matchesFilters(card: {
  brand: string;
  deviceType: 'touch' | 'keypad' | null;
  categoryId: string | null;
}): boolean {
  if (brandFilter.value !== 'all' && card.brand !== brandFilter.value) return false;
  if (typeFilter.value !== 'all' && phoneKindOf(card.deviceType) !== typeFilter.value) return false;
  if (categoryFilter.value !== 'all' && card.categoryId !== categoryFilter.value) return false;
  return true;
}

/**
 * Rendered cards per shelf, capped like the sales list; search and filters
 * still run over every card, and «اعرض … كمان» widens the window.
 */
const shelfLimits = ref<Record<'new' | 'used', number>>({ new: LIST_PAGE, used: LIST_PAGE });
watch([query, conditionFilter, brandFilter, typeFilter, categoryFilter, sortMode], () => {
  shelfLimits.value = { new: LIST_PAGE, used: LIST_PAGE };
});

const shelves = computed(() =>
  (
    [
      { kind: 'new', label: 'جديد', icon: 'sparkles', cards: newCards.value, totals: newTotals.value },
      { kind: 'used', label: 'مستعمل', icon: 'recycle', cards: usedCards.value, totals: usedTotals.value },
    ] as const
  )
    .filter((shelf) => shelf.kind === conditionFilter.value)
    .map((shelf) => {
    const allCards = sortShelfCards(
      shelf.cards.filter(matchesFilters).flatMap((card) => {
        const view = searchShelfCard(card, query.value);
        if (view === null) return [];
        const key = phoneCardKey(shelf.kind, card.productId);
        return [
          {
            ...card,
            // One model can hold thousands of handsets; the expanded rows
            // are capped too. IMEI search narrows before this, so a searched
            // device is never the one cut off.
            handsets: windowOf(view.handsets, LIST_PAGE),
            handsetsHidden: hiddenCount(view.handsets.length, Math.min(view.handsets.length, LIST_PAGE)),
            view,
            key,
            expanded: isCardExpanded(key, expansion.value, view.autoExpand),
            merchant: merchants.value.get(card.productId) ?? '',
            purchases: receipts.value.filter((r) => r.productId === card.productId).slice(0, 10),
            categoryName: categoryName(card.categoryId),
            age: shelfAgeDays(card, now),
          },
        ];
      }),
      sortMode.value,
    );
    return {
      ...shelf,
      companies: companyCounts(shelf.cards),
      warranty: warrantyText(shelf.kind === 'new' ? warrantyMonths.value.new : warrantyMonths.value.used),
      totalCards: allCards.length,
      allKeys: allCards.map((c) => c.key),
      cards: windowOf(allCards, shelfLimits.value[shelf.kind]),
    };
  }),
);

/** «باقي التفاصيل» opens a popup card, not rows under the model (owner, 2027-01-01). */
const detailKey = ref<string | null>(null);
const detail = computed(() => {
  if (detailKey.value === null) return null;
  for (const shelf of shelves.value) {
    const card = shelf.cards.find((c) => `${shelf.kind}:${c.productId}` === detailKey.value);
    if (card) return { shelf, card };
  }
  return null;
});
const valueKind = ref<'new' | 'used' | null>(null);
const valueStats = computed(() => {
  if (valueKind.value === null) return null;
  const cards = valueKind.value === 'new' ? newCards.value : usedCards.value;
  const totals = valueKind.value === 'new' ? newTotals.value : usedTotals.value;
  const other = valueKind.value === 'new' ? usedTotals.value : newTotals.value;
  const byType = (t: 'touch' | 'keypad') => {
    const mine = cards.filter((c) => phoneKindOf(c.deviceType) === t);
    return {
      units: mine.reduce((n, c) => n + c.count, 0),
      models: mine.length,
      costMinor: mine.reduce((n, c) => n + c.costMinor, 0),
      saleMinor: mine.some((c) => c.saleMinor === null) ? null : mine.reduce((n, c) => n + (c.saleMinor ?? 0), 0),
    };
  };
  const allUnits = totals.units + other.units;
  return {
    label: valueKind.value === 'new' ? 'جديد' : 'مستعمل',
    totals,
    sharePct: allUnits === 0 ? 0 : Math.round((totals.units / allUnits) * 100),
    gainMinor: totals.saleMinor === null ? null : totals.saleMinor - totals.costMinor,
    touch: byType('touch'),
    keypad: byType('keypad'),
    companies: companyCounts(cards),
  };
});
const addingImei = ref<{ productId: string; name: string; avgCostMinor: number } | null>(null);


/** A handset's subtitle on the used shelf: grade and battery, when they exist. */
const dayFmt = new Intl.DateTimeFormat('ar-EG', { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
function boughtDay(ms: number): string {
  return ms > 0 ? dayFmt.format(new Date(ms)) : 'مش متسجل';
}

function conditionText(handset: PhoneHandset): string {
  const bits: string[] = [];
  if (handset.conditionGrade) bits.push(`فئة ${handset.conditionGrade}`);
  if (handset.batteryHealthPct !== null && handset.batteryHealthPct !== undefined) {
    bits.push(`بطارية ${num(handset.batteryHealthPct)}%`);
  }
  return bits.join(' · ');
}

/** Phone settings live in الإعدادات; this screen sends the owner there. */
function openSettingsTab(id: 'catalog' | 'receipt' | 'look'): void {
  window.dispatchEvent(new CustomEvent('mshop:open-settings', { detail: { tab: id } }));
}

/**
 * الاستبدال اتسجّل: الجهاز بقى على الرف، وقيمته بقت «رصيد مستني» على فاتورة
 * البيع. الشاشة بتقرا الأرفف من جديد وبتودّي الكاشير على البيع يكمل البيعة —
 * من غير ما يكتب حاجة تاني عن الجهاز القديم.
 */
function onTradeInSaved(registered: RegisteredUsedPhone): void {
  tradeInOpen.value = false;
  holdPendingTradeIn({
    unitId: registered.unitId,
    productName: registered.product.name,
    imei: registered.imei,
    conditionGrade: registered.conditionGrade,
    creditMinor: registered.costMinor,
  });
  const price = money(registered.costMinor);
  toast(
    `اتسجّل «${registered.product.name}» في المستعمل بـ ${price} — الرصيد مستني على فاتورة البيع`,
    'ok',
    4500
  );
  void load();
  window.dispatchEvent(new CustomEvent('mshop:open-pos'));
}

/**
 * «+ مخزون» on a model: the delivery form is in «المخزن», and this row is the one
 * place that knows which model is short. The store opens on it (`0035`).
 */
const receivingProduct = ref<string | null>(null);
const receivingNonce = ref(0);
function receiveMore(productId: string): void {
  receivingProduct.value = productId;
  receivingNonce.value += 1;
}
</script>

<template>
  <div class="page phones-page" data-phones-screen>
    <!-- اللي بيخص الجهاز نفسه هنا: استلام المستعمل، وفحص الآيمي -->
    <div class="phone-actions" data-phone-actions>
      <button
        type="button"
        class="btn sm primary"
        data-phone-act="tradein"
        title="استلام جهاز مستعمل من عميل وقيمته تتخصم من فاتورة البيع"
        @click="tradeInOpen = true"
      >
        <Icon name="recycle" /> استبدال مستعمل
      </button>
      <button type="button" class="btn sm" data-phone-act="imei" @click="imeiCheckOpen = true">
        <Icon name="search" /> فحص الآيمي (IMEI Check)
      </button>
      <button
        type="button"
        class="btn sm"
        data-phone-act="stock-count"
        title="افتح أدوات الجرد هنا في نفس شاشة الهواتف"
        :aria-expanded="stockCountOpen"
        @click="stockCountOpen = !stockCountOpen"
      >
        <Icon name="scan-line" /> الجرد
      </button>
    </div>

    <!-- الجرد هنا في نفس الشاشة: تدوس «الجرد» تظهر أدواته فوق الأجهزة،
         من غير ما تروح قسم أو نافذة تانية (طلب المالك 2026-12-31). -->
    <StockCountModal v-if="stockCountOpen" inline context="phones"
      @close="stockCountOpen = false"
      @reconciled="() => void load()"
    />

    <!-- A credit that is already waiting for an invoice: the cashier must see it
         before taking a second handset in, because the waiting one is only kept
         until the next invoice picks it up. -->
    <p v-if="pendingTradeIn !== null" class="tradein-waiting" data-phone-tradein-waiting>
      <Icon name="info" />
      <span>
        رصيد استبدال {{ money(pendingTradeIn.creditMinor) }} —
        <bdi dir="rtl">{{ pendingTradeIn.productName }}</bdi>
        مستني على فاتورة البيع.
      </span>
    </p>

    <!-- كل الفلاتر مربعات قوائم في سطر البحث نفسه (طلب المالك 2026-12-31):
         العدد/الفلوس، الشركة، النوع، التصنيف، الفرز — تدوس يظهر الاختيار،
         وتحت السطر تأكيد بإيه الشغال وعدد الموديلات اللي وصلت له. -->
    <div class="phone-bar" data-phone-filters>
      <label class="phone-search">
        <Icon name="search" />
        <input
          v-model="query"
          type="search"
          autocomplete="off"
          data-phone-search
          placeholder="ابحث بالموديل أو الـIMEI أو اللون…"
        />
      </label>
      <label class="filter-box">
        <span>العرض</span>
        <select v-model="countMode" data-phone-count-mode aria-label="العرض بالعدد أو بالفلوس">
          <option value="number">بالعدد</option>
          <option value="money">بالفلوس</option>
        </select>
      </label>
      <label class="filter-box">
        <span>الشركة</span>
        <select v-model="brandFilter" data-brand-filter-select aria-label="فلترة حسب الشركة">
          <option value="all">الكل</option>
          <option v-for="company in companyChips" :key="`bf-${company.name}`" :value="company.name">
            {{ company.name }} ({{ num(company.models) }})
          </option>
        </select>
      </label>
      <label class="filter-box">
        <span>النوع</span>
        <select v-model="typeFilter" data-kind-filter-select aria-label="فلترة حسب النوع">
          <option value="all">الكل</option>
          <option value="touch">سمارت ({{ num(kindTotals.touch) }})</option>
          <option value="keypad">زراير ({{ num(kindTotals.keypad) }})</option>
        </select>
      </label>
      <label v-if="categoryChips.length > 1" class="filter-box">
        <span>التصنيف</span>
        <select v-model="categoryFilter" data-category-filter-select aria-label="فلترة حسب التصنيف">
          <option value="all">الكل</option>
          <option v-for="cat in categoryChips" :key="`cf-${cat.id}`" :value="cat.id">
            {{ cat.name }} ({{ num(cat.models) }})
          </option>
        </select>
      </label>
      <label class="filter-box">
        <span>الفرز</span>
        <select v-model="sortMode" data-phone-sort-select aria-label="فرز الهواتف">
          <option v-for="[value, label] in sortOptions" :key="`sort-${value}`" :value="value">
            {{ label }}
          </option>
        </select>
      </label>
    </div>

    <div v-if="loadState === 'error'" class="note warn">
      <Icon name="triangle-alert" /><span>{{ loadError }}</span>
    </div>

    <!-- جديد ومستعمل تبويبات فوق الرف: المختار خلفيته نفس خلفية الأجهزة تحته -->
    <div class="shelf-tabs" role="tablist" aria-label="جديد أو مستعمل">
      <button type="button" role="tab" class="shelf-tab" :class="{ active: conditionFilter === 'new' }"
        :aria-selected="conditionFilter === 'new'" data-shelf-tab="new" @click="conditionFilter = 'new'">
        <Icon name="sparkles" /> جديد <b class="num">{{ pcsText(newTotals.units) }}</b>
      </button>
      <button type="button" role="tab" class="shelf-tab" :class="{ active: conditionFilter === 'used' }"
        :aria-selected="conditionFilter === 'used'" data-shelf-tab="used" @click="conditionFilter = 'used'">
        <Icon name="recycle" /> مستعمل <b class="num">{{ pcsText(usedTotals.units) }}</b>
      </button>
    </div>

    <!-- two shelves: never one table with the used phones mixed in ---------- -->
    <section
      v-for="shelf in shelves"
      :key="shelf.kind"
      class="shelf"
      :class="`shelf-${shelf.kind}`"
      :data-phone-shelf="shelf.kind"
    >
      <header class="shelf-h">
        <div class="shelf-name">
          <button type="button" class="btn ghost sm" :data-shelf-value="shelf.kind"
            @click="valueKind = shelf.kind">
            <Icon name="banknote" :size="12" /> قيمة الرف
          </button>
        </div>
        <div class="shelf-tools">
          <span class="muted">{{ num(shelf.totals.models) }} موديل · مرتبة: {{ PHONE_SORT_LABELS[sortMode] }}</span>
        </div>
      </header>

      <p v-if="shelf.totals.unregistered > 0" class="note" :data-phone-unregistered="shelf.kind">
        <Icon name="info" />
        <span>
          منهم {{ num(shelf.totals.unregistered) }} من غير رقم IMEI —
          البيع شغال بالعدد، وتسجيل الرقم للمراجعة بس.
        </span>
      </p>

      <table v-if="shelf.cards.length > 0" class="t sv-t phone-table">
        <thead>
          <tr>
            <th>الموديل / الجهاز</th>
            <th class="ta-n">العدد</th>
            <th v-if="canSeeCost" class="ta-n">متوسط التكلفة</th>
            <th v-if="countMode === 'money' && canSeeCost" class="ta-n">قيمة الشراء</th>
            <th class="ta-n">سعر البيع</th>
            <th v-if="countMode === 'money'" class="ta-n">قيمة البيع المتوقعة</th>
            <th class="ta-n">أقدم جهاز في الرف</th>
            <th class="ta-n"></th>
          </tr>
        </thead>
        <tbody>
          <template v-for="card in shelf.cards" :key="card.productId">
            <!-- the model row: always visible, everything else under the toggle -->
            <tr class="model-row" :data-phone-model="card.productId">
              <td>
                <b>{{ card.name }}</b>
                <span class="model-meta">
                  <span v-if="card.brand" class="brand">{{ card.brand }}</span>
                  <span class="kind-tag" :data-phone-kind="phoneKindOf(card.deviceType)">
                    {{ phoneKindWord(card.deviceType) }}
                  </span>
                  <span v-if="card.categoryName" class="brand">{{ card.categoryName }}</span>
                  <span v-if="card.merchant" class="brand">آخر تاجر: {{ card.merchant }}</span>
                  <span v-if="shelf.warranty" class="brand">{{ shelf.warranty }}</span>
                  <span v-if="card.view.narrowed" class="search-pill" :data-phone-search-count="card.productId">
                    {{ num(card.view.matched) }} من {{ num(card.view.total) }} بالبحث
                  </span>
                </span>
              </td>
              <td class="ta-n num">
                <b>{{ num(card.count) }}</b>
                <span class="count-sub">منهم {{ num(card.registered) }} برقم</span>
              </td>
              <td v-if="canSeeCost" class="ta-n num">
                {{ card.avgCostMinor === 0 ? '—' : money(card.avgCostMinor) }}
              </td>
              <td v-if="countMode === 'money' && canSeeCost" class="ta-n num">
                {{ card.registered === 0 ? '—' : money(card.costMinor) }}
              </td>
              <td class="ta-n num">
                {{ card.salePriceMinor === null ? 'من غير سعر' : money(card.salePriceMinor) }}
              </td>
              <td v-if="countMode === 'money'" class="ta-n num">
                {{ card.saleMinor === null ? '—' : money(card.saleMinor) }}
              </td>
              <td class="ta-n num">
                {{ card.age === null ? '—' : `${num(card.age.oldestDays)} يوم` }}
              </td>
              <td class="ta-n model-actions">
                <button
                  type="button"
                  class="btn ghost sm"
                  :data-phone-receive="card.productId"
                  title="استلام كمية جديدة من الموديل ده"
                  @click="receiveMore(card.productId)"
                >
                  <Icon name="plus" :size="12" /> مخزون
                </button>
                <button
                  type="button"
                  class="btn ghost sm"
                  :data-phone-model-edit="card.productId"
                  title="عدّل العدد وسعر الجملة وسعر البيع والتاجر"
                  @click="editingModelId = card.productId; editingModelNonce += 1"
                >
                  <Icon name="pencil" :size="12" /> تعديل الموديل
                </button>
                <button
                  type="button"
                  class="btn ghost sm"
                  :data-phone-details="card.productId"
                  @click="detailKey = `${shelf.kind}:${card.productId}`"
                >
                  باقي التفاصيل
                </button>
              </td>
            </tr>

          </template>
        </tbody>
      </table>

      <button
        v-if="shelf.totalCards > shelf.cards.length"
        type="button"
        class="btn ghost sv-more"
        :data-phone-shelf-more="shelf.kind"
        @click="shelfLimits[shelf.kind] += LIST_PAGE"
      >
        اعرض {{ num(Math.min(LIST_PAGE, hiddenCount(shelf.totalCards, shelf.cards.length))) }} موديل كمان (فاضل {{ num(hiddenCount(shelf.totalCards, shelf.cards.length)) }})
      </button>

      <p v-if="shelf.cards.length === 0" class="note">
        <Icon name="info" />
        <span v-if="query">
          مفيش {{ shelf.label }} بالبحث ده — جرّب اسم الموديل أو آخر أرقام الـIMEI.
        </span>
        <span v-else>
          مفيش أجهزة {{ shelf.label }} في الرف دلوقتي.
        </span>
      </p>

      <!-- the same shelf by company: collapsed, it repeats the filter totals -->
      <button
        v-if="shelf.companies.length > 0"
        type="button"
        class="btn ghost sm company-toggle"
        :data-company-toggle="shelf.kind"
        :aria-expanded="companyOpen[shelf.kind]"
        @click="companyOpen[shelf.kind] = !companyOpen[shelf.kind]"
      >
        حسب الشركة {{ companyOpen[shelf.kind] ? '▴' : '▾' }}
      </button>
      <div v-if="shelf.companies.length > 0 && companyOpen[shelf.kind]" class="by-company">
        <div
          v-for="c in shelf.companies"
          :key="c.name"
          class="company-row"
          :data-company-row="`${shelf.kind}:${c.name}`"
        >
          <span class="c-name">{{ c.name }}</span>
          <b class="num">
            {{ countMode === 'number' || !canSeeCost ? pcsText(c.units) : money(c.costMinor) }}
          </b>
          <span class="c-share">
            {{ countMode === 'number' ? `${num(c.sharePct)}% من الرف` : (c.saleMinor === null ? 'من غير سعر' : `بيع ${money(c.saleMinor)}`) }}
          </span>
        </div>
      </div>
    </section>


    <Modal v-if="valueStats !== null" :title="`قيمة رف ${valueStats.label}`" size="wide"
      @close="valueKind = null">
      <div class="detail-figures value-figures">
        <span><small>الأجهزة</small><b class="num">{{ pcsText(valueStats.totals.units) }}</b></span>
        <span><small>الموديلات</small><b class="num">{{ num(valueStats.totals.models) }}</b></span>
        <span><small>نسبته من كل الهواتف</small><b class="num">{{ num(valueStats.sharePct) }}%</b></span>
        <span v-if="valueStats.totals.unregistered > 0"><small>بالعدد من غير IMEI</small><b class="num">{{ pcsText(valueStats.totals.unregistered) }}</b></span>
        <span v-if="canSeeCost"><small>قيمة الشراء</small><b class="num">{{ money(valueStats.totals.costMinor) }}</b></span>
        <span><small>قيمة البيع المتوقعة</small><b class="num">{{ valueStats.totals.saleMinor === null ? 'فيه موديل من غير سعر' : money(valueStats.totals.saleMinor) }}</b></span>
        <span v-if="canSeeCost && valueStats.gainMinor !== null"><small>المكسب المتوقع</small><b class="num">{{ money(valueStats.gainMinor) }}</b></span>
      </div>

      <h4 class="detail-title">سمارت وزراير</h4>
      <table class="detail-table">
        <thead><tr><th>النوع</th><th>الأجهزة</th><th>النسبة</th><th>الموديلات</th>
          <th v-if="canSeeCost">قيمة الشراء</th><th>قيمة البيع</th><th></th></tr></thead>
        <tbody>
          <tr v-for="row in [{ label: 'سمارت', v: valueStats.touch }, { label: 'زراير', v: valueStats.keypad }]" :key="row.label">
            <td>{{ row.label }}</td>
            <td class="num">{{ pcsText(row.v.units) }}</td>
            <td class="num">{{ num(valueStats.totals.units === 0 ? 0 : Math.round((row.v.units / valueStats.totals.units) * 100)) }}%</td>
            <td class="num">{{ num(row.v.models) }}</td>
            <td v-if="canSeeCost" class="num">{{ money(row.v.costMinor) }}</td>
            <td class="num">{{ row.v.saleMinor === null ? 'فيه موديل من غير سعر' : money(row.v.saleMinor) }}</td>
            <td class="bar-cell"><span class="bar"><i :style="{ width: `${valueStats.totals.units === 0 ? 0 : (row.v.units / valueStats.totals.units) * 100}%` }"></i></span></td>
          </tr>
        </tbody>
      </table>

      <h4 class="detail-title">حسب الشركة</h4>
      <table class="detail-table">
        <thead><tr><th>الشركة</th><th>الأجهزة</th><th>النسبة</th>
          <th v-if="canSeeCost">قيمة الشراء</th><th>قيمة البيع</th><th></th></tr></thead>
        <tbody>
          <tr v-for="c in valueStats.companies" :key="c.name">
            <td>{{ c.name }}</td>
            <td class="num">{{ pcsText(c.units) }}</td>
            <td class="num">{{ num(c.sharePct) }}%</td>
            <td v-if="canSeeCost" class="num">{{ money(c.costMinor) }}</td>
            <td class="num">{{ c.saleMinor === null ? 'فيه موديل من غير سعر' : money(c.saleMinor) }}</td>
            <td class="bar-cell"><span class="bar"><i :style="{ width: `${c.sharePct}%` }"></i></span></td>
          </tr>
        </tbody>
      </table>
    </Modal>

    <Modal v-if="detail !== null" :title="detail.card.name" :sub="detail.shelf.label" size="wide"
      @close="detailKey = null">
<div class="detail-card" :data-phone-detail-card="detail.card.productId">
                  <div class="detail-head">
                    <div>
                      <b class="detail-name">{{ detail.card.name }}</b>
                      <span class="detail-sub">
                        {{ detail.shelf.label }}<template v-if="detail.card.brand"> · {{ detail.card.brand }}</template>
                        · {{ phoneKindWord(detail.card.deviceType) }}
                        <template v-if="detail.card.categoryName"> · {{ detail.card.categoryName }}</template>
                        <template v-if="detail.shelf.warranty"> · {{ detail.shelf.warranty }}</template>
                      </span>
                    </div>
                    <div class="detail-figures">
                      <span><small>العدد</small><b class="num">{{ num(detail.card.count) }}</b></span>
                      <span><small>برقم IMEI</small><b class="num">{{ num(detail.card.registered) }}</b></span>
                      <span v-if="detail.card.unregistered > 0"><small>بالعدد</small><b class="num">{{ num(detail.card.unregistered) }}</b></span>
                      <span v-if="canSeeCost"><small>متوسط التكلفة</small><b class="num">{{ detail.card.avgCostMinor === 0 ? '—' : money(detail.card.avgCostMinor) }}</b></span>
                      <span><small>سعر البيع</small><b class="num">{{ detail.card.salePriceMinor === null ? 'من غير سعر' : money(detail.card.salePriceMinor) }}</b></span>
                      <span v-if="detail.card.merchant"><small>آخر تاجر</small><b>{{ detail.card.merchant }}</b></span>
                    </div>
                  </div>

                  <h4 class="detail-title">الأجهزة ({{ num(detail.card.count) }})</h4>
                  <table class="detail-table">
                    <thead><tr>
                      <th>الـIMEI</th><th>اللون والحالة</th><th>تاريخ التسجيل</th>
                      <th v-if="canSeeCost">سعر الشراء</th><th>سعر البيع</th><th>التاجر / البائع</th><th></th>
                    </tr></thead>
                    <tbody>
                      <tr v-for="handset in detail.card.handsets" :key="handset.id"
                        :class="{ 'unit-match': detail.card.view.narrowed && isImeiQuery(query) }"
                        :data-phone-unit="handset.id">
                        <td class="mono">
                          <bdi v-if="imeiLabel(handset.imei) !== 'بدون IMEI'" dir="ltr">{{ handset.imei }}</bdi>
                          <b v-else class="no-imei">بدون IMEI</b>
                          <small v-if="handset.imei2" class="cell-sub"><bdi dir="ltr">IMEI2 {{ handset.imei2 }}</bdi></small>
                          <span v-if="detail.card.view.narrowed && isImeiQuery(query)" class="search-pill">مطابق للبحث</span>
                        </td>
                        <td>{{ [handset.color, conditionText(handset)].filter(Boolean).join(' · ') || '—' }}</td>
                        <td>{{ boughtDay(handset.createdAt) }}<small class="cell-sub">من {{ num(daysInStock(handset.createdAt, now)) }} يوم</small></td>
                        <td v-if="canSeeCost" class="num">{{ money(handset.costMinor) }}</td>
                        <td class="num">{{ handset.salePriceMinor === null ? '—' : money(handset.salePriceMinor) }}</td>
                        <td>{{ handset.sellerName || detail.card.merchant || 'مش متسجل' }}</td>
                        <td class="device-actions">
                          <button v-if="isPlaceholderImei(handset.imei)" type="button" class="btn ghost sm"
                            :data-imei-fix="handset.id" @click="openImeiEdit(handset)">
                            <Icon name="key-round" /> اكتب الـIMEI
                          </button>
                          <button type="button" class="btn ghost sm" :data-phone-unit-edit="handset.id"
                            :aria-label="`تعديل بيانات ${handset.name}, IMEI ${handset.imei}`"
                            @click="openUnitEdit(handset.id)">
                            <Icon name="pencil" :size="12" /> تعديل الجهاز
                          </button>
                        </td>
                      </tr>
                      <tr v-for="n in Math.min(detail.card.unregistered, 50)" :key="`unreg-${n}`">
                        <td><b class="no-imei">بالعدد من غير IMEI</b></td>
                        <td>—</td>
                        <td>مش متسجل لكل جهاز</td>
                        <td v-if="canSeeCost" class="num">{{ detail.card.avgCostMinor === 0 ? '—' : money(detail.card.avgCostMinor) }}</td>
                        <td class="num">{{ detail.card.salePriceMinor === null ? '—' : money(detail.card.salePriceMinor) }}</td>
                        <td>{{ detail.card.merchant || 'مش متسجل' }}</td>
                        <td class="device-actions">
                          <button type="button" class="btn ghost sm" :data-add-imei="detail.card.productId"
                            @click="addingImei = detail.card">
                            <Icon name="key-round" /> ضيف الـIMEI
                          </button>
                        </td>
                      </tr>
                    </tbody>
                  </table>
                  <p v-if="detail.card.handsetsHidden > 0" class="detail-note">
                    وفي {{ num(detail.card.handsetsHidden) }} جهاز كمان من الموديل ده مش معروضين هنا — ابحث برقم الـIMEI عشان توصله على طول.
                  </p>

                  <template v-if="detail.card.purchases.length > 0">
                    <h4 class="detail-title">المشتريات</h4>
                    <table class="detail-table">
                      <thead><tr>
                        <th>يوم الشراء</th><th>الكمية</th><th v-if="canSeeCost">سعر الوحدة</th>
                        <th>التاجر</th><th>رقم الفاتورة</th>
                      </tr></thead>
                      <tbody>
                        <tr v-for="buy in detail.card.purchases" :key="buy.id">
                          <td>{{ boughtDay(buy.occurredAt) }}</td>
                          <td class="num">{{ num(buy.quantity) }}</td>
                          <td v-if="canSeeCost" class="num">{{ money(buy.unitCostMinor) }}</td>
                          <td>{{ buy.supplierName || 'مش متسجل' }}</td>
                          <td>{{ buy.documentRef || '—' }}</td>
                        </tr>
                      </tbody>
                    </table>
                  </template>
                </div>
    </Modal>
    <ImeiEditModal
      v-if="editingImei !== null"
      :unit-id="editingImei.id"
      :device-name="editingImei.name"
      :cost-minor="editingImei.costMinor"
      @close="editingImei = null"
      @saved="onImeiSaved"
    />
    <ImeiEditModal
      v-if="addingImei !== null"
      :product-id="addingImei.productId"
      :device-name="addingImei.name"
      :cost-minor="addingImei.avgCostMinor"
      @close="addingImei = null"
      @saved="addingImei = null; void load()"
    />
    <CatalogPanel
      v-if="editingModelId !== null"
      edit-only
      :open-edit-id="editingModelId"
      :open-edit-nonce="editingModelNonce"
      @edit-closed="editingModelId = null"
      @changed="() => void load()"
    />
    <UnitEditModal
      v-if="editingUnit !== null"
      :unit="editingUnit"
      :device-name="productById.get(editingUnit.productId)?.name ?? 'جهاز مخزون'"
      @close="editingUnit = null"
      @saved="onUnitSaved"
    />


    <!-- النوافذ اللي بيفتحها الشريط فوق -->
    <NewUsedPhoneModal
      v-if="tradeInOpen"
      mode="exchange"
      @close="tradeInOpen = false"
      @saved="onTradeInSaved"
    />
    <ImeiCheckModal v-if="imeiCheckOpen" @close="imeiCheckOpen = false" />
    <ReceivingWizard
      v-if="receivingProduct !== null"
      :key="receivingNonce"
      :initial-product-id="receivingProduct"
      initial-step="invoice"
      :user-id="props.session?.userId ?? null"
      @close="receivingProduct = null"
      @saved="() => void load()"
      @open-used="receivingProduct = null; tradeInOpen = true"
    />
    <!-- the phone rules, and where they live ------------------------------- -->
    <section class="setup">
      <h3><Icon name="sliders-horizontal" /> إعدادات الهواتف</h3>
      <div class="setup-grid">
        <button type="button" class="setup-card" data-goto="receipt" @click="openSettingsTab('receipt')">
          <Icon name="shield-check" />
          <b>الإيصال والضمان</b>
          <span>مدة ضمان الجديد والمستعمل، وبيتطبق على كل جهاز.</span>
        </button>
        <button type="button" class="setup-card" data-goto="catalog" @click="openSettingsTab('catalog')">
          <Icon name="scan-line" />
          <b>الـIMEI والأصناف</b>
          <span>إلزامي ولا اختياري، والشركات والتصنيفات.</span>
        </button>
        <button type="button" class="setup-card" data-goto="look" @click="openSettingsTab('look')">
          <Icon name="palette" />
          <b>الشكل والألوان</b>
          <span>شكل الشاشة والفاتورة اللي الميّز بيشوفها.</span>
        </button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.detail-card { border: 1px solid var(--border); border-radius: var(--r-m); background: var(--surface-2, var(--surface)); padding: 14px 16px; margin: 6px 0 10px; }
.detail-head { display: flex; justify-content: space-between; gap: 18px; flex-wrap: wrap; padding-bottom: 10px; border-bottom: 1px solid var(--border); }
.detail-name { font-size: 1.1rem; display: block; }
.detail-sub { color: var(--text-2, var(--text)); font-size: .88rem; }
.detail-figures { display: flex; gap: 22px; flex-wrap: wrap; }
.detail-figures span, .device-cell { display: flex; flex-direction: column; gap: 1px; }
.detail-figures small, .device-cell small, .device-imei small { color: var(--text-2, var(--text)); font-size: .78rem; }
.detail-title { margin: 14px 0 6px; font-size: .95rem; }
.detail-table { width: 100%; border-collapse: collapse; }
.detail-table th { text-align: start; color: var(--text); font-size: .82rem; font-weight: 700; padding: 8px 10px; border-bottom: 2px solid var(--border-strong, var(--border)); background: var(--surface); }
.detail-table td { padding: 9px 10px; border-bottom: 1px solid color-mix(in srgb, var(--border) 55%, transparent); vertical-align: middle; }
.detail-table tbody tr:last-child td { border-bottom: 0; }
.detail-table th + th, .detail-table td + td { border-inline-start: 2px solid var(--border-strong, var(--border)); }
.cell-sub { display: block; color: var(--text-2, var(--text)); font-size: .78rem; }
.device-actions { display: flex; gap: 6px; }
.value-figures { padding-bottom: 12px; border-bottom: 1px solid var(--border); }
.bar-cell { width: 180px; }
.bar { display: block; height: 10px; border-radius: 999px; background: var(--surface-2, var(--border)); overflow: hidden; }
.bar i { display: block; height: 100%; background: var(--accent); border-radius: 999px; }
.detail-note { color: var(--text-2, var(--text)); margin: 8px 0 0; font-size: .88rem; }
/* `.page` is a column flex box: without this the shelves are squeezed to a bar. */
.phone-bar,
.money-strip,
:deep(.count-inline),
.shelf,
.setup {
  flex-shrink: 0;
}
/* one line: the two shelves and their counts; money behind its toggle */
.money-strip {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding: 6px 10px;
  border: 1px solid var(--border);
  border-radius: var(--r-m);
  background: var(--surface);
}
.strip-pick {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  border: 1px solid var(--border);
  border-radius: 999px;
  background: var(--surface);
  color: inherit;
  cursor: pointer;
  font-size: 0.9rem;
}
.strip-money {
  display: inline-flex;
  gap: 14px;
  flex-wrap: wrap;
  color: var(--text-2, var(--text));
  font-size: 0.85rem;
}
.phone-bar {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.unit-actions {
  min-width: 8rem;
  text-align: end;
}
.phone-search {
  display: flex;
  align-items: center;
  gap: 8px;
  flex: 1;
  min-width: 240px;
  height: 42px;
  padding: 0 12px;
  border: 1px solid var(--border-strong);
  border-radius: var(--r-m);
  background: var(--surface);
  color: var(--muted);
}
.phone-search input {
  flex: 1;
  min-width: 0;
  border: 0;
  background: transparent;
  outline: none;
  font-size: 1rem;
  color: var(--text);
}

/* each shelf is its own block, with its own colour and its own totals */
.shelf-tabs { display: flex; gap: 6px; padding-inline-start: 0; margin-bottom: -11px; position: relative; z-index: 1; flex-shrink: 0; }
.shelf-tab { display: inline-flex; align-items: center; gap: 7px; padding: 9px 18px; border: 1px solid transparent; border-bottom: 0; border-radius: 12px 12px 0 0; background: transparent; color: var(--text-2, var(--text)); font-size: 1.05rem; font-weight: 600; cursor: pointer; }
.shelf-tab.active { background: var(--surface); border-color: var(--border); color: var(--text); }
.shelf {
  display: grid;
  gap: 10px;
  padding: 14px;
  border: 1px solid var(--border);
  border-radius: var(--r-l, 14px);
  background: var(--surface);
}
.shelf-used {
  border-inline-start-color: var(--warn);
  background: color-mix(in srgb, var(--warn) 4%, var(--surface));
}
.shelf-h {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.shelf-name {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 1.1rem;
}

.phone-table {
  width: 100%;
}
.phone-table th,
.phone-table td {
  white-space: nowrap;
}
.model-row td {
  border-top: 1px solid var(--border);
  font-weight: 600;
}
.model-row td:first-child b {
  display: block;
}
.brand {
  color: var(--muted);
  font-size: 0.78rem;
  font-weight: 400;
}
.unit-row td {
  background: color-mix(in srgb, var(--surface-2) 60%, transparent);
  font-size: 0.86rem;
  color: var(--text-2, var(--text));
  padding-top: 6px;
  padding-bottom: 6px;
}
.unit-name {
  display: inline-flex;
  gap: 10px;
  flex-wrap: wrap;
  align-items: baseline;
  padding-inline-start: 14px;
}
.unit-color,
.unit-cond {
  color: var(--muted);
  font-size: 0.8rem;
}
.gap-row td {
  background: var(--surface-2, var(--surface));
  color: var(--muted);
  font-size: 0.82rem;
  padding: 6px 10px;
}
.by-company {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.company-row {
  display: flex;
  align-items: baseline;
  gap: 8px;
  padding: 6px 10px;
  border: 1px solid var(--border);
  border-radius: 999px;
  background: var(--surface-2);
  font-size: 0.85rem;
}
.c-name {
  color: var(--text-2, var(--text));
}
.c-share {
  color: var(--muted);
  font-size: 0.78rem;
}

.setup {
  display: grid;
  gap: 8px;
}
.setup h3 {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  font-size: 0.95rem;
  color: var(--text-2, var(--text));
}
.setup-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
  gap: 10px;
}
.setup-card {
  display: grid;
  gap: 4px;
  justify-items: start;
  padding: 12px;
  border: 1px solid var(--border);
  border-radius: var(--r-m);
  background: var(--surface);
  color: inherit;
  text-align: start;
  cursor: pointer;
}
.setup-card:hover {
  border-color: var(--border-strong);
}
.setup-card span {
  color: var(--muted);
  font-size: 0.82rem;
}
.pill {
  display: inline-block;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 0.78rem;
  font-weight: 600;
}
.pill.ok {
  background: color-mix(in srgb, var(--ok) 14%, transparent);
  color: var(--ok);
}
.pill.warn {
  background: color-mix(in srgb, var(--warn) 16%, transparent);
  color: var(--warn);
}

/* الشركة والنوع: صفّان من الأزرار فوق الرفين، ومجموعة لكل شركة في الجدول */
.filter-box {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}
.filter-box > span {
  color: var(--muted);
  font-size: 0.8rem;
  white-space: nowrap;
}
.filter-box select {
  height: 42px;
  max-width: 190px;
  padding: 0 10px;
  padding-inline-end: 30px;
  border: 1px solid var(--border-strong, var(--border));
  border-radius: var(--r-m, 10px);
  background: var(--surface);
  color: inherit;
  font: inherit;
  cursor: pointer;
}
.filters-confirm {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  margin: 6px 0 0;
  color: var(--muted);
  font-size: 0.82rem;
}
.filters-confirm b { color: inherit; }
.phone-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
  margin: 2px 0 10px;
}
/* The waiting exchange credit: one quiet line, not a banner — it is a fact about
   the next invoice, not an alarm. */
.tradein-waiting {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 10px;
  padding: 8px 10px;
  border-radius: var(--r-sm, 8px);
  background: var(--surface-2, var(--surface));
  border: 1px solid var(--border);
  font-size: 0.85rem;
}
.kind-tag {
  margin-inline-start: 6px;
  padding: 1px 6px;
  border-radius: 999px;
  border: 1px solid var(--border);
  font-size: 0.72rem;
  color: var(--muted);
}
.no-imei {
  color: var(--muted);
}
.imei-fix {
  margin-inline-start: 6px;
  height: 26px;
  padding: 0 8px;
  font-size: 0.74rem;
}

.shelf-tools {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  font-size: 0.82rem;
}
.model-meta {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-top: 2px;
}
.count-sub {
  display: block;
  color: var(--muted);
  font-size: 0.74rem;
  font-weight: 400;
}
.model-actions {
  white-space: nowrap;
}
.search-pill {
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--ok) 14%, transparent);
  color: var(--ok);
  font-size: 0.74rem;
  font-weight: 600;
}
.unit-row.unit-match td {
  background: color-mix(in srgb, var(--ok) 10%, transparent);
}
.unit-imei2 {
  color: var(--muted);
  font-size: 0.8rem;
}
.company-toggle {
  justify-self: start;
}
</style>
