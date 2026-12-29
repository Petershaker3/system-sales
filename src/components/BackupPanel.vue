<script setup lang="ts">
// Manual backup + restore, the logical way (Peter 2026-12-29/30):
//  - «اعمل نسخة احتياطية»: choose the place in the OS explorer (save dialog),
//    default folder shown plainly, open-folder button, password.
//  - Restore: choose the .msb1 in the OS explorer -> file info -> password
//    -> verify -> confirmation summary -> restore. Drag-drop still works.
// The package is verified (decrypt + integrity + schema) and a safety
// backup of the current data is taken BEFORE the pool closes, so a wrong
// password refuses with the app still usable.

import { computed, onBeforeUnmount, onMounted, ref } from 'vue';

import * as api from '../api/backup';
import { restartApp } from '../api/app';
import {
  asCommandError,
  describeError,
  noteRestoreClosedTheDatabase,
} from '../api/errors';
import {
  formatBackupSize,
  formatBackupTime,
  joinBackupPath,
  parentFolder,
  pickDroppedBackupFile,
  restoreNeedsRestart,
  suggestedBackupFileName,
} from '../screens/settings/backup';
import { useReauth } from '../shell/reauth';
import { toast } from '../ui/toast';
import Icon from '../ui/Icon.vue';
import Modal from '../ui/Modal.vue';

const isDemo = import.meta.env.VITE_DEMO === '1';
const busy = ref(false);
const error = ref('');
const errorCode = ref('');
const notice = ref('');

const saveFolder = ref('');
const backupName = ref(suggestedBackupFileName(new Date()));
const backupPassword = ref('');
const restorePath = ref('');
const restorePassword = ref('');
const fileInfo = ref<api.BackupFileInfo | null>(null);
const showConfirm = ref(false);
const needsRestart = ref(false);
const showRestart = ref(false);
const restarting = ref(false);

const savePath = computed(() =>
  saveFolder.value ? joinBackupPath(saveFolder.value, backupName.value.trim()) : backupName.value.trim(),
);

const {
  open: reauthOpen,
  reason: reauthReason,
  password: reauthPassword,
  error: reauthError,
  busy: reauthBusy,
  run: runReauth,
  confirm: confirmReauth,
  cancel: cancelReauth,
} = useReauth();
const reauthSub = computed(() => `محتاجة كلمة مرور المدير: ${reauthReason.value}`);

function clearMessages(): void {
  error.value = '';
  errorCode.value = '';
  notice.value = '';
}
function reportFailure(err: unknown): string | null {
  error.value = describeError(err);
  errorCode.value = asCommandError(err)?.code ?? '';
  return errorCode.value === '' ? null : errorCode.value;
}

async function loadLocation(): Promise<void> {
  try {
    const loc = await api.backupLocation();
    if (!saveFolder.value) saveFolder.value = loc.autoDir;
  } catch {
    // The field stays editable; the backend still validates the path.
  }
}

/** Native save dialog: the owner chooses place + name in the explorer. */
async function chooseSavePlace(): Promise<void> {
  clearMessages();
  if (isDemo) {
    saveFolder.value = 'D:\\نسخ المحل';
    notice.value = 'في الديمو: ده مكان تجريبي، على الجهاز هيفتح مستكشف الملفات.';
    return;
  }
  try {
    const { save } = await import('@tauri-apps/plugin-dialog');
    const chosen = await save({
      title: 'اختار مكان حفظ النسخة الاحتياطية',
      defaultPath: savePath.value,
      filters: [{ name: 'نسخة احتياطية', extensions: ['msb1'] }],
    });
    if (chosen) {
      saveFolder.value = parentFolder(chosen);
      backupName.value = chosen.slice(parentFolder(chosen).length).replace(/^[\\/]/, '');
    }
  } catch (err) {
    reportFailure(err);
  }
}

