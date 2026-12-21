<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref } from 'vue';
import { X } from 'lucide-vue-next';
import type { Project } from './types';

const props = defineProps<{ projects: Project[]; existing: string[]; busy: boolean }>();
const emit = defineEmits<{ cancel: []; confirm: [paths: string[]] }>();
const existingPaths = computed(() => new Set(props.existing));
const available = computed(() => props.projects.filter((p) => !existingPaths.value.has(p.path)));
const selected = ref(new Set(available.value.map((p) => p.path)));
const allSelected = computed(
  () => !!available.value.length && available.value.every((p) => selected.value.has(p.path)),
);
const someSelected = computed(() => !!selected.value.size && !allSelected.value);
function toggle(path: string) {
  const next = new Set(selected.value);
  if (next.has(path)) next.delete(path);
  else next.add(path);
  selected.value = next;
}
function toggleAll() {
  selected.value = allSelected.value ? new Set() : new Set(available.value.map((p) => p.path));
}
function submit() {
  if (props.busy || !selected.value.size) return;
  emit(
    'confirm',
    available.value.filter((p) => selected.value.has(p.path)).map((p) => p.path),
  );
}
const modal = ref<HTMLElement | null>(null);
let previousFocus: HTMLElement | null = null;
function keydown(event: KeyboardEvent) {
  event.stopPropagation();
  if (event.key === 'Escape') {
    event.preventDefault();
    if (!props.busy) emit('cancel');
  }
  if (event.key !== 'Tab') return;
  const focusable = Array.from(
    modal.value?.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled)') ?? [],
  );
  const first = focusable[0];
  const last = focusable.at(-1);
  if (
    (event.shiftKey && document.activeElement === first) ||
    (!event.shiftKey && document.activeElement === last)
  ) {
    event.preventDefault();
    (event.shiftKey ? last : first)?.focus();
  }
}
onMounted(async () => {
  previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  await nextTick();
  modal.value?.querySelector<HTMLButtonElement>('.import-confirm')?.focus();
});
onUnmounted(() => {
  if (previousFocus?.isConnected) previousFocus.focus({ preventScroll: true });
});
</script>

<template>
  <div class="modal-backdrop" @click.self="!busy && emit('cancel')" @keydown="keydown">
    <section
      ref="modal"
      class="modal import-projects-dialog"
      role="dialog"
      aria-modal="true"
      aria-label="匯入 Git 專案"
    >
      <button
        class="icon-button modal-close"
        title="取消匯入"
        aria-label="取消匯入"
        :disabled="busy"
        @click="emit('cancel')"
      >
        <X :size="16" />
      </button>
      <h2>匯入 Git 專案</h2>
      <p>
        找到 {{ projects.length }} 個 Git 專案<template v-if="projects.length > available.length"
          >，其中 {{ projects.length - available.length }} 個已在清單中</template
        >。
      </p>
      <form @submit.prevent="submit">
        <label class="import-all"
          ><input
            type="checkbox"
            :checked="allSelected"
            :indeterminate="someSelected"
            :disabled="busy || !available.length"
            aria-label="全選"
            @change="toggleAll"
          />全選<span class="subtle">已選 {{ selected.size }} / {{ available.length }}</span></label
        >
        <ul class="import-list">
          <li v-for="project in projects" :key="project.path" :title="project.path">
            <label :class="{ added: existingPaths.has(project.path) }"
              ><input
                type="checkbox"
                :checked="existingPaths.has(project.path) || selected.has(project.path)"
                :disabled="busy || existingPaths.has(project.path)"
                :aria-label="project.name"
                @change="toggle(project.path)"
              /><span class="import-text"
                ><strong>{{ project.name }}</strong
                ><code>{{ project.path }}</code></span
              ><span v-if="existingPaths.has(project.path)" class="import-tag">已加入</span></label
            >
          </li>
        </ul>
        <div class="import-footer">
          <button
            class="primary-button import-confirm"
            type="submit"
            :disabled="busy || !selected.size"
          >
            {{ busy ? '正在匯入…' : `匯入 ${selected.size} 個專案` }}
          </button>
        </div>
      </form>
    </section>
  </div>
</template>

<style scoped>
.import-projects-dialog {
  width: min(560px, calc(100vw - 32px));
}
.import-footer {
  margin-top: 18px;
}
.import-confirm:disabled {
  opacity: 0.45;
  cursor: default;
}
.import-confirm:disabled:hover {
  background: #baa5f1;
  color: #241c36;
}
.import-all {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: calc(11px * var(--font-scale, 1));
}
.import-all .subtle {
  margin-left: auto;
}
.import-list {
  list-style: none;
  margin: 10px 0 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 46vh;
  overflow: auto;
}
.import-list label {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 7px 10px;
  border: 1px solid #2e303b;
  border-radius: 6px;
  cursor: pointer;
}
.import-list label:hover {
  background: #262a35;
}
.import-list label.added {
  cursor: default;
  opacity: 0.55;
}
.import-text {
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.import-text strong,
.import-text code {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.import-text code {
  color: #9298a8;
  font-size: calc(10.5px * var(--font-scale, 1));
}
.import-tag {
  margin-left: auto;
  flex-shrink: 0;
  color: #9298a8;
  font-size: calc(11px * var(--font-scale, 1));
}
</style>
