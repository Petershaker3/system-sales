<script setup lang="ts">
// «سجل فتح محادثات واتساب» — a collapsible, read-only list of the chats this
// app opened (migration 0066). Opening is all the app does; sending is a
// person's press inside WhatsApp, so the label says «فتح بس، مش إثبات إرسال»
// and no row here ever claims a message arrived.
import { ref } from 'vue';

import { describeError } from '../../api/errors';
import {
  listWhatsAppOpenLog,
  type WhatsAppOpenEntry,
  type WhatsAppOpenKind,
} from '../../api/whatsapp';
import { dg, fmtDate, fmtTime } from '../../ui/format';
import Icon from '../../ui/Icon.vue';

const open = ref(false);
const loading = ref(false);
const error = ref('');
const entries = ref<WhatsAppOpenEntry[]>([]);

const KIND_LABELS: Record<WhatsAppOpenKind, string> = {
  receipt: 'إيصال بيع',
  repair_ready: 'صيانة جاهزة',
  repair_delivered: 'إيصال تسليم صيانة',
  repair_intake: 'إيصال استلام صيانة',
  owner_summary: 'ملخص اليوم للمالك',
  shift: 'تقرير وردية للمالك',
  overdue: 'تنبيه صيانة متأخرة',
  service: 'إيصال خدمة',
};

async function toggle(): Promise<void> {
  open.value = !open.value;
  if (!open.value) return;
  loading.value = true;
  error.value = '';
  try {
    entries.value = await listWhatsAppOpenLog(30);
  } catch (err) {
    error.value = describeError(err);
  } finally {
    loading.value = false;
  }
}
</script>

<template>
  <section class="card" data-card="whatsapp-log">
    <button
      type="button"
      class="btn ghost"
      style="width: 100%; justify-content: space-between"
      :aria-expanded="open"
      data-whatsapp-log-toggle
      @click="toggle"
    >
      <span>سجل طلبات فتح محادثات واتساب (مش إثبات إرسال)</span>
      <Icon :name="open ? 'chevron-up' : 'chevron-down'" />
    </button>
    <div v-if="open" data-whatsapp-log-list>
      <p class="hint" style="margin: 8px 0">
        آخر المحادثات اللي النظام أكّد استلام طلب فتحها والرسالة جاهزة فيها.
        ده مش دليل إن المحادثة ظهرت ولا إن رسالة اتبعتت أو وصلت — الإرسال
        بيحصل بإيد اللي قاعد على الجهاز جوه واتساب. الرقم بيتحفظ عشان نعرف
        طلب الفتح كان لمين، والسجل بيتمسح تلقائيًا بعد 12 شهر.
      </p>
      <p v-if="loading" class="muted">بيتحمّل…</p>
      <p v-else-if="error" class="err-msg" role="alert">{{ error }}</p>
      <p v-else-if="entries.length === 0" class="muted">
        لسه مفيش طلبات فتح محادثات من البرنامج.
      </p>
      <div v-else class="stack" style="gap: 6px">
        <div
          v-for="entry in entries"
          :key="entry.id"
          class="row wrap"
          style="gap: 8px; justify-content: space-between"
          data-whatsapp-log-row
        >
          <span>
            <b>{{ KIND_LABELS[entry.kind] }}</b>
            <span v-if="entry.reference" class="muted">
              · {{ dg(entry.reference) }}</span
            >
            <span v-if="entry.actorName" class="muted">
              · طلبها {{ entry.actorName }}</span
            >
          </span>
          <span class="muted">
            <bdi dir="ltr" class="mono">{{ entry.phone }}</bdi>
            · {{ fmtDate(new Date(entry.occurredAt)) }}
            {{ fmtTime(new Date(entry.occurredAt)) }}
          </span>
        </div>
      </div>
    </div>
  </section>
</template>
