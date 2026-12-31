<script setup lang="ts">
/**
 * «محافظ المحل» & «عمولات الخدمات» cards in Settings
 * (Plan item 1.10, `ADR-025`, `docs/ui/mockup-v1/views/settings.js`).
 */
import { computed, onMounted, ref } from 'vue';

import { describeError } from '../../api/errors';
import {
  createWallet,
  deleteWallet,
  updateWallet,
  walletsOverview,
  type WalletPayMethod,
  type WalletSummary,
} from '../../api/wallet';
import {
  formatFeeTiers,
  parseFeeTiers,
  validateFeeTiers,
  resolveWalletPeriodBounds,
  WALLET_PAY_OPTIONS,
  WALLET_PRESETS,
  type FeeTier,
} from '../wallets/wallets';
import {
  appearance,
  type ServiceFeeMode,
  setAppearance,
} from '../../ui/appearance';
import { money, moneyInputValue, moneyUnitWord, num, parseMoney } from '../../ui/format';
import Icon from '../../ui/Icon.vue';
import { toast } from '../../ui/toast';
import { withOwnerApproval } from '../../shell/approval';

interface EditableWalletRow {
  id: string;
  name: string;
  /** Company label, empty when the wallet stands on its own (`ADR-040`). */
  company: string;
  number: string;
  color: string;
  openingEgp: string;
  minAlertEgp: string;
  maxLimitEgp: string;
  dailyLimitEgp: string;
  /** The month's ceiling (`0034`); 0 means «no limit». */
  monthlyLimitEgp: string;
  payMethod: WalletPayMethod | '';
  sort: number;
  hidden: boolean;
  isCustom: boolean;
  balanceMinor: number;
  /** Opening balance as loaded; changing it needs `openingReason`. */
  originalOpeningMinor: number;
  openingReason: string;
  feeMode: string; feeFixedEgp: string; feePercent: string; feeMinEgp: string; feeTiers: string;
}

const rows = ref<EditableWalletRow[]>([]);
const newWalName = ref('');
const newWalNumber = ref('');
const newWalCompany = ref('');
const newWalColor = ref('#0d7377');
const busy = ref(false);

interface TierRow { upTo: string; pct: string; min: string }
const tierRows = ref<TierRow[]>([]);
function loadTierRows(): void {
  tierRows.value = parseFeeTiers(appearance.serviceFeeTiers).map((t) => ({
    upTo: t.upToEgp === null ? '*' : String(t.upToEgp),
    pct: String(t.pct),
    min: String(t.minEgp),
  }));
}
function addTierRow(): void {
  tierRows.value.push({ upTo: '*', pct: feePctInput.value || '1', min: feeMinInput.value || '5' });
}
function removeTierRow(i: number): void {
  tierRows.value.splice(i, 1);
}
const tierError = ref<string | null>(null);
async function saveFeeTiers(): Promise<void> {
  const numOrNaN = (raw: string): number =>
    raw.trim() === '' ? Number.NaN : Number(raw);
  const tiers: FeeTier[] = tierRows.value.map((r) => ({
    upToEgp: r.upTo.trim() === '*' ? null : numOrNaN(r.upTo),
    pct: numOrNaN(r.pct),
    minEgp: numOrNaN(r.min),
  }));
  // Order is part of the meaning: out-of-order/duplicate ceilings or «*» in
  // the middle are refused here, naming the row, and nothing is saved.
  const validation = validateFeeTiers(tiers);
  if (!validation.ok) {
    tierError.value = validation.message;
    toast(validation.message, 'err');
    return;
  }
  tierError.value = null;
  try {
    await setAppearance({ serviceFeeTiers: formatFeeTiers(tiers) });
    loadTierRows();
    toast(tiers.length ? 'اتحفظت شرائح العمولة' : 'اتلغت الشرائح، العمولة بالقاعدة الواحدة', 'ok');
  } catch (err) {
    toast(describeError(err), 'err');
  }
}

