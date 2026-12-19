<script setup lang="ts">
import SidebarToggle from '../sidebar/SidebarToggle.vue'
</script>

<template>
  <!-- 横幅第 2 行：文件页放地址行（FilesChrome），功能页放各页 Teleport 进来的页头；行尾是侧栏开关。
       data-header-row 是钩子：这一行里的控件在 main.css 里统一成 28px 高 -->
  <div data-header-row class="flex h-11 shrink-0 items-center gap-1 border-b border-base-border px-1.5">
    <slot />
    <SidebarToggle />
  </div>
</template>
