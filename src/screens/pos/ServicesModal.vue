<script setup lang="ts">
/**
 * Quick services modal (`F9` — خدمات سريعة: محافظ · كروت شحن · فواتير)
 * (Plan item 1.10, `ADR-025`, `ADR-016` #35, `PLAN.md` §9, §19, `docs/ui/mockup-v1/pos.js`).
 */
import { computed, nextTick, onMounted, ref, watch } from 'vue';

import { describeError } from '../../api/errors';
import {
  recordServiceOp,
  recordWalletOp,
  walletsOverview,
  type WalletSummary,
} from '../../api/wallet';
import {
  bindFrozenOpRequest,
  BILL_TYPES,
  CHANGED_AFTER_FAILURE_WARNING,
  computeTieredFeeMinor,
  drawerCashDeltaForCustomerOp,
  feeTierForAmount,
  parseFeeTiers,
  RECHARGE_CARD_VALUES,
  readLastWalletDirection,
  rememberWalletDirection,
  resolveServiceFeeMinor,
  resolveWalletPeriodBounds,
  TELECOM_OPERATORS,
  walletBalanceAfterCustomerOp,
  walletOpSnapshot,
  walletOpSnapshotsEqual,
  walletReceiptFromServerOp,
  type FrozenOpRequest,
  type WalletDirection,
  type WalletOpSnapshot,
} from '../wallets/wallets';
import { normalizeEgyptianPhone } from './receipt';
import { isDummyPhone } from '../../ui/phone';
import { copyWhatsAppMessage, openWhatsAppChat } from '../../ui/whatsapp';
import { appearance } from '../../ui/appearance';
import { money, moneyInputValue, moneyUnitWord, num, parseMoney } from '../../ui/format';
import Icon from '../../ui/Icon.vue';
import type { IconName } from '../../ui/icons';
import Modal from '../../ui/Modal.vue';
import CustomerPhoneField from '../../components/CustomerPhoneField.vue';
import { toast } from '../../ui/toast';

export type ServicesTab = 'wallet' | 'cards' | 'bills';

const props = withDefaults(
  defineProps<{
    initialTab?: ServicesTab;
    initialWalletId?: string | null;
    /**
     * Balances/fees are the manager's; the backend zeroes them for a seller, so a
     * seller must neither see them nor be blocked by the zeroed balance. Defaults
     * to the safe side (hidden, never blocked) when a caller forgets to say.
     */
    isManager?: boolean;
  }>(),
  {
    initialTab: 'wallet',
    initialWalletId: null,
    isManager: false,
  }
);

const emit = defineEmits<{
  close: [];
  recorded: [];
}>();

const tab = ref<ServicesTab>(props.initialTab);
const wallets = ref<readonly WalletSummary[]>([]);
const loading = ref(false);
const busy = ref(false);

// --- Wallet tab state ---
// One last-used direction for every door (POS, wallets screen, F9): whichever
// way the last op went is how the modal opens, wherever it was opened from.
const walletType = ref<WalletDirection>(readLastWalletDirection());
function setWalletType(direction: WalletDirection): void {
  walletType.value = direction;
  rememberWalletDirection(direction);
}
const selectedWalletId = ref<string>(props.initialWalletId ?? 'vf');
const svcAmtText = ref('');
const svcFeeText = ref('');
const svcFeeTouched = ref(false);
const svcNoteText = ref('');
const svcCustomerText = ref('');
// Mockup (owner-approved): customer number and note start as dashed
// «+» chips and open into fields only when needed.
const showSvcCustomer = ref(false);
const showSvcNote = ref(false);
// Idempotency: the request id is bound to the FROZEN snapshot of the payload
// that was sent. An unchanged retry reuses id + snapshot verbatim; changing
// any field after a failure mints a fresh id (with a duplicate warning),
// never the old id carrying new numbers. Dropped only after success.
const walletFrozen = ref<FrozenOpRequest | null>(null);
const cardFrozen = ref<FrozenOpRequest | null>(null);
const billFrozen = ref<FrozenOpRequest | null>(null);
const walletFailed = ref(false);
const cardFailed = ref(false);
const billFailed = ref(false);
// After a wallet op with a customer number: the receipt waits here instead of
// the modal closing, so WhatsApp is one tap and «تمام» is the other.
const receiptPanel = ref<{ number: string; text: string; status: string } | null>(null);
const svcAmtInput = ref<HTMLInputElement | null>(null);
const svcFeeInput = ref<HTMLInputElement | null>(null);

// --- Cards tab state ---
const cardOpId = ref<string>('vf');
const cardAmtText = ref('50');
const cardFeeText = ref('');
const cardFeeTouched = ref(false);
const cardNoteText = ref('');
const cardFeeInput = ref<HTMLInputElement | null>(null);

// --- Bills tab state ---
const billTypeId = ref<string>('net');
const billAmtText = ref('');
const billAcctText = ref('');
const billFeeText = ref('');
const billFeeTouched = ref(false);
const billFeeInput = ref<HTMLInputElement | null>(null);

const isAutoFee = computed<boolean>(() => appearance.serviceFeeMode === 'auto');
const feePctNum = computed<number>(() =>
  Math.max(0, Math.min(20, parseInt(appearance.serviceFeePct, 10) || 1))
);
const feeMinEgp = computed<number>(() =>
  Math.max(0, parseInt(appearance.serviceFeeMin, 10) || 5)
);
const billFeeDefaultEgp = computed<number>(() =>
  Math.max(0, parseInt(appearance.billFee, 10) || 5)
);

