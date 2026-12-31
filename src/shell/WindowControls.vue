<script setup lang="ts">
// Custom title-bar window controls (Peter, 2026-12-31): on Windows the native
// title bar is off (`tauri.windows.conf.json` decorations:false) and these
// minimize / maximize-restore / close buttons live inside the app's own top
// bar, at its far-left end (RTL), on the same single line. Android and the
// browser demo never see them — mobile keeps its own system bars untouched.
// `?titlebar=1` in the demo only previews the look; buttons then do nothing.
import { onBeforeUnmount, onMounted, ref } from 'vue';

const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
const isWindows = typeof navigator !== 'undefined' && /Windows/i.test(navigator.userAgent);
const demoPreview =
  import.meta.env.VITE_DEMO === '1' &&
  typeof window !== 'undefined' &&
  new URLSearchParams(window.location.search).get('titlebar') === '1';
const visible = (inTauri && isWindows) || demoPreview;

const maximized = ref(false);
let unlisten: (() => void) | undefined;

async function win() {
  const { getCurrentWindow } = await import('@tauri-apps/api/window');
  return getCurrentWindow();
}

async function refreshMaximized(): Promise<void> {
  if (!inTauri) return;
  try {
    maximized.value = await (await win()).isMaximized();
  } catch {
    maximized.value = false;
  }
}

async function minimize(): Promise<void> {
  if (!inTauri) return;
  await (await win()).minimize().catch(() => undefined);
}

async function toggleMaximize(): Promise<void> {
  if (!inTauri) {
    maximized.value = !maximized.value;
    return;
  }
  const w = await win();
  await w.toggleMaximize().catch(() => undefined);
  await refreshMaximized();
}

async function close(): Promise<void> {
  if (!inTauri) return;
  await (await win()).close().catch(() => undefined);
}

onMounted(async () => {
  if (!visible || !inTauri) return;
  await refreshMaximized();
  try {
    unlisten = await (await win()).onResized(() => void refreshMaximized());
  } catch {
    unlisten = undefined;
  }
});
onBeforeUnmount(() => unlisten?.());
</script>

<template>
  <div v-if="visible" class="window-controls" data-window-controls>
    <button
      type="button"
      class="wc-btn"
      title="تصغير"
      aria-label="تصغير النافذة"
      data-window-minimize
      @click="minimize"
    >
      <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M2 6h8" /></svg>
    </button>
    <button
      type="button"
      class="wc-btn"
      :title="maximized ? 'استعادة الحجم' : 'تكبير'"
      :aria-label="maximized ? 'استعادة حجم النافذة' : 'تكبير النافذة'"
      data-window-maximize
      @click="toggleMaximize"
    >
      <svg v-if="!maximized" viewBox="0 0 12 12" aria-hidden="true">
        <rect x="2.5" y="2.5" width="7" height="7" />
      </svg>
      <svg v-else viewBox="0 0 12 12" aria-hidden="true">
        <path d="M4 4h5.5V9.5H4zM2.5 8V2.5H8" />
      </svg>
    </button>
    <button
      type="button"
      class="wc-btn wc-close"
      title="إغلاق"
      aria-label="إغلاق البرنامج"
      data-window-close
      @click="close"
    >
      <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3 3l6 6M9 3l-6 6" /></svg>
    </button>
  </div>
</template>

<style scoped>
.window-controls {
  display: flex;
  align-items: stretch;
  align-self: stretch;
  margin-inline-start: 6px;
  flex: none;
}
.wc-btn {
  width: 46px;
  border: 0;
  background: transparent;
  color: var(--text-2);
  display: grid;
  place-items: center;
  cursor: pointer;
  padding: 0;
}
.wc-btn svg {
  width: 12px;
  height: 12px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.1;
}
.wc-btn:hover { background: var(--surface-3); color: var(--text); }
.wc-close:hover { background: var(--danger); color: var(--on-danger); }
@media (max-width: 760px) {
  .window-controls { display: none; }
}
</style>
