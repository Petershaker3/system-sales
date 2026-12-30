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
import { listAllProductUnits, listReceipts, listStockTotals, type ProductUnit } from '../../api/inventory';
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
import {
  buildCountSheet,
  countScopePieces,
  countSheetPieces,
  filterCountRows,
  type CountScope,
} from '../store/count-sheet';
import Icon from '../../ui/Icon.vue';
import {
  buildPhoneModels,
  buildShelfCards,
  canSeePhoneCost,
  cardsTotals,
  collapseAllCards,
  companyCounts,
  daysInStock,
  expandAllCards,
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
  toggleCardExpansion,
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
const countScope = ref<CountScope>('all');

const loadState = ref<'loading' | 'ready' | 'error'>('loading');
const loadError = ref('');
const query = ref('');

const products = ref<readonly PosProduct[]>([]);
const brands = ref<PosCatalog['brands']>([]);
const categories = ref<PosCatalog['categories']>([]);
const units = ref<readonly ProductUnit[]>([]);
/** Last merchant per model, from the receiving log; absent means unnamed. */
const merchants = ref<ReadonlyMap<string, string>>(new Map());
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
    const [receipts, appearance, me] = await Promise.allSettled([
      listReceipts(500),
      readAppearance(),
      props.session ? Promise.resolve(null) : whoami(),
    ]);
    if (receipts.status === 'fulfilled') merchants.value = latestMerchantByProduct(receipts.value);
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
const phoneCountSheet = computed(() =>
  buildCountSheet(products.value.filter(isPhoneProduct), (brandId) => brandById.value.get(brandId ?? '')?.name ?? 'بدون شركة'),
);
const phoneCountRows = computed(() => filterCountRows(phoneCountSheet.value.rows, countScope.value));
const phoneCountTotal = computed(() => countSheetPieces(phoneCountSheet.value));
const phoneCountScopeTotal = computed(() => countScopePieces(phoneCountSheet.value, countScope.value));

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
const moneyOpen = ref(false);
const countOpen = ref(false);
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
watch([query, brandFilter, typeFilter, categoryFilter, sortMode], () => {
  shelfLimits.value = { new: LIST_PAGE, used: LIST_PAGE };
});

const shelves = computed(() =>
  (
    [
      { kind: 'new', label: 'جديد', icon: 'sparkles', cards: newCards.value, totals: newTotals.value },
      { kind: 'used', label: 'مستعمل', icon: 'recycle', cards: usedCards.value, totals: usedTotals.value },
    ] as const
  ).map((shelf) => {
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

/** Table width, for the full-width rows under a model. */
const colCount = computed(
  () => 5 + (canSeeCost.value ? 1 : 0) + (countMode.value === 'money' ? (canSeeCost.value ? 2 : 1) : 0),
);

function toggleDetails(key: string, autoExpand: boolean): void {
  expansion.value = toggleCardExpansion(key, expansion.value, autoExpand);
}
function setAllDetails(keys: readonly string[], open: boolean): void {
  expansion.value = open ? expandAllCards(keys, expansion.value) : collapseAllCards(keys, expansion.value);
}

/** A handset's subtitle on the used shelf: grade and battery, when they exist. */
function conditionText(handset: PhoneHandset): string {
  const bits: string[] = [];
  if (handset.conditionGrade) bits.push(`فئة ${handset.conditionGrade}`);
  if (handset.batteryHealthPct !== null && handset.batteryHealthPct !== undefined) {
    bits.push(`بطارية ${num(handset.batteryHealthPct)}%`);
  }
  return bits.join(' · ');
}

/** Jump to a shelf without turning the two into tabs. */
function scrollToShelf(kind: 'new' | 'used'): void {
  const el = document.querySelector(`[data-phone-shelf="${kind}"]`);
  if (el instanceof HTMLElement) el.scrollIntoView({ behavior: 'smooth', block: 'start' });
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
function receiveMore(productId: string): void {
  window.dispatchEvent(new CustomEvent('mshop:open-receive', { detail: { productId } }));
}
</script>

<template>
  <div class="page phones-page" data-phones-screen>
    <div class="page-h">
      <h2>الهواتف</h2>
      <span class="sub">الجديد لوحده، والمستعمل لوحده — كل جهاز بIMEIه وتكلفته وسعره</span>
    </div>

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
        title="جرد المخزون بالحركة الموثقة"
        @click="stockCountOpen = true"
      >
        <Icon name="scan-line" /> الجرد
      </button>
    </div>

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

    <!-- the split in one line; the money is behind a toggle, not two big cards -->
    <div class="money-strip" data-phone-split>
      <button
        v-for="shelf in shelves"
        :key="`pick-${shelf.kind}`"
        type="button"
        class="strip-pick"
        :class="`pick-${shelf.kind}`"
        :data-shelf-jump="shelf.kind"
        @click="scrollToShelf(shelf.kind)"
      >
        <Icon :name="shelf.icon" />
        <span>{{ shelf.label }}</span>
        <b class="num">{{ pcsText(shelf.totals.units) }}</b>
      </button>
      <button
        type="button"
        class="btn ghost sm strip-toggle"
        data-phone-money-toggle
        :aria-expanded="moneyOpen"
        @click="moneyOpen = !moneyOpen"
      >
        <Icon name="banknote" :size="12" /> الفلوس {{ moneyOpen ? '▴' : '▾' }}
      </button>
      <span v-if="moneyOpen" class="strip-money" data-phone-money>
        <template v-for="shelf in shelves" :key="`money-${shelf.kind}`">
          <span>
            {{ shelf.label }}:
            <template v-if="canSeeCost">
              شراء {{ shelf.totals.costMinor === 0 && shelf.totals.units > 0 ? 'من غير تكلفة' : money(shelf.totals.costMinor) }} ·
            </template>
            بيع {{ shelf.totals.saleMinor === null ? 'فيه موديل من غير سعر' : money(shelf.totals.saleMinor) }}
          </span>
        </template>
      </span>
    </div>

    <!-- one switch for the whole screen: read the shelf by number or by money -->
    <div class="phone-bar">
      <div class="count-switch" data-phone-count-mode>
        <button
          type="button"
          class="btn sm"
          :class="{ primary: countMode === 'number' }"
          data-count-mode="number"
          @click="countMode = 'number'"
        >
          <Icon name="boxes" /> بالعدد
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ primary: countMode === 'money' }"
          data-count-mode="money"
          @click="countMode = 'money'"
        >
          <Icon name="banknote" /> بالفلوس
        </button>
      </div>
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
    </div>

    <!-- الشركة والنوع: فلترين بيقروا الرفين، ومش بيخلطوا جديد بمستعمل -------- -->
    <div class="phone-filters" data-phone-filters>
      <div class="filter-line">
        <span class="filter-label">الشركة</span>
        <button
          type="button"
          class="btn sm"
          :class="{ primary: brandFilter === 'all' }"
          data-brand-filter="all"
          @click="brandFilter = 'all'"
        >
          الكل
        </button>
        <button
          v-for="company in companyChips"
          :key="`bf-${company.name}`"
          type="button"
          class="btn sm"
          :class="{ primary: brandFilter === company.name }"
          :data-brand-filter="company.name"
          @click="brandFilter = company.name"
        >
          {{ company.name }} <b class="num">{{ num(company.models) }}</b>
        </button>
      </div>
      <div class="filter-line">
        <span class="filter-label">النوع</span>
        <button
          type="button"
          class="btn sm"
          :class="{ primary: typeFilter === 'all' }"
          data-kind-filter="all"
          @click="typeFilter = 'all'"
        >
          الكل
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ primary: typeFilter === 'touch' }"
          data-kind-filter="touch"
          @click="typeFilter = 'touch'"
        >
          <Icon name="smartphone" /> سمارت <b class="num">{{ num(kindTotals.touch) }}</b>
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ primary: typeFilter === 'keypad' }"
          data-kind-filter="keypad"
          @click="typeFilter = 'keypad'"
        >
          <Icon name="phone" /> زراير <b class="num">{{ num(kindTotals.keypad) }}</b>
        </button>
      </div>
      <div v-if="categoryChips.length > 1" class="filter-line">
        <span class="filter-label">التصنيف</span>
        <button
          type="button"
          class="btn sm"
          :class="{ primary: categoryFilter === 'all' }"
          data-category-filter="all"
          @click="categoryFilter = 'all'"
        >
          الكل
        </button>
        <button
          v-for="cat in categoryChips"
          :key="`cf-${cat.id}`"
          type="button"
          class="btn sm"
          :class="{ primary: categoryFilter === cat.id }"
          :data-category-filter="cat.id"
          @click="categoryFilter = cat.id"
        >
          {{ cat.name }} <b class="num">{{ num(cat.models) }}</b>
        </button>
      </div>
      <div class="filter-line">
        <span class="filter-label">الفرز</span>
        <button
          v-for="[value, label] in sortOptions"
          :key="`sort-${value}`"
          type="button"
          class="btn sm"
          :class="{ primary: sortMode === value }"
          :data-phone-sort="value"
          :aria-pressed="sortMode === value"
          @click="sortMode = value"
        >
          {{ label }}
        </button>
        <span class="muted sort-current" data-phone-sort-current>الفرز الحالي: {{ PHONE_SORT_LABELS[sortMode] }}</span>
      </div>
    </div>

    <div v-if="loadState === 'error'" class="note warn">
      <Icon name="triangle-alert" /><span>{{ loadError }}</span>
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
          <Icon :name="shelf.icon" />
          <b>{{ shelf.label }}</b>
          <span class="pill" :class="shelf.kind === 'used' ? 'warn' : 'ok'">
            {{ pcsText(shelf.totals.units) }}
          </span>
        </div>
        <div class="shelf-tools">
          <span class="muted">{{ num(shelf.totals.models) }} موديل · مرتبة: {{ PHONE_SORT_LABELS[sortMode] }}</span>
          <button type="button" class="btn ghost sm" :data-expand-all="shelf.kind" @click="setAllDetails(shelf.allKeys, true)">
            افتح الكل
          </button>
          <button type="button" class="btn ghost sm" :data-collapse-all="shelf.kind" @click="setAllDetails(shelf.allKeys, false)">
            اقفل الكل
          </button>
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
                  :data-phone-details="card.productId"
                  :aria-expanded="card.expanded"
                  @click="toggleDetails(card.key, card.view.autoExpand)"
                >
                  باقي التفاصيل {{ card.expanded ? '▴' : '▾' }}
                </button>
              </td>
            </tr>

            <!-- the handsets themselves, only when the details are open -->
            <template v-if="card.expanded">
              <tr
                v-for="handset in card.handsets"
                :key="handset.id"
                class="unit-row"
                :class="{ 'unit-match': card.view.narrowed && isImeiQuery(query) }"
                :data-phone-unit="handset.id"
              >
                <td>
                  <span class="unit-name">
                    <span class="mono">
                      <bdi v-if="imeiLabel(handset.imei) !== 'بدون IMEI'" dir="ltr">IMEI {{ handset.imei }}</bdi>
                      <b v-else class="no-imei">بدون IMEI</b>
                    </span>
                    <span v-if="handset.imei2" class="mono unit-imei2">
                      <bdi dir="ltr">IMEI2 {{ handset.imei2 }}</bdi>
                    </span>
                    <span v-if="card.view.narrowed && isImeiQuery(query)" class="search-pill">مطابق للبحث</span>
                    <button
                      v-if="isPlaceholderImei(handset.imei)"
                      type="button"
                      class="btn ghost sm imei-fix"
                      :data-imei-fix="handset.id"
                      @click="openImeiEdit(handset)"
                    >
                      <Icon name="key-round" /> اكتب الـIMEI
                    </button>
                    <span v-if="handset.color" class="unit-color">{{ handset.color }}</span>
                    <span v-if="conditionText(handset)" class="unit-cond">{{ conditionText(handset) }}</span>
                    <span v-if="handset.sellerName" class="unit-cond">البائع: {{ handset.sellerName }}</span>
                  </span>
                </td>
                <td class="ta-n num"></td>
                <td v-if="canSeeCost" class="ta-n num">{{ money(handset.costMinor) }}</td>
                <td v-if="countMode === 'money' && canSeeCost" class="ta-n num">{{ money(handset.costMinor) }}</td>
                <td class="ta-n num">
                  {{ handset.salePriceMinor === null ? '—' : money(handset.salePriceMinor) }}
                </td>
                <td v-if="countMode === 'money'" class="ta-n num">
                  {{ handset.salePriceMinor === null ? '—' : money(handset.salePriceMinor) }}
                </td>
                <td class="ta-n num">{{ num(daysInStock(handset.createdAt, now)) }} يوم</td>
                <td class="unit-actions">
                  <button
                    type="button"
                    class="btn ghost sm"
                    :data-phone-unit-edit="handset.id"
                    :aria-label="`تعديل بيانات ${handset.name}, IMEI ${handset.imei}`"
                    @click="openUnitEdit(handset.id)"
                  >
                    <Icon name="pencil" :size="12" /> تعديل الجهاز
                  </button>
                </td>
              </tr>

              <tr v-if="card.handsetsHidden > 0" :key="`${card.productId}-more`" class="gap-row">
                <td :colspan="colCount">
                  <Icon name="info" />
                  وفي {{ num(card.handsetsHidden) }} جهاز كمان من الموديل ده مش معروضين هنا — ابحث برقم الـIMEI عشان توصله على طول.
                </td>
              </tr>
              <tr v-if="card.unregistered > 0" :key="`${card.productId}-gap`" class="gap-row">
                <td :colspan="colCount">
                  <Icon name="info" />
                  {{ pcsText(card.unregistered) }} من الموديل ده بالعدد من غير IMEI —
                  البيع شغال بالعدد، وتسجيل الرقم للمراجعة بس.
                </td>
              </tr>
            </template>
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
          مفيش أجهزة {{ shelf.label }} في الرف دلوقتي. تسجيل جهاز جديد من «المخزن» ← «صنف جديد» ← «موبايل».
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

    <ImeiEditModal
      v-if="editingImei !== null"
      :unit-id="editingImei.id"
      :device-name="editingImei.name"
      :cost-minor="editingImei.costMinor"
      @close="editingImei = null"
      @saved="onImeiSaved"
    />
    <UnitEditModal
      v-if="editingUnit !== null"
      :unit="editingUnit"
      :device-name="productById.get(editingUnit.productId)?.name ?? 'جهاز مخزون'"
      @close="editingUnit = null"
      @saved="onUnitSaved"
    />

    <section class="card phone-count" data-phone-count>
      <div class="row phone-count-head">
        <div>
          <h3><Icon name="scan-line" /> جرد الهواتف</h3>
          <p class="sub">الأعداد المعروضة من رصيد النظام. المطابقة الفعلية تُسجَّل من زر «الجرد» بالحركة الموثقة.</p>
        </div>
        <strong class="num">{{ num(phoneCountTotal) }} جهاز</strong>
        <button
          type="button"
          class="btn ghost sm"
          data-phone-count-toggle
          :aria-expanded="countOpen"
          @click="countOpen = !countOpen"
        >
          {{ countOpen ? 'اقفل ▴' : 'افتح ▾' }}
        </button>
      </div>
      <template v-if="countOpen">
      <div class="chips" role="group" aria-label="تصفية جرد الهواتف">
        <button type="button" class="chip" :class="{ active: countScope === 'all' }" @click="countScope = 'all'">الكل: {{ num(phoneCountTotal) }}</button>
        <button type="button" class="chip" :class="{ active: countScope === 'keypad' }" @click="countScope = 'keypad'">زراير: {{ num(phoneCountSheet.keypad.pieces) }}</button>
        <button type="button" class="chip" :class="{ active: countScope === 'touch' }" @click="countScope = 'touch'">تانش: {{ num(phoneCountSheet.touch.pieces) }}</button>
      </div>
      <p class="sub" data-phone-count-scope-total>
        {{ countScope === 'all' ? 'كل الهواتف' : countScope === 'keypad' ? 'هواتف الزراير' : 'هواتف التانش' }}:
        <b class="num">{{ num(phoneCountScopeTotal) }}</b> جهاز
      </p>
      <div v-if="phoneCountRows.length" class="table-wrap">
        <table class="t">
          <thead><tr><th>الموديل</th><th>الشركة</th><th>النوع</th><th class="ta-n">الرصيد</th></tr></thead>
          <tbody>
            <tr v-for="row in phoneCountRows" :key="row.productId" :data-phone-count-row="row.productId">
              <td><bdi dir="auto">{{ row.name }}</bdi></td>
              <td><bdi dir="auto">{{ row.company }}</bdi></td>
              <td>{{ row.kind === 'keypad' ? 'زراير' : row.kind === 'touch' ? 'تانش' : 'غير محدد' }}</td>
              <td class="ta-n num"><b>{{ num(row.pieces) }}</b></td>
            </tr>
          </tbody>
        </table>
      </div>
      <p v-else class="note"><Icon name="info" /> لا توجد موديلات هواتف في هذا التصنيف.</p>
      </template>
    </section>

    <!-- النوافذ اللي بيفتحها الشريط فوق -->
    <NewUsedPhoneModal
      v-if="tradeInOpen"
      mode="exchange"
      @close="tradeInOpen = false"
      @saved="onTradeInSaved"
    />
    <ImeiCheckModal v-if="imeiCheckOpen" @close="imeiCheckOpen = false" />
    <StockCountModal v-if="stockCountOpen" @close="stockCountOpen = false" @reconciled="() => void load()" />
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
/* `.page` is a column flex box: without this the shelves are squeezed to a bar. */
.phone-bar,
.money-strip,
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
  border-inline-start: 4px solid var(--border-strong);
  border-radius: 999px;
  background: var(--surface);
  color: inherit;
  cursor: pointer;
  font-size: 0.9rem;
}
.pick-new {
  border-inline-start-color: var(--ok);
}
.pick-used {
  border-inline-start-color: var(--warn);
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
.phone-count-head {
  justify-content: space-between;
  gap: var(--space-3, 0.75rem);
  flex-wrap: wrap;
}
.unit-actions {
  min-width: 8rem;
  text-align: end;
}
.count-switch {
  display: flex;
  gap: 6px;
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
.shelf {
  display: grid;
  gap: 10px;
  padding: 14px;
  border: 1px solid var(--border);
  border-radius: var(--r-l, 14px);
  background: var(--surface);
  border-inline-start: 5px solid var(--border-strong);
}
.shelf-new {
  border-inline-start-color: var(--ok);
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
.phone-filters {
  display: grid;
  gap: 6px;
  flex-shrink: 0;
}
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
.filter-line {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.filter-label {
  color: var(--muted);
  font-size: 0.8rem;
  min-width: 44px;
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
.sort-current {
  font-size: 0.8rem;
}
.company-toggle {
  justify-self: start;
}
</style>
