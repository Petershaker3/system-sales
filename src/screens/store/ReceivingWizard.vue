<script setup lang="ts">
// «استلام فاتورة» — the one door stock comes in through (`0060`).
//
// Step 1 asks what is arriving, in three equal cards: بضاعة جديدة (a merchant's
// invoice), موبايل مستعمل (one used handset, its own modal), تسويات (the shelf
// count is wrong). A small «رصيد أول المدة» link under them is the fourth,
// rare door. The invoice step is the merchant's paper as the shopkeeper reads
// it: who, which invoice, the lines, the total, what was paid and what is left
// owed — saved once, atomically, however many lines it has. A single item is
// simply a one-line invoice through the same flow.
//
// The half-typed invoice is kept as a local draft: closing the wizard to serve
// a customer must not lose twenty typed lines. It is cleared on save, and only
// on save.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';

import { listBrands, type BrandEntry } from '../../api/brands';
import { listCategories, type CategoryEntry } from '../../api/categories';
import { describeError } from '../../api/errors';
import {
  receiveDocument,
  reconcileStockCount,
  type ReceiveLineInput,
  type Supplier,
} from '../../api/inventory';
import { posCatalog, type PosProduct } from '../../api/pos';
import { withOwnerApproval } from '../../shell/approval';
import Icon from '../../ui/Icon.vue';
import InfoTip from '../../components/InfoTip.vue';
import Modal from '../../ui/Modal.vue';
import { money, moneyInputValue, moneyUnitWord, num, parseCount, parseMoney } from '../../ui/format';
import { toast } from '../../ui/toast';
import { isDeviceProduct } from './count-sheet';
import { purchaseDateProblem, referenceProblem } from './receiving';
import {
  addInvoiceLine,
  balanceMinor,
  duplicateImeis,
  EMPTY_DRAFT,
  invoicePieces,
  invoiceProblem,
  invoiceTotalMinor,
  lineTotalMinor,
  parseDraft,
  parseImeiList,
  resolvePaidMinor,
  serializeDraft,
  type InvoiceDraft,
  type InvoiceLine,
} from './receiving-invoice';
import {
  LOW_CONFIDENCE,
  applyEngineConfidence,
  matchOcrLines,
  ocrReviewProblem,
  parseInvoiceOcrDocument,
  patchOcrLine as patchOcrLineValue,
  type OcrLine,
} from './invoice-ocr';
import { extractPdfText } from './pdf-text';
import { pdfNeedsRendering, renderPdfPages } from './pdf-pages';
import {
  MAX_OCR_PAGES,
  OcrCancelled,
  ocrCanvasSize,
  ocrFileSelectionProblem,
  ocrImageDimensionProblem,
  recognizeInvoiceImages,
  type EngineLine,
  type OcrProgress,
} from './ocr-engine';
import SupplierPicker from './SupplierPicker.vue';

const props = defineProps<{
  /** A product a row handed over («+ مخزون»): the invoice opens on it. */
  initialProductId?: string | null;
  /** Open straight on a step instead of the menu (a row already said what). */
  initialStep?: 'menu' | 'invoice' | 'adjust';
  /** Whose draft this is: one operator's half-typed invoice, with its costs
   * and IMEIs, never surfaces for the next operator on a shared computer. */
  userId?: string | null;
}>();

const emit = defineEmits<{
  close: [];
  /** An invoice or a settlement was written; the shelves behind changed. */
  saved: [];
  /** «موبايل مستعمل»: the used-phone modal takes over. */
  'open-used': [];
}>();

const DRAFT_KEY = `mshop.receiving-invoice-draft.v1.${props.userId ?? 'shared'}`;

/** One identity per draft, kept until its save is known to have landed. */
function newRequestId(): string {
  return globalThis.crypto?.randomUUID?.() ?? `req-${Date.now()}-${Math.random()}`;
}

type Step = 'menu' | 'invoice' | 'adjust';
const step = ref<Step>(props.initialStep ?? 'menu');
const draft = ref<InvoiceDraft>({ ...EMPTY_DRAFT, lines: [] });
const restoredDraft = ref(false);
const busy = ref(false);
const error = ref('');

const products = ref<readonly PosProduct[]>([]);
const categories = ref<readonly CategoryEntry[]>([]);
const brands = ref<readonly BrandEntry[]>([]);
const chosenSupplier = ref<Supplier | null>(null);

const totalMinor = computed(() => invoiceTotalMinor(draft.value.lines));
const paidMinor = computed(() =>
  resolvePaidMinor(totalMinor.value, draft.value.payMode, draft.value.paidMinor)
);
const owedMinor = computed(() => balanceMinor(totalMinor.value, paidMinor.value));

// --- draft keeping ---------------------------------------------------------

function keepDraft(): void {
  try {
    if (draft.value.lines.length === 0 && draft.value.supplierId === null) {
      window.localStorage.removeItem(DRAFT_KEY);
    } else {
      window.localStorage.setItem(DRAFT_KEY, serializeDraft(draft.value));
    }
  } catch {
    // No storage: the draft simply does not survive closing, as before.
  }
}
watch(draft, keepDraft, { deep: true });

function clearDraft(): void {
  draft.value = { ...EMPTY_DRAFT, requestId: newRequestId(), lines: [] };
  // The merchant goes with the draft: keeping the picked one cached here
  // once attributed a «من غير تاجر» invoice to the cleared merchant.
  chosenSupplier.value = null;
  restoredDraft.value = false;
  try {
    window.localStorage.removeItem(DRAFT_KEY);
  } catch {
    // Nothing to clear.
  }
}

// --- the add-line form -----------------------------------------------------

const addSource = ref<'existing' | 'new'>('existing');
const search = ref('');
const picked = ref<PosProduct | null>(null);
const newKind = ref<'phone' | 'item'>('item');
const newName = ref('');
const newCategoryId = ref('');
const newBrandId = ref('');
const newModel = ref('');
const newDeviceType = ref<'touch' | 'keypad'>('touch');
const newStorage = ref('');
const newRam = ref('');
const qtyText = ref('');
const costText = ref('');
const priceText = ref('');
const imeiText = ref('');

const matches = computed<readonly PosProduct[]>(() => {
  const needle = search.value.trim().toLocaleLowerCase('ar');
  if (needle === '' || picked.value !== null) return [];
  return products.value
    .filter(
      (product) =>
        product.name.toLocaleLowerCase('ar').includes(needle) ||
        (product.barcode ?? '').toLowerCase().includes(needle)
    )
    .slice(0, 8);
});

const itemCategories = computed(() =>
  categories.value.filter((category) => category.kind === 'item' && !category.hidden)
);
const phoneCategoryId = computed(
  () => categories.value.find((category) => category.kind === 'phone' && !category.hidden)?.id ?? ''
);
const brandChoices = computed(() => brands.value.filter((brand) => !brand.hidden));

const addIsPhone = computed(() =>
  addSource.value === 'new'
    ? newKind.value === 'phone'
    : picked.value !== null && isDeviceProduct(picked.value)
);

function pickProduct(product: PosProduct): void {
  picked.value = product;
  search.value = product.name;
  void nextTick(() => document.querySelector<HTMLInputElement>('[data-wiz-qty]')?.focus());
}

function unpick(): void {
  picked.value = null;
  search.value = '';
}

