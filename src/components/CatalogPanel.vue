<script setup lang="ts">
// Product catalogue screen.
//
// Arabic, minimal styling, matching `App.vue`. Visual design is deferred
// (`spec:210`), so this is about legibility and correctness, not appearance.
//
// No credential is read, sent or held here. Rust resolves the operator from the
// OS credential store on every call (`commands/catalog.rs`), so a catalogue
// screen cannot claim to be someone else even if the frontend were tampered
// with.
//
// The status filter is deliberately one-of-two rather than a combined list: an
// operator should never see an archived product sitting next to a sellable one.

import { computed, onMounted, ref, watch } from 'vue';

import * as api from '../api/catalog';
import {
  getPosition,
  listAllProductUnits,
  ownerEditStock,
  type StockPosition,
  type Supplier,
} from '../api/inventory';
import { posCatalog } from '../api/pos';
import { requestOwnerApproval, withOwnerApproval } from '../shell/approval';
import { listBrands, type BrandEntry } from '../api/brands';
import { useReauth } from '../shell/reauth';
import SupplierPicker from '../screens/store/SupplierPicker.vue';
import { listCategories } from '../api/categories';
import type { CategoryEntry } from '../api/categories';
import { describeError } from '../api/errors';
import type { Disposition, Product, ProductStatus } from '../api/catalog';
import {
  listProductImages,
  removeProductImage,
  setProductImage,
  type ProductImage,
} from '../api/images';
import { approxKilobytes, shrinkImageFile } from '../screens/store/image';
import {
  CATALOG_SORT_LABELS,
  digitsOf,
  filterByCategory,
  filterProducts,
  sortProducts,
  type CatalogSort,
} from '../screens/store/catalog-search';
import CameraScanButton from '../ui/CameraScanButton.vue';
import Modal from '../ui/Modal.vue';
import { toast } from '../ui/toast';
import { money, moneyInputValue, moneyUnitWord, num, parseCount, parseMoney } from '../ui/format';
import { hiddenCount, LIST_PAGE, windowOf } from '../ui/list-window';
import Icon from '../ui/Icon.vue';
import type { IconName } from '../ui/icons';
import type { ScanReading } from '../ui/scan';
import { asIconName } from '../screens/pos/icons';

const props = defineProps<{
  /** A product another tab asked to edit (the phones shelf's «تعديل»). */
  openEditId?: string | null;
  openEditNonce?: number;
}>();

const emit = defineEmits<{
  'print-label': [productId: string];
  /** An edit was saved; the figures above the tabs changed with it. */
  changed: [];
  /**
   * «+ مخزون»: receive more of THIS product.
   *
   * Every other path to a delivery started at the delivery form and then asked the
   * shopkeeper to find the product again in a list of hundreds. The row knows the
   * product, so it hands it over and the delivery form opens on it (`0035`).
   */
  receive: [productId: string];
}>();

const error = ref<string>('');
const notice = ref<string>('');
const busy = ref(false);

const products = ref<Product[]>([]);
const images = ref<ProductImage[]>([]);
const filter = ref<ProductStatus>('active');
/**
 * واحد للبحث كله: الاسم، الكود/الباركود، أو سيريال الجهاز. البحث فوري على اللي
 * محمّل في الشاشة، فمفيش استناه ولا طلب سيرفر لكل حرف.
 */
const search = ref('');
/** IMEIs on the shelf, by product — the third thing he searches by. */
const serialsByProduct = ref<ReadonlyMap<string, readonly string[]>>(new Map());
const fileInput = ref<HTMLInputElement | null>(null);
const pickingProduct = ref<Product | null>(null);


/** Which product the form is editing, or null when creating a new one. */
const editingId = ref<string | null>(null);

const formName = ref('');
const formDisposition = ref<Disposition>('quantity');
const formBarcode = ref('');
/**
 * Kept as a string, not a number.
 *
 * An empty field means "price not set" and must reach Rust as null. Binding a
 * number input would make an empty field read as 0 — which means *free* — and
 * the two are different states (ADR-010).
 */
const formPriceMinor = ref('');
/** The chosen category's id, or '' for none (ADR-018 §1). */
const formCategory = ref('');

/** Quantity on hand by product, from the sales catalogue — one read, no N+1. */
const onHandById = ref<ReadonlyMap<string, number>>(new Map());
/** «ترتيب المخزن»: name, newest, dearest, emptiest, or his own categories. */
const sortBy = ref<CatalogSort>('name');
const sortOptions = Object.entries(CATALOG_SORT_LABELS) as [CatalogSort, string][];
/** «التصنيف»: '' = all, 'none' = unclassified, else a category id. */
const categoryFilter = ref('');

