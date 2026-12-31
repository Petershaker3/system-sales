<script setup lang="ts">
// «المصاريف» — the shop's own spending, in one list (`ADR-043`).
//
// Two kinds of money share this screen because they are one question to the owner:
// what left the shop this month? Whether it came out of the till during a shift or
// out of their own pocket at the landlord's door, the section records it, totals it,
// and says which is which. A drawer expense still reduces that shift's expected cash
// — the accounting did not move, the place you read it from did.
//
// Nothing here is editable. Every row is a movement of money, and a movement that can
// be rewritten after the fact is a number nobody can audit (`ADR-024`).

import { computed, onMounted, ref } from 'vue';

import { describeError } from '../../api/errors';
import {
  expensesOverview,
  recordShopExpense,
  type ExpenseOverview,
  type ExpenseRow,
  type PaidFrom,
} from '../../api/expenses';
import type { Session } from '../../api/identity';
import { appearance, setAppearance } from '../../ui/appearance';
import { dg, money, moneyInputValue, parseMoney } from '../../ui/format';
import { addFixedExpense, updateFixedExpense, removeFixedExpense, fixedExpenseSourceAvailable, FIXED_EXPENSES_KEY, parseFixedExpenses, type FixedExpense } from './fixed-expenses';
import Icon from '../../ui/Icon.vue';
import { toast } from '../../ui/toast';
import {
  categorySharePercent,
  drawerAvailabilityNote,
  effectivePaidFrom,
  expensePeriodBounds,
  EXPENSE_PERIODS,
  forgetReason,
  keepReason,
  keptReasons,
  MAX_REASON_CHARS,
  paidFromLabel,
  reasonChoices,
  suggestedCategories,
  topCategory,
  type ExpensePeriodKey,
} from './expenses';

const props = defineProps<{
  session: Session;
}>();

const emit = defineEmits<{
  changed: [];
}>();

const overview = ref<ExpenseOverview | null>(null);
const period = ref<ExpensePeriodKey>('today');
const loading = ref(true);
const saving = ref(false);

const category = ref('');
const amountText = ref('');
const noteText = ref('');
/** Note is minor: hidden behind a small button beside the source toggle. */
const showNote = ref(false);
const chosenPaidFrom = ref<PaidFrom>('outside');
const fixedExpenses = ref<FixedExpense[]>([]);
const fixedStorageError = ref('');
const editingFixedId = ref<string | null>(null);
let fixedReadFailed = false;

const openShiftId = computed<string | null>(() => overview.value?.openShiftId ?? null);
const rows = computed<readonly ExpenseRow[]>(() => overview.value?.rows ?? []);
const totals = computed(() => ({
  total: overview.value?.totalMinor ?? 0,
  drawer: overview.value?.drawerMinor ?? 0,
  outside: overview.value?.outsideMinor ?? 0,
  count: overview.value?.count ?? 0,
}));
const byCategory = computed(() => overview.value?.byCategory ?? []);
const best = computed(() => topCategory(byCategory.value));
/**
 * The chips above the reason field: what the shop kept on purpose (the «إضافة»
 * beside the box), then the reasons it has written before. A reason already typed
 * here is offered first thing, so the second payment of the month is one tap.
 */
const kept = computed(() => keptReasons(appearance.expenseReasons));
const chips = computed(() =>
  reasonChoices(
    kept.value,
    suggestedCategories(overview.value?.knownCategories ?? [])
  )
);
const typedIsKept = computed(() => kept.value.split(',').includes(category.value.trim()));
const canKeepTyped = computed(
  () => category.value.trim() !== '' && !typedIsKept.value
);
const paidFrom = computed<PaidFrom>(() =>
  effectivePaidFrom(openShiftId.value, chosenPaidFrom.value)
);
const periodLabel = computed<string>(
  () => EXPENSE_PERIODS.find((p) => p.k === period.value)?.label ?? ''
);

function isOwner(): boolean {
  return props.session.role === 'manager';
}

