<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { ChevronLeft, ChevronRight, Download } from 'lucide-vue-next'
import { previewUrl } from '../../api/media'
import { useDialogsStore, type PreviewRequest } from '../../stores/dialogs'
import { useTransferStore } from '../../stores/transfer'
import { formatBytes } from '../../utils/format'
import { kindOf } from '../../utils/path'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: PreviewRequest }>()

const dialogs = useDialogsStore()
const transfer = useTransferStore()

/** 列表模式（图片时间线）：在一组条目内翻页；不传 list 时为单条目，行为与之前一致 */
const list = computed(() => props.req.list ?? null)
const count = computed(() => list.value?.length ?? 0)
const current = ref(props.req.index ?? 0)

/** 统一的预览条目：列表模式取当前项，单条目模式取 req */
const entry = computed(() => {
  if (list.value) {
    const i = Math.min(Math.max(current.value, 0), Math.max(count.value - 1, 0))
    const g = list.value[i]
    if (g) return { name: g.name, path: g.path, parent: g.parent, size: g.size, media: g.media }
  }
  return {
    name: props.req.item.name,
    path: props.req.path,
    parent: null,
    size: props.req.item.size,
    media: null,
  }
})

const kind = computed(() => {
  if (!list.value) return kindOf(props.req.item.name, props.req.item.kind)
  return entry.value.media === 'video' ? 'video' : 'image'
})
const url = computed(() => previewUrl(entry.value.path))
/** 当前位置（1 起），用于翻页指示 */
const position = computed(() => Math.min(Math.max(current.value, 0), Math.max(count.value - 1, 0)) + 1)

function step(delta: number) {
  if (!count.value) return
  const next = current.value + delta
  if (next >= 0 && next < count.value) current.value = next
}

function onKeydown(e: KeyboardEvent) {
  if (e.key === 'ArrowLeft') step(-1)
  else if (e.key === 'ArrowRight') step(1)
}

const textContent = ref<string | null>(null)
const textError = ref('')
const loadingText = ref(false)

const TEXT_MAX = 2 * 1024 * 1024

async function loadText() {
  if (kind.value !== 'text') return
  textContent.value = null
  textError.value = ''
  if (entry.value.size > TEXT_MAX) {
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
}

onMounted(() => {
  void loadText()
  // 翻页只在列表模式生效，监听全局方向键（GlassModal 已负责 Esc 关闭）
  if (list.value) window.addEventListener('keydown', onKeydown)
})
onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))

// 翻页后清掉上一张的加载错误，文本内容跟着换（列表全为图片/视频，文本分支仅兜底）
watch(() => entry.value.path, () => {
  textError.value = ''
  void loadText()
})

function download() {
  void transfer.createDownload(entry.value.path, entry.value.name)
}
</script>

<template>
  <GlassModal :open="true" :title="entry.name" wide @close="dialogs.close()">
    <div class="flex flex-col gap-3">
      <div class="flex items-center gap-2 text-xs text-faint">
        <span class="min-w-0 truncate">{{ formatBytes(entry.size) }} · {{ entry.parent ?? entry.path }}</span>
        <span v-if="count > 1" class="ml-auto shrink-0 tabular-nums">{{ position }} / {{ count }}</span>
      </div>

      <div class="relative flex min-h-40 items-center justify-center rounded-[0.625rem] bg-black/5 p-2 dark:bg-white/5">
        <!-- 图片 -->
        <img
          v-if="kind === 'image'"
          :key="entry.path"
          :src="url"
          :alt="entry.name"
          class="max-h-[64vh] max-w-full rounded-lg object-contain"
          @error="textError = '图片加载失败'"
        />

        <!-- 视频（后端带 Range 服务，可拖动）；翻页时按路径重建播放器 -->
        <video
          v-else-if="kind === 'video'"
          :key="entry.path"
          :src="url"
          controls
          autoplay
          class="max-h-[64vh] max-w-full rounded-lg"
        />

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

        <!-- 两侧翻页按钮（列表模式） -->
        <button
          v-if="count > 1"
          class="preview-nav left-1"
          title="上一项"
          @click="step(-1)"
        >
          <ChevronLeft :size="18" />
        </button>
        <button
          v-if="count > 1"
          class="preview-nav right-1"
          title="下一项"
          @click="step(1)"
        >
          <ChevronRight :size="18" />
        </button>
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

<style scoped>
.preview-nav {
  position: absolute;
  top: 50%;
  transform: translateY(-50%);
  display: flex;
  align-items: center;
  justify-content: center;
  width: 2.25rem;
  height: 2.25rem;
  border-radius: 999px;
  color: var(--color-base-content);
  background: color-mix(in srgb, var(--color-base-100) var(--app-glass-alpha, 80%), transparent);
  backdrop-filter: blur(var(--app-blur));
  box-shadow: var(--cirrus-shadow);
  transition: background-color 0.15s var(--cirrus-ease);
}
.preview-nav:hover {
  background: color-mix(in srgb, var(--color-base-100) var(--app-glass-strong-alpha, 88%), transparent);
}
.preview-nav:active {
  transform: translateY(-50%) scale(0.96);
}
</style>
