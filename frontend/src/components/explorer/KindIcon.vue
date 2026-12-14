<script setup lang="ts">
import { computed, type Component } from 'vue'
import { File, FileAudio, FileImage, FileText, FileVideo, Folder } from 'lucide-vue-next'
import { kindOf } from '../../utils/path'

const props = defineProps<{
  name: string
  kind: string
  size?: number
  /** 覆盖颜色（仅文件夹生效，如颜色标签；CSS 颜色值） */
  color?: string | null
}>()

const kind = computed(() => kindOf(props.name, props.kind))

const icons: Record<string, Component> = {
  dir: Folder,
  image: FileImage,
  video: FileVideo,
  audio: FileAudio,
  text: FileText,
  file: File,
}
const iconColors: Record<string, string> = {
  dir: 'text-amber-400',
  image: 'text-sky-400',
  video: 'text-purple-400',
  audio: 'text-emerald-400',
  text: 'text-dim',
  file: 'text-faint',
}

const iconComponent = computed(() => icons[kind.value])
const iconClass = computed(() => iconColors[kind.value])
// 有色标签时用内联样式覆盖类颜色（仅文件夹；内联样式优先级更高）
const iconStyle = computed(() => {
  if (kind.value === 'dir' && props.color) return { color: props.color }
  return undefined
})
</script>

<template>
  <component :is="iconComponent" :size="size ?? 34" :stroke-width="1.4" :class="iconClass" :style="iconStyle" />
</template>
