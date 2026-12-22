<script setup lang="ts">
import { watch } from 'vue'
import { ArrowLeftRight, CloudDownload, CloudUpload, Eraser, FolderSync, X } from 'lucide-vue-next'
import { transferProgress, useTransferStore } from '../../stores/transfer'
import type { TransferTaskView } from '../../stores/transfer'
import { useUiStore } from '../../stores/ui'
import { formatBytes, formatSpeed } from '../../utils/format'

const transfer = useTransferStore()
const ui = useUiStore()

/** 横幅第 2 行的刷新按钮（所有页面同一组导航按钮）：重新拉一遍任务列表（重放不算实时，不弹提示） */
watch(
  () => ui.viewRefresh,
  () => void transfer.fetchInitial()
)

/** 终态且无字节信息的任务不画进度条，避免显示成 0% */
function prog(t: TransferTaskView) {
  return transferProgress(t)
}

function kindIcon(kind: string) {
  if (kind === 'download') return CloudDownload
  if (kind === 'sync') return FolderSync
  return CloudUpload
}

function statusText(t: TransferTaskView) {
  return t.done ? '已完成' : t.failed ? '失败' : t.cancelled ? '已取消' : '进行中'
}

function statusClass(t: TransferTaskView) {
  return t.failed ? 'text-error' : t.done ? 'text-success' : t.cancelled ? 'text-faint' : 'text-dim'
}

/** 名称下方的小字：失败原因 / 完成备注 */
function subText(t: TransferTaskView) {
  if (t.failed && t.error) return t.error
  if (t.done && t.note) return t.note
  return ''
}
</script>

<template>
  <div class="tf-wrap flex min-h-0 min-w-0 flex-1 flex-col">
    <!-- 页头（横幅第 2 行）：图标 + 标题 + 进行中数量 -->
    <Teleport to="[data-view-header-slot]">
      <div class="flex min-w-0 flex-1 items-center gap-2">
        <ArrowLeftRight :size="13" class="shrink-0 opacity-60" />
        <h2 class="text-[13px] font-medium">传输任务</h2>
        <span
          v-if="transfer.activeCount"
          class="rounded-full bg-primary/12 px-2 py-0.5 text-xs text-primary tabular-nums"
        >
          {{ transfer.activeCount }} 个进行中
        </span>
      </div>
    </Teleport>

    <!-- 命令栏（横幅第 3 行）：清空已完成 -->
    <Teleport to="[data-view-command-slot]">
      <button class="cb-btn" title="清空已完成" @click="transfer.clearFinished()">
        <Eraser :size="15" />
        <span class="cb-label">清空已完成</span>
      </button>
    </Teleport>

    <!-- 空态 -->
    <div
      v-if="!transfer.sortedTasks.length"
      class="flex flex-1 flex-col items-center justify-center gap-2 text-xs text-faint"
    >
      <ArrowLeftRight :size="28" class="opacity-30" :stroke-width="1.4" />
      暂无传输任务
    </div>

    <template v-else>
      <!-- 列头：滚动区外的固定行（与行共用 .tf-grid 列模板） -->
      <div
        data-transfer-head
        class="tf-grid mx-3 h-9 shrink-0 items-center border-b border-base-border px-2 text-xs text-faint"
      >
        <span class="truncate">名称</span>
        <span>进度</span>
        <span class="tf-col-size text-right">大小</span>
        <span class="tf-col-speed text-right">速度</span>
        <span>状态</span>
        <span />
      </div>

      <!-- 任务行 -->
      <div data-transfer-scroll class="min-h-0 flex-1 overflow-y-auto py-2">
        <div
          v-for="t in transfer.sortedTasks"
          :key="t.id"
          data-transfer-row
          class="tf-grid tf-row file-item mx-3 cursor-default items-center px-2 text-sm"
        >
          <!-- 名称（+ 失败原因 / 完成备注小字）。结构与回归探针耦合：名称 span 的上两级必须是行根 -->
          <div class="tf-name">
            <component :is="kindIcon(t.kind)" :size="15" class="tf-icon shrink-0 text-primary" />
            <span class="tf-name-text truncate" :title="t.name">{{ t.name }}</span>
            <span
              v-if="subText(t)"
              class="tf-sub truncate text-[11px]"
              :class="t.failed ? 'text-error' : 'text-dim'"
              :title="subText(t)"
            >
              {{ subText(t) }}
            </span>
          </div>

          <!-- 进度：终态且无字节信息不画条；算哈希的行画不确定态（条在动、无百分比无字节） -->
          <div class="flex min-w-0 items-center gap-2">
            <template v-if="prog(t).show">
              <div class="h-1.5 min-w-0 flex-1 overflow-hidden rounded-full bg-base-content/8">
                <div v-if="prog(t).indeterminate" class="tf-indet h-full rounded-full bg-primary" />
                <div
                  v-else
                  class="h-full rounded-full transition-[width] duration-300"
                  :class="t.failed ? 'bg-error' : 'bg-primary'"
                  :style="{ width: `${prog(t).percent}%` }"
                />
              </div>
              <span v-if="!prog(t).indeterminate" class="w-9 shrink-0 text-right text-[11px] tabular-nums text-dim">
                {{ Math.round(prog(t).percent) }}%
              </span>
            </template>
            <span v-else class="text-xs text-faint">—</span>
          </div>

          <!-- 大小（已传 / 总量） -->
          <div class="tf-col-size text-right text-xs text-dim tabular-nums">
            <span v-if="prog(t).show && !prog(t).indeterminate">
              {{ formatBytes(prog(t).processed) }} / {{ formatBytes(prog(t).total) }}
            </span>
            <span v-else class="text-faint">—</span>
          </div>

          <!-- 速度：不确定态的行没有可显示的量，速度一并隐藏 -->
          <div class="tf-col-speed text-right text-xs text-dim tabular-nums">
            <span v-if="t.speed > 1 && !prog(t).indeterminate">{{ formatSpeed(t.speed) }}</span>
            <span v-else class="text-faint">—</span>
          </div>

          <!-- 状态 -->
          <div class="text-xs" :class="statusClass(t)">
            {{ statusText(t) }}
          </div>

          <!-- 操作：仅进行中的任务可取消 -->
          <div class="flex justify-end">
            <button
              v-if="!t.done && !t.failed && !t.cancelled"
              class="icon-btn h-6 w-6"
              title="取消"
              @click="transfer.cancelTask(t.id)"
            >
              <X :size="13" />
            </button>
          </div>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
