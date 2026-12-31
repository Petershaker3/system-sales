<script setup lang="ts">
// First run on a fresh handset: what is this phone in the shop?
//
// The owner account and the database live on the shop computer; this
// phone is its helper. A fresh phone creates NO owner/manager account
// (`0076`): it scans the computer's QR, the computer reads back the
// shop/account, the owner approves the link on the PC (PIN), then the
// fingerprint is enabled and tested here. «جهاز المحل الأساسي» stays
// the second, smaller choice and is the only path that makes an owner
// account on this device.
import { onBeforeUnmount, ref } from 'vue';

import { ensureApproverKey, signBiometricChallenge } from '../api/biometric';
import {
  companionApproverStatus,
  companionConnectHost,
  companionRegisterApproverKey,
  type ApproverStatusForPhone,
} from '../api/companion';
import { describeError } from '../api/errors';
import { claimOpenAccount, type Session } from '../api/identity';
import { formatHostAddress, parsePairPayload } from '../screens/mobile/companion';
import CameraScanButton from '../ui/CameraScanButton.vue';
import Icon from '../ui/Icon.vue';
import type { ScanReading } from '../ui/scan';
import { rememberDeviceRole } from './companion-mode';

const props = defineProps<{ session: Session }>();
const emit = defineEmits<{ done: [] }>();

type Phase = 'choose' | 'connecting' | 'unreachable' | 'setup' | 'standalone';
const phase = ref<Phase>('choose');
const shopName = ref('');
const detail = ref('');
const pastePayload = ref('');
const showPaste = ref(false);

// Setup wizard state (after connect): account read-back, link approval
// on the PC, fingerprint enable + test.
const status = ref<ApproverStatusForPhone | null>(null);
const keyBusy = ref(false);
const keyError = ref('');
const testBusy = ref(false);
const testDone = ref(false);
const testError = ref('');
let pollTimer: ReturnType<typeof setInterval> | null = null;

const ownerName = ref('');
const ownerPassword = ref('');
const ownerConfirm = ref('');
const ownerBusy = ref(false);
const ownerError = ref('');

function deviceName(): string {
  const name = props.session.displayName.trim();
  return name && name !== 'موبايل مساعد' ? `موبايل ${name}` : 'موبايل المحل';
}
function deviceModel(): string {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  const match = ua.match(/Android [^;)]+; ([^;)]+)\)/);
  return match?.[1]?.trim() || 'Android';
}

async function refreshStatus(): Promise<void> {
  try {
    const next = await companionApproverStatus();
    if (next !== null) {
      status.value = next;
      if (next.shopName) shopName.value = next.shopName;
    }
  } catch {
    // Computer not answering yet: keep polling, the step text says why.
  }
}

function startPolling(): void {
  stopPolling();
  void refreshStatus();
  pollTimer = setInterval(() => void refreshStatus(), 3000);
}
function stopPolling(): void {
  if (pollTimer !== null) clearInterval(pollTimer);
  pollTimer = null;
}
onBeforeUnmount(stopPolling);

/**
 * One scan starts the pairing: the QR names the shop, its computer and
 * the single-use code. The handset then sits pending until the owner
 * approves the link on the PC — scanning alone grants nothing.
 */
async function connectFromPayload(payload: string): Promise<void> {
  const parsed = parsePairPayload(payload);
  if (parsed === null) {
    detail.value = 'الكود ده مش كود ربط محل — امسح الكود اللي على شاشة كمبيوتر المحل.';
    phase.value = 'choose';
    return;
  }
  shopName.value = parsed.shopName;
  phase.value = 'connecting';
  detail.value = '';
  try {
    const result = await companionConnectHost({
      host: formatHostAddress(parsed.host, parsed.port),
      pairCode: parsed.pairCode,
      deviceName: deviceName(),
      deviceModel: deviceModel(),
    });
    detail.value = result.detail;
    if (result.ok) {
      rememberDeviceRole('companion', parsed.shopName);
      phase.value = 'setup';
      startPolling();
      return;
    }
    phase.value = 'unreachable';
  } catch (err) {
    detail.value = describeError(err);
    phase.value = 'unreachable';
  }
}

function onScan(reading: ScanReading): void {
  void connectFromPayload(reading.raw);
}

function finishAsCompanion(): void {
  stopPolling();
  rememberDeviceRole('companion', shopName.value);
  emit('done');
}

