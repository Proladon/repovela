<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref } from 'vue';
import { X } from 'lucide-vue-next';
import type { ProjectSyncResult } from './types';

const props = defineProps<{ results: ProjectSyncResult[] }>();
const emit = defineEmits<{ close: [] }>();
const labels: Record<ProjectSyncResult['status'], string> = {
  updated: '已更新',
  upToDate: '已是最新',
  fetchedOnly: '僅 Fetch',
  skipped: '略過',
  failed: '失敗',
};
const order: ProjectSyncResult['status'][] = [
  'failed',
  'fetchedOnly',
  'updated',
  'upToDate',
  'skipped',
];
// Problems first so they are not buried in a long list.
const sorted = computed(() =>
  [...props.results].sort((a, b) => order.indexOf(a.status) - order.indexOf(b.status)),
);
const summary = computed(() =>
  order
    .map((status) => ({
      status,
      label: labels[status],
      count: props.results.filter((r) => r.status === status).length,
    }))
    .filter((item) => item.count),
);
const modal = ref<HTMLElement | null>(null);
let previousFocus: HTMLElement | null = null;
function keydown(event: KeyboardEvent) {
  event.stopPropagation();
  if (event.key === 'Escape') {
    event.preventDefault();
    emit('close');
  }
  if (event.key === 'Tab') {
    // Only the close button is focusable.
    event.preventDefault();
    modal.value?.querySelector<HTMLButtonElement>('.modal-close')?.focus();
  }
}
onMounted(async () => {
  previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  await nextTick();
  modal.value?.querySelector<HTMLButtonElement>('.modal-close')?.focus();
});
onUnmounted(() => {
  if (previousFocus?.isConnected) previousFocus.focus({ preventScroll: true });
});
</script>
<template>
  <div class="modal-backdrop" @click.self="emit('close')" @keydown="keydown">
    <section
      ref="modal"
      class="modal sync-all-dialog"
      role="dialog"
      aria-modal="true"
      aria-label="同步結果"
    >
      <button class="icon-button modal-close" title="關閉" aria-label="關閉" @click="emit('close')">
        <X :size="16" />
      </button>
      <h2>同步結果</h2>
      <p class="sync-summary">
        共 {{ results.length }} 個專案：<span
          v-for="item in summary"
          :key="item.status"
          :class="`sync-${item.status}`"
          >{{ item.label }} {{ item.count }}</span
        >
      </p>
      <ul class="sync-results">
        <li v-for="result in sorted" :key="result.path" :title="result.path">
          <div class="sync-result-heading">
            <strong>{{ result.name }}</strong>
            <code v-if="result.branch">{{ result.branch }}</code>
            <span class="sync-status" :class="`sync-${result.status}`">{{
              labels[result.status]
            }}</span>
          </div>
          <p>{{ result.message }}</p>
        </li>
      </ul>
    </section>
  </div>
</template>
<style scoped>
.sync-all-dialog {
  width: min(560px, calc(100vw - 32px));
}
.sync-summary {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 12px;
}
.sync-results {
  list-style: none;
  margin: 12px 0 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.sync-results li {
  padding: 8px 10px;
  border: 1px solid #2e303b;
  border-radius: 6px;
}
.sync-results p {
  margin: 4px 0 0;
  color: #9298a8;
  overflow-wrap: anywhere;
}
.sync-result-heading {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.sync-result-heading strong {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sync-result-heading code {
  color: var(--accent);
  font-size: calc(11px * var(--font-scale, 1));
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sync-status {
  margin-left: auto;
  flex-shrink: 0;
  font-size: calc(11px * var(--font-scale, 1));
}
.sync-updated {
  color: #88c7a0;
}
.sync-failed {
  color: #d98591;
}
.sync-fetchedOnly {
  color: #e0c07a;
}
.sync-upToDate,
.sync-skipped {
  color: #9298a8;
}
</style>
