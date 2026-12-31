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
import { defaultQuickExpenseSource, quickExpenseSources } from './quick-expense';

const props = defineProps<{
  /** Manager account may record outside-drawer expenses; a seller drawer only. */
  isManager: boolean;
}>();

const emit = defineEmits<{ close: []; recorded: [] }>();

/** No default category: the operator picks or types the بند explicitly. */
const category = ref<string>('');
const amountText = ref('');
const noteText = ref('');
const showNote = ref(false);
/**
 * No default source when both «من الدرج» and «من برّه الدرج» are available:
 * the operator chooses explicitly, so money never leaves a place nobody
 * picked. A single available source is pre-selected.
 */
const paidFrom = ref<PaidFrom | null>(null);
const shiftOpen = ref<boolean | null>(null);
const busy = ref(false);

/** Fail closed: drawer stays disabled until an open shift is actually known. */
const drawerDisabled = computed(() => shiftOpen.value !== true);
const shiftUnknown = computed(() => shiftOpen.value === null);
const outsideDisabled = computed(() => !props.isManager);
const bothSourcesAvailable = computed(() => {
  const sources = quickExpenseSources(props.isManager, shiftOpen.value);
  return sources.drawer && sources.outside;
});
const needsSourceChoice = computed(
  () => paidFrom.value === null && bothSourcesAvailable.value
);

onMounted(async () => {
  try {
    const state = await currentShiftSummary();
    shiftOpen.value = state.openShift !== null;
    // Only fill a still-unchosen source: a choice made while loading stands.
    if (paidFrom.value === null) {
      paidFrom.value = defaultQuickExpenseSource(props.isManager, shiftOpen.value);
    }
  } catch {
    // Fail closed: unknown shift state never enables the drawer source.
    shiftOpen.value = null;
  }
});

/** While saving, the window cannot close — reopening mid-save could record twice. */
function requestClose(): void {
  if (busy.value) return;
  emit('close');
}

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
  const source = paidFrom.value;
  if (source === null) {
    toast(
      bothSourcesAvailable.value
        ? 'اختار مصدر الفلوس الأول: من الدرج ولا من برّه الدرج'
        : 'مفيش مصدر متاح للمصروف دلوقتي — افتح وردية الأول',
      'err'
    );
    return;
  }
  if (source === 'drawer' && shiftOpen.value !== true) {
    toast('مفيش وردية مفتوحة — افتح وردية أو سجّله من برّه الدرج', 'err');
    return;
  }
  busy.value = true;
  try {
    if (source === 'drawer') {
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
  <Modal title="مصروف سريع" sub="سجّل المصروف وارجع للفاتورة على طول" size="md" :closable="!busy" @close="requestClose">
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
            :disabled="busy"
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
          :disabled="busy"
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
          :disabled="busy"
        />
      </div>

      <div class="row" style="gap: 8px; align-items: center; margin-top: 12px; flex-wrap: nowrap">
        <div class="seg" role="radiogroup" aria-label="مصدر الفلوس">
          <button
            type="button"
            :class="{ active: paidFrom === 'outside' }"
            :disabled="outsideDisabled || busy"
            data-quick-expense-paid-from="outside"
            @click="paidFrom = 'outside'"
          >
            من برّه الدرج
          </button>
          <button
            type="button"
            :class="{ active: paidFrom === 'drawer' }"
            :disabled="drawerDisabled || busy"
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
          :disabled="busy"
          @click="showNote = !showNote"
        >
          <Icon name="plus" /> ملاحظة<span v-if="noteText.trim() !== ''" class="note-dot" data-quick-expense-note-indicator aria-label="في ملاحظة مكتوبة">●</span>
        </button>
        <input
          v-if="showNote"
          v-model="noteText"
          class="in sm"
          type="text"
          maxlength="300"
          placeholder="ملاحظة (اختياري)"
          data-quick-expense-note
          :disabled="busy"
          style="flex: 1; min-width: 120px"
        />
        <button
          v-if="showNote && noteText !== ''"
          type="button"
          class="btn sm ghost"
          data-quick-expense-note-clear
          :disabled="busy"
          @click="noteText = ''"
        >
          مسح
        </button>
      </div>
      <p v-if="needsSourceChoice" class="muted" style="margin: 8px 0 0; font-size: 0.85rem" data-quick-expense-source-hint>
        اختار مصدر الفلوس: من الدرج ولا من برّه الدرج.
      </p>
      <p v-if="shiftUnknown" class="muted" style="margin: 8px 0 0; font-size: 0.85rem" data-quick-expense-shift-unknown>
        لسه بنتأكد من حالة الوردية — المصروف من الدرج مقفول لحد ما نتأكد.
      </p>
      <p v-else-if="drawerDisabled" class="muted" style="margin: 8px 0 0; font-size: 0.85rem">
        مفيش وردية مفتوحة، فالمصروف من الدرج مقفول.
      </p>

      <div class="row" style="justify-content: flex-end; margin-top: 14px">
        <button type="submit" class="btn primary" :disabled="busy || needsSourceChoice" data-quick-expense-submit>
          <Icon name="plus" /> سجّل المصروف
        </button>
      </div>
    </form>
  </Modal>
</template>

<style scoped>
.note-dot { color: var(--accent-text); font-size: .6rem; margin-inline-start: 4px; }
</style>
