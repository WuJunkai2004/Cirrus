<script setup lang="ts">
import { computed } from 'vue'
import {
  ArrowLeft,
  ArrowRight,
  Check,
  Cloud,
  CloudDownload,
  CloudUpload,
  Eye,
  HardDrive,
  History,
  Info,
  Pencil,
  Play,
  Trash2,
  TriangleAlert,
} from 'lucide-vue-next'
import type { SyncRunSummary, SyncTaskView } from '../../api/types'
import { useSyncTasksStore } from '../../stores/syncTasks'
import { useTransferStore, type TransferTaskView } from '../../stores/transfer'
import { formatBytes, formatShortTime, percent } from '../../utils/format'

const props = defineProps<{ task: SyncTaskView; busy?: boolean }>()
const emit = defineEmits<{ run: []; preview: []; history: []; edit: []; remove: [] }>()

const transfer = useTransferStore()
const syncTasks = useSyncTasksStore()

const dirIcon = computed(() => (props.task.direction === 'download' ? CloudDownload : CloudUpload))

/** 名称留空时用云端目录名兜底 */
const displayName = computed(
  () => props.task.name || props.task.cloud_dir.split(/[\\/]/).filter(Boolean).pop() || props.task.cloud_dir
)

/** 最近一次 run / execute 的传输任务（未终态才有进度） */
const progress = computed<TransferTaskView | null>(() => {
  const tid = syncTasks.activeRuns[props.task.id]
  if (!tid) return null
  const t = transfer.tasks.find((x) => x.id === tid)
  return t && !t.done && !t.failed && !t.cancelled ? t : null
})

const running = computed(() => !!progress.value || props.task.running)

const scheduleText = computed(() => {
  const s = props.task.schedule
  if (s.type === 'interval') return `每隔 ${s.minutes} 分钟`
  if (s.type === 'daily') return `每天 ${s.time}`
  return ''
})

function runStatusIcon(status: SyncRunSummary['status']) {
  if (status === 'ok') return Check
  if (status === 'skipped') return Info
  return TriangleAlert
}

function runStatusClass(status: SyncRunSummary['status']): string {
  if (status === 'ok') return 'text-success'
  if (status === 'skipped') return 'text-faint'
  return status === 'partial' ? 'text-warning' : 'text-error'
}
</script>

<template>
  <div data-sync-card class="rounded-xl border border-base-border px-4 py-3">
    <!-- 名称 + 操作 -->
    <div class="flex items-center gap-2">
      <component :is="dirIcon" :size="16" class="shrink-0 text-primary" />
      <span class="min-w-0 flex-1 truncate text-sm font-medium" :title="task.name">{{ displayName }}</span>
      <div class="flex shrink-0 items-center gap-0.5">
        <button
          class="icon-btn h-7 w-7 disabled:pointer-events-none disabled:opacity-40"
          title="立即同步"
          :disabled="busy || running"
          @click="emit('run')"
        >
          <Play :size="14" />
        </button>
        <button
          class="icon-btn h-7 w-7 disabled:pointer-events-none disabled:opacity-40"
          title="预览"
          :disabled="busy"
          @click="emit('preview')"
        >
          <Eye :size="14" />
        </button>
        <button
          class="icon-btn h-7 w-7 disabled:pointer-events-none disabled:opacity-40"
          title="运行历史"
          :disabled="busy"
          @click="emit('history')"
        >
          <History :size="14" />
        </button>
        <button
          class="icon-btn h-7 w-7 disabled:pointer-events-none disabled:opacity-40"
          title="编辑"
          :disabled="busy"
          @click="emit('edit')"
        >
          <Pencil :size="14" />
        </button>
        <button
          class="icon-btn h-7 w-7 disabled:pointer-events-none disabled:opacity-40"
          title="删除"
          :disabled="busy"
          @click="emit('remove')"
        >
          <Trash2 :size="14" />
        </button>
      </div>
    </div>

    <!-- 路径（按方向排列：本地 → 云端 / 云端 → 本地） -->
    <div class="mt-1 flex items-center gap-1.5 text-[11px] text-dim">
      <template v-if="task.direction === 'download'">
        <Cloud :size="12" class="shrink-0 text-faint" />
        <span class="min-w-0 truncate font-mono" :title="task.cloud_dir">{{ task.cloud_dir }}</span>
        <ArrowLeft :size="12" class="shrink-0 text-faint" />
        <HardDrive :size="12" class="shrink-0 text-faint" />
        <span class="min-w-0 truncate font-mono" :title="task.local_dir">{{ task.local_dir }}</span>
      </template>
      <template v-else>
        <HardDrive :size="12" class="shrink-0 text-faint" />
        <span class="min-w-0 truncate font-mono" :title="task.local_dir">{{ task.local_dir }}</span>
        <ArrowRight :size="12" class="shrink-0 text-faint" />
        <Cloud :size="12" class="shrink-0 text-faint" />
        <span class="min-w-0 truncate font-mono" :title="task.cloud_dir">{{ task.cloud_dir }}</span>
      </template>
    </div>

    <!-- 状态行 -->
    <div v-if="running" class="mt-2">
      <div v-if="progress" class="flex items-center gap-2">
        <div class="h-1.5 min-w-0 flex-1 overflow-hidden rounded-full bg-base-content/8">
          <div
            class="h-full rounded-full bg-primary transition-[width] duration-300"
            :style="{ width: `${percent(progress.processed, progress.total)}%` }"
          />
        </div>
        <span class="shrink-0 text-[11px] tabular-nums text-dim">
          {{ formatBytes(progress.processed) }} / {{ formatBytes(progress.total) }}
        </span>
      </div>
      <span v-else class="loading loading-spinner loading-xs text-primary" />
    </div>
    <div v-else class="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px] text-faint">
      <template v-if="task.last_run">
        <span class="flex min-w-0 items-center gap-1" :class="runStatusClass(task.last_run.status)">
          <component :is="runStatusIcon(task.last_run.status)" :size="13" class="shrink-0" />
          <span v-if="task.last_run.message" class="min-w-0 max-w-56 truncate" :title="task.last_run.message">
            {{ task.last_run.message }}
          </span>
        </span>
        <span>上次：{{ formatShortTime(task.last_run.at) }}</span>
      </template>
      <span v-else-if="task.last_error" class="min-w-0 truncate text-error" :title="task.last_error">
        {{ task.last_error }}
      </span>
      <span v-if="task.next_run">下次：{{ formatShortTime(task.next_run) }}</span>
      <span v-if="scheduleText">{{ scheduleText }}</span>
    </div>
  </div>
</template>
