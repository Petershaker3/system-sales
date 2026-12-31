<script setup lang="ts">
// «الالتقاط من الموبايل» — the handset's own half of the link (`ADR-042`).
//
// This is the screen the shop actually uses on the phone: photograph or type the
// item, its IMEIs and what it cost, and the capture waits HERE until the computer
// takes it. The computer is the side with the ledger, the receipt, and the owner's
// PIN, so nothing on this screen ever claims a product was created. It reports that
// the computer received the draft, which is the only thing a phone can know.
//
// The phone is not asked to host anything: no listener, no pairing QR, no database
// of its own. The camera and the keyboard are its whole job.

import { computed, onMounted, onUnmounted, ref } from 'vue';
import {
  companionClearOutbox,
  companionConnectHost,
  companionDecideBiometricApproval,
  companionOverview,
  companionPollBiometricApproval,
  companionRegisterApproverKey,
  companionProbeHost,
  companionPushCaptures,
  companionSaveCapture,
  type CompanionIntakeDraft,
  type CompanionStatus,
  type PendingApprovalForPhone,
} from '../../api/companion';
import {
  biometricApprovalChallenge,
  ensureApproverKey,
  signBiometricChallenge,
} from '../../api/biometric';
import { describeError } from '../../api/errors';
import type { Session } from '../../api/identity';
import { posCatalog, type PosProduct } from '../../api/pos';
import { dg, money, num, parseMoney, moneyUnitWord } from '../../ui/format';
import CameraScanButton from '../../ui/CameraScanButton.vue';
import Icon from '../../ui/Icon.vue';
import InfoTip from '../../components/InfoTip.vue';
import type { ScanReading } from '../../ui/scan';
import { toast } from '../../ui/toast';
import { shrinkImageFile } from '../store/image.ts';
import {
  formatHostAddress,
  intakeProgressLabel,
  MAX_CAPTURE_PHOTOS,
  MAX_EXPENSE_NOTE_CHARS,
  outboxSummary,
  parseImeiList,
  parsePairPayload,
  validateCaptureDraft,
  validateExpenseDraft,
} from './companion.ts';
import { buildWalletSmsDraft } from './wallet-sms.ts';
import { ackWalletSms, drainWalletSms, requestSmsPermission, setSmsOptIn, smsStatus } from '../../api/wallet-sms.ts';

const props = defineProps<{
  session: Session;
  /**
   * «جرّب شاشة الموبايل» on the computer (`MobileCompanionScreen.vue`): the panel
   * hands the phone the line it is already showing, so the person trying it links
   * to this very computer in one click instead of retyping an IP. Empty in normal
   * use — a real handset scans the code.
   */
  tryoutPayload?: string;
}>();

const emit = defineEmits<{ changed: [] }>();

const companion = ref<CompanionStatus | null>(null);
const products = ref<readonly PosProduct[]>([]);
const nowMs = ref(Date.now());
let ticker: ReturnType<typeof setInterval> | undefined;

const pastePayload = ref('');
const hostAddress = ref('');

/**
 * Is the hand-typed half of the pairing card showing?
 *
 * Once a phone knows its computer, the paste box, the QR button and the two
 * address fields are no longer questions — they are the same answer, printed
 * again, taking the space where the capture form should be. A linked phone opens
 * with «متّصل بكمبيوتر المحل» and one small link to change it; the fields only come
 * back when the person asks. In the computer's try-out window they never come back:
 * the computer linked the phone itself.
 */
const linkEditing = ref(false);
const hostCode = ref('');
const linkBusy = ref(false);
const linkResult = ref<{ ok: boolean; detail: string } | null>(null);

const productName = ref('');
const barcode = ref('');
const serialized = ref(false);
const quantity = ref(1);
const costPounds = ref('');
const imeiText = ref('');
const photos = ref<string[]>([]);
const saving = ref(false);
const pushing = ref(false);

// Expense capture (`ADR-043`): the same queue as a product, a different destination.
const expenseCategory = ref('');
const expenseAmountText = ref('');
const expenseNote = ref('');
const expensePaidFrom = ref<'drawer' | 'outside'>('outside');
const expenseSaving = ref(false);
// Errors wait until somebody has touched the form: an empty form is not a mistake,
// it is a form. The button still stays disabled until the draft is complete.
const expenseTouched = ref(false);

const deviceName = computed(() =>
  (props.tryoutPayload ?? '').trim() === ''
    ? `موبايل ${props.session.displayName}`.trim()
    : `موبايل تجربة — ${props.session.displayName}`.trim(),
);

/**
 * The computer this phone already sends to, as the phone itself stored it.
 *
 * Reading it from the status rather than from a field is the whole point: the
 * address is remembered across restarts, so reopening the screen does not look like
 * an unlinked phone (`ADR-043`).
 */
const storedHost = computed<string>(() => companion.value?.remoteHost ?? '');

const deviceModel = computed(() => {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  if (/iPhone|iPad|iPod/i.test(ua)) return 'iPhone';
  if (/Android/i.test(ua)) return 'Android';
  return 'موبايل';
});

const imeis = computed(() => parseImeiList(imeiText.value));
const outbox = computed(() => companion.value?.outbox ?? []);
const counts = computed(() => outboxSummary(outbox.value));
const waitingCount = computed(() => counts.value.waiting);

const linkLine = computed((): {
  tone: 'ok' | 'warn' | 'err';
  label: string;
  detail: string;
} => {
  const status = companion.value;
  if (status === null) {
    return { tone: 'err', label: 'السيستم ما ردّش', detail: 'افتح التطبيق تاني على الكمبيوتر.' };
  }
  if (linkResult.value !== null) {
    return {
      tone: linkResult.value.ok ? 'ok' : 'warn',
      label: linkResult.value.ok ? 'الكمبيوتر سامع الموبايل' : 'الكمبيوتر ما اتوصّلش',
      detail: linkResult.value.detail,
    };
  }
  if (hostAddress.value !== '' && hostCode.value !== '') {
    return {
      tone: 'warn',
      label: 'العنوان محفوظ، والتجربة لسه ما اتعملتش',
      detail: 'دوس «وصّل بالكمبيوتر» عشان تعرف هو سامعك ولا لأ.',
    };
  }
  return {
    tone: 'warn',
    label: 'امسح باركود الربط من الكمبيوتر',
    detail:
      'الباركود بيظهر على الكمبيوتر في شاشة «الموبايل» أو في الإعدادات ← الأجهزة والطابعة. امسحه بالكاميرا اللي جنب الخانة، أو الصقه لو الكاميرا مش متاحة.',
  };
});

