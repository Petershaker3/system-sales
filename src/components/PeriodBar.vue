<script setup lang="ts">
import { computed } from 'vue';
import Icon from '../ui/Icon.vue';
import {
  PERIOD_PRESETS,
  periodDayIso,
  periodLabel,
  recentMonths,
  shiftPeriodSelection,
  type PeriodSelection,
} from '../ui/period';
import { isoDay } from '../screens/sales/analytics';

const props = withDefaults(
  defineProps<{
    selection: PeriodSelection;
    label?: string;
    allowAll?: boolean;
    allowYear?: boolean;
    dataPrefix?: string;
  }>(),
  { label: '', allowAll: false, allowYear: false, dataPrefix: 'period' }
);

const emit = defineEmits<{ select: [PeriodSelection] }>();

const todayIso = isoDay(new Date());
const shownLabel = computed(() => props.label || periodLabel(props.selection));
const months = recentMonths();
const years = Array.from({ length: 6 }, (_, i) => new Date().getFullYear() - i);
const atToday = computed(
  () =>
    props.selection.kind === 'today' ||
    props.selection.kind === 'week' ||
    props.selection.kind === 'month' ||
    props.selection.kind === 'year' ||
    props.selection.kind === 'all'
);

function pickDay(event: Event): void {
  const raw = (event.target as HTMLInputElement).value;
  if (!raw) return;
  if (raw === todayIso) emit('select', { kind: 'today' });
  else emit('select', { kind: 'day', dayIso: raw });
}

function pickMonth(event: Event): void {
  const select = event.target as HTMLSelectElement;
  const val = select.value;
  select.value = '';
  if (!val) return;
  const now = new Date();
  const thisKey = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}`;
  emit('select', val === thisKey ? { kind: 'month' } : { kind: 'month-x', monthKey: val });
}
function pickYear(event: Event): void {
  const select = event.target as HTMLSelectElement;
  const val = Number(select.value);
  select.value = '';
  if (!val) return;
  emit('select', val === new Date().getFullYear() ? { kind: 'year' } : { kind: 'year-x', year: val });
}
</script>

<template>
  <div class="period-bar" :data-period-bar="dataPrefix">
    <div class="day-nav">
      <button
        type="button"
        class="icon-btn"
        :data-period-shift="`${dataPrefix}-prev`"
        title="الفترة اللي قبلها"
        aria-label="الفترة اللي قبلها"
        @click="emit('select', shiftPeriodSelection(selection, -1))"
      >
        <Icon name="chevron-right" />
      </button>
      <label class="day-pick" title="اختار يوم بالظبط">
        <Icon name="calendar" />
        <span class="dl">{{ shownLabel }}</span>
        <input
          type="date"
          :value="periodDayIso(selection)"
          :max="todayIso"
          aria-label="اختار يوم بالظبط"
          :data-period-day="dataPrefix"
          @change="pickDay"
        />
      </label>
      <button
        type="button"
        class="icon-btn"
        :data-period-shift="`${dataPrefix}-next`"
        :disabled="atToday"
        title="الفترة اللي بعدها"
        aria-label="الفترة اللي بعدها"
        @click="emit('select', shiftPeriodSelection(selection, 1))"
      >
        <Icon name="chevron-left" />
      </button>
    </div>

    <div class="seg period-seg" role="group" aria-label="الفترة">
      <button
        v-for="p in PERIOD_PRESETS"
        :key="p.k"
        type="button"
        :class="{ on: selection.kind === p.k }"
        :data-period-preset="p.k"
        @click="emit('select', { kind: p.k })"
      >
        {{ p.label }}
      </button>
      <button
        v-if="allowYear"
        type="button"
        :class="{ on: selection.kind === 'year' || selection.kind === 'year-x' }"
        data-period-preset="year"
        @click="emit('select', { kind: 'year' })"
      >
        السنة دي
      </button>
      <button
        v-if="allowAll"
        type="button"
        :class="{ on: selection.kind === 'all' }"
        data-period-preset="all"
        @click="emit('select', { kind: 'all' })"
      >
        الكل
      </button>
    </div>

    <select v-if="allowYear" class="sv-sel sv-month" aria-label="اختار سنة" :value="''" @change="pickYear">
      <option value="" selected>اختار سنة</option>
      <option v-for="y in years" :key="y" :value="y">{{ y }}{{ selection.kind === 'year-x' && selection.year === y ? ' (المعروضة)' : '' }}</option>
    </select>
    <select class="sv-sel sv-month" aria-label="اختار شهر" :value="''" @change="pickMonth">
      <option value="" selected>اختار شهر</option>
      <option v-for="m in months" :key="m.key" :value="m.key">
        {{ m.label }}{{ selection.kind === 'month-x' && selection.monthKey === m.key ? ' (المعروض)' : '' }}
      </option>
    </select>
  </div>
</template>