const feePctInput = ref(appearance.serviceFeePct);
const feeMinInput = ref(appearance.serviceFeeMin);
const billFeeInput = ref(appearance.billFee);

const visibleCount = computed<number>(
  () => rows.value.filter((r) => !r.hidden).length
);
const totalBalanceMinor = computed<number>(() =>
  rows.value
    .filter((r) => !r.hidden)
    .reduce((acc, r) => acc + r.balanceMinor, 0)
);

function summaryToRow(ws: WalletSummary): EditableWalletRow {
  const w = ws.wallet;
  return {
    id: w.id,
    name: w.name,
    company: w.company ?? '',
    number: w.number,
    color: w.color,
    openingEgp: moneyInputValue(w.openingBalanceMinor),
    minAlertEgp: moneyInputValue(w.minAlertMinor),
    maxLimitEgp: moneyInputValue(w.maxLimitMinor),
    dailyLimitEgp: moneyInputValue(w.dailyLimitMinor),
    monthlyLimitEgp: moneyInputValue(w.monthlyLimitMinor),
    payMethod: w.payMethod ?? '',
    sort: w.sort,
    hidden: w.hidden,
    isCustom: w.isCustom,
    balanceMinor: ws.balanceMinor,
    originalOpeningMinor: w.openingBalanceMinor,
    openingReason: '',
    feeMode: w.feeMode ?? 'global', feeFixedEgp: moneyInputValue(w.feeFixedMinor ?? 0),
    feePercent: String((w.feePercentBp ?? 0) / 100), feeMinEgp: moneyInputValue(w.feeMinMinor ?? 0),
    feeTiers: w.feeTiers ?? '',
  };
}

async function loadWallets(): Promise<void> {
  try {
    const bounds = resolveWalletPeriodBounds('today');
    const overview = await walletsOverview(
      bounds.todayFromMs,
      bounds.periodFromMs,
      bounds.periodToMs,
      null,
      10
    );
    rows.value = overview.wallets.map(summaryToRow);
  } catch (err) {
    toast(describeError(err), 'err');
  }
}

onMounted(() => {
  loadTierRows();
  void loadWallets();
});

async function saveWalletRow(
  row: EditableWalletRow,
  msg = 'اتحفظت إعدادات المحفظة'
): Promise<void> {
  if (busy.value) return;
  const openingMinor = Math.max(0, parseMoney(row.openingEgp) ?? 0);
  const openingChanged = openingMinor !== row.originalOpeningMinor;
  if (openingChanged && !row.openingReason.trim()) {
    toast('غيّرت الرصيد الافتتاحي، اكتب سبب التغيير الأول', 'err');
    return;
  }
  const minMinor = parseMoney(row.minAlertEgp) ?? 0;
  const maxMinor = parseMoney(row.maxLimitEgp) ?? 0;
  const dailyMinor = parseMoney(row.dailyLimitEgp) ?? 0;
  const monthlyMinor = parseMoney(row.monthlyLimitEgp) ?? 0;

  busy.value = true;
  try {
    const outcome = await withOwnerApproval(() => updateWallet({
      walletId: row.id,
      name: row.name.trim(),
      number: row.number.trim(),
      color: row.color,
      openingBalanceMinor: openingMinor,
      openingReason: openingChanged ? row.openingReason.trim() : null,
      minAlertMinor: Math.max(0, minMinor),
      maxLimitMinor: Math.max(0, maxMinor),
      dailyLimitMinor: Math.max(0, dailyMinor),
      monthlyLimitMinor: Math.max(0, monthlyMinor),
      payMethod: row.payMethod === '' ? null : row.payMethod,
      company: row.company.trim() || null,
      sort: row.sort,
      hidden: row.hidden,
      feeMode: row.feeMode,
      feeFixedMinor: Math.max(0, parseMoney(row.feeFixedEgp) ?? 0),
      feePercentBp: Math.round(Math.max(0, Number(row.feePercent) || 0) * 100),
      feeMinMinor: Math.max(0, parseMoney(row.feeMinEgp) ?? 0),
      feeTiers: row.feeTiers.trim(),
    }), `تعديل الرصيد الافتتاحي لمحفظة ${row.name}`, {
      kind: 'wallet_opening_edit',
      target: row.id,
      amountMinor: openingMinor,
    });
    if (outcome.status === 'cancelled') return;
    await loadWallets();
    toast(msg, 'ok');
  } catch (err) {
    toast(describeError(err), 'err');
    await loadWallets();
  } finally {
    busy.value = false;
  }
}

