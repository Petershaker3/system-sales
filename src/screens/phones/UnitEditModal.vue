<script setup lang="ts">
import { computed, ref } from 'vue';
import { describeError } from '../../api/errors';
import { updateUnitDetails, type ProductUnit } from '../../api/inventory';
import { moneyInputValue, moneyUnitWord, parseMoney } from '../../ui/format';
import { withOwnerApproval } from '../../shell/approval';
import Modal from '../../ui/Modal.vue';
import { toast } from '../../ui/toast';
import { normalizeImeiDigits, validateImeiInput } from '../pos/imei';

const props = defineProps<{ unit: ProductUnit; deviceName: string }>();
const emit = defineEmits<{ close: []; saved: [] }>();

const imei = ref(props.unit.imei);
const imei2 = ref(props.unit.imei2 ?? '');
const color = ref(props.unit.color ?? '');
const grade = ref<'A' | 'B' | 'C' | ''>((props.unit.conditionGrade as 'A' | 'B' | 'C' | null) ?? '');
const battery = ref(props.unit.batteryHealthPct == null ? '' : String(props.unit.batteryHealthPct));
const accessories = ref(props.unit.accessories ?? '');
const sellerName = ref(props.unit.sellerName ?? '');
const sellerPhone = ref(props.unit.sellerPhone ?? '');
const sellerNationalId = ref(props.unit.sellerNationalId ?? '');
const intakeNote = ref(props.unit.intakeNote ?? '');
const unitCost = ref(moneyInputValue(props.unit.unitCostMinor ?? 0));
const reason = ref('');
const costChanged = computed(() => parseMoney(unitCost.value) !== (props.unit.unitCostMinor ?? 0));
const error = ref('');
const busy = ref(false);

const primaryDigits = computed(() => normalizeImeiDigits(imei.value));
const primaryValidation = computed(() => validateImeiInput(imei.value));
const secondaryDigits = computed(() => normalizeImeiDigits(imei2.value));
const secondaryValidation = computed(() => secondaryDigits.value === '' || validateImeiInput(imei2.value).ok);
const canSave = computed(() =>
  primaryValidation.value.ok && secondaryValidation.value && primaryDigits.value !== secondaryDigits.value && !busy.value,
);

