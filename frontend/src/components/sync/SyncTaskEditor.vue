<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ArrowLeft, CloudDownload, CloudUpload, FolderOpen, ListTree, Play } from 'lucide-vue-next'
import { pickLocalFolder } from '../../api/dialog'
import type { SyncDirection, SyncPlan, SyncScheduleView, SyncTaskDefInput, SyncTaskView } from '../../api/types'
import { useDialogsStore } from '../../stores/dialogs'
import { useSyncTasksStore } from '../../stores/syncTasks'
import { useToastStore } from '../../stores/toast'
import { isRemoteSession } from '../../utils/remote'
import GlassModal from '../common/GlassModal.vue'
import SyncPlanPreview from './SyncPlanPreview.vue'

const props = defineProps<{ open: boolean; task: SyncTaskView | null }>()
const emit = defineEmits<{ close: [] }>()

const dialogs = useDialogsStore()
const toast = useToastStore()
const store = useSyncTasksStore()

const name = ref('')
const direction = ref<SyncDirection>('upload')
const localDir = ref('')
const cloudDir = ref('')
const recursive = ref(true)
const del = ref(false)
const exclude = ref('')
const scheduleType = ref<'manual' | 'interval' | 'daily'>('manual')
const intervalText = ref('30')
const dailyTime = ref('08:00')
const watchDir = ref(false)

// 预览状态：mode = plan 时展示计划，返回表单即作废旧计划
const mode = ref<'form' | 'plan'>('form')
const savedTask = ref<SyncTaskView | null>(null)
const plan = ref<SyncPlan | null>(null)
const saving = ref(false)
const previewing = ref(false)
const executing = ref(false)

/** 自动执行永不删除：非手动调度或开了文件夹监控时置灰 */
const delLocked = computed(() => scheduleType.value !== 'manual' || (direction.value === 'upload' && watchDir.value))

const modalTitle = computed(() => (props.task ? '编辑同步任务' : '新建同步任务'))
const previewHasDelete = computed(() => plan.value?.actions.some((a) => a.action === 'delete') ?? false)

watch(
  () => props.open,
  (open) => {
    if (!open) return
    const t = props.task
    name.value = t?.name ?? ''
    direction.value = t?.direction ?? 'upload'
    localDir.value = t?.local_dir ?? ''
    cloudDir.value = t?.cloud_dir ?? ''
    recursive.value = t?.recursive ?? true
    del.value = t?.delete ?? false
    exclude.value = (t?.exclude ?? []).join(', ')
    const s = t?.schedule
    scheduleType.value = s?.type ?? 'manual'
    if (s?.type === 'interval') intervalText.value = String(s.minutes)
    if (s?.type === 'daily') dailyTime.value = s.time
    watchDir.value = t?.watch ?? false
    mode.value = 'form'
    savedTask.value = null
    plan.value = null
  }
)

function setDirection(d: SyncDirection) {
  direction.value = d
  if (d === 'download') watchDir.value = false
}

async function chooseLocal() {
  try {
    const dir = await pickLocalFolder({ title: '选择本地文件夹', dir: localDir.value || undefined })
    if (dir) localDir.value = dir
  } catch {
    /* toast 已由 client 处理 */
  }
}

function browseCloud() {
  dialogs.open({
    kind: 'picker',
    title: '选择云端文件夹',
    initial: cloudDir.value || '/',
    submit: (dir) => {
      cloudDir.value = dir
    },
  })
}

function parseExclude(): string[] {
  return exclude.value
    .split(/[,;\s]+/)
    .map((s) => s.trim())
    .filter(Boolean)
}

function buildDef(): SyncTaskDefInput {
  let schedule: SyncScheduleView = { type: 'manual' }
  if (scheduleType.value === 'interval') {
    schedule = { type: 'interval', minutes: Math.max(5, Math.floor(Number(intervalText.value) || 5)) }
  } else if (scheduleType.value === 'daily' && dailyTime.value) {
    schedule = { type: 'daily', time: dailyTime.value }
  }
  return {
    name: name.value.trim(),
    direction: direction.value,
    local_dir: localDir.value.trim(),
    cloud_dir: cloudDir.value.trim(),
    recursive: recursive.value,
    delete: del.value,
    exclude: parseExclude(),
    schedule,
    watch: direction.value === 'upload' && watchDir.value,
  }
}

