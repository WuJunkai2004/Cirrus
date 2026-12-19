<script setup lang="ts">
/** 设置面板里的一行：左边名字、右边控件；stack 形态名字在上、内容占满（滑块行 / 地址列表行）。 */
defineProps<{
  /** 行名字；用 #label 插槽时可省（如账号列表的等宽名字） */
  label?: string
  /** 上下堆叠形态：名字一行，内容占满下一行 */
  stack?: boolean
}>()
</script>

<template>
  <div data-settings-row class="py-2 text-xs">
    <div v-if="stack">
      <div class="flex min-h-5 items-center justify-between gap-3">
        <span class="min-w-0"
          ><slot name="label">{{ label }}</slot></span
        >
        <slot name="meta" />
      </div>
      <div class="mt-1.5"><slot /></div>
    </div>
    <div v-else class="flex min-h-5 items-center justify-between gap-3">
      <span class="min-w-0"
        ><slot name="label">{{ label }}</slot></span
      >
      <div class="flex min-w-0 flex-1 items-center justify-end gap-2"><slot /></div>
    </div>
    <div v-if="$slots.below" class="mt-1.5"><slot name="below" /></div>
  </div>
</template>
