<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import { Check, CloudUpload, Trash2, X } from 'lucide-vue-next';
import { api } from './api';
import MarkdownContent from './MarkdownContent.vue';
import MarkdownPreview from './MarkdownPreview.vue';
import type { Commit, CommitOperation, GitRequest, RemoteTag, Snapshot } from './types';

const props = defineProps<{
  operation: CommitOperation;
  commit: Commit;
  snapshot: Snapshot;
  expectedHead: string;
  expectedBranch: string;
  busy: boolean;
  operate: (request: GitRequest) => Promise<boolean>;
}>();
const emit = defineEmits<{ close: [] }>();
const modal = ref<HTMLElement | null>(null);
const name = ref('');
const annotation = ref('');
const deletingRemote = props.operation === 'deleteRemoteTag';
const needsRemote = deletingRemote || props.operation === 'pushTag';
const needsTag = needsRemote || props.operation === 'deleteTag';
const localTags =
  needsTag && !deletingRemote
    ? (props.snapshot.rows.find((row) => row.commit?.oid === props.commit.oid)?.tags ?? [])
    : [];
const remotes = props.snapshot.remotes ?? [];
const selectedRemote = ref(needsRemote && remotes.length === 1 ? remotes[0].name : '');
const remoteTags = ref<RemoteTag[]>([]);
const remoteTagLoading = ref(false);
const remoteTagError = ref('');
const refreshRemoteTags = ref(0);
const tags = computed(() => (deletingRemote ? remoteTags.value.map((tag) => tag.name) : localTags));
const selectedTag = ref(localTags.length === 1 ? localTags[0] : '');
if (deletingRemote) {
  watch(
    [selectedRemote, refreshRemoteTags],
    async ([remote], _, onCleanup) => {
      let current = true;
      onCleanup(() => {
        current = false;
      });
      selectedTag.value = '';
      remoteTags.value = [];
      remoteTagError.value = '';
      remoteTagLoading.value = !!remote;
      if (!remote) return;
      try {
        const result = await api.remoteTags(props.snapshot.project.path, remote, props.commit.oid);
        if (!current) return;
        remoteTags.value = result;
        if (result.length === 1) selectedTag.value = result[0].name;
      } catch (error) {
        if (current) remoteTagError.value = String(error);
      } finally {
        if (current) remoteTagLoading.value = false;
      }
    },
    { immediate: true },
  );
}
const checkout = ref(false);
const currentBranchLabel = computed(() =>
  props.expectedBranch === 'HEAD'
    ? 'Detached HEAD'
    : props.expectedBranch.replace(/^refs\/heads\//, ''),
);
const mergeSource = computed(() => {
  const matching = props.snapshot.branches.filter((b) => b.oid === props.commit.oid);
  const local = matching.filter((b) => !b.isRemote);
  return (local.length ? local : matching).map((b) => b.name).join('、') || props.commit.shortId;
});
const mainline = ref(1);
const mode = ref(props.operation === 'reset' ? 'soft' : 'auto');
const titles: Record<CommitOperation, string> = {
  addTag: '新增 Tag',
  deleteTag: '刪除本機 Tag',
  pushTag: '推送 Tag',
  deleteRemoteTag: '刪除遠端 Tag',
  createBranch: '建立分支',
  cherryPick: 'Cherry-pick',
  revert: 'Revert',
  merge: '合併至目前分支',
  rebase: 'Rebase 目前分支',
  reset: 'Reset 目前分支',
};
const title = computed(() => titles[props.operation]);
const description = computed(() => {
  switch (props.operation) {
    case 'addTag':
      return '註解留空會建立輕量 Tag，填寫註解會建立附註 Tag。';
    case 'deleteTag':
      return '只會刪除本機的 Tag。';
    case 'pushTag':
      return '只會推送所選的本機 Tag。同名 Tag 已在遠端指向其他物件時，推送會失敗。';
    case 'deleteRemoteTag':
      return '只會刪除所選遠端儲存庫上的 Tag。';
    case 'createBranch':
      return '從此 commit 建立本機分支。';
    case 'cherryPick':
      return '將此 commit 的變更套用到目前分支，產生新的提交。';
    case 'revert':
      return '建立一筆新的提交，反向套用此 commit 的變更。';
    case 'merge':
      return '將選取的 commit 合併進目前分支。請先 Checkout 到接收變更的分支，再選擇來源 commit。';
    case 'rebase':
      return '將目前分支的提交重新套用到此 commit 上，會重寫提交 hash。';
    case 'reset':
      return mode.value === 'hard'
        ? 'Hard Reset 會移動目前分支，捨棄已追蹤檔案的未提交變更，也可能移除阻擋還原的未追蹤檔案。'
        : mode.value === 'mixed'
          ? 'Mixed Reset 會移動目前分支並取消暫存，保留工作目錄內容。'
          : 'Soft Reset 只移動目前分支，保留暫存區與工作目錄內容。';
  }
});
const needsName = computed(() => ['addTag', 'createBranch'].includes(props.operation));
const needsMainline = computed(
  () => ['cherryPick', 'revert'].includes(props.operation) && props.commit.parents.length > 1,
);
const available = computed(
  () =>
    !props.busy &&
    (!needsName.value || !!name.value.trim()) &&
    (!needsRemote || (!!selectedRemote.value && !remoteTagLoading.value)) &&
    (!needsTag || tags.value.includes(selectedTag.value)),
);
function close() {
  if (!props.busy) emit('close');
}
function keydown(event: KeyboardEvent) {
  event.stopPropagation();
  if (event.key === 'Escape') {
    event.preventDefault();
    close();
  }
  if (event.key !== 'Tab') return;
  const items = Array.from(
    modal.value?.querySelectorAll<HTMLElement>(
      'button:not(:disabled), input:not(:disabled), textarea:not(:disabled), select:not(:disabled)',
    ) ?? [],
  );
  const first = items[0];
  const last = items.at(-1);
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last?.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first?.focus();
  }
}
async function submit() {
  if (!available.value) return;
  const request: GitRequest = {
    operation: props.operation,
    oid: props.commit.oid,
    expectedHead: props.expectedHead,
    expectedBranch: props.expectedBranch,
  };
  if (props.operation === 'addTag') {
    request.tag = name.value.trim();
    request.message = annotation.value.trim();
  }
  if (needsTag) request.tag = selectedTag.value;
  if (needsRemote) request.remote = selectedRemote.value;
  if (deletingRemote) {
    request.expectedRemoteOid = remoteTags.value.find((tag) => tag.name === selectedTag.value)?.oid;
  }
  if (props.operation === 'createBranch') {
    request.branch = name.value.trim();
    request.checkout = checkout.value;
  }
  if (needsMainline.value) request.mainline = mainline.value;
  if (props.operation === 'reset' || props.operation === 'merge') request.mode = mode.value;
  if (await props.operate(request)) emit('close');
  else if (deletingRemote) refreshRemoteTags.value++;
}
let previousFocus: HTMLElement | null = null;
onMounted(async () => {
  previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  await nextTick();
  modal.value?.querySelector<HTMLElement>('input, select, button[type="submit"]')?.focus();
});
onUnmounted(() => {
  if (previousFocus?.isConnected) previousFocus.focus({ preventScroll: true });
});
</script>