let lineSeq = 0;
function readAddForm(): InvoiceLine | null {
  const quantity = parseCount(qtyText.value);
  if (quantity === null || quantity < 1) {
    error.value = 'اكتب الكمية: قطعة واحدة على الأقل.';
    return null;
  }
  const unitCostMinor = parseMoney(costText.value);
  if (unitCostMinor === null) {
    error.value = `اكتب سعر الجملة للوحدة (${moneyUnitWord()}).`;
    return null;
  }
  const salePriceMinor = priceText.value.trim() === '' ? null : parseMoney(priceText.value);
  if (priceText.value.trim() !== '' && salePriceMinor === null) {
    error.value = 'سعر البيع مش رقم صحيح، أو سيبه فاضي.';
    return null;
  }
  const duplicates = addIsPhone.value ? duplicateImeis(imeiText.value) : [];
  if (duplicates.length > 0) {
    error.value = `رقم IMEI مكرر: ${duplicates.join('، ')} — راجع الأرقام المدخلة.`;
    return null;
  }
  const imeis = addIsPhone.value ? parseImeiList(imeiText.value) : [];
  if (imeis.length > quantity) {
    error.value = 'عدد أرقام الـ IMEI أكبر من الكمية.';
    return null;
  }
  const base = {
    key: `line-${Date.now()}-${++lineSeq}`,
    quantity,
    unitCostMinor,
    salePriceMinor,
    imeis,
    categoryId: null,
    brandId: null,
    model: null,
    deviceType: null,
    storageGb: null,
    ramGb: null,
  } as const;

  if (addSource.value === 'existing') {
    if (picked.value === null) {
      error.value = 'اختار الصنف من البحث، أو دوس «صنف جديد».';
      return null;
    }
    return {
      ...base,
      source: 'existing',
      productId: picked.value.id,
      name: picked.value.name,
      isPhone: addIsPhone.value,
      // An existing product keeps its sale price; changing it is «تعديل»'s job,
      // so a price typed here is not silently dropped onto it.
      salePriceMinor: null,
    };
  }
  if (newKind.value === 'item') {
    const name = newName.value.trim();
    if (name === '') {
      error.value = 'اكتب اسم الصنف الجديد.';
      return null;
    }
    return {
      ...base,
      source: 'new-item',
      productId: null,
      name,
      isPhone: false,
      categoryId: newCategoryId.value === '' ? null : newCategoryId.value,
    };
  }
  const brand = brandChoices.value.find((each) => each.id === newBrandId.value);
  const model = newModel.value.trim();
  if (brand === undefined) {
    error.value = 'اختار شركة الموبايل.';
    return null;
  }
  if (model === '') {
    error.value = 'اكتب موديل الموبايل.';
    return null;
  }
  if (phoneCategoryId.value === '') {
    error.value = 'مفيش تصنيف موبايلات. ضيف واحد من الإعدادات.';
    return null;
  }
  const storageGb = newStorage.value.trim() === '' ? null : parseCount(newStorage.value);
  const ramGb = newRam.value.trim() === '' ? null : parseCount(newRam.value);
  if ((newStorage.value.trim() !== '' && storageGb === null) || (newRam.value.trim() !== '' && ramGb === null)) {
    error.value = 'المساحة والرام أرقام بس، أو سيبهم فاضيين.';
    return null;
  }
  return {
    ...base,
    source: 'new-phone',
    productId: null,
    name: [brand.name, model, storageGb === null ? '' : `${storageGb}GB`].filter(Boolean).join(' '),
    isPhone: true,
    categoryId: phoneCategoryId.value,
    brandId: brand.id,
    model,
    deviceType: newDeviceType.value,
    storageGb,
    ramGb,
  };
}

function addLine(): void {
  const line = readAddForm();
  if (line === null) return;
  const result = addInvoiceLine(draft.value.lines, line);
  draft.value = { ...draft.value, lines: result.lines };
  error.value = '';
  if (result.merged) {
    toast(`«${line.name}» موجود في الفاتورة — زوّدنا الكمية على نفس السطر`, 'info');
  } else if (result.duplicate) {
    toast(`«${line.name}» موجود بسعر جملة مختلف — اتضاف سطر لوحده`, 'info');
  }
  // The next line starts clean; the merchant and paper stay.
  unpick();
  newName.value = '';
  newModel.value = '';
  qtyText.value = '';
  costText.value = '';
  priceText.value = '';
  imeiText.value = '';
  void nextTick(() =>
    document.querySelector<HTMLInputElement>('[data-wiz-search]')?.focus()
  );
}

// --- paper invoice photo (ADR-063): OCR draft, reviewed, never auto-posted --
const ocrOpen = ref(false);
const ocrImages = ref<string[]>([]);
const ocrText = ref('');
const ocrLines = ref<OcrLine[]>([]);
const ocrNoNumber = ref(false);
const ocrSupplierName = ref('');
const ocrProgress = ref<OcrProgress | null>(null);
const ocrEngineLines = ref<EngineLine[]>([]);
/** Exact text the engine produced; confidence is bound to it (P1). */
const ocrEngineSourceText = ref<string | null>(null);
let ocrRun: { cancel: () => void } | null = null;

function invalidateEngineConfidence(): void {
  ocrEngineLines.value = [];
  ocrEngineSourceText.value = null;
}

const OCR_STATUS_AR: Record<string, string> = {
  'loading tesseract core': 'بيجهز محرك القراية',
  'initializing tesseract': 'بيجهز محرك القراية',
  'loading language traineddata': 'بيحمل العربي والإنجليزي',
  'initializing api': 'بيجهز محرك القراية',
  'recognizing text': 'بيقرأ الفاتورة',
};

async function runOcrEngine(images: string[]): Promise<void> {
  if (images.length === 0) return;
  ocrRun?.cancel();
  invalidateEngineConfidence();
  const run = recognizeInvoiceImages(images, (progress) => {
    if (ocrRun === run) ocrProgress.value = progress;
  });
  ocrRun = run;
  ocrProgress.value = { status: 'loading tesseract core', progress: 0, page: 1, pages: images.length };
  try {
    const pages = await run.promise;
    if (ocrRun !== run) return; // cancelled/superseded: apply nothing
    ocrEngineLines.value = pages.flatMap((page) => page.lines);
    ocrText.value = pages.map((page) => page.text.trim()).filter(Boolean).join('\n\f\n');
    ocrEngineSourceText.value = ocrText.value;
    readOcrText();
    if (ocrLines.value.length === 0) {
      error.value = 'المحرك ما لقاش سطور واضحة — راجع الصورة أو اكتب السطور يدويًا جنبها.';
    }
  } catch (err) {
    if (!(err instanceof OcrCancelled)) {
      // Failure never blocks receiving: manual paste beside the photo.
      error.value = 'قراية الصورة فشلت — اكتب أو الصق سطور الفاتورة يدويًا جنب الصورة.';
    }
  } finally {
    if (ocrRun === run) { ocrRun = null; ocrProgress.value = null; }
  }
}

function cancelOcrEngine(): void {
  ocrRun?.cancel();
  ocrRun = null;
  ocrProgress.value = null;
}

/** Closing the screen cancels OCR and frees its images/text (P1). */
function closeWizard(): void {
  cancelOcrEngine();
  ocrImages.value = [];
  ocrEngineLines.value = [];
  ocrEngineSourceText.value = null;
  emit('close');
}
onBeforeUnmount(() => {
  cancelOcrEngine();
  ocrImages.value = [];
  ocrEngineLines.value = [];
  ocrEngineSourceText.value = null;
});

