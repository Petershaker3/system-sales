<script setup lang="ts">
// «إضافة صيانة / سوفت وير» من شاشة البيع — نفس خانات وترتيب استلام
// شاشة الصيانة (سعر متفق عليه وعربون وباقي فوق، شركة وموديل بسجل، عيب،
// ملحقات وحالة، قطعة متوقعة ومورد من لستة، «أخرى» مطوية، إيصال واتساب).
import { computed, nextTick, onMounted, ref } from 'vue';
import { describeError } from '../../api/errors';
import { addRepairFaultPreset, createRepair, repairsOverview, type RepairPayMethod, type RepairServiceKind, type RepairTicket } from '../../api/repairs';
import { listBrands, createBrand, type BrandEntry } from '../../api/brands';
import { listSuppliers, createSupplier, type Supplier } from '../../api/inventory';
import { buildRepairWhatsAppMessage, HARDWARE_QUICK_ISSUES, REPAIR_ACCESSORIES, REPAIR_PAY_METHODS, REPAIR_WARRANTY_OPTIONS, SOFTWARE_QUICK_ISSUES } from '../repairs/repairs';
import { fmtDate, money, moneyUnitWord, parseMoney } from '../../ui/format';
import { appearance } from '../../ui/appearance';
import { copyWhatsAppMessage, openWhatsAppChat } from '../../ui/whatsapp';
import Icon from '../../ui/Icon.vue';
import Modal from '../../ui/Modal.vue';
import { toast } from '../../ui/toast';
import WalletNumberChips from './WalletNumberChips.vue';
import CustomerPhoneField from '../../components/CustomerPhoneField.vue';