<template>
  <div class="modal-backdrop" @click.self="close" @keydown="keydown">
    <section
      ref="modal"
      class="modal commit-action-dialog"
      role="dialog"
      aria-modal="true"
      :aria-label="title"
    >
      <button
        class="icon-button modal-close"
        title="取消操作"
        aria-label="取消操作"
        :disabled="busy"
        @click="close"
      >
        <X :size="16" />
      </button>
      <h2>{{ title }}</h2>
      <div class="action-target">
        <code>{{ commit.shortId }}</code
        ><MarkdownContent tag="strong" inline :content="commit.message" />
      </div>
      <p class="subtle">目前位置：{{ currentBranchLabel }} · {{ expectedHead.slice(0, 7) }}</p>
      <p v-if="operation === 'merge'" class="action-target">
        合併方向：{{ mergeSource }} → {{ currentBranchLabel }}
      </p>
      <p :class="operation === 'reset' && mode === 'hard' ? 'minus' : ''">{{ description }}</p>
      <form @submit.prevent="submit">
        <template v-if="needsName">
          <label for="action-name">{{ operation === 'addTag' ? 'Tag 名稱' : '分支名稱' }}</label>
          <input
            id="action-name"
            v-model="name"
            class="modal-input"
            :disabled="busy"
            :placeholder="operation === 'addTag' ? 'v1.0.0' : 'feature/new-branch'"
            required
          />
        </template>
        <template v-if="operation === 'addTag'">
          <label for="tag-annotation">Tag 註解（可留空）</label
          ><textarea id="tag-annotation" v-model="annotation" rows="3" :disabled="busy" />
          <MarkdownPreview :content="annotation" />
        </template>
        <template v-if="needsRemote">
          <label for="tag-remote">遠端儲存庫</label>
          <select id="tag-remote" v-model="selectedRemote" :disabled="busy" required>
            <option value="" disabled>請選擇遠端</option>
            <option v-for="remote in remotes" :key="remote.name" :value="remote.name">
              {{ remote.name }}
            </option>
          </select>
        </template>
        <template v-if="needsTag && (!deletingRemote || tags.length)">
          <label for="action-tag">{{
            operation === 'pushTag' ? '要推送的 Tag' : '要刪除的 Tag'
          }}</label>
          <select id="action-tag" v-model="selectedTag" :disabled="busy" required>
            <option value="" disabled>請選擇 Tag</option>
            <option v-for="tag in tags" :key="tag" :value="tag">{{ tag }}</option>
          </select>
        </template>
        <p v-if="remoteTagLoading" class="subtle" role="status">正在查詢遠端 Tag…</p>
        <template v-else-if="remoteTagError">
          <p role="alert">{{ remoteTagError }}</p>
          <button class="soft-button" type="button" :disabled="busy" @click="refreshRemoteTags++">
            重新查詢
          </button>
        </template>
        <p
          v-else-if="deletingRemote && selectedRemote && !tags.length"
          class="subtle"
          role="status"
        >
          此遠端沒有指向這筆 commit 的 Tag。
        </p>
        <label v-if="operation === 'createBranch'" class="action-checkbox"
          ><input v-model="checkout" type="checkbox" :disabled="busy" />建立後切換至此分支</label
        >
        <template v-if="needsMainline">
          <label for="mainline-parent">主線父 commit</label>
          <select id="mainline-parent" v-model.number="mainline" :disabled="busy">
            <option v-for="(parent, i) in commit.parents" :key="parent" :value="i + 1">
              {{ i + 1 }} · {{ parent.slice(0, 7) }}
            </option>
          </select>
        </template>
        <template v-if="operation === 'reset'">
          <label for="reset-mode">Reset 模式</label
          ><select id="reset-mode" v-model="mode" :disabled="busy">
            <option value="soft">Soft · 保留暫存與檔案</option>
            <option value="mixed">Mixed · 取消暫存，保留檔案</option>
            <option value="hard">Hard · 捨棄未提交變更</option>
          </select>
        </template>
        <template v-if="operation === 'merge'">
          <label for="merge-mode">Merge 模式</label
          ><select id="merge-mode" v-model="mode" :disabled="busy">
            <option value="auto">自動 · 可快轉時快轉</option>
            <option value="noFf">建立合併提交（No FF）</option>
            <option value="ffOnly">只允許快轉（FF Only）</option>
          </select>
        </template>
        <div class="action-dialog-footer">
          <span v-if="busy" class="subtle" role="status">正在執行…</span
          ><button
            class="soft-button icon-button git-icon-action"
            type="submit"
            :disabled="!available"
            :title="`執行 ${title}`"
            :aria-label="`執行 ${title}`"
          >
            <Trash2 v-if="operation === 'deleteTag' || deletingRemote" :size="18" />
            <CloudUpload v-else-if="operation === 'pushTag'" :size="18" />
            <Check v-else :size="18" />
          </button>
        </div>
      </form>
    </section>
  </div>
</template>
