<script setup lang="ts">
import { ref } from 'vue'

const props = defineProps<{
  dir: 'h' | 'v'
}>()

const ratio = defineModel<number>({ required: true })
const dragging = ref(false)
const el = ref<HTMLElement | null>(null)

function onPointerDown(e: PointerEvent) {
  dragging.value = true
  ;(e.target as HTMLElement).setPointerCapture(e.pointerId)
  e.preventDefault()
}
function onPointerMove(e: PointerEvent) {
  if (!dragging.value) return
  const parent = el.value?.parentElement
  if (!parent) return
  const rect = parent.getBoundingClientRect()
  const raw =
    props.dir === 'h' ? (e.clientX - rect.left) / rect.width : (e.clientY - rect.top) / rect.height
  ratio.value = Math.min(0.8, Math.max(0.2, raw))
}
function onPointerUp(e: PointerEvent) {
  dragging.value = false
  ;(e.target as HTMLElement).releasePointerCapture?.(e.pointerId)
}
</script>

<template>
  <div
    ref="el"
    class="group relative z-10 shrink-0"
    :class="dir === 'h' ? 'w-2 cursor-col-resize' : 'h-2 cursor-row-resize'"
    @pointerdown="onPointerDown"
    @pointermove="onPointerMove"
    @pointerup="onPointerUp"
    @pointercancel="onPointerUp"
  >
    <div
      class="absolute rounded-full transition-colors duration-200"
      :class="
        dir === 'h'
          ? 'bottom-2 top-2 left-1/2 w-[3px] -translate-x-1/2'
          : 'left-2 right-2 top-1/2 h-[3px] -translate-y-1/2'
      "
      :style="{
        background: dragging
          ? 'color-mix(in srgb, var(--color-primary) 60%, transparent)'
          : 'color-mix(in srgb, var(--color-base-content) 8%, transparent)',
      }"
    />
  </div>
</template>
