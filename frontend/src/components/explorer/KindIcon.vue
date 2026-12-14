<script setup lang="ts">
import { computed, type Component } from 'vue'
import { File, FileAudio, FileImage, FileText, FileVideo, Folder } from 'lucide-vue-next'
import { kindOf } from '../../utils/path'

const props = defineProps<{
  name: string
  kind: string
  size?: number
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
</script>

<template>
  <component :is="iconComponent" :size="size ?? 34" :stroke-width="1.4" :class="iconClass" />
</template>
