<script setup lang="ts">
// «التاجر» quick-pick (`0060`): the merchants the shop buys from, one tap each,
// with what is still owed to them — plus adding a new merchant inline, because
// the merchant standing at the counter is exactly when he is not on the list yet.
//
// Shared by the receiving wizard and the item edit, so «مين التاجر؟» is asked
// the same way in both places. It owns the list; the parent owns the choice.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';

import { describeError } from '../../api/errors';
import { createSupplier, listSuppliers, type Supplier } from '../../api/inventory';
import Icon from '../../ui/Icon.vue';
import { money } from '../../ui/format';

const props = withDefaults(
  defineProps<{
    /** The chosen merchant, or `null` for «من غير تاجر». */
    modelValue: string | null;
    /** Whether «من غير تاجر» is offered (an invoice may have none; an edit clears). */
    allowNone?: boolean;
    /** Purchase invoices use one compact field; other screens keep quick chips. */
    variant?: 'chips' | 'dropdown';
  }>(),
  { allowNone: true, variant: 'chips' }
);

const emit = defineEmits<{
  'update:modelValue': [supplierId: string | null];
  /** The chosen merchant in full, for his name and balance beside the picker. */
  change: [supplier: Supplier | null];
}>();

const suppliers = ref<readonly Supplier[]>([]);
const adding = ref(false);
const newName = ref('');
const newPhone = ref('');
const busy = ref(false);
const error = ref('');
const open = ref(false);
const loading = ref(false);
const query = ref('');
const root = ref<HTMLElement | null>(null);
const searchInput = ref<HTMLInputElement | null>(null);

const chosen = computed(
  () => suppliers.value.find((supplier) => supplier.id === props.modelValue) ?? null
);

const shown = computed(() => {
  const needle = query.value.trim().toLocaleLowerCase('ar-EG');
  if (needle === '') return suppliers.value;
  return suppliers.value.filter((supplier) =>
    `${supplier.name} ${supplier.phone ?? ''}`.toLocaleLowerCase('ar-EG').includes(needle)
  );
});

async function load(): Promise<void> {
  loading.value = true;
  try {
    suppliers.value = await listSuppliers();
    emit('change', chosen.value);
  } catch {
    // A session that may not read merchants still receives stock; the picker
    // simply offers «من غير تاجر» and adding one will say why if it refuses.
    suppliers.value = [];
  } finally {
    loading.value = false;
  }
}

async function toggleDropdown(): Promise<void> {
  if (open.value) {
    open.value = false;
    adding.value = false;
    return;
  }
  open.value = true;
  adding.value = false;
  query.value = '';
  error.value = '';
  // Re-read on every open: a merchant added moments ago, here or elsewhere,
  // is in the list the next time it drops down — never a stale wall of chips.
  await load();
  await nextTick();
  searchInput.value?.focus();
}

function pick(supplier: Supplier | null): void {
  emit('update:modelValue', supplier?.id ?? null);
  emit('change', supplier);
  open.value = false;
  adding.value = false;
}

function onDocClick(event: MouseEvent): void {
  if (open.value && event.target instanceof Node && !root.value?.contains(event.target)) {
    open.value = false;
    adding.value = false;
  }
}

