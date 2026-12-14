<script setup lang="ts">
import { computed } from 'vue'
import { Copy } from 'lucide-vue-next'
import { useDialogsStore, type PropsRequest } from '../../stores/dialogs'
import { useToastStore } from '../../stores/toast'
import { formatBytes, formatTime } from '../../utils/format'
import { kindOf, parentPath } from '../../utils/path'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: PropsRequest }>()

const dialogs = useDialogsStore()
const toast = useToastStore()

const kind = computed(() => kindOf(props.req.item.name, props.req.item.kind))

const typeLabel = computed(() => {
  const names: Record<string, string> = {
    dir: '文件夹',
    image: '图片',
    video: '视频',
    audio: '音频',
    text: '文本',
    file: '文件',
  }
  return names[kind.value] ?? '文件'
})

async function copyPath() {
  try {
    await navigator.clipboard.writeText(props.req.path)
    toast.success('路径已复制')
  } catch {
    toast.error('复制失败')
  }
}
</script>

<template>
  <GlassModal :open="true" title="属性" @close="dialogs.close()">
    <div class="grid grid-cols-[64px_minmax(0,1fr)] items-baseline gap-x-3 gap-y-2.5 text-sm">
      <span class="text-dim">名称</span>
      <span class="break-all">{{ req.item.name }}</span>
      <span class="text-dim">类型</span>
      <span>{{ typeLabel }}</span>
      <span class="text-dim">大小</span>
      <span class="tabular-nums">{{ kind === 'dir' ? '—' : formatBytes(req.item.size) }}</span>
      <span class="text-dim">修改时间</span>
      <span class="tabular-nums">{{ formatTime(req.item.modified) }}</span>
      <span class="text-dim">所在路径</span>
      <span class="break-all text-dim">{{ parentPath(req.path) }}</span>
    </div>
    <template #footer>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="copyPath">
        <Copy :size="14" />
        复制路径
      </button>
      <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="dialogs.close()">关闭</button>
    </template>
  </GlassModal>
</template>
