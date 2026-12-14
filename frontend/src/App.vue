<script setup lang="ts">
import { onMounted } from 'vue'
import { useAuthStore } from './stores/auth'
import { useSettingsStore } from './stores/settings'
import { useTabsStore } from './stores/tabs'
import { useToastStore } from './stores/toast'
import { useTransferStore } from './stores/transfer'
import { useUiStore } from './stores/ui'
import ContextMenu from './components/common/ContextMenu.vue'
import ToastHost from './components/common/ToastHost.vue'
import LoginGate from './components/LoginGate.vue'
import DialogHost from './components/dialogs/DialogHost.vue'
import FilesWorkspace from './components/explorer/FilesWorkspace.vue'
import SideBar from './components/sidebar/SideBar.vue'
import TitleBar from './components/titlebar/TitleBar.vue'
import TransferDock from './components/transfer/TransferDock.vue'
import HomeView from './components/views/HomeView.vue'
import SettingsView from './components/views/SettingsView.vue'
import SyncView from './components/views/SyncView.vue'
import TransferView from './components/views/TransferView.vue'

const ui = useUiStore()
const settings = useSettingsStore()
const auth = useAuthStore()
const transfer = useTransferStore()
const tabs = useTabsStore()
const toast = useToastStore()

onMounted(() => {
  settings.init()
  if (!tabs.tabs.length) tabs.addTab('/')
  void auth.refresh()
  transfer.connect()

  // 离线回退提示（PWA 离线场景）
  window.addEventListener('offline', () => toast.warning('已离线：界面可离线运行，云端操作将失败'))
  window.addEventListener('online', () => toast.success('网络已恢复'))
})
</script>

<template>
  <div class="flex h-screen flex-col overflow-hidden">
    <!-- 可选背景图（设置页） -->
    <div
      v-if="settings.background"
      class="bg-layer"
      :style="{ backgroundImage: `url(${settings.background})` }"
    />

    <TitleBar />

    <div class="flex min-h-0 flex-1">
      <SideBar />
      <main class="flex min-h-0 min-w-0 flex-1 flex-col pt-2">
        <HomeView v-if="ui.view === 'home'" />
        <FilesWorkspace v-else-if="ui.view === 'files'" />
        <TransferView v-else-if="ui.view === 'transfer'" />
        <SyncView v-else-if="ui.view === 'sync'" />
        <SettingsView v-else />
      </main>
    </div>

    <!-- 全局浮层 -->
    <TransferDock />
    <ContextMenu />
    <DialogHost />
    <ToastHost />
    <LoginGate v-if="auth.gateVisible" />
  </div>
</template>