async function add(): Promise<void> {
  const name = newName.value.trim();
  if (name === '') {
    error.value = 'اكتب اسم التاجر.';
    return;
  }
  busy.value = true;
  error.value = '';
  try {
    const supplier = await createSupplier(name, newPhone.value.trim() || null);
    await load();
    if (!suppliers.value.some((each) => each.id === supplier.id)) {
      suppliers.value = [supplier, ...suppliers.value];
    }
    newName.value = '';
    newPhone.value = '';
    adding.value = false;
    pick(supplier);
  } catch (err) {
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

// A parent that clears the choice (مسح المسودة) must clear it here too:
// the cached merchant is reported again as nobody, never left stale.
watch(
  () => props.modelValue,
  () => emit('change', chosen.value)
);

onMounted(() => {
  document.addEventListener('mousedown', onDocClick);
  void load();
});
onBeforeUnmount(() => document.removeEventListener('mousedown', onDocClick));
</script>

<template>
  <div ref="root" class="supplier-picker" :class="{ dropdown: variant === 'dropdown' }" data-supplier-picker>
    <template v-if="variant === 'dropdown'">
      <button
        type="button"
        class="supplier-select"
        :aria-expanded="open"
        aria-haspopup="listbox"
        data-supplier-select
        @click="toggleDropdown"
        @keydown.escape.stop="open = false"
      >
        <span class="supplier-select-name">
          <bdi dir="auto">{{ chosen?.name ?? 'من غير تاجر' }}</bdi>
        </span>
        <Icon name="chevron-down" :size="16" />
      </button>

      <div v-if="open" class="supplier-panel" data-supplier-panel>
        <label class="supplier-search">
          <Icon name="search" :size="15" />
          <input
            ref="searchInput"
            v-model="query"
            autocomplete="off"
            placeholder="ابحث باسم التاجر…"
            data-supplier-search
            @keydown.escape.stop="open = false"
          />
        </label>

        <div class="supplier-list" role="listbox" aria-label="اختار التاجر">
          <button
            v-if="allowNone"
            type="button"
            class="supplier-item"
            :class="{ on: modelValue === null }"
            role="option"
            :aria-selected="modelValue === null"
            data-supplier-none
            @click="pick(null)"
          >
            <span>من غير تاجر</span>
            <Icon v-if="modelValue === null" name="check" :size="15" />
          </button>
          <p v-if="loading" class="supplier-note">بيتحمّل التجار…</p>
          <p v-else-if="shown.length === 0" class="supplier-note">
            {{ suppliers.length === 0 ? 'مفيش تجار متسجلين لسه.' : 'مفيش تاجر مطابق للبحث.' }}
          </p>
          <button
            v-for="supplier in shown"
            :key="supplier.id"
            type="button"
            class="supplier-item"
            :class="{ on: modelValue === supplier.id }"
            role="option"
            :aria-selected="modelValue === supplier.id"
            :data-supplier-option="supplier.id"
            @click="pick(supplier)"
          >
            <span class="supplier-item-main">
              <bdi dir="auto">{{ supplier.name }}</bdi>
              <small v-if="supplier.balanceMinor > 0">عليك له {{ money(supplier.balanceMinor) }}</small>
              <small v-else-if="supplier.phone" dir="ltr">{{ supplier.phone }}</small>
            </span>
            <Icon v-if="modelValue === supplier.id" name="check" :size="15" />
          </button>
        </div>

        <button
          v-if="!adding"
          type="button"
          class="supplier-item add"
          data-supplier-add-toggle
          @click="adding = true"
        >
          <span><Icon name="plus" :size="14" /> ضيف تاجر جديد</span>
        </button>
        <form v-else class="supplier-add in-panel" data-supplier-add @submit.prevent="add">
          <label class="field grow">
            <span class="label">اسم التاجر</span>
            <input
              v-model="newName"
              autocomplete="off"
              placeholder="مثال: الحاج محمود"
              data-supplier-new-name
              data-autofocus
            />
          </label>
          <label class="field">
            <span class="label">رقم الموبايل (اختياري)</span>
            <input
              v-model="newPhone"
              autocomplete="off"
              dir="ltr"
              inputmode="tel"
              placeholder="01xxxxxxxxx"
              data-supplier-new-phone
            />
          </label>
          <button type="submit" class="btn sm primary" :disabled="busy" data-supplier-add-save>
            <Icon name="check" /> ضيفه واختاره
          </button>
        </form>
      </div>
    </template>

    <div v-else class="chips supplier-chips" role="group" aria-label="اختار التاجر">
      <button
        v-if="allowNone"
        type="button"
        class="chip"
        :class="{ on: modelValue === null }"
        :aria-pressed="modelValue === null"
        data-supplier-none
        @click="pick(null)"
      >
        من غير تاجر
      </button>
      <button
        v-for="supplier in suppliers"
        :key="supplier.id"
        type="button"
        class="chip"
        :class="{ on: modelValue === supplier.id }"
        :aria-pressed="modelValue === supplier.id"
        :data-supplier-chip="supplier.id"
        :title="
          supplier.balanceMinor > 0
            ? `عليك له ${money(supplier.balanceMinor)} من فواتير قبل كده`
            : 'مفيش عليك له باقي'
        "
        @click="pick(supplier)"
      >
        <bdi dir="auto">{{ supplier.name }}</bdi>
        <small v-if="supplier.balanceMinor > 0" class="owed">
          عليك له {{ money(supplier.balanceMinor) }}
        </small>
        <small v-else-if="supplier.invoiceCount === 0" class="owed">
          من استلامات قديمة، لسه من غير فواتير
        </small>
      </button>
      <button
        type="button"
        class="chip add"
        data-supplier-add-toggle
        @click="adding = !adding"
      >
        <Icon name="plus" :size="13" /> تاجر جديد
      </button>
    </div>

    <form v-if="variant === 'chips' && adding" class="supplier-add" data-supplier-add @submit.prevent="add">
      <label class="field grow">
        <span class="label">اسم التاجر</span>
        <input
          v-model="newName"
          autocomplete="off"
          placeholder="مثال: الحاج محمود — توكيل سامسونج"
          data-supplier-new-name
          data-autofocus
        />
      </label>
      <label class="field">
        <span class="label">رقم الموبايل (اختياري)</span>
        <input
          v-model="newPhone"
          autocomplete="off"
          dir="ltr"
          inputmode="tel"
          placeholder="01xxxxxxxxx"
          data-supplier-new-phone
        />
      </label>
      <button type="submit" class="btn sm primary" :disabled="busy" data-supplier-add-save>
        <Icon name="check" /> ضيفه واختاره
      </button>
    </form>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.supplier-picker {
  display: grid;
  gap: 8px;
}
.supplier-picker.dropdown {
  position: relative;
  min-width: 0;
}
.supplier-select {
  width: 100%;
  height: 44px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 0 12px;
  border: 1px solid var(--border-strong, var(--border));
  border-radius: var(--r-s);
  background: var(--surface);
  color: var(--text);
  font: inherit;
  font-weight: 600;
  cursor: pointer;
}
.supplier-select:hover,
.supplier-select:focus-visible {
  border-color: var(--accent-text);
  outline: 1px solid var(--accent-text);
  outline-offset: -1px;
}
.supplier-select-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.supplier-panel {
  position: absolute;
  top: calc(100% + 6px);
  inset-inline: 0;
  z-index: 70;
  display: grid;
  gap: 8px;
  padding: 8px;
  border: 1px solid var(--border);
  border-radius: var(--r-l);
  background: var(--surface);
  box-shadow: var(--shadow);
}
.supplier-search {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 10px;
  border: 1px solid var(--border-strong, var(--border));
  border-radius: var(--r-s);
  background: var(--surface-2);
  color: var(--muted);
}
.supplier-search input {
  flex: 1;
  min-width: 0;
  height: 40px;
  border: 0;
  background: transparent;
  color: var(--text);
  font: inherit;
  outline: none;
}
.supplier-list {
  display: grid;
  gap: 2px;
  max-height: 260px;
  overflow: auto;
}
.supplier-item {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 10px;
  border: 0;
  border-radius: var(--r-s);
  background: transparent;
  color: var(--text);
  font: inherit;
  font-weight: 600;
  text-align: start;
  cursor: pointer;
}
.supplier-item:hover,
.supplier-item.on {
  background: var(--accent-weak);
}
.supplier-item.add {
  color: var(--accent-text);
  border-top: 1px solid var(--border);
  border-radius: 0 0 var(--r-s) var(--r-s);
}
.supplier-item.add span {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.supplier-item-main {
  display: grid;
  gap: 1px;
  min-width: 0;
}
.supplier-item-main small {
  color: var(--muted);
  font-size: 0.78rem;
  font-weight: 600;
}
.supplier-note {
  margin: 0;
  padding: 6px 10px;
  color: var(--muted);
  font-size: 0.9rem;
}
.supplier-add.in-panel {
  padding-top: 8px;
  border-top: 1px solid var(--border);
}
.supplier-chips {
  flex-wrap: wrap;
  overflow: visible;
}
.chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 34px;
  padding: 5px 12px;
  border: 1px solid var(--border-strong, var(--border));
  border-radius: 999px;
  background: var(--surface);
  color: var(--text);
  font: inherit;
  font-size: 0.88rem;
  font-weight: 600;
  cursor: pointer;
}
.chip:hover {
  border-color: var(--accent-text);
}
.chip.on {
  background: var(--accent-fill);
  border-color: var(--accent-text);
  color: var(--on-accent);
}
.chip .owed {
  font-size: 0.74rem;
  font-weight: 700;
  opacity: 0.85;
}
.chip.add {
  border-style: dashed;
  color: var(--accent-text);
}
.supplier-add {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: end;
}
.supplier-add .grow {
  flex: 1 1 200px;
}
.error {
  margin: 0;
  color: var(--danger);
  font-size: 0.85rem;
}
</style>
