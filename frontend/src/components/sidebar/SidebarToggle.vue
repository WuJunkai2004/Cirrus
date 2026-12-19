<script setup lang="ts">
import { PanelLeft } from 'lucide-vue-next'
import { useSettingsStore } from '../../stores/settings'

const settings = useSettingsStore()
</script>

<template>
  <button
    class="icon-btn shrink-0"
    :title="settings.sidebarCollapsed ? '展开侧栏' : '折叠侧栏'"
    @click="settings.toggleSidebar()"
  >
    <PanelLeft :size="17" />
  </button>
</template>