const visibleWallets = computed<readonly WalletSummary[]>(() =>
  wallets.value.filter((w) => !w.wallet.hidden)
);

const selectedWallet = computed<WalletSummary | null>(() => {
  const list = visibleWallets.value;
  if (list.length === 0) return null;
  return (
    list.find((w) => w.wallet.id === selectedWalletId.value) ?? list[0] ?? null
  );
});

const svcAmtMinor = computed<number>(() => {
  const m = parseMoney(svcAmtText.value);
  return m !== null && m > 0 ? m : 0;
});

const feeTiers = computed(() => parseFeeTiers(appearance.serviceFeeTiers));
const activeTier = computed(() => feeTierForAmount(svcAmtMinor.value, feeTiers.value));
const autoWalletFeeMinor = computed<number>(() => {
  // Per-wallet rule wins over the global default (`0073`); «global»
  // keeps the settings tiers/percent exactly as before.
  const w = selectedWallet.value?.wallet;
  if (w && svcAmtMinor.value > 0) {
    if (w.feeMode === 'fixed') return w.feeFixedMinor;
    if (w.feeMode === 'percent') {
      return Math.max(w.feeMinMinor, Math.ceil((svcAmtMinor.value * w.feePercentBp) / 10000));
    }
    if (w.feeMode === 'tiers') {
      return computeTieredFeeMinor(svcAmtMinor.value, parseFeeTiers(w.feeTiers), feePctNum.value, feeMinEgp.value * 100);
    }
  }
  return computeTieredFeeMinor(
    svcAmtMinor.value,
    feeTiers.value,
    feePctNum.value,
    feeMinEgp.value * 100
  );
});
const feeHint = computed<string>(() => {
  if (!isAutoFee.value) return 'مش ثابتة، اكتبها (لو مفيش اكتب 0)';
  const tier = activeTier.value;
  if (tier) {
    const range =
      tier.upToEgp === null
        ? 'فوق آخر شريحة'
        : `لحد ${money(tier.upToEgp * 100)}`;
    return `شريحة ${range}: ${num(tier.pct)}٪، وأقل حاجة ${money(Math.round(tier.minEgp * 100))}. تقدر تغيّرها`;
  }
  return `محسوبة ${num(feePctNum.value)}٪، وأقل حاجة ${money(feeMinEgp.value * 100)}. تقدر تغيّرها`;
});

watch(
  [svcAmtMinor, isAutoFee, autoWalletFeeMinor],
  () => {
    if (isAutoFee.value && !svcFeeTouched.value) {
      svcFeeText.value =
        svcAmtMinor.value > 0 ? moneyInputValue(autoWalletFeeMinor.value) : '';
    }
  },
  { immediate: true }
);

const resolvedWalletFeeMinor = computed<number | null>(() =>
  resolveServiceFeeMinor(
    svcFeeText.value,
    appearance.serviceFeeMode,
    autoWalletFeeMinor.value
  )
);

const previewWalletFeeMinor = computed<number>(
  () => resolvedWalletFeeMinor.value ?? 0
);

const afterBalanceMinor = computed<number>(() => {
  const w = selectedWallet.value;
  if (!w) return 0;
  return walletBalanceAfterCustomerOp(
    w.balanceMinor,
    walletType.value,
    svcAmtMinor.value
  );
});

const drawerDeltaMinor = computed<number>(() =>
  drawerCashDeltaForCustomerOp(
    walletType.value,
    svcAmtMinor.value,
    previewWalletFeeMinor.value
  )
);

const insufficientWalletBalance = computed<boolean>(() => {
  if (!props.isManager) return false; // zeroed balance must never block a seller
  const w = selectedWallet.value;
  if (!w || walletType.value !== 'deposit' || svcAmtMinor.value <= 0) {
    return false;
  }
  return svcAmtMinor.value > w.balanceMinor;
});

const overDailyLimit = computed<boolean>(() => {
  if (!props.isManager) return false;
  const w = selectedWallet.value;
  if (!w || svcAmtMinor.value <= 0 || w.wallet.dailyLimitMinor <= 0) {
    return false;
  }
  return w.today.usedMinor + svcAmtMinor.value > w.wallet.dailyLimitMinor;
});

const afterLowAlert = computed<boolean>(() => {
  if (!props.isManager) return false;
  const w = selectedWallet.value;
  if (
    !w ||
    walletType.value !== 'deposit' ||
    svcAmtMinor.value <= 0 ||
    insufficientWalletBalance.value ||
    w.wallet.minAlertMinor <= 0
  ) {
    return false;
  }
  return afterBalanceMinor.value < w.wallet.minAlertMinor;
});

const afterOverMax = computed<boolean>(() => {
  if (!props.isManager) return false;
  const w = selectedWallet.value;
  if (
    !w ||
    walletType.value !== 'withdraw' ||
    svcAmtMinor.value <= 0 ||
    w.wallet.maxLimitMinor <= 0
  ) {
    return false;
  }
  return afterBalanceMinor.value > w.wallet.maxLimitMinor;
});

// --- Cards computed ---
const cardAmtMinor = computed<number>(() => {
  const m = parseMoney(cardAmtText.value);
  return m !== null && m > 0 ? m : 0;
});