/** Enable fingerprint: make the Keystore key and register it with the PC. */
async function enableFingerprint(): Promise<void> {
  if (keyBusy.value) return;
  keyBusy.value = true;
  keyError.value = '';
  try {
    const ensured = await ensureApproverKey();
    if (ensured.status === 'no-enrolled') {
      keyError.value =
        'مفيش بصمة متسجلة على الموبايل ده — سجّل بصمتك الأول من إعدادات الموبايل (الأمان ← بصمة الإصبع) وبعدين دوس تفعيل هنا.';
      return;
    }
    if (ensured.status === 'unavailable') {
      keyError.value = 'الموبايل ده ما فيهوش بصمة أو وش قوي — الموافقة هتفضل بالـ PIN على الكمبيوتر.';
      return;
    }
    if (ensured.status !== 'ready') {
      keyError.value = 'مفتاح البصمة ما اتعملش — جرّب تاني.';
      return;
    }
    await companionRegisterApproverKey(ensured.key.publicKey);
    await refreshStatus();
  } catch (err) {
    keyError.value = describeError(err);
  } finally {
    keyBusy.value = false;
  }
}

/** Put the finger now: a real signed test challenge through the prompt. */
async function testFingerprint(): Promise<void> {
  if (testBusy.value) return;
  testBusy.value = true;
  testError.value = '';
  try {
    const outcome = await signBiometricChallenge({
      title: 'تجربة البصمة',
      subtitle: 'حط بصمتك عشان نتأكد إنها شغالة',
      challenge: `fingerprint-test\n${status.value?.deviceName ?? deviceName()}`,
    });
    if (outcome.status === 'signed') {
      testDone.value = true;
      return;
    }
    testError.value =
      outcome.status === 'cancelled'
        ? 'اتلغت التجربة — دوس تاني وحط بصمتك.'
        : outcome.status === 'no-enrolled'
          ? 'مفيش بصمة متسجلة على الموبايل — سجّلها من إعدادات الموبايل الأول.'
          : outcome.status === 'key-invalidated'
            ? 'مفتاح البصمة اتلغى عشان اتسجلت بصمة جديدة — فعّل البصمة من الخطوة اللي فوق تاني.'
            : outcome.status === 'unavailable'
              ? 'الموبايل ده ما فيهوش بصمة أو وش قوي.'
              : 'البصمة ما اتعرفتش — جرّب تاني بصابعك المسجل.';
  } finally {
    testBusy.value = false;
  }
}

async function createOwnerAccount(): Promise<void> {
  if (ownerBusy.value) return;
  ownerError.value = '';
  if (ownerName.value.trim() === '') {
    ownerError.value = 'اكتب اسم المالك.';
    return;
  }
  if (ownerPassword.value.length < 6) {
    ownerError.value = 'كلمة السر ٦ حروف أو أرقام على الأقل.';
    return;
  }
  if (ownerPassword.value !== ownerConfirm.value) {
    ownerError.value = 'كلمة السر والتأكيد مش زي بعض.';
    return;
  }
  ownerBusy.value = true;
  try {
    await claimOpenAccount(ownerName.value.trim(), ownerPassword.value);
    rememberDeviceRole('standalone');
    emit('done');
  } catch (err) {
    ownerError.value = describeError(err);
  } finally {
    ownerBusy.value = false;
  }
}
</script>