async function openSaveFolder(): Promise<void> {
  if (!saveFolder.value) return;
  try {
    const opened = await api.openBackupFolder(saveFolder.value);
    if (!opened) toast(`المكان: ${saveFolder.value}`, 'ok');
  } catch (err) {
    toast(describeError(err), 'err');
  }
}

async function createBackup(): Promise<void> {
  busy.value = true;
  clearMessages();
  try {
    const report = await api.createBackup(savePath.value, backupPassword.value);
    backupPassword.value = '';
    notice.value = `اتعملت النسخة الاحتياطية (${formatBackupSize(report.totalLen)}) في: ${report.path}`;
    backupName.value = suggestedBackupFileName(new Date());
  } catch (err) {
    reportFailure(err);
    backupPassword.value = '';
  } finally {
    busy.value = false;
  }
}

/** Native open dialog: choose the backup file in the explorer. */
async function chooseRestoreFile(): Promise<void> {
  clearMessages();
  if (isDemo) {
    restorePath.value = 'D:\\نسخ المحل\\backup-demo.msb1';
    await inspectChosen(false);
    return;
  }
  try {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const chosen = await open({
      title: 'اختار ملف النسخة الاحتياطية',
      multiple: false,
      filters: [{ name: 'نسخة احتياطية', extensions: ['msb1', 'msb'] }],
    });
    if (typeof chosen === 'string' && chosen) {
      restorePath.value = chosen;
      fileInfo.value = null;
      await inspectChosen(false);
    }
  } catch (err) {
    reportFailure(err);
  }
}

async function inspectChosen(withPassword: boolean): Promise<boolean> {
  if (!restorePath.value.trim()) return false;
  busy.value = true;
  clearMessages();
  try {
    fileInfo.value = await api.inspectBackup(
      restorePath.value.trim(),
      withPassword ? restorePassword.value : undefined,
    );
    return true;
  } catch (err) {
    reportFailure(err);
    fileInfo.value = null;
    return false;
  } finally {
    busy.value = false;
  }
}

/** Verify with the password, then show the confirmation summary. */
function submitVerify(): void {
  void runReauth(async () => {
    if (await inspectChosen(true)) showConfirm.value = true;
  }, 'فحص نسخة احتياطية قبل الاسترجاع');
}

async function restoreBackup(): Promise<void> {
  showConfirm.value = false;
  busy.value = true;
  clearMessages();
  try {
    const outcome = await api.restoreBackup(restorePath.value.trim(), restorePassword.value);
    noteRestoreClosedTheDatabase();
    restorePassword.value = '';
    needsRestart.value = true;
    showRestart.value = true;
    notice.value =
      `تم استرجاع النسخة (${outcome.imageCount} صورة)، واتاخدت نسخة أمان من بياناتك الحالية قبلها. ` +
      `أعد تشغيل التطبيق يدويًا الآن.`;
  } catch (err) {
    restorePassword.value = '';
    const code = reportFailure(err);
    if (restoreNeedsRestart(code)) {
      noteRestoreClosedTheDatabase();
      needsRestart.value = true;
      showRestart.value = true;
      notice.value = 'تعذّر الاسترجاع. يلزم إعادة تشغيل التطبيق يدويًا قبل أي عمل آخر.';
    } else {
      needsRestart.value = false;
      notice.value = 'البيانات ما اتلمستش — العملية اتوقفت قبل أي تعديل.';
    }
  } finally {
    busy.value = false;
  }
}

function submitCreate(): void {
  void runReauth(createBackup, 'إنشاء نسخة احتياطية من بيانات المحل');
}
function confirmRestore(): void {
  void runReauth(restoreBackup, 'استرجاع نسخة احتياطية واستبدال بيانات المحل');
}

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

