<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { Download } from 'lucide-vue-next'
import { previewUrl } from '../../api/media'
import { useDialogsStore, type PreviewRequest } from '../../stores/dialogs'
import { useTransferStore } from '../../stores/transfer'
import { formatBytes } from '../../utils/format'
import { kindOf } from '../../utils/path'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: PreviewRequest }>()

const dialogs = useDialogsStore()
const transfer = useTransferStore()

const kind = computed(() => kindOf(props.req.item.name, props.req.item.kind))
const url = computed(() => previewUrl(props.req.path))

const textContent = ref<string | null>(null)
const textError = ref('')
const loadingText = ref(false)

const TEXT_MAX = 2 * 1024 * 1024

onMounted(async () => {
  if (kind.value !== 'text') return
  if (props.req.item.size > TEXT_MAX) {
    textError.value = '文件过大，请下载后查看'
    return
  }
  loadingText.value = true
  try {
    const res = await fetch(url.value)
    if (!res.ok) throw new Error(`HTTP ${res.status}`)
    textContent.value = await res.text()
  } catch (e) {
    textError.value = e instanceof Error ? e.message : '加载失败'
  } finally {
    loadingText.value = false
  }
})

function download() {
  void transfer.createDownload(props.req.path, props.req.item.name)
}
</script>

<template>
  <GlassModal :open="true" :title="req.item.name" wide @close="dialogs.close()">
    <div class="flex flex-col gap-3">
      <div class="text-xs text-faint">
        {{ formatBytes(req.item.size) }} · {{ req.path }}
      </div>

      <div class="flex min-h-40 items-center justify-center rounded-[0.625rem] bg-black/5 p-2 dark:bg-white/5">
        <!-- 图片 -->
        <img
          v-if="kind === 'image'"
          :src="url"
          :alt="req.item.name"
          class="max-h-[64vh] max-w-full rounded-lg object-contain"
          @error="textError = '图片加载失败'"
        />

        <!-- 视频（后端带 Range 服务，可拖动） -->
        <video v-else-if="kind === 'video'" :src="url" controls autoplay class="max-h-[64vh] max-w-full rounded-lg" />

        <!-- 音频 -->
        <audio v-else-if="kind === 'audio'" :src="url" controls class="w-full max-w-md" />

        <!-- 文本 -->
        <pre
          v-else-if="kind === 'text'"
          class="max-h-[60vh] w-full overflow-auto rounded-lg p-3 font-mono text-xs leading-5"
        >{{ textContent ?? (loadingText ? '加载中…' : textError) }}</pre>

        <!-- 其他类型：仅提供下载 -->
        <div v-else class="flex flex-col items-center gap-2 text-sm text-dim">
          <span>该类型暂不支持在线预览</span>
        </div>
      </div>

      <p v-if="textError && kind === 'image'" class="text-center text-xs text-error">{{ textError }}</p>
    </div>
    <template #footer>
      <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="download">
        <Download :size="14" />
        下载
      </button>
    </template>
  </GlassModal>
</template>