async function load(): Promise<void> {
  loading.value = true;
  try {
    const bounds = expensePeriodBounds(period.value);
    overview.value = await expensesOverview(bounds.fromMs, bounds.toMs);
  } catch (error) {
    toast(describeError(error), 'err');
  } finally {
    loading.value = false;
  }
}

async function selectPeriod(next: ExpensePeriodKey): Promise<void> {
  if (period.value === next) return;
  period.value = next;
  await load();
}

function pickCategory(value: string): void {
  category.value = value;
}

/**
 * Keep the typed reason for next time («إضافة» beside the field).
 *
 * It writes the shop's own list of labels — nothing about an expense that was
 * already recorded. Refused reasons (blank, too long, already kept) say why
 * instead of failing silently.
 */
async function keepTypedReason(): Promise<void> {
  const value = category.value.trim();
  const next = keepReason(kept.value, value);
  if (next === null) {
    toast(
      value === ''
        ? 'اكتب اسم البند الأول وبعدين دوس «إضافة»'
        : typedIsKept.value
          ? `«${value}» متضاف عندك بالفعل`
          : `اسم البند لازم يكون أقصر من ${MAX_REASON_CHARS} حرف ومن غير فاصلة`,
      value === '' || typedIsKept.value ? 'info' : 'err'
    );
    return;
  }
  try {
    await setAppearance({ expenseReasons: next });
    toast(`«${value}» بقى في القايمة — هتلاقيه زرار جاهز المرة الجاية`, 'ok');
  } catch (error) {
    toast(describeError(error), 'err');
  }
}

/** Drop a kept reason from the quick list (the shop stopped paying it). */
async function forgetKeptReason(value: string): Promise<void> {
  try {
    await setAppearance({ expenseReasons: forgetReason(kept.value, value) });
    toast(`«${value}» اتشال من القايمة السريعة — المصاريف المسجلة زي ما هي`, 'info');
  } catch (error) {
    toast(describeError(error), 'err');
  }
}

async function submitExpense(): Promise<void> {
  if (saving.value) return;
  const label = category.value.trim();
  if (label === '') {
    toast('اكتب اسم البند الأول', 'err');
    return;
  }
  const amountMinor = parseMoney(amountText.value);
  if (amountMinor === null || amountMinor <= 0) {
    toast('اكتب المبلغ بشكل صحيح', 'err');
    return;
  }
  saving.value = true;
  try {
    await recordShopExpense(label, amountMinor, noteText.value.trim() || null, paidFrom.value);
    // The new row may fall outside the window on screen (a «النهارده» filter and a row
    // written just before midnight); the reload is the truth either way.
    await load();
    amountText.value = '';
    noteText.value = '';
    toast(`اتسجل مصروف «${label}» بمبلغ ${money(amountMinor)}`, 'ok');
    emit('changed');
  } catch (error) {
    toast(describeError(error), 'err');
  } finally {
    saving.value = false;
  }
}