/** Decode one picked image, enforce pixel limits, store a capped copy. */
async function prepareOcrImage(file: File): Promise<string> {
  const url = URL.createObjectURL(file);
  const img = new Image();
  try {
    await new Promise<void>((resolve, reject) => {
      img.onload = () => resolve();
      img.onerror = () => reject(new Error('image-load-failed'));
      img.src = url;
    });
    const problem = ocrImageDimensionProblem(img.naturalWidth, img.naturalHeight);
    if (problem !== '') throw new Error(problem);
    const { width, height } = ocrCanvasSize(img.naturalWidth, img.naturalHeight);
    const canvas = document.createElement('canvas');
    try {
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext('2d');
      if (!ctx) throw new Error('الصورة ما اتجهزتش — جرّب صورة تانية.');
      ctx.fillStyle = '#fff';
      ctx.fillRect(0, 0, width, height);
      ctx.drawImage(img, 0, 0, width, height);
      return canvas.toDataURL('image/jpeg', 0.92);
    } finally {
      canvas.width = 0;
      canvas.height = 0;
    }
  } finally {
    img.onload = null;
    img.onerror = null;
    img.src = '';
    URL.revokeObjectURL(url);
  }
}

async function onOcrImage(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement;
  const files = [...(input.files ?? [])];
  input.value = ''; // same file can be re-picked; FileList freed
  if (files.length === 0) return;
  const problem = ocrFileSelectionProblem(files, ocrImages.value.length);
  if (problem !== '') { error.value = problem; return; }
  const newImages: string[] = [];
  for (const file of files) {
    if (file.type === 'application/pdf' || file.name.toLowerCase().endsWith('.pdf')) {
      let text = '';
      try {
        text = await extractPdfText(file);
      } catch {
        error.value = 'الـPDF كبير أو نصه ضخم — قسّمه أو صوّر صفحاته.';
        continue;
      }
      if (text) {
        // PDF/manual text is a different source: no engine confidence.
        invalidateEngineConfidence();
        ocrText.value = [ocrText.value, text].filter(Boolean).join('\n\f\n');
        readOcrText();
      }
      if (pdfNeedsRendering(text, ocrLines.value.length)) {
        const room = MAX_OCR_PAGES - ocrImages.value.length - newImages.length;
        if (room <= 0) {
          error.value = `وصلت لأقصى عدد صفحات (${MAX_OCR_PAGES}) — كمّل بالصفحات دي الأول.`;
          continue;
        }
        try {
          const rendered = await renderPdfPages(file, room);
          newImages.push(...rendered.pages);
          if (rendered.pages.length === 0) error.value = 'الـPDF ما اتقراش — جرّب تصوير صفحاته.';
          else if (rendered.truncated) {
            error.value = `الـPDF فيه ${rendered.totalPages} صفحة — اتقرأ أول ${rendered.pages.length} بس.`;
          }
        } catch {
          error.value = 'الـPDF ما اتعرضش أو كبير زيادة — جرّب تصوير صفحاته أو الصق نص القراءة.';
        }
      }
    } else {
      try {
        newImages.push(await prepareOcrImage(file));
      } catch (err) {
        error.value = err instanceof Error && /[\u0600-\u06FF]/.test(err.message)
          ? err.message
          : 'الصورة ما اتقرتش — جرّب صورة تانية.';
      }
    }
  }
  if (newImages.length > 0) {
    ocrImages.value = [...ocrImages.value, ...newImages].slice(0, MAX_OCR_PAGES);
    void runOcrEngine(ocrImages.value);
  }
}

function readOcrText(): void {
  const doc = parseInvoiceOcrDocument(ocrText.value);
  const parsed = ocrEngineLines.value.length > 0
    ? applyEngineConfidence(
      doc.lines, ocrEngineLines.value, ocrEngineSourceText.value, ocrText.value,
    )
    : doc.lines;
  ocrLines.value = matchOcrLines(
    parsed,
    products.value.map((p) => ({ id: p.id, name: p.name, barcode: p.barcode ?? null })),
  );
  // Header fields fill only empty boxes; the owner still reviews them,
  // and picks the merchant himself (a read name is not a merchant id).
  if (doc.header.documentRef && draft.value.documentRef.trim() === '') {
    draft.value = { ...draft.value, documentRef: doc.header.documentRef };
    ocrNoNumber.value = false;
  }
  if (doc.header.purchaseDate && draft.value.purchaseDate.trim() === '') {
    draft.value = { ...draft.value, purchaseDate: doc.header.purchaseDate };
  }
  ocrSupplierName.value = doc.header.supplierName ?? '';
  error.value = doc.header.headerConflict
    ? 'الصفحات فيها أكتر من رقم فاتورة — راجع إنها فاتورة واحدة قبل الحفظ.'
    : ocrLines.value.length === 0
      ? 'مفيش سطور مقروءة — راجع النص أو اكتب السطور يدويًا جنب الصورة.'
      : '';
}

function patchOcrLine(key: string, patch: Partial<OcrLine>): void {
  // Content edits reset reviewed inside the helper (review P1).
  ocrLines.value = patchOcrLineValue(ocrLines.value, key, patch);
}

/** Reviewed OCR lines join this invoice; saving stays the ordinary path. */
function acceptOcrLines(): void {
  const problem = ocrReviewProblem(ocrLines.value);
  if (problem !== '') { error.value = problem; return; }
  if (draft.value.documentRef.trim() === '' && !ocrNoNumber.value) {
    error.value = 'اكتب رقم فاتورة التاجر فوق، أو علّم «الفاتورة دي من غير رقم» بنفسك.';
    return;
  }
  if (draft.value.documentRef.trim() !== '' && draft.value.supplierId === null) {
    error.value = 'رقم الفاتورة لازم معاه التاجر، عشان نفس الفاتورة ما تتسجلش مرتين.';
    return;
  }
  let lines = draft.value.lines;
  for (const ocr of ocrLines.value) {
    const matched = ocr.matchedProductId
      ? products.value.find((p) => p.id === ocr.matchedProductId)
      : undefined;
    lines = addInvoiceLine(lines, {
      key: `ocr-${Date.now()}-${ocr.key}`,
      source: matched ? 'existing' : 'new-item',
      productId: matched?.id ?? null,
      name: matched?.name ?? ocr.name,
      isPhone: false,
      quantity: ocr.quantity,
      unitCostMinor: ocr.unitCostMinor,
      salePriceMinor: null,
      imeis: [],
      categoryId: null, brandId: null, model: null, deviceType: null,
      storageGb: null, ramGb: null,
    }).lines;
  }
  draft.value = {
    ...draft.value,
    lines,
    note: draft.value.note || 'فاتورة ورقية مصورة — سطورها اتراجعت قبل الحفظ',
  };
  ocrLines.value = [];
  ocrText.value = '';
  ocrImages.value = [];
  ocrEngineLines.value = [];
  ocrEngineSourceText.value = null;
  ocrNoNumber.value = false;
  error.value = '';
  toast('سطور الفاتورة الورقية دخلت الفاتورة — راجع الإجمالي قبل الحفظ', 'info');
}

