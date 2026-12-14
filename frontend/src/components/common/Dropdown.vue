<script setup lang="ts">
import { nextTick, ref } from 'vue'
import { onClickOutside } from '@vueuse/core'

const props = defineProps<{
  /** 面板对齐方向 */
  align?: 'left' | 'right'
  /** 面板最小宽度（tailwind 类） */
  panelClass?: string
}>()

const open = ref(false)
const root = ref<HTMLElement | null>(null)
const panel = ref<HTMLElement | null>(null)
/** Teleport 到 body 后用 fixed 定位，避免被工具条等 overflow 容器裁剪 */
const panelStyle = ref<Record<string, string>>({})

async function toggle() {
  open.value = !open.value
  if (open.value) {
    await nextTick()
    place()
  }
}
function close() {
  open.value = false
}

function place() {
  const anchor = root.value?.firstElementChild as HTMLElement | null
  const el = panel.value
  if (!anchor || !el) return
  const r = anchor.getBoundingClientRect()
  let top = r.bottom + 4
  if (top + el.offsetHeight > window.innerHeight - 8) {
    top = Math.max(8, r.top - el.offsetHeight - 4)
  }
  const style: Record<string, string> = { top: `${top}px` }
  if (props.align === 'right') {
    style.right = `${Math.max(8, window.innerWidth - r.right)}px`
  } else {
    style.left = `${r.left}px`
  }
  panelStyle.value = style
}

// 面板已 Teleport 到 body，需排除在 outside 判定外
onClickOutside(root, close, { ignore: [panel] })
window.addEventListener('resize', close)

defineExpose({ close })
</script>

<template>
  <div ref="root" class="relative">
    <div @click="toggle()">
      <slot name="trigger" :open="open" :toggle="toggle" />
    </div>
    <Teleport to="body">
      <Transition name="menu">
        <div
          v-if="open"
          ref="panel"
          class="cirrus-glass-strong fixed z-[70] rounded-xl p-1.5"
          :class="[panelClass ?? 'min-w-44']"
          :style="panelStyle"
          @click="close()"
        >
          <slot />
        </div>
      </Transition>
    </Teleport>
  </div>
</template>