// Templates are device-local and compatible with the divergent branch's key.
// They never post money: selection only fills the existing, validated form.
function loadFixed(): void {
  try { fixedExpenses.value = parseFixedExpenses(window.localStorage.getItem(FIXED_EXPENSES_KEY)); }
  catch { fixedReadFailed = true; fixedStorageError.value = 'تعذّرت قراءة البنود الثابتة. لم يتم تغيير البيانات المحفوظة.'; }
}
function saveFixed(next: FixedExpense[]): boolean {
  if (fixedReadFailed) return false;
  try {
    window.localStorage.setItem(FIXED_EXPENSES_KEY, JSON.stringify(next));
    fixedExpenses.value = next;
    fixedStorageError.value = '';
    return true;
  } catch { fixedStorageError.value = 'تعذّر حفظ البنود الثابتة؛ لم يتم حفظ التغيير.'; return false; }
}
function pinCurrentExpense(): void {
  const label = category.value.trim();
  if (!label) { toast('اكتب اسم البند الأول', 'err'); return; }
  const amount = amountText.value.trim() === '' ? null : parseMoney(amountText.value);
  if (amountText.value.trim() !== '' && (amount === null || amount <= 0)) { toast('اكتب المبلغ بشكل صحيح', 'err'); return; }
  const entry: FixedExpense = { id: `fx-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`, category: label, amountMinor: amount, note: noteText.value.trim() || null, paidFrom: paidFrom.value };
  try {
    const next = addFixedExpense(fixedExpenses.value, entry);
    if (next.length === fixedExpenses.value.length) { toast('البند مثبّت بالفعل', 'info'); return; }
    if (saveFixed(next)) toast('اتحفظ البند على الجهاز', 'ok');
  } catch { toast('القايمة ممتلئة؛ شيل بند قبل إضافة غيره', 'err'); }
}
function fillFixed(entry: FixedExpense): boolean {
  if (!fixedExpenseSourceAvailable(entry, openShiftId.value)) {
    toast('البند من الدرج؛ افتح وردية قبل استخدامه، أو اكتب المصروف يدوياً من مصدر آخر', 'err');
    return false;
  }
  category.value = entry.category;
  amountText.value = entry.amountMinor === null ? '' : moneyInputValue(entry.amountMinor);
  noteText.value = entry.note ?? '';
  showNote.value = noteText.value !== '';
  chosenPaidFrom.value = entry.paidFrom;
  toast('راجع البند والمصدر ثم سجّل المصروف', 'info');
  return true;
}
function selectFixed(entry: FixedExpense): void { if (fillFixed(entry)) editingFixedId.value = null; }
function editFixed(entry: FixedExpense): void { if (fillFixed(entry)) editingFixedId.value = entry.id; }
function updateFixed(): void {
  const old = fixedExpenses.value.find(x => x.id === editingFixedId.value);
  if (!old) { editingFixedId.value = null; return; }
  if (old.paidFrom === 'drawer' && openShiftId.value === null) { toast('الوردية اتقفلت؛ افتح وردية قبل تعديل البند المحفوظ من الدرج', 'err'); return; }
  const label = category.value.trim();
  const amount = amountText.value.trim() === '' ? null : parseMoney(amountText.value);
  if (!label || (amountText.value.trim() !== '' && (amount === null || amount <= 0))) { toast('راجع اسم البند والمبلغ', 'err'); return; }
  try {
    const next = updateFixedExpense(fixedExpenses.value, { ...old, category: label, amountMinor: amount, note: noteText.value.trim() || null, paidFrom: paidFrom.value });
    if (saveFixed(next)) { editingFixedId.value = null; toast('اتعدّل البند المحفوظ', 'ok'); }
  } catch { toast('البند ده مثبّت بالفعل', 'err'); }
}
function removeFixed(id: string): void {
  if (saveFixed(removeFixedExpense(fixedExpenses.value, id)) && editingFixedId.value === id) editingFixedId.value = null;
}

function fmtDay(ms: number): string {
  const date = new Date(ms);
  const day = String(date.getDate()).padStart(2, '0');
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const time = `${String(date.getHours()).padStart(2, '0')}:${String(
    date.getMinutes()
  ).padStart(2, '0')}`;
  return `${day}/${month} · ${time}`;
}

onMounted(() => {
  loadFixed();
  void load();
});
</script>