const knownProduct = computed((): PosProduct | null => {
  const code = barcode.value.trim();
  if (code === '') return null;
  return products.value.find((p) => (p.barcode ?? '').trim() === code) ?? null;
});

const costMinor = computed(() => {
  const raw = costPounds.value.replace(/[^\d.]/g, '');
  if (raw === '') return 0;
  const parsed = Number(raw);
  return Number.isFinite(parsed) ? Math.round(parsed * 100) : 0;
});

/**
 * Has the person started filling the form?
 *
 * An empty form is not a mistake — it is a form, and it is empty the moment a
 * capture is saved and the fields are cleared. Without this flag the screen
 * shouted «اكتب اسم الصنف» right after a successful save, which reads like a
 * failure at the one moment the shop should see «تم».
 */
const formTouched = ref(false);

const draftError = computed(() =>
  validateCaptureDraft({
    deviceName: deviceName.value,
    productName: productName.value,
    barcode: barcode.value,
    disposition: serialized.value ? 'serialized' : 'quantity',
    quantity: quantity.value,
    unitCostMinor: costMinor.value,
    imeis: imeis.value,
    photos: photos.value,
  }),
);

const expenseMinor = computed<number>(() => parseMoney(expenseAmountText.value) ?? 0);
const expenseDraftError = computed<string | null>(() =>
  validateExpenseDraft({
    deviceName: deviceName.value,
    category: expenseCategory.value,
    amountMinor: expenseMinor.value,
    paidFrom: expensePaidFrom.value,
    note: expenseNote.value,
  }),
);
const expenseProblem = computed<string | null>(() =>
  expenseTouched.value ? expenseDraftError.value : null,
);

// --- biometric owner approval (`0070` + `0071`) ------------------------------
// Only a handset the owner designated as an approver is ever shown a
// request: the computer answers `null` to every other phone, seller's
// included. Approving signs the canonical challenge with the Keystore
// approver key inside the native strong-biometric prompt — the signature
// cannot exist without the owner's finger/face, and this screen only
// carries it to the computer. Rejecting needs no biometric: it is the
// safe direction, and the PIN on the PC remains.
const demo = import.meta.env.VITE_DEMO === '1';
const pendingApproval = ref<PendingApprovalForPhone | null>(null);
const approvalBusy = ref(false);
const approvalSecondsLeft = computed(() =>
  pendingApproval.value === null
    ? 0
    : Math.max(0, Math.ceil((pendingApproval.value.expiresAt - nowMs.value) / 1000)),
);

// «تفعيل مفتاح البصمة»: make (or remake) this phone's Keystore approver
// key and register its public half with the computer. Registration alone
// approves nothing — the owner then designates this handset in the PC
// settings, with the PIN.
const approverKeyBusy = ref(false);
const approverKeyFingerprint = ref('');

async function activateApproverKey(): Promise<void> {
  if (approverKeyBusy.value) return;
  approverKeyBusy.value = true;
  try {
    const ensured = await ensureApproverKey();
    if (ensured.status === 'no-enrolled') {
      toast('مفيش بصمة متسجلة على الموبايل ده — سجّل بصمتك الأول من إعدادات الموبايل (الأمان ← بصمة الإصبع) وبعدين فعّل هنا', 'err');
      return;
    }
    if (ensured.status === 'unavailable') {
      toast('الموبايل ده ما فيهوش بصمة أو وش قوي — الموافقة هتفضل بالـ PIN على الكمبيوتر', 'err');
      return;
    }
    if (ensured.status !== 'ready') {
      toast('مفتاح البصمة ما اتعملش — جرّب تاني', 'err');
      return;
    }
    const fingerprint = await companionRegisterApproverKey(ensured.key.publicKey);
    approverKeyFingerprint.value = fingerprint;
    toast(
      ensured.key.changed
        ? 'اتعمل مفتاح بصمة جديد واتسجّل على الكمبيوتر — الاعتماد القديم اتلغى، والمالك يعتمد الموبايل من جديد بالـ PIN من إعدادات الكمبيوتر'
        : 'اتسجّل مفتاح البصمة على الكمبيوتر — المالك يعتمد الموبايل ده من إعدادات الكمبيوتر بالـ PIN عشان توصله طلبات الموافقة',
      'ok',
    );
  } catch (error) {
    toast(describeError(error), 'err');
  } finally {
    approverKeyBusy.value = false;
  }
}

async function pollApproval(): Promise<void> {
  if (approvalBusy.value) return;
  try {
    pendingApproval.value = await companionPollBiometricApproval();
  } catch {
    // Computer unreachable: no card, no noise — capture keeps working.
    pendingApproval.value = null;
  }
}

async function approveWithBiometric(): Promise<void> {
  const request = pendingApproval.value;
  if (request === null || approvalBusy.value) return;
  approvalBusy.value = true;
  try {
    const outcome = await signBiometricChallenge({
      title: request.description,
      subtitle:
        request.amountMinor === null
          ? 'وافق ببصمتك أو وشك عشان العملية تكمل على الكمبيوتر'
          : `المبلغ ${money(request.amountMinor)} — وافق ببصمتك أو وشك`,
      challenge: biometricApprovalChallenge({
        requestId: request.requestId,
        decision: 'approved',
        operationHash: request.operationHash,
        deviceId: request.deviceId,
      }),
    });
    if (outcome.status === 'cancelled') {
      toast('اتلغت الموافقة — الطلب لسه مستني، أو وافق بالـ PIN على الكمبيوتر', 'info');
      return;
    }
    if (outcome.status === 'no-enrolled') {
      toast('مفيش بصمة متسجلة على الموبايل ده — سجّلها من إعدادات الموبايل، ودلوقتي وافق بالـ PIN على الكمبيوتر', 'err');
      return;
    }
    if (outcome.status === 'unavailable') {
      toast('الموبايل ده ما فيهوش بصمة أو وش قوي — وافق بالـ PIN على الكمبيوتر', 'err');
      return;
    }
    if (outcome.status === 'key-invalidated') {
      toast('مفتاح البصمة اتلغى عشان اتسجلت بصمة جديدة على الموبايل — فعّل «مفتاح البصمة» من تحت، والمالك يعتمد الموبايل من جديد بالـ PIN. دلوقتي وافق بالـ PIN على الكمبيوتر', 'err');
      return;
    }
    if (outcome.status !== 'signed') {
      toast('البصمة ما اتعرفتش — جرّب تاني أو وافق بالـ PIN على الكمبيوتر', 'err');
      return;
    }
    await companionDecideBiometricApproval({
      requestId: request.requestId,
      decision: 'approved',
      operationHash: request.operationHash,
      biometricSignature: outcome.signature,
    });
    pendingApproval.value = null;
    toast('اتسجلت موافقتك — العملية هتكمل على الكمبيوتر', 'ok');
  } catch (error) {
    toast(describeError(error), 'err');
    void pollApproval();
  } finally {
    approvalBusy.value = false;
  }
}

