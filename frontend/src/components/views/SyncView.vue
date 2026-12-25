<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { FolderSync, Play, Plus } from 'lucide-vue-next'
import type { SyncPlan, SyncRunRecord, SyncTaskView } from '../../api/types'
import { useDialogsStore } from '../../stores/dialogs'
import { useSyncTasksStore } from '../../stores/syncTasks'
import { useToastStore } from '../../stores/toast'
import { useUiStore } from '../../stores/ui'
import GlassModal from '../common/GlassModal.vue'
import SyncPlanPreview from '../sync/SyncPlanPreview.vue'
import SyncRunHistory from '../sync/SyncRunHistory.vue'
import SyncTaskCard from '../sync/SyncTaskCard.vue'
import SyncTaskEditor from '../sync/SyncTaskEditor.vue'

const store = useSyncTasksStore()
const dialogs = useDialogsStore()
const toast = useToastStore()
const ui = useUiStore()

/** 横幅第 2 行的刷新按钮（所有页面同一组导航按钮）：每按一次重新拉一遍任务列表 */
watch(
  () => ui.viewRefresh,
  () => void store.load()
)

/** null = 新建 */
const editing = ref<SyncTaskView | null>(null)
const editorOpen = ref(false)
/** 当前正在执行单卡操作的任务（立即同步 / 预览），避免并行操作 */
const busyId = ref<string | null>(null)
const previewState = ref<{ id: string; name: string; plan: SyncPlan } | null>(null)
const previewExecuting = ref(false)
const historyTask = ref<SyncTaskView | null>(null)
const historyRuns = ref<SyncRunRecord[]>([])
const historyLoading = ref(false)

onMounted(() => {
  void store.load()
})

function openCreate() {
  editing.value = null
  editorOpen.value = true
}

function openEdit(t: SyncTaskView) {
  editing.value = t
  editorOpen.value = true
}

async function runTask(t: SyncTaskView) {
  if (busyId.value) return
  busyId.value = t.id
  const tid = await store.run(t.id)
  if (tid) toast.info('同步已开始')
  busyId.value = null
}

async function previewTask(t: SyncTaskView) {
  if (busyId.value) return
  busyId.value = t.id
  const plan = await store.preview(t.id)
  if (plan) previewState.value = { id: t.id, name: t.name, plan }
  busyId.value = null
}

async function openHistory(t: SyncTaskView) {
  historyTask.value = t
  historyLoading.value = true
  historyRuns.value = await store.history(t.id)
  historyLoading.value = false
}

function removeTask(t: SyncTaskView) {
  dialogs.open({
    kind: 'confirm',
    title: '删除同步任务',
    message: `删除「${t.name || t.cloud_dir}」？`,
    danger: true,
    confirmText: '删除',
    submit: async () => {
      if (await store.remove(t.id)) toast.success('已删除')
    },
  })
}

const previewHasDelete = computed(() => previewState.value?.plan.actions.some((a) => a.action === 'delete') ?? false)

async function executePreview() {
  const p = previewState.value
  if (!p || previewExecuting.value) return
  previewExecuting.value = true
  const tid = await store.executePlan(p.id, p.plan.plan_id)
  if (tid) {
    toast.info('同步已开始')
    previewState.value = null
  }
  previewExecuting.value = false
}
</script>

<template>
  <div class="flex min-h-0 min-w-0 flex-1 flex-col">
    <!-- 页头（横幅第 2 行）：图标 + 标题 -->
    <Teleport to="[data-view-header-slot]">
      <div class="flex min-w-0 flex-1 items-center gap-2">
        <FolderSync :size="13" class="shrink-0 opacity-60" />
        <h2 class="text-[13px] font-medium">同步任务</h2>
      </div>
    </Teleport>

    <!-- 命令栏（横幅第 3 行）：新建同步任务 -->
    <Teleport to="[data-view-command-slot]">
      <button class="cb-btn" title="新建同步任务" @click="openCreate">
        <Plus :size="15" />
        <span class="cb-label">新建同步任务</span>
      </button>
    </Teleport>

    <!-- 任务卡两列平铺，整个区域滚动 -->
    <div class="sync-scroll min-h-0 flex-1 overflow-y-auto">
      <div v-if="store.loading && !store.tasks.length" class="py-14 text-center text-xs text-faint">加载中…</div>
      <div v-else-if="!store.tasks.length" class="flex flex-col items-center gap-3 py-14 text-xs text-faint">
        <FolderSync :size="28" class="opacity-30" :stroke-width="1.4" />
        暂无同步任务
        <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="openCreate">
          <Plus :size="14" />
          新建同步任务
        </button>
      </div>
      <div v-else class="sync-grid">
        <SyncTaskCard
          v-for="t in store.tasks"
          :key="t.id"
          :task="t"
          :busy="busyId === t.id"
          @run="runTask(t)"
          @preview="previewTask(t)"
          @history="openHistory(t)"
          @edit="openEdit(t)"
          @remove="removeTask(t)"
        />
      </div>
    </div>

    <!-- 任务编辑 -->
    <SyncTaskEditor :open="editorOpen" :task="editing" @close="editorOpen = false" />

    <!-- 卡片上的预览 -->
    <GlassModal :open="!!previewState" :title="previewState?.name || '预览'" @close="previewState = null">
      <SyncPlanPreview v-if="previewState" :plan="previewState.plan" />
      <template #footer>
        <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="previewState = null">关闭</button>
        <button
          class="btn btn-sm rounded-[0.625rem]"
          :class="previewHasDelete ? 'btn-error' : 'btn-primary'"
          :disabled="!previewState || previewExecuting"
          @click="executePreview"
        >
          <span v-if="previewExecuting" class="loading loading-spinner loading-xs" />
          <Play v-else :size="14" />
          执行
        </button>
      </template>
    </GlassModal>

    <!-- 卡片上的运行历史 -->
    <GlassModal
      :open="!!historyTask"
      :title="historyTask ? `运行历史 · ${historyTask.name || historyTask.cloud_dir}` : '运行历史'"
      @close="historyTask = null"
    >
      <SyncRunHistory :runs="historyRuns" :loading="historyLoading" />
      <template #footer>
        <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="historyTask = null">关闭</button>
      </template>
    </GlassModal>
  </div>
</template>

<style scoped>
/* 滚动区兼任容器查询的容器：内容区窄于 56rem 时任务卡折成一列 */
.sync-scroll {
  container-type: inline-size;
}

/* 任务卡两列等宽平铺；区域内边距与卡片间距各 8px */
.sync-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 0.5rem;
  align-items: start;
  padding: 0.5rem;
}
@container (max-width: 56rem) {
  .sync-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
