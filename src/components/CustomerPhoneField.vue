<script setup lang="ts">
// «رقم العميل» with an icon inside the field that opens the existing
// customers (owner request, everywhere a customer number is typed): pick
// one and the number — and the name, where the screen has one — fill
// themselves. A dropdown under the field, not a modal — most of these
// forms are already modals, and a window over a window for one tap is how
// the operator loses the form behind it.
import { computed, onBeforeUnmount, ref } from 'vue';

import { listCustomers, type Customer } from '../api/customer';
import { describeError } from '../api/errors';
import Icon from '../ui/Icon.vue';
import { customerPickFill, filterExistingCustomers } from './customer-phone-field';

const props = withDefaults(
  defineProps<{
    phone: string;
    /** Screens with no name field (WhatsApp number only) leave this out. */
    name?: string;
    label?: string;
    placeholder?: string;
    inputClass?: string;
    dir?: 'ltr' | 'auto';
    /** Customers the screen already loaded; fetched on open when absent. */
    customers?: readonly Customer[] | undefined;
    /** data-* attribute name kept on the input for the screen's own checks. */
    phoneAttr?: string;
    pickerAttr?: string;
  }>(),
  {
    name: '',
    label: 'رقم العميل',
    placeholder: '010xxxxxxxx',
    inputClass: '',
    dir: 'ltr',
    customers: undefined,
    phoneAttr: '',
    pickerAttr: '',
  },
);

const emit = defineEmits<{
  'update:phone': [value: string];
  'update:name': [value: string];
  /** The operator typed in the number field (autofill-by-number hooks). */
  typed: [];
  picked: [customer: Customer];
  enter: [];
}>();

const open = ref(false);
const loading = ref(false);
const error = ref('');
const query = ref('');
const loaded = ref<readonly Customer[] | null>(null);
const root = ref<HTMLElement | null>(null);
const searchInput = ref<HTMLInputElement | null>(null);

const source = computed<readonly Customer[]>(() => props.customers ?? loaded.value ?? []);
const shown = computed(() => filterExistingCustomers(source.value, query.value));

async function toggle(): Promise<void> {
  if (open.value) {
    open.value = false;
    return;
  }
  open.value = true;
  query.value = '';
  error.value = '';
  if (props.customers === undefined && loaded.value === null) {
    loading.value = true;
    try {
      loaded.value = await listCustomers();
    } catch (err) {
      error.value = describeError(err);
    } finally {
      loading.value = false;
    }
  }
  searchInput.value?.focus();
}

function pick(customer: Customer): void {
  const fill = customerPickFill(customer, props.phone);
  emit('update:phone', fill.phone);
  emit('update:name', fill.name);
  emit('picked', customer);
  open.value = false;
}

function onDocClick(event: MouseEvent): void {
  if (open.value && event.target instanceof Node && !root.value?.contains(event.target)) {
    open.value = false;
  }
}
document.addEventListener('mousedown', onDocClick);
onBeforeUnmount(() => document.removeEventListener('mousedown', onDocClick));
</script>

<template>
  <div ref="root" class="field cpf">
    <span v-if="label" class="lbl">{{ label }}</span>
    <span class="cpf-wrap">
      <input
        :value="phone"
        type="tel"
        :dir="dir"
        class="input cpf-input"
        :class="inputClass"
        :placeholder="placeholder"
        autocomplete="off"
        v-bind="phoneAttr ? { [phoneAttr]: '' } : {}"
        @input="emit('update:phone', ($event.target as HTMLInputElement).value); emit('typed')"
        @keydown.enter="emit('enter')"
      />
      <button
        type="button"
        class="cpf-pick"
        title="اختار من العملاء المتسجلين"
        aria-label="اختار من العملاء المتسجلين"
        :aria-expanded="open"
        v-bind="pickerAttr ? { [pickerAttr]: '' } : {}"
        @click="toggle"
      >
        <Icon name="users" />
      </button>
    </span>
    <div v-if="open" class="cpf-panel" data-customer-picker-panel>
      <label class="cpf-search">
        <Icon name="search" />
        <input
          ref="searchInput"
          v-model="query"
          placeholder="ابحث بالاسم أو الرقم…"
          autocomplete="off"
          data-customer-picker-search
          @keydown.escape.stop="open = false"
        />
      </label>
      <p v-if="loading" class="cpf-note">بيتحمّل العملاء…</p>
      <p v-else-if="error" class="cpf-note err" role="alert">{{ error }}</p>
      <p v-else-if="shown.length === 0" class="cpf-note">
        {{ source.length === 0 ? 'مفيش عملاء متسجلين لسه.' : 'مفيش عميل مطابق للبحث.' }}
      </p>
      <div v-else class="cpf-list">
        <button
          v-for="customer in shown"
          :key="customer.id"
          type="button"
          class="cpf-item"
          :data-customer-picker-item="customer.id"
          @click="pick(customer)"
        >
          <span class="cpf-item-name"><bdi dir="rtl">{{ customer.name }}</bdi></span>
          <span v-if="customer.contact" class="cpf-item-phone num" dir="ltr">{{ customer.contact }}</span>
          <span v-else class="cpf-item-phone muted">بدون رقم</span>
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.cpf { position: relative; }
.cpf-wrap { position: relative; display: block; }
.cpf-input { width: 100%; padding-inline-start: 44px; }
.cpf-pick {
  position: absolute; inset-inline-start: 4px; top: 50%; transform: translateY(-50%);
  width: 36px; height: 36px; display: grid; place-items: center;
  border: 0; border-radius: var(--r-s); background: transparent;
  color: var(--accent-text); cursor: pointer;
}
.cpf-pick:hover { background: var(--accent-weak); }
.cpf-panel {
  position: absolute; top: calc(100% + 6px); inset-inline: 0; z-index: 60;
  background: var(--surface); border: 1px solid var(--border);
  border-radius: var(--r-l); box-shadow: var(--shadow); padding: 8px;
  display: grid; gap: 8px;
}
.cpf-search {
  display: flex; align-items: center; gap: 8px;
  border: 1px solid var(--border-strong); border-radius: var(--r-s);
  padding: 0 10px; background: var(--surface-2); color: var(--muted);
}
.cpf-search input {
  flex: 1; min-width: 0; height: 40px; border: 0; background: transparent;
  color: var(--text); font: inherit; outline: none;
}
.cpf-list { display: grid; gap: 2px; max-height: 240px; overflow: auto; }
.cpf-item {
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
  width: 100%; border: 0; background: transparent; border-radius: var(--r-s);
  padding: 9px 10px; font: inherit; color: var(--text); cursor: pointer; text-align: start;
}
.cpf-item:hover { background: var(--accent-weak); }
.cpf-item-name { font-weight: 600; min-width: 0; }
.cpf-item-phone { color: var(--muted); font-size: .88rem; white-space: nowrap; }
.cpf-note { margin: 0; padding: 6px 10px; color: var(--muted); font-size: .9rem; }
.cpf-note.err { color: var(--danger); }
</style>