async function rejectApproval(): Promise<void> {
  const request = pendingApproval.value;
  if (request === null || approvalBusy.value) return;
  approvalBusy.value = true;
  try {
    await companionDecideBiometricApproval({
      requestId: request.requestId,
      decision: 'rejected',
      operationHash: request.operationHash,
    });
    pendingApproval.value = null;
    toast('اترفض الطلب — العملية ما اتنفذتش', 'info');
  } catch (error) {
    toast(describeError(error), 'err');
    void pollApproval();
  } finally {
    approvalBusy.value = false;
  }
}

async function loadAll(): Promise<void> {
  companion.value = await companionOverview().catch(() => null);
  // A stored address fills the field, so «مفيش حاجة مكتوبة» never reads as
  // «مش مربوط» (`ADR-043`).
  if (hostAddress.value === '' && (companion.value?.remoteHost ?? '') !== '') {
    hostAddress.value = companion.value?.remoteHost ?? '';
  }
  const catalog = await posCatalog().catch(() => null);
  products.value = catalog?.products ?? [];
}

/// Ask the stored computer whether it is listening, without retyping anything.
async function probeStoredHost(): Promise<void> {
  const target = storedHost.value.trim();
  if (target === '') {
    toast('لسه ما اتربطتش بكمبيوتر — امسح باركود الربط الأول.', 'err');
    return;
  }
  const at = target.lastIndexOf(':');
  const host = at > 0 ? target.slice(0, at) : target;
  const port = at > 0 ? Number(target.slice(at + 1)) : 8787;
  linkBusy.value = true;
  try {
    const probe = await companionProbeHost(host, Number.isFinite(port) ? port : 8787);
    linkResult.value = { ok: probe.ok, detail: probe.detail };
    toast(probe.detail, probe.ok ? 'ok' : 'err');
  } catch (error) {
    const reason = describeError(error);
    linkResult.value = { ok: false, detail: reason };
    toast(reason, 'err');
  } finally {
    linkBusy.value = false;
  }
}

/**
 * The QR on the PC screen, read by this phone's camera: one scan is the
 * whole pairing. The code names the shop and its computer, so the phone
 * connects at once instead of filling fields and waiting for a second tap.
 */
function onPairScan(reading: ScanReading): void {
  pastePayload.value = reading.raw;
  const parsed = parsePairPayload(reading.raw);
  if (parsed === null) {
    toast('الكود ده مش باركود ربط — امسح الكود اللي على شاشة كمبيوتر المحل', 'err');
    return;
  }
  hostAddress.value = formatHostAddress(parsed.host, parsed.port);
  hostCode.value = parsed.pairCode;
  toast(`لقينا «${parsed.shopName}» — بنوصّل بكمبيوتر المحل…`, 'info');
  void connectAndTest();
}

function usePastedPayload(): void {
  const parsed = parsePairPayload(pastePayload.value);
  if (parsed === null) {
    toast('الكود اللي لصقته مش باركود ربط — لازم يبدأ بـ MSHOP-PAIR', 'err');
    return;
  }
  hostAddress.value = formatHostAddress(parsed.host, parsed.port);
  hostCode.value = parsed.pairCode;
  linkResult.value = null;
  toast(`عنوان «${parsed.shopName}» اتحفظ — دوس «وصّل بالكمبيوتر»`, 'ok');
}

async function connectAndTest(): Promise<void> {
  if (hostAddress.value.trim() === '' || hostCode.value.trim() === '') {
    toast('اكتب عنوان الكمبيوتر أو امسح باركود الربط الأول', 'err');
    return;
  }
  linkBusy.value = true;
  try {
    const result = await companionConnectHost({
      host: hostAddress.value.trim(),
      pairCode: hostCode.value.trim(),
      deviceName: deviceName.value,
      deviceModel: deviceModel.value,
    });
    linkResult.value = { ok: result.ok, detail: result.detail };
    companion.value = result.status;
    toast(result.detail, result.ok ? 'ok' : 'err');
    // A new computer was accepted: fold the fields away again and show the link.
    if (result.ok) linkEditing.value = false;
  } catch (error) {
    const reason = describeError(error);
    linkResult.value = { ok: false, detail: reason };
    toast(reason, 'err');
  } finally {
    linkBusy.value = false;
  }
}

async function pushAll(): Promise<void> {
  pushing.value = true;
  try {
    const result = await companionPushCaptures();
    companion.value = result.status;
    linkResult.value = { ok: result.ok, detail: result.detail };
    toast(result.detail, result.ok ? 'ok' : 'err');
    // The computer is a different screen (or the panel behind this one): say that
    // something arrived, so its inbox is not stale while the person keeps looking.
    if (result.ok) emit('changed');
  } catch (error) {
    toast(describeError(error), 'err');
  } finally {
    pushing.value = false;
  }
}

/** A scan is a barcode unless it is unmistakably a serial: 15 digits is an IMEI. */
function applyBarcodeScan(reading: ScanReading): void {
  if (reading.kind === 'imei') {
    addImei(reading.digits);
    return;
  }
  barcode.value = reading.raw;
  toast('الباركود اتسجّل', 'ok');
}

/** The IMEI field takes one number per line; a scan appends the next one. */
function addImei(digits: string): void {
  const clean = digits.replace(/\D+/g, '');
  if (clean === '') return;
  const existing = imeiText.value.trim();
  imeiText.value = existing === '' ? clean : `${existing}\n${clean}`;
  serialized.value = true;
  toast(`الرقم ${clean.slice(-4)}… اتسجّل كـ IMEI`, 'ok');
}

