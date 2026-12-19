<script setup lang="ts">
/** 按下即拦焦点转移（输入框除外）：键盘焦点留在下面的视图里，文件页的 Delete / F2 等快捷键才不失效 */
function onMousedown(e: MouseEvent) {
  if ((e.target as HTMLElement).closest('input')) return
  e.preventDefault()
}
</script>

<template>
  <!-- 横幅第 2 行的骨架，所有页面共用：导航按钮组（固定宽）+ 地址框（撑满）+ 行尾（固定宽，文件页放搜索框）。
       两头的列宽是固定的，功能页两头留空，地址框才会在所有页面落在同一个位置、同一个宽度——切页面时它不跳。
       data-header-row 是钩子：这一行里的控件在 main.css 里统一成 28px 高 -->
  <div
    data-header-row
    class="flex h-11 shrink-0 items-center gap-0.5 border-b border-base-border px-1.5"
    @mousedown.capture="onMousedown"
  >
    <div class="flex w-[7.625rem] shrink-0 items-center gap-0.5">
      <slot name="nav" />
    </div>
    <slot />
    <div class="ml-1 w-32 shrink-0 transition-all duration-150 focus-within:w-44">
      <slot name="tail" />
    </div>
  </div>
</template>