/* 表格的容器：列头与行的共同父级，窄容器时收次要列（列头在滚动区外也要跟着变） */
.tf-wrap {
  container-type: inline-size;
}

/* 表格列模板：列头 / 行共用同一套，保证六列左右边缘对齐 */
.tf-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 176px 112px 76px 56px 32px;
  column-gap: 0.75rem;
}
/* 内容区偏窄：先收「速度」 */
@container (max-width: 55rem) {
  .tf-grid {
    grid-template-columns: minmax(0, 1fr) 176px 112px 56px 32px;
  }
  .tf-col-speed {
    display: none;
  }
}
/* 更窄（如 900px 窗口、侧栏展开）：再收「大小」，进度列收窄，保住名称可读 */
@container (max-width: 43rem) {
  .tf-grid {
    grid-template-columns: minmax(0, 1fr) 150px 56px 32px;
  }
  .tf-col-size,
  .tf-col-speed {
    display: none;
  }
}

/* 行高 36px；带备注小字时自然增高 */
.tf-row {
  min-height: 36px;
}

/* 名称格：图标 + 名称一行，备注小字另起一行（与名称左缘对齐） */
.tf-name {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  grid-template-rows: auto auto;
  column-gap: 0.5rem;
  align-items: center;
  min-width: 0;
}
.tf-icon {
  grid-area: 1 / 1;
}
.tf-name-text {
  grid-area: 1 / 2;
}
.tf-sub {
  grid-area: 2 / 2;
  font-weight: 400;
}

/* 不确定态进度条（算哈希期间）：一段主题色小节在轨道里巡游——原生 progress 无值时的
   形态，与骨架屏的 shimmer 同属「进行中」的表现；不显示百分比与字节，也到不了 100% */
.tf-indet {
  width: 36%;
  animation: tf-indet-move 1.1s ease-in-out infinite;
}
@keyframes tf-indet-move {
  from {
    transform: translateX(-110%);
  }
  to {
    transform: translateX(300%);
  }
}
</style>
