<script setup lang="ts">
// «مصروف سريع» from the till (Peter, 2026-12-31): record an expense without
// leaving the sale screen. Same accounting as everywhere else — drawer
// expenses go through the shift record (seller cap + owner approval above
// it), outside expenses are the owner's shop expense. The note is minor:
// hidden behind a small button beside the source toggle until needed.
import { computed, onMounted, ref } from 'vue';

import { describeError } from '../../api/errors';
import { recordShopExpense, type PaidFrom } from '../../api/expenses';
import { currentShiftSummary, recordExpense } from '../../api/shift';
import { withOwnerApproval } from '../../shell/approval';
import { money, parseMoney } from '../../ui/format';
import Icon from '../../ui/Icon.vue';
import Modal from '../../ui/Modal.vue';
import { toast } from '../../ui/toast';
import { DEFAULT_EXPENSE_CATEGORIES } from './shift';

const props = defineProps<{
  /** Manager account may record outside-drawer expenses; a seller drawer only. */
  isManager: boolean;
}>();

const emit = defineEmits<{ close: []; recorded: [] }>();

const category = ref<string>(DEFAULT_EXPENSE_CATEGORIES[0]);
const amountText = ref('');
const noteText = ref('');
const showNote = ref(false);
const paidFrom = ref<PaidFrom>('drawer');
const shiftOpen = ref<boolean | null>(null);
const busy = ref(false);

const drawerDisabled = computed(() => shiftOpen.value === false);
const outsideDisabled = computed(() => !props.isManager);

onMounted(async () => {
  try {
    const state = await currentShiftSummary();
    shiftOpen.value = state.openShift !== null;
    if (!shiftOpen.value && props.isManager) paidFrom.value = 'outside';
  } catch {
    shiftOpen.value = null;
  }
});

async function submit(): Promise<void> {
  if (busy.value) return;
  const label = category.value.trim();
  if (label === '') {
    toast('اختار أو اكتب بند المصروف الأول', 'err');
    return;
  }
  const amountMinor = parseMoney(amountText.value);
  if (amountMinor === null || amountMinor <= 0) {
    toast('اكتب مبلغ المصروف بشكل صحيح', 'err');
    return;
  }
  if (paidFrom.value === 'drawer' && drawerDisabled.value) {
    toast('مفيش وردية مفتوحة — افتح وردية أو سجّله من برّه الدرج', 'err');
    return;
  }
  busy.value = true;
  try {
    if (paidFrom.value === 'drawer') {
      const outcome = await withOwnerApproval(
        () => recordExpense(label, amountMinor, noteText.value.trim() || null),
        `مصروف من الدرج بمبلغ ${money(amountMinor)}`,
        { kind: 'drawer_expense', amountMinor }
      );
      if (outcome.status === 'cancelled') return;
    } else {
      await recordShopExpense(label, amountMinor, noteText.value.trim() || null, 'outside');
    }
    toast(`اتسجل مصروف «${label}» بمبلغ ${money(amountMinor)}`, 'ok');
    emit('recorded');
    emit('close');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Modal title="مصروف سريع" sub="سجّل المصروف وارجع للفاتورة على طول" size="md" @close="emit('close')">
    <form data-quick-expense @submit.prevent="submit">
      <div class="field">
        <label class="lbl">بند المصروف</label>
        <div class="chips" style="margin-bottom: 6px">
          <button
            v-for="cat in DEFAULT_EXPENSE_CATEGORIES"
            :key="cat"
            type="button"
            class="chip"
            :class="{ on: category === cat }"
            :data-quick-expense-chip="cat"
            @click="category = cat"
          >
            {{ cat }}
          </button>
        </div>
        <input
          v-model="category"
          class="in"
          placeholder="مثلًا: شاي وضيافة، مواصلات، أكياس..."
          data-quick-expense-category
        />
      </div>

      <div class="field" style="margin-top: 10px">
        <label class="lbl">المبلغ (جنيه)</label>
        <input
          v-model="amountText"
          class="in"
          inputmode="decimal"
          placeholder="0"
          data-quick-expense-amount
        />
      </div>

      <div class="row" style="gap: 8px; align-items: center; margin-top: 12px; flex-wrap: nowrap">
        <div class="seg" role="radiogroup" aria-label="مصدر الفلوس">
          <button
            type="button"
            :class="{ active: paidFrom === 'outside' }"
            :disabled="outsideDisabled"
            data-quick-expense-paid-from="outside"
            @click="paidFrom = 'outside'"
          >
            من برّه الدرج
          </button>
          <button
            type="button"
            :class="{ active: paidFrom === 'drawer' }"
            :disabled="drawerDisabled"
            data-quick-expense-paid-from="drawer"
            @click="paidFrom = 'drawer'"
          >
            من الدرج
          </button>
        </div>
        <button
          type="button"
          class="btn sm ghost"
          data-quick-expense-note-toggle
          :aria-expanded="showNote"
          @click="showNote = !showNote"
        >
          <Icon name="plus" /> ملاحظة
        </button>
        <input
          v-if="showNote"
          v-model="noteText"
          class="in sm"
          type="text"
          maxlength="300"
          placeholder="ملاحظة (اختياري)"
          data-quick-expense-note
          style="flex: 1; min-width: 120px"
        />
      </div>
      <p v-if="drawerDisabled" class="muted" style="margin: 8px 0 0; font-size: 0.85rem">
        مفيش وردية مفتوحة، فالمصروف من الدرج مقفول.
      </p>

      <div class="row" style="justify-content: flex-end; margin-top: 14px">
        <button type="submit" class="btn primary" :disabled="busy" data-quick-expense-submit>
          <Icon name="plus" /> سجّل المصروف
        </button>
      </div>
    </form>
  </Modal>
</template>
