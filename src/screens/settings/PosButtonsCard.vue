<script setup lang="ts">
// «زراير شاشة البيع» — full control (Peter, 2026-12-31): reorder every
// quick-action button and show/hide each one. The search box is large; the
// first buttons in this order sit beside it and the remaining ones live in
// the vertical three-dots menu at the far left of the sale screen. Hiding a
// button hides the button only — its keyboard shortcut still works.

import { computed, ref } from 'vue';

import { describeError } from '../../api/errors';
import { appearance, setAppearance } from '../../ui/appearance';
import Icon from '../../ui/Icon.vue';
import { toast } from '../../ui/toast';
import {
  hiddenButtonsSummary,
  moveQuickAction,
  parsePosButtons,
  POS_QUICK_ACTIONS,
  toggleQuickAction,
  type PosQuickAction,
} from '../pos/quick-actions';

const raw = computed(() => appearance.posHiddenButtons);
const visibleCount = computed(() => appearance.posVisibleCount);
const summary = computed(() => hiddenButtonsSummary(raw.value));
const busy = ref(false);

const rows = computed(() =>
  parsePosButtons(raw.value).map((entry, index, list) => ({
    ...entry,
    index,
    first: index === 0,
    last: index === list.length - 1,
    meta: POS_QUICK_ACTIONS.find((action) => action.id === entry.id)!,
  }))
);

async function save(next: string, message: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await setAppearance({ posHiddenButtons: next });
    toast(message, 'info');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

function toggle(id: PosQuickAction): void {
  const action = POS_QUICK_ACTIONS.find((candidate) => candidate.id === id);
  const willHide = rows.value.find((row) => row.id === id)?.hidden !== true;
  void save(
    toggleQuickAction(raw.value, id),
    willHide
      ? `اتخفت «${action?.label ?? id}» من شاشة البيع — بترجعها من هنا في أي وقت`
      : `رجعت «${action?.label ?? id}» لشاشة البيع`
  );
}

function move(id: PosQuickAction, direction: -1 | 1): void {
  const action = POS_QUICK_ACTIONS.find((candidate) => candidate.id === id);
  void save(
    moveQuickAction(raw.value, id, direction),
    direction < 0
      ? `«${action?.label ?? id}» قربت من خانة البحث`
      : `«${action?.label ?? id}» بعدت عن خانة البحث`
  );
}

async function setVisibleCount(count: string): Promise<void> {
  if (busy.value || count === visibleCount.value) return;
  busy.value = true;
  try {
    await setAppearance({ posVisibleCount: count });
    toast(`هيظهر ${count} زرار جنب البحث والباقي في الثلاث نقط`, 'info');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

function reset(): void {
  void save('', 'رجعت زراير شاشة البيع للترتيب الافتراضي والكل ظاهر');
}
</script>

<template>
  <section class="card" data-pos-buttons-card>
    <h3>زراير شاشة البيع</h3>
    <p class="muted" style="margin: 0 0 12px">
      رتّب الزراير زي ما تحب واخفي اللي مش بتستخدمه. خانة البحث كبيرة، وأول زراير في
      الترتيب بيظهروا جنبها والباقي في قائمة الثلاث نقط على الشمال. إخفاء الزرار بيخفي
      الزرار بس، واختصاره من الكيبورد شغال.
    </p>

    <div class="s-row" data-pos-visible-count-row>
      <div class="t">
        <b>عدد الزراير جنب البحث</b>
        <small>الباقي بيروح قائمة الثلاث نقط على الشمال. الافتراضي ٣.</small>
      </div>
      <div class="seg" role="group" aria-label="عدد الزراير جنب البحث">
        <button
          v-for="count in ['0', '1', '2', '3', '4', '5', '6', '7']"
          :key="count"
          type="button"
          :data-pos-visible-count="count"
          :class="{ active: visibleCount === count }"
          :aria-pressed="visibleCount === count"
          :disabled="busy"
          @click="setVisibleCount(count)"
        >
          {{ count }}
        </button>
      </div>
    </div>

    <div
      v-for="row in rows"
      :key="row.id"
      class="s-row"
      :data-pos-button-row="row.id"
    >
      <div class="t">
        <b><Icon :name="row.meta.icon" /> {{ row.meta.label }}</b>
        <small>{{ row.meta.hint }}</small>
      </div>
      <div class="row" style="gap: 6px; align-items: center; flex-wrap: wrap">
        <button
          type="button"
          class="icon-btn sm"
          :data-pos-button-up="row.id"
          :disabled="busy || row.first"
          title="قرّبه من خانة البحث"
          aria-label="قرّبه من خانة البحث"
          @click="move(row.id, -1)"
        >
          <Icon name="chevron-up" />
        </button>
        <button
          type="button"
          class="icon-btn sm"
          :data-pos-button-down="row.id"
          :disabled="busy || row.last"
          title="بعّده عن خانة البحث"
          aria-label="بعّده عن خانة البحث"
          @click="move(row.id, 1)"
        >
          <Icon name="chevron-down" />
        </button>
        <div class="seg" role="group" :aria-label="row.meta.label">
          <button
            type="button"
            :data-pos-button-show="row.id"
            :class="{ active: !row.hidden }"
            :aria-pressed="!row.hidden"
            :disabled="busy"
            @click="row.hidden && toggle(row.id)"
          >
            ظاهر
          </button>
          <button
            type="button"
            :data-pos-button-hide="row.id"
            :class="{ active: row.hidden }"
            :aria-pressed="row.hidden"
            :disabled="busy"
            @click="!row.hidden && toggle(row.id)"
          >
            مخفي
          </button>
        </div>
      </div>
    </div>

    <div class="row" style="gap: 8px; align-items: center; margin-top: 12px; flex-wrap: wrap">
      <div class="note" style="flex: 1; min-width: 200px">
        <Icon name="info" />
        <span data-pos-buttons-summary>{{ summary }}</span>
      </div>
      <button
        type="button"
        class="btn sm ghost"
        data-pos-buttons-reset
        :disabled="busy || raw === ''"
        @click="reset"
      >
        الترتيب الافتراضي
      </button>
    </div>
  </section>
</template>
