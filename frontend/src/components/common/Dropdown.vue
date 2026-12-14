<script setup lang="ts">
import { ref } from 'vue'
import { onClickOutside } from '@vueuse/core'

defineProps<{
  /** 面板对齐方向 */
  align?: 'left' | 'right'
  /** 面板最小宽度（tailwind 类） */
  panelClass?: string
}>()

const open = ref(false)
const root = ref<HTMLElement | null>(null)

function toggle() {
  open.value = !open.value
}
function close() {
  open.value = false
}

onClickOutside(root, () => {
  open.value = false
})

defineExpose({ close })
</script>

<template>
  <div ref="root" class="relative">
    <div @click="toggle()">
      <slot name="trigger" :open="open" :toggle="toggle" />
    </div>
    <Transition name="menu">
      <div
        v-if="open"
        class="glass-strong absolute z-50 mt-1 rounded-xl p-1.5"
        :class="[align === 'right' ? 'right-0' : 'left-0', panelClass ?? 'min-w-44']"
        @click="close()"
      >
        <slot />
      </div>
    </Transition>
  </div>
</template>
