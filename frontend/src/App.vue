<script setup lang="ts">
import { onBeforeUnmount, onMounted } from 'vue'
import { startAppUpdate } from './composables/useAppUpdate'
import { startTransferNotify } from './composables/useTransferNotify'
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
import GalleryView from './components/views/GalleryView.vue'
import RecycleView from './components/views/RecycleView.vue'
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
  tabs.restoreSession()
  void auth.refresh()
  transfer.connect()
  startTransferNotify()
  const stopAppUpdate = startAppUpdate()

  // 账号状态静默刷新：token 到期时间只在后台自动续期后才变化
  const refreshAuth = () => {
    if (!ui.exited) void auth.refresh(true)
  }
  const authTimer = window.setInterval(refreshAuth, 10 * 60 * 1000)
  window.addEventListener('focus', refreshAuth)

  // 离线回退提示（PWA 离线场景）
  window.addEventListener('offline', () => toast.warning('已离线：界面可离线运行，云端操作将失败'))
  window.addEventListener('online', () => toast.success('网络已恢复'))

  onBeforeUnmount(() => {
    window.clearInterval(authTimer)
    window.removeEventListener('focus', refreshAuth)
    stopAppUpdate()
  })
})
</script>

<template>
  <!-- 退出后的全屏状态：后端已停止，不再展示界面 -->
  <div
    v-if="ui.exited"
    class="fixed inset-0 z-[110] flex items-center justify-center bg-base-200 text-2xl font-medium text-dim"
  >
    已退出
  </div>
  <div v-else class="flex h-screen overflow-hidden">
    <!-- 可选背景图（设置页） -->
    <div
      v-if="settings.background"
      class="bg-layer"
      :style="{ backgroundImage: `url(${settings.background})` }"
    />

    <SideBar />

    <div class="relative z-[1] flex min-h-0 min-w-0 flex-1 flex-col">
      <!-- files：右侧整列一张连续玻璃卡，激活标签与下方内容相连。卡面四周留白（含与侧栏之间的
           一道空隙，是悬浮的样子）；其他视图的标题条紧接侧栏右缘、不留空隙 -->
      <div
        v-if="ui.view === 'files'"
        class="cirrus-glass ml-2 mr-2 mb-2 flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-t-none rounded-b-2xl"
      >
        <TitleBar />
        <FilesWorkspace />
      </div>
      <!-- 其他视图：标题条独立玻璃卡，内容与它之间保留原间距 -->
      <template v-else>
        <TitleBar />
        <main class="flex min-h-0 min-w-0 flex-1 flex-col pt-2">
          <TransferView v-if="ui.view === 'transfer'" />
          <GalleryView v-else-if="ui.view === 'gallery'" />
          <SyncView v-else-if="ui.view === 'sync'" />
          <RecycleView v-else-if="ui.view === 'recycle'" />
          <SettingsView v-else />
        </main>
      </template>
    </div>

    <!-- 全局浮层 -->
    <TransferDock />
    <ContextMenu />
    <DialogHost />
    <ToastHost />
    <LoginGate v-if="auth.gateVisible" />
  </div>
</template>