const autoCardFeeMinor = computed<number>(() =>
  isAutoFee.value ? Math.min(500, Math.max(100, Math.round(cardAmtMinor.value * 0.05))) : 0
);

const resolvedCardFeeMinor = computed<number | null>(() =>
  resolveServiceFeeMinor(
    cardFeeText.value,
    appearance.serviceFeeMode,
    autoCardFeeMinor.value
  )
);

// --- Bills computed ---
const billAmtMinor = computed<number>(() => {
  const m = parseMoney(billAmtText.value);
  return m !== null && m > 0 ? m : 0;
});

const autoBillFeeMinor = computed<number>(() => billFeeDefaultEgp.value * 100);

watch(
  [isAutoFee, autoBillFeeMinor],
  () => {
    if (isAutoFee.value && !billFeeTouched.value) {
      billFeeText.value = String(billFeeDefaultEgp.value);
    }
  },
  { immediate: true }
);

const resolvedBillFeeMinor = computed<number | null>(() =>
  resolveServiceFeeMinor(
    billFeeText.value,
    appearance.serviceFeeMode,
    autoBillFeeMinor.value
  )
);

function currentWalletSnapshot(): WalletOpSnapshot {
  const customerRaw = svcCustomerText.value.trim();
  return walletOpSnapshot({
    walletId: selectedWallet.value?.wallet.id ?? null,
    kind: walletType.value,
    amountMinor: svcAmtMinor.value,
    feeMinor: resolvedWalletFeeMinor.value ?? -1,
    note: svcNoteText.value.trim() || null,
    customerNumber: customerRaw
      ? normalizeEgyptianPhone(customerRaw) || customerRaw
      : null,
  });
}
function currentCardSnapshot(): WalletOpSnapshot {
  const op =
    TELECOM_OPERATORS.find((o) => o.id === cardOpId.value) ??
    TELECOM_OPERATORS[0];
  return walletOpSnapshot({
    kind: 'card',
    serviceType: `كارت شحن ${op.name} ${money(cardAmtMinor.value)}`,
    reference: op.id,
    amountMinor: cardAmtMinor.value,
    feeMinor: resolvedCardFeeMinor.value ?? -1,
    note: cardNoteText.value.trim() || null,
  });
}
function currentBillSnapshot(): WalletOpSnapshot {
  const bt =
    BILL_TYPES.find((b) => b.id === billTypeId.value) ?? BILL_TYPES[0];
  return walletOpSnapshot({
    kind: 'bill',
    serviceType: bt.id,
    reference: billAcctText.value.trim() || null,
    amountMinor: billAmtMinor.value,
    feeMinor: resolvedBillFeeMinor.value ?? -1,
    note: bt.name,
  });
}
const walletChangedAfterFailure = computed<boolean>(
  () =>
    walletFailed.value &&
    walletFrozen.value !== null &&
    !walletOpSnapshotsEqual(walletFrozen.value.snapshot, currentWalletSnapshot())
);
const cardChangedAfterFailure = computed<boolean>(
  () =>
    cardFailed.value &&
    cardFrozen.value !== null &&
    !walletOpSnapshotsEqual(cardFrozen.value.snapshot, currentCardSnapshot())
);
const billChangedAfterFailure = computed<boolean>(
  () =>
    billFailed.value &&
    billFrozen.value !== null &&
    !walletOpSnapshotsEqual(billFrozen.value.snapshot, currentBillSnapshot())
);

async function loadWallets(): Promise<void> {
  loading.value = true;
  try {
    const bounds = resolveWalletPeriodBounds('today');
    const overview = await walletsOverview(
      bounds.todayFromMs,
      bounds.periodFromMs,
      bounds.periodToMs,
      null,
      20
    );
    wallets.value = overview.wallets;
    const firstVisible = visibleWallets.value[0];
    if (
      firstVisible &&
      !visibleWallets.value.some((w) => w.wallet.id === selectedWalletId.value)
    ) {
      selectedWalletId.value = firstVisible.wallet.id;
    }
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    loading.value = false;
  }
}

onMounted(async () => {
  await loadWallets();
  await nextTick();
  svcAmtInput.value?.focus();
});

