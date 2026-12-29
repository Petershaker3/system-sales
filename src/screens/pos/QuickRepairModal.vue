<script setup lang="ts">
// «إضافة صيانة / سوفت وير» من شاشة البيع — نفس خانات وترتيب استلام
// شاشة الصيانة (سعر متفق عليه وعربون وباقي فوق، شركة وموديل بسجل، عيب،
// ملحقات وحالة، قطعة متوقعة ومورد من لستة، «أخرى» مطوية، إيصال واتساب).
import { computed, nextTick, onMounted, ref } from 'vue';
import { describeError } from '../../api/errors';
import { createRepair, repairsOverview, type RepairPayMethod, type RepairServiceKind, type RepairTicket } from '../../api/repairs';
import { listBrands, createBrand, type BrandEntry } from '../../api/brands';
import { listSuppliers, createSupplier, type Supplier } from '../../api/inventory';
import { buildRepairWhatsAppUrl, HARDWARE_QUICK_ISSUES, REPAIR_ACCESSORIES, REPAIR_PAY_METHODS, SOFTWARE_QUICK_ISSUES } from '../repairs/repairs';
import { money, moneyUnitWord, parseMoney } from '../../ui/format';
import { appearance } from '../../ui/appearance';
import { openChatUrl } from '../../ui/external';
import Icon from '../../ui/Icon.vue';
import Modal from '../../ui/Modal.vue';
import { toast } from '../../ui/toast';
import WalletNumberChips from './WalletNumberChips.vue';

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
const issues = computed(() => kind.value === 'software' ? SOFTWARE_QUICK_ISSUES : HARDWARE_QUICK_ISSUES);
const remainingMinor = computed(() => Math.max(0, (parseMoney(priceText.value) ?? 0) - (paidNow.value ? 0 : (parseMoney(depositText.value) ?? 0))));
function toggleIssue(word: string): void {
  const parts = issueText.value.split('+').map(p=>p.trim()).filter(Boolean);
  const at = parts.indexOf(word); if (at>=0) parts.splice(at,1); else parts.push(word);
  issueText.value = parts.join(' + ');
}
function isIssueOn(word: string): boolean { return issueText.value.split('+').map(p=>p.trim()).includes(word); }
function toggleAcc(acc: string): void { const i=accessories.value.indexOf(acc); if(i>=0) accessories.value.splice(i,1); else accessories.value.push(acc); }
async function loadLists(): Promise<void> {
  try { brands.value = await listBrands(); } catch { /* seller/demo */ }
  try { suppliers.value = await listSuppliers(); } catch { /* seller may not list */ }
  try { const ov:any = await repairsOverview(); models.value = ov.modelSuggestions ?? [...new Set((ov.tickets??[]).map((t:any)=>t.modelName||t.deviceName).filter(Boolean))]; } catch { /* optional */ }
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
  const brand = brands.value.find(b=>b.id===brandId.value);
  const model = device.value.trim();
  const deviceName = brand && !model.toLowerCase().startsWith(brand.name.toLowerCase()) ? `${brand.name} ${model}` : model;
  const supplier = suppliers.value.find(s=>s.id===supplierId.value);
  const dueAt = due.value==='custom' && customDue.value ? new Date(`${customDue.value}T20:00:00`).getTime() : Date.now() + (due.value==='tomorrow'?86400000:0);
  busy.value=true;
  try {
    const created = await createRepair({
      serviceKind: kind.value, customerName: customerName.value.trim(), customerPhone: customerPhone.value.trim(),
      deviceName, brandId: brandId.value || null, modelName: model,
      issue: issueText.value.trim(),
      accessories: [...accessories.value, accessoriesOther.value.trim()].filter(Boolean).join(' + ') || null,
      deviceCondition: condition.value.trim() || null,
      dueLabel: due.value==='custom' ? customDue.value : due.value==='tomorrow' ? 'بكره' : 'النهارده', dueAt,
      imei: imei.value.trim() || null, deviceLock: lock.value.trim() || null,
      estimatedPriceMinor: priceMinor,
      partsCostMinor: paidNow.value ? partCostMinor : null,
      partName: paidNow.value ? (partName.value.trim() || null) : null,
      partSupplier: paidNow.value ? (supplier?.name ?? null) : null,
      expectedPart: !paidNow.value && partName.value.trim() ? { partName: partName.value.trim(), priceMinor: partCostMinor, supplierId: supplierId.value || null, supplierName: supplier?.name ?? null } : null,
      depositMinor, payMethod: payMethod.value, payWalletId: payWalletId.value,
      warrantyDays: kind.value==='software' ? 0 : 14, deliverNow: paidNow.value,
    });
    emit('created');
    if (paidNow.value) { toast(`تذكرة ${created.ticketNo} اتسجّلت واتحصّل ${priceMinor/100} ج`,'ok',4000); emit('close'); }
    else receiptTicket.value = created;
  } catch(e){ error.value=describeError(e); } finally { busy.value=false; }
}
function sendReceipt(): void {
  if (!receiptTicket.value) return;
  const url = buildRepairWhatsAppUrl(receiptTicket.value, appearance.shopName || 'المحل', 'intake');
  if (!url) { error.value='رقم تليفون العميل غير صالح لإرسال واتساب.'; return; }
  openChatUrl(url);
}
onMounted(loadLists);
nextTick(()=>deviceInput.value?.focus());
</script>