function editLine(key: string, patch: Partial<InvoiceLine>): void {
  draft.value = {
    ...draft.value,
    lines: draft.value.lines.map((line) => (line.key === key ? { ...line, ...patch } : line)),
  };
}

function removeLine(key: string): void {
  draft.value = { ...draft.value, lines: draft.value.lines.filter((line) => line.key !== key) };
}

function onLineQty(line: InvoiceLine, event: Event): void {
  const value = parseCount((event.target as HTMLInputElement).value);
  if (value !== null && value >= 1) editLine(line.key, { quantity: value });
}
function onLineCost(line: InvoiceLine, event: Event): void {
  const value = parseMoney((event.target as HTMLInputElement).value);
  if (value !== null) editLine(line.key, { unitCostMinor: value });
}

// --- saving the invoice ----------------------------------------------------

function toReceiveLine(line: InvoiceLine): ReceiveLineInput {
  return {
    productId: line.productId,
    newItem:
      line.source === 'new-item'
        ? { name: line.name, categoryId: line.categoryId, salePriceMinor: line.salePriceMinor }
        : null,
    newPhone:
      line.source === 'new-phone'
        ? {
            categoryId: line.categoryId ?? '',
            brandId: line.brandId ?? '',
            model: line.model ?? line.name,
            deviceType: line.deviceType ?? 'touch',
            storageGb: line.storageGb,
            ramGb: line.ramGb,
            salePriceMinor: line.salePriceMinor,
          }
        : null,
    quantity: line.quantity,
    unitCostMinor: line.unitCostMinor,
    imeis: [...line.imeis],
  };
}

