<script setup lang="ts">
import { nextTick, reactive, ref, watch, onMounted, onBeforeUnmount } from 'vue'
import { useContextMenuStore } from '../../stores/context'
import type { MenuItem } from '../../utils/menu'

const ctx = useContextMenuStore()
const panel = ref<HTMLElement | null>(null)
const pos = reactive({ x: 0, y: 0 })

watch(
  () => ctx.open,
  async (open) => {
    if (open) {
      pos.x = ctx.x
      pos.y = ctx.y
      await nextTick()
      clamp()
    }
  },
)

function clamp() {
  const el = panel.value
  if (!el) return
  const r = el.getBoundingClientRect()
  pos.x = Math.max(8, Math.min(pos.x, window.innerWidth - r.width - 8))
  pos.y = Math.max(8, Math.min(pos.y, window.innerHeight - r.height - 8))
}

function run(item: MenuItem) {
  ctx.hide()
  item.action?.()
}

function onPointerDown(e: PointerEvent) {
  if (!ctx.open) return
  if (panel.value && e.target instanceof Node && panel.value.contains(e.target)) return
  ctx.hide()
}
function onKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape' && ctx.open) ctx.hide()
}
function onHide() {
  if (ctx.open) ctx.hide()
}

onMounted(() => {
  window.addEventListener('pointerdown', onPointerDown, true)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('resize', onHide)
  window.addEventListener('blur', onHide)
  window.addEventListener('scroll', onHide, true)
})
onBeforeUnmount(() => {
  window.removeEventListener('pointerdown', onPointerDown, true)
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('resize', onHide)
  window.removeEventListener('blur', onHide)
  window.removeEventListener('scroll', onHide, true)
})
</script>

<template>
  <Teleport to="body">
    <Transition name="menu">
      <div
        v-if="ctx.open"
        ref="panel"
        class="glass-strong fixed z-[80] min-w-44 rounded-xl p-1.5"
        :style="{ left: `${pos.x}px`, top: `${pos.y}px` }"
      >
        <template v-for="(item, i) in ctx.items" :key="i">
          <div v-if="item.divider" class="menu-divider" />
          <button
            v-else
            class="menu-item"
            :class="{ danger: item.danger }"
            :disabled="item.disabled"
            @click.stop="run(item)"
          >
            <component :is="item.icon" v-if="item.icon" :size="16" class="shrink-0 opacity-70" />
            <span>{{ item.label }}</span>
          </button>
        </template>
      </div>
    </Transition>
  </Teleport>
</template>
