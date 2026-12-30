<script setup lang="ts">
// «النسخ الاحتياطي التلقائي» settings card (`docs/ui/mockup-v1/views/settings.js` `setBackup()`,
// `docs/PLAN.md` §17, §19; `ADR-016` #14, #31; `ADR-027`).

import { computed, onMounted, ref } from 'vue';
import {
  backupLocation,
  copyLatestBackupToUsb,
  createAutoBackupNow,
  listSavedBackups,
  openBackupFolder,
  restoreSavedBackup,
  setBackupFolder,
  type SavedBackupEntry,
} from '../../api/backup';
import { asCommandError, describeError, noteRestoreClosedTheDatabase } from '../../api/errors';
import RestoreRestartModal from '../../components/RestoreRestartModal.vue';
import { withOwnerApproval } from '../../shell/approval';
import { appearance, setAppearance } from '../../ui/appearance';
import Icon from '../../ui/Icon.vue';
import { toast } from '../../ui/toast';
import {
  BACKUP_INTERVAL_OPTIONS,
  formatBackupLocation,
  formatBackupSize,
  formatBackupTime,
  formatBackupVerifyBadge,
  restoreNeedsRestart,
  visibleBackups,
} from './backup';

type BackupToggleKey =
  | 'backupOnShift'
  | 'backupEvery2h'
  | 'backupUsbAuto'
  | 'backupVerify';

const POLICY_ROWS: ReadonlyArray<{
  readonly key: BackupToggleKey;
  readonly title: string;
  readonly subtitle: string;
}> = [
  {
    key: 'backupOnShift',
    title: 'نسخة مع فتح وقفل الوردية',
    subtitle: 'نسخة أوتوماتيك في أول وآخر كل يوم',
  },
  {
    key: 'backupUsbAuto',
    title: 'نسخة أوتوماتيك على فلاشة MSHOP-BACKUP',
    subtitle: 'أول ما تركّب الفلاشة بالاسم ده، ينسخ عليها لوحده',
  },
  {
    key: 'backupVerify',
    title: 'فحص سلامة كل نسخة بعد الإنشاء',
    subtitle: 'يتأكد إن الملف سليم وقابل للاسترجاع قبل ما يعتمد عليه',
  },
];

const savedBackups = ref<SavedBackupEntry[]>([]);
const loading = ref(false);
const creatingNow = ref(false);
const copyingUsb = ref(false);
const restoringId = ref<string | null>(null);
const expanded = ref(false);
const showRestart = ref(false);
const restartRestored = ref(false);
const shownBackups = computed(() => visibleBackups(savedBackups.value, expanded.value));
const autoDir = ref('');
const autoKeyPresent = ref(true);
const isDemo = import.meta.env.VITE_DEMO === '1';

async function loadLocation(): Promise<void> {
  try {
    const loc = await backupLocation();
    autoDir.value = loc.autoDir;
    autoKeyPresent.value = loc.autoKeyPresent;
  } catch { /* path row stays hidden */ }
}

async function onIntervalChange(event: Event): Promise<void> {
  const value = (event.target as HTMLSelectElement).value;
  try {
    await setAppearance({
      backupIntervalHours: value,
      backupEvery2h: value === 'off' ? 'off' : 'on',
    });
    toast(value === 'off' ? 'النسخ الدوري اتقفل' : 'اتحفظت مدة النسخ التلقائي', 'ok');
  } catch (err) {
    toast(describeError(err), 'err');
  }
}

async function chooseAutoFolder(): Promise<void> {
  if (isDemo) {
    autoDir.value = 'D:\\نسخ المحل التلقائية';
    toast('في الديمو: ده مكان تجريبي، على الجهاز هيفتح مستكشف الملفات.', 'ok');
    return;
  }
  try {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const chosen = await open({ title: 'اختار مجلد النسخ التلقائية', directory: true, multiple: false });
    if (typeof chosen === 'string' && chosen) {
      const loc = await setBackupFolder(chosen);
      autoDir.value = loc.autoDir;
      toast('اتحفظ مجلد النسخ التلقائية — النسخ القديمة لسه في مكانها وباينة في القائمة', 'ok');
      await refreshBackups();
    }
  } catch (err) {
    toast(describeError(err), 'err');
  }
}

async function openAutoFolder(): Promise<void> {
  if (!autoDir.value) return;
  try {
    const opened = await openBackupFolder(autoDir.value);
    if (!opened) toast(`المكان: ${autoDir.value}`, 'ok');
  } catch (err) {
    toast(describeError(err), 'err');
  }
}

