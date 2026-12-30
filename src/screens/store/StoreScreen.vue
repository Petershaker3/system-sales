<script setup lang="ts">
// «المخزن» (owner decision ADR-016 #26, Plan item 1.15, ADR-030).
// Hosts two tabs:
// - «الأصناف»: products, stock receiving (with IMEIs and moving-average cost),
//   and damaged stock from returns.
// - «النواقص (عددها)»: manual & suggested shortages list with status tracking
//   («ناقص» / «اتطلب» / «وصل») and waiting customer alerts.
import { computed, onMounted, ref, watch } from 'vue';

import type { Session } from '../../api/identity';
import { type DamagedStockRow, listDamagedStock } from '../../api/sales';
import { posCatalog } from '../../api/pos';
import { shortagesOverview } from '../../api/shortages';
import CatalogPanel from '../../components/CatalogPanel.vue';
import { fmtDate, fmtTime, money, moneyInputValue, num, parseMoney } from '../../ui/format';
import Icon from '../../ui/Icon.vue';
import { hiddenCount, LIST_PAGE, windowOf } from '../../ui/list-window';
import { toast } from '../../ui/toast';
import { describeError } from '../../api/errors';
import NewItemKindModal from './NewItemKindModal.vue';
import NewItemModal from './NewItemModal.vue';
import NewPhoneModal from './NewPhoneModal.vue';
import NewUsedPhoneModal from './NewUsedPhoneModal.vue';
import ImeiCheckModal from './ImeiCheckModal.vue';
import LabelsModal from './LabelsModal.vue';
import ShortagesPanel from './ShortagesPanel.vue';
import { type RegisteredUsedPhone, listBrands, type BrandEntry } from '../../api/brands';
import {
  listAllProductUnits,
  listPurchaseInvoices,
  listReceipts,
  listSuppliers,
  recordSupplierPayment,
  type SupplierPaymentMethod,
  stockValue,
  type PurchaseInvoice,
  type ReceiptRow,
  type StockValue,
  type Supplier,
} from '../../api/inventory';
import ReceivingWizard from './ReceivingWizard.vue';
import StockCountModal from './StockCountModal.vue';
import {
  isDeviceProduct,
  storeFigures,
} from './count-sheet';

const props = defineProps<{
  session?: Session | null;
  /**
   * A product another screen asked to receive (`mshop:open-receive`), and a nonce so
   * pressing «+ مخزون» twice on the same product still lands on the form.
   */
  incomingProduct?: string;
  incomingNonce?: number;
}>();

const activeTab = ref<'items' | 'devices' | 'invoices' | 'shortages' | 'damaged'>(
  'items'
);
const shortagesCount = ref(0);
/** The kind chooser behind «صنف جديد»; the form it names opens next. */
const kind = ref(false);
const newPhone = ref(false);
const newUsed = ref(false);
const newUsedMode = ref<'catalog' | 'opening'>('catalog');
const newItem = ref(false);
const showImeiCheck = ref(false);
/** «الجرد»: the one stock-count door, opening the same modal as «الهواتف». */
const stockCountOpen = ref(false);
const showLabels = ref(false);
const labelsInitialProductId = ref<string | null>(null);
const labelsInitialUnitId = ref<string | null>(null);
/** Bumped after an item is registered, so the panels read the catalogue again. */
const reload = ref(0);
const damagedItems = ref<readonly DamagedStockRow[]>([]);

/**
 * The phone shelf, counted from the sales catalogue: models, pieces, and how
 * many models still have no sale price. The full shelf — IMEI, cost, company —
 * is قسم «الهواتف»; this is المخزن's own reading of it (owner, 2026-11-02).
 */
const deviceProducts = ref<
  readonly {
    id: string;
    name: string;
    disposition: string;
    deviceType?: 'touch' | 'keypad' | null;
    brandId?: string | null;
    onHand: number;
    salePriceMinor: number | null;
    tracking?: string | null;
  }[]
>([]);
/** Registered IMEI pieces per model — secondary «منهم X برقم», never the count. */
const registeredByProduct = ref<ReadonlyMap<string, number>>(new Map());
/** Companies, for their names on the count sheet. */
const brands = ref<readonly BrandEntry[]>([]);
/** Cost per device in stock — absent when the session may not see cost. */
const unitCosts = ref<readonly { unitCostMinor?: number | null }[]>([]);
/** The whole stock at cost, in one answer from Rust. */
const stock = ref<StockValue | null>(null);
/** The receiving log shown under «فواتير الشراء». */
const receipts = ref<readonly ReceiptRow[]>([]);
/** Purchase invoices with merchant, total, paid and balance (`0060`). */
const purchaseInvoices = ref<readonly PurchaseInvoice[]>([]);
/** Merchants, for «عليك للتجار» above the invoices. */
const suppliers = ref<readonly Supplier[]>([]);
/** The invoice whose lines are open, or null. */
const expandedInvoice = ref<string | null>(null);
/** How many purchase invoices are loaded; «عرض المزيد» widens the window. */
const invoiceLimit = ref(100);
const invoiceSearch = ref('');
const shownInvoices = computed(() => {
  const needle = invoiceSearch.value.trim().toLocaleLowerCase('ar');
  if (needle === '') return purchaseInvoices.value;
  return purchaseInvoices.value.filter(
    (invoice) =>
      (invoice.supplierName ?? '').toLocaleLowerCase('ar').includes(needle) ||
      (invoice.documentRef ?? '').toLowerCase().includes(needle)
  );
});
/** The later-payment form, one invoice at a time (`0061`). */
const payingInvoice = ref<string | null>(null);
const payAmount = ref('');
const payMethod = ref<SupplierPaymentMethod | ''>('');
const payNote = ref('');
const payBusy = ref(false);