/** 校验 + 保存（新建或编辑）；失败返回 null（原因已由 client 弹 toast / 本地提示） */
async function persist(): Promise<SyncTaskView | null> {
  if (!localDir.value.trim()) {
    toast.warning('请填写本地文件夹')
    return null
  }
  if (!cloudDir.value.trim()) {
    toast.warning('请填写云端文件夹')
    return null
  }
  if (scheduleType.value === 'daily' && !dailyTime.value) {
    toast.warning('请选择时间')
    return null
  }
  const def = buildDef()
  const t = props.task ? await store.update(props.task.id, def) : await store.create(def)
  if (t) savedTask.value = t
  return t
}

async function save() {
  if (saving.value || previewing.value) return
  saving.value = true
  try {
    const t = await persist()
    if (t) emit('close')
  } finally {
    saving.value = false
  }
}

async function preview() {
  if (previewing.value || saving.value) return
  previewing.value = true
  try {
    const t = await persist()
    if (!t) return
    const p = await store.preview(t.id)
    if (!p) return
    plan.value = p
    mode.value = 'plan'
  } finally {
    previewing.value = false
  }
}

function backToForm() {
  // 用户可能再改配置，旧 plan_id 作废
  mode.value = 'form'
  plan.value = null
}

async function executePlan() {
  if (!savedTask.value || !plan.value || executing.value) return
  executing.value = true
  try {
    const tid = await store.executePlan(savedTask.value.id, plan.value.plan_id)
    if (tid) emit('close')
  } finally {
    executing.value = false
  }
}
</script>