const emit = defineEmits<{ close: []; created: []; }>();
const kind = ref<RepairServiceKind>('software');
const device = ref(''); const brandId = ref(''); const brands = ref<readonly BrandEntry[]>([]);
const newBrandName = ref(''); const models = ref<readonly string[]>([]);
const issueText = ref(''); const priceText = ref(''); const depositText = ref('0');
const partName = ref(''); const partCostText = ref(''); const supplierId = ref('');
const suppliers = ref<readonly Supplier[]>([]); const newSupplierName = ref('');
const accessories = ref<string[]>([]); const accessoriesOther = ref(''); const condition = ref('');
const paidNow = ref(true); const freeConfirm = ref(false);
const payMethod = ref<RepairPayMethod>('cash'); const payWalletId = ref<string | null>(null);
const customerName = ref(''); const customerPhone = ref('');
const otherOpen = ref(false); const due = ref<'today'|'tomorrow'|'custom'>('today'); const customDue = ref('');
const lock = ref(''); const imei = ref('');
const busy = ref(false); const error = ref(''); const deviceInput = ref<HTMLInputElement | null>(null);
const receiptTicket = ref<RepairTicket | null>(null);
const receiptKind = ref<'intake' | 'delivered'>('intake');
const receiptStatus = ref('');
const technician = ref(''); const technicians = ref<readonly string[]>([]);
const warrantyDays = ref(0);
const canSeeCost = ref(false);
const faultPresets = ref<readonly any[]>([]);
const presetDraft = ref('');
const depositOverConfirm = ref(false);
const LAST_TECH_KEY = 'system-sales:last-repair-technician:v1';
try { technician.value = localStorage.getItem(LAST_TECH_KEY) ?? ''; } catch { /* optional */ }
const issues = computed(() => {
  // Single source: DB fault presets; hardcoded only before overview loads.
  const fromDb = faultPresets.value.filter((f) => f.serviceKind === kind.value && !f.hidden).map((f) => f.label);
  return fromDb.length ? fromDb : (kind.value === 'software' ? SOFTWARE_QUICK_ISSUES : HARDWARE_QUICK_ISSUES);
});
function switchKind(next: RepairServiceKind): void {
  if (kind.value === next) return;
  kind.value = next;
  issueText.value = '';
  depositOverConfirm.value = false;
  freeConfirm.value = false;
  if (next === 'software') { paidNow.value = true; warrantyDays.value = 0; }
  else { paidNow.value = false; warrantyDays.value = 14; }
}
async function savePreset(): Promise<void> {
  const label = presetDraft.value.trim();
  if (!label || label.length > 80) { error.value = 'اكتب عطلًا محفوظًا لا يزيد عن 80 حرفًا.'; return; }
  if (issues.value.includes(label)) { error.value = 'العطل موجود بالفعل في القائمة.'; return; }
  try {
    const preset = await addRepairFaultPreset(label, kind.value);
    faultPresets.value = [...faultPresets.value.filter((f) => f.id !== preset.id), preset];
    presetDraft.value = ''; error.value = '';
    if (!isIssueOn(label)) toggleIssue(label);
  } catch (e) { error.value = describeError(e); }
}
const remainingMinor = computed(() => Math.max(0, (parseMoney(priceText.value) ?? 0) - (paidNow.value ? 0 : (parseMoney(depositText.value) ?? 0))));
function toggleIssue(word: string): void {
  const parts = issueText.value.split('+').map(p=>p.trim()).filter(Boolean);
  const at = parts.indexOf(word); if (at>=0) parts.splice(at,1); else parts.push(word);
  issueText.value = parts.join(' + ');
}
function isIssueOn(word: string): boolean { return issueText.value.split('+').map(p=>p.trim()).includes(word); }
const issuePick = ref('');
function pickIssue(): void {
  if (issuePick.value && issuePick.value !== '__new__') issueText.value = issuePick.value;
}
function toggleAcc(acc: string): void { const i=accessories.value.indexOf(acc); if(i>=0) accessories.value.splice(i,1); else accessories.value.push(acc); }
async function loadLists(): Promise<void> {
  try { brands.value = await listBrands(); } catch { /* seller/demo */ }
  try { suppliers.value = await listSuppliers(); } catch { /* seller may not list */ }
  try {
    const ov:any = await repairsOverview();
    models.value = ov.modelSuggestions ?? [...new Set((ov.tickets??[]).map((t:any)=>t.modelName||t.deviceName).filter(Boolean))];
    faultPresets.value = ov.faultPresets ?? [];
    technicians.value = ov.technicianSuggestions ?? [...new Set((ov.tickets??[]).map((t:any)=>t.technicianName).filter(Boolean))];
    canSeeCost.value = ov.hardware?.partsCostMinor !== null && ov.hardware?.partsCostMinor !== undefined
      || ov.software?.partsCostMinor !== null && ov.software?.partsCostMinor !== undefined;
  } catch { /* optional: cost stays hidden */ }
}
async function addBrand(): Promise<void> { const n=newBrandName.value.trim(); if(!n) return; try { const b=await createBrand(n,'both'); await loadLists(); brandId.value=b.id; newBrandName.value=''; } catch(e){ error.value=describeError(e);} }
async function addSupplier(): Promise<void> { const n=newSupplierName.value.trim(); if(!n) return; try { const s=await createSupplier(n); await loadLists(); supplierId.value=s.id; newSupplierName.value=''; } catch(e){ error.value=describeError(e);} }
async function submit(): Promise<void> {
  if (busy.value) return; error.value='';
  if (!device.value.trim()) { error.value='اكتب موديل الجهاز.'; return; }
  if (!issueText.value.trim()) { error.value = kind.value==='software' ? 'اختار عملية السوفت وير.' : 'اختار العطل.'; return; }
  const priceMinor = parseMoney(priceText.value) ?? 0;
  const depositMinor = paidNow.value ? 0 : (parseMoney(depositText.value) ?? 0);
  const partCostMinor = parseMoney(partCostText.value) ?? 0;
  if (priceMinor<0||depositMinor<0||partCostMinor<0) { error.value='تأكد إن الأسعار أرقام صحيحة.'; return; }
  if (paidNow.value && priceMinor===0 && !freeConfirm.value) { error.value='السعر صفر والتذكرة هتتقفل متسلّمة — أكّد إنها خدمة مجانية أو اكتب السعر.'; return; }
  if (!paidNow.value && depositMinor > priceMinor && !depositOverConfirm.value) { error.value='العربون أكبر من سعر البيع — أكّد لو ده مقصود.'; return; }
  const brand = brands.value.find(b=>b.id===brandId.value);
  const model = device.value.trim();
  const deviceName = brand && !model.toLowerCase().startsWith(brand.name.toLowerCase()) ? `${brand.name} ${model}` : model;
  const supplier = suppliers.value.find(s=>s.id===supplierId.value);
  const dueAt = due.value==='custom' && customDue.value ? new Date(`${customDue.value}T20:00:00`).getTime() : Date.now() + (due.value==='tomorrow'?86400000:0);
  busy.value=true;
  try {
    const created = await createRepair({
      serviceKind: kind.value, customerName: customerName.value.trim(), customerPhone: customerPhone.value.trim(),
      deviceName, brandId: brandId.value && brandId.value !== '__new__' ? brandId.value : null, modelName: model,
      issue: issueText.value.trim(),
      accessories: [...accessories.value, accessoriesOther.value.trim()].filter(Boolean).join(' + ') || null,
      deviceCondition: condition.value.trim() || null,
      dueLabel: due.value==='custom' ? customDue.value : due.value==='tomorrow' ? 'بكره' : 'النهارده', dueAt,
      imei: imei.value.trim() || null, deviceLock: lock.value.trim() || null,
      estimatedPriceMinor: priceMinor,
      // Software: «تكلفة كريدت/شير» + «المصدر/السيرفر», no expected part
      // line. Seller cost is never sent (null/0; backend also ignores it).
      partsCostMinor: kind.value==='software' || paidNow.value ? (canSeeCost.value ? partCostMinor : null) : null,
      partName: kind.value==='software' || paidNow.value ? (partName.value.trim() || null) : null,
      partSupplier: kind.value==='hardware' && paidNow.value ? (supplier?.name ?? null) : null,
      expectedPart: kind.value==='hardware' && !paidNow.value && partName.value.trim() ? { partName: partName.value.trim(), priceMinor: canSeeCost.value ? partCostMinor : 0, supplierId: supplierId.value && supplierId.value !== '__new__' ? supplierId.value : null, supplierName: supplier?.name ?? null } : null,
      depositMinor, payMethod: payMethod.value, payWalletId: payWalletId.value,
      technicianName: technician.value.trim() || null,
      warrantyDays: warrantyDays.value, deliverNow: paidNow.value,
    });
    emit('created');
    if (technician.value.trim()) { try { localStorage.setItem(LAST_TECH_KEY, technician.value.trim()); } catch { /* optional */ } }
    receiptKind.value = paidNow.value ? 'delivered' : 'intake';
    receiptTicket.value = created;
    if (paidNow.value) toast(`تذكرة ${created.ticketNo} اتسجّلت واتحصّل ${priceMinor/100} ج`,'ok',4000);
  } catch(e){ error.value=describeError(e); } finally { busy.value=false; }
}
function printReceipt(): void { window.print(); }
async function sendReceipt(): Promise<void> {
  if (!receiptTicket.value) return;
  const outcome = await openWhatsAppChat({
    phone: receiptTicket.value.customerPhone,
    message: buildRepairWhatsAppMessage(receiptTicket.value, appearance.shopName || 'المحل', receiptKind.value),
    kind: receiptKind.value === 'delivered' ? 'repair_delivered' : 'repair_intake',
    reference: receiptTicket.value.ticketNo,
  });
  receiptStatus.value = outcome.note;
  error.value = outcome.ok ? '' : outcome.note;
  toast(outcome.note, outcome.ok ? 'ok' : 'err', outcome.ok ? 3500 : 6000);
}
async function copyReceiptMessage(): Promise<void> {
  if (!receiptTicket.value) return;
  const copied = await copyWhatsAppMessage(
    buildRepairWhatsAppMessage(receiptTicket.value, appearance.shopName || 'المحل', receiptKind.value)
  );
  receiptStatus.value = copied
    ? 'رسالة الإيصال اتنسخت، الصقها في واتساب وابعت.'
    : 'الرسالة ما اتنسختش — انسخها يدويًا من الشاشة.';
  toast(receiptStatus.value, copied ? 'ok' : 'err', 5000);
}
onMounted(loadLists);
nextTick(()=>deviceInput.value?.focus());
</script>

