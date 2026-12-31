<script setup lang="ts">
// Same count controls, two homes: a modal from «المخزن», or inline inside
// «الهواتف» so counting never leaves the phones screen (owner, 2026-12-31).
import Icon from '../../ui/Icon.vue';
import Modal from '../../ui/Modal.vue';

defineProps<{ inline?: boolean; title: string; sub: string }>();
const emit = defineEmits<{ close: [] }>();
</script>

<template>
  <Modal v-if="!inline" size="wide" :title="title" :sub="sub" @close="emit('close')">
    <slot />
    <template #foot><slot name="foot" /></template>
  </Modal>
  <section v-else class="count-inline" data-stock-count-inline :aria-label="title">
    <header class="count-inline-h">
      <div>
        <h3><Icon name="scan-line" /> {{ title }}</h3>
        <p>{{ sub }}</p>
      </div>
      <button type="button" class="btn ghost sm" data-sc-inline-close @click="emit('close')">
        اقفل الجرد
      </button>
    </header>
    <slot />
    <footer class="count-inline-foot"><slot name="foot" /></footer>
  </section>
</template>

<style scoped>
.count-inline {
  display: grid;
  gap: 12px;
  padding: 14px;
  border: 1px solid var(--border-strong, var(--border));
  border-radius: var(--r-l, 14px);
  background: var(--surface);
}
.count-inline-h {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.count-inline-h h3 {
  display: flex;
  align-items: center;
  gap: 7px;
  margin: 0;
}
.count-inline-h p {
  margin: 4px 0 0;
  color: var(--muted);
  font-size: 0.85rem;
}
.count-inline-foot {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding-top: 10px;
  border-top: 1px solid var(--border);
}
</style>
