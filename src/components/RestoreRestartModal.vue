<script setup lang="ts">
// The one restart screen after ANY restore that closed the database pool —
// manual file restore and saved/automatic restore alike. Success or
// failure after the pool closed, nothing else can run until the app
// restarts, so this is a blocking modal, never a toast.

import { ref } from 'vue';

import { restartApp } from '../api/app';
import { describeError } from '../api/errors';
import Icon from '../ui/Icon.vue';
import Modal from '../ui/Modal.vue';
import { toast } from '../ui/toast';

defineProps<{
  /** true: the restore was applied. false: it stopped after the pool closed. */
  readonly restored: boolean;
}>();
const emit = defineEmits<{ close: [] }>();

const restarting = ref(false);

async function onRestartNow(): Promise<void> {
  if (restarting.value) return;
  restarting.value = true;
  try {
    await restartApp();
    window.location.reload();
  } catch (err) {
    restarting.value = false;
    toast(describeError(err), 'err');
  }
}
</script>

<template>
  <Modal
    title="لازم إعادة تشغيل"
    sub="البيانات اتغيرت — البرنامج محتاج يقفل ويتفتح عشان يقراها"
    size="sm"
    :closable="false"
    @close="emit('close')"
  >
    <p class="hint" data-restart-body>
      <template v-if="restored">
        تم استرجاع النسخة الاحتياطية. قاعدة البيانات القديمة اتقفلت، والجديدة
        مش هتتقرا غير لما البرنامج يبدأ من جديد.
      </template>
      <template v-else>
        الاسترجاع اتوقف بعد ما قاعدة البيانات اتقفلت، وبياناتك على الجهاز زي ما هي.
        لازم البرنامج يبدأ من جديد قبل أي شغل تاني.
      </template>
    </p>
    <template #foot>
      <button type="button" class="btn primary" data-restart-now :disabled="restarting" @click="onRestartNow">
        <Icon name="refresh-ccw" /> أعد التشغيل الآن
      </button>
      <button type="button" class="btn ghost" data-restart-later :disabled="restarting" @click="emit('close')">
        هقفله بنفسي
      </button>
    </template>
  </Modal>
</template>
