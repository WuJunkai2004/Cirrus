<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { FolderSync, Play, Plus } from 'lucide-vue-next'
import type { SyncPlan, SyncTaskView } from '../../api/types'
import { useDialogsStore } from '../../stores/dialogs'
import { useSyncTasksStore } from '../../stores/syncTasks'
import { useToastStore } from '../../stores/toast'
import GlassModal from '../common/GlassModal.vue'
import SyncPlanPreview from '../sync/SyncPlanPreview.vue'
import SyncTaskCard from '../sync/SyncTaskCard.vue'
import SyncTaskEditor from '../sync/SyncTaskEditor.vue'

const store = useSyncTasksStore()
const dialogs = useDialogsStore()
const toast = useToastStore()

/** null = 新建 */
const editing = ref<SyncTaskView | null>(null)
const editorOpen = ref(false)
/** 当前正在执行单卡操作的任务（立即同步 / 预览），避免并行操作 */
const busyId = ref<string | null>(null)
const previewState = ref<{ id: string; name: string; plan: SyncPlan } | null>(null)
const previewExecuting = ref(false)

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

const previewHasDelete = computed(
  () => previewState.value?.plan.actions.some((a) => a.action === 'delete') ?? false,
)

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
  <div class="h-full overflow-auto p-4">
    <div class="mx-auto max-w-4xl">
      <section class="cirrus-glass rounded-2xl p-5">
        <div class="flex items-center justify-between">
          <h2 class="flex items-center gap-2 text-sm font-semibold">
            <FolderSync :size="16" class="text-primary" />
            同步任务
          </h2>
          <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="openCreate">
            <Plus :size="14" />
            新建同步任务
          </button>
        </div>

        <div v-if="store.loading && !store.tasks.length" class="py-14 text-center text-xs text-faint">
          加载中…
        </div>
        <div v-else-if="!store.tasks.length" class="flex flex-col items-center gap-3 py-14 text-xs text-faint">
          <FolderSync :size="28" class="opacity-30" :stroke-width="1.4" />
          暂无同步任务
          <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="openCreate">
            <Plus :size="14" />
            新建同步任务
          </button>
        </div>
        <div v-else class="mt-3 flex flex-col gap-2">
          <SyncTaskCard
            v-for="t in store.tasks"
            :key="t.id"
            :task="t"
            :busy="busyId === t.id"
            @run="runTask(t)"
            @preview="previewTask(t)"
            @edit="openEdit(t)"
            @remove="removeTask(t)"
          />
        </div>
      </section>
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
  </div>
</template>
