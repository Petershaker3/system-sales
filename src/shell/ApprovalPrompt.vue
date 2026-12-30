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
import * as lifecycle from '../api/lifecycle';
import { asCommandError, describeError, ErrorCode } from '../api/errors';
import type { ApprovalOperation, UserSummary } from '../api/identity';
import { toLatinDigits } from '../ui/format';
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
});
onBeforeUnmount(() => window.removeEventListener('keydown', onKey, true));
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
.setup-form { text-align: start; }
.approvers { justify-content: center; margin-bottom: 12px; }
.approver { justify-content: center; text-align: start; }
.approver .t { flex: 0 1 auto; }
</style>