function applyImeiScan(reading: ScanReading): void {
  addImei(reading.kind === 'barcode' ? reading.raw.replace(/\D+/g, '') : reading.digits);
}

async function pickPhotos(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement | null;
  const files = input?.files ?? null;
  if (files === null || files.length === 0) return;
  const taken = [...photos.value];
  for (const file of Array.from(files)) {
    if (taken.length >= MAX_CAPTURE_PHOTOS) break;
    try {
      taken.push(await shrinkImageFile(file));
    } catch {
      toast('الصورة دي ما قرتش — اختار ملف تاني', 'err');
    }
  }
  photos.value = taken;
  if (input !== null) input.value = '';
}

function dropPhoto(index: number): void {
  photos.value = photos.value.filter((_, at) => at !== index);
}

function resetForm(): void {
  formTouched.value = false;
  productName.value = '';
  barcode.value = '';
  imeiText.value = '';
  quantity.value = 1;
  costPounds.value = '';
  photos.value = [];
  serialized.value = false;
}

async function saveCapture(): Promise<void> {
  const problem = draftError.value;
  if (problem !== null) {
    toast(problem, 'err');
    return;
  }
  const draft: CompanionIntakeDraft = {
    id: '',
    kind: 'product',
    pairCode: hostCode.value.trim(),
    deviceName: deviceName.value,
    createdAt: 0,
    disposition: serialized.value ? 'serialized' : 'quantity',
    productName: productName.value.trim(),
    barcode: barcode.value.trim(),
    quantity: quantity.value,
    unitCostMinor: costMinor.value,
    imeis: imeis.value,
    photos: photos.value,
    productId: null,
    receiptId: null,
    pushedAt: null,
    pushError: null,
    note: null,
    expenseCategory: '',
    expenseAmountMinor: 0,
    expensePaidFrom: '',
    expenseNote: '',
    invoiceLinesJson: '',
    invoicePaidMinor: 0,
    invoiceDocumentRef: '',
    invoiceNoNumber: false,
    invoiceReviewedBy: null,
    invoiceReviewedAt: null,
    walletSmsJson: '', walletSmsDiscrepancyMinor: null, walletSmsLinkedWalletId: null,
  };
  saving.value = true;
  try {
    companion.value = await companionSaveCapture(draft);
    resetForm();
    if (storedHost.value !== '') {
      // A linked phone does not make the shopkeeper press a second button: saving
      // sends. The toast after the push reports what the computer actually answered
      // (`ADR-043`).
      await pushAll();
    } else {
      toast(
        `الصنف اتحفظ على الموبايل — اربط الكمبيوتر فوق عشان تبعته (${dg(waitingCount.value)} مستني)`,
        'ok',
      );
    }
  } catch (error) {
    toast(describeError(error), 'err');
  } finally {
    saving.value = false;
  }
}

/**
 * Save an expense on the phone (`ADR-043`).
 *
 * It goes into the same queue as a capture, which is the whole point: the owner
 * records the rent in the shop's doorway, opens the receipt screen on the computer,
 * and presses one button there. Nothing is written to the ledger from here.
 */
async function saveExpense(): Promise<void> {
  expenseTouched.value = true;
  const problem = expenseDraftError.value;
  if (problem !== null) {
    toast(problem, 'err');
    return;
  }
  const draft: CompanionIntakeDraft = {
    id: '',
    kind: 'expense',
    pairCode: hostCode.value.trim(),
    deviceName: deviceName.value,
    createdAt: 0,
    disposition: 'quantity',
    productName: '',
    barcode: '',
    quantity: 1,
    unitCostMinor: 0,
    imeis: [],
    photos: [],
    productId: null,
    receiptId: null,
    pushedAt: null,
    pushError: null,
    note: null,
    expenseCategory: expenseCategory.value.trim(),
    expenseAmountMinor: expenseMinor.value,
    expensePaidFrom: expensePaidFrom.value,
    expenseNote: expenseNote.value.trim(),
    invoiceLinesJson: '',
    invoicePaidMinor: 0,
    invoiceDocumentRef: '',
    invoiceNoNumber: false,
    invoiceReviewedBy: null,
    invoiceReviewedAt: null,
    walletSmsJson: '', walletSmsDiscrepancyMinor: null, walletSmsLinkedWalletId: null,
  };
  expenseSaving.value = true;
  try {
    companion.value = await companionSaveCapture(draft);
    expenseCategory.value = '';
    expenseAmountText.value = '';
    expenseNote.value = '';
    expenseTouched.value = false;
    if (storedHost.value !== '') {
      await pushAll();
    } else {
      toast(
        `المصروف اتحفظ على الموبايل — اربط الكمبيوتر فوق عشان تبعته (${dg(waitingCount.value)} مستني)`,
        'ok',
      );
    }
  } catch (error) {
    toast(describeError(error), 'err');
  } finally {
    expenseSaving.value = false;
  }
}

const smsGranted = ref(false);
const smsOptedIn = ref(false);
const smsLabel = ref(localStorage.getItem('walletSmsLabel') ?? '');
const smsBusy = ref(false);
let smsTick = 0;

async function refreshSmsStatus(): Promise<void> {
  try {
    const status = await smsStatus();
    smsGranted.value = status.granted;
    smsOptedIn.value = status.optedIn;
  } catch { smsGranted.value = false; smsOptedIn.value = false; }
}

async function enableWalletSms(): Promise<void> {
  smsBusy.value = true;
  try {
    await setSmsOptIn(true);
    const status = await requestSmsPermission();
    smsGranted.value = status.granted;
    smsOptedIn.value = true;
    toast(status.granted ? 'رسايل المحافظ مفعّلة' : 'وافق على إذن الرسايل من نافذة النظام وبعدين دوس تاني', 'info');
    if (status.granted) await syncWalletSms();
  } catch (error) { toast(describeError(error), 'err'); }
  finally { smsBusy.value = false; }
}

async function disableWalletSms(): Promise<void> {
  await setSmsOptIn(false).catch(() => undefined);
  smsOptedIn.value = false;
  toast('رسايل المحافظ وقفت — مفيش قراءة ولا بعته', 'info');
}