async function save(): Promise<void> {
  if (!canSave.value) return;
  error.value = '';
  busy.value = true;
  try {
    const primary = validateImeiInput(imei.value);
    if (!primary.ok) return;
    if (costChanged.value && reason.value.trim() === '') {
      error.value = 'اكتب سبب تعديل تكلفة الجهاز.';
      return;
    }
    const payload = {
      imei: primary.imei,
      imei2: secondaryDigits.value ? normalizeImeiDigits(imei2.value) : null,
      color: color.value.trim() || null,
      conditionGrade: grade.value || null,
      batteryHealthPct: battery.value === '' ? null : Number(battery.value),
      accessories: accessories.value.trim() || null,
      sellerName: sellerName.value.trim() || null,
      sellerPhone: sellerPhone.value.trim() || null,
      sellerNationalId: sellerNationalId.value.trim() || null,
      intakeNote: intakeNote.value.trim() || null,
      unitCostMinor: parseMoney(unitCost.value) ?? (props.unit.unitCostMinor ?? 0),
      reason: reason.value.trim() || null,
    };
    if (costChanged.value) {
      const outcome = await withOwnerApproval(
        () => updateUnitDetails(props.unit.id, payload),
        `تعديل تكلفة جهاز «${props.deviceName}»`,
        { kind: 'stock_owner_edit', target: props.unit.productId }
      );
      if (outcome.status === 'cancelled') return;
    } else {
      await updateUnitDetails(props.unit.id, payload);
    }
    toast(`اتحفظت تفاصيل «${props.deviceName}»`, 'ok');
    emit('saved');
    emit('close');
  } catch (cause) {
    error.value = describeError(cause);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Modal title="تعديل بيانات الجهاز" :sub="props.deviceName" size="md" @close="emit('close')">
    <form id="unit-edit-form" class="stack" data-unit-edit-form @submit.prevent="save">

      <div class="row unit-edit-row">
        <label class="field grow">
          <span>IMEI الأساسي</span>
          <input v-model="imei" dir="ltr" inputmode="numeric" maxlength="19" autocomplete="off" data-unit-imei />
        </label>
        <label class="field grow">
          <span>IMEI إضافي، اختياري</span>
          <input v-model="imei2" dir="ltr" inputmode="numeric" maxlength="19" autocomplete="off" data-unit-imei2 />
        </label>
      </div>
      <p v-if="primaryDigits && !primaryValidation.ok" class="muted small" role="status">راجع رقم IMEI، لازم يكون 15 رقمًا صحيحًا.</p>
      <p v-else-if="secondaryDigits && !secondaryValidation" class="muted small" role="status">رقم IMEI الإضافي غير صحيح.</p>
      <p v-else-if="secondaryDigits === primaryDigits" class="muted small" role="alert">لازم الرقمين يكونوا مختلفين.</p>

      <div class="row unit-edit-row">
        <label class="field grow">
          <span>اللون</span>
          <input v-model="color" maxlength="40" data-unit-color />
        </label>
        <div class="field grow">
          <span>حالة الجهاز</span>
          <select v-model="grade" aria-label="حالة الجهاز" data-unit-grade>
            <option value="">غير محددة</option>
            <option value="A">A</option>
            <option value="B">B</option>
            <option value="C">C</option>
          </select>
        </div>
        <label class="field grow">
          <span>صحة البطارية، من 1 إلى 100</span>
          <input v-model="battery" type="number" min="1" max="100" inputmode="numeric" data-unit-battery />
        </label>
      </div>

      <label class="field"><span>الملحقات مع الجهاز</span><input v-model="accessories" maxlength="240" data-unit-accessories /></label>
      <div class="row unit-edit-row">
        <label class="field grow"><span>اسم البائع</span><input v-model="sellerName" maxlength="120" data-unit-seller-name /></label>
        <label class="field grow"><span>هاتف البائع</span><input v-model="sellerPhone" maxlength="40" inputmode="tel" data-unit-seller-phone /></label>
        <label class="field grow"><span>رقم هوية البائع</span><input v-model="sellerNationalId" maxlength="14" inputmode="numeric" data-unit-seller-id /></label>
      </div>
      <label class="field"><span>ملاحظة الفحص والاستلام</span><textarea v-model="intakeNote" maxlength="400" rows="3" data-unit-intake-note></textarea></label>

      <div class="row unit-edit-row">
        <label class="field grow">
          <span>تكلفة شراء الجهاز — {{ moneyUnitWord() }}</span>
          <input v-model="unitCost" inputmode="decimal" autocomplete="off" data-unit-cost />
        </label>
        <label v-if="costChanged" class="field grow">
          <span>سبب تعديل التكلفة (موافقة المالك)</span>
          <input v-model="reason" autocomplete="off" placeholder="مثال: تصحيح سعر الشراء" data-unit-cost-reason />
        </label>
      </div>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
    </form>
    <template #foot>
      <button type="submit" form="unit-edit-form" class="btn primary" :disabled="!canSave" data-unit-edit-save>حفظ التفاصيل</button>
      <button type="button" class="btn ghost" @click="emit('close')">رجوع</button>
    </template>
  </Modal>
</template>

<style scoped>
.unit-edit-row {
  gap: var(--space-3, 0.75rem);
  flex-wrap: wrap;
}

.unit-edit-cost {
  justify-content: space-between;
  gap: var(--space-2, 0.5rem);
  flex-wrap: wrap;
}

.unit-edit-row > .field {
  min-width: min(100%, 15rem);
}
</style>
