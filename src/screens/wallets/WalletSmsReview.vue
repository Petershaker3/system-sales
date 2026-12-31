<script setup lang="ts">
import { reactive } from 'vue';
import {
  companionAcceptIntake,
  companionRejectIntake,
  type CompanionIntakeDraft,
  type WalletSmsDraft,
} from '../../api/companion';
import { describeError } from '../../api/errors';
import type { WalletSummary } from '../../api/wallet';
import { money, parseMoney } from '../../ui/format';
import { walletSmsAccountDisplay, walletSmsPairWarning } from '../mobile/wallet-sms.ts';
import { toast } from '../../ui/toast';

const props = defineProps<{
  drafts: readonly CompanionIntakeDraft[];
  wallets: readonly WalletSummary[];
}>();
const emit = defineEmits<{ changed: [] }>();

interface Choice {
  walletId: string;
  /** Empty until the owner explicitly classifies — never preselected. */
  classification: '' | 'service' | 'owner_in' | 'owner_out' | 'already_recorded';
  feeEgp: string;
  noFee: boolean;
  feeReason: string;
  adjust: boolean;
}
const choices = reactive<Record<string, Choice>>({});

function sms(draft: CompanionIntakeDraft): WalletSmsDraft | null {
  try { return JSON.parse(draft.walletSmsJson) as WalletSmsDraft; } catch { return null; }
}
function pairWarning(draft: CompanionIntakeDraft): boolean {
  const mine = sms(draft);
  if (!mine) return false;
  const others = props.drafts.filter((d) => d.id !== draft.id)
    .map((d) => sms(d)).filter((x) => x !== null);
  return walletSmsPairWarning(mine, others);
}
function choice(draft: CompanionIntakeDraft): Choice {
  let c = choices[draft.id];
  if (!c) {
    c = {
      // Default is this account's linked wallet only; no link = the owner
      // chooses explicitly instead of silently landing on the first wallet.
      walletId: props.wallets.some((w) => !w.wallet.hidden && w.wallet.id === draft.walletSmsLinkedWalletId)
        ? (draft.walletSmsLinkedWalletId ?? '')
        : '',
      classification: '',
      feeEgp: '', noFee: false, feeReason: '',
      adjust: false,
    };
    choices[draft.id] = c;
  }
  return c;
}
async function approve(draft: CompanionIntakeDraft): Promise<void> {
  const c = choice(draft);
  if (!c.walletId) { toast('اختار المحفظة الأول', 'err'); return; }
  if (!c.classification) { toast('اختار تصنيف العملية الأول', 'err'); return; }
  const feeOverrideMinor = c.noFee ? 0 : c.feeEgp.trim() === '' ? null : parseMoney(c.feeEgp);
  if (feeOverrideMinor !== null && (feeOverrideMinor === undefined || feeOverrideMinor < 0)) {
    toast('العمولة مش مظبوطة', 'err'); return;
  }
  try {
    const applied = await companionAcceptIntake(draft.id, {
      walletId: c.walletId,
      classification: c.classification,
      feeOverrideMinor,
      feeReason: c.feeReason.trim(),
      applyDiscrepancyAdjustment: c.adjust,
    });
    toast(applied.draft.note ?? 'اتسجلت في المحافظ', 'ok');
    emit('changed');
  } catch (err) { toast(describeError(err), 'err'); }
}
async function reject(draft: CompanionIntakeDraft): Promise<void> {
  try {
    await companionRejectIntake(draft.id);
    toast('اترفضت وما اتسجلش حاجة', 'info');
    emit('changed');
  } catch (err) { toast(describeError(err), 'err'); }
}
</script>

<template>
  <div v-for="draft in drafts" :key="draft.id" class="s-row" data-wallet-sms-row>
    <div class="t">
      <template v-if="sms(draft)">
        <b>
          {{ sms(draft)!.sender }} · {{ sms(draft)!.direction === 'in' ? 'وارد' : 'صادر' }}
          {{ money(sms(draft)!.amountMinor) }}
        </b>
        <small>
          {{ walletSmsAccountDisplay(sms(draft)!) }} · من {{ draft.deviceName }}
          <template v-if="sms(draft)!.balanceAfterMinor !== null">
            · الرصيد بعدها {{ money(sms(draft)!.balanceAfterMinor!) }}
          </template>
          <template v-if="sms(draft)!.counterpartyName"> · {{ sms(draft)!.counterpartyName }}</template>
        </small>
        <small v-if="pairWarning(draft)" class="muted" data-wallet-sms-pair>
          تنبيه: في عملية عكسها بنفس المبلغ على حساب تاني في نفس الوقت — ممكن تكون نفس التحويلة وارد وصادر. سجّل واحدة بس وعلّم التانية «مسجلة قبل كده» عشان العمولة والدرج ما يتحسبوش مرتين.
        </small>
        <small v-if="draft.walletSmsDiscrepancyMinor" class="muted" data-wallet-sms-discrepancy>
          فرق رصيد مكتشف: {{ money(draft.walletSmsDiscrepancyMinor) }} — التسوية بتتحسب وقت الموافقة قصاد رصيد السيستم المتوقع، عملية لوحدها والتاريخ ما بيتكتبش من جديد
        </small>
        <div class="row" style="gap: 8px; flex-wrap: wrap; margin-top: 8px">
          <select v-model="choice(draft).walletId" class="in" aria-label="المحفظة" data-wallet-sms-wallet>
            <option value="">اختار المحفظة</option>
            <option v-for="w in wallets.filter((x) => !x.wallet.hidden)" :key="w.wallet.id" :value="w.wallet.id">
              {{ w.wallet.name }}
            </option>
          </select>
          <select v-model="choice(draft).classification" class="in" aria-label="تصنيف العملية" data-wallet-sms-class>
            <option value="">اختار التصنيف</option>
            <option value="service">خدمة عميل (عمولة)</option>
            <option :value="sms(draft)!.direction === 'in' ? 'owner_in' : 'owner_out'">فلوسي أنا</option>
            <option value="already_recorded">مسجلة قبل كده</option>
          </select>
          <label class="switch" title="من غير رسوم">
            <input v-model="choice(draft).noFee" type="checkbox" data-wallet-sms-no-fee />
            <span /> من غير رسوم
          </label>
          <input
            v-if="!choice(draft).noFee"
            v-model="choice(draft).feeEgp"
            class="in mono" dir="ltr" inputmode="numeric"
            placeholder="العمولة (فاضي = القاعدة)"
            aria-label="العمولة" data-wallet-sms-fee
          />
          <input
            v-model="choice(draft).feeReason"
            class="in" placeholder="سبب العمولة (اختياري)"
            aria-label="سبب العمولة"
          />
          <label v-if="sms(draft)!.balanceAfterMinor !== null" class="switch" title="سجّل تسوية الفرق">
            <input v-model="choice(draft).adjust" type="checkbox" data-wallet-sms-adjust />
            <span /> تسوية الفرق
          </label>
        </div>
      </template>
    </div>
    <button type="button" class="btn sm primary" data-wallet-sms-approve @click="approve(draft)">
      وافق وسجّل
    </button>
    <button type="button" class="btn sm ghost" @click="reject(draft)">ارفض</button>
  </div>
</template>
