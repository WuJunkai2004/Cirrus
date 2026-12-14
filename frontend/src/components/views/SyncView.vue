<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { FolderSync, Play, ListTree } from 'lucide-vue-next'
import { syncApi } from '../../api/sync'
import type { SyncEndpointType, SyncPlan } from '../../api/types'
import { useDialogsStore } from '../../stores/dialogs'
import { useToastStore } from '../../stores/toast'
import { useTransferStore } from '../../stores/transfer'
import { formatBytes } from '../../utils/format'

const dialogs = useDialogsStore()
const toast = useToastStore()
const transfer = useTransferStore()

const sourceType = ref<SyncEndpointType>('cloud')
const sourcePath = ref('/')
const destType = ref<SyncEndpointType>('local')
const destPath = ref('')

const recursive = ref(true)
const del = ref(false)
const dryRun = ref(false)
const exclude = ref('')

const plan = ref<SyncPlan | null>(null)
const planning = ref(false)
const executing = ref(false)

const progress = computed(() =>
  transfer.syncState && plan.value && transfer.syncState.planId === plan.value.plan_id
    ? transfer.syncState
    : null,
)

watch(progress, (p) => {
  if (!p) return
  const s = p.status.toLowerCase()
  if (s === 'completed' || s === 'done' || s === 'finished' || s === 'success') {
    toast.success('同步执行完成')
    executing.value = false
  } else if (s === 'failed' || s === 'error') {
    toast.error(`同步失败：${p.error ?? '未知错误'}`)
    executing.value = false
  }
})

function pickPath(side: 'source' | 'dest') {
  const type = side === 'source' ? sourceType : destType
  if (type.value !== 'cloud') {
    toast.info('本地路径请直接输入（如 D:\\data 或 /home/user/data）')
    return
  }
  dialogs.open({
    kind: 'picker',
    title: side === 'source' ? '选择同步源（云端）' : '选择同步目标（云端）',
    mode: 'pick',
    initial: side === 'source' ? sourcePath.value : destPath.value,
    submit: (dir) => {
      if (side === 'source') sourcePath.value = dir
      else destPath.value = dir
    },
  })
}

function parseExclude(): string[] {
  return exclude.value
    .split(/[,;\s]+/)
    .map((s) => s.trim())
    .filter(Boolean)
}

async function makePlan() {
  if (!sourcePath.value.trim() || !destPath.value.trim()) {
    toast.warning('请填写源与目标路径')
    return
  }
  planning.value = true
  plan.value = null
  try {
    plan.value = await syncApi.plan({
      source: { type: sourceType.value, path: sourcePath.value.trim() },
      dest: { type: destType.value, path: destPath.value.trim() },
      options: {
        recursive: recursive.value,
        delete: del.value,
        dry_run: dryRun.value,
        exclude: parseExclude(),
      },
    })
    toast.success(`计划已生成：${plan.value.actions.length} 个操作`)
  } catch {
    /* toast 已由 client 处理 */
  } finally {
    planning.value = false
  }
}

async function execute() {
  if (!plan.value) return
  executing.value = true
  transfer.startSync(plan.value.plan_id)
  try {
    await syncApi.execute(plan.value.plan_id)
    toast.info('同步任务已提交，进度见下方 / 传输面板')
  } catch {
    executing.value = false
  }
}
</script>