async function saveInvoice(): Promise<void> {
  const problem = invoiceProblem(draft.value);
  if (problem !== '') {
    error.value = problem;
    return;
  }
  if (draft.value.mode === 'supplier') {
    const dateWhy = purchaseDateProblem(draft.value.purchaseDate);
    const refWhy = referenceProblem(draft.value.documentRef);
    if (dateWhy !== '' || refWhy !== '') {
      error.value = dateWhy || refWhy;
      return;
    }
  }
  if (draft.value.requestId === '') {
    draft.value = { ...draft.value, requestId: newRequestId() };
  }
  busy.value = true;
  error.value = '';
  try {
    const lines = draft.value.lines.map(toReceiveLine);
    const paperwork =
      draft.value.mode === 'opening'
        ? { note: draft.value.note.trim() || null, requestId: draft.value.requestId }
        : {
            supplierId: draft.value.supplierId,
            // The name only ever travels with its own id: a cleared or
            // changed merchant can never be named by a stale cache.
            supplierName:
              draft.value.supplierId !== null &&
              chosenSupplier.value?.id === draft.value.supplierId
                ? chosenSupplier.value.name
                : null,
            requestId: draft.value.requestId,
            paidMinor: paidMinor.value,
            documentRef: draft.value.documentRef.trim() || null,
            purchaseDate: draft.value.purchaseDate.trim() || null,
            note: draft.value.note.trim() || null,
          };
    const save = () => receiveDocument(draft.value.mode, paperwork, lines);
    const saved =
      draft.value.mode === 'opening'
        ? await withOwnerApproval(save, 'تسجيل بضاعة أول المدة', { kind: 'stock_opening_receive', amountMinor: lines.reduce((sum, line) => sum + line.quantity * line.unitCostMinor, 0) })
        : { status: 'done' as const, value: await save() };
    if (saved.status === 'cancelled') return;
    const result = saved.value;
    const savedMode = draft.value.mode;
    clearDraft();
    toast(
      savedMode === 'opening'
        ? `اتسجّل رصيد أول المدة: ${num(result.totalQuantity)} قطعة`
        : result.balanceMinor > 0
          ? `اتحفظت الفاتورة: إجمالي ${money(result.totalMinor)} · مدفوع ${money(result.paidMinor)} · باقي على المحل ${money(result.balanceMinor)}`
          : `اتحفظت الفاتورة ومدفوعة بالكامل: ${money(result.totalMinor)}`,
      'ok',
      5000
    );
    emit('saved');
    emit('close');
  } catch (err) {
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

// --- تسويات (settlements) ---------------------------------------------------

const adjustSearch = ref('');
const adjustPicked = ref<PosProduct | null>(null);
const countedText = ref('');
const adjustReason = ref('');
const adjustCostText = ref('');

const adjustMatches = computed<readonly PosProduct[]>(() => {
  const needle = adjustSearch.value.trim().toLocaleLowerCase('ar');
  if (needle === '' || adjustPicked.value !== null) return [];
  return products.value
    .filter(
      (product) =>
        product.name.toLocaleLowerCase('ar').includes(needle) ||
        (product.barcode ?? '').toLowerCase().includes(needle)
    )
    .slice(0, 8);
});

const adjustDelta = computed<number | null>(() => {
  const counted = parseCount(countedText.value);
  if (adjustPicked.value === null || counted === null) return null;
  return counted - adjustPicked.value.onHand;
});

async function saveAdjust(): Promise<void> {
  if (adjustPicked.value === null) {
    error.value = 'اختار الصنف اللي هتسويه.';
    return;
  }
  const counted = parseCount(countedText.value);
  if (counted === null) {
    error.value = 'اكتب الكمية اللي عدّيتها على الرف.';
    return;
  }
  if (counted === adjustPicked.value.onHand) {
    error.value = 'الكمية المعدودة هي نفس اللي في السيستم — مفيش تسوية.';
    return;
  }
  const reason = adjustReason.value.trim();
  if (reason === '') {
    error.value = 'اكتب سبب التسوية: تالف، فقدان، ولا فرق جرد.';
    return;
  }
  const unitCostMinor =
    adjustCostText.value.trim() === '' ? null : parseMoney(adjustCostText.value);
  if (adjustPicked.value.onHand === 0 && counted > 0 && (unitCostMinor === null || unitCostMinor <= 0)) {
    error.value = 'الصنف كان صفر: اكتب سعر جملة القطعة الزيادة.';
    return;
  }
  busy.value = true;
  error.value = '';
  try {
    const outcome = await withOwnerApproval(
      () =>
        reconcileStockCount(reason, [
          { productId: adjustPicked.value!.id, countedQuantity: counted, unitCostMinor },
        ]),
      `اعتماد تسوية «${adjustPicked.value.name}» (${reason})`,
      { kind: 'stock_count_reconcile' }
    );
    if (outcome.status === 'cancelled') return;
    toast(
      `اتسجّلت التسوية: «${adjustPicked.value.name}» بقى ${num(counted)} قطعة`,
      'ok'
    );
    emit('saved');
    emit('close');
  } catch (err) {
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

// --- opening the wizard -----------------------------------------------------

function openInvoice(mode: 'supplier' | 'opening'): void {
  draft.value = { ...draft.value, mode };
  step.value = 'invoice';
  error.value = '';
}

onMounted(async () => {
  try {
    const stored = parseDraft(window.localStorage.getItem(DRAFT_KEY));
    if (stored !== null) {
      draft.value =
        stored.requestId === '' ? { ...stored, requestId: newRequestId() } : stored;
      restoredDraft.value = stored.lines.length > 0;
    }
  } catch {
    // No storage, no draft.
  }
  const [catalog, cats, brandList] = await Promise.all([
    posCatalog().catch(() => null),
    listCategories().catch(() => [] as CategoryEntry[]),
    listBrands().catch(() => [] as BrandEntry[]),
  ]);
  products.value = catalog?.products ?? [];
  categories.value = cats;
  brands.value = brandList;
  if (newCategoryId.value === '') {
    newCategoryId.value = itemCategories.value[0]?.id ?? '';
  }
  if (newBrandId.value === '') {
    newBrandId.value = brandChoices.value[0]?.id ?? '';
  }
  const initial = props.initialProductId
    ? products.value.find((product) => product.id === props.initialProductId)
    : undefined;
  if (initial !== undefined) {
    step.value = 'invoice';
    if (draft.value.mode !== 'supplier') draft.value = { ...draft.value, mode: 'supplier' };
    pickProduct(initial);
  }
});
</script>

<template>
  <Modal
    size="wide"
    :title="step === 'menu' ? 'استلام فاتورة' : step === 'adjust' ? 'تسويات' : draft.mode === 'opening' ? 'رصيد أول المدة' : 'فاتورة بضاعة جديدة'"
    :sub="
      step === 'menu'
        ? 'إيه اللي وصل المحل؟'
        : step === 'adjust'
          ? 'الكمية على الرف مختلفة عن السيستم؟ عدّ واكتب السبب'
          : draft.mode === 'opening'
            ? 'بضاعة موجودة أصلًا على الرف، من غير تاجر ولا دفع'
            : 'التاجر، سطور الفاتورة، الإجمالي، والمدفوع والباقي — حفظ واحد'
    "
    @close="closeWizard"
  >
    <div data-receiving-wizard>
      <!-- الخطوة ١: نوع الاستلام -->
      <template v-if="step === 'menu'">
        <ol class="wiz-steps" aria-label="خطوات الاستلام">
          <li class="on"><b>١</b> نوع الاستلام</li>
          <li><b>٢</b> تفاصيل الفاتورة</li>
          <li><b>٣</b> الحفظ</li>
        </ol>
        <p v-if="restoredDraft" class="note" data-wiz-draft-note>
          <Icon name="info" />
          <span>
            فيه فاتورة لسه ما اتحفظتش ({{ num(draft.lines.length) }} سطر ·
            {{ money(totalMinor) }}) — كمّلها من «بضاعة جديدة» أو امسحها من هناك.
          </span>
        </p>
        <div class="wiz-cards">
          <button type="button" class="wiz-card" data-wiz-kind="supplier" @click="openInvoice('supplier')">
            <span class="t-ico"><Icon name="receipt-text" /></span>
            <b>بضاعة جديدة</b>
            <small>فاتورة تاجر: أصناف وكميات وأسعار جملة، ومدفوع وباقي</small>
          </button>
          <button type="button" class="wiz-card" data-wiz-kind="used" @click="emit('open-used')">
            <span class="t-ico"><Icon name="recycle" /></span>
            <b>موبايل مستعمل</b>
            <small>جهاز واحد من عميل: حالته وبطاريته وبيانات اللي باعه</small>
          </button>
          <button type="button" class="wiz-card" data-wiz-kind="adjust" @click="step = 'adjust'; error = ''">
            <span class="t-ico"><Icon name="clipboard-list" /></span>
            <b>تسويات</b>
            <small>جرد وتعديل كمية: اللي على الرف غير اللي في السيستم</small>
          </button>
        </div>
        <button type="button" class="btn ghost sm opening-link" data-wiz-kind="opening" @click="openInvoice('opening')">
          رصيد أول المدة — بضاعة موجودة أصلًا على الرف
        </button>
      </template>

      <!-- الخطوة ٢: سطور الفاتورة -->
      <template v-else-if="step === 'invoice'">
        <ol class="wiz-steps" aria-label="خطوات الاستلام">
          <li><b>١</b> نوع الاستلام</li>
          <li class="on"><b>٢</b> {{ draft.mode === 'opening' ? 'سطور الرصيد' : 'سطور الفاتورة' }}</li>
          <li><b>٣</b> الحفظ</li>
        </ol>

        <template v-if="draft.mode === 'supplier'">
          <div class="wiz-block">
            <span class="wiz-label">
              التاجر
              <small title="اختار التاجر اللي جاب البضاعة، أو ضيفه لو جديد. ممكن تسيبها من غير تاجر.">ⓘ</small>
            </span>
            <SupplierPicker
              :model-value="draft.supplierId"
              @update:model-value="draft = { ...draft, supplierId: $event }"
              @change="chosenSupplier = $event"
            />
          </div>
          <div class="wiz-paper">
            <label class="field">
              <span class="label">رقم فاتورة التاجر (اختياري)</span>
              <input
                :value="draft.documentRef"
                dir="ltr"
                autocomplete="off"
                placeholder="442"
                data-wiz-ref
                @input="draft = { ...draft, documentRef: ($event.target as HTMLInputElement).value }"
              />
            </label>
            <label class="field">
              <span class="label">تاريخ الشراء (اختياري)</span>
              <input
                :value="draft.purchaseDate"
                type="date"
                data-wiz-date
                @input="draft = { ...draft, purchaseDate: ($event.target as HTMLInputElement).value }"
              />
            </label>
            <label class="field grow">
              <span class="label">ملاحظة (اختياري)</span>
              <input
                :value="draft.note"
                autocomplete="off"
                data-wiz-note
                @input="draft = { ...draft, note: ($event.target as HTMLInputElement).value }"
              />
            </label>
          </div>
        </template>

        <!-- إضافة سطر -->
        <div class="wiz-add" data-wiz-add>
          <div class="seg wiz-seg" role="group" aria-label="السطر منين">
            <button type="button" :class="{ on: addSource === 'existing' }" data-wiz-source="existing" @click="addSource = 'existing'">
              صنف موجود
            </button>
            <button type="button" :class="{ on: addSource === 'new' }" data-wiz-source="new" @click="addSource = 'new'">
              صنف جديد
            </button>
          </div>

          <template v-if="addSource === 'existing'">
            <label class="field">
              <span class="label">ابحث بالاسم أو الباركود</span>
              <input
                v-model="search"
                autocomplete="off"
                placeholder="مثال: شاحن سامسونج"
                data-wiz-search
                @input="picked = null"
                @keydown.enter.prevent="matches[0] && pickProduct(matches[0])"
              />
            </label>
            <div v-if="matches.length > 0" class="wiz-matches" data-wiz-matches>
              <button
                v-for="product in matches"
                :key="product.id"
                type="button"
                class="wiz-match"
                :data-wiz-match="product.id"
                @click="pickProduct(product)"
              >
                <bdi dir="auto">{{ product.name }}</bdi>
                <small>عندك {{ num(product.onHand) }} · {{ product.salePriceMinor === null ? 'بدون سعر بيع' : money(product.salePriceMinor) }}</small>
              </button>
            </div>
            <p v-if="picked !== null" class="wiz-picked" data-wiz-picked>
              <Icon name="check" :size="14" />
              <bdi dir="auto">{{ picked.name }}</bdi>
              <small>عندك دلوقتي {{ num(picked.onHand) }} قطعة</small>
              <button type="button" class="btn ghost sm" @click="unpick">غيّر</button>
            </p>
          </template>

          <template v-else>
            <div class="seg wiz-seg" role="group" aria-label="نوع الصنف الجديد">
              <button type="button" :class="{ on: newKind === 'phone' }" data-wiz-new-kind="phone" @click="newKind = 'phone'">
                <Icon name="smartphone" :size="14" /> موبايل
              </button>
              <button type="button" :class="{ on: newKind === 'item' }" data-wiz-new-kind="item" @click="newKind = 'item'">
                <Icon name="package" :size="14" /> إكسسوار / صنف بالعدد
              </button>
            </div>
            <div v-if="newKind === 'item'" class="wiz-grid">
              <label class="field grow">
                <span class="label">اسم الصنف</span>
                <input v-model="newName" autocomplete="off" placeholder="مثال: جراب سيليكون A16" data-wiz-new-name />
              </label>
              <label class="field">
                <span class="label">التصنيف</span>
                <select v-model="newCategoryId" data-wiz-new-category>
                  <option value="">من غير تصنيف</option>
                  <option v-for="category in itemCategories" :key="category.id" :value="category.id">
                    {{ category.name }}
                  </option>
                </select>
              </label>
            </div>
            <div v-else class="wiz-grid">
              <label class="field">
                <span class="label">الشركة</span>
                <select v-model="newBrandId" data-wiz-new-brand>
                  <option v-for="brand in brandChoices" :key="brand.id" :value="brand.id">{{ brand.name }}</option>
                </select>
              </label>
              <label class="field grow">
                <span class="label">الموديل</span>
                <input v-model="newModel" autocomplete="off" placeholder="مثال: Galaxy A16" data-wiz-new-model />
              </label>
              <label class="field small">
                <span class="label">المساحة GB</span>
                <input v-model="newStorage" inputmode="numeric" autocomplete="off" placeholder="128" data-wiz-new-storage />
              </label>
              <label class="field small">
                <span class="label">الرام GB</span>
                <input v-model="newRam" inputmode="numeric" autocomplete="off" placeholder="6" data-wiz-new-ram />
              </label>
              <div class="field">
                <span class="label">النوع</span>
                <div class="seg wiz-seg" role="group" aria-label="نوع الموبايل">
                  <button type="button" :class="{ on: newDeviceType === 'touch' }" @click="newDeviceType = 'touch'">تاتش</button>
                  <button type="button" :class="{ on: newDeviceType === 'keypad' }" @click="newDeviceType = 'keypad'">زراير</button>
                </div>
              </div>
            </div>
          </template>

          <div class="wiz-grid">
            <label class="field small">
              <span class="label">الكمية</span>
              <input
                v-model="qtyText"
                inputmode="numeric"
                autocomplete="off"
                placeholder="1"
                data-wiz-qty
                @keydown.enter.prevent="addLine"
              />
            </label>
            <label class="field">
              <span class="label">سعر الجملة للوحدة ({{ moneyUnitWord() }})</span>
              <input
                v-model="costText"
                inputmode="decimal"
                autocomplete="off"
                placeholder="0"
                data-wiz-cost
                @keydown.enter.prevent="addLine"
              />
            </label>
            <label v-if="addSource === 'new'" class="field">
              <span class="label">سعر البيع (اختياري)</span>
              <input
                v-model="priceText"
                inputmode="decimal"
                autocomplete="off"
                placeholder="سيبه فاضي لو لسه"
                data-wiz-price
                @keydown.enter.prevent="addLine"
              />
            </label>
            <button type="button" class="btn soft wiz-add-btn" data-wiz-add-line @click="addLine">
              <Icon name="plus" /> ضيف للفاتورة
            </button>
          </div>
          <label v-if="addIsPhone" class="field">
            <span class="label">
              أرقام IMEI (اختياري — مش إجباري أبدًا)
              <small title="رقم لكل جهاز، مفصولين بفاصلة أو كل واحد في سطر. ممكن تسيبها فاضية وتسجلهم بعدين.">ⓘ</small>
            </span>
            <textarea
              v-model="imeiText"
              rows="2"
              dir="ltr"
              autocomplete="off"
              placeholder="357… , 357…"
              data-wiz-imeis
            ></textarea>
          </label>
        </div>

        <!-- فاتورة ورقية مصورة: مسودة OCR تتراجع، ما بتتسجلش لوحدها -->
        <div class="wiz-ocr">
          <button type="button" class="btn soft" data-wiz-ocr-toggle @click="ocrOpen = !ocrOpen; if (!ocrOpen) cancelOcrEngine()">
            <Icon name="camera" /> فاتورة ورقية مصورة
          </button>
          <template v-if="ocrOpen">
            <p class="muted">صوّر الفاتورة أو اختارها من الصور أو ملف PDF.
              <InfoTip below label="عن قراءة الفاتورة المصورة">البرنامج هيقراها عربي وإنجليزي وأرقام عربي ولاتيني على الجهاز نفسه من غير نت. كل سطر لازم تراجعه وتعلّم عليه بنفسك قبل ما يدخل الفاتورة، حتى لو القراءة واثقة. خط اليد قراءته محاولة بس ودقتها أقل بكتير من المطبوع.</InfoTip></p>
            <div v-if="ocrProgress" class="wiz-ocr-progress" data-wiz-ocr-progress>
              <span>{{ OCR_STATUS_AR[ocrProgress.status] ?? 'بيقرأ الفاتورة' }}
                — صفحة {{ ocrProgress.page }} من {{ ocrProgress.pages }}
                ({{ Math.round(ocrProgress.progress * 100) }}٪)</span>
              <progress :value="ocrProgress.progress" max="1"></progress>
              <button type="button" class="btn soft" data-wiz-ocr-cancel @click="cancelOcrEngine">إلغاء القراية</button>
            </div>
            <div class="wiz-ocr-grid">
              <label class="field">
                <span class="label">صورة من الكاميرا أو المعرض، أو ملف PDF</span>
                <input type="file" accept="image/*,application/pdf" multiple data-wiz-ocr-image @change="onOcrImage" />
                <img v-for="(image, index) in ocrImages" :key="index"
                  :src="image" :alt="`صفحة الفاتورة ${index + 1}`" class="wiz-ocr-img"
                  data-wiz-ocr-page />
              </label>
              <label class="field">
                <span class="label">نص القراءة</span>
                <textarea v-model="ocrText" rows="6" data-wiz-ocr-text @input="invalidateEngineConfidence"
                  placeholder="جراب Samsung A55 شفاف ١٢ 60&#10;شاحن Anker 25W سريع 8 ٢٤٠٫٥٠"></textarea>
              </label>
            </div>
            <button type="button" class="btn soft" data-wiz-ocr-read @click="readOcrText">اقرأ السطور</button>
            <label class="field">
              <span class="label">رقم فاتورة التاجر مكتوب فوق — أو:</span>
              <span><input type="checkbox" v-model="ocrNoNumber" data-wiz-ocr-no-number
                :disabled="draft.documentRef.trim() !== ''" /> الفاتورة دي من غير رقم</span>
            </label>
            <div v-if="ocrLines.length" class="table-wrap">
              <table class="t" data-wiz-ocr-lines>
                <thead><tr><th>الصنف</th><th class="ta-n">الكمية</th><th class="ta-n">سعر الجملة</th><th>الحالة</th><th>راجعتها</th></tr></thead>
                <tbody>
                  <tr v-for="line in ocrLines" :key="line.key"
                      :class="{ 'wiz-ocr-low': line.confidence < LOW_CONFIDENCE && !line.reviewed }">
                    <td>
                      <input :value="line.name" @input="patchOcrLine(line.key, { name: ($event.target as HTMLInputElement).value })" />
                      <small v-if="line.matchedProductId" class="muted">موجود في الكتالوج</small>
                      <small v-else class="muted">صنف جديد</small>
                    </td>
                    <td class="ta-n"><input type="number" min="1" :value="line.quantity"
                      @input="patchOcrLine(line.key, { quantity: Number(($event.target as HTMLInputElement).value) })" /></td>
                    <td class="ta-n"><input :value="moneyInputValue(line.unitCostMinor)"
                      @input="patchOcrLine(line.key, { unitCostMinor: parseMoney(($event.target as HTMLInputElement).value) ?? line.unitCostMinor })" /></td>
                    <td>{{ line.reviewed ? 'اتراجعت' : line.confidence < LOW_CONFIDENCE ? 'مش متأكد — راجعها' : 'مقروءة — علّم بعد المراجعة' }}</td>
                    <td><input type="checkbox" :checked="line.reviewed"
                      @change="patchOcrLine(line.key, { reviewed: ($event.target as HTMLInputElement).checked })" /></td>
                  </tr>
                </tbody>
              </table>
              <button type="button" class="btn primary" data-wiz-ocr-accept @click="acceptOcrLines">
                ضيف السطور المراجعة للفاتورة
              </button>
            </div>
          </template>
        </div>

        <!-- سطور الفاتورة -->
        <div v-if="draft.lines.length === 0" class="muted wiz-empty" data-wiz-lines-empty>
          لسه مفيش سطور. ضيف أول صنف من فوق — صنف واحد بس؟ دي فاتورة من سطر واحد، عادي.
        </div>
        <div v-else class="table-wrap">
          <table class="t" data-wiz-lines>
            <thead>
              <tr>
                <th>الصنف</th>
                <th class="ta-n">الكمية</th>
                <th class="ta-n">سعر الجملة</th>
                <th class="ta-n">إجمالي السطر</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="line in draft.lines" :key="line.key" :data-wiz-line="line.key">
                <td>
                  <b><bdi dir="auto">{{ line.name }}</bdi></b>
                  <small v-if="line.source !== 'existing'" class="tag accent">جديد</small>
                  <small v-if="line.salePriceMinor !== null" class="line-sub">
                    سعر البيع {{ money(line.salePriceMinor) }}
                  </small>
                  <small v-if="line.imeis.length > 0" class="line-sub">
                    منهم {{ num(line.imeis.length) }} برقم IMEI
                  </small>
                </td>
                <td class="ta-n">
                  <input
                    class="line-input num"
                    inputmode="numeric"
                    :value="line.quantity"
                    :aria-label="`كمية ${line.name}`"
                    data-wiz-line-qty
                    @change="onLineQty(line, $event)"
                  />
                </td>
                <td class="ta-n">
                  <input
                    class="line-input num"
                    inputmode="decimal"
                    :value="moneyInputValue(line.unitCostMinor)"
                    :aria-label="`سعر جملة ${line.name}`"
                    data-wiz-line-cost
                    @change="onLineCost(line, $event)"
                  />
                </td>
                <td class="ta-n num"><b>{{ money(lineTotalMinor(line)) }}</b></td>
                <td>
                  <button
                    type="button"
                    class="icon-btn sm"
                    title="شيل السطر من الفاتورة"
                    :data-wiz-line-remove="line.key"
                    @click="removeLine(line.key)"
                  >
                    <Icon name="trash-2" :size="14" />
                  </button>
                </td>
              </tr>
            </tbody>
          </table>
        </div>

        <!-- الإجمالي والدفع -->
        <div class="wiz-total" data-wiz-total>
          <span>
            إجمالي الفاتورة
            <small>{{ num(draft.lines.length) }} سطر · {{ num(invoicePieces(draft.lines)) }} قطعة</small>
          </span>
          <b class="num">{{ money(totalMinor) }}</b>
        </div>

        <template v-if="draft.mode === 'supplier'">
          <div class="wiz-pay">
            <div class="seg wiz-seg" role="group" aria-label="دفع الفاتورة">
              <button
                type="button"
                :class="{ on: draft.payMode === 'full' }"
                data-wiz-pay="full"
                @click="draft = { ...draft, payMode: 'full' }"
              >
                مدفوعة بالكامل
              </button>
              <button
                type="button"
                :class="{ on: draft.payMode === 'partial' }"
                data-wiz-pay="partial"
                @click="draft = { ...draft, payMode: 'partial' }"
              >
                دفعة جزئية
              </button>
            </div>
            <label v-if="draft.payMode === 'partial'" class="field">
              <span class="label">المدفوع دلوقتي ({{ moneyUnitWord() }})</span>
              <input
                inputmode="decimal"
                autocomplete="off"
                placeholder="0"
                :value="draft.paidMinor === null ? '' : moneyInputValue(draft.paidMinor)"
                data-wiz-paid
                @input="draft = { ...draft, paidMinor: parseMoney(($event.target as HTMLInputElement).value) }"
              />
            </label>
            <span class="wiz-owed" :class="{ warn: owedMinor > 0 }" data-wiz-owed>
              الباقي على المحل: <b class="num">{{ money(owedMinor) }}</b>
            </span>
          </div>
        </template>
      </template>

      <!-- تسويات -->
      <template v-else>
        <p class="note">
          <Icon name="info" />
          <span>التسوية بتظبط كمية صنف واحد على اللي عدّيته فعلًا على الرف، بسبب مكتوب — مش شراء ومفيهاش تاجر.</span>
        </p>
        <label class="field">
          <span class="label">ابحث عن الصنف بالاسم أو الباركود</span>
          <input
            v-model="adjustSearch"
            autocomplete="off"
            placeholder="مثال: كابل تايب سي"
            data-wiz-adjust-search
            @input="adjustPicked = null"
            @keydown.enter.prevent="adjustMatches[0] && (adjustPicked = adjustMatches[0], adjustSearch = adjustMatches[0].name)"
          />
        </label>
        <div v-if="adjustMatches.length > 0" class="wiz-matches">
          <button
            v-for="product in adjustMatches"
            :key="product.id"
            type="button"
            class="wiz-match"
            :data-wiz-adjust-match="product.id"
            @click="adjustPicked = product; adjustSearch = product.name"
          >
            <bdi dir="auto">{{ product.name }}</bdi>
            <small>في السيستم {{ num(product.onHand) }}</small>
          </button>
        </div>
        <template v-if="adjustPicked !== null">
          <p class="wiz-picked" data-wiz-adjust-picked>
            <bdi dir="auto">{{ adjustPicked.name }}</bdi>
            <small>الكمية في السيستم: <b class="num">{{ num(adjustPicked.onHand) }}</b></small>
          </p>
          <div class="wiz-grid">
            <label class="field small">
              <span class="label">الكمية المعدودة على الرف</span>
              <input v-model="countedText" inputmode="numeric" autocomplete="off" data-wiz-adjust-counted />
            </label>
            <label v-if="adjustPicked.onHand === 0" class="field">
              <span class="label">سعر جملة القطعة ({{ moneyUnitWord() }})</span>
              <input v-model="adjustCostText" inputmode="decimal" autocomplete="off" data-wiz-adjust-cost />
            </label>
            <label class="field grow">
              <span class="label">سبب التسوية (إجباري)</span>
              <input
                v-model="adjustReason"
                autocomplete="off"
                placeholder="تالف / فقدان / فرق جرد"
                data-wiz-adjust-reason
              />
            </label>
          </div>
          <p v-if="adjustDelta !== null && adjustDelta !== 0" class="muted" data-wiz-adjust-delta>
            الفرق: {{ adjustDelta > 0 ? `زيادة ${num(adjustDelta)}` : `نقص ${num(-adjustDelta)}` }} قطعة
          </p>
        </template>
      </template>

      <p v-if="error" class="error wiz-error" role="alert">{{ error }}</p>
    </div>

    <template #foot>
      <button
        v-if="step !== 'menu'"
        type="button"
        class="btn ghost"
        data-wiz-back
        @click="step = 'menu'; error = ''"
      >
        <Icon name="arrow-right" :size="14" /> رجوع
      </button>
      <button
        v-if="step === 'invoice' && draft.lines.length > 0"
        type="button"
        class="btn ghost sm"
        data-wiz-clear-draft
        @click="clearDraft"
      >
        امسح المسودة
      </button>
      <span class="sp"></span>
      <button type="button" class="btn ghost" @click="closeWizard">اقفل</button>
      <button
        v-if="step === 'invoice'"
        type="button"
        class="btn primary"
        :disabled="busy || draft.lines.length === 0"
        data-wiz-save
        @click="saveInvoice"
      >
        <Icon name="check" />
        {{ draft.mode === 'opening' ? 'احفظ رصيد أول المدة' : 'احفظ الفاتورة' }}
      </button>
      <button
        v-if="step === 'adjust'"
        type="button"
        class="btn primary"
        :disabled="busy"
        data-wiz-adjust-save
        @click="saveAdjust"
      >
        <Icon name="check" /> احفظ التسوية
      </button>
    </template>
  </Modal>
</template>

<style scoped>
.sp {
  flex: 1;
}
.wiz-steps {
  display: flex;
  gap: 18px;
  flex-wrap: wrap;
  margin: 0 0 14px;
  padding: 0;
  list-style: none;
  color: var(--muted);
  font-size: 0.85rem;
  font-weight: 600;
}
.wiz-steps b {
  display: inline-grid;
  place-items: center;
  width: 20px;
  height: 20px;
  margin-inline-end: 4px;
  border-radius: 999px;
  background: var(--surface-2);
  border: 1px solid var(--border);
  font-size: 0.78rem;
}
.wiz-steps .on {
  color: var(--accent-text);
}
.wiz-steps .on b {
  background: var(--accent-fill);
  border-color: var(--accent-text);
  color: var(--on-accent);
}
.wiz-cards {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 10px;
}
.wiz-card {
  display: grid;
  justify-items: start;
  align-content: start;
  gap: 6px;
  min-height: 132px;
  padding: 16px;
  border: 1px solid var(--border-strong, var(--border));
  border-radius: var(--r-m);
  background: var(--surface);
  color: var(--text);
  text-align: start;
  font: inherit;
  cursor: pointer;
}
.wiz-card:hover,
.wiz-card:focus-visible {
  border-color: var(--accent-text);
  background: var(--surface-2);
}
.wiz-card b {
  font-size: 1.02rem;
}
.wiz-card small {
  color: var(--text-2);
  font-size: 0.82rem;
  line-height: 1.5;
}
.t-ico {
  display: grid;
  place-items: center;
  width: 42px;
  height: 42px;
  border-radius: var(--r-s);
  background: var(--accent-weak);
  color: var(--accent-text);
}
.opening-link {
  margin-top: 10px;
}
.wiz-block {
  display: grid;
  gap: 6px;
  margin-bottom: 12px;
}
.wiz-label {
  font-size: 0.82rem;
  font-weight: 700;
  color: var(--text-2);
}
.wiz-paper {
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  margin-bottom: 14px;
}
.wiz-paper .grow,
.wiz-grid .grow {
  flex: 1 1 180px;
}
.wiz-add {
  display: grid;
  gap: 10px;
  padding: 12px;
  margin-bottom: 14px;
  border: 1px solid var(--border);
  border-radius: var(--r-m);
  background: var(--surface-2);
}
.wiz-seg {
  display: inline-flex;
  gap: 4px;
  padding: 4px;
  justify-self: start;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--r-m);
}
.wiz-seg button {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 34px;
  padding: 6px 14px;
  border: 0;
  border-radius: var(--r-s);
  background: transparent;
  color: var(--text-2);
  font: inherit;
  font-weight: 600;
  cursor: pointer;
}
.wiz-seg button.on {
  background: var(--accent-fill);
  color: var(--on-accent);
  font-weight: 700;
}
.wiz-grid {
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  align-items: end;
}
.wiz-grid .small {
  flex: 0 1 110px;
}
.wiz-add-btn {
  min-height: 40px;
}
.wiz-matches {
  display: grid;
  gap: 4px;
}
.wiz-match {
  display: flex;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 12px;
  border: 1px solid var(--border);
  border-radius: var(--r-s);
  background: var(--surface);
  color: var(--text);
  font: inherit;
  text-align: start;
  cursor: pointer;
}
.wiz-match:hover {
  border-color: var(--accent-text);
}
.wiz-match small {
  color: var(--muted);
  white-space: nowrap;
}
.wiz-picked {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
  font-weight: 600;
}
.wiz-picked small {
  color: var(--muted);
  font-weight: 400;
}
.wiz-empty {
  padding: 14px;
  border: 1px dashed var(--border-strong, var(--border));
  border-radius: var(--r-m);
  text-align: center;
}
.line-sub {
  display: block;
  color: var(--muted);
  font-size: 0.76rem;
}
.line-input {
  width: 92px;
  min-height: 34px;
  padding: 4px 8px;
  border: 1px solid var(--border);
  border-radius: var(--r-s);
  background: var(--surface);
  color: var(--text);
  font: inherit;
  text-align: center;
}
.wiz-total {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  margin-top: 12px;
  padding: 10px 14px;
  border-radius: var(--r-m);
  background: var(--accent-weak);
  font-weight: 700;
}
.wiz-total small {
  display: block;
  color: var(--text-2);
  font-size: 0.78rem;
  font-weight: 400;
}
.wiz-total b {
  font-size: 1.25rem;
}
.wiz-pay {
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
  align-items: end;
  margin-top: 12px;
}
.wiz-owed {
  padding-bottom: 8px;
  font-weight: 600;
}
.wiz-owed.warn {
  color: var(--danger);
}
.wiz-error {
  margin: 12px 0 0;
  color: var(--danger);
  font-weight: 600;
}
.wiz-ocr { margin: 16px 0; display: grid; gap: 10px; justify-items: start; }
.wiz-ocr-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; width: 100%; align-items: start; }
.wiz-ocr-img { max-width: 100%; max-height: 320px; border: 1px solid var(--border-strong); border-radius: 8px; }
.wiz-ocr-low { background: var(--warn-soft); }
.wiz-ocr-progress { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; width: 100%; }
.wiz-ocr-progress progress { flex: 1; min-width: 140px; height: 14px; }
@media (max-width: 720px) {
  .wiz-ocr-grid { grid-template-columns: 1fr; }
  .wiz-cards {
    grid-template-columns: 1fr;
  }
  .wiz-card {
    min-height: 0;
  }
}
</style>
