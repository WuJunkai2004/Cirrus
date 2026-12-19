<script setup lang="ts">
/** 按下即拦焦点转移：键盘焦点留在下面的视图里（视图根持有快捷键，栏上没有输入框） */
function preventFocus(e: MouseEvent) {
  e.preventDefault()
}
</script>

<template>
  <!-- 横幅第 3 行（功能页）：与文件页 CommandBar 同一条命令行的骨架（样式共用 main.css 里的 .cb*），
       功能页把动作按钮 Teleport 进默认插槽里的 [data-view-command-slot] -->
  <div
    data-command-row
    class="cb flex h-11 shrink-0 items-center gap-0.5 overflow-hidden border-b border-base-border px-1.5"
    @mousedown.capture="preventFocus"
  >
    <slot />
  </div>
</template>