<template>
  <div class="h-full overflow-auto p-4">
    <div class="mx-auto grid max-w-4xl grid-cols-1 gap-4 lg:grid-cols-2">
      <!-- 配置 -->
      <section class="glass h-fit rounded-2xl p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold">
          <FolderSync :size="16" class="text-primary" />
          同步配置
        </h2>

        <div class="mt-4 space-y-4">
          <div>
            <div class="text-xs text-dim">同步源</div>
            <div class="mt-1 flex gap-1.5">
              <div class="join">
                <button
                  class="btn btn-xs join-item rounded-l-[0.625rem]"
                  :class="sourceType === 'cloud' ? 'btn-primary' : 'btn-ghost'"
                  @click="sourceType = 'cloud'"
                >
                  云端
                </button>
                <button
                  class="btn btn-xs join-item rounded-r-[0.625rem]"
                  :class="sourceType === 'local' ? 'btn-primary' : 'btn-ghost'"
                  @click="sourceType = 'local'"
                >
                  本地
                </button>
              </div>
              <input
                v-model="sourcePath"
                class="input input-sm h-7 min-h-0 flex-1 rounded-[0.625rem] font-mono text-xs"
                :placeholder="sourceType === 'cloud' ? '/文档/备份' : 'D:\\data'"
              />
              <button class="icon-btn h-7 w-7" title="浏览" @click="pickPath('source')">
                <ListTree :size="15" />
              </button>
            </div>
          </div>

          <div>
            <div class="text-xs text-dim">同步目标</div>
            <div class="mt-1 flex gap-1.5">
              <div class="join">
                <button
                  class="btn btn-xs join-item rounded-l-[0.625rem]"
                  :class="destType === 'cloud' ? 'btn-primary' : 'btn-ghost'"
                  @click="destType = 'cloud'"
                >
                  云端
                </button>
                <button
                  class="btn btn-xs join-item rounded-r-[0.625rem]"
                  :class="destType === 'local' ? 'btn-primary' : 'btn-ghost'"
                  @click="destType = 'local'"
                >
                  本地
                </button>
              </div>
              <input
                v-model="destPath"
                class="input input-sm h-7 min-h-0 flex-1 rounded-[0.625rem] font-mono text-xs"
                :placeholder="destType === 'cloud' ? '/备份' : 'E:\\backup'"
              />
              <button class="icon-btn h-7 w-7" title="浏览" @click="pickPath('dest')">
                <ListTree :size="15" />
              </button>
            </div>
          </div>

          <div class="flex flex-wrap gap-x-5 gap-y-2 text-xs">
            <label class="flex cursor-pointer items-center gap-2">
              <input v-model="recursive" type="checkbox" class="checkbox checkbox-sm checkbox-primary" />
              递归子目录
            </label>
            <label class="flex cursor-pointer items-center gap-2">
              <input v-model="del" type="checkbox" class="checkbox checkbox-sm checkbox-error" />
              删除多余项（镜像）
            </label>
            <label class="flex cursor-pointer items-center gap-2">
              <input v-model="dryRun" type="checkbox" class="checkbox checkbox-sm checkbox-primary" />
              演练模式（不实际执行）
            </label>
          </div>

          <div>
            <div class="text-xs text-dim">排除规则（逗号或空格分隔，如 *.tmp .git）</div>
            <input
              v-model="exclude"
              class="input input-sm mt-1 h-7 min-h-0 w-full rounded-[0.625rem] font-mono text-xs"
              placeholder="*.tmp, .git, Thumbs.db"
            />
          </div>

          <button
            class="btn btn-primary btn-sm w-full rounded-[0.625rem]"
            :disabled="planning"
            @click="makePlan"
          >
            预览计划
          </button>
        </div>
      </section>

      <!-- 计划 + 执行 -->
      <section class="glass h-fit rounded-2xl p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold">
          <ListTree :size="16" class="text-primary" />
          执行计划
          <span v-if="plan" class="badge badge-sm badge-primary font-normal">{{ plan.actions.length }} 个操作</span>
          <span v-if="plan?.actions.length && dryRun" class="badge badge-sm badge-warning font-normal">演练</span>
        </h2>

        <div v-if="!plan" class="py-10 text-center text-xs text-faint">
          填写配置后点击「预览计划」
        </div>
        <template v-else>
          <div class="mt-3 max-h-72 min-h-0 overflow-auto rounded-[0.625rem] border border-base-border">
            <table class="table table-xs">
              <thead>
                <tr class="text-xs">
                  <th>操作</th>
                  <th>源</th>
                  <th>目标</th>
                  <th class="text-right">大小</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="(a, i) in plan.actions" :key="i">
                  <td>
                    <span
                      class="badge badge-sm font-normal"
                      :class="{
                        'badge-success': a.action.includes('copy') || a.action.includes('upload'),
                        'badge-warning': a.action.includes('delete'),
                        'badge-ghost': true,
                      }"
                    >
                      {{ a.action }}
                    </span>
                  </td>
                  <td class="max-w-40 truncate font-mono text-[11px]" :title="a.source">{{ a.source ?? '-' }}</td>
                  <td class="max-w-40 truncate font-mono text-[11px]" :title="a.dest">{{ a.dest ?? '-' }}</td>
                  <td class="text-right text-[11px] tabular-nums">{{ a.size != null ? formatBytes(a.size) : '-' }}</td>
                </tr>
              </tbody>
            </table>
          </div>

          <!-- 执行进度（SSE） -->
          <div v-if="progress" class="mt-3 rounded-xl bg-base-content/3 p-3">
            <div class="flex items-center justify-between text-xs text-dim">
              <span>{{ progress.status }}</span>
              <span class="tabular-nums">
                {{ formatBytes(progress.processed) }} / {{ formatBytes(progress.total) }}
              </span>
            </div>
            <div class="mt-1.5 h-1.5 overflow-hidden rounded-full bg-base-content/8">
              <div
                class="h-full rounded-full bg-primary transition-[width] duration-300"
                :style="{
                  width: `${progress.total ? Math.min(100, (progress.processed / progress.total) * 100) : 0}%`,
                }"
              />
            </div>
          </div>

          <button
            class="btn btn-primary btn-sm mt-3 w-full rounded-[0.625rem]"
            :disabled="executing || dryRun"
            :title="dryRun ? '演练模式不执行' : undefined"
            @click="execute"
          >
            <Play :size="14" />
            {{ executing ? '执行中…' : '执行' }}
          </button>
        </template>
      </section>
    </div>
  </div>
</template>