const dragging = ref(false);
let unlistenDrop: (() => void) | null = null;
onMounted(async () => {
  void loadLocation();
  if (isDemo) return;
  try {
    const { getCurrentWebview } = await import('@tauri-apps/api/webview');
    unlistenDrop = await getCurrentWebview().onDragDropEvent((event) => {
      const payload = event.payload;
      if (payload.type === 'enter' || payload.type === 'over') {
        dragging.value = true;
        return;
      }
      if (payload.type === 'leave') {
        dragging.value = false;
        return;
      }
      dragging.value = false;
      const file = pickDroppedBackupFile(payload.paths);
      if (file === null) {
        error.value = 'الملف اللي اتسقط مش نسخة احتياطية (المطلوب ملف .msb1).';
        errorCode.value = '';
        return;
      }
      restorePath.value = file;
      fileInfo.value = null;
      clearMessages();
      void inspectChosen(false);
    });
  } catch {
    unlistenDrop = null;
  }
});
onBeforeUnmount(() => {
  unlistenDrop?.();
  unlistenDrop = null;
});
</script>

<template>
  <section class="panel" data-backup-manual>
    <h3 class="panel-title">نسخة احتياطية يدوية بكلمة مرور</h3>
    <p class="hint">
      دي النسخة اللي تنقلها لجهاز تاني أو تحفظها برّه المحل. كلمة المرور 8 أحرف
      على الأقل ومش بتتحفظ في أي مكان — لو ضاعت، النسخة ما تتفتحش.
    </p>

    <form @submit.prevent="submitCreate">
      <div class="form-grid cols-2">
        <label class="field">
          <span>مكان الحفظ</span>
          <input id="backup-save-folder" v-model="saveFolder" dir="ltr" autocomplete="off" required />
        </label>
        <label class="field">
          <span>اسم الملف</span>
          <input id="backup-create-name" v-model="backupName" dir="ltr" autocomplete="off" required />
        </label>
      </div>
      <p class="hint" data-backup-save-path>هيتحفظ في: <bdi dir="ltr">{{ savePath }}</bdi></p>
      <div class="row-actions">
        <button type="button" class="btn" data-backup-choose-place @click="chooseSavePlace">
          <Icon name="hard-drive-download" /> اختار المكان من المستكشف
        </button>
        <button type="button" class="btn ghost" data-backup-open-folder @click="openSaveFolder">
          افتح المكان
        </button>
      </div>
      <label class="field">
        <span>كلمة مرور النسخة</span>
        <input
          id="backup-create-password"
          v-model="backupPassword"
          type="password"
          autocomplete="new-password"
          required
          minlength="8"
        />
      </label>
      <button id="backup-create" type="submit" class="btn primary" :disabled="busy">
        اعمل نسخة احتياطية
      </button>
    </form>

    <hr class="sep" />
    <h3 class="panel-title">استرجاع نسخة</h3>
    <form @submit.prevent="submitVerify">
      <div class="drop-zone" :class="{ 'drop-zone-on': dragging }">
        <strong>اختار ملف النسخة من المستكشف، أو اسحبه وافلته هنا</strong>
        <button type="button" class="btn primary" data-backup-choose-file @click="chooseRestoreFile">
          <Icon name="hard-drive-download" /> اختار ملف النسخة
        </button>
      </div>
      <label class="field">
        <span>الملف المختار</span>
        <input
          id="backup-restore-path"
          v-model="restorePath"
          dir="ltr"
          autocomplete="off"
          required
          placeholder="لسه ما اخترتش ملف"
          @change="inspectChosen(false)"
        />
      </label>
      <p v-if="fileInfo" class="hint" data-backup-file-info>
        {{ fileInfo.fileName }} — {{ formatBackupSize(fileInfo.totalLen) }}
        <template v-if="fileInfo.verified && fileInfo.createdAtUnixMs">
          · اتعملت {{ formatBackupTime(fileInfo.createdAtUnixMs) }} ·
          {{ fileInfo.imageCount }} صورة · سليمة ✓
        </template>
      </p>
      <label class="field">
        <span>كلمة مرور النسخة</span>
        <input
          id="backup-restore-password"
          v-model="restorePassword"
          type="password"
          autocomplete="new-password"
          required
          minlength="8"
        />
      </label>
      <button id="backup-restore" type="submit" class="btn primary" :disabled="busy">
        افحص النسخة وكمل
      </button>
      <p class="hint">
        قبل الاسترجاع النظام بيفحص النسخة وبياخد نسخة أمان من بياناتك الحالية.
        النسخة القديمة بتشتغل على الإصدار الجديد، والجديدة على إصدار أقدم بتترفض برسالة واضحة.
      </p>
    </form>

    <p v-if="notice" class="hint">{{ notice }}</p>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <p v-if="errorCode" class="hint">الكود: {{ errorCode }}</p>

    <Modal
      v-if="showConfirm && fileInfo"
      title="تأكيد الاسترجاع"
      sub="راجع الملخص قبل ما بيانات المحل تتستبدل"
      size="sm"
      @close="showConfirm = false"
    >
      <div data-backup-confirm-summary>
        <p class="hint">الملف: <bdi dir="ltr">{{ fileInfo.path }}</bdi></p>
        <p class="hint">
          الحجم {{ formatBackupSize(fileInfo.totalLen) }}
          <template v-if="fileInfo.createdAtUnixMs">
            · اتعملت {{ formatBackupTime(fileInfo.createdAtUnixMs) }}
          </template>
          · {{ fileInfo.imageCount }} صورة · الفحص سليم ✓
        </p>
        <p class="hint">
          اللي هيحصل: نسخة أمان من بياناتك الحالية، بعدين بيانات النسخة دي تحل
          محلها، وبعدين تعيد تشغيل البرنامج بنفسك.
        </p>
      </div>
      <template #foot>
        <button type="button" class="btn primary" data-backup-confirm-restore :disabled="busy" @click="confirmRestore">
          استرجع النسخة
        </button>
        <button type="button" class="btn ghost" @click="showConfirm = false">إلغاء</button>
      </template>
    </Modal>

    <Modal
      v-if="showRestart"
      title="لازم إعادة تشغيل"
      sub="البيانات اتغيرت — البرنامج محتاج يقفل ويتفتح عشان يقراها"
      size="sm"
      :closable="false"
      @close="showRestart = false"
    >
      <p class="hint" data-restart-body>
        <template v-if="needsRestart && !error">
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
        <button type="button" class="btn ghost" data-restart-later :disabled="restarting" @click="showRestart = false">
          هقفله بنفسي
        </button>
      </template>
    </Modal>

    <Modal v-if="reauthOpen" title="تأكيد الهوية" :sub="reauthSub" size="sm" @close="cancelReauth">
      <form class="stack" @submit.prevent="confirmReauth">
        <div class="field">
          <label for="backup-reauth-password">كلمة مرور المدير</label>
          <input
            id="backup-reauth-password"
            v-model="reauthPassword"
            type="password"
            autocomplete="current-password"
            data-autofocus
          />
        </div>
        <div id="backup-reauth-error" class="err-msg" role="alert">{{ reauthError }}</div>
      </form>
      <template #foot>
        <button id="backup-reauth-confirm" type="button" class="btn primary" :disabled="reauthBusy" @click="confirmReauth">
          تأكيد
        </button>
        <button type="button" class="btn ghost" :disabled="reauthBusy" @click="cancelReauth">
          إلغاء
        </button>
      </template>
    </Modal>
  </section>
</template>

<style scoped>
.drop-zone {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.6rem;
  margin: 0.75rem 0;
  padding: 1rem;
  border: 2px dashed var(--line, #c9c9c9);
  border-radius: 0.75rem;
  text-align: center;
}
.drop-zone-on {
  border-color: var(--accent, #0a7c5a);
  background: rgba(10, 124, 90, 0.06);
}
.row-actions {
  display: flex;
  gap: 0.5rem;
  flex-wrap: wrap;
  margin: 0.5rem 0;
}
.sep {
  border: none;
  border-top: 1px solid var(--line, #e2e2e2);
  margin: 1.25rem 0;
}
</style>