function openPayment(invoice: PurchaseInvoice): void {
  payingInvoice.value = invoice.id;
  expandedInvoice.value = invoice.id;
  payAmount.value = moneyInputValue(invoice.balanceMinor);
  payMethod.value = '';
  payNote.value = '';
}

async function savePayment(invoice: PurchaseInvoice): Promise<void> {
  const amountMinor = parseMoney(payAmount.value);
  if (amountMinor === null || amountMinor <= 0) {
    toast('اكتب مبلغ السداد، أكبر من صفر.', 'err');
    return;
  }
  if (amountMinor > invoice.balanceMinor) {
    toast('السداد أكبر من الباقي على الفاتورة دي.', 'err');
    return;
  }
  payBusy.value = true;
  try {
    const updated = await recordSupplierPayment(
      invoice.id,
      amountMinor,
      payMethod.value === '' ? null : payMethod.value,
      payNote.value.trim() || null
    );
    purchaseInvoices.value = purchaseInvoices.value.map((each) =>
      each.id === updated.id ? updated : each
    );
    payingInvoice.value = null;
    toast(
      updated.balanceMinor > 0
        ? `اتسجّل السداد: باقي على الفاتورة ${money(updated.balanceMinor)}`
        : 'اتسجّل السداد والفاتورة بقت خالصة',
      'ok'
    );
    suppliers.value = await listSuppliers().catch(() => suppliers.value);
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    payBusy.value = false;
  }
}

const paymentMethodLabel = (method: string | null): string =>
  ({
    cash: 'كاش',
    vodafone_cash: 'فودافون كاش',
    instapay: 'إنستاباي',
    card: 'كارت',
    bank: 'تحويل بنكي',
    other: 'طريقة تانية',
  })[method ?? ''] ?? 'من غير طريقة مكتوبة';
const owedToSuppliers = computed(() =>
  suppliers.value.filter((supplier) => supplier.balanceMinor > 0)
);

/** The shelf as a list: every mobile model with its pieces and its sale price. */
const deviceRows = computed(() =>
  deviceProducts.value
    .filter(isDeviceProduct)
    .slice()
    .sort((a, b) => b.onHand - a.onHand)
);
/**
 * «من غير سعر بس» is a filter, not a second screen: 58 unpriced models are the
 * one thing this tab is for, and scrolling to find them is not a way to work.
 */
const deviceFilter = ref<'all' | 'no-price'>('all');
const filteredDeviceRows = computed(() =>
  deviceFilter.value === 'no-price'
    ? deviceRows.value.filter((row) => row.salePriceMinor === null)
    : deviceRows.value
);
/** Every model stays in the filter/counts; only rendered rows are capped. */
const deviceLimit = ref(LIST_PAGE);
watch(deviceFilter, () => {
  deviceLimit.value = LIST_PAGE;
});
const shownDeviceRows = computed(() => windowOf(filteredDeviceRows.value, deviceLimit.value));
const deviceModels = computed(() => deviceProducts.value.filter(isDeviceProduct).length);
/** Pieces on the phone shelf: the sum of quantities, IMEI or no IMEI. */
const devicePieces = computed(() =>
  deviceProducts.value.filter(isDeviceProduct).reduce((sum, row) => sum + row.onHand, 0)
);
const deviceRegistered = computed(() =>
  deviceRows.value.reduce(
    (sum, row) => sum + (registeredByProduct.value.get(row.id) ?? 0),
    0
  )
);
const deviceNoPrice = computed(
  () =>
    deviceProducts.value.filter((p) => isDeviceProduct(p) && p.salePriceMinor === null).length
);

async function loadDevices(): Promise<void> {
  try {
    const catalog = await posCatalog();
    deviceProducts.value = catalog.products;
  } catch {
    // A session without the sales read simply sees the counts empty.
  }
}

const damagedTotalQty = computed(() =>
  damagedItems.value.reduce((sum, d) => sum + d.quantity, 0)
);
const damagedTotalCostMinor = computed<number | null>(() => {
  let sum = 0;
  let hasCost = false;
  for (const d of damagedItems.value) {
    if (typeof d.totalCostMinor === 'number') {
      sum += d.totalCostMinor;
      hasCost = true;
    }
  }
  return hasCost ? sum : null;
});

const companyOf = (brandId: string | null): string =>
  brands.value.find((brand) => brand.id === brandId)?.name ?? 'بدون شركة';

/** The four figures above the tabs: wholesale value, pieces, shortages, no price. */
const figures = computed(() =>
  storeFigures({ products: deviceProducts.value, units: unitCosts.value })
);

/** «قيمة المخزن بالجملة»: Rust's one answer, or the devices' unit costs if it is refused. */
const stockValueMinor = computed<number | null>(() =>
  stock.value ? stock.value.valueMinor : figures.value.deviceValueMinor
);
const stockPieces = computed(() =>
  stock.value ? stock.value.quantity : figures.value.totalPieces
);