/**
 * The owner-edit half of the modal (`0060`): quantity, wholesale unit cost and
 * merchant, read from the position when the modal opens. `position` is null
 * when the cost read was refused (a fresh password is owed) — then those
 * fields stay shut and only the descriptive edit can save.
 */
const position = ref<StockPosition | null>(null);
const positionProblem = ref('');
/** The password gate for the cost figures, asked where the operator is. */
const {
  open: reauthOpen,
  reason: reauthReason,
  password: reauthPassword,
  error: reauthError,
  busy: reauthBusy,
  confirm: confirmReauth,
  cancel: cancelReauth,
} = useReauth();
const reauthSub = computed(() => `محتاجة كلمة مرور المدير: ${reauthReason.value}`);
const formQuantity = ref('');
const formUnitCost = ref('');
const formSupplierId = ref<string | null>(null);
const formSupplier = ref<Supplier | null>(null);
const formReason = ref('');
const brands = ref<BrandEntry[]>([]);
const formBrandId = ref('');
const formModel = ref('');
const formDeviceType = ref<'touch' | 'keypad' | ''>('');
const formStorageGb = ref('');
const formRamGb = ref('');
const isPhone = computed(
  () => formDisposition.value === 'serialized' || (position.value?.deviceType ?? null) !== null
);
/** The sale price as the modal opened, so clearing it is a visible change. */
const originalPriceMinor = ref<number | null>(null);

/** Wholesale cost of one piece: the position's total spread over its pieces. */
const positionUnitCostMinor = computed<number | null>(() => {
  const pos = position.value;
  if (pos === null) return null;
  if (pos.quantity > 0) return Math.ceil((pos.totalCostMinor ?? 0) / pos.quantity);
  return pos.totalCostMinor;
});

/** The live categories, managed from the settings. */
const categories = ref<CategoryEntry[]>([]);

/** Mains in the owner's order, each followed by its sub-categories. */
const categoryOptions = computed(() => {
  const mains = categories.value.filter((c) => c.parentId === null);
  return mains.flatMap((main) => [
    { id: main.id, label: main.name },
    ...categories.value
      .filter((c) => c.parentId === main.id)
      .map((sub) => ({ id: sub.id, label: `${sub.name} (${main.name})` })),
  ]);
});

function categoryLabel(product: Product): string {
  if (product.categoryId === null) return 'من غير تصنيف';
  return categoryOptions.value.find((c) => c.id === product.categoryId)?.label ?? 'من غير تصنيف';
}

const imageMap = computed<Record<string, ProductImage>>(() => {
  const map: Record<string, ProductImage> = {};
  for (const img of images.value) {
    map[img.productId] = img;
  }
  return map;
});

function productIcon(product: Product): IconName {
  if (product.disposition === 'serialized') return 'smartphone';
  const cat = product.categoryId
    ? categories.value.find((c) => c.id === product.categoryId)
    : undefined;
  return asIconName(cat?.icon ?? '') ?? 'package';
}



async function loadCategories(): Promise<void> {
  try {
    categories.value = await listCategories();
  } catch (err) {
    error.value = describeError(err);
  }
}

function priceLabel(product: Product): string {
  if (product.salePriceMinor === null) return 'غير محدد';
  return money(product.salePriceMinor);
}

function dispositionLabel(disposition: Disposition): string {
  // Three classes, not two. `one_off` is a product sold once as an individual
  // occurrence with no stock balance, so it must not be shown as either of the
  // other two.
  if (disposition === 'quantity') return 'كمّي';
  if (disposition === 'serialized') return 'مسلسّل';
  return 'قطعة تُباع مرة واحدة';
}

function statusLabel(status: ProductStatus): string {
  return status === 'active' ? 'نشط' : 'مؤرشف';
}