<template>
  <div class="lock">
    <div class="lock-card first-run" data-companion-first-run>
      <div class="logo" aria-hidden="true">م</div>
      <h1>{{ phase === 'setup' ? 'إعداد الموبايل المساعد' : 'الموبايل ده هيشتغل إزاي؟' }}</h1>

      <template v-if="phase === 'connecting'">
        <p class="muted" role="status" data-first-run-connecting>
          لقينا «{{ shopName }}» — بنوصّل الموبايل بكمبيوتر المحل…
        </p>
      </template>

      <template v-else-if="phase === 'setup'">
        <ol class="setup-steps" data-first-run-setup>
          <li class="done">
            <Icon name="circle-check" />
            <div>
              <b>اتوصلنا بمحل «{{ status?.shopName || shopName }}»</b>
              <small v-if="status">
                الحساب اتقرا من الكمبيوتر: الجهاز «{{ status.deviceName }}»<template v-if="status.approverName">، وبيوافق عن {{ status.approverName }}</template>.
              </small>
              <small v-else>بنقرا الحساب من الكمبيوتر…</small>
            </div>
          </li>
          <li :class="{ done: status?.linkApproved }">
            <Icon :name="status?.linkApproved ? 'circle-check' : 'shield-check'" />
            <div>
              <b>{{ status?.linkApproved ? 'المالك اعتمد الربط' : 'روح على الكمبيوتر واعتمد الربط' }}</b>
              <small v-if="!status?.linkApproved">
                على كمبيوتر المحل: الإعدادات ← الموبايلات المتوصلة ← دوس «اعتمد الربط»
                جنب الموبايل ده واكتب PIN المالك. الشاشة دي هتكمل لوحدها أول ما تعتمد.
              </small>
            </div>
          </li>
          <li :class="{ done: status?.keyRegistered }">
            <Icon name="fingerprint" />
            <div>
              <b>فعّل البصمة على الموبايل ده</b>
              <small v-if="status?.keyRegistered">مفتاح البصمة اتسجل على الكمبيوتر.</small>
              <template v-else>
                <small>عشان توافق ببصمتك على العمليات الحساسة بدل كتابة الـ PIN قدام حد.</small>
                <button
                  type="button"
                  class="btn primary"
                  :disabled="keyBusy || !status?.linkApproved"
                  data-first-run-enable-fingerprint
                  @click="enableFingerprint"
                >
                  <Icon name="fingerprint" /> {{ keyBusy ? 'بيفعّل…' : 'تفعيل البصمة' }}
                </button>
                <small v-if="!status?.linkApproved">متاحة بعد اعتماد الربط من الكمبيوتر.</small>
                <p v-if="keyError" class="err-msg" role="alert">{{ keyError }}</p>
              </template>
            </div>
          </li>
          <li v-if="status?.keyRegistered" :class="{ done: testDone }">
            <Icon name="fingerprint" />
            <div>
              <b>{{ testDone ? 'البصمة شغالة' : 'جرّب بصمتك دلوقتي' }}</b>
              <template v-if="!testDone">
                <small v-if="!status?.approvalEnabled">
                  بعد التفعيل، فعّل «يوافق بالبصمة» جنب الموبايل ده من إعدادات الكمبيوتر
                  (الموبايلات المتوصلة) واعتمد بالـ PIN — وبعدين جرّب هنا.
                </small>
                <button
                  type="button"
                  class="btn primary"
                  :disabled="testBusy"
                  data-first-run-test-fingerprint
                  @click="testFingerprint"
                >
                  <Icon name="fingerprint" /> {{ testBusy ? 'حط بصمتك…' : 'حط بصمتك للتجربة' }}
                </button>
                <p v-if="testError" class="err-msg" role="alert">{{ testError }}</p>
              </template>
            </div>
          </li>
        </ol>
        <div class="first-run-actions">
          <button
            type="button"
            class="btn primary"
            :disabled="!status?.linkApproved"
            data-first-run-enter
            @click="finishAsCompanion"
          >
            ادخل كمساعد
          </button>
          <button type="button" class="btn ghost sm" data-first-run-skip @click="finishAsCompanion">
            كمّل من غير بصمة — الـ PIN على الكمبيوتر شغال دايمًا
          </button>
        </div>
      </template>

      <template v-else-if="phase === 'standalone'">
        <section class="first-run-companion" data-first-run-standalone-form>
          <h2>جهاز المحل الأساسي</h2>
          <p>السيستم والحسابات هيبقوا على الجهاز ده. اعمل حساب المالك:</p>
          <label class="field"><span>اسم المالك</span>
            <input v-model="ownerName" class="input" data-owner-name />
          </label>
          <label class="field"><span>كلمة السر</span>
            <input v-model="ownerPassword" class="input" type="password" data-owner-password />
          </label>
          <label class="field"><span>تأكيد كلمة السر</span>
            <input v-model="ownerConfirm" class="input" type="password" data-owner-confirm
              @keydown.enter.prevent="createOwnerAccount" />
          </label>
          <p v-if="ownerError" class="err-msg" role="alert">{{ ownerError }}</p>
          <button type="button" class="btn primary" :disabled="ownerBusy"
            data-owner-create @click="createOwnerAccount">
            {{ ownerBusy ? 'بيتعمل…' : 'اعمل حساب المالك وادخل' }}
          </button>
          <button type="button" class="btn ghost sm" @click="phase = 'choose'">رجوع</button>
        </section>
      </template>

      <template v-else-if="phase === 'unreachable'">
        <p role="alert" data-first-run-unreachable>
          عرفنا المحل «{{ shopName }}» وحفظنا عنوان كمبيوتره، بس الكمبيوتر ما ردّش
          دلوقتي. اتأكد إنه شغّال وإن الموبايل على نفس شبكة المحل.
        </p>
        <p v-if="detail" class="muted">{{ detail }}</p>
        <div class="first-run-actions">
          <CameraScanButton
            label="امسح الكود تاني"
            hint="الكود على شاشة كمبيوتر المحل: الموبايل ← ربط موبايل"
            data-first-run-scan
            @scan="onScan"
          />
          <button type="button" class="btn" data-first-run-continue @click="finishAsCompanion">
            كمّل كمساعد — هيتصل أول ما الكمبيوتر يفتح
          </button>
        </div>
      </template>

      <template v-else>
        <section class="first-run-companion" data-first-run-companion>
          <h2><Icon name="smartphone" /> موبايل مساعد للمحل</h2>
          <p>
            الحسابات والأصل على كمبيوتر المحل، والموبايل ده للمساعدة بس: تصوير
            واستلام ومسح وموافقات. مفيش حساب مالك يتعمل هنا.
          </p>
          <p class="muted">
            افتح على الكمبيوتر «الموبايل» واعرض كود الربط، وامسحه من هنا —
            الموبايل هيعرف محله ويتصل على طول.
          </p>
          <CameraScanButton
            label="امسح كود الربط من الكمبيوتر"
            hint="وجّه الكاميرا للكود اللي على شاشة كمبيوتر المحل"
            data-first-run-scan
            @scan="onScan"
          />
          <button
            v-if="!showPaste"
            type="button"
            class="btn ghost sm"
            data-first-run-paste-toggle
            @click="showPaste = true"
          >
            الكاميرا مش شغالة؟ الصق كود الربط
          </button>
          <div v-else class="first-run-paste">
            <input
              v-model="pastePayload"
              class="input"
              dir="ltr"
              placeholder="MSHOP-PAIR|v1|…"
              data-first-run-paste
              @keydown.enter.prevent="connectFromPayload(pastePayload)"
            />
            <button
              type="button"
              class="btn primary"
              data-first-run-paste-go
              @click="connectFromPayload(pastePayload)"
            >
              وصّل
            </button>
          </div>
          <p v-if="detail" class="err-msg" role="alert">{{ detail }}</p>
        </section>

        <button
          type="button"
          class="first-run-standalone"
          data-first-run-standalone
          @click="phase = 'standalone'"
        >
          <b>ده جهاز المحل الأساسي</b>
          <small>السيستم والحسابات هيبقوا على الجهاز ده نفسه، مش على كمبيوتر تاني.</small>
        </button>
      </template>
    </div>
  </div>
