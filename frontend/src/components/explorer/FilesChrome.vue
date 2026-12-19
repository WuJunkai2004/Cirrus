<script setup lang="ts">
// 占位：文件页在横幅里的地址行 + 命令栏（跟随聚焦窗格）尚未从 FileView 里提出来。
// 现在 FileView 仍自带这两行，这里只渲染第 2 行的容器（页头内容为空，行尾是侧栏开关）。
import HeaderRow from '../titlebar/HeaderRow.vue'
</script>

<template>
  <HeaderRow>
    <div class="flex min-w-0 flex-1 items-center gap-0.5" />
  </HeaderRow>
</template>