async function load(): Promise<void> {
  busy.value = true;
  try {
    const [loadedProducts, loadedImages, units, catalog] = await Promise.all([
      api.listProducts(filter.value),
      listProductImages(),
      // A session without the inventory read still searches by name and code.
      listAllProductUnits().catch(() => []),
      // Quantities for the rows, in the same one read the shelf uses.
      posCatalog().catch(() => null),
    ]);
    onHandById.value = new Map((catalog?.products ?? []).map((each) => [each.id, each.onHand]));
    products.value = loadedProducts;
    images.value = loadedImages;
    const byProduct = new Map<string, string[]>();
    for (const unit of units) {
      const list = byProduct.get(unit.productId) ?? [];
      if (unit.imei) list.push(unit.imei);
      if (unit.imei2) list.push(unit.imei2);
      byProduct.set(unit.productId, list);
    }
    serialsByProduct.value = byProduct;
    error.value = '';
    maybeOpenRequestedEdit();
  } catch (err) {
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

function openImagePicker(product: Product): void {
  if (product.status !== 'active') return;
  pickingProduct.value = product;
  if (fileInput.value) {
    fileInput.value.value = '';
    fileInput.value.click();
  }
}

async function onPickImageFile(ev: Event): Promise<void> {
  const input = ev.target as HTMLInputElement | null;
  const file = input?.files?.[0];
  const target = pickingProduct.value;
  pickingProduct.value = null;
  if (!file || !target) return;
  error.value = '';
  notice.value = '';
  try {
    const dataUrl = await shrinkImageFile(file);
    const saved = await setProductImage(target.id, dataUrl);
    images.value = [
      ...images.value.filter((img) => img.productId !== target.id),
      saved,
    ];
    const kb = approxKilobytes(saved.dataUrl);
    notice.value = `اتحفظت صورة «${target.name}» (${kb} ك.ب)`;
  } catch (err) {
    error.value = describeError(err);
  }
}

async function deleteImage(product: Product): Promise<void> {
  error.value = '';
  notice.value = '';
  try {
    await removeProductImage(product.id);
    images.value = images.value.filter((img) => img.productId !== product.id);
    notice.value = 'اتشالت الصورة، والصنف رجع بالأيقونة';
  } catch (err) {
    error.value = describeError(err);
  }
}


/**
 * Parse the price field.
 *
 * Empty means unset. A value is read as pounds and piastres, because that is
 * what an operator types; the wire format stays minor units.
 */
function parsePrice(): number | null {
  const raw = formPriceMinor.value.trim();
  if (raw === '') return null;
  const pounds = Number(raw);
  if (!Number.isFinite(pounds) || pounds < 0) return null;
  return Math.round(pounds * 100);
}

function resetForm(): void {
  editingId.value = null;
  formName.value = '';
  formDisposition.value = 'quantity';
  formBarcode.value = '';
  formPriceMinor.value = '';
  formCategory.value = '';
  position.value = null;
  positionProblem.value = '';
  formQuantity.value = '';
  formUnitCost.value = '';
  formSupplierId.value = null;
  formSupplier.value = null;
  formReason.value = '';
  formBrandId.value = '';
  formModel.value = '';
  formDeviceType.value = '';
  formStorageGb.value = '';
  formRamGb.value = '';
  originalPriceMinor.value = null;
}

/** The shelf asked for this product's edit; open it once the list is here. */
function maybeOpenRequestedEdit(): void {
  const id = props.openEditId;
  if (!id || editingId.value === id) return;
  const product = products.value.find((each) => each.id === id && each.status === 'active');
  if (product !== undefined) startEdit(product);
}
watch(() => props.openEditNonce, maybeOpenRequestedEdit);

function startEdit(product: Product): void {
  editingId.value = product.id;
  formName.value = product.name;
  formDisposition.value = product.disposition;
  formBarcode.value = product.barcode ?? '';
  // Null must render as an empty field, not as "0.00", or the operator would
  // save a free price onto a product that simply had none.
  formPriceMinor.value =
    product.salePriceMinor === null ? '' : moneyInputValue(product.salePriceMinor);
  formCategory.value = product.categoryId ?? '';
  position.value = null;
  positionProblem.value = '';
  formQuantity.value = '';
  formUnitCost.value = '';
  formSupplierId.value = null;
  formSupplier.value = null;
  formReason.value = '';
  formBrandId.value = '';
  formModel.value = '';
  formDeviceType.value = '';
  formStorageGb.value = '';
  formRamGb.value = '';
  originalPriceMinor.value = product.salePriceMinor;
  void loadPosition(product.id);
}

/**
 * Read quantity, wholesale cost and merchant for the edit (`0060`). The cost
 * read can be refused (fresh password owed); that shuts the stock fields, it
 * does not shut the whole edit.
 */
async function revealPosition(): Promise<void> {
  const id = editingId.value;
  if (id === null) return;
  positionProblem.value = '';
  // Owner PIN/biometric once: it opens the figures and the same approval
  // is spent by the save — no password wall, no second PIN.
  const approved = await requestOwnerApproval(`عرض وتعديل مخزون «${formName.value}»`, {
    kind: 'stock_owner_edit',
    target: id,
  });
  if (approved) await loadPosition(id);
}

async function loadPosition(productId: string): Promise<void> {
  try {
    const pos = await getPosition(productId);
    if (editingId.value !== productId) return;
    position.value = pos;
    formQuantity.value = String(pos.quantity);
    const unitCost = positionUnitCostMinor.value;
    formUnitCost.value = unitCost === null ? '' : moneyInputValue(unitCost);
    formSupplierId.value = pos.supplierId;
    formBrandId.value = pos.brandId ?? '';
    formModel.value = pos.model ?? '';
    formDeviceType.value = pos.deviceType ?? '';
    formStorageGb.value = pos.storageGb === null || pos.storageGb === undefined ? '' : String(pos.storageGb);
    formRamGb.value = pos.ramGb === null || pos.ramGb === undefined ? '' : String(pos.ramGb);
    if (brands.value.length === 0) brands.value = await listBrands().catch(() => []);
    if (pos.salePriceMinor !== null && formPriceMinor.value === '') {
      formPriceMinor.value = moneyInputValue(pos.salePriceMinor);
    }
  } catch (err) {
    if (editingId.value !== productId) return;
    positionProblem.value = describeError(err);
  }
}

async function generateEditShopCode(): Promise<void> {
  error.value = '';
  try {
    formBarcode.value = await api.nextShopCode();
  } catch (err) {
    error.value = describeError(err);
  }
}

async function submit(): Promise<void> {
  // The form edits an existing product only. Adding one is «صنف جديد»
  // (ADR-018 §3), which knows the category kind and the shop code.
  if (editingId.value === null) return;
  const productId = editingId.value;
  const price = parsePrice();
  if (price === null && formPriceMinor.value.trim() !== '') {
    error.value = 'السعر المدخل غير صالح.';
    return;
  }

  // What the owner-edit half (`0060`) would change. A sale-price change is
  // an owner edit like quantity, cost and merchant — setting it, changing
  // it or clearing it all spend the owner's PIN and carry a reason. Only a
  // purely descriptive edit (name, type, barcode, category) stays routine.
  const pos = position.value;
  const priceChanged = price !== originalPriceMinor.value;
  let quantity: number | null = null;
  let unitCostMinor: number | null = null;
  let quantityChanged = false;
  let costChanged = false;
  let supplierChanged = false;
  if (pos !== null) {
    quantity = parseCount(formQuantity.value);
    if (quantity === null) {
      error.value = 'الكمية لازم تكون عدد صحيح (صفر أو أكتر).';
      return;
    }
    unitCostMinor = formUnitCost.value.trim() === '' ? null : parseMoney(formUnitCost.value);
    if (formUnitCost.value.trim() !== '' && unitCostMinor === null) {
      error.value = 'سعر الجملة مش رقم صحيح.';
      return;
    }
    quantityChanged = quantity !== pos.quantity;
    costChanged = unitCostMinor !== null && unitCostMinor !== positionUnitCostMinor.value;
    supplierChanged = formSupplierId.value !== pos.supplierId;
  }
  const phoneChanged =
    pos !== null &&
    isPhone.value &&
    (formBrandId.value !== (pos.brandId ?? '') ||
      formModel.value.trim() !== (pos.model ?? '') ||
      formDeviceType.value !== (pos.deviceType ?? '') ||
      formStorageGb.value !== (pos.storageGb == null ? '' : String(pos.storageGb)) ||
      formRamGb.value !== (pos.ramGb == null ? '' : String(pos.ramGb)));
  const ownerEdit =
    quantityChanged || costChanged || supplierChanged || priceChanged || phoneChanged;
  if (ownerEdit && pos === null) {
    error.value =
      'تغيير الكمية أو سعر الجملة أو سعر البيع أو التاجر محتاج قراءة المخزون الأول — جدّد كلمة السر وحاول تاني.';
    return;
  }
  if (ownerEdit && formReason.value.trim() === '') {
    error.value =
      'اكتب سبب التعديل: تغيير الكمية أو سعر الجملة أو سعر البيع أو التاجر لازم له سبب.';
    return;
  }

  const barcode = formBarcode.value.trim() === '' ? null : formBarcode.value.trim();
  const categoryId = formCategory.value === '' ? null : formCategory.value;
  busy.value = true;
  try {
    if (ownerEdit) {
      // ONE save: descriptive fields ride in the same backend transaction
      // as quantity, cost, price and merchant, PIN spent inside it. A
      // refused barcode rolls the money back with the name.
      const outcome = await withOwnerApproval(
        () =>
          ownerEditStock(productId, {
            quantity: quantityChanged ? quantity : null,
            unitCostMinor: costChanged ? unitCostMinor : null,
            salePriceMinor: priceChanged ? price : null,
            clearSalePrice: priceChanged && price === null,
            supplierId: supplierChanged ? formSupplierId.value : null,
            clearSupplier: supplierChanged && formSupplierId.value === null,
            reason: formReason.value.trim(),
            name: formName.value,
            disposition: formDisposition.value,
            barcode,
            clearBarcode: barcode === null,
            categoryId,
            clearCategory: categoryId === null,
            phone: phoneChanged
              ? {
                  brandId: formBrandId.value === '' ? null : formBrandId.value,
                  model: formModel.value.trim() === '' ? null : formModel.value.trim(),
                  deviceType: formDeviceType.value === '' ? null : formDeviceType.value,
                  storageGb: formStorageGb.value.trim() === '' ? null : Number(formStorageGb.value),
                  ramGb: formRamGb.value.trim() === '' ? null : Number(formRamGb.value),
                }
              : null,
          }),
        `تعديل مخزون «${formName.value}»`,
        { kind: 'stock_owner_edit', target: productId }
      );
      if (outcome.status === 'cancelled') return;
      error.value = '';
      const savedName = outcome.value.name;
      resetForm();
      toast(`اتحفظ تعديل «${savedName}»`, 'ok');
    } else {
      const updated = await api.updateProduct(productId, {
        name: formName.value,
        disposition: formDisposition.value,
        barcode,
        clearBarcode: barcode === null,
        categoryId,
        clearCategory: categoryId === null,
      });
      error.value = '';
      resetForm();
      toast(`اتحفظ تعديل «${updated.name}»`, 'ok');
    }
    emit('changed');
    await load();
  } catch (err) {
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

async function toggleArchive(product: Product): Promise<void> {
  busy.value = true;
  try {
    await api.setProductArchived(product.id, product.status === 'active');
    error.value = '';
    if (editingId.value === product.id) resetForm();
    await load();
  } catch (err) {
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

/**
 * ما في الشاشة، مفلتر بالبحث الحالي.
 *
 * البحث محلي عشان يبان فورًا مع كل حرف؛ 「Enter」 بس هو اللي بيروح للسيرفر
 * (باركود صنف مش في القائمة الحالية، أو صنف مؤرشف).
 */
const shownProducts = computed(() => {
  const searched = filterProducts(products.value, search.value, serialsByProduct.value);
  const filtered = filterByCategory(searched, categoryFilter.value, categories.value);
  return sortProducts(filtered, sortBy.value, onHandById.value, categoryLabel);
});

/**
 * Search/sort run over everything; only the rows in the DOM are capped,
 * «اعرض … كمان» widens the window (the sales screen's 150 pattern).
 */
const productLimit = ref(LIST_PAGE);
watch([search, categoryFilter, sortBy, filter], () => {
  productLimit.value = LIST_PAGE;
});
const visibleProducts = computed(() => windowOf(shownProducts.value, productLimit.value));

/** What the list is doing right now, said out loud above it. */
const sortAnnouncement = computed(() => {
  const category =
    categoryFilter.value === ''
      ? ''
      : categoryFilter.value === 'none'
        ? ' · من غير تصنيف بس'
        : ` · تصنيف ${categoryOptions.value.find((c) => c.id === categoryFilter.value)?.label ?? ''} بس`;
  return `الترتيب الحالي: ${CATALOG_SORT_LABELS[sortBy.value]}${category} · ${shownProducts.value.length} صنف`;
});

/**
 * Enter: لو مفيش نتيجة محلية، اسأل السيرفر عن باركود مطابق بالظبط.
 *
 * No camera and no decoder here: barcode capture is BLOCKED (`ADR-008`), and a
 * value the operator types needs neither.
 */
async function searchNow(): Promise<void> {
  const needle = search.value.trim();
  if (needle === '') {
    await load();
    return;
  }
  if (shownProducts.value.length > 0) return;
  if (digitsOf(needle) === '') return;
  busy.value = true;
  try {
    const found = await api.findProductByBarcode(needle);
    products.value = [found];
    error.value = '';
  } catch {
    // مفيش باركود مطابق: الرسالة اللي فوق الجدول أوضح من خطأ سيرفر هنا.
    error.value = '';
  } finally {
    busy.value = false;
  }
}

/** The camera beside the search box reads one code and searches for it. */
function onSearchScan(reading: ScanReading): void {
  search.value = reading.raw;
  void searchNow();
}

/** One reading into the edit form's barcode box — no search, nothing submitted. */
function onFormBarcodeScan(reading: ScanReading): void {
  formBarcode.value = reading.raw;
}

function clearSearch(): void {
  search.value = '';
  void load();
}

function changeFilter(next: ProductStatus): void {
  filter.value = next;
  void load();
}

onMounted(() => {
  void load();
  void loadCategories();
});
</script>

<template>
  <section class="catalog">
    <h2 class="catalog-title">المنتجات</h2>

    <!-- Filter -->
    <div class="row">
      <button
        type="button"
        :class="{ active: filter === 'active' }"
        @click="changeFilter('active')"
      >
        النشطة
      </button>
      <button
        type="button"
        :class="{ active: filter === 'archived' }"
        @click="changeFilter('archived')"
      >
        المؤرشفة
      </button>
    </div>

    <!-- شيء واحد للبحث: الاسم، الكود، أو السيريال — فوري مع كل حرف -->
    <form class="row" data-catalog-search @submit.prevent="searchNow">
      <input
        v-model="search"
        class="grow"
        type="search"
        placeholder="ابحث بالاسم أو الكود/الباركود أو سيريال الجهاز"
        autocomplete="off"
        aria-label="بحث في المخزن"
        data-catalog-search-input
      />
      <CameraScanButton :compact="true" data-catalog-search-scan @scan="onSearchScan" />
      <button type="submit" :disabled="busy" data-catalog-search-go>بحث</button>
      <button type="button" data-catalog-search-clear @click="clearSearch">مسح</button>
    </form>

    <!-- ترتيب المخزن وفلترته: شرائح واضحة بضغطة واحدة، والترتيب الحالي معلن -->
    <div class="sort-bar" data-catalog-sort-bar>
      <span class="sort-label">رتّب المخزن:</span>
      <div class="chips" role="group" aria-label="ترتيب المخزن">
        <button
          v-for="[value, label] in sortOptions"
          :key="value"
          type="button"
          class="chip"
          :class="{ on: sortBy === value }"
          :aria-pressed="sortBy === value"
          :data-catalog-sort="value"
          @click="sortBy = value"
        >
          {{ label }}
        </button>
      </div>
      <label class="sort-label">
        التصنيف:
        <select v-model="categoryFilter" data-catalog-category-filter aria-label="فلترة حسب التصنيف">
          <option value="">الكل</option>
          <option v-for="cat in categoryOptions" :key="cat.id" :value="cat.id">{{ cat.label }}</option>
          <option value="none">من غير تصنيف</option>
        </select>
      </label>
    </div>
    <p class="hint" aria-live="polite" data-catalog-sort-announce>{{ sortAnnouncement }}</p>
    <p v-if="search.trim() !== ''" class="hint" data-catalog-search-count>
      {{ shownProducts.length === 0 ? 'مفيش نتايج مطابقة.' : `${shownProducts.length} من ${products.length}` }}
    </p>

    <!-- التعديل في نافذة: الفورم كان بيتفتح فوق الجدول وبرّه الشاشة، فكان بيبان
         كأن زر «تعديل» مش شغّال. -->
    <p v-if="editingId === null" class="hint">
      الإضافة من «صنف جديد» أو «استلام فاتورة». ودوس «تعديل» على أي صنف عشان تغيّر كميته أو سعر جملته أو تاجره أو سعر بيعه.
    </p>

    <Modal
      v-if="editingId !== null"
      title="تعديل صنف"
      :sub="formName"
      size="md"
      @close="resetForm"
    >
      <form id="catalog-edit-form" class="panel-form" data-catalog-edit-form @submit.prevent="submit">
        <label class="field">
          <span>الاسم</span>
          <input v-model="formName" required autocomplete="off" data-autofocus data-edit-name />
        </label>

        <!-- الكمية وسعر الجملة وسعر البيع والتاجر: كلها ظاهرة، تعديل المالك بـPIN وسبب -->
        <div data-edit-stock>
          <p v-if="position !== null" class="hint" data-edit-position>
            الكمية دلوقتي: <b class="num">{{ num(position.quantity) }}</b> قطعة
            <template v-if="position.registeredUnitCount > 0">
              · منهم <b class="num">{{ num(position.registeredUnitCount) }}</b> برقم IMEI
            </template>
          </p>
          <div v-else-if="positionProblem !== ''" class="reveal-row" data-edit-position-problem>
            <button type="button" class="btn primary sm" data-edit-reveal @click="revealPosition">
              اعرض الكمية والأسعار
            </button>
            <span class="hint">دوس الزرار واكّد ببصمتك أو الـPIN عشان تشوف الكمية وسعر الجملة وتعدّلهم.</span>
          </div>
          <div class="stock-grid">
            <label class="field">
              <span>الكمية</span>
              <input v-model="formQuantity" inputmode="numeric" autocomplete="off" :disabled="position === null" data-edit-quantity />
            </label>
            <label class="field">
              <span>سعر الجملة للوحدة — {{ moneyUnitWord() }}</span>
              <input v-model="formUnitCost" inputmode="decimal" autocomplete="off" :disabled="position === null" data-edit-unit-cost />
            </label>
            <label class="field">
              <span>سعر البيع — {{ moneyUnitWord() }}</span>
              <input v-model="formPriceMinor" inputmode="decimal" autocomplete="off" placeholder="فاضي = لسه مش متحدد" data-edit-price />
            </label>
          </div>
          <div class="edit-grid">
            <div class="field">
              <span>التاجر</span>
              <SupplierPicker
                variant="dropdown"
                :model-value="formSupplierId"
                @update:model-value="formSupplierId = $event"
                @change="formSupplier = $event"
              />
            </div>
            <label class="field">
              <span>سبب التعديل</span>
              <input v-model="formReason" autocomplete="off" placeholder="مثال: فرق جرد / تصحيح سعر شراء" data-edit-reason />
            </label>
          </div>
        </div>

        <div v-if="isPhone" class="edit-grid" data-edit-phone>
          <label class="field">
            <span>الشركة</span>
            <select v-model="formBrandId" data-edit-brand>
              <option value="">من غير شركة</option>
              <option v-for="b in brands" :key="b.id" :value="b.id">{{ b.name }}</option>
            </select>
          </label>
          <label class="field">
            <span>الموديل</span>
            <input v-model="formModel" autocomplete="off" data-edit-model />
          </label>
          <label class="field">
            <span>نوع الجهاز</span>
            <select v-model="formDeviceType" data-edit-device-type>
              <option value="">—</option>
              <option value="touch">تاتش</option>
              <option value="keypad">زراير</option>
            </select>
          </label>
          <label class="field">
            <span>المساحة (GB)</span>
            <input v-model="formStorageGb" inputmode="numeric" autocomplete="off" data-edit-storage />
          </label>
          <label class="field">
            <span>الرام (GB)</span>
            <input v-model="formRamGb" inputmode="numeric" autocomplete="off" data-edit-ram />
          </label>
        </div>

        <div class="edit-grid">
          <label class="field" data-edit-disposition>
            <span>النوع</span>
            <select v-model="formDisposition">
              <option value="quantity">كمّي</option>
              <option value="serialized">مسلسّل (IMEI)</option>
              <option value="one_off">قطعة تُباع مرة واحدة</option>
            </select>
          </label>
          <label class="field" data-edit-category>
            <span>التصنيف</span>
            <select v-model="formCategory">
              <option value="">من غير تصنيف</option>
              <option v-for="c in categoryOptions" :key="c.id" :value="c.id">{{ c.label }}</option>
            </select>
          </label>
        </div>

        <label class="field">
          <span>الباركود (اختياري)</span>
          <div class="row" style="margin-bottom: 0">
            <input v-model="formBarcode" class="grow" dir="ltr" autocomplete="off" data-edit-barcode />
            <CameraScanButton :compact="true" data-edit-barcode-scan @scan="onFormBarcodeScan" />
            <button type="button" data-edit-generate-barcode title="اعمل كود EAN-13 للمحل يبدأ بـ 2" @click="generateEditShopCode">
              اعمل كود للمحل
            </button>
          </div>
        </label>

        <p v-if="error" class="error" role="alert">{{ error }}</p>
      </form>

      <template #foot>
        <button type="submit" form="catalog-edit-form" :disabled="busy" data-edit-save>حفظ</button>
        <button type="button" class="ghost" @click="resetForm">إلغاء</button>
      </template>
    </Modal>

    <!-- List -->
    <p v-if="shownProducts.length === 0 && !busy" class="hint" data-catalog-empty>
      {{ products.length === 0 ? 'لا توجد منتجات.' : 'مفيش صنف مطابق للبحث.' }}
    </p>

    <input
      id="img-file"
      ref="fileInput"
      type="file"
      accept="image/*"
      hidden
      @change="onPickImageFile"
    />

    <p v-if="notice" class="notice" role="status">{{ notice }}</p>

    <ul class="list">
      <li v-for="product in visibleProducts" :key="product.id" class="item">
        <div style="display: flex; align-items: center; gap: 10px; min-width: 0; flex: 1">
          <button
            v-if="product.status === 'active'"
            type="button"
            class="pic"
            :class="{ has: !!imageMap[product.id] }"
            data-act="imgPick"
            :data-id="product.id"
            :title="imageMap[product.id] ? 'غيّر صورة الصنف' : 'ضيف صورة للصنف (اختياري)'"
            @click="openImagePicker(product)"
          >
            <img v-if="imageMap[product.id]" :src="imageMap[product.id]!.dataUrl" alt="" loading="lazy" decoding="async" />
            <Icon v-else :name="productIcon(product)" />
            <span class="cam"><Icon name="camera" /></span>
          </button>
          <span
            v-else
            class="pic"
            :class="{ has: !!imageMap[product.id] }"
          >
            <img v-if="imageMap[product.id]" :src="imageMap[product.id]!.dataUrl" alt="" loading="lazy" decoding="async" />

            <Icon v-else :name="productIcon(product)" />
          </span>
          <button
            v-if="product.status === 'active' && imageMap[product.id]"
            type="button"
            class="icon-btn xs"
            data-act="imgDel"
            :data-id="product.id"
            title="شيل الصورة"
            @click="deleteImage(product)"
          >
            <Icon name="x" :size="12" />
          </button>
          <div class="item-main">
            <span class="item-name">{{ product.name }}</span>
            <span class="hint">
              {{ dispositionLabel(product.disposition) }} · {{ categoryLabel(product) }} ·
              {{ priceLabel(product) }} · {{ statusLabel(product.status) }}
            </span>
            <span class="hint qty-line" :data-product-qty="product.id">
              الكمية: <b class="num">{{ num(onHandById.get(product.id) ?? 0) }}</b> قطعة
            </span>
            <span v-if="product.barcode" class="hint">{{ product.barcode }}</span>
          </div>
        </div>
        <div class="row">
          <button
            v-if="product.status === 'active'"
            type="button"
            :data-product-label="product.id"
            title="طباعة ملصق باركود للصنف"
            @click="emit('print-label', product.id)"
          >
            ملصق
          </button>
          <button
            v-if="product.status === 'active'"
            type="button"
            class="btn sm soft"
            :data-receive-product="product.id"
            title="استلام كمية جديدة من الصنف ده"
            @click="emit('receive', product.id)"
          >
            <Icon name="plus" :size="12" /> مخزون
          </button>
          <button
            type="button"
            :data-edit-product="product.id"
            :disabled="busy || product.status !== 'active'"
            @click="startEdit(product)"
          >
            تعديل
          </button>
          <button type="button" :disabled="busy" @click="toggleArchive(product)">
            {{ product.status === 'active' ? 'أرشفة' : 'إرجاع' }}
          </button>
        </div>
      </li>
    </ul>

    <button
      v-if="shownProducts.length > visibleProducts.length"
      type="button"
      class="btn ghost sv-more"
      data-catalog-more
      @click="productLimit += LIST_PAGE"
    >
      اعرض {{ num(Math.min(LIST_PAGE, hiddenCount(shownProducts.length, visibleProducts.length))) }} صنف كمان (فاضل {{ num(hiddenCount(shownProducts.length, visibleProducts.length)) }})
    </button>

    <p v-if="error" class="error" role="alert">{{ error }}</p>
  </section>

    <!-- The password the backend demands, asked for where the operator is. -->
    <Modal v-if="reauthOpen" title="تأكيد الهوية" :sub="reauthSub" size="sm" @close="cancelReauth">
      <form class="stack" @submit.prevent="confirmReauth">
        <div class="field">
          <label for="catalog-reauth-password">كلمة مرور المدير</label>
          <input
            id="catalog-reauth-password"
            v-model="reauthPassword"
            type="password"
            autocomplete="current-password"
            data-autofocus
          />
        </div>
        <div class="err-msg" role="alert">{{ reauthError }}</div>
      </form>
      <template #foot>
        <button type="button" class="btn primary" :disabled="reauthBusy" @click="confirmReauth">
          تأكيد
        </button>
        <button type="button" class="btn ghost" :disabled="reauthBusy" @click="cancelReauth">
          إلغاء
        </button>
      </template>
    </Modal>
</template>

<style scoped>
/* Minimal on purpose, matching App.vue. Visual design is a later slice. */
.catalog {
  margin-top: 1.5rem;
  padding-top: 1.25rem;
  border-top: 1px solid #ddd;
}
.catalog-title {
  font-size: 1.05rem;
  margin: 0 0 0.75rem;
}
.row {
  display: flex;
  gap: 0.5rem;
  margin-bottom: 0.75rem;
  align-items: center;
}
.row button.active {
  font-weight: 700;
}
.grow {
  flex: 1;
}
.panel-form {
  display: grid;
  gap: 12px;
}
.reveal-row {
  display: flex;
  align-items: center;
  justify-content: flex-start;
  gap: 10px;
  margin: 0 0 10px;
}
.reveal-row button { flex: none; }
.stock-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 10px;
}
.edit-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}
@media (max-width: 640px) {
  .stock-grid, .edit-grid { grid-template-columns: 1fr; }
}
.list {
  list-style: none;
  margin: 0;
  padding: 0;
}
.item {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 0.75rem;
  padding: 0.6rem 0;
  border-bottom: 1px solid #eee;
}
.item-main {
  display: flex;
  flex-direction: column;
}
.item-name {
  font-weight: 600;
}
.choice-field {
  min-inline-size: 0;
  border: 0;
  padding: 0;
}
.choice-row {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2, 0.5rem);
}
.sort-label {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 0.85rem;
  font-weight: 600;
  color: var(--text-2);
  white-space: nowrap;
}
.sort-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
  margin-top: 10px;
}
.sort-label select {
  min-height: 36px;
  border: 1px solid var(--border);
  border-radius: var(--r-s);
  background: var(--surface);
  color: var(--text);
  font: inherit;
}
.qty-line b {
  color: var(--text);
}
.choice-row button[aria-pressed="true"] {
  outline: 2px solid currentColor;
  outline-offset: 2px;
}
</style>