async function loadDamaged(): Promise<void> {
  try {
    damagedItems.value = await listDamagedStock(100);
  } catch {
    // Non-blocking if session lacks inventory permission.
  }
}

async function loadShortagesBadge(): Promise<void> {
  try {
    const ov = await shortagesOverview();
    shortagesCount.value = ov.items.length;
  } catch {
    // Non-blocking
  }
}

async function loadCosts(): Promise<void> {
  try {
    stock.value = await stockValue();
  } catch {
    // No cost in view: the devices' own unit costs (if any) still say something.
    stock.value = null;
  }
  try {
    const units = await listAllProductUnits();
    unitCosts.value = units.map((u) => ({ unitCostMinor: u.unitCostMinor ?? null }));
    const registered = new Map<string, number>();
    for (const unit of units) {
      registered.set(unit.productId, (registered.get(unit.productId) ?? 0) + 1);
    }
    registeredByProduct.value = registered;
  } catch {
    // A session that may not see cost still counts pieces; the value says «—».
    unitCosts.value = [];
  }
}

async function loadReceipts(): Promise<void> {
  try {
    receipts.value = await listReceipts(100);
  } catch {
    receipts.value = [];
  }
  try {
    purchaseInvoices.value = await listPurchaseInvoices(invoiceLimit.value);
  } catch {
    purchaseInvoices.value = [];
  }
  try {
    suppliers.value = await listSuppliers();
  } catch {
    suppliers.value = [];
  }
}

async function loadBrandNames(): Promise<void> {
  try {
    brands.value = await listBrands();
  } catch {
    // No company names then; the sheet shows «بدون شركة» rather than failing.
  }
}

async function loadStoreMeta(): Promise<void> {
  await Promise.all([
    loadDamaged(),
    loadShortagesBadge(),
    loadDevices(),
    loadCosts(),
    loadBrandNames(),
    loadReceipts(),
  ]);
}

onMounted(() => {
  // A product handed over by «الهواتف» before this screen existed: the event fired
  // while the store was not mounted, so the mount is the delivery.
  if (props.incomingProduct !== undefined && props.incomingProduct !== '') {
    openReceive(props.incomingProduct);
  }
  void loadStoreMeta();
});
watch(reload, loadStoreMeta);

// Another screen («الهواتف») may ask this one to receive a product it is showing.
watch(
  () => props.incomingNonce,
  () => {
    if (props.incomingProduct !== undefined && props.incomingProduct !== '') {
      openReceive(props.incomingProduct);
    }
  }
);

function pick(kindPicked: 'phone' | 'used' | 'item'): void {
  kind.value = false;
  if (kindPicked === 'phone') newPhone.value = true;
  else if (kindPicked === 'used') {
    newUsedMode.value = 'catalog';
    newUsed.value = true;
  } else newItem.value = true;
}

/**
 * «استلام فاتورة» (`0060`): the one door stock comes in through, as a wizard
 * over the screen. The primary button opens its menu; «+ مخزون» on a row opens
 * the invoice step already on that product, because the row knows the product
 * and the shopkeeper should not have to find it again.
 */
const wizardOpen = ref(false);
const wizardProduct = ref<string | null>(null);
const wizardStep = ref<'menu' | 'invoice' | 'adjust'>('menu');
/** Remounts the wizard per opening, so a handed-over product always lands. */
const wizardNonce = ref(0);

function openWizard(step: 'menu' | 'invoice' | 'adjust', productId: string | null = null): void {
  wizardStep.value = step;
  wizardProduct.value = productId;
  wizardNonce.value += 1;
  wizardOpen.value = true;
}

/** «+ مخزون» on a row: an invoice, opened on this product. */
function openReceive(productId: string): void {
  openWizard('invoice', productId);
}

/** The wizard wrote something: every figure and list behind it is read again. */
function onWizardSaved(): void {
  reload.value += 1;
}

/** The phones shelf's «تعديل»: the items tab, with that product's edit open. */
const editProductId = ref<string | null>(null);
const editNonce = ref(0);
function editFromShelf(productId: string): void {
  editProductId.value = productId;
  editNonce.value += 1;
  activeTab.value = 'items';
}

function registered(name: string, productId = ''): void {
  newPhone.value = false;
  newItem.value = false;
  reload.value += 1;
  if (productId !== '') {
    // A brand-new item goes straight into an invoice on itself: registering
    // and receiving it is one task, not two screens.
    openWizard('invoice', productId);
  }
  toast(
    productId === ''
      ? `اتسجّل «${name}». استلم الكمية من «استلام فاتورة»`
      : `اتسجّل «${name}» — حطّ الكمية وسعر الجملة في الفاتورة`,
    'ok',
    4500,
  );
}

function usedSaved(_registered: RegisteredUsedPhone, keepOpen: boolean): void {
  reload.value += 1;
  if (!keepOpen) {
    newUsed.value = false;
  }
}

function openLabelsModal(productId?: string | null, unitId?: string | null): void {
  labelsInitialProductId.value = productId ?? null;
  labelsInitialUnitId.value = unitId ?? null;
  showLabels.value = true;
}
</script>