<template>
  <GlassModal :open="open" :title="mode === 'plan' ? '预览' : modalTitle" @close="emit('close')">
    <!-- 表单 -->
    <div v-if="mode === 'form'" class="flex flex-col gap-4">
      <!-- 方向 -->
      <div>
        <div class="text-xs text-dim">方向</div>
        <div class="join mt-1">
          <button
            class="btn btn-sm join-item rounded-l-[0.625rem]"
            :class="direction === 'upload' ? 'btn-primary' : 'btn-ghost'"
            @click="setDirection('upload')"
          >
            <CloudUpload :size="14" />
            上传到云盘
          </button>
          <button
            class="btn btn-sm join-item rounded-r-[0.625rem]"
            :class="direction === 'download' ? 'btn-primary' : 'btn-ghost'"
            @click="setDirection('download')"
          >
            <CloudDownload :size="14" />
            下载到本地
          </button>
        </div>
      </div>

      <!-- 名称（留空由后端生成） -->
      <div>
        <div class="text-xs text-dim">名称</div>
        <input v-model="name" class="input input-sm mt-1 h-7 min-h-0 w-full rounded-[0.625rem] text-xs" />
      </div>

      <!-- 本地文件夹 -->
      <div>
        <div class="text-xs text-dim">本地文件夹</div>
        <div class="mt-1 flex gap-1.5">
          <input
            v-model="localDir"
            class="input input-sm h-7 min-h-0 flex-1 rounded-[0.625rem] font-mono text-xs"
            placeholder="D:\data"
          />
          <!-- 「选择」弹的是运行 Cirrus 那台电脑的系统对话框，远程会话里不出现；路径仍可手输 -->
          <button
            v-if="!isRemoteSession"
            class="btn btn-ghost btn-sm h-7 min-h-0 rounded-[0.625rem] px-2"
            @click="chooseLocal"
          >
            <FolderOpen :size="14" />
            选择
          </button>
        </div>
      </div>

      <!-- 云端文件夹 -->
      <div>
        <div class="text-xs text-dim">云端文件夹</div>
        <div class="mt-1 flex gap-1.5">
          <input
            v-model="cloudDir"
            class="input input-sm h-7 min-h-0 flex-1 rounded-[0.625rem] font-mono text-xs"
            placeholder="/备份"
          />
          <button class="btn btn-ghost btn-sm h-7 min-h-0 rounded-[0.625rem] px-2" @click="browseCloud">
            <ListTree :size="14" />
            浏览
          </button>
        </div>
      </div>

      <!-- 选项 -->
      <div class="flex flex-wrap gap-x-5 gap-y-2 text-xs">
        <label class="flex cursor-pointer items-center gap-2">
          <input v-model="recursive" type="checkbox" class="checkbox checkbox-sm checkbox-primary" />
          递归子目录
        </label>
        <label class="flex items-center gap-2" :class="delLocked ? 'cursor-not-allowed opacity-50' : 'cursor-pointer'">
          <input v-model="del" type="checkbox" class="checkbox checkbox-sm checkbox-error" :disabled="delLocked" />
          删除多余项
        </label>
      </div>
      <div>
        <div class="text-xs text-dim">排除规则</div>
        <input
          v-model="exclude"
          class="input input-sm mt-1 h-7 min-h-0 w-full rounded-[0.625rem] font-mono text-xs"
          placeholder="*.tmp, .git, Thumbs.db"
        />
      </div>

      <!-- 自动同步 -->
      <div>
        <div class="text-xs text-dim">自动同步</div>
        <div class="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1.5">
          <div class="join">
            <button
              class="btn btn-xs join-item rounded-l-[0.625rem]"
              :class="scheduleType === 'manual' ? 'btn-primary' : 'btn-ghost'"
              @click="scheduleType = 'manual'"
            >
              手动
            </button>
            <button
              class="btn btn-xs join-item"
              :class="scheduleType === 'interval' ? 'btn-primary' : 'btn-ghost'"
              @click="scheduleType = 'interval'"
            >
              间隔
            </button>
            <button
              class="btn btn-xs join-item rounded-r-[0.625rem]"
              :class="scheduleType === 'daily' ? 'btn-primary' : 'btn-ghost'"
              @click="scheduleType = 'daily'"
            >
              每天
            </button>
          </div>
          <label v-if="scheduleType === 'interval'" class="flex items-center gap-1 text-xs text-dim">
            <input
              v-model="intervalText"
              type="number"
              min="5"
              class="input input-sm h-7 min-h-0 w-16 rounded-[0.625rem] tabular-nums"
            />
            分钟
          </label>
          <input
            v-if="scheduleType === 'daily'"
            v-model="dailyTime"
            type="time"
            class="input input-sm h-7 min-h-0 w-28 rounded-[0.625rem] tabular-nums"
          />
          <label v-if="direction === 'upload'" class="flex cursor-pointer items-center gap-2 text-xs">
            <input v-model="watchDir" type="checkbox" class="checkbox checkbox-sm checkbox-primary" />
            文件夹变化时自动同步
          </label>
        </div>
      </div>
    </div>

    <!-- 预览 -->
    <SyncPlanPreview v-else-if="plan" :plan="plan" />

    <template #footer>
      <template v-if="mode === 'form'">
        <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="emit('close')">取消</button>
        <button class="btn btn-ghost btn-sm rounded-[0.625rem]" :disabled="previewing || saving" @click="preview">
          <span v-if="previewing" class="loading loading-spinner loading-xs" />
          预览
        </button>
        <button class="btn btn-primary btn-sm rounded-[0.625rem]" :disabled="saving || previewing" @click="save">
          <span v-if="saving" class="loading loading-spinner loading-xs" />
          保存
        </button>
      </template>
      <template v-else>
        <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="backToForm">
          <ArrowLeft :size="14" />
          返回
        </button>
        <button
          class="btn btn-sm rounded-[0.625rem]"
          :class="previewHasDelete ? 'btn-error' : 'btn-primary'"
          :disabled="executing"
          @click="executePlan"
        >
          <span v-if="executing" class="loading loading-spinner loading-xs" />
          <Play v-else :size="14" />
          执行
        </button>
      </template>
    </template>
  </GlassModal>
</template>
