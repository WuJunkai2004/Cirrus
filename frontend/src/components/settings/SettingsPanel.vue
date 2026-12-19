<script setup lang="ts">
import type { Component } from 'vue'

/** 设置页的面板：页头行（图标 + 名字 + 行尾动作）+ 行列表。样式与外壳卡片区分：叠一层玻璃。 */
defineProps<{
  /** 稳定锚点：data-settings-group（冒烟探针按它定位面板，别改值） */
  group: string
  title: string
  icon: Component
}>()
</script>

<template>
  <section :data-settings-group="group" class="cirrus-glass rounded-2xl">
    <header class="flex h-11 shrink-0 items-center gap-2 px-3.5">
      <component :is="icon" :size="15" class="shrink-0 text-primary" />
      <span class="text-sm font-semibold">{{ title }}</span>
      <div class="ml-auto flex shrink-0 items-center gap-1">
        <slot name="actions" />
      </div>
    </header>
    <div class="settings-body px-3.5 pb-2.5">
      <slot />
    </div>
  </section>
</template>

<style scoped>
/* 行与行之间一条细分隔线（提示条夹在中间时不画线：提示条在行内部，不参与相邻匹配） */
.settings-body :deep([data-settings-row] + [data-settings-row]) {
  border-top: 1px solid var(--color-base-border);
}
</style>
