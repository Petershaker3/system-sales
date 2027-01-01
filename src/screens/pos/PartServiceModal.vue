<script setup lang="ts">
// «إضافة قطعة / خدمة» (F7): باب واحد لحاجتين بيحصلوا على الكاشير —
// قطعة موجودة في المخزون بتتضاف للفاتورة زي أي صنف، وقطعة/خدمة سريعة
// مش متسجلة في المخزون (تركيب، قطعة جت من بره، خدمة) بتتكتب باسمها
// وسعرها وبتدخل الفاتورة من غير ما تلمس رصيد المخزون.
//
// التكلفة اختيارية وبتظهر للمدير بس: البيّاع يبيع الخدمة بسعرها وتكلفتها
// صفر، والمدير يقدر يكتب تكلفتها عشان المكسب يطلع صح. الباك إند هو اللي
// بيفرض ده، مش إخفاء الخانة.
import { computed, ref } from 'vue';

import type { PosProduct } from '../../api/pos';
import { money, moneyUnitWord, num, parseMoney } from '../../ui/format';
import Icon from '../../ui/Icon.vue';
import Modal from '../../ui/Modal.vue';
import { buildIndex, search } from './search';

const props = defineProps<{
  /** أصناف المخزون القابلة للبيع، زي ما شاشة البيع شايفاها. */
  products: readonly PosProduct[];
  /** المتاح فعليًا من كل صنف بعد الفواتير المفتوحة. */
  freeStock: Readonly<Record<string, number>>;
  isManager: boolean;
}>();

const emit = defineEmits<{
  close: [];
  pickStock: [product: PosProduct];
  addQuick: [input: { name: string; priceMinor: number; costMinor: number; quantity: number }];
}>();

const tab = ref<'stock' | 'quick'>('quick');
const query = ref('');
const name = ref('');
const priceText = ref('');
const costText = ref('');
const quantity = ref(1);
const error = ref('');

const index = computed(() =>
  buildIndex(props.products.map((p) => ({ ...p, categoryWords: '' }))),
);
const results = computed(() =>
  query.value.trim() === ''
    ? [...props.products]
        .sort((a, b) => b.soldRecently - a.soldRecently || a.name.localeCompare(b.name, 'ar'))
        .slice(0, 8)
    : search(index.value, query.value, 8),
);

function freeOf(p: PosProduct): number {
  return props.freeStock[p.id] ?? p.onHand;
}

function submitQuick(): void {
  const cleanName = name.value.trim();
  if (cleanName === '') {
    error.value = 'اكتب اسم القطعة أو الخدمة.';
    return;
  }
  const priceMinor = parseMoney(priceText.value);
  if (priceMinor === null || priceMinor <= 0) {
    error.value = 'اكتب سعر بيع صحيح أكبر من صفر.';
    return;
  }
  let costMinor = 0;
  if (props.isManager && costText.value.trim() !== '') {
    const parsed = parseMoney(costText.value);
    if (parsed === null || parsed < 0) {
      error.value = 'التكلفة لازم تكون مبلغ صحيح، أو سيبها فاضية.';
      return;
    }
    costMinor = parsed;
  }
  if (!Number.isInteger(quantity.value) || quantity.value < 1 || quantity.value > 999) {
    error.value = 'الكمية لازم تكون من 1 لـ 999.';
    return;
  }
  error.value = '';
  emit('addQuick', { name: cleanName, priceMinor, costMinor, quantity: quantity.value });
}
</script>