async function moveWalletRow(
  row: EditableWalletRow,
  dir: -1 | 1
): Promise<void> {
  const list = walletRows.value;
  const at = list.findIndex((v) => v.row.id === row.id);
  if (at < 0) return;
  const a = row;
  const b = list[at + dir]?.row;
  if (!b || busy.value) return;
  const tmpSort = a.sort;
  a.sort = b.sort;
  b.sort = tmpSort === b.sort ? b.sort + dir : tmpSort;
  busy.value = true;
  try {
    await updateWallet({
      walletId: a.id,
      name: a.name,
      number: a.number,
      color: a.color,
      openingBalanceMinor: a.originalOpeningMinor,
      minAlertMinor: Math.max(0, parseMoney(a.minAlertEgp) ?? 0),
      maxLimitMinor: Math.max(0, parseMoney(a.maxLimitEgp) ?? 0),
      dailyLimitMinor: Math.max(0, parseMoney(a.dailyLimitEgp) ?? 0),
      monthlyLimitMinor: Math.max(0, parseMoney(a.monthlyLimitEgp) ?? 0),
      payMethod: a.payMethod === '' ? null : a.payMethod,
      company: a.company.trim() || null,
      sort: a.sort,
      hidden: a.hidden,
      feeMode: a.feeMode,
      feeFixedMinor: Math.max(0, parseMoney(a.feeFixedEgp) ?? 0),
      feePercentBp: Math.round(Math.max(0, Number(a.feePercent) || 0) * 100),
      feeMinMinor: Math.max(0, parseMoney(a.feeMinEgp) ?? 0),
      feeTiers: a.feeTiers.trim(),
    });
    await updateWallet({
      walletId: b.id,
      name: b.name,
      number: b.number,
      color: b.color,
      openingBalanceMinor: b.originalOpeningMinor,
      minAlertMinor: Math.max(0, parseMoney(b.minAlertEgp) ?? 0),
      maxLimitMinor: Math.max(0, parseMoney(b.maxLimitEgp) ?? 0),
      dailyLimitMinor: Math.max(0, parseMoney(b.dailyLimitEgp) ?? 0),
      monthlyLimitMinor: Math.max(0, parseMoney(b.monthlyLimitEgp) ?? 0),
      payMethod: b.payMethod === '' ? null : b.payMethod,
      company: b.company.trim() || null,
      sort: b.sort,
      hidden: b.hidden,
      feeMode: b.feeMode,
      feeFixedMinor: Math.max(0, parseMoney(b.feeFixedEgp) ?? 0),
      feePercentBp: Math.round(Math.max(0, Number(b.feePercent) || 0) * 100),
      feeMinMinor: Math.max(0, parseMoney(b.feeMinEgp) ?? 0),
      feeTiers: b.feeTiers.trim(),
    });
    await loadWallets();
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

async function removeWalletRow(row: EditableWalletRow): Promise<void> {
  if (busy.value) return;
  if (!window.confirm(`حذف محفظة «${row.name}» نهائيًا؟`)) return;
  busy.value = true;
  try {
    await deleteWallet(row.id);
    await loadWallets();
    toast(`اتشالت المحفظة «${row.name}»`, 'info');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

/**
 * Rows in display order. Numbers of one company sit together under that company's name; every
 * wallet without a company is its own group, which is how a shop that never used the field
 * keeps the list it already has (`ADR-040`). A group header is only drawn when a company
 * actually holds more than one number, so one number under a company stays a plain row.
 */
interface WalletRowView {
  row: EditableWalletRow;
  groupHeader: string | null;
  groupCount: number;
  groupBalanceMinor: number;
}

const walletRows = computed<WalletRowView[]>(() => {
  const byKey = new Map<string, EditableWalletRow[]>();
  for (const r of rows.value) {
    const key = r.company.trim() || r.name.trim();
    const list = byKey.get(key);
    if (list) list.push(r);
    else byKey.set(key, [r]);
  }
  const heads: [string, EditableWalletRow[]][] = [];
  for (const entry of byKey.entries()) {
    if (entry[1][0]) heads.push(entry);
  }
  heads.sort((x, y) => (x[1][0]?.sort ?? 0) - (y[1][0]?.sort ?? 0));

  const out: WalletRowView[] = [];
  for (const [name, list] of heads) {
    // More than one number under the same label is the whole rule: the label a group is
    // filed under is the company if it has one, its own name otherwise.
    const grouped = list.length > 1;
    const balance = list.reduce((acc, r) => acc + r.balanceMinor, 0);
    list.forEach((row, i) => {
      out.push({
        row,
        groupHeader: grouped && i === 0 ? name : null,
        groupCount: grouped ? list.length : 0,
        groupBalanceMinor: balance,
      });
    });
  }
  return out;
});

/** Company labels already in use, to type a new number under one of them without retyping it. */
const knownCompanies = computed<string[]>(() => {
  const seen: string[] = [];
  for (const r of rows.value) {
    const c = r.company.trim();
    if (c && !seen.includes(c)) seen.push(c);
  }
  return seen;
});

/** Whether some payment method is received by more than one number (`ADR-040`). */
const sharedPayMethod = computed<boolean>(() => {
  const seen = new Set<string>();
  return rows.value.some((r) => {
    if (!r.payMethod) return false;
    if (seen.has(r.payMethod)) return true;
    seen.add(r.payMethod);
    return false;
  });
});

function pickWalletPreset(preset: {
  name: string;
  color: string;
  company?: string;
}): void {
  newWalName.value = preset.name;
  newWalColor.value = preset.color;
  newWalCompany.value = preset.company ?? '';
}

async function submitNewWallet(): Promise<void> {
  if (busy.value) return;
  const name = newWalName.value.trim();
  if (!name) {
    toast('اكتب اسم المحفظة', 'err');
    return;
  }
  busy.value = true;
  try {
    await createWallet(
      name,
      newWalColor.value,
      newWalNumber.value.trim() || null,
      newWalCompany.value.trim() || null
    );
    newWalName.value = '';
    newWalNumber.value = '';
    newWalCompany.value = '';
    await loadWallets();
    toast(`اتضافت محفظة «${name}»`, 'ok');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    busy.value = false;
  }
}

async function selectFeeMode(mode: ServiceFeeMode): Promise<void> {
  try {
    await setAppearance({ serviceFeeMode: mode });
    toast(
      mode === 'manual'
        ? 'العمولة هتتكتب في كل عملية'
        : 'العمولة هتتحسب تلقائي وتقدر تعدّلها',
      'ok'
    );
  } catch (err) {
    toast(describeError(err), 'err');
  }
}

async function saveAutoFeeSettings(): Promise<void> {
  const pct = Math.max(0, Math.min(20, parseInt(feePctInput.value, 10) || 0));
  const minEgp = Math.max(0, Math.min(1000, parseInt(feeMinInput.value, 10) || 0));
  const billEgp = Math.max(0, Math.min(1000, parseInt(billFeeInput.value, 10) || 0));
  feePctInput.value = String(pct);
  feeMinInput.value = String(minEgp);
  billFeeInput.value = String(billEgp);
  try {
    await setAppearance({
      serviceFeePct: String(pct),
      serviceFeeMin: String(minEgp),
      billFee: String(billEgp),
    });
    toast('اتحفظت إعدادات عمولات الخدمات', 'ok');
  } catch (err) {
    toast(describeError(err), 'err');
  }
}
</script>

<template>
  <!-- Card 1: Shop Wallets -->
  <section class="card" data-card="shop-wallets">
    <div class="between" style="margin-bottom: 4px">
      <h3>محافظ المحل</h3>
      <span class="muted" style="font-size: 0.82rem">
        {{ num(visibleCount) }} شغّالة · الإجمالي
        <b class="num">{{ money(totalBalanceMinor) }}</b>
      </span>
    </div>
    <p class="sub" style="margin-bottom: 12px">
      ضيف وعدّل أرقام المحافظ بتاعتك وحدودها وألوانها، أو اخفي اللي مش شغّال دلوقتي.
    </p>

    <div
      v-if="sharedPayMethod"
      class="note"
      style="margin: 0 0 10px"
      data-wal-shared-note
    >
      <Icon name="info" />
      <span>
        فيه أكتر من رقم بيستقبل نفس الطريقة. لحد ما الكاشير يختار رقم وقت الدفع، بيع الطريقة
        بيتسجل لأول رقم في الترتيب.
      </span>
    </div>

    <div class="wm-wallets">
      <!-- `display: contents` keeps the group header and its rows as siblings of the
           list itself, so grouping costs the grid nothing (`ADR-040`). -->
      <div
        v-for="(view, idx) in walletRows"
        :key="view.row.id"
        style="display: contents"
      >
      <div
        v-if="view.groupHeader"
        class="wm-wal-grp"
        :data-wal-group="view.groupHeader"
      >
        <b>{{ view.groupHeader }}</b>
        <small class="muted">
          {{ num(view.groupCount) }} أرقام · الإجمالي
          <b class="num">{{ money(view.groupBalanceMinor) }}</b>
        </small>
      </div>
      <div
        class="wm-wal"
        :class="{ off: view.row.hidden }"
        :data-wal-settings-row="view.row.id"
      >
        <div class="wm-wal-top">
          <input
            v-model="view.row.color"
            type="color"
            class="clr"
            title="لون المحفظة"
            :aria-label="`لون ${view.row.name}`"
          />
          <input
            v-model="view.row.name"
            class="wm-wal-name"
            :aria-label="`اسم ${view.row.name}`"
            :data-wal-set-name="view.row.id"
          />
          <span class="wm-wal-bal num">
            الرصيد دلوقتي: <b>{{ money(view.row.balanceMinor) }}</b>
          </span>
          <button
            type="button"
            class="btn sm primary"
            :disabled="busy"
            :data-wal-set-save="view.row.id"
            @click="saveWalletRow(view.row)"
          >
            حفظ
          </button>
          <button
            type="button"
            class="icon-btn sm"
            title="طلّع لفوق"
            :disabled="idx === 0 || busy"
            @click="moveWalletRow(view.row, -1)"
          >
            <Icon name="arrow-up" />
          </button>
          <button
            type="button"
            class="icon-btn sm"
            title="نزّل لتحت"
            :disabled="idx === walletRows.length - 1 || busy"
            @click="moveWalletRow(view.row, 1)"
          >
            <Icon name="arrow-down" />
          </button>
          <label
            class="switch"
            :title="view.row.hidden ? 'مخفية' : 'ظاهرة'"
          >
            <input
              type="checkbox"
              :checked="!view.row.hidden"
              :data-wal-set-visible="view.row.id"
              @change="
                view.row.hidden = !($event.target as HTMLInputElement).checked
              "
            />
            <span />
          </label>
          <button
            v-if="view.row.isCustom"
            type="button"
            class="icon-btn sm"
            title="حذف المحفظة"
            :data-wal-set-del="view.row.id"
            @click="removeWalletRow(view.row)"
          >
            <Icon name="trash-2" />
          </button>
        </div>

        <details class="wm-wal-details">
          <summary>باقي التفاصيل</summary>
        <div class="wm-wal-grid">
          <div class="field">
            <label class="lbl">رقم محفظة المحل</label>
            <input
              v-model="view.row.number"
              class="in mono"
              dir="ltr"
              placeholder="0100... أو user@instapay"
              :data-wal-set-number="view.row.id"
              />
          </div>
          <div class="field">
            <label class="lbl">الشركة (لتجميع الأرقام)</label>
            <input
              v-model="view.row.company"
              class="in"
              list="wal-companies"
              placeholder="مثلاً: فودافون كاش"
              :data-wal-set-company="view.row.id"
              />
          </div>
          <div class="field">
            <label class="lbl">الرصيد الافتتاحي ({{ moneyUnitWord() }})</label>
            <input
              v-model="view.row.openingEgp"
              class="in mono"
              dir="ltr"
              inputmode="numeric"
              :data-wal-set-open="view.row.id"
              />
          </div>
          <div class="field">
            <label class="lbl">نبّهني لما تقل عن</label>
            <input
              v-model="view.row.minAlertEgp"
              class="in mono"
              dir="ltr"
              inputmode="numeric"
              placeholder="0 = من غير تنبيه"
              :data-wal-set-min="view.row.id"
              />
          </div>
          <div class="field">
            <label class="lbl">أقصى رصيد للمحفظة</label>
            <input
              v-model="view.row.maxLimitEgp"
              class="in mono"
              dir="ltr"
              inputmode="numeric"
              placeholder="0 = من غير سقف"
              :data-wal-set-max="view.row.id"
              />
          </div>
          <div class="field">
            <label class="lbl">الحد اليومي للتحويلات</label>
            <input
              v-model="view.row.dailyLimitEgp"
              class="in mono"
              dir="ltr"
              inputmode="numeric"
              placeholder="0 = من غير حد"
              :data-wal-set-daily="view.row.id"
              />
          </div>
          <div class="field">
            <label class="lbl">الحد الشهري للتحويلات</label>
            <input
              v-model="view.row.monthlyLimitEgp"
              class="in mono"
              dir="ltr"
              inputmode="numeric"
              placeholder="0 = من غير حد شهري"
              :data-wal-set-monthly="view.row.id"
              />
          </div>
          <div class="field">
            <label class="lbl">فلوس البيع بتنزل فيها؟</label>
            <select
              v-model="view.row.payMethod"
              class="in"
              :data-wal-set-pay="view.row.id"
              >
              <option
                v-for="opt in WALLET_PAY_OPTIONS"
                :key="opt.id"
                :value="opt.id"
              >
                {{ opt.name }}
              </option>
            </select>
          </div>
          <div class="field">
            <label class="lbl">عمولة المحفظة دي</label>
            <select v-model="view.row.feeMode" class="in" :data-wal-fee-mode="view.row.id">
              <option value="global">الافتراضي العام</option>
              <option value="fixed">مبلغ ثابت</option>
              <option value="percent">نسبة بحد أدنى</option>
              <option value="tiers">شرائح خاصة</option>
            </select>
          </div>
          <div v-if="view.row.feeMode === 'fixed'" class="field">
            <label class="lbl">العمولة الثابتة ({{ moneyUnitWord() }})</label>
            <input v-model="view.row.feeFixedEgp" class="in mono" dir="ltr" inputmode="numeric" />
          </div>
          <div v-if="view.row.feeMode === 'percent'" class="field">
            <label class="lbl">النسبة ٪</label>
            <input v-model="view.row.feePercent" class="in mono" dir="ltr" inputmode="decimal" />
          </div>
          <div v-if="view.row.feeMode === 'percent'" class="field">
            <label class="lbl">أقل عمولة ({{ moneyUnitWord() }})</label>
            <input v-model="view.row.feeMinEgp" class="in mono" dir="ltr" inputmode="numeric" />
          </div>
          <div v-if="view.row.feeMode === 'tiers'" class="field">
            <label class="lbl">شرائح: لحد:نسبة:أقل، مثال 500:1:5,*:2:10</label>
            <input v-model="view.row.feeTiers" class="in mono" dir="ltr" />
          </div>
          <div
            v-if="(parseMoney(view.row.openingEgp) ?? 0) !== view.row.originalOpeningMinor"
            class="field"
          >
            <label class="lbl">سبب تغيير الرصيد الافتتاحي (لازم)</label>
            <input
              v-model="view.row.openingReason"
              class="in"
              placeholder="مثلاً: تصحيح رصيد البداية"
              :data-wal-set-open-reason="view.row.id"
            />
          </div>
        </div>
        </details>
      </div>
      </div>
    </div>

    <div
      style="
        margin-top: 14px;
        padding-top: 14px;
        border-top: 1px solid var(--border);
      "
    >
      <b style="display: block; margin-bottom: 8px">ضيف محفظة تانية</b>
      <div class="chips" style="margin-bottom: 10px">
        <button
          v-for="preset in WALLET_PRESETS"
          :key="preset.name"
          type="button"
          class="chip"
          :data-wal-preset="preset.name"
          @click="pickWalletPreset(preset)"
        >
          <span
            class="wl-dot"
            :style="{ background: preset.color }"
          ></span>
          <span>{{ preset.name }}</span>
        </button>
      </div>
      <div class="cat-add">
        <div class="field">
          <label class="lbl" for="wal-new-name">اسم المحفظة</label>
          <input
            id="wal-new-name"
            v-model="newWalName"
            class="in"
            placeholder="مثلاً: فودافون كاش ٢"
            data-wal-new-name
          />
        </div>
        <div class="field">
          <label class="lbl" for="wal-new-num">الرقم (اختياري)</label>
          <input
            id="wal-new-num"
            v-model="newWalNumber"
            class="in mono"
            dir="ltr"
            placeholder="0100..."
            data-wal-new-number
          />
        </div>
        <div class="field">
          <label class="lbl" for="wal-new-company">الشركة (اختياري)</label>
          <input
            id="wal-new-company"
            v-model="newWalCompany"
            class="in"
            list="wal-companies"
            placeholder="مثلاً: فودافون كاش"
            data-wal-new-company
          />
          <datalist id="wal-companies">
            <option
              v-for="c in knownCompanies"
              :key="c"
              :value="c"
            />
          </datalist>
        </div>
        <div class="row" style="gap: 8px; align-items: end">
          <input
            v-model="newWalColor"
            type="color"
            class="clr"
            title="لون المحفظة"
            aria-label="لون المحفظة الجديدة"
          />
          <button
            type="button"
            class="btn primary"
            :disabled="busy"
            data-wal-add-submit
            @click="submitNewWallet"
          >
            <Icon name="plus" />
            <span>ضيف محفظة</span>
          </button>
        </div>
      </div>
    </div>
  </section>

  <!-- Card 2: Service Commissions -->
  <section class="card" data-card="service-fees">
    <h3>عمولات الخدمات</h3>
    <div class="s-row">
      <div class="t">
        <b>طريقة كتابة العمولة</b>
        <small>في التحويل والسحب ودفع الفواتير من «خدمات سريعة»</small>
      </div>
      <div class="seg" role="group" aria-label="طريقة كتابة العمولة">
        <button
          type="button"
          :class="{ on: appearance.serviceFeeMode === 'manual' }"
          data-fee-mode="manual"
          @click="selectFeeMode('manual')"
        >
          تتكتب في كل عملية
        </button>
        <button
          type="button"
          :class="{ on: appearance.serviceFeeMode === 'auto' }"
          data-fee-mode="auto"
          @click="selectFeeMode('auto')"
        >
          محسوبة تلقائي
        </button>
      </div>
    </div>

    <div v-if="appearance.serviceFeeMode === 'manual'" class="note">
      <Icon name="info" />
      <span>
        الخانة بتاعت العمولة هتفضل فاضية في كل عملية تكتبها بإيدك حسب الاتفاق مع العميل (ولو مفيش عمولة اكتب 0).
      </span>
    </div>

    <div v-else class="g3" style="margin-top: 10px">
      <div class="field">
        <label class="lbl" for="set-feePct">عمولة التحويل والسحب %</label>
        <input
          id="set-feePct"
          v-model="feePctInput"
          class="in mono"
          dir="ltr"
          inputmode="numeric"
          data-set-fee-pct
        />
      </div>
      <div class="field">
        <label class="lbl" for="set-feeMin">أقل عمولة ({{ moneyUnitWord() }})</label>
        <input
          id="set-feeMin"
          v-model="feeMinInput"
          class="in mono"
          dir="ltr"
          inputmode="numeric"
          data-set-fee-min
        />
      </div>
      <div class="field">
        <label class="lbl" for="set-billFee">رسوم دفع الفواتير ({{ moneyUnitWord() }})</label>
        <input
          id="set-billFee"
          v-model="billFeeInput"
          class="in mono"
          dir="ltr"
          inputmode="numeric"
          data-set-bill-fee
        />
      </div>
    </div>
    <div v-if="appearance.serviceFeeMode === 'auto'" style="margin-top: 12px">
      <div class="between" style="margin-bottom: 8px">
        <b>شرائح العمولة حسب المبلغ</b>
        <button type="button" class="btn sm ghost" data-fee-tier-add @click="addTierRow">
          <Icon name="plus" /><span>ضيف شريحة</span>
        </button>
      </div>
      <p v-if="tierRows.length === 0" class="sub" style="margin: 0 0 8px">
        مفيش شرائح، العمولة بالقاعدة الواحدة اللي فوق. ضيف شريحة لو العمولة بتتغير حسب المبلغ.
      </p>
      <div
        v-for="(tier, i) in tierRows"
        :key="i"
        class="g3"
        style="margin-bottom: 8px; align-items: end"
        :data-fee-tier-row="i"
      >
        <div class="field">
          <label class="lbl">لحد مبلغ ({{ moneyUnitWord() }})، أو * لما فوق</label>
          <input v-model="tier.upTo" class="in mono" dir="ltr" inputmode="decimal" placeholder="500 أو *" :data-fee-tier-upto="i" />
        </div>
        <div class="field">
          <label class="lbl">العمولة %</label>
          <input v-model="tier.pct" class="in mono" dir="ltr" inputmode="decimal" :data-fee-tier-pct="i" />
        </div>
        <div class="field">
          <label class="lbl">أقل عمولة ({{ moneyUnitWord() }})</label>
          <div class="row" style="gap: 8px">
            <input v-model="tier.min" class="in mono" dir="ltr" inputmode="decimal" :data-fee-tier-min="i" />
            <button type="button" class="icon-btn sm" title="شيل الشريحة" :data-fee-tier-del="i" @click="removeTierRow(i)">
              <Icon name="trash-2" />
            </button>
          </div>
        </div>
      </div>
      <div v-if="tierError" class="note danger" style="margin-top: 10px" data-fee-tiers-error>
        <Icon name="triangle-alert" />
        <span>{{ tierError }} — الشرائح ما اتحفظتش.</span>
      </div>
      <div class="row" style="gap: 8px; margin-top: 10px">
        <button type="button" class="btn primary" data-fee-settings-save @click="saveAutoFeeSettings">
          حفظ العمولة
        </button>
        <button type="button" class="btn" data-fee-tiers-save @click="saveFeeTiers">
          حفظ الشرائح
        </button>
      </div>
    </div>
  </section>
</template>