<template>
  <div class="page">
    <div class="page-h">
      <h2>المخزن</h2>
      <span class="sub">الكميات وسعر الجملة والتجار وفواتير الشراء.</span>
      <span class="sp"></span>
      <!-- فعل واحد أساسي، والباقي صغير جنبه: الاستلام هو شغل المخزن اليومي -->
      <div class="store-head-actions">
        <button
          type="button"
          class="btn primary lg"
          data-open-receiving-wizard
          title="بضاعة جديدة من تاجر، موبايل مستعمل، أو تسوية كمية"
          @click="openWizard('menu')"
        >
          <Icon name="receipt-text" /> استلام فاتورة
        </button>
        <button type="button" class="btn soft sm" data-open-new-item @click="kind = true">
          <Icon name="package-plus" :size="14" /> صنف جديد
        </button>
        <button
          type="button"
          class="btn ghost sm"
          data-open-used-phone
          @click="
            newUsedMode = 'catalog';
            newUsed = true;
          "
        >
          <Icon name="recycle" :size="14" /> شراء مستعمل
        </button>
        <button type="button" class="btn ghost sm" data-open-labels @click="openLabelsModal()">
          <Icon name="tag" :size="14" /> ملصقات
        </button>
        <button type="button" class="btn ghost sm" data-open-imei-check @click="showImeiCheck = true">
          <Icon name="search" :size="14" /> فحص IMEI
        </button>
        <button
          type="button"
          class="btn soft sm"
          data-open-stock-count
          title="جرد المخزن: اختار النطاق، عدّ أو امسح، واعتمد الفروق برقم المالك"
          @click="stockCountOpen = true"
        >
          <Icon name="clipboard-list" :size="14" /> الجرد
        </button>
      </div>
    </div>

    <!-- ملخص سطر واحد: الأرقام اللي تهم، من غير أربع كروت كبار -->
    <p class="store-strip" data-store-figs>
      <span title="قيمة كل اللي على الرف بسعر الجملة، مش بسعر البيع">
        قيمة المخزن بالجملة
        <b class="num" data-store-fig-value>{{ stockValueMinor === null ? '—' : money(stockValueMinor) }}</b>
      </span>
      <span class="dot">·</span>
      <span title="كل القطع اللي في المخزن، موبايلات وإكسسوارات">
        القطع <b class="num" data-store-fig-pieces>{{ num(stockPieces) }}</b>
      </span>
      <span class="dot">·</span>
      <span :class="{ warn: shortagesCount > 0 }" title="أصناف ناقصة أو قربت تخلص">
        النواقص <b class="num" data-store-fig-shortages>{{ num(shortagesCount) }}</b>
      </span>
      <span class="dot">·</span>
      <span :class="{ warn: figures.noPriceModels > 0 }" title="موديلات موبايل لسه من غير سعر بيع، فمش هتتباع">
        موديلات بلا سعر بيع
        <b class="num" data-store-fig-noprice>{{ num(figures.noPriceModels) }}</b>
      </span>
    </p>

    <div class="inv-seg" role="tablist" aria-label="تبويبات المخزن" data-store-tabs style="align-self: flex-start">
      <button
        type="button"
        role="tab"
        :aria-selected="activeTab === 'items'"
        :class="{ active: activeTab === 'items' }"
        data-store-tab="items"
        title="كل الأصناف: الكمية وسعر البيع، وتعديل الكمية وسعر الجملة والتاجر"
        @click="activeTab = 'items'"
      >
        <Icon name="boxes" /> الأصناف
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="activeTab === 'devices'"
        :class="{ active: activeTab === 'devices' }"
        data-store-tab="devices"
        title="الموبايلات اللي عندك: كل موديل وكام قطعة وسعره"
        @click="activeTab = 'devices'"
      >
        <Icon name="smartphone" /> رف الموبايلات
        <span v-if="deviceNoPrice > 0" class="inv-badge num" data-store-noprice-badge>
          {{ num(deviceNoPrice) }}
        </span>
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="activeTab === 'invoices'"
        :class="{ active: activeTab === 'invoices' }"
        data-store-tab="invoices"
        title="فواتير الشراء من التجار: الإجمالي والمدفوع والباقي على المحل"
        @click="activeTab = 'invoices'"
      >
        <Icon name="receipt-text" /> فواتير الشراء
        <span v-if="owedToSuppliers.length > 0" class="inv-badge num" data-store-owed-badge>
          {{ num(owedToSuppliers.length) }}
        </span>
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="activeTab === 'damaged'"
        :class="{ active: activeTab === 'damaged' }"
        data-store-tab="damaged"
        title="مرتجعات تالفة، برّه المخزن المتاح للبيع"
        @click="activeTab = 'damaged'"
      >
        <Icon name="triangle-alert" /> التالف
        <span v-if="damagedTotalQty > 0" class="inv-badge num" data-store-damaged-badge>
          {{ num(damagedTotalQty) }}
        </span>
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="activeTab === 'shortages'"
        :class="{ active: activeTab === 'shortages' }"
        data-store-tab="shortages"
        title="اللي ناقص أو قرب يخلص، واللي اتطلب واللي وصل"
        @click="activeTab = 'shortages'"
      >
        <Icon name="clipboard-list" /> النواقص
        <span
          v-if="shortagesCount > 0"
          class="inv-badge num"
          data-store-shortages-badge
        >
          {{ num(shortagesCount) }}
        </span>
      </button>
    </div>

    <template v-if="activeTab === 'items'">
      <section class="card legacy-panel">
        <CatalogPanel
          :key="`c${reload}`"
          :open-edit-id="editProductId"
          :open-edit-nonce="editNonce"
          @print-label="openLabelsModal($event, null)"
          @receive="openReceive"
          @changed="loadStoreMeta"
        />
      </section>
    </template>

    <!-- فواتير الشراء: التاجر والإجمالي والمدفوع والباقي، وسجل الاستلام تحتها -->
    <template v-else-if="activeTab === 'invoices'">
      <section class="card" data-store-invoices>
        <h3><Icon name="receipt-text" /> فواتير الشراء</h3>
        <p class="sub">كل فاتورة اشتريتها من تاجر: إجماليها، دفعت منها كام، وباقي عليك كام.</p>
        <p v-if="owedToSuppliers.length > 0" class="owed-strip" data-store-owed>
          <span class="owed-title">عليك للتجار:</span>
          <span v-for="supplier in owedToSuppliers" :key="supplier.id" class="tag warn">
            <bdi dir="auto">{{ supplier.name }}</bdi>
            <b class="num">{{ money(supplier.balanceMinor) }}</b>
          </span>
        </p>
        <label class="field" style="max-width: 320px">
          <span class="label">ابحث بالتاجر أو رقم الفاتورة</span>
          <input
            v-model="invoiceSearch"
            autocomplete="off"
            placeholder="مثال: النور أو 442"
            data-invoices-search
          />
        </label>
        <div v-if="purchaseInvoices.length === 0" class="muted" data-invoices-empty>
          لسه مفيش فواتير شراء متسجلة. أول فاتورة من «استلام فاتورة» فوق.
        </div>
        <div v-else class="table-wrap">
          <table class="t" data-invoices-table>
            <thead>
              <tr>
                <th>التاجر</th>
                <th>رقم الفاتورة</th>
                <th>تاريخ الشراء</th>
                <th class="ta-n">الأصناف</th>
                <th class="ta-n">الإجمالي</th>
                <th class="ta-n">المدفوع</th>
                <th class="ta-n">الباقي</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              <template v-for="invoice in shownInvoices" :key="invoice.id">
                <tr :data-invoice-row="invoice.id">
                  <td><b><bdi dir="auto">{{ invoice.supplierName ?? 'من غير تاجر' }}</bdi></b></td>
                  <td><bdi dir="ltr" class="mono">{{ invoice.documentRef ?? '—' }}</bdi></td>
                  <td class="muted">
                    {{ invoice.purchaseDate ?? fmtDate(new Date(invoice.createdAt)) }}
                  </td>
                  <td class="ta-n num">
                    {{ num(invoice.lineCount) }} · {{ num(invoice.totalQuantity) }} قطعة
                  </td>
                  <td class="ta-n num"><b>{{ money(invoice.totalMinor) }}</b></td>
                  <td class="ta-n num">{{ money(invoice.paidMinor) }}</td>
                  <td class="ta-n num">
                    <b v-if="invoice.balanceMinor > 0" class="danger-t">{{ money(invoice.balanceMinor) }}</b>
                    <span v-else class="tag ok">خالصة</span>
                  </td>
                  <td>
                    <button
                      v-if="invoice.balanceMinor > 0"
                      type="button"
                      class="btn sm soft"
                      :data-invoice-pay="invoice.id"
                      @click="openPayment(invoice)"
                    >
                      سدّد للتاجر
                    </button>
                    <button
                      type="button"
                      class="btn sm ghost"
                      :data-invoice-expand="invoice.id"
                      :aria-expanded="expandedInvoice === invoice.id"
                      @click="expandedInvoice = expandedInvoice === invoice.id ? null : invoice.id"
                    >
                      {{ expandedInvoice === invoice.id ? 'اقفل السطور' : 'سطور الفاتورة' }}
                      <Icon :name="expandedInvoice === invoice.id ? 'chevron-up' : 'chevron-down'" :size="13" />
                    </button>
                  </td>
                </tr>
                <tr v-if="expandedInvoice === invoice.id" class="sub" :data-invoice-lines="invoice.id">
                  <td colspan="8">
                    <table class="t invoice-lines">
                      <tbody>
                        <tr v-for="(line, lineIndex) in invoice.lines" :key="lineIndex">
                          <td><bdi dir="auto">{{ line.productName }}</bdi></td>
                          <td class="ta-n num">{{ num(line.quantity) }} × {{ money(line.unitCostMinor) }}</td>
                          <td class="ta-n num"><b>{{ money(line.lineTotalMinor) }}</b></td>
                        </tr>
                      </tbody>
                    </table>
                    <small v-if="invoice.note" class="muted"><bdi dir="auto">{{ invoice.note }}</bdi></small>
                    <div v-if="invoice.payments.length > 0" :data-invoice-payments="invoice.id">
                      <p class="sub">دفعات بعد الاستلام:</p>
                      <ul class="pay-list">
                        <li v-for="payment in invoice.payments" :key="payment.id">
                          <b class="num">{{ money(payment.amountMinor) }}</b>
                          · {{ paymentMethodLabel(payment.method) }}
                          · {{ fmtDate(new Date(payment.createdAt)) }}
                          <template v-if="payment.note"> · <bdi dir="auto">{{ payment.note }}</bdi></template>
                        </li>
                      </ul>
                    </div>
                    <form
                      v-if="payingInvoice === invoice.id"
                      class="pay-form"
                      :data-invoice-pay-form="invoice.id"
                      @submit.prevent="savePayment(invoice)"
                    >
                      <label class="field">
                        <span class="label">مبلغ السداد</span>
                        <input
                          v-model="payAmount"
                          inputmode="decimal"
                          autocomplete="off"
                          data-pay-amount
                        />
                      </label>
                      <label class="field">
                        <span class="label">طريقة الدفع (اختياري)</span>
                        <select v-model="payMethod" data-pay-method>
                          <option value="">من غير طريقة مكتوبة</option>
                          <option value="cash">كاش</option>
                          <option value="vodafone_cash">فودافون كاش</option>
                          <option value="instapay">إنستاباي</option>
                          <option value="card">كارت</option>
                          <option value="bank">تحويل بنكي</option>
                          <option value="other">طريقة تانية</option>
                        </select>
                      </label>
                      <label class="field grow">
                        <span class="label">ملاحظة (اختياري)</span>
                        <input v-model="payNote" autocomplete="off" data-pay-note />
                      </label>
                      <button type="submit" class="btn sm primary" :disabled="payBusy" data-pay-save>
                        سجّل السداد
                      </button>
                      <button type="button" class="btn sm ghost" @click="payingInvoice = null">
                        إلغاء
                      </button>
                    </form>
                  </td>
                </tr>
              </template>
            </tbody>
          </table>
        </div>
        <button
          v-if="purchaseInvoices.length >= invoiceLimit"
          type="button"
          class="btn sm ghost"
          data-invoices-more
          @click="invoiceLimit += 100; void loadReceipts()"
        >
          عرض فواتير أقدم
        </button>
      </section>

      <!-- سجل التوريدات: اللي دخل المحل فعلاً، من مين، بكام -->
      <section class="card" data-store-receipts>
        <h3><Icon name="history" /> سجل الاستلامات</h3>
        <p class="sub">كل صنف دخل المخزن سطر لوحده، الأحدث الأول — و«أول المدة» يعني كان موجود أصلًا على الرف.</p>
        <div v-if="receipts.length === 0" class="muted" data-receipts-empty>
          لسه مفيش توريدات متسجلة.
        </div>
        <div v-else class="table-wrap">
          <table class="t" data-receipts-table>
            <thead>
              <tr>
                <th>الصنف</th>
                <th class="ta-n">الكمية</th>
                <th class="ta-n">سعر الشراء</th>
                <th>المورد</th>
                <th>فاتورة المورد</th>
                <th>تاريخ الشراء</th>
              </tr>
            </thead>
            <tbody>
              <!--
                A receipt row answers the four questions the owner asks about a
                delivery: what came, how many, for how much each, and from whom with
                which paper (`0035`). The invoice number and the purchase day are the
                supplier's, not ours — «تاريخ الشراء» is when it was bought, and the
                register's own day is the day it was entered.
              -->
              <tr v-for="r in receipts" :key="r.id" :data-receipt-row="r.id">
                <td>
                  <b><bdi dir="auto">{{ r.productName }}</bdi></b>
                  <small v-if="r.receiptKind === 'opening'" class="tag warn">أول المدة</small>
                  <small v-if="r.note" class="muted note-line"><bdi dir="auto">{{ r.note }}</bdi></small>
                </td>
                <td class="ta-n num">{{ num(r.quantity) }}</td>
                <td class="ta-n num">{{ r.unitCostMinor === 0 ? '—' : money(r.unitCostMinor) }}</td>
                <td><bdi dir="auto">{{ r.supplierName ?? '—' }}</bdi></td>
                <td>
                  <bdi dir="ltr" class="mono">{{ r.documentRef ?? '—' }}</bdi>
                </td>
                <td class="muted">
                  <template v-if="r.purchaseDate">{{ r.purchaseDate }}</template>
                  <template v-else>—</template>
                  <small class="entered">
                    اتسجل {{ fmtDate(new Date(r.occurredAt)) }}
                  </small>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>
    </template>

    <!-- الجرد: بالعدد، ومقسوم زراير وتانش زي ما الرف متقسم -->
    <template v-else-if="activeTab === 'devices'">
      <section class="card" data-store-devices>
        <h3><Icon name="smartphone" /> رف الموبايلات</h3>
        <p class="sub">
          الموبايلات اللي عندك دلوقتي: كل موديل، عنده كام قطعة، وسعره كام. القطع هي
          الكمية المعتمدة، و«منهم برقم» اللي اتسجّل لهم IMEI. الجهاز الواحد برقمه
          وتكلفته مكانه قسم <b>«الهواتف»</b>.
        </p>
        <p class="store-strip">
          <span>الموديلات <b class="num" data-store-device-models>{{ num(deviceModels) }}</b></span>
          <span class="dot">·</span>
          <span title="مجموع كميات الموديلات، برقم IMEI أو من غير">
            القطع <b class="num" data-store-device-pieces>{{ num(devicePieces) }}</b>
            <small v-if="deviceRegistered > 0" data-store-device-registered>
              (منهم {{ num(deviceRegistered) }} برقم IMEI)
            </small>
          </span>
          <span class="dot">·</span>
          <span :class="{ warn: deviceNoPrice > 0 }">
            موديلات بلا سعر بيع
            <b class="num" data-store-device-noprice>{{ num(deviceNoPrice) }}</b>
          </span>
        </p>

        <p v-if="deviceNoPrice > 0" class="note warn">
          <Icon name="triangle-alert" />
          <span>
            الموديلات اللي من غير سعر بيع مش هتقدر تتباع في واجهة البيع لحد ما تحط سعرها —
            اضغط «من غير سعر بس» تحت، ودوس «تعديل» على الموديل وحط سعر البيع.
          </span>
        </p>

        <div class="pills" style="margin: 12px 0" data-store-device-filter>
          <button
            type="button"
            class="pill"
            :class="{ active: deviceFilter === 'all' }"
            data-store-device-filter-all
            @click="deviceFilter = 'all'"
          >
            كل الموديلات
            <b class="num">{{ num(deviceRows.length) }}</b>
          </button>
          <button
            type="button"
            class="pill"
            :class="{ active: deviceFilter === 'no-price' }"
            data-store-device-filter-noprice
            @click="deviceFilter = 'no-price'"
          >
            من غير سعر بس
            <b class="num">{{ num(deviceNoPrice) }}</b>
          </button>
        </div>

        <div v-if="filteredDeviceRows.length === 0" class="muted" data-store-devices-empty>
          {{
            deviceFilter === 'no-price'
              ? 'كل موديلات الموبايل عندها سعر بيع — تمام.'
              : 'لسه مفيش موديلات موبايل في المخزن.'
          }}
        </div>
        <div v-else class="table-wrap">
          <table class="t" data-store-devices-table>
            <thead>
              <tr>
                <th>الموديل</th>
                <th>الشركة</th>
                <th class="ta-n">القطع</th>
                <th class="ta-n">سعر البيع</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in shownDeviceRows" :key="row.id" :data-store-device-row="row.id">
                <td><b><bdi dir="auto">{{ row.name }}</bdi></b></td>
                <td>{{ companyOf(row.brandId ?? null) }}</td>
                <td class="ta-n num">
                  <b>{{ num(row.onHand) }}</b>
                  <small
                    v-if="(registeredByProduct.get(row.id) ?? 0) > 0"
                    class="registered-line"
                    :data-store-device-registered-row="row.id"
                  >
                    منهم {{ num(registeredByProduct.get(row.id) ?? 0) }} برقم
                  </small>
                </td>
                <td class="ta-n num">
                  <span v-if="row.salePriceMinor === null" class="danger-t" data-device-no-price>
                    بدون سعر
                  </span>
                  <span v-else>{{ money(row.salePriceMinor) }}</span>
                </td>
                <td>
                  <div class="row-actions">
                    <button
                      type="button"
                      class="btn sm"
                      :data-store-device-edit="row.id"
                      title="تعديل الكمية وسعر الجملة والتاجر وسعر البيع"
                      @click="editFromShelf(row.id)"
                    >
                      <Icon name="pencil" :size="13" /> تعديل
                    </button>
                    <button
                      type="button"
                      class="btn sm soft"
                      :data-store-device-receive="row.id"
                      title="استلام كمية جديدة من الموديل ده في فاتورة"
                      @click="openReceive(row.id)"
                    >
                      <Icon name="plus" :size="13" /> مخزون
                    </button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <button
          v-if="filteredDeviceRows.length > shownDeviceRows.length"
          type="button"
          class="btn ghost sv-more"
          data-store-devices-more
          @click="deviceLimit += LIST_PAGE"
        >
          اعرض {{ num(Math.min(LIST_PAGE, hiddenCount(filteredDeviceRows.length, shownDeviceRows.length))) }} موديل كمان (فاضل {{ num(hiddenCount(filteredDeviceRows.length, shownDeviceRows.length)) }})
        </button>
      </section>
    </template>

    <!-- التالف: تبويب لوحده بدل ما يزحم قايمة الأصناف -->
    <template v-else-if="activeTab === 'damaged'">
    <section
      class="card"
      style="margin-bottom: 16px; padding: 16px"
      data-damaged-stock-card
    >
      <div
        class="row"
        style="justify-content: space-between; align-items: center; margin-bottom: 10px"
      >
        <div>
          <h3 style="margin: 0">
            <Icon name="triangle-alert" /> مخزون تالف (مرتجعات تالفة)
          </h3>
          <small class="muted">
            الأصناف المرتجعة بحالة «تالف» بتدخل هنا بتكلفة السطر الأصلية ومبترجعش للمخزن المتاح للبيع.
          </small>
        </div>
        <div class="chips">
          <span class="tag danger" data-damaged-total-qty>
            إجمالي التالف: <b class="num">{{ num(damagedTotalQty) }}</b> قطعة
          </span>
          <span
            v-if="damagedTotalCostMinor !== null"
            class="tag"
            data-damaged-total-cost
          >
            تكلفة التالف: <b class="num">{{ money(damagedTotalCostMinor) }}</b>
          </span>
        </div>
      </div>

      <div v-if="damagedItems.length === 0" class="muted" data-damaged-empty>
        مفيش أي أصناف في مخزون التالف حالياً.
      </div>
      <div v-else class="table-wrap">
        <table class="t" data-damaged-table>
          <thead>
            <tr>
              <th>الصنف</th>
              <th>الفاتورة / المرتجع</th>
              <th class="ta-n">الكمية</th>
              <th class="ta-n">تكلفة الوحدة</th>
              <th class="ta-n">إجمالي التكلفة</th>
              <th>السبب</th>
              <th>التاريخ</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="d in damagedItems"
              :key="d.id"
              :data-damaged-row="d.returnReference"
            >
              <td>
                <b><bdi dir="auto">{{ d.productName }}</bdi></b>
                <span
                  v-if="d.imei"
                  class="tag mono"
                  dir="ltr"
                  style="margin-inline-start: 6px"
                >
                  IMEI: {{ d.imei }}
                </span>
              </td>
              <td>
                <span class="mono" dir="ltr">{{ d.saleReference }}</span>
                <span class="muted"> · </span>
                <span class="mono" dir="ltr">{{ d.returnReference }}</span>
              </td>
              <td class="ta-n num">
                <b>{{ num(d.quantity) }}</b>
              </td>
              <td class="ta-n num">
                {{
                  d.unitCostMinor !== undefined
                    ? money(d.unitCostMinor)
                    : '—'
                }}
              </td>
              <td class="ta-n num">
                <b>{{
                  d.totalCostMinor !== undefined
                    ? money(d.totalCostMinor)
                    : '—'
                }}</b>
              </td>
              <td><bdi dir="auto">{{ d.reason }}</bdi></td>
              <td class="muted">
                {{ fmtDate(new Date(d.occurredAt)) }} ·
                {{ fmtTime(new Date(d.occurredAt)) }}
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </section>

    </template>

    <ShortagesPanel
      v-else
      :session="session ?? null"
      @changed="shortagesCount = $event"
      @receive="openReceive"
    />

    <!-- «استلام فاتورة»: الباب الوحيد لدخول المخزون (`0060`) -->
    <ReceivingWizard
      v-if="wizardOpen"
      :key="wizardNonce"
      :initial-product-id="wizardProduct"
      :initial-step="wizardStep"
      :user-id="session?.userId ?? null"
      @close="wizardOpen = false"
      @saved="onWizardSaved"
      @open-used="
        wizardOpen = false;
        newUsedMode = 'catalog';
        newUsed = true;
      "
    />

    <NewItemKindModal v-if="kind" @close="kind = false" @pick="pick" />
    <NewPhoneModal v-if="newPhone" @close="newPhone = false" @created="registered" />
    <NewUsedPhoneModal
      v-if="newUsed"
      :mode="newUsedMode"
      can-back
      @close="newUsed = false"
      @back="
        newUsed = false;
        kind = true;
      "
      @saved="usedSaved"
    />
    <NewItemModal v-if="newItem" @close="newItem = false" @created="registered" />
    <ImeiCheckModal v-if="showImeiCheck" @close="showImeiCheck = false" />
    <StockCountModal
      v-if="stockCountOpen"
      @close="stockCountOpen = false"
      @reconciled="reload += 1"
    />
    <LabelsModal
      v-if="showLabels"
      :initial-product-id="labelsInitialProductId"
      :initial-unit-id="labelsInitialUnitId"
      @close="showLabels = false"
      @barcode-generated="reload += 1"
    />
  </div>
