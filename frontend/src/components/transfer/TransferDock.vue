<script setup lang="ts">
import { ArrowLeftRight, ChevronDown, ChevronUp, CloudDownload, CloudUpload, FolderSync, X } from 'lucide-vue-next'
import { transferProgress, useTransferStore } from '../../stores/transfer'
import type { TransferTaskView } from '../../stores/transfer'
import { formatBytes, formatSpeed, percent } from '../../utils/format'

const transfer = useTransferStore()

/** 终态且无字节信息的任务不画进度条，避免显示成 0% */
function prog(t: TransferTaskView) {
  return transferProgress(t)
}

function kindIcon(kind: string) {
  if (kind === 'download') return CloudDownload
  if (kind === 'sync') return FolderSync
  return CloudUpload
}

function statusText(t: { done: boolean; failed: boolean; cancelled: boolean; status: string }): string {
  if (t.done) return '已完成'
  if (t.failed) return '失败'
  if (t.cancelled) return '已取消'
  return '进行中'
}
</script>

<template>
  <div class="fixed bottom-3 right-3 z-[60] flex flex-col items-end gap-2">
    <!-- 展开的任务列表 -->
    <Transition name="dock">
      <div v-if="transfer.expanded" class="cirrus-glass-strong flex max-h-96 w-[24rem] flex-col rounded-3xl">
        <div class="flex items-center justify-between px-4 pt-3 pb-2">
          <div class="flex items-center gap-2 text-sm font-semibold">
            传输任务
            <span v-if="transfer.activeCount" class="badge badge-primary badge-sm font-normal">
              {{ transfer.activeCount }} 个进行中
            </span>
          </div>
          <div class="flex items-center gap-0.5">
            <button class="icon-btn h-7 w-7" title="清空已完成" @click="transfer.clearFinished()">
              <X :size="14" />
            </button>
          </div>
        </div>

        <div class="min-h-0 flex-1 overflow-auto px-2 pb-2">
          <div v-if="!transfer.sortedTasks.length" class="px-3 py-8 text-center text-xs text-faint">暂无传输任务</div>
          <div
            v-for="t in transfer.sortedTasks"
            :key="t.id"
            class="rounded-xl px-2.5 py-2 transition-colors duration-150 hover:bg-base-content/3"
          >
            <div class="flex items-center gap-2">
              <component :is="kindIcon(t.kind)" :size="16" class="shrink-0 text-primary" />
              <span class="min-w-0 flex-1 truncate text-[13px]" :title="t.name">{{ t.name }}</span>
              <span class="shrink-0 text-[11px]" :class="t.failed ? 'text-error' : 'text-dim'">
                {{ statusText(t) }}
              </span>
              <button
                v-if="!t.done && !t.failed && !t.cancelled"
                class="icon-btn h-6 w-6"
                title="取消"
                @click="transfer.cancelTask(t.id)"
              >
                <X :size="13" />
              </button>
            </div>
            <div v-if="prog(t).show" class="mt-1 flex items-center gap-2">
              <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-base-content/8">
                <div v-if="prog(t).indeterminate" class="dock-indet h-full rounded-full bg-primary" />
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
            </div>
            <div class="mt-0.5 flex items-center gap-2 text-[11px] text-faint">
              <span v-if="prog(t).show && !prog(t).indeterminate">
                {{ formatBytes(prog(t).processed) }} / {{ formatBytes(prog(t).total) }}
              </span>
              <span v-if="t.speed > 1 && !prog(t).indeterminate">{{ formatSpeed(t.speed) }}</span>
              <span v-if="t.error" class="truncate text-error">{{ t.error }}</span>
              <span v-if="t.done && t.note" class="truncate text-dim" :title="t.note">{{ t.note }}</span>
            </div>
          </div>
        </div>
      </div>
    </Transition>

    <!-- 胶囊条 -->
    <button
      v-if="transfer.tasks.length || transfer.expanded"
      class="cirrus-glass-strong flex h-11 items-center gap-2 rounded-full py-2 pl-4 pr-3 shadow-lg"
      @click="transfer.expanded = !transfer.expanded"
    >
      <ArrowLeftRight :size="16" class="text-primary" />
      <span class="text-[13px] font-medium">
        {{ transfer.activeCount ? `${transfer.activeCount} 个任务` : '传输' }}
      </span>
      <div v-if="transfer.activeCount" class="h-1.5 w-20 overflow-hidden rounded-full bg-base-content/8">
        <!-- 没有任何确定量（全是不确定态的行：算哈希 / 后端总量未出）时画滑动小节——有事在做，但不显示假合计 -->
        <div v-if="transfer.overall.total <= 0" class="dock-indet h-full rounded-full bg-primary" />
        <div
          v-else
          class="h-full rounded-full bg-primary transition-[width] duration-300"
          :style="{ width: `${percent(transfer.overall.processed, transfer.overall.total)}%` }"
        />
      </div>
      <component :is="transfer.expanded ? ChevronDown : ChevronUp" :size="14" class="text-dim" />
    </button>
  </div>
</template>

<style scoped>
/* 不确定态进度条（算哈希期间）：与传输页同形态——一段主题色小节在轨道里巡游，
   不显示百分比与字节，也到不了 100% */
.dock-indet {
  width: 36%;
  animation: dock-indet-move 1.1s ease-in-out infinite;
}
@keyframes dock-indet-move {
  from {
    transform: translateX(-110%);
  }
  to {
    transform: translateX(300%);
  }
}
</style>
