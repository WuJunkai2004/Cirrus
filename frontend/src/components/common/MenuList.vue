<script setup lang="ts">
import { Check, ChevronRight } from 'lucide-vue-next'
import type { MenuItem, MenuSwatch } from '../../utils/menu'

defineProps<{
  items: MenuItem[]
  /** 菜单层级（顶层 0，子菜单 1……），悬停/点击事件上报给 ContextMenu 定位浮层 */
  depth: number
}>()

const emit = defineEmits<{
  hover: [item: MenuItem, depth: number, el: HTMLElement]
  run: [item: MenuItem]
  swatch: [item: MenuItem, sw: MenuSwatch]
}>()

function onEnter(e: MouseEvent, item: MenuItem, depth: number) {
  emit('hover', item, depth, e.currentTarget as HTMLElement)
}

function onClick(e: MouseEvent, item: MenuItem, depth: number) {
  // 带子菜单的项：点击只负责展开（悬停通常已展开），不执行动作
  if (item.children?.length) {
    onEnter(e, item, depth)
    return
  }
  emit('run', item)
}
</script>

<template>
  <template v-for="(item, i) in items" :key="i">
    <div v-if="item.divider" class="menu-divider" />
    <!-- 一行色板：首项为「无颜色」，点击回调 onSwatch -->
    <div
      v-else-if="item.swatches"
      class="menu-item cursor-default"
      :title="item.label"
      @mouseenter="onEnter($event, item, depth)"
    >
      <span class="menu-icon" />
      <span class="menu-label">{{ item.label }}</span>
      <span class="menu-tail gap-1.5">
        <button
          v-for="sw in item.swatches"
          :key="sw.label"
          type="button"
          class="h-5 w-5 shrink-0 rounded-full transition-transform duration-150 hover:scale-110"
          :class="[sw.value === null ? 'swatch-none' : 'swatch-dot', { 'swatch-selected': sw.selected }]"
          :style="sw.value === null ? undefined : { backgroundColor: sw.color }"
          :title="sw.label"
          :aria-label="sw.label"
          @click.stop="emit('swatch', item, sw)"
        />
      </span>
    </div>
    <button
      v-else
      class="menu-item"
      :class="{ danger: item.danger }"
      :disabled="item.disabled"
      @mouseenter="onEnter($event, item, depth)"
      @click.stop="onClick($event, item, depth)"
    >
      <span class="menu-icon">
        <component :is="item.icon" v-if="item.icon" :size="16" class="opacity-70" />
      </span>
      <span class="menu-label">{{ item.label }}</span>
      <span v-if="item.checked || item.children?.length" class="menu-tail">
        <Check v-if="item.checked" :size="16" class="text-primary" />
        <ChevronRight v-if="item.children?.length" :size="15" class="opacity-50" />
      </span>
    </button>
  </template>
</template>

<style scoped>
/* 色板由本组件渲染，样式必须放在这里（放 ContextMenu 的 scoped 块里匹配不到子组件内部元素） */
/* 普通色块：细描边防同色背景淹没 */
.swatch-dot {
  box-shadow: inset 0 0 0 1px rgb(0 0 0 / 0.08);
}
/* 「无颜色」：底色 + 斜杠 */
.swatch-none {
  background:
    linear-gradient(
      to top right,
      transparent calc(50% - 1px),
      color-mix(in srgb, var(--color-base-content) 45%, transparent) calc(50% - 1px) calc(50% + 1px),
      transparent calc(50% + 1px)
    ),
    color-mix(in srgb, var(--color-base-content) 6%, transparent);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--color-base-content) 18%, transparent);
}
/* 选中态：底色间隙 + 外圈描边（深浅主题均用语义 token） */
.swatch-dot.swatch-selected,
.swatch-none.swatch-selected {
  box-shadow:
    inset 0 0 0 1px rgb(0 0 0 / 0.08),
    0 0 0 2px var(--color-base-100),
    0 0 0 3.5px color-mix(in srgb, var(--color-base-content) 55%, transparent);
}
</style>