<template>
  <Modal
    title="إضافة قطعة / خدمة"
    sub="قطعة من المخزون، أو قطعة/خدمة سريعة باسمها وسعرها"
    size="md"
    @close="emit('close')"
  >
    <div class="seg" role="tablist" aria-label="نوع الإضافة" style="margin-bottom: 12px">
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'quick'"
        :class="{ on: tab === 'quick' }"
        data-part-service-tab="quick"
        @click="tab = 'quick'"
      >
        قطعة / خدمة سريعة
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'stock'"
        :class="{ on: tab === 'stock' }"
        data-part-service-tab="stock"
        @click="tab = 'stock'"
      >
        قطعة من المخزون
      </button>
    </div>

    <form v-if="tab === 'quick'" class="stack" data-part-service-quick @submit.prevent="submitQuick">
      <div class="field">
        <label for="part-service-name">اسم القطعة أو الخدمة</label>
        <input
          id="part-service-name"
          v-model="name"
          data-autofocus
          data-part-service-name
          placeholder="مثال: تركيب سكرينة، أو قطعة غيار جت من بره"
          autocomplete="off"
        />
      </div>
      <div class="part-service-grid">
        <div class="field">
          <label for="part-service-price">سعر البيع ({{ moneyUnitWord() }})</label>
          <input
            id="part-service-price"
            v-model="priceText"
            class="num"
            inputmode="decimal"
            data-part-service-price
            placeholder="0"
          />
        </div>
        <div v-if="isManager" class="field">
          <label for="part-service-cost">التكلفة (اختياري، {{ moneyUnitWord() }})</label>
          <input
            id="part-service-cost"
            v-model="costText"
            class="num"
            inputmode="decimal"
            data-part-service-cost
            placeholder="فاضية = صفر"
          />
        </div>
        <div class="field">
          <label for="part-service-qty">الكمية</label>
          <input
            id="part-service-qty"
            v-model.number="quantity"
            class="num"
            type="number"
            min="1"
            max="999"
            data-part-service-qty
          />
        </div>
      </div>
      <p class="muted" style="margin: 0">
        بتتضاف للفاتورة الحالية من غير ما تنقص من المخزون، ومرتجعها ما بيرجعش للمخزن.
        <template v-if="!isManager">التكلفة بتتحسب صفر؛ المدير يقدر يكتبها.</template>
      </p>
      <p v-if="error" class="note warn" role="alert">{{ error }}</p>
      <div style="display: flex; gap: 8px; justify-content: flex-start">
        <button type="submit" class="btn primary" data-part-service-add>
          <Icon name="plus" /> ضيف للفاتورة
        </button>
        <button type="button" class="btn ghost" @click="emit('close')">رجوع</button>
      </div>
    </form>

    <div v-else class="stack" data-part-service-stock>
      <div class="field">
        <label for="part-service-search">ابحث في المخزون</label>
        <input
          id="part-service-search"
          v-model="query"
          data-autofocus
          data-part-service-search
          placeholder="اسم القطعة أو الباركود…"
          autocomplete="off"
        />
      </div>
      <div v-if="results.length === 0" class="muted">مفيش قطعة بالاسم ده في المخزون.</div>
      <button
        v-for="p in results"
        :key="p.id"
        type="button"
        class="part-service-row"
        :data-part-service-stock-item="p.id"
        @click="emit('pickStock', p)"
      >
        <span class="t">
          <bdi dir="rtl">{{ p.name }}</bdi>
          <small :class="{ 'danger-t': freeOf(p) <= 0 }">
            {{ freeOf(p) <= 0 ? 'خلصان من المخزن' : `متاح ${num(freeOf(p))}` }}
          </small>
        </span>
        <span class="num">{{ p.salePriceMinor === null ? 'بدون سعر' : money(p.salePriceMinor) }}</span>
      </button>
    </div>
  </Modal>
</template>

<style scoped>
.part-service-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
  gap: 10px;
}
.part-service-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  width: 100%;
  padding: 10px 12px;
  border: 1px solid var(--border);
  border-radius: var(--r-m);
  background: var(--surface);
  color: var(--text);
  text-align: start;
  cursor: pointer;
}
.part-service-row:hover { border-color: var(--accent-text); background: var(--accent-weak); }
.part-service-row .t { display: grid; gap: 2px; min-width: 0; }
.part-service-row small { color: var(--muted); }
</style>