</template>

<style scoped>
.first-run { display: grid; gap: 14px; text-align: start; }
.first-run h1 { text-align: center; margin: 0; }
.first-run .logo { justify-self: center; }
.first-run-companion {
  border: 2px solid var(--accent-text);
  background: var(--accent-weak);
  border-radius: var(--r-l);
  padding: 16px;
  display: grid;
  gap: 10px;
}
.first-run-companion h2 { margin: 0; display: flex; align-items: center; gap: 8px; }
.first-run-companion p { margin: 0; line-height: 1.7; }
.first-run-actions { display: grid; gap: 10px; }
.first-run-paste { display: flex; gap: 8px; }
.first-run-paste .input { flex: 1; min-width: 0; }
.first-run-standalone {
  border: 1px solid var(--border);
  background: transparent;
  color: var(--text-2);
  border-radius: var(--r-l);
  padding: 12px 16px;
  font: inherit;
  text-align: start;
  display: grid;
  gap: 2px;
  cursor: pointer;
}
.first-run-standalone:hover { border-color: var(--accent-text); }
.first-run-standalone small { color: var(--muted); }
.setup-steps { list-style: none; margin: 0; padding: 0; display: grid; gap: 12px; }
.setup-steps li {
  display: flex; gap: 10px; align-items: flex-start;
  border: 1px solid var(--border); border-radius: var(--r-l); padding: 12px 14px;
}
.setup-steps li.done { border-color: var(--accent-text); background: var(--accent-weak); }
.setup-steps li > div { display: grid; gap: 6px; flex: 1; }
.setup-steps small { color: var(--muted); line-height: 1.6; }
.setup-steps .btn { justify-self: start; }
</style>
