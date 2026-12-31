<script setup lang="ts">
// The owner's PIN for one sensitive operation (ADR-017 §3), in the look of the
// switch menu: the approver's card over the same PIN pad. Rust checks the PIN
// and keeps the approval on the session; this window carries the digits once
// and forgets them.
//
// Every active manager who holds a PIN may approve. The first one is chosen and
// the others are one tap away. A shop where no manager has a PIN yet is told
// how to make one, instead of being shown a pad nobody can answer.
import { onBeforeUnmount, onMounted, ref } from 'vue';

import * as api from '../api/identity';
import {
  biometricApprovalStatus,
  cancelBiometricApproval,
  requestBiometricApproval,
} from '../api/companion';
import * as lifecycle from '../api/lifecycle';
import { asCommandError, describeError, ErrorCode } from '../api/errors';
import type { ApprovalOperation, UserSummary } from '../api/identity';
import { money, num, toLatinDigits } from '../ui/format';
import Icon from '../ui/Icon.vue';
import Modal from '../ui/Modal.vue';
import PinPad from '../ui/PinPad.vue';
import { toast } from '../ui/toast';
import { avatarColour } from './nav';
import { readOpenMode } from './open-mode';
import RecoveryCodeShow from './RecoveryCodeShow.vue';

const props = defineProps<{
  label: string;
  operation: ApprovalOperation;
  /** No account yet: this prompt is the one-time owner claim + PIN. */
  setup: boolean;
}>();
const emit = defineEmits<{ approved: []; cancel: [] }>();

const demo = import.meta.env.VITE_DEMO === '1';
const DEMO_PINS: Record<string, string> = demo ? { peter: '1111' } : {};

const approvers = ref<UserSummary[]>([]);
const chosen = ref<UserSummary | null>(null);
const loaded = ref(false);
const error = ref('');
const busy = ref(false);
const pad = ref<InstanceType<typeof PinPad> | null>(null);

// --- biometric approval from the owner's phone (`0070`) --------------------
// The request goes to the handset(s) the owner marked as approvers; the
// fingerprint/face check happens there and the signed decision stamps
// this session, bound to this exact operation. The PIN pad below never
// leaves the screen while waiting: the phone is a convenience, never a
// dependency, and typing the PIN cancels the phone request.
type BiometricState = 'none' | 'waiting' | 'rejected' | 'expired';
const biometricState = ref<BiometricState>('none');
const biometricRequestId = ref<string | null>(null);
const biometricDevices = ref<readonly string[]>([]);
const biometricExpiresAt = ref(0);
const biometricSecondsLeft = ref(0);
let biometricTimer: ReturnType<typeof setInterval> | undefined;

function stopBiometricTimer(): void {
  if (biometricTimer !== undefined) clearInterval(biometricTimer);
  biometricTimer = undefined;
}

async function openBiometricRequest(): Promise<void> {
  try {
    const opened = await requestBiometricApproval(props.operation);
    if (!opened.available || opened.requestId === null || opened.expiresAt === null) {
      biometricState.value = 'none';
      return;
    }
    biometricRequestId.value = opened.requestId;
    biometricDevices.value = opened.deviceNames;
    biometricExpiresAt.value = opened.expiresAt;
    biometricState.value = 'waiting';
    stopBiometricTimer();
    biometricTimer = setInterval(() => void pollBiometric(), 1200);
    void pollBiometric();
  } catch {
    // No approver phone, no session, no LAN: the PIN prompt stands alone.
    biometricState.value = 'none';
  }
}

async function pollBiometric(): Promise<void> {
  const requestId = biometricRequestId.value;
  if (requestId === null || biometricState.value !== 'waiting') return;
  biometricSecondsLeft.value = Math.max(
    0,
    Math.ceil((biometricExpiresAt.value - Date.now()) / 1000),
  );
  try {
    const status = await biometricApprovalStatus(requestId);
    if (status.status === 'approved') {
      stopBiometricTimer();
      emit('approved');
    } else if (status.status === 'rejected') {
      stopBiometricTimer();
      biometricState.value = 'rejected';
    } else if (status.status === 'expired' || status.status === 'cancelled') {
      stopBiometricTimer();
      biometricState.value = 'expired';
    }
  } catch {
    // A failed poll proves nothing; the countdown and the PIN remain.
    if (biometricSecondsLeft.value <= 0) {
      stopBiometricTimer();
      biometricState.value = 'expired';
    }
  }
}