async function refreshBackups(): Promise<void> {
  loading.value = true;
  try {
    savedBackups.value = await listSavedBackups();
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    loading.value = false;
  }
}

function isToggleEnabled(key: BackupToggleKey): boolean {
  return appearance[key] !== 'off';
}

async function onTogglePolicy(key: BackupToggleKey): Promise<void> {
  const nextVal = isToggleEnabled(key) ? 'off' : 'on';
  try {
    await setAppearance({ [key]: nextVal });
  } catch (err) {
    toast(describeError(err), 'err');
  }
}

async function onCreateBackupNow(): Promise<void> {
  if (creatingNow.value) return;
  creatingNow.value = true;
  try {
    const entry = await createAutoBackupNow();
    await refreshBackups();
    toast(
      entry.verified
        ? 'تم أخذ نسخة وفحص سلامتها'
        : 'تم أخذ نسخة احتياطية الآن',
      'ok',
    );
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    creatingNow.value = false;
  }
}

async function onCopyLatestToUsb(): Promise<void> {
  if (copyingUsb.value) return;
  copyingUsb.value = true;
  try {
    await copyLatestBackupToUsb();
    await refreshBackups();
    toast('تم نسخ أحدث نسخة على الفلاشة MSHOP-BACKUP', 'ok');
  } catch (err) {
    toast(describeError(err), 'err');
  } finally {
    copyingUsb.value = false;
  }
}

async function onRestoreBackup(entry: SavedBackupEntry): Promise<void> {
  if (restoringId.value) return;
  restoringId.value = entry.id;
  try {
    const outcome = await withOwnerApproval(
      () => restoreSavedBackup(entry.id),
      `استرجاع نسخة احتياطية (${entry.reason})`,
      { kind: 'backup_restore_saved', target: entry.id }
    );
    if (outcome.status === 'cancelled') return;
    // The pool is closed now, exactly like a manual restore: force the
    // restart screen, never just a toast.
    noteRestoreClosedTheDatabase();
    restartRestored.value = true;
    showRestart.value = true;
  } catch (err) {
    const code = asCommandError(err)?.code ?? null;
    if (restoreNeedsRestart(code)) {
      noteRestoreClosedTheDatabase();
      restartRestored.value = false;
      showRestart.value = true;
    } else {
      // Refused before anything was touched; the app stays usable.
      toast(describeError(err), 'err');
    }
  } finally {
    restoringId.value = null;
  }
}

onMounted(() => {
  void refreshBackups();
  void loadLocation();
});
</script>

