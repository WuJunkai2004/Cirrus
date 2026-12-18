<script setup lang="ts">
import { computed, ref } from 'vue'
import { TriangleAlert } from 'lucide-vue-next'
import { uploadLocal } from '../../api/uploads'
import { useDialogsStore, type UploadLocalRequest } from '../../stores/dialogs'
import { useDirsStore } from '../../stores/dirs'
import { useTabsStore } from '../../stores/tabs'
import { useToastStore } from '../../stores/toast'
import { useTransferStore } from '../../stores/transfer'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: UploadLocalRequest }>()

const dialogs = useDialogsStore()
const dirs = useDirsStore()
const toast = useToastStore()
const tabs = useTabsStore()
const transfer = useTransferStore()

const busy = ref(false)

/** 本机路径末段（Windows 反斜杠 / POSIX 斜杠都认） */
function localName(p: string): string {
  return p.split(/[\\/]/).filter(Boolean).pop() ?? p
}

/** 展示名：单个显示名称，多个显示数量 */
const summary = computed(() =>
  props.req.localPaths.length === 1
    ? localName(props.req.localPaths[0])
    : `${props.req.localPaths.length} 个文件 / 文件夹`,
)

/** 与目标目录已有条目的同名冲突（对照前端目录缓存；无缓存视为无冲突） */
const conflicts = computed(() => {
  const items = dirs.get(props.req.remoteDir)
  if (!items) return []
  const names = new Set(items.map((i) => i.name))
  const hit = props.req.localPaths.map(localName).filter((n) => names.has(n))
  return Array.from(new Set(hit))
})

/** 冲突提示：最多列 5 个，其余用数量带过 */
const conflictText = computed(() =>
  conflicts.value.length > 5
    ? `${conflicts.value.slice(0, 5).join('、')} 等 ${conflicts.value.length} 项`
    : conflicts.value.join('、'),
)

/** 没有冲突的部分（「跳过已有的」只上传这些） */
const cleanPaths = computed(() => {
  if (!conflicts.value.length) return props.req.localPaths
  const hit = new Set(conflicts.value)
  return props.req.localPaths.filter((p) => !hit.has(localName(p)))
})

/** 逐个提交后端直读上传；拿到 task_id 就交给后端任务，「上传完成」提示与
 * 刷新由终态事件统一触发（多个任务同时完成也只提示 / 刷新一次） */
async function run(paths: string[], force: boolean) {
  busy.value = true
  let failed = 0
  let handover = 0
  for (const p of paths) {
    transfer.expectLocalUpload()
    try {
      const r = await uploadLocal(p, props.req.remoteDir, force)
      if (transfer.claimUploadTask(r.task_id ?? null)) handover += 1
      else transfer.releaseUploadSlot()
    } catch {
      transfer.releaseUploadSlot()
      failed += 1
    }
  }
  busy.value = false
  if (failed) toast.error(`${failed} 项提交失败`)
  if (!handover) {
    // 旧后端没回 task_id：保持原有的提交提示与立即刷新
    toast.success(
      paths.length === 1 ? `已提交本机上传：${localName(paths[0])}` : `已提交本机上传：${paths.length} 项`,
    )
    tabs.bumpRefresh()
  }
  // 收尾只关自己这一层（同 ConfirmDialog）
  dialogs.close(props.req)
}
</script>

<template>
  <GlassModal :open="true" title="上传本机文件" @close="dialogs.close()">
    <div class="flex flex-col gap-3">
      <div class="flex gap-3">
        <TriangleAlert :size="20" class="mt-0.5 shrink-0 text-warning" />
        <div class="text-sm leading-relaxed text-dim">
          后端将直接读取本机文件并上传到云端（单用户可信模型）。
        </div>
      </div>
      <div class="rounded-[0.625rem] bg-base-content/3 p-3 font-mono text-xs break-all">
        <div>上传内容：<span class="text-base-content">{{ summary }}</span></div>
        <div class="mt-1">上传到：<span class="text-base-content">{{ req.remoteDir }}</span></div>
      </div>
      <div v-if="conflicts.length" class="text-sm text-warning">
        目标目录已有同名项：{{ conflictText }}
      </div>
    </div>
    <template #footer>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" :disabled="busy" @click="dialogs.close()">
        取消
      </button>
      <template v-if="conflicts.length">
        <button
          v-if="cleanPaths.length"
          class="btn btn-sm rounded-[0.625rem]"
          :disabled="busy"
          @click="run(cleanPaths, false)"
        >
          跳过已有的
        </button>
        <button
          class="btn btn-primary btn-sm rounded-[0.625rem]"
          :disabled="busy"
          @click="run(req.localPaths, true)"
        >
          覆盖
        </button>
      </template>
      <button
        v-else
        class="btn btn-primary btn-sm rounded-[0.625rem]"
        :disabled="busy"
        @click="run(req.localPaths, false)"
      >
        上传
      </button>
    </template>
  </GlassModal>
</template>
