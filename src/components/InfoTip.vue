<script setup lang="ts">
// Explanatory filler lives behind an ⓘ (owner rule): the working screen
// shows the work, and the sentence that explains it is one tap away instead
// of a paragraph the operator reads once and then works around forever.
// Dynamic warnings never go in here — a warning is shown, not hidden.
import { onBeforeUnmount, ref } from 'vue';

import Icon from '../ui/Icon.vue';

withDefaults(
  defineProps<{
    /** Accessible name for the button, e.g. «عن الأصناف اللي مش ظاهرة». */
    label?: string;
    /** Open downward (for tips near the top of a card). */
    below?: boolean;
  }>(),
  { label: 'معلومة', below: false },
);

const open = ref(false);
const root = ref<HTMLElement | null>(null);

function onDocClick(event: MouseEvent): void {
  if (open.value && event.target instanceof Node && !root.value?.contains(event.target)) {
    open.value = false;
  }
}
document.addEventListener('mousedown', onDocClick);
onBeforeUnmount(() => document.removeEventListener('mousedown', onDocClick));
</script>

<template>
  <span ref="root" class="info-tip">
    <button
      type="button"
      class="info-tip-btn"
      :title="label"
      :aria-label="label"
      :aria-expanded="open"
      data-info-tip
      @click="open = !open"
      @keydown.escape.stop="open = false"
    >
      <Icon name="info" />
    </button>
    <span v-if="open" class="info-tip-panel" :class="{ below }" role="note" data-info-tip-panel>
      <slot />
    </span>
  </span>
</template>

<style scoped>
.info-tip { position: relative; display: inline-flex; vertical-align: middle; }
.info-tip-btn {
  width: 28px; height: 28px; display: grid; place-items: center;
  border: 0; border-radius: 50%; background: transparent;
  color: var(--muted); cursor: pointer; padding: 0;
}
.info-tip-btn:hover { color: var(--accent-text); background: var(--accent-weak); }
.info-tip-panel {
  position: absolute; bottom: calc(100% + 6px); inset-inline-start: 0; z-index: 70;
  width: max-content; max-width: min(340px, 80vw);
  background: var(--surface); color: var(--text);
  border: 1px solid var(--border); border-radius: var(--r-m);
  box-shadow: var(--shadow); padding: 10px 12px;
  font-size: .88rem; line-height: 1.7; white-space: normal;
}
.info-tip-panel.below { bottom: auto; top: calc(100% + 6px); }
</style>