async function syncWalletSms(): Promise<void> {
  if (smsBusy.value) return;
  smsBusy.value = true;
  try {
    localStorage.setItem('walletSmsLabel', smsLabel.value.trim());
    const since = Number(localStorage.getItem('walletSmsSince') ?? '0') || (Date.now() - 7 * 24 * 3600_000);
    const messages = await drainWalletSms(since);
    let saved = 0;
    let newest = since;
    for (const raw of messages) {
      newest = Math.max(newest, raw.dateMs);
      const sms = await buildWalletSmsDraft(raw, smsLabel.value);
      if (sms === null) {
        // Deliberately discarded (promo/code/limits): ack so it is not
        // redelivered forever.
        if (raw.identity) await ackWalletSms(raw.identity);
        continue;
      }
      const draft: CompanionIntakeDraft = {
        // Deterministic id from the message identity: a redelivery after
        // a failed ack replaces the same outbox draft, never a copy.
        id: `wallet-sms-${sms.messageIdentity}`, kind: 'wallet_sms', pairCode: hostCode.value.trim(),
        deviceName: deviceName.value, createdAt: 0, disposition: 'quantity',
        productName: '', barcode: '', quantity: 1, unitCostMinor: 0,
        imeis: [], photos: [], productId: null, receiptId: null,
        pushedAt: null, pushError: null, note: null,
        expenseCategory: '', expenseAmountMinor: 0, expensePaidFrom: '', expenseNote: '',
        invoiceLinesJson: '', invoicePaidMinor: 0, invoiceDocumentRef: '',
        invoiceNoNumber: false, invoiceReviewedBy: null, invoiceReviewedAt: null,
        walletSmsJson: JSON.stringify(sms), walletSmsDiscrepancyMinor: null, walletSmsLinkedWalletId: null,
      };
      companion.value = await companionSaveCapture(draft);
      // Ack per identity only after the durable outbox save above.
      await ackWalletSms(raw.identity ?? sms.messageIdentity);
      saved++;
    }
    localStorage.setItem('walletSmsSince', String(newest));
    if (saved > 0 && storedHost.value !== '') await pushAll();
    else if (saved > 0) toast(`${dg(saved)} رسالة محفظة مستنية الربط`, 'ok');
  } catch (error) { toast(describeError(error), 'err'); }
  finally { smsBusy.value = false; }
}

async function clearDelivered(): Promise<void> {
  try {
    companion.value = await companionClearOutbox();
    toast('اللي الكمبيوتر أخده اتشيل من القائمة', 'ok');
  } catch (error) {
    toast(describeError(error), 'err');
  }
}

onMounted(() => {
  void loadAll().then(() => tryoutLink());
  void refreshSmsStatus();
  void pollApproval();
  ticker = setInterval(() => {
    nowMs.value = Date.now();
    void companionOverview()
      .then((status) => (companion.value = status))
      .catch(() => undefined);
    void pollApproval();
    smsTick++;
    if (smsTick % 12 === 0 && smsOptedIn.value && smsGranted.value) void syncWalletSms();
  }, 2_500);
});

onUnmounted(() => {
  if (ticker !== undefined) clearInterval(ticker);
});

/**
 * The computer's «جرّب شاشة الموبايل»: take the line it is showing, fill the pair
 * fields from it, and connect once. It is the same call a scan would make, so what
 * the owner tries is the real link, not a rehearsal of it.
 *
 * Runs once. A phone that has already been linked is left alone — retyping the
 * address would undo a link the shop made this morning.
 */
async function tryoutLink(): Promise<void> {
  const payload = (props.tryoutPayload ?? '').trim();
  if (payload === '' || storedHost.value !== '') return;
  pastePayload.value = payload;
  const parsed = parsePairPayload(payload);
  if (parsed === null) return;
  hostAddress.value = formatHostAddress(parsed.host, parsed.port);
  hostCode.value = parsed.pairCode;
  await connectAndTest();
}
</script>