<template>
  <Modal title="إضافة صيانة / سوفت وير" sub="من غير ما تسيب شاشة البيع" size="wide" @close="emit('close')">
    <div v-if="receiptTicket" data-quick-repair-receipt>
      <p>{{ receiptKind === 'delivered' ? `التذكرة ${receiptTicket.ticketNo} اتسلّمت واتحصّلت. ابعت إيصال التسليم واتساب، الرسالة جاهزة وانت اللي تدوس إرسال.` : `التذكرة ${receiptTicket.ticketNo} اتحفظت. ابعت إيصال الاستلام واتساب، الرسالة جاهزة وانت اللي تدوس إرسال.` }}</p>
      <p v-if="!receiptTicket.customerPhone" class="sub muted">مفيش رقم عميل، فواتساب مش متاح. الطباعة موجودة لو عندك مكنة.</p>
      <p v-if="receiptStatus" role="status" data-quick-repair-wa-status>{{ receiptStatus }}</p>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
    </div>
    <form v-else id="quick-repair-form" class="qr repair-form" data-quick-repair @submit.prevent="submit">
      <div class="seg" role="group" aria-label="نوع الخدمة">
        <button type="button" class="seg-b" :class="{on:kind==='software'}" data-quick-repair-kind="software" @click="switchKind('software')"><Icon name="zap" /> سوفت وير</button>
        <button type="button" class="seg-b" :class="{on:kind==='hardware'}" data-quick-repair-kind="hardware" @click="switchKind('hardware')"><Icon name="wrench" /> صيانة</button>
      </div>
      <div class="form-grid" :class="{ 'cols-3': !paidNow }" data-quick-repair-basics>
        <label class="field"><span>{{ paidNow ? 'السعر النهائي' : 'سعر البيع المتفق عليه' }} ({{ moneyUnitWord() }})</span><input v-model="priceText" inputmode="decimal" dir="ltr" autocomplete="off" placeholder="0" data-quick-repair-price /></label>
        <label class="field"><span>طريقة الدفع</span><select v-model="payMethod" class="input" data-quick-repair-pay-method><option v-for="m in REPAIR_PAY_METHODS" :key="m.id" :value="m.id">{{ m.label }}</option></select></label>
        <label v-if="!paidNow" class="field"><span>العربون ({{ moneyUnitWord() }})</span><input v-model="depositText" inputmode="decimal" dir="ltr" autocomplete="off" placeholder="0" data-quick-repair-deposit /></label>
        <div v-if="!paidNow" class="field"><span>الباقي على العميل</span><strong class="readout num" data-quick-repair-remaining>{{ money(remainingMinor) }}</strong></div>
      </div>
      <label v-if="!paidNow && (parseMoney(depositText)??0) > (parseMoney(priceText)??0)" class="qr-check"><input v-model="depositOverConfirm" type="checkbox" data-quick-repair-deposit-over /><span>العربون أكبر من السعر، وده مقصود</span></label>
      <WalletNumberChips v-if="paidNow || (parseMoney(depositText)??0)>0" :method="payMethod" v-model="payWalletId" data-quick-repair-pay-wallet />
      <div class="form-grid">
        <CustomerPhoneField v-model:phone="customerPhone" v-model:name="customerName" phone-attr="data-quick-repair-phone" picker-attr="data-quick-repair-customer-picker" @picked="otherOpen = true" />
        <label class="field"><span>الشركة</span><select v-model="brandId" class="input" data-quick-repair-brand><option value="">من غير شركة</option><option v-for="b in brands.filter(x=>!x.hidden)" :key="b.id" :value="b.id">{{ b.name }}</option><option value="__new__">+ ضيف شركة جديدة</option></select><span v-if="brandId==='__new__'" class="row" style="gap:6px;margin-top:6px"><input v-model="newBrandName" class="input" placeholder="اسم الشركة الجديدة" data-quick-repair-new-brand @keydown.enter.prevent="addBrand" /><button type="button" class="btn sm" @click="addBrand">ضيف</button></span></label>
        <label class="field"><span>الموديل *</span><input ref="deviceInput" v-model="device" autocomplete="off" list="quick-repair-models" placeholder="مثال: Galaxy A54" data-quick-repair-device /><datalist id="quick-repair-models"><option v-for="m in models" :key="m" :value="m" /></datalist></label>
        <label class="field"><span>حالة الجهاز</span><input v-model="condition" autocomplete="off" placeholder="خدوش / كسر / شغال..." data-quick-repair-condition /></label>
      </div>
      <div class="form-grid">
        <label class="field"><span>{{ kind==='software' ? 'المشكلة / العملية' : 'المشكلة / العيب' }}</span>
          <select v-model="issuePick" class="input" data-quick-repair-issue-select @change="pickIssue">
            <option value="">اختار من القائمة</option>
            <option v-for="word in issues" :key="word" :value="word">{{ word }}</option>
            <option value="__new__">+ ضيف مشكلة جديدة</option>
          </select>
          <span v-if="issuePick==='__new__'" class="row" style="gap:6px;margin-top:6px">
            <input v-model="presetDraft" class="input" maxlength="80" placeholder="اسم المشكلة الجديدة" data-quick-repair-preset-draft @keydown.enter.prevent="savePreset" />
            <button type="button" class="btn sm" data-quick-repair-save-preset @click="savePreset">ضيف</button>
          </span>
        </label>
        <label class="field"><span>بيان إضافي</span><input v-model="issueText" autocomplete="off" placeholder="أو اكتب العطل بنفسك" data-quick-repair-issue-text /></label>
      </div>
      <div class="field"><span>الملحقات المستلمة</span><div class="chips"><button v-for="acc in REPAIR_ACCESSORIES" :key="acc" type="button" class="chip" :class="{active:accessories.includes(acc)}" @click="toggleAcc(acc)">{{ acc }}</button><button type="button" class="chip" :class="{active:accessories.includes('مفيش')}" @click="toggleAcc('مفيش')">مفيش</button><input v-model="accessoriesOther" class="input" placeholder="أخرى..." /></div></div>
      <div class="form-grid">
        <label class="field"><span>الفني المسؤول</span><input v-model="technician" autocomplete="off" placeholder="اسم الفني" list="quick-repair-techs" data-quick-repair-tech /><datalist id="quick-repair-techs"><option v-for="t in technicians" :key="t" :value="t" /></datalist></label>
        <label class="field"><span>مدة الضمان</span><select v-model="warrantyDays" class="input" data-quick-repair-warranty><option v-for="w in REPAIR_WARRANTY_OPTIONS" :key="w.days" :value="w.days">{{ w.label }}</option></select><span v-if="warrantyDays > 0" class="hint">الضمان ينتهي <bdi class="num">{{ fmtDate(new Date(Date.now() + warrantyDays * 86400000)) }}</bdi></span></label>
      </div>
      <div class="form-grid" :class="{ 'cols-3': kind === 'hardware', 'basics-single': kind === 'software' && !canSeeCost }">
        <label class="field"><span>{{ kind==='software' ? 'المصدر/السيرفر (اختياري)' : paidNow ? 'اسم القطعة (اختياري)' : 'القطعة المتوقعة (اختياري)' }}</span><input v-model="partName" autocomplete="off" :placeholder="kind==='software' ? 'اسم السيرفر أو مصدر الكريدت' : 'مثال: شاشة أصلية'" data-quick-repair-part-name /></label>
        <label v-if="canSeeCost" class="field"><span>{{ kind==='software' ? 'تكلفة كريدت/شير' : 'سعر القطعة' }} ({{ moneyUnitWord() }})</span><input v-model="partCostText" inputmode="decimal" dir="ltr" autocomplete="off" placeholder="0" data-quick-repair-part-cost /><span class="hint">{{ kind==='software' ? 'اللي اتصرف كريدت/شير — بيتحسب من المكسب عند التسليم.' : 'متوقعة بس — مش مصروف غير لما تتأكد إنها اتركبت.' }}</span></label>
        <label v-if="kind==='hardware'" class="field"><span>المورد</span><select v-model="supplierId" class="input" data-quick-repair-supplier><option value="">من غير مورد</option><option v-for="s in suppliers" :key="s.id" :value="s.id">{{ s.name }}</option><option value="__new__">+ ضيف مورد جديد</option></select><span v-if="supplierId==='__new__'" class="row" style="gap:6px;margin-top:6px"><input v-model="newSupplierName" class="input" placeholder="اسم المورد الجديد" data-quick-repair-new-supplier @keydown.enter.prevent="addSupplier" /><button type="button" class="btn sm" @click="addSupplier">ضيف</button></span></label>
      </div>
      <button type="button" class="btn ghost" :aria-expanded="otherOpen" data-quick-repair-other @click="otherOpen=!otherOpen">{{ otherOpen ? 'طي «أخرى»' : 'أخرى: الاسم، موعد التسليم، رمز القفل، IMEI' }}</button>
      <div v-if="otherOpen" class="form-grid">
        <label class="field"><span>اسم العميل (اختياري)</span><input v-model="customerName" autocomplete="off" data-quick-repair-customer /></label>
        <label class="field"><span>موعد التسليم</span><span class="row" style="gap:6px"><select v-model="due" class="input"><option value="today">النهارده</option><option value="tomorrow">بكره</option><option value="custom">اختار تاريخ</option></select><input v-if="due==='custom'" v-model="customDue" type="date" class="input" /></span></label>
        <label class="field"><span>رمز القفل (مخفي)</span><input v-model="lock" type="password" autocomplete="off" data-quick-repair-lock /></label>
        <label class="field"><span>IMEI (اختياري)</span><input v-model="imei" dir="ltr" autocomplete="off" data-quick-repair-imei /></label>
      </div>
      <label v-if="paidNow && !((parseMoney(priceText)??0)>0)" class="qr-check"><input v-model="freeConfirm" type="checkbox" data-quick-repair-free /><span>خدمة مجانية فعلًا (سعر صفر)</span></label>
      <label class="qr-check"><input v-model="paidNow" type="checkbox" data-quick-repair-paid /><span>مدفوع واتسلّم دلوقتي</span></label>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
    </form>
    <template #foot>
      <template v-if="receiptTicket">
        <button type="button" class="btn primary" :disabled="!receiptTicket.customerPhone" data-quick-repair-receipt-wa @click="sendReceipt">إيصال واتساب</button>
        <button type="button" class="btn" data-quick-repair-receipt-copy @click="copyReceiptMessage">انسخ الرسالة</button>
        <button type="button" class="btn" data-quick-repair-receipt-print @click="printReceipt">طباعة</button>
        <button type="button" class="btn ghost" @click="emit('close')">إغلاق</button>
      </template>
      <template v-else>
        <button type="submit" form="quick-repair-form" class="btn primary" :disabled="busy" data-quick-repair-save><Icon name="check" /> سجّل التذكرة</button>
        <button type="button" class="btn ghost" @click="emit('close')">رجوع للفاتورة</button>
      </template>
    </template>
  </Modal>
</template>

<style scoped>
.qr { display: grid; gap: 14px; }
.qr-issues { display: flex; flex-wrap: wrap; gap: 8px; }
.qr-check { display: flex; align-items: center; gap: 8px; cursor: pointer; }
</style>
