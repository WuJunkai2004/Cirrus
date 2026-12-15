<script setup lang="ts">
import { ArrowLeftRight, CloudDownload, CloudUpload, FolderSync, X } from 'lucide-vue-next'
import { transferProgress, useTransferStore } from '../../stores/transfer'
import type { TransferTaskView } from '../../stores/transfer'
import { formatBytes, formatSpeed } from '../../utils/format'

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
</script>

<template>
  <div class="h-full overflow-auto p-4">
    <div class="mx-auto max-w-3xl">
      <section class="cirrus-glass rounded-2xl p-5">
        <div class="flex items-center justify-between">
          <h2 class="flex items-center gap-2 text-sm font-semibold">
            <ArrowLeftRight :size="16" class="text-primary" />
            传输任务
          </h2>
          <button class="btn btn-ghost btn-xs rounded-[0.625rem]" @click="transfer.clearFinished()">
            清空已完成
          </button>
        </div>

        <div v-if="!transfer.sortedTasks.length" class="flex flex-col items-center gap-2 py-14 text-xs text-faint">
          <ArrowLeftRight :size="28" class="opacity-30" :stroke-width="1.4" />
          暂无传输任务，上传 / 下载 / 同步的任务会显示在这里
        </div>

        <div v-else class="mt-3 flex flex-col gap-1">
          <div
            v-for="t in transfer.sortedTasks"
            :key="t.id"
            class="rounded-xl px-3 py-2 transition-colors duration-150 hover:bg-base-content/3"
          >
            <div class="flex items-center gap-2">
              <component :is="kindIcon(t.kind)" :size="16" class="shrink-0 text-primary" />
              <span class="min-w-0 flex-1 truncate text-sm" :title="t.name">{{ t.name }}</span>
              <span
                class="shrink-0 text-[11px]"
                :class="t.failed ? 'text-error' : t.done ? 'text-success' : t.cancelled ? 'text-faint' : 'text-dim'"
              >
                {{ t.done ? '已完成' : t.failed ? '失败' : t.cancelled ? '已取消' : '进行中' }}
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
                <div
                  class="h-full rounded-full transition-[width] duration-300"
                  :class="t.failed ? 'bg-error' : 'bg-primary'"
                  :style="{ width: `${prog(t).percent}%` }"
                />
              </div>
              <span class="w-10 shrink-0 text-right text-[11px] tabular-nums text-dim">
                {{ Math.round(prog(t).percent) }}%
              </span>
            </div>
            <div class="mt-0.5 flex items-center gap-3 text-[11px] text-faint">
              <span v-if="prog(t).show">{{ formatBytes(prog(t).processed) }} / {{ formatBytes(prog(t).total) }}</span>
              <span v-if="t.speed > 1" class="tabular-nums">{{ formatSpeed(t.speed) }}</span>
              <span v-if="t.error" class="truncate text-error">{{ t.error }}</span>
              <span v-if="t.done && t.note" class="truncate text-dim" :title="t.note">{{ t.note }}</span>
            </div>
          </div>
        </div>
      </section>
    </div>
  </div>
</template>