<template>
  <div class="page" data-expenses-screen>
    <div class="page-h" style="justify-content: space-between; flex-wrap: wrap; gap: 10px">
      <div>
        <h2>المصاريف</h2>
        <p class="sub">كل اللي خرج من المحل في الفترة دي — من الدرج ومن برّاه — في قايمة واحدة.</p>
      </div>
      <div class="seg" role="tablist" aria-label="فترة المصاريف">
        <button
          v-for="p in EXPENSE_PERIODS"
          :key="p.k"
          type="button"
          :class="{ active: period === p.k }"
          :data-expenses-period="p.k"
          @click="selectPeriod(p.k)"
        >
          {{ p.label }}
        </button>
      </div>
    </div>

    <!-- The three numbers the current window adds up to. -->
    <!-- أرقام الفترة المختارة؛ «النهارده» (الافتراضي) بتاخد الإطار الأخضر -->
    <div
      class="cards"
      :class="{ 'today-frame': period === 'today' }"
      :data-expenses-today-frame="period === 'today'"
      data-expenses-totals
    >
      <div class="card">
        <div class="muted" style="font-size: 0.85rem">إجمالي المصاريف</div>
        <div class="num" style="font-size: 1.45rem; font-weight: 700" data-expenses-total>
          {{ money(totals.total) }}
        </div>
        <div class="muted" style="font-size: 0.8rem">{{ dg(totals.count) }} حركة في الفترة</div>
      </div>
      <div class="card">
        <div class="muted" style="font-size: 0.85rem">من الدرج</div>
        <div class="num" style="font-size: 1.45rem; font-weight: 700" data-expenses-drawer>
          {{ money(totals.drawer) }}
        </div>
        <div class="muted" style="font-size: 0.8rem">بتخصم من متوقع الدرج في الوردية</div>
      </div>
      <div class="card">
        <div class="muted" style="font-size: 0.85rem">من برّه الدرج</div>
        <div class="num" style="font-size: 1.45rem; font-weight: 700" data-expenses-outside>
          {{ money(totals.outside) }}
        </div>
        <div class="muted" style="font-size: 0.8rem">مدفوعة من جيب المالك أو حساب تاني</div>
      </div>
    </div>

    <div class="exp-grid">
      <!-- Recording one. -->
      <section class="card" data-expenses-form>
        <h3 style="margin-top: 0">سجّل مصروف</h3>

        <label class="field">
          <span>البند</span>
          <div class="reason-field">
            <input
              v-model="category"
              type="text"
              :maxlength="MAX_REASON_CHARS"
              placeholder="مثال: إيجار المحل"
              list="expense-reason-options"
              data-expenses-category
            />
            <!-- «إضافة»: المصاريف المتكررة تتكتب مرة وتتسجل بعدها بضغطة -->
            <button
              type="button"
              class="btn sm soft keep-reason-btn"
              :disabled="!canKeepTyped"
              :title="
                typedIsKept
                  ? 'البند ده متضاف عندك بالفعل'
                  : 'ضيف البند ده للقايمة السريعة اللي تحت'
              "
              data-expenses-keep-reason
              @click="keepTypedReason"
            >
              <Icon name="plus" /><span>إضافة</span>
            </button>
          </div>
        </label>
        <datalist id="expense-reason-options">
          <option v-for="chip in chips" :key="chip" :value="chip" />
        </datalist>
        <div v-if="chips.length > 0" class="row" style="gap: 6px; flex-wrap: wrap; margin: 8px 0 12px">
          <span
            v-for="chip in chips"
            :key="chip"
            class="chip reason-chip"
            :class="{ active: category === chip, kept: kept.split(',').includes(chip) }"
          >
            <button
              type="button"
              class="reason-pick"
              :data-expenses-chip="chip"
              @click="pickCategory(chip)"
            >
              {{ chip }}
            </button>
            <button
              v-if="kept.split(',').includes(chip)"
              type="button"
              class="reason-forget"
              :data-expenses-forget="chip"
              title="شيله من القايمة السريعة (المصاريف المسجلة زي ما هي)"
              @click="forgetKeptReason(chip)"
            >
              <Icon name="x" />
            </button>
          </span>
        </div>

        <label class="field">
          <span>المبلغ (جنيه)</span>
          <input
            v-model="amountText"
            type="text"
            inputmode="decimal"
            placeholder="0"
            data-expenses-amount
          />
        </label>
        <div class="row" style="gap: 8px; align-items: center; margin: 4px 0 8px; flex-wrap: wrap">
        <div class="seg" role="radiogroup" aria-label="مصدر الفلوس">
          <button
            type="button"
            :class="{ active: paidFrom === 'outside' }"
            :disabled="openShiftId === null"
            data-expenses-paid-from="outside"
            @click="chosenPaidFrom = 'outside'"
          >
            من برّه الدرج
          </button>
          <button
            type="button"
            :class="{ active: paidFrom === 'drawer' }"
            :disabled="openShiftId === null"
            data-expenses-paid-from="drawer"
            @click="chosenPaidFrom = 'drawer'"
          >
            من الدرج
          </button>
        </div>
        <button
          type="button"
          class="btn sm ghost"
          data-expenses-note-toggle
          :aria-expanded="showNote"
          @click="showNote = !showNote"
        >
          <Icon name="plus" /> ملاحظة<span v-if="noteText.trim() !== ''" data-expenses-note-indicator aria-label="في ملاحظة مكتوبة" style="color: var(--accent-text); font-size: .6rem; margin-inline-start: 4px">●</span>
        </button>
        <input
          v-if="showNote"
          v-model="noteText"
          type="text"
          maxlength="300"
          placeholder="ملاحظة (اختياري) — مثال: دفعت لمحمد"
          class="in sm"
          data-expenses-note
          style="flex: 1; min-width: 180px"
        />
        <button
          v-if="showNote && noteText !== ''"
          type="button"
          class="btn sm ghost"
          data-expenses-note-clear
          @click="noteText = ''"
        >
          مسح
        </button>
        </div>
        <p class="muted" style="margin: 0 0 10px" data-expenses-drawer-note>
          {{ drawerAvailabilityNote(openShiftId) }}
        </p>

        <button
          type="button"
          class="btn primary"
          :disabled="saving"
          data-expenses-save
          @click="submitExpense"
        >
          <Icon name="plus" />
          {{ saving ? 'بيتسجل…' : 'سجّل المصروف' }}
        </button>
        <button type="button" class="btn ghost" data-fixed-expenses-pin @click="pinCurrentExpense">ثبّت البند الحالي</button>
        <button v-if="editingFixedId" type="button" class="btn" data-fixed-expenses-update @click="updateFixed">احفظ تعديل البند</button>
        <button v-if="editingFixedId" type="button" class="btn ghost" @click="editingFixedId = null">إلغاء تعديل البند</button>
        <p v-if="fixedStorageError" role="alert" class="danger-t">{{ fixedStorageError }}</p>
        <div data-fixed-expenses>
          <h3>البنود الثابتة</h3>
          <p class="muted">محفوظة على الجهاز فقط ولا تشملها نسخة المحل الاحتياطية. اختيار البند يملأ النموذج ولا يسجّل حركة تلقائياً.</p>
          <p v-if="fixedExpenses.length === 0 && !fixedStorageError" class="muted">مفيش بنود مثبّتة.</p>
          <div v-for="entry in fixedExpenses" :key="entry.id" class="row" style="gap: 8px; margin: 6px 0" :data-fixed-expense="entry.id">
            <button type="button" class="btn sm" @click="selectFixed(entry)">{{ entry.category }} · {{ entry.amountMinor === null ? 'المبلغ اختياري' : money(entry.amountMinor) }} · {{ paidFromLabel(entry.paidFrom) }}</button>
            <button type="button" class="btn sm ghost" :data-fixed-expense-edit="entry.id" @click="editFixed(entry)">تعديل</button>
            <button type="button" class="icon-btn sm" aria-label="شيل التثبيت" @click="removeFixed(entry.id)"><Icon name="x" /></button>
          </div>
        </div>
        <p class="muted" style="margin: 10px 0 0; font-size: 0.82rem">
          المصروف بيتسجل مرة واحدة ومابيتعدّلش — لو غلطت سجّل الحركة الصح واكتب في الملاحظة إنها
          تصحيح للغلطة.
        </p>
      </section>

      <!-- Where the money went. -->
      <section class="card" data-expenses-by-category>
        <div class="row" style="justify-content: space-between; align-items: baseline">
          <h3 style="margin: 0">التوزيع على البنود</h3>
          <span class="muted" style="font-size: 0.82rem">
            <template v-if="best !== null">
              أكتر بند: <b data-expenses-top-category>{{ best.category }}</b>
            </template>
            <template v-else>مفيش مصاريف في الفترة</template>
          </span>
        </div>
        <div
          v-if="byCategory.length === 0"
          class="muted"
          style="padding: 10px 0"
          data-expenses-categories-empty
        >
          لسه مفيش مصاريف متسجلة في الفترة دي.
        </div>
        <div v-for="entry in byCategory" :key="entry.category" data-expenses-cat-row>
          <div class="row" style="justify-content: space-between; align-items: baseline">
            <b>{{ entry.category }}</b>
            <span class="num">{{ money(entry.totalMinor) }}</span>
          </div>
          <div class="share-track">
            <span :style="{ width: `${categorySharePercent(totals.total, entry.totalMinor)}%` }" />
          </div>
          <small class="muted">{{ dg(entry.count) }} حركة</small>
        </div>
      </section>
    </div>

    <!-- The list. -->
    <div class="card" style="padding: 0; overflow: hidden">
      <div class="row" style="padding: 12px 16px; justify-content: space-between; align-items: baseline">
        <b>سجل المصاريف</b>
        <span class="muted" style="font-size: 0.82rem">{{ periodLabel }}</span>
      </div>

      <div v-if="loading" class="muted" style="padding: 16px">بيتحمّل…</div>
      <div v-else-if="rows.length === 0" class="muted" style="padding: 16px" data-expenses-empty>
        مفيش مصاريف في الفترة دي. أول ما تسجّل واحد هيظهر هنا على طول.
      </div>
      <div v-else class="table-wrap" style="border: 0; border-radius: 0">
        <table class="t">
          <thead>
            <tr>
              <th>التاريخ</th>
              <th>البند</th>
              <th>المصدر</th>
              <th>اللي سجّله</th>
              <th>ملاحظة</th>
              <th style="text-align: end">المبلغ</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="row in rows" :key="row.id" data-expenses-row>
              <td class="num muted">{{ fmtDay(row.createdAt) }}</td>
              <td><b>{{ row.category }}</b></td>
              <td>
                <span class="tag" :class="row.paidFrom === 'drawer' ? 'warn' : ''">
                  {{ paidFromLabel(row.paidFrom) }}
                </span>
              </td>
              <td class="muted">{{ row.createdByName }}</td>
              <td class="muted">{{ row.note ?? '—' }}</td>
              <td class="num" style="text-align: end">{{ money(row.amountMinor) }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <p v-if="!isOwner()" class="muted">
      قسم المصاريف للمالك — البيّاع بيسجّل مصاريف الدرج من شاشة الوردية.
    </p>
  </div>
</template>

<style scoped>
/* Form and breakdown side by side, one above the other on a handset. */
.exp-grid {
  display: grid;
  grid-template-columns: minmax(0, 1.1fr) minmax(0, 0.9fr);
  gap: 14px;
  align-items: start;
}

/* One bar per category, sized by its share of the window's spending. */
.share-track {
  height: 6px;
  border-radius: 3px;
  background: var(--surface-2);
  margin: 4px 0 2px;
  overflow: hidden;
}
.share-track span {
  display: block;
  height: 100%;
  border-radius: 3px;
  background: var(--accent-fill);
}

/* The reason box and the «إضافة» beside it: one field, one shortcut. The button
   is inside the field's row so «اكتب البند» and «خليه جاهز» read as one act. */
.reason-field {
  display: flex;
  align-items: stretch;
  gap: 8px;
}
.reason-field input {
  flex: 1;
  min-width: 0;
}
.keep-reason-btn {
  flex: none;
  height: auto;
  padding-inline: 14px;
  white-space: nowrap;
}

/* A chip that can be picked and — when the shop kept it — dropped again. */
.reason-chip {
  padding: 0;
  gap: 0;
  overflow: hidden;
}
.reason-chip .reason-pick {
  border: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  font-weight: 600;
  padding: 6px 10px;
  cursor: pointer;
}
.reason-chip.kept .reason-pick {
  padding-inline-end: 4px;
}
.reason-chip .reason-forget {
  border: 0;
  border-inline-start: 1px solid color-mix(in srgb, currentColor 25%, transparent);
  background: transparent;
  color: inherit;
  display: inline-flex;
  align-items: center;
  padding: 0 6px;
  cursor: pointer;
  opacity: 0.75;
}
.reason-chip .reason-forget:hover {
  opacity: 1;
}
.reason-chip .reason-forget svg.i {
  width: 13px;
  height: 13px;
}

@media (max-width: 900px) {
  .exp-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