<template>
  <Modal title="إضافة صيانة / سوفت وير" sub="من غير ما تسيب شاشة البيع" size="wide" @close="emit('close')">
    <div v-if="receiptTicket" data-quick-repair-receipt>
      <p>التذكرة {{ receiptTicket.ticketNo }} اتحفظت. ابعت إيصال الاستلام واتساب، الرسالة جاهزة وانت اللي تدوس إرسال.</p>
      <p v-if="!receiptTicket.customerPhone" class="sub muted">مفيش رقم عميل، فواتساب مش متاح.</p>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
    </div>
    <form v-else id="quick-repair-form" class="qr" data-quick-repair @submit.prevent="submit">
      <div class="seg" role="group" aria-label="نوع الخدمة">
        <button type="button" class="seg-b" :class="{on:kind==='software'}" data-quick-repair-kind="software" @click="kind='software'; paidNow=true"><Icon name="wrench" /> سوفت وير</button>
        <button type="button" class="seg-b" :class="{on:kind==='hardware'}" data-quick-repair-kind="hardware" @click="kind='hardware'; paidNow=false"><Icon name="smartphone" /> صيانة</button>
      </div>
      <div class="form-grid cols-3" data-quick-repair-basics>
        <label class="field"><span>{{ paidNow ? 'السعر النهائي' : 'سعر البيع المتفق عليه' }} ({{ moneyUnitWord() }})</span><input v-model="priceText" inputmode="decimal" autocomplete="off" placeholder="0" data-quick-repair-price /></label>
        <label v-if="!paidNow" class="field"><span>العربون ({{ moneyUnitWord() }})</span><input v-model="depositText" inputmode="decimal" autocomplete="off" placeholder="0" data-quick-repair-deposit /></label>
        <div v-if="!paidNow" class="field"><span>الباقي على العميل</span><strong class="num" data-quick-repair-remaining>{{ money(remainingMinor) }}</strong></div>
      </div>
      <div v-if="paidNow || (parseMoney(depositText)??0)>0" class="stack" style="gap:8px">
        <div class="seg" role="group" aria-label="طريقة الدفع">
          <button v-for="m in REPAIR_PAY_METHODS" :key="m.id" type="button" class="seg-b" :class="{on:payMethod===m.id}" :data-quick-repair-pay="m.id" @click="payMethod=m.id">{{ m.label }}</button>
        </div>
        <WalletNumberChips :method="payMethod" v-model="payWalletId" data-quick-repair-pay-wallet />
      </div>
      <div class="form-grid">
        <label class="field"><span>رقم العميل</span><input v-model="customerPhone" inputmode="tel" dir="ltr" autocomplete="off" placeholder="010xxxxxxxx" data-quick-repair-phone /></label>
        <label class="field"><span>الشركة</span><span class="row" style="gap:6px"><select v-model="brandId" class="input" data-quick-repair-brand><option value="">من غير شركة</option><option v-for="b in brands.filter(x=>!x.hidden)" :key="b.id" :value="b.id">{{ b.name }}</option></select><input v-model="newBrandName" class="input" placeholder="+ شركة" @keydown.enter.prevent="addBrand" /><button type="button" class="btn sm" @click="addBrand">ضيف</button></span></label>
        <label class="field"><span>الموديل *</span><input ref="deviceInput" v-model="device" autocomplete="off" list="quick-repair-models" placeholder="مثال: Galaxy A54" data-quick-repair-device /><datalist id="quick-repair-models"><option v-for="m in models" :key="m" :value="m" /></datalist></label>
        <label class="field"><span>حالة الجهاز</span><input v-model="condition" autocomplete="off" placeholder="خدوش / كسر / شغال..." data-quick-repair-condition /></label>
      </div>
      <div class="qr-issues">
        <button v-for="word in issues" :key="word" type="button" class="btn sm" :class="{primary:isIssueOn(word)}" :data-quick-repair-issue="word" @click="toggleIssue(word)">{{ word }}</button>
      </div>
      <label class="field"><span>العيب / بيان إضافي</span><input v-model="issueText" autocomplete="off" placeholder="أو اكتب العطل بنفسك" data-quick-repair-issue-text /></label>
      <div class="field"><span>الملحقات المستلمة</span><div class="chips"><button v-for="acc in REPAIR_ACCESSORIES" :key="acc" type="button" class="chip" :class="{active:accessories.includes(acc)}" @click="toggleAcc(acc)">{{ acc }}</button><button type="button" class="chip" :class="{active:accessories.includes('مفيش')}" @click="toggleAcc('مفيش')">مفيش</button><input v-model="accessoriesOther" class="input" placeholder="أخرى..." /></div></div>
      <div class="form-grid cols-3">
        <label class="field"><span>{{ paidNow ? 'اسم القطعة (اختياري)' : 'القطعة المتوقعة (اختياري)' }}</span><input v-model="partName" autocomplete="off" placeholder="مثال: شاشة أصلية" data-quick-repair-part-name /></label>
        <label class="field"><span>سعر القطعة ({{ moneyUnitWord() }})</span><input v-model="partCostText" inputmode="decimal" autocomplete="off" placeholder="0" data-quick-repair-part-cost /></label>
        <label class="field"><span>المورد</span><span class="row" style="gap:6px"><select v-model="supplierId" class="input" data-quick-repair-supplier><option value="">من غير مورد</option><option v-for="s in suppliers" :key="s.id" :value="s.id">{{ s.name }}</option></select><input v-model="newSupplierName" class="input" placeholder="+ مورد" @keydown.enter.prevent="addSupplier" /><button type="button" class="btn sm" @click="addSupplier">ضيف</button></span></label>
      </div>
      <button type="button" class="btn ghost" :aria-expanded="otherOpen" data-quick-repair-other @click="otherOpen=!otherOpen">{{ otherOpen ? 'طي «أخرى»' : 'أخرى: الاسم، موعد التسليم، رمز القفل، IMEI' }}</button>
      <div v-if="otherOpen" class="form-grid">
        <label class="field"><span>اسم العميل (اختياري)</span><input v-model="customerName" autocomplete="off" data-quick-repair-customer /></label>
        <label class="field"><span>موعد التسليم</span><span class="row" style="gap:6px"><select v-model="due" class="input"><option value="today">النهارده</option><option value="tomorrow">بكره</option><option value="custom">اختار تاريخ</option></select><input v-if="due==='custom'" v-model="customDue" type="date" class="input" /></span></label>
        <label class="field"><span>رمز القفل (مخفي)</span><input v-model="lock" type="password" autocomplete="off" data-quick-repair-lock /></label>
        <label class="field"><span>IMEI (اختياري)</span><input v-model="imei" autocomplete="off" data-quick-repair-imei /></label>
      </div>
      <label v-if="paidNow && !((parseMoney(priceText)??0)>0)" class="qr-check"><input v-model="freeConfirm" type="checkbox" data-quick-repair-free /><span>خدمة مجانية فعلًا (سعر صفر)</span></label>
      <label class="qr-check"><input v-model="paidNow" type="checkbox" data-quick-repair-paid /><span>مدفوع واتسلّم دلوقتي</span></label>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
    </form>
    <template #foot>
      <template v-if="receiptTicket">
        <button type="button" class="btn primary" :disabled="!receiptTicket.customerPhone" data-quick-repair-receipt-wa @click="sendReceipt">إيصال واتساب</button>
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