/** Back out of the phone request; the PIN pad is already on screen. */
async function cancelBiometric(): Promise<void> {
  const requestId = biometricRequestId.value;
  stopBiometricTimer();
  biometricState.value = 'none';
  biometricRequestId.value = null;
  if (requestId !== null) {
    await cancelBiometricApproval(requestId).catch(() => undefined);
  }
}

// Demo only: simulate the owner's phone answering, so the waiting state
// can be seen without a handset. Labelled as a simulation wherever shown.
async function demoBiometricDecision(decision: 'approved' | 'rejected'): Promise<void> {
  const { invoke } = await import('@tauri-apps/api/core');
  await invoke('demo_biometric_decision', { decision }).catch(() => undefined);
  void pollBiometric();
}

function choose(user: UserSummary): void {
  chosen.value = user;
  error.value = '';
  pad.value?.clear();
}

async function submit(pin: string): Promise<void> {
  const approver = chosen.value;
  if (approver === null || busy.value) return;
  busy.value = true;
  error.value = '';
  try {
    await api.approveWithOwnerPin(approver.id, pin, props.operation);
    // PIN won: the phone request is moot. (Cancelling only on success
    // leaves the phone able to answer after a mistyped PIN.)
    await cancelBiometric();
    emit('approved');
  } catch (err) {
    // This is an approval, not a sign-in: a wrong PIN is said as one.
    error.value =
      asCommandError(err)?.code === ErrorCode.INVALID_CREDENTIALS ? 'الـ PIN غلط. جرّب تاني.' : describeError(err);
    pad.value?.clear();
  } finally {
    busy.value = false;
  }
}

// --- the one-time owner claim (`setup`) -------------------------------------
// The shop sold freely without an account; this sensitive operation is the
// first thing that needs an owner. One form: name, password, PIN — the same
// claim الإعدادات offers — then the approval for the operation that asked.
const setupName = ref('');
const setupPassword = ref('');
const setupConfirm = ref('');
const setupPin = ref('');
const setupPinAgain = ref('');
const setupError = ref('');
const recoveryCode = ref<string | null>(null);
const claimedUserId = ref('');
const claimedPin = ref('');

async function submitSetup(): Promise<void> {
  if (busy.value) return;
  const pin = toLatinDigits(setupPin.value.trim());
  if (setupName.value.trim() === '') {
    setupError.value = 'اكتب اسم صاحب المحل.';
    return;
  }
  if (setupPassword.value.length < 8) {
    setupError.value = 'كلمة السر لازم تكون 8 أحرف على الأقل.';
    return;
  }
  if (setupPassword.value !== setupConfirm.value) {
    setupError.value = 'الكلمتان غير متطابقتين.';
    return;
  }
  if (!/^[0-9]{4,6}$/.test(pin)) {
    setupError.value = 'الـ PIN لازم يكون من 4 لـ6 أرقام.';
    return;
  }
  if (pin !== toLatinDigits(setupPinAgain.value.trim())) {
    setupError.value = 'رقما الـ PIN مش زي بعض. اكتبه تاني.';
    return;
  }
  busy.value = true;
  setupError.value = '';
  try {
    const session = await api.claimOpenAccount(setupName.value.trim(), setupPassword.value);
    await lifecycle.setMyPin(pin, null);
    claimedUserId.value = session.userId;
    claimedPin.value = pin;
    try {
      readOpenMode(await api.bootstrapStatus());
    } catch {
      // The banner catches up on the next start-up; Rust already closed it.
    }
    try {
      recoveryCode.value = (await lifecycle.createRecoveryCode(setupPassword.value)).code;
    } catch {
      toast('ما قدرناش نعمل كود الاسترجاع. اعمله من الإعدادات.', 'err');
      await approveClaimed();
    }
  } catch (err) {
    setupError.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

/** Approve the operation that asked, with the PIN just created. */
async function approveClaimed(): Promise<void> {
  try {
    await api.approveWithOwnerPin(claimedUserId.value, claimedPin.value, props.operation);
    emit('approved');
  } catch (err) {
    setupError.value = describeError(err);
    recoveryCode.value = null;
  }
}

/**
 * While the prompt is open every key is the pad's and none reaches the screen
 * underneath. Esc is left to the window, which closes on it.
 */
function onKey(event: KeyboardEvent): void {
  if (event.key === 'Escape') return;
  event.stopPropagation();
  if (pad.value?.handleKey(event)) event.preventDefault();
}

onMounted(async () => {
  if (props.setup) {
    loaded.value = true;
    return;
  }
  window.addEventListener('keydown', onKey, true);
  // The pad owns the keyboard; a focused search box must not take the digits.
  if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  try {
    const everyone = await api.listUsers();
    approvers.value = everyone.filter((user) => user.role === 'manager' && !user.disabled && user.hasPin);
    chosen.value = approvers.value[0] ?? null;
  } catch (err) {
    error.value = describeError(err);
  } finally {
    loaded.value = true;
  }
  void openBiometricRequest();
});
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKey, true);
  stopBiometricTimer();
  const requestId = biometricRequestId.value;
  if (requestId !== null && biometricState.value === 'waiting') {
    void cancelBiometricApproval(requestId).catch(() => undefined);
  }
});
</script>

