<script setup lang="ts">
import { computed } from 'vue'
import type { SyncAction, SyncActionName, SyncPlan } from '../../api/types'
import { formatBytes } from '../../utils/format'

const props = defineProps<{ plan: SyncPlan }>()

const ACTION_LABEL: Record<SyncActionName, string> = {
  upload: '上传',
  download: '下载',
  create_dir: '新建目录',
  delete: '删除',
  skip: '跳过',
  conflict: '冲突',
}

const CHANGE_LABEL: Record<NonNullable<SyncAction['change']>, string> = {
  new: '新增',
  changed: '变化',
  verify: '核对',
}

type CountKey = 'upload' | 'download' | 'delete' | 'skip' | 'conflict'

const counts = computed(() => {
  const c: Record<CountKey, number> = { upload: 0, download: 0, delete: 0, skip: 0, conflict: 0 }
  for (const a of props.plan.actions) if (a.action in c) c[a.action as CountKey] += 1
  return c
})

/** 计数摘要（只显示非零项） */
const summary = computed(() =>
  (Object.entries(counts.value) as Array<[CountKey, number]>)
    .filter(([, n]) => n > 0)
    .map(([key, n]) => ({ key, label: ACTION_LABEL[key], n, danger: key === 'delete' || key === 'conflict' })),
)

function badgeClass(action: SyncActionName): string {
  if (action === 'delete') return 'badge-warning'
  if (action === 'conflict') return 'badge-error'
  if (action === 'skip') return 'badge-ghost text-faint'
  return 'badge-ghost'
}

function targetText(target?: 'local' | 'cloud'): string {
  return target === 'local' ? '本地' : target === 'cloud' ? '云端' : ''
}

/** 变更列：change 优先，conflict 显示原因，create_dir / delete 显示作用端 */
function changeText(a: SyncAction): string {
  if (a.change) return CHANGE_LABEL[a.change]
  if (a.reason) return a.reason
  return targetText(a.target) || '-'
}
</script>

<template>
  <div class="flex flex-col gap-3">
    <!-- 计数摘要 -->
    <div v-if="summary.length" class="flex flex-wrap items-center gap-1.5">
      <span
        v-for="s in summary"
        :key="s.key"
        class="badge badge-sm font-normal"
        :class="s.danger ? 'badge-warning' : 'badge-ghost'"
      >
        {{ s.label }} {{ s.n }}
      </span>
    </div>

    <div v-if="!plan.actions.length" class="py-8 text-center text-xs text-faint">没有变更</div>
    <div v-else class="max-h-72 min-h-0 overflow-auto rounded-[0.625rem] border border-base-border">
      <table class="table table-xs">
        <thead>
          <tr class="text-xs">
            <th>操作</th>
            <th>路径</th>
            <th class="text-right">大小</th>
            <th>变更</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="(a, i) in plan.actions" :key="i" :class="a.action === 'delete' ? 'text-warning' : undefined">
            <td>
              <span class="badge badge-sm font-normal" :class="badgeClass(a.action)">
                {{ ACTION_LABEL[a.action] }}
              </span>
            </td>
            <td class="max-w-64 truncate font-mono text-[11px]" :title="a.path">{{ a.path }}</td>
            <td class="text-right text-[11px] tabular-nums">{{ a.size != null ? formatBytes(a.size) : '-' }}</td>
            <td class="max-w-24 truncate text-[11px]" :title="changeText(a)">{{ changeText(a) }}</td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>
