<script setup lang="ts">
// «التاجر» quick-pick (`0060`): the merchants the shop buys from, one tap each,
// with what is still owed to them — plus adding a new merchant inline, because
// the merchant standing at the counter is exactly when he is not on the list yet.
//
// Shared by the receiving wizard and the item edit, so «مين التاجر؟» is asked
// the same way in both places. It owns the list; the parent owns the choice.
import { computed, onMounted, ref, watch } from 'vue';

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
  }>(),
  { allowNone: true }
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

const chosen = computed(
  () => suppliers.value.find((supplier) => supplier.id === props.modelValue) ?? null
);

async function load(): Promise<void> {
  try {
    suppliers.value = await listSuppliers();
    emit('change', chosen.value);
  } catch {
    // A session that may not read merchants still receives stock; the picker
    // simply offers «من غير تاجر» and adding one will say why if it refuses.
    suppliers.value = [];
  }
}

function pick(supplier: Supplier | null): void {
  emit('update:modelValue', supplier?.id ?? null);
  emit('change', supplier);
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
    suppliers.value = [
      supplier,
      ...suppliers.value.filter((each) => each.id !== supplier.id),
    ];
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

onMounted(() => void load());
</script>

<template>
  <div class="supplier-picker" data-supplier-picker>
    <div class="chips supplier-chips" role="group" aria-label="اختار التاجر">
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

    <form v-if="adding" class="supplier-add" data-supplier-add @submit.prevent="add">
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
