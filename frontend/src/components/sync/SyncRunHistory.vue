<script setup lang="ts">
import type { SyncRunRecord } from '../../api/types'
import { formatShortTime } from '../../utils/format'

defineProps<{ runs: SyncRunRecord[]; loading?: boolean }>()

const statusText: Record<SyncRunRecord['status'], string> = {
  ok: '成功',
  partial: '部分失败',
  failed: '失败',
  skipped: '跳过',
}

const triggerText: Record<SyncRunRecord['trigger'], string> = {
  manual: '手动',
  schedule: '定时',
  watch: '监控',
}

function statusClass(status: SyncRunRecord['status']): string {
  if (status === 'ok') return 'text-success'
  if (status === 'skipped') return 'text-faint'
  return status === 'partial' ? 'text-warning' : 'text-error'
}

function durationText(ms: number): string {
  if (ms < 1000) return `${ms} ms`
  return `${(ms / 1000).toFixed(1)} 秒`
}
</script>

<template>
  <div class="sync-run-history min-h-0">
    <div v-if="loading" class="py-10 text-center text-xs text-faint">加载中…</div>
    <div v-else-if="!runs.length" class="py-10 text-center text-xs text-faint">暂无运行记录</div>
    <div v-else class="flex flex-col gap-2">
      <article v-for="run in runs" :key="run.id" data-sync-run class="rounded-lg border border-base-border px-3 py-2.5">
        <div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px] text-dim">
          <span class="font-medium" :class="statusClass(run.status)">{{ statusText[run.status] }}</span>
          <span>{{ triggerText[run.trigger] }}</span>
          <span>{{ formatShortTime(run.at) }}</span>
          <span>{{ durationText(run.duration_ms) }}</span>
        </div>
        <p v-if="run.message" class="mt-1 break-words text-[11px] text-error">{{ run.message }}</p>
        <div v-if="run.failures.length" class="mt-1.5 flex flex-col gap-1">
          <div
            v-for="failure in run.failures"
            :key="`${failure.path}-${failure.error}`"
            class="rounded bg-error/6 px-2 py-1 text-[11px]"
          >
            <span class="break-all font-mono text-dim">{{ failure.path }}</span>
            <span class="ml-2 break-words text-error">{{ failure.error }}</span>
            <span v-if="failure.retries" class="ml-2 text-faint">重试 {{ failure.retries }} 次</span>
          </div>
        </div>
        <div class="mt-1 flex flex-wrap gap-x-3 gap-y-0.5 text-[11px] text-faint">
          <span v-if="run.uploaded">上传 {{ run.uploaded }}</span>
          <span v-if="run.downloaded">下载 {{ run.downloaded }}</span>
          <span v-if="run.deleted">删除 {{ run.deleted }}</span>
          <span v-if="run.skipped">跳过 {{ run.skipped }}</span>
          <span v-if="run.failed">失败 {{ run.failed }}</span>
        </div>
      </article>
    </div>
  </div>
</template>