<template>
  <div class="page" data-phone-capture-screen>
    <div class="page-h">
      <h2>الالتقاط من الموبايل</h2>
      <span class="sub">
        صوّر الصنف واكتب الـ <bdi dir="auto">IMEI</bdi> والتكلفة هنا؛ الكمبيوتر هو اللي
        بيسجّله في الاستلام. مفيش قاعدة بيانات على الموبايل.
      </span>
      <span class="sp"></span>
      <span class="status" :data-tone="linkLine.tone" data-link-state>
        <span class="dot"></span>
        <Icon name="wifi" />
        {{ linkLine.label }}
      </span>
    </div>

    <!-- The one thing the screen is for: what is waiting, and the button that sends
         it. Placed above everything else so «مش بقدر» has no room to happen. -->
    <section v-if="waitingCount > 0" class="card send-banner" data-capture-send-banner>
      <div>
        <b>{{ dg(waitingCount) }} حاجة على الموبايل لسه ما اتبعتتش للكمبيوتر</b>
        <span class="muted">
          صنف أو مصروف — الزرار ده بيبعت كل اللي مستني، ولو ما وصلش هيقوللك السبب.
        </span>
      </div>
      <button
        type="button"
        class="btn primary"
        :disabled="pushing"
        data-capture-send-banner-push
        @click="pushAll"
      >
        <Icon name="wifi" />
        {{ pushing ? 'بيّبعت…' : 'ابعت للكمبيوتر' }}
      </button>
    </section>

    <p v-if="linkLine.detail !== ''" class="muted" data-capture-link-detail>
      {{ linkLine.detail }}
    </p>

    <!-- Owner approval by fingerprint/face (`0070`): shown only on a
         handset the owner marked as an approver. Exactly what is being
         approved, and its amount, before any finger touches the sensor. -->
    <section
      v-if="pendingApproval !== null"
      class="card approval-card"
      data-biometric-approval-card
      aria-live="polite"
    >
      <div class="card-h">
        <h3><Icon name="fingerprint" /> موافقة المالك مطلوبة</h3>
        <span v-if="demo" class="tag warn">تجربة</span>
        <span class="tag" data-biometric-approval-countdown>
          فاضل {{ num(approvalSecondsLeft) }} ثانية
        </span>
      </div>
      <p class="approval-what" data-biometric-approval-what>{{ pendingApproval.description }}</p>
      <p
        v-if="pendingApproval.amountMinor !== null"
        class="approval-amount"
        data-biometric-approval-amount
      >
        {{ money(pendingApproval.amountMinor) }}
      </p>
      <p class="muted">
        العملية دي مستنية على الكمبيوتر. وافق ببصمتك أو وشك، أو ارفض —
        والـ <bdi dir="auto">PIN</bdi> على الكمبيوتر بديل شغال دايمًا.
      </p>
      <div class="approval-actions">
        <button
          type="button"
          class="btn primary"
          :disabled="approvalBusy"
          data-biometric-approve
          @click="approveWithBiometric"
        >
          <Icon name="fingerprint" /> وافق بالبصمة
        </button>
        <button
          type="button"
          class="btn ghost danger"
          :disabled="approvalBusy"
          data-biometric-reject
          @click="rejectApproval"
        >
          ارفض
        </button>
      </div>
    </section>

    <!-- Approver key registration (`0071`): one tap makes this phone's
         Keystore key and registers its public half with the computer.
         The owner then designates the handset on the PC, with the PIN —
         registration alone approves nothing. -->
    <section v-if="storedHost !== ''" class="card" data-approver-key-card>
      <div class="card-h">
        <h3><Icon name="fingerprint" /> مفتاح البصمة</h3>
        <span v-if="demo" class="tag warn">تجربة</span>
      </div>
      <p class="muted">لو الموبايل ده هو موبايل المالك، فعّل مفتاح البصمة مرة واحدة.
        <InfoTip below label="عن مفتاح البصمة">المفتاح بيتعمل جوه الموبايل ومبيطلعش منه، والكمبيوتر بيسجّل نصّه العام بس. بعدها المالك يعتمد الموبايل من إعدادات الكمبيوتر بالـ PIN، وطلبات الموافقة توصله هنا ويوافق ببصمته بدل كتابة الـ PIN قدام حد.</InfoTip></p>
      <p v-if="approverKeyFingerprint !== ''" class="muted" data-approver-key-fingerprint>
        بصمة المفتاح المسجلة:
        <bdi dir="ltr" class="mono">{{ approverKeyFingerprint.slice(0, 16) }}…</bdi>
      </p>
      <div class="approval-actions">
        <button
          type="button"
          class="btn"
          :disabled="approverKeyBusy"
          data-activate-approver-key
          @click="activateApproverKey"
        >
          <Icon name="fingerprint" />
          {{ approverKeyBusy ? 'بيفعّل…' : 'تفعيل مفتاح البصمة' }}
        </button>
      </div>
    </section>

    <section class="card" data-capture-link>
      <div class="card-h">
        <h3>الربط بالكمبيوتر</h3>
        <span class="tag" :class="linkResult?.ok === true ? 'ok' : ''" data-capture-link-tag>
          <span v-if="linkResult?.ok === true" class="dot"></span>
          {{
            linkResult === null || linkResult === undefined
              ? 'لسه ما اتجرّبش'
              : linkResult.ok
                ? 'متّصل'
                : 'مش متّصل'
          }}
        </span>
      </div>

      <div v-if="storedHost !== '' && !linkEditing" class="remembered" data-capture-stored-host>
        <span>
          <template v-if="tryoutPayload !== undefined">
            الموبايل مربوط بكمبيوتر المحل
            <bdi dir="ltr" class="mono">{{ storedHost }}</bdi>
            — الكمبيوتر هو اللي كتبه، مش محتاج تكتبه هنا.
          </template>
          <template v-else>
            الموبايل متظبط على الكمبيوتر
            <bdi dir="ltr" class="mono">{{ storedHost }}</bdi>
            — مش محتاج تكتبه تاني.
          </template>
        </span>
        <span class="row" style="gap: 8px; margin-bottom: 0">
          <button
            type="button"
            class="btn sm"
            :disabled="linkBusy"
            data-capture-probe
            @click="probeStoredHost"
          >
            <Icon name="wifi" /> {{ linkBusy ? 'بيجرّب…' : 'جرّب الاتصال' }}
          </button>
          <button
            v-if="tryoutPayload === undefined"
            type="button"
            class="btn sm ghost"
            data-capture-change-host
            @click="linkEditing = true"
          >
            غيّر الكمبيوتر
          </button>
        </span>
      </div>

      <div v-if="storedHost === '' || linkEditing" class="stack" style="gap: 8px">
        <div class="field">
          <label for="mshop-paste">امسح أو الصق باركود الربط من الكمبيوتر</label>
          <div class="row" style="gap: 8px; margin-bottom: 0">
            <input
              id="mshop-paste"
              v-model="pastePayload"
              type="text"
              dir="ltr"
              style="flex: 1; min-width: 0"
              placeholder="MSHOP-PAIR|v1|اسم المحل|192.168.1.20:8787|PAIR-XXXX-XXXX-XXXX"
              data-capture-paste
            />
            <CameraScanButton :compact="true" data-capture-scan-pair @scan="onPairScan" />
          </div>
        </div>
        <div>
          <button type="button" class="btn sm" data-capture-use-payload @click="usePastedPayload">
            <Icon name="qr-code" /> خد العنوان من الكود
          </button>
        </div>
        <div class="row" style="gap: 8px">
          <div class="field" style="flex: 2">
            <label for="mshop-host">عنوان الكمبيوتر</label>
            <input
              id="mshop-host"
              v-model="hostAddress"
              type="text"
              dir="ltr"
              placeholder="192.168.1.20:8787"
              data-capture-host
            />
          </div>
          <div class="field" style="flex: 1">
            <label for="mshop-code">كود الربط</label>
            <input
              id="mshop-code"
              v-model="hostCode"
              type="text"
              dir="ltr"
              placeholder="PAIR-XXXX-XXXX-XXXX"
              data-capture-code
            />
          </div>
        </div>
      </div>

      <div class="row" style="gap: 8px">
        <button
          type="button"
          class="btn primary"
          :disabled="linkBusy"
          data-capture-connect
          @click="connectAndTest"
        >
          <Icon name="wifi" /> وصّل بالكمبيوتر
        </button>
        <button
          type="button"
          class="btn ghost"
          :disabled="pushing || waitingCount === 0"
          data-capture-push
          @click="pushAll"
        >
          {{ pushing ? 'بيّبعت…' : `ابعت اللي مستني (${num(waitingCount)})` }}
        </button>
      </div>

      <span class="muted" data-capture-device>
        الموبايل بعرّف نفسه باسم <bdi dir="rtl">{{ deviceName }}</bdi>
        (<bdi dir="auto">{{ deviceModel }}</bdi>) — وده السبب الوحيد لظهوره عند الكمبيوتر.
      </span>
    </section>

    <section class="card" data-capture-form>
      <div class="card-h">
        <h3>تسجيل صنف</h3>
        <span class="tag">
          <Icon name="camera" /> {{ num(photos.length) }} / {{ num(MAX_CAPTURE_PHOTOS) }} صورة
        </span>
      </div>

      <div class="stack" style="gap: 8px">
        <div class="field">
          <label for="mshop-name">اسم الصنف</label>
          <input
            id="mshop-name"
            v-model="productName"
            type="text"
            placeholder="آيفون 15 برو ماكس 256"
            data-capture-name
            @input="formTouched = true"
          />
        </div>

        <div class="row" style="gap: 8px">
          <div class="field" style="flex: 2">
            <label for="mshop-barcode">الباركود (اختياري)</label>
            <input
              id="mshop-barcode"
              v-model="barcode"
              type="text"
              dir="ltr"
              placeholder="6221234560011"
              data-capture-barcode
            />
          </div>
          <div class="field" style="flex: 1; justify-content: flex-end">
            <span class="label">امسح</span>
            <CameraScanButton
              :compact="true"
              label="امسح الباركود"
              data-capture-scan
              @scan="applyBarcodeScan"
            />
          </div>
        </div>

        <p v-if="knownProduct !== null" class="muted" data-capture-known>
          الكمبيوتر عنده صنف بنفس الباركود: «{{ knownProduct.name }}» — لو دي نفس القطعة،
          البعته هتنزل استلام عليها بدل ما يتعمل صنف جديد.
        </p>

        <div class="row" style="gap: 8px">
          <div class="field" style="flex: 1">
            <label for="mshop-qty">الكمية</label>
            <input id="mshop-qty" v-model.number="quantity" type="number" min="1" data-capture-qty />
          </div>
          <div class="field" style="flex: 1">
            <label for="mshop-cost">التكلفة ({{ moneyUnitWord() }})</label>
            <input
              id="mshop-cost"
              v-model="costPounds"
              type="text"
              inputmode="decimal"
              dir="ltr"
              data-capture-cost
            />
          </div>
          <div class="field" style="flex: 1">
            <span class="label">نوع المتابعة</span>
            <button
              type="button"
              class="chip"
              :class="{ on: serialized }"
              data-capture-serialized
              @click="serialized = !serialized"
            >
              <Icon name="fingerprint" /> صنف بـ <bdi dir="auto">IMEI</bdi>
            </button>
          </div>
        </div>

        <div v-if="serialized" class="field">
          <label for="mshop-imeis">أرقام الـ <bdi dir="auto">IMEI</bdi> — سطر لكل قطعة</label>
          <textarea id="mshop-imeis" v-model="imeiText" rows="3" dir="ltr" data-capture-imeis></textarea>
          <CameraScanButton
            label="امسح الـ IMEI"
            hint="أول ١٥ رقم اللي قدامك على علبة الموبايل."
            data-capture-scan-imei
            @scan="applyImeiScan"
          />
          <small class="hint">{{ num(imeis.length) }} رقم ظاهر من اللي كتبته</small>
        </div>

        <div class="field">
          <span class="label">صور الصنف</span>
          <input
            type="file"
            accept="image/*"
            capture="environment"
            multiple
            data-capture-photos
            @change="pickPhotos"
          />
          <small class="hint">بتتصغّر لصورة رمادية ١٩٢ قبل ما تتبعت.</small>
        </div>

        <div v-if="photos.length > 0" class="row" style="gap: 6px; flex-wrap: wrap">
          <button
            v-for="(photo, index) in photos"
            :key="index"
            type="button"
            class="chip photo"
            data-capture-photo
            @click="dropPhoto(index)"
          >
            <img :src="photo" alt="صورة الصنف" />
            <span class="cnt">شيل</span>
          </button>
        </div>

        <p
          v-if="draftError !== null && (formTouched || productName.trim() !== '' || barcode !== '')"
          class="warn"
          data-capture-error
        >
          {{ draftError }}
        </p>

        <div class="row" style="gap: 8px">
          <button
            type="button"
            class="btn primary"
            :disabled="draftError !== null || saving"
            data-capture-save
            @click="saveCapture"
          >
            احفظ على الموبايل
          </button>
          <button type="button" class="btn ghost" :disabled="saving" data-capture-reset @click="resetForm">
            نظّف الخانات
          </button>
        </div>
      </div>
    </section>

    <section class="card" data-capture-expense>
      <div class="card-h">
        <h3>تسجيل مصروف</h3>
        <span class="tag"><Icon name="hand-coins" /> بيتبعت زي الصنف بالظبط</span>
      </div>

      <div class="stack" style="gap: 8px">
        <div class="row" style="gap: 8px">
          <div class="field" style="flex: 2">
            <label for="mshop-exp-cat">البند</label>
            <input
              id="mshop-exp-cat"
              v-model="expenseCategory"
              type="text"
              maxlength="80"
              placeholder="إيجار، كهربا، مرتب، صيانة…"
              data-capture-expense-category
              @input="expenseTouched = true"
            />
          </div>
          <div class="field" style="flex: 1">
            <label for="mshop-exp-amount">المبلغ ({{ moneyUnitWord() }})</label>
            <input
              id="mshop-exp-amount"
              v-model="expenseAmountText"
              type="text"
              inputmode="decimal"
              dir="ltr"
              data-capture-expense-amount
              @input="expenseTouched = true"
            />
          </div>
        </div>

        <div class="field">
          <label for="mshop-exp-note">ملاحظة (اختياري)</label>
          <input
            id="mshop-exp-note"
            v-model="expenseNote"
            type="text"
            :maxlength="MAX_EXPENSE_NOTE_CHARS"
            placeholder="إيجار شهر أكتوبر — دفعت لمحمد"
            data-capture-expense-note
            @input="expenseTouched = true"
          />
        </div>

        <div class="field">
          <span class="label">الفلوس جاية منين؟</span>
          <div class="row" style="gap: 6px">
            <button
              type="button"
              class="chip"
              :class="{ on: expensePaidFrom === 'outside' }"
              data-capture-expense-from="outside"
              @click="expensePaidFrom = 'outside'"
            >
              من برّه الدرج
            </button>
            <button
              type="button"
              class="chip"
              :class="{ on: expensePaidFrom === 'drawer' }"
              data-capture-expense-from="drawer"
              @click="expensePaidFrom = 'drawer'"
            >
              من الدرج
            </button>
          </div>
          <small class="hint">
            «من الدرج» بيتسجّل بس لو فيه وردية مفتوحة على الكمبيوتر. لو الدرج مقفول، اختار
            «من برّه الدرج» — غير كده الكمبيوتر هيرفض المسودة ويقول السبب.
          </small>
        </div>

        <p v-if="expenseProblem !== null" class="warn" data-capture-expense-error>
          {{ expenseProblem }}
        </p>

        <div class="row" style="gap: 8px">
          <button
            type="button"
            class="btn primary"
            :disabled="expenseDraftError !== null || expenseSaving"
            data-capture-expense-save
            @click="saveExpense"
          >
            احفظ المصروف على الموبايل
          </button>
        </div>
        <span class="muted">
          بيتحفظ هنا مع باقي اللي مستني — وبيتبعت للكمبيوتر بنفس زر «ابعت للكمبيوتر» تحت.
        </span>
      </div>
    </section>

    <section class="card" data-wallet-sms-card>
      <div class="card-h"><h3>رسايل المحافظ والبنك</h3></div>
      <p class="muted">اختياري.
        <InfoTip below label="عن رسايل المحافظ والبنك">بيقرا بس رسايل VF-Cash وet money وQNB EGYPT، وبيبعت العملية للكمبيوتر مستنية موافقتك في قسم المحافظ. نص الرسالة نفسه وأي كود ما بيطلعوش من الموبايل، والعروض ما بتتحسبش.</InfoTip></p>
      <div class="field">
        <label class="lbl">اسم الحساب على الموبايل ده (لتمييزه عن غيره)</label>
        <input v-model="smsLabel" class="in" placeholder="مثلاً: فودافون المحل" data-wallet-sms-label />
      </div>
      <div class="row" style="gap: 8px; margin-top: 8px">
        <button v-if="!smsOptedIn || !smsGranted" type="button" class="btn primary" :disabled="smsBusy" data-wallet-sms-enable @click="enableWalletSms">
          فعّل رسايل المحافظ
        </button>
        <template v-else>
          <button type="button" class="btn primary" :disabled="smsBusy" data-wallet-sms-sync @click="syncWalletSms">
            ابعت الجديد للكمبيوتر
          </button>
          <button type="button" class="btn ghost" :disabled="smsBusy" data-wallet-sms-disable @click="disableWalletSms">
            وقّفها
          </button>
        </template>
      </div>
    </section>

    <section class="card" data-capture-outbox>
      <div class="card-h">
        <h3>اللي على الموبايل</h3>
        <span class="muted">
          {{ num(counts.waiting) }} مستنية · {{ num(counts.delivered) }} وصلت ·
          {{ num(counts.failed) }} مرفوضة
        </span>
        <span class="sp"></span>
        <button
          type="button"
          class="btn sm primary"
          :disabled="pushing || waitingCount === 0"
          data-outbox-push
          @click="pushAll"
        >
          <Icon name="wifi" />
          {{ pushing ? 'بيّبعت…' : `ابعت للكمبيوتر (${num(waitingCount)})` }}
        </button>
        <button
          v-if="counts.delivered > 0"
          type="button"
          class="btn sm ghost"
          data-capture-clear
          @click="clearDelivered"
        >
          شيل اللي اتسلّم
        </button>
      </div>

      <div v-if="outbox.length === 0" class="muted" style="padding: 8px 0" data-outbox-empty>
        مفيش صنف مستني البعته.
      </div>
      <div v-for="draft in outbox" :key="draft.id" class="s-row" data-outbox-row>
        <span class="t-ico">
          <Icon :name="draft.kind === 'expense' ? 'hand-coins' : 'boxes'" />
        </span>
        <div class="t">
          <b>{{ draft.kind === 'expense' ? draft.expenseCategory : draft.productName }}</b>
          <small v-if="draft.kind === 'expense'">
            مصروف · {{ money(draft.expenseAmountMinor) }} ·
            {{ draft.expensePaidFrom === 'drawer' ? 'من الدرج' : 'من برّه الدرج' }}
            <template v-if="draft.expenseNote !== ''"> · {{ draft.expenseNote }}</template>
          </small>
          <small v-else>
            {{ num(draft.quantity) }} قطعة
            <template v-if="draft.imeis.length > 0">
              · {{ num(draft.imeis.length) }} <bdi dir="auto">IMEI</bdi>
            </template>
            <template v-if="draft.photos.length > 0">
              · {{ num(draft.photos.length) }} صورة
            </template>
          </small>
          <small :class="draft.pushError ? 'warn' : 'muted'" data-outbox-state>
            {{ intakeProgressLabel(draft, nowMs, num) }}
          </small>
        </div>
      </div>
    </section>
  </div>
</template>

<style scoped>
.send-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  border-color: var(--accent-fill);
}

.remembered {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  padding: 8px 10px;
  border-radius: 10px;
  background: var(--surface-2);
  font-size: 0.85rem;
}

.warn {
  color: #8a3b12;
  font-size: 0.82rem;
  font-weight: 600;
}

.chip.photo {
  flex-direction: column;
  gap: 2px;
  padding: 4px;
}

.chip.photo img {
  width: 64px;
  height: 64px;
  object-fit: cover;
  border-radius: 8px;
}

.status[data-tone='ok'] .dot {
  background: #0f766e;
}

.status[data-tone='warn'] .dot {
  background: #b45309;
}

.status[data-tone='err'] .dot {
  background: #be123c;
}
.approval-card { border-color: var(--accent-text, var(--border-strong)); }
.approval-what { font-size: 1.15rem; font-weight: 700; margin: 4px 0 0; }
.approval-amount { font-size: 1.6rem; font-weight: 800; margin: 2px 0 6px; }
.approval-actions { display: flex; gap: 10px; margin-top: 12px; }
.approval-actions .btn { flex: 1; min-height: 48px; justify-content: center; }
</style>