<template>
  <div class="backup-policy-stack" data-backup-policy-card>
    <section class="card">
      <div class="backup-card-head">
        <div>
          <h3 style="margin: 0">النسخ الاحتياطي التلقائي</h3>
          <small class="muted">نسخ مشفّرة ومفحوصة أوتوماتيك عشان بياناتك ماتضيعش أبدًا</small>
        </div>
        <div class="backup-head-actions">
          <button
            type="button"
            class="btn"
            data-backup-usb-btn
            :disabled="copyingUsb || creatingNow"
            @click="onCopyLatestToUsb"
          >
            <Icon name="usb" />
            <span>{{ copyingUsb ? 'جاري النسخ...' : 'انسخ على فلاشة' }}</span>
          </button>
          <button
            type="button"
            class="btn primary"
            data-backup-now-btn
            :disabled="creatingNow || copyingUsb"
            @click="onCreateBackupNow"
          >
            <Icon name="hard-drive-download" />
            <span>{{ creatingNow ? 'جاري الحفظ...' : 'خد نسخة دلوقتي' }}</span>
          </button>
        </div>
      </div>

      <div class="s-row" data-backup-interval-row>
        <div class="t">
          <b>نسخة تلقائية كل</b>
          <small>أثناء الشغل — بيحتفظ بآخر 30 نسخة</small>
        </div>
        <select
          data-backup-interval
          :value="appearance.backupEvery2h === 'off' ? 'off' : appearance.backupIntervalHours"
          @change="onIntervalChange"
        >
          <option v-for="o in BACKUP_INTERVAL_OPTIONS" :key="o.value" :value="o.value">
            {{ o.label }}
          </option>
        </select>
      </div>
      <div class="s-row" data-backup-folder-row>
        <div class="t">
          <b>مكان النسخ التلقائية</b>
          <small dir="ltr"><bdi>{{ autoDir || '…' }}</bdi></small>
        </div>
        <div class="backup-head-actions">
          <button type="button" class="btn sm" data-backup-choose-folder @click="chooseAutoFolder">
            اختار المجلد
          </button>
          <button type="button" class="btn sm ghost" data-backup-open-auto-folder @click="openAutoFolder">
            افتح المكان
          </button>
        </div>
      </div>
      <p v-if="!autoKeyPresent && savedBackups.length" class="error" role="alert">
        مفتاح النسخ التلقائية مش موجود: النسخ القديمة ما هتتفتحش، والنظام مش هيعمل
        مفتاح جديد من نفسه عشان ما يضيّعهاش. راجع المسؤول الفني.
      </p>
      <p class="hint">
        مفتاح النسخ التلقائية بيقعد على الجهاز ده بس ومش بيتنسخ مع النسخ على
        الفلاشة. للنقل لجهاز تاني اعمل نسخة يدوية بكلمة مرور. التدوير
        (آخر 30 نسخة) على المجلد الحالي بس — نسخ المجلدات القديمة بتفضل
        باينة في القائمة ومش بتتمسح.
      </p>
      <details data-backup-more>
        <summary>باقي التفاصيل</summary>
      <div
        v-for="row in POLICY_ROWS"
        :key="row.key"
        class="s-row"
        :data-backup-policy-row="row.key"
      >
        <div class="t">
          <b><bdi dir="auto">{{ row.title }}</bdi></b>
          <small>{{ row.subtitle }}</small>
        </div>
        <label class="switch" :aria-label="row.title" :data-backup-toggle="row.key">
          <input
            type="checkbox"
            :checked="isToggleEnabled(row.key)"
            @change="onTogglePolicy(row.key)"
          />
          <span />
        </label>
      </div>
      </details>
    </section>

    <section class="card" data-saved-backups-card>
      <div class="backup-history-head">
        <h3 style="margin: 0">آخر النسخ المحفوظة</h3>
        <span class="muted" style="font-size: 0.8rem">تقدر تسترجع أي نسخة بموافقة المالك</span>
      </div>
      <div class="table-wrap">
        <table class="t" data-saved-backups-table>
          <thead>
            <tr>
              <th>الوقت</th>
              <th>السبب</th>
              <th>المكان</th>
              <th>الحجم</th>
              <th>الفحص</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="savedBackups.length === 0">
              <td colspan="6" class="muted" style="text-align: center; padding: 18px">
                {{ loading ? 'جاري تحميل النسخ...' : 'لا توجد نسخ محفوظة بعد — اضغط «خد نسخة دلوقتي».' }}
              </td>
            </tr>
            <tr
              v-for="b in shownBackups"
              :key="b.id"
              class="hov"
              :data-saved-backup-row="b.id"
            >
              <td><bdi dir="auto">{{ formatBackupTime(b.createdAtUnixMs) }}</bdi></td>
              <td><bdi dir="auto">{{ b.reason }}</bdi></td>
              <td class="muted"><bdi dir="auto">{{ formatBackupLocation(b.usbCopied) }}</bdi></td>
              <td class="mono" dir="ltr">{{ formatBackupSize(b.totalLen) }}</td>
              <td>
                <span
                  :class="['tag', formatBackupVerifyBadge(b.verified).ok ? 'ok' : '']"
                  :data-backup-verified="b.verified ? 'true' : 'false'"
                >
                  <Icon v-if="b.verified" name="check" />
                  <span>{{ b.verified ? 'سليمة' : formatBackupVerifyBadge(b.verified).text }}</span>
                </span>
              </td>
              <td>
                <button
                  type="button"
                  class="btn sm"
                  data-backup-restore-btn
                  :disabled="restoringId === b.id"
                  @click="onRestoreBackup(b)"
                >
                  {{ restoringId === b.id ? 'جاري...' : 'استرجاع' }}
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <button
        v-if="savedBackups.length > 3"
        type="button"
        class="btn ghost"
        data-backup-show-more
        @click="expanded = !expanded"
      >
        {{ expanded ? 'اعرض أول 3 بس' : `اعرض الباقي (${savedBackups.length - 3})` }}
      </button>
    </section>
    <RestoreRestartModal
      v-if="showRestart"
      :restored="restartRestored"
      @close="showRestart = false"
    />
  </div>
</template>

<style scoped>
.backup-policy-stack {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.backup-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 8px;
}

.backup-head-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.backup-history-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
  margin-bottom: 10px;
}
</style>