</template>

<style scoped>
.page-h .sp {
  flex: 1;
}

/* The register's receipt rows: the note sits under the product, and the day the row
   was entered sits under the purchase day, quieter than it. */
.note-line,
.entered {
  display: block;
  font-size: 0.76rem;
}

/* ملخص سطر واحد بدل أربع كروت: الرقم المهم يبان من غير ما ياكل الشاشة */
.store-head-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}
.store-strip {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 10px;
  align-items: baseline;
  margin: 0;
  padding: 8px 14px;
  border: 1px solid var(--border);
  border-radius: var(--r-m);
  background: var(--surface-2, var(--surface));
  color: var(--text-2);
  font-size: 0.9rem;
}
.store-strip b {
  color: var(--text);
  font-size: 1.02rem;
}
.store-strip .warn,
.store-strip .warn b {
  color: var(--danger);
}
.store-strip .dot {
  color: var(--muted);
}
.owed-strip {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}
.owed-title {
  font-weight: 700;
}
.invoice-lines {
  width: 100%;
}
.invoice-lines td:first-child {
  width: 55%;
}
.invoice-lines td:last-child {
  width: 18%;
}
.pay-list {
  margin: 4px 0 8px;
  padding-inline-start: 18px;
  display: grid;
  gap: 2px;
  font-size: 0.88rem;
}
.pay-form {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: end;
  margin-top: 8px;
}
.pay-form .grow {
  flex: 1 1 180px;
}
.registered-line {
  display: block;
  color: var(--muted);
  font-size: 0.74rem;
  font-weight: 400;
}
.row-actions {
  display: flex;
  gap: 6px;
  justify-content: flex-end;
}

.count-figs {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(140px, 1fr));
  gap: 10px;
  margin-bottom: 10px;
}

.count-fig {
  display: grid;
  gap: 2px;
  padding: 10px 12px;
  text-align: start;
  cursor: pointer;
  border: 1px solid var(--border);
  border-radius: var(--r-m);
  background: var(--surface-2, var(--surface));
  color: inherit;
  font: inherit;
}

.count-fig small {
  color: var(--muted);
  font-size: 0.78rem;
}

.count-fig b {
  font-size: 1.25rem;
}

.count-fig.active {
  border-color: var(--accent);
  box-shadow: inset 0 0 0 1px var(--accent);
}
</style>
