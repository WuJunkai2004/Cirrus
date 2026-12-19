<script setup lang="ts">
import { PanelLeft } from 'lucide-vue-next'
import { useSettingsStore } from '../../stores/settings'

const settings = useSettingsStore()
</script>

<template>
  <!-- 按下时不接键盘焦点：键盘焦点留在窗格根，点了它之后 Delete / F2 等快捷键照常生效 -->
  <button
    class="icon-btn shrink-0"
    :title="settings.sidebarCollapsed ? '展开侧栏' : '折叠侧栏'"
    @mousedown.prevent
    @click="settings.toggleSidebar()"
  >
    <PanelLeft :size="17" />
  </button>
</template>