<template>
  <RecoveryCodeShow v-if="recoveryCode" :code="recoveryCode" @done="approveClaimed" />
  <Modal
    v-else
    :title="setup ? 'اعمل حساب المالك' : 'موافقة المالك'"
    :sub="label"
    size="sm"
    @close="emit('cancel')"
  >
    <div class="approve">
      <p v-if="operation.amountMinor != null" class="approve-amount num" data-approval-amount>
        {{ money(operation.amountMinor) }}
      </p>
      <form v-if="setup" class="stack setup-form" @submit.prevent="submitSetup">
        <p class="muted">
          البيع شغال من غير حساب عادي، بس العملية دي للمالك. اعمل حسابك والـ PIN
          مرة واحدة، وبعدها العملية هتكمّل على طول.
        </p>
        <div class="note warn" role="alert" data-owner-setup-warning>
          الخطوة دي للمالك بس: اللي يعمل الحساب هنا بيبقى هو صاحب السيستم. لو إنت
          مش المالك، ارجع وما تكمّلش.
        </div>
        <div class="field">
          <label for="setup-name">اسم صاحب المحل</label>
          <input id="setup-name" v-model="setupName" class="in" data-autofocus />
        </div>
        <div class="field">
          <label for="setup-password">كلمة السر (8 أحرف على الأقل)</label>
          <input id="setup-password" v-model="setupPassword" class="in" type="password" autocomplete="new-password" />
        </div>
        <div class="field">
          <label for="setup-confirm">اكتب كلمة السر تاني</label>
          <input id="setup-confirm" v-model="setupConfirm" class="in" type="password" autocomplete="new-password" />
        </div>
        <div class="field">
          <label for="setup-pin">PIN المالك (4 لـ6 أرقام)</label>
          <input id="setup-pin" v-model="setupPin" class="in num" type="password" inputmode="numeric" maxlength="6" autocomplete="off" />
        </div>
        <div class="field">
          <label for="setup-pin-again">اكتب الـ PIN تاني</label>
          <input id="setup-pin-again" v-model="setupPinAgain" class="in num" type="password" inputmode="numeric" maxlength="6" autocomplete="off" />
        </div>
        <p v-if="setupError" class="err-msg" role="alert">{{ setupError }}</p>
        <button type="submit" class="btn primary" :disabled="busy">اعمل الحساب وكمّل العملية</button>
      </form>

      <p v-else-if="!loaded" class="muted">لحظة واحدة…</p>

      <template v-else-if="chosen">
        <section
          v-if="biometricState === 'waiting'"
          class="biometric-wait"
          data-biometric-waiting
          aria-live="polite"
        >
          <span class="t-ico biometric-ico"><Icon name="fingerprint" /></span>
          <div class="biometric-text">
            <b>مستني موافقة المالك من الموبايل</b>
            <small>
              طلب الموافقة راح لـ«{{ biometricDevices.join('» و«') }}» — البصمة أو
              الوش هناك، ومش لازم تكتب الـ <bdi dir="auto">PIN</bdi> قدام حد.
              فاضل {{ num(biometricSecondsLeft) }} ثانية.
            </small>
          </div>
          <button
            type="button"
            class="btn sm ghost"
            data-biometric-cancel
            @click="cancelBiometric"
          >
            إلغاء الطلب
          </button>
          <div v-if="demo" class="biometric-demo" data-biometric-demo>
            <span class="tag warn">تجربة</span>
            <button type="button" class="btn sm" data-biometric-demo-approve @click="demoBiometricDecision('approved')">
              محاكاة: وافق من الموبايل
            </button>
            <button type="button" class="btn sm ghost" data-biometric-demo-reject @click="demoBiometricDecision('rejected')">
              محاكاة: رفض
            </button>
          </div>
        </section>
        <section
          v-else-if="biometricState === 'rejected' || biometricState === 'expired'"
          class="biometric-wait"
          data-biometric-ended
          aria-live="polite"
        >
          <span class="t-ico biometric-ico"><Icon name="fingerprint" /></span>
          <div class="biometric-text">
            <b>{{ biometricState === 'rejected' ? 'المالك رفض من الموبايل' : 'طلب الموافقة انتهى' }}</b>
            <small>العملية ما اتنفذتش. ابعت طلب جديد للموبايل، أو وافق بالـ <bdi dir="auto">PIN</bdi> تحت.</small>
          </div>
          <button type="button" class="btn sm" data-biometric-resend @click="openBiometricRequest">
            ابعت طلب جديد
          </button>
        </section>
        <div v-if="biometricState !== 'none'" class="biometric-or" aria-hidden="true">
          <span>أو اكتب الـ <bdi dir="auto">PIN</bdi></span>
        </div>
        <div v-if="approvers.length > 1" class="chips approvers" role="radiogroup" aria-label="مين هيوافق">
          <button
            v-for="user in approvers"
            :key="user.id"
            type="button"
            class="chip"
            :class="{ on: user.id === chosen.id }"
            role="radio"
            :aria-checked="user.id === chosen.id"
            @click="choose(user)"
          >
            {{ user.displayName }}
          </button>
        </div>
        <div class="sw-pin-h approver">
          <span class="avatar" :style="{ background: avatarColour(chosen.id) }">{{ chosen.displayName.charAt(0) }}</span>
          <span class="t"><b>{{ chosen.displayName }}</b><small>اكتب الـ PIN بتاعك عشان توافق</small></span>
        </div>
        <PinPad
          ref="pad"
          size="sm"
          go="وافق"
          :error="error"
          :busy="busy"
          :class="{ shake: error !== '' }"
          @submit="submit"
          @back="emit('cancel')"
          @input="error = ''"
        />
        <div v-if="demo && DEMO_PINS[chosen.username]" class="sw-hint">
          للتجربة: {{ chosen.displayName }} <bdi dir="ltr" class="mono">{{ DEMO_PINS[chosen.username] }}</bdi>
        </div>
      </template>

      <template v-else>
        <div class="note warn">
          مفيش مالك عنده PIN لسه. المالك يعمل PIN من قايمة اسمه فوق («اعمل الـ PIN»)، وبعدها يوافق من هنا.
        </div>
        <p v-if="error" class="err-msg" role="alert">{{ error }}</p>
      </template>
    </div>
    <template #foot>
      <button type="button" class="btn ghost" @click="emit('cancel')">رجوع <kbd>Esc</kbd></button>
    </template>
  </Modal>
</template>

<style scoped>
.approve { text-align: center; }
.approve-amount { font-size: 1.6rem; font-weight: 800; margin: 0 0 10px; }
.biometric-wait {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px;
  text-align: start;
  border: 1px solid var(--border-strong);
  border-radius: 12px;
  padding: 12px;
  margin-bottom: 12px;
  background: var(--surface-2);
}
.biometric-ico { flex: none; }
.biometric-text { flex: 1 1 180px; min-width: 0; display: grid; gap: 2px; }
.biometric-text small { color: var(--muted); line-height: 1.6; }
.biometric-demo {
  flex: 1 1 100%;
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.biometric-or {
  display: flex;
  align-items: center;
  gap: 10px;
  color: var(--muted);
  margin: 4px 0 12px;
  font-size: 0.9em;
}
.biometric-or::before,
.biometric-or::after {
  content: '';
  flex: 1;
  border-top: 1px solid var(--border-strong);
}
.setup-form { text-align: start; }
.approvers { justify-content: center; margin-bottom: 12px; }
.approver { justify-content: center; text-align: start; }
.approver .t { flex: 0 1 auto; }
</style>