async function submitWalletOp(): Promise<void> {
  if (busy.value) return;
  const w = selectedWallet.value;
  if (!w) {
    toast('مفيش محافظ مفعّلة، فعّل محفظة من الإعدادات', 'err');
    return;
  }
  if (svcAmtMinor.value <= 0) {
    toast('اكتب المبلغ', 'err');
    svcAmtInput.value?.focus();
    return;
  }
  const feeMinor = resolvedWalletFeeMinor.value;
  if (feeMinor === null) {
    toast('اكتب العمولة، ولو مفيش عمولة اكتب 0', 'err');
    svcFeeInput.value?.focus();
    return;
  }
  if (feeMinor < 0 || feeMinor > svcAmtMinor.value) {
    toast('العمولة أكبر من المبلغ', 'err');
    svcFeeInput.value?.focus();
    return;
  }
  if (insufficientWalletBalance.value) {
    toast(
      `رصيد ${w.wallet.name} (${money(w.balanceMinor)}) مش كافي، اشحن المحفظة الأول`,
      'err'
    );
    return;
  }

  const bound = bindFrozenOpRequest(walletFrozen.value, currentWalletSnapshot());
  if (bound.changed && walletFailed.value) {
    toast(CHANGED_AFTER_FAILURE_WARNING, 'info', 6000);
  }
  walletFrozen.value = bound.request;
  const snap = bound.request.snapshot;
  busy.value = true;
  try {
    const op = await recordWalletOp(
      snap.walletId as string,
      snap.kind as WalletDirection,
      snap.amountMinor,
      snap.feeMinor,
      snap.note,
      snap.customerNumber,
      bound.request.requestId
    );
    walletFrozen.value = null;
    walletFailed.value = false;
    if (op.kind === 'deposit' || op.kind === 'withdraw') {
      rememberWalletDirection(op.kind);
    }
    // Success + receipt speak about the SERVER op that actually saved, never
    // the current form: on a recovered retry the two can differ.
    const serverWalletName =
      wallets.value.find((x) => x.wallet.id === op.walletId)?.wallet.name ??
      op.walletId ??
      w.wallet.name;
    const kindLabel = op.kind === 'deposit' ? 'إيداع' : 'سحب';
    toast(
      props.isManager
        ? `اتسجّلت عملية ${kindLabel} محفظة ${serverWalletName}: ${money(Math.abs(op.amountMinor))}` +
            (op.feeMinor > 0 ? `، العمولة ${money(op.feeMinor)}` : '')
        : 'اتسجّلت عملية المحفظة',
      'ok'
    );
    emit('recorded');
    const receipt = walletReceiptFromServerOp(op, serverWalletName, appearance.shopName);
    const waNumber = normalizeEgyptianPhone(receipt?.number);
    if (receipt && waNumber && !isDummyPhone(receipt.number)) {
      receiptPanel.value = {
        number: waNumber,
        text: receipt.text,
        status: '',
      };
    } else {
      if (receipt && isDummyPhone(receipt.number)) {
        toast('رقم العميل هو الرقم الافتراضي الوهمي (01000000000) — الإيصال ما اتفتحش واتساب', 'err', 5000);
      }
      emit('close');
    }
  } catch (err) {
    walletFailed.value = true;
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

async function sendServiceWhatsApp(): Promise<void> {
  if (!receiptPanel.value) return;
  const outcome = await openWhatsAppChat({
    phone: receiptPanel.value.number,
    message: receiptPanel.value.text,
    kind: 'service',
  });
  receiptPanel.value.status = outcome.note;
  toast(outcome.note, outcome.ok ? 'ok' : 'err', outcome.ok ? 3500 : 6000);
}

async function copyServiceMessage(): Promise<void> {
  if (!receiptPanel.value) return;
  const copied = await copyWhatsAppMessage(receiptPanel.value.text);
  receiptPanel.value.status = copied
    ? 'رسالة الإيصال اتنسخت، الصقها في واتساب وابعت.'
    : 'الرسالة ما اتنسختش — انسخها يدويًا من الشاشة.';
  toast(receiptPanel.value.status, copied ? 'ok' : 'err', 5000);
}

function pickCardVal(valEgp: number): void {
  cardAmtText.value = String(valEgp);
  if (isAutoFee.value && !cardFeeTouched.value) {
    cardFeeText.value = moneyInputValue(autoCardFeeMinor.value);
  }
}

async function submitCardOp(): Promise<void> {
  if (busy.value) return;
  if (cardAmtMinor.value <= 0) {
    toast('اكتب أو اختار فئة كارت الشحن', 'err');
    return;
  }
  const feeMinor = resolvedCardFeeMinor.value;
  if (feeMinor === null) {
    toast('اكتب العمولة، ولو مفيش عمولة اكتب 0', 'err');
    cardFeeInput.value?.focus();
    return;
  }
  const bound = bindFrozenOpRequest(cardFrozen.value, currentCardSnapshot());
  if (bound.changed && cardFailed.value) {
    toast(CHANGED_AFTER_FAILURE_WARNING, 'info', 6000);
  }
  cardFrozen.value = bound.request;
  const snap = bound.request.snapshot;
  busy.value = true;
  try {
    const op = await recordServiceOp(
      'card',
      snap.serviceType as string,
      snap.reference,
      snap.amountMinor,
      snap.feeMinor,
      snap.note,
      bound.request.requestId
    );
    cardFrozen.value = null;
    cardFailed.value = false;
    toast(
      `اتسجّل ${op.serviceType ?? 'كارت شحن'} (${money(op.amountMinor + op.feeMinor)})`,
      'ok'
    );
    emit('recorded');
    emit('close');
  } catch (err) {
    cardFailed.value = true;
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

async function submitBillOp(): Promise<void> {
  if (busy.value) return;
  if (billAmtMinor.value <= 0) {
    toast('اكتب مبلغ الفاتورة', 'err');
    return;
  }
  const feeMinor = resolvedBillFeeMinor.value;
  if (feeMinor === null) {
    toast('اكتب رسوم الخدمة، ولو مفيش رسوم اكتب 0', 'err');
    billFeeInput.value?.focus();
    return;
  }
  const bound = bindFrozenOpRequest(billFrozen.value, currentBillSnapshot());
  if (bound.changed && billFailed.value) {
    toast(CHANGED_AFTER_FAILURE_WARNING, 'info', 6000);
  }
  billFrozen.value = bound.request;
  const snap = bound.request.snapshot;
  busy.value = true;
  try {
    const op = await recordServiceOp(
      'bill',
      snap.serviceType as string,
      snap.reference,
      snap.amountMinor,
      snap.feeMinor,
      snap.note,
      bound.request.requestId
    );
    billFrozen.value = null;
    billFailed.value = false;
    toast(
      `اتسجّل دفع فاتورة ${op.note ?? op.serviceType ?? ''} (${money(op.amountMinor + op.feeMinor)})`,
      'ok'
    );
    emit('recorded');
    emit('close');
  } catch (err) {
    billFailed.value = true;
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Modal
    title="خدمات سريعة"
    sub="محافظ · كروت شحن · دفع فواتير"
    size="wide"
    @close="emit('close')"
  >
    <div data-services-modal>
      <div v-if="receiptPanel" data-svc-receipt-panel>
        <div class="note" style="margin-bottom: 12px">
          <Icon name="check" />
          <span>
            اتسجّلت العملية. الإيصال جاهز يتبعت واتساب على
            <b class="mono" dir="ltr">{{ receiptPanel.number }}</b>
            — دوس الزر وهيفتح المحادثة والرسالة مكتوبة، وانت اللي بتدوس إرسال هناك.
          </span>
        </div>
        <pre class="svc-receipt-text" style="white-space: pre-wrap; margin: 0">{{ receiptPanel.text }}</pre>
        <p v-if="receiptPanel.status" class="hint" role="status" data-svc-receipt-status>
          {{ receiptPanel.status }}
        </p>
      </div>
      <template v-else>
      <div class="tabs" style="margin-bottom: 14px">
        <button
          type="button"
          class="tab"
          :class="{ on: tab === 'wallet' }"
          data-svc-tab="wallet"
          @click="tab = 'wallet'"
        >
          محافظ
        </button>
        <button
          type="button"
          class="tab"
          :class="{ on: tab === 'cards' }"
          data-svc-tab="cards"
          @click="tab = 'cards'"
        >
          كروت شحن
        </button>
        <button
          type="button"
          class="tab"
          :class="{ on: tab === 'bills' }"
          data-svc-tab="bills"
          @click="tab = 'bills'"
        >
          فواتير
        </button>
      </div>

      <!-- TAB 1: WALLETS -->
      <div v-if="tab === 'wallet'" data-svc-wallet-panel>
        <div v-if="!selectedWallet && !loading" class="empty">
          <Icon name="wallet" />
          <p>مفيش محافظ مفعّلة، فعّل محفظة من الإعدادات</p>
        </div>

        <form v-else-if="selectedWallet" @submit.prevent="submitWalletOp">
          <!-- السحب على اليمين والإيداع على الشمال (طلب صاحب المحل، 2026-11-02):
               الأول في الصفحة العربية بيقع على اليمين، فالسحب هو الأول. -->
          <div class="g2 svc-dir" style="margin-bottom: 12px">
            <button
              type="button"
              class="btn"
              :class="walletType === 'withdraw' ? 'primary' : 'ghost'"
              data-svc-wallet-type="withdraw"
              @click="setWalletType('withdraw')"
            >
              <Icon name="arrow-up-from-line" />
              <span>سحب (العميل بيحوّل على محفظتك، وانت بتديله كاش)</span>
            </button>
            <button
              type="button"
              class="btn"
              :class="walletType === 'deposit' ? 'primary' : 'ghost'"
              data-svc-wallet-type="deposit"
              @click="setWalletType('deposit')"
            >
              <Icon name="arrow-down-to-line" />
              <span>إيداع (العميل بيدفع كاش، وانت بتحوّل من محفظتك)</span>
            </button>
          </div>

          <div class="wallets svc-cards" style="margin-bottom: 12px">
            <button
              v-for="ws in visibleWallets"
              :key="ws.wallet.id"
              type="button"
              class="wallet"
              :class="{ on: ws.wallet.id === selectedWallet.wallet.id }"
              :data-svc-wallet="ws.wallet.id"
              @click="selectedWalletId = ws.wallet.id"
            >
              <span class="t">
                <b><span class="wl-dot" :style="{ background: ws.wallet.color }"></span><bdi dir="auto">{{ ws.wallet.name }}</bdi></b>
                <small v-if="isManager" class="num">{{ money(ws.balanceMinor) }}</small>
              </span>
            </button>
          </div>

          <div
            v-if="walletType === 'withdraw' && selectedWallet.wallet.number"
            class="wl-pay-to"
            style="margin-bottom: 12px"
            data-svc-pay-to
          >
            <Icon name="smartphone" />
            <span>
              خلّي العميل يحوّل على
              <b class="mono" dir="ltr">{{ selectedWallet.wallet.number }}</b>
            </span>
          </div>

          <div class="svc-row2">
            <div class="field">
              <label class="lbl" for="svc-amt">المبلغ ({{ moneyUnitWord() }})</label>
              <input
                id="svc-amt"
                ref="svcAmtInput"
                v-model="svcAmtText"
                class="in lg"
                :class="{ mono: svcAmtText !== '' }"
                :dir="svcAmtText ? 'ltr' : 'rtl'"
                inputmode="decimal"
                placeholder="1000"
                data-svc-amt
              />
            </div>

            <div class="field">
              <label class="lbl" for="svc-fee">العمولة ({{ moneyUnitWord() }})</label>
              <span class="fee-wrap">
                <input
                  id="svc-fee"
                  ref="svcFeeInput"
                  v-model="svcFeeText"
                  class="in lg"
                  :class="{ mono: svcFeeText !== '' }"
                  :dir="svcFeeText ? 'ltr' : 'rtl'"
                  inputmode="decimal"
                  :placeholder="isAutoFee ? '0' : 'اكتبها'"
                  data-svc-fee
                  @input="svcFeeTouched = true"
                />
                <button
                  type="button"
                  class="fee-none"
                  :class="{ on: svcFeeText === '0' }"
                  title="من غير رسوم"
                  aria-label="من غير رسوم"
                  data-svc-no-fee
                  @click="svcFeeText = '0'; svcFeeTouched = true"
                >
                  <Icon name="banknote-x" />
                </button>
              </span>
              <small class="hint">{{ feeHint }} · دوس علامة الفلوس عليها غلط = من غير رسوم</small>
            </div>
          </div>

          <!-- رقم العميل والملاحظة: أزرار متقطعة بتفتح الحقل عند الحاجة
               (الموك أب المعتمد)، ورقم العميل من العملاء المتسجلين. -->
          <div v-if="!showSvcCustomer && !showSvcNote" class="svc-more">
            <button type="button" class="svc-more-chip" data-svc-show-customer @click="showSvcCustomer = true">
              + رقم العميل
            </button>
            <button type="button" class="svc-more-chip" data-svc-show-note @click="showSvcNote = true">
              + ملاحظة
            </button>
          </div>
          <div v-else class="svc-row2" style="margin-top: 10px">
            <CustomerPhoneField
              v-if="showSvcCustomer"
              v-model:phone="svcCustomerText"
              label="رقم العميل (اختياري، للإيصال واتساب)"
              placeholder="01xxxxxxxxx"
              input-class="sm mono"
              phone-attr="data-svc-customer"
              picker-attr="data-svc-customer-picker"
            />
            <button v-else type="button" class="svc-more-chip" data-svc-show-customer @click="showSvcCustomer = true">
              + رقم العميل
            </button>
            <div v-if="showSvcNote" class="field">
              <label class="lbl" for="svc-note">ملاحظة (اختياري)</label>
              <input
                id="svc-note"
                v-model="svcNoteText"
                class="in sm"
                placeholder="ملاحظة قصيرة"
                data-svc-note
              />
            </div>
            <button v-else type="button" class="svc-more-chip" data-svc-show-note @click="showSvcNote = true">
              + ملاحظة
            </button>
          </div>

          <div
            v-if="walletChangedAfterFailure"
            class="note warn"
            style="margin-top: 10px"
            data-svc-changed-warning
          >
            <Icon name="triangle-alert" />
            <span>{{ CHANGED_AFTER_FAILURE_WARNING }}</span>
          </div>
          <div class="due-box svc-summary" style="margin-top: 12px" data-svc-due-box>
            <div v-if="isManager" class="svc-summary-line">
              <span>رصيد <bdi dir="auto">{{ selectedWallet.wallet.name }}</bdi> بعدها</span>
              <b
                class="num"
                :style="{ color: insufficientWalletBalance ? 'var(--danger)' : '' }"
                data-svc-after-balance
              >
                {{ money(afterBalanceMinor) }}
              </b>
            </div>
            <div class="svc-summary-line">
              <span>
                {{
                  walletType === 'deposit'
                    ? 'تحصّل من العميل كاش'
                    : 'تدفع للعميل كاش'
                }}
              </span>
              <b class="num" data-svc-cash-delta>
                {{ money(Math.abs(drawerDeltaMinor)) }}
              </b>
            </div>
          </div>

          <div
            v-if="insufficientWalletBalance"
            class="note danger"
            style="margin-top: 10px"
            data-svc-insufficient
          >
            <Icon name="triangle-alert" />
            <span>
              رصيد <b><bdi dir="auto">{{ selectedWallet.wallet.name }}</bdi></b> ({{
                money(selectedWallet.balanceMinor)
              }}) مش كافي للمبلغ ده. اشحن المحفظة أو اختار محفظة تانية.
            </span>
          </div>

          <div
            v-if="overDailyLimit"
            class="note warn"
            style="margin-top: 10px"
            data-svc-over-daily
          >
            <Icon name="triangle-alert" />
            <span>
              هتعدّي الحد اليومي لمحفظة
              <b><bdi dir="auto">{{ selectedWallet.wallet.name }}</bdi></b> (المستخدم النهارده
              {{ money(selectedWallet.today.usedMinor) }} من
              {{ money(selectedWallet.wallet.dailyLimitMinor) }})
            </span>
          </div>

          <div
            v-if="afterLowAlert"
            class="note warn"
            style="margin-top: 10px"
            data-svc-low-alert
          >
            <Icon name="info" />
            <span>
              رصيد المحفظة بعد العملية هيبقى أقل من حد التنبيه ({{
                money(selectedWallet.wallet.minAlertMinor)
              }})
            </span>
          </div>

          <div
            v-if="afterOverMax"
            class="note warn"
            style="margin-top: 10px"
            data-svc-over-max
          >
            <Icon name="triangle-alert" />
            <span>
              رصيد المحفظة هيعدّي الحد الأقصى ({{
                money(selectedWallet.wallet.maxLimitMinor)
              }})، فرّغ منها للدرج قريب
            </span>
          </div>
        </form>
      </div>

      <!-- TAB 2: RECHARGE CARDS -->
      <div v-else-if="tab === 'cards'" data-svc-cards-panel>
        <form @submit.prevent="submitCardOp">
          <div class="wallets svc-cards" style="margin-bottom: 12px">
            <button
              v-for="op in TELECOM_OPERATORS"
              :key="op.id"
              type="button"
              class="wallet"
              :class="{ on: op.id === cardOpId }"
              :data-svc-card-op="op.id"
              @click="cardOpId = op.id"
            >
              <span class="t">
                <b><span class="wl-dot" :style="{ background: op.color }"></span>{{ op.name }}</b>
                <small>كارت شحن</small>
              </span>
            </button>
          </div>

          <div class="card-vals" style="margin-bottom: 12px">
            <button
              v-for="v in RECHARGE_CARD_VALUES"
              :key="v"
              type="button"
              class="btn lg"
              :class="cardAmtText === String(v) ? 'primary' : 'ghost'"
              :data-svc-card-val="v"
              @click="pickCardVal(v)"
            >
              <span class="num"><b>{{ money(v) }}</b></span>
            </button>
          </div>

          <div class="svc-row2">
            <div class="field">
              <label class="lbl" for="card-amt">قيمة الكارت ({{ moneyUnitWord() }})</label>
              <input
                id="card-amt"
                v-model="cardAmtText"
                class="in"
                :class="{ mono: cardAmtText !== '' }"
                :dir="cardAmtText ? 'ltr' : 'rtl'"
                inputmode="decimal"
                placeholder="50"
                data-svc-card-amt
              />
            </div>
            <div class="field">
              <label class="lbl" for="card-fee">العمولة / الخدمة ({{ moneyUnitWord() }})</label>
              <span class="fee-wrap">
                <input
                  id="card-fee"
                  ref="cardFeeInput"
                  v-model="cardFeeText"
                  class="in"
                  :class="{ mono: cardFeeText !== '' }"
                  :dir="cardFeeText ? 'ltr' : 'rtl'"
                  inputmode="decimal"
                  :placeholder="isAutoFee ? '0' : 'اكتبها'"
                  data-svc-card-fee
                  @input="cardFeeTouched = true"
              />
                <button
                  type="button"
                  class="fee-none"
                  :class="{ on: cardFeeText === '0' }"
                  title="من غير رسوم"
                  aria-label="من غير رسوم"
                  data-svc-card-fee-none
                  @click="cardFeeText = '0'; cardFeeTouched = true"
                >
                  <Icon name="banknote-x" />
                </button>
              </span>
              <small class="hint">لو مفيش عمولة اكتب 0</small>
            </div>
          </div>

          <div class="field" style="margin-top: 10px">
            <label class="lbl" for="card-note">ملاحظة (اختياري)</label>
            <input
              id="card-note"
              v-model="cardNoteText"
              class="in"
              placeholder="كارت فكة / شحن عالطاير"
              data-svc-card-note
            />
          </div>

          <div
            v-if="cardChangedAfterFailure"
            class="note warn"
            style="margin-top: 10px"
            data-svc-changed-warning
          >
            <Icon name="triangle-alert" />
            <span>{{ CHANGED_AFTER_FAILURE_WARNING }}</span>
          </div>
          <div class="due-box" style="margin-top: 12px">
            <small>تحصّل من العميل كاش</small>
            <b class="num" data-svc-card-total>
              {{ money(cardAmtMinor + (resolvedCardFeeMinor ?? 0)) }}
            </b>
          </div>
        </form>
      </div>

      <!-- TAB 3: BILLS -->
      <div v-else-if="tab === 'bills'" data-svc-bills-panel>
        <form @submit.prevent="submitBillOp">
          <div class="wallets svc-cards" style="margin-bottom: 12px">
            <button
              v-for="bt in BILL_TYPES"
              :key="bt.id"
              type="button"
              class="wallet"
              :class="{ on: bt.id === billTypeId }"
              :data-svc-bill-type="bt.id"
              @click="billTypeId = bt.id"
            >
              <Icon :name="bt.icon as IconName" />
              <span class="t"><b>{{ bt.name }}</b></span>
            </button>
          </div>

          <div class="svc-row2">
            <div class="field">
              <label class="lbl" for="bill-amt">مبلغ الفاتورة ({{ moneyUnitWord() }})</label>
              <input
                id="bill-amt"
                v-model="billAmtText"
                class="in lg"
                :class="{ mono: billAmtText !== '' }"
                :dir="billAmtText ? 'ltr' : 'rtl'"
                inputmode="decimal"
                placeholder="200"
                data-svc-bill-amt
              />
            </div>
            <div class="field">
              <label class="lbl" for="bill-fee">رسوم الخدمة ({{ moneyUnitWord() }})</label>
              <span class="fee-wrap">
                <input
                  id="bill-fee"
                  ref="billFeeInput"
                  v-model="billFeeText"
                  class="in lg"
                  :class="{ mono: billFeeText !== '' }"
                  :dir="billFeeText ? 'ltr' : 'rtl'"
                  inputmode="decimal"
                  :placeholder="isAutoFee ? String(billFeeDefaultEgp) : 'اكتبها'"
                  data-svc-bill-fee
                  @input="billFeeTouched = true"
              />
                <button
                  type="button"
                  class="fee-none"
                  :class="{ on: billFeeText === '0' }"
                  title="من غير رسوم"
                  aria-label="من غير رسوم"
                  data-svc-bill-fee-none
                  @click="billFeeText = '0'; billFeeTouched = true"
                >
                  <Icon name="banknote-x" />
                </button>
              </span>
              <small class="hint">
                {{
                  isAutoFee
                    ? 'محسوبة من الإعدادات، وتقدر تغيّرها'
                    : 'مش ثابتة، اكتبها (لو مفيش اكتب 0)'
                }}
              </small>
            </div>
          </div>

          <div class="field" style="margin-top: 10px">
            <label class="lbl" for="bill-acct">
              رقم الحساب أو التليفون (اختياري)
            </label>
            <input
              id="bill-acct"
              v-model="billAcctText"
              class="in"
              :class="{ mono: billAcctText !== '' }"
              :dir="billAcctText ? 'ltr' : 'rtl'"
              placeholder="لو محتاج تفكّر نفسك"
              data-svc-bill-acct
            />
          </div>
          <div
            v-if="billChangedAfterFailure"
            class="note warn"
            style="margin-top: 10px"
            data-svc-changed-warning
          >
            <Icon name="triangle-alert" />
            <span>{{ CHANGED_AFTER_FAILURE_WARNING }}</span>
          </div>
          <div class="due-box" style="margin-top: 12px">
            <small>تحصّل من العميل</small>
            <b class="num" data-svc-bill-total>
              {{ money(billAmtMinor + (resolvedBillFeeMinor ?? 0)) }}
            </b>
          </div>
        </form>
      </div>
      </template>
    </div>

    <template #foot>
      <template v-if="receiptPanel">
        <button type="button" class="btn ghost" data-svc-receipt-done @click="emit('close')">
          تمام
        </button>
        <button type="button" class="btn" data-svc-receipt-copy @click="copyServiceMessage">
          انسخ الرسالة
        </button>
        <button
          type="button"
          class="btn primary lg"
          data-svc-receipt-wa
          @click="sendServiceWhatsApp"
        >
          <Icon name="message-circle" />
          <span>جاهز للإرسال واتساب</span>
        </button>
      </template>
      <template v-else>
      <button type="button" class="btn ghost" @click="emit('close')">
        إلغاء
      </button>
      <button
        v-if="tab === 'wallet' && selectedWallet"
        type="button"
        class="btn primary lg"
        :disabled="busy || insufficientWalletBalance"
        data-svc-wallet-submit
        @click="submitWalletOp"
      >
        <Icon name="check" />
        <span>سجّل العملية</span>
      </button>
      <button
        v-else-if="tab === 'cards'"
        type="button"
        class="btn primary lg"
        :disabled="busy"
        data-svc-card-submit
        @click="submitCardOp"
      >
        <Icon name="check" />
        <span>سجّل الكارت</span>
      </button>
      <button
        v-else-if="tab === 'bills'"
        type="button"
        class="btn primary lg"
        :disabled="busy"
        data-svc-bill-submit
        @click="submitBillOp"
      >
        <Icon name="check" />
        <span>سجّل الدفع</span>
      </button>
      </template>
    </template>
  </Modal>
</template>

<style scoped>
/* الموك أب المعتمد لخدمات المحافظ: اتجاه كبير واضح، كروت محافظ في النص،
   علامة «من غير رسوم» جوه خانة العمولة، ورقم العميل/الملاحظة مطويين. */
.svc-dir .btn { min-height: 52px; font-size: 1rem; font-weight: 700; justify-content: center; }
.svc-cards { grid-template-columns: repeat(auto-fit, minmax(128px, 1fr)); }
.svc-cards .wallet {
  flex-direction: column; align-items: center; justify-content: center;
  text-align: center; gap: 3px; padding: 12px 8px; min-height: 74px;
}
.svc-cards .wallet .t { display: grid; justify-items: center; gap: 2px; }
.svc-cards .wallet b { display: inline-flex; align-items: center; gap: 6px; font-size: .95rem; }
.svc-cards .wallet small { font-size: .85rem; }
.fee-wrap { position: relative; display: block; }
.fee-wrap .in { width: 100%; padding-left: 52px; }
.fee-none {
  position: absolute; left: 6px; top: 50%; transform: translateY(-50%);
  width: 38px; height: 38px; display: grid; place-items: center;
  border: 1px solid var(--border); border-radius: var(--r-s);
  background: var(--surface); color: var(--muted); cursor: pointer;
}
.fee-none:hover { color: var(--danger); border-color: var(--danger); }
.fee-none.on { color: var(--danger); border-color: var(--danger); background: color-mix(in srgb, var(--danger) 8%, var(--surface)); }
.svc-more { display: flex; gap: 8px; margin-top: 12px; }
.svc-more-chip {
  border: 1px dashed var(--border-strong); background: transparent; color: var(--text-2);
  font: inherit; font-weight: 600; padding: 7px 16px; border-radius: 999px; cursor: pointer;
  align-self: end; min-height: 38px;
}
.svc-more-chip:hover { border-color: var(--accent-text); color: var(--accent-text); }
.svc-summary { gap: 4px; padding: 14px 16px; }
.svc-summary-line {
  display: grid; grid-template-columns: 230px 160px; align-items: baseline;
  gap: 12px; font-weight: 600; justify-content: start;
}
.svc-summary-line b { font-size: 1.35rem; }
@media (max-width: 760px) {
  .svc-dir { grid-template-columns: 1fr; }
  .svc-cards { grid-template-columns: repeat(auto-fit, minmax(104px, 1fr)); }
}
</style>
