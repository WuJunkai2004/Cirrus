<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, watch } from 'vue'
import { Plus } from 'lucide-vue-next'
import { startAppUpdate } from './composables/useAppUpdate'
import { startTransferNotify } from './composables/useTransferNotify'
import { useAuthStore } from './stores/auth'
import { useSessionStore } from './stores/session'
import { useSettingsStore } from './stores/settings'
import { useTabsStore } from './stores/tabs'
import { useToastStore } from './stores/toast'
import { useTransferStore } from './stores/transfer'
import { useUiStore } from './stores/ui'
import ContextMenu from './components/common/ContextMenu.vue'
import ToastHost from './components/common/ToastHost.vue'
import LoginGate from './components/LoginGate.vue'
import DialogHost from './components/dialogs/DialogHost.vue'
import FilesChrome from './components/explorer/FilesChrome.vue'
import FilesWorkspace from './components/explorer/FilesWorkspace.vue'
import SideBar from './components/sidebar/SideBar.vue'
import TitleBar from './components/titlebar/TitleBar.vue'
import HeaderRow from './components/titlebar/HeaderRow.vue'
import NavButtons from './components/titlebar/NavButtons.vue'
import CommandRow from './components/titlebar/CommandRow.vue'
import TransferDock from './components/transfer/TransferDock.vue'
import GalleryView from './components/views/GalleryView.vue'
import RecycleView from './components/views/RecycleView.vue'
import SettingsView from './components/views/SettingsView.vue'
import SyncView from './components/views/SyncView.vue'
import TransferView from './components/views/TransferView.vue'

const ui = useUiStore()
const settings = useSettingsStore()
const auth = useAuthStore()
const session = useSessionStore()
const transfer = useTransferStore()
const tabs = useTabsStore()
const toast = useToastStore()

/** 当前标签页显示的页面（没有标签页时为 null） */
const kind = computed(() => tabs.activeKind)
const isFiles = computed(() => kind.value === 'files')

// 账号会话：状态接口回来（session.adopt，发生在 restoreSession 之后）才能知道身份，
// 这里响应式地把被隐藏的页面与根文件夹之外的路径收敛掉；本机 / 主人会话 converge 内部直接返回
watch(
  () => session.info,
  () => tabs.convergeToRoot(),
)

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
  window.addEventListener('offline', () => toast.warning('已离线'))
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
  <div v-else class="flex h-screen flex-col overflow-hidden">
    <!-- 可选背景图（设置页） -->
    <div
      v-if="settings.background"
      class="bg-layer"
      :style="{ backgroundImage: `url(${settings.background})` }"
    />

    <!-- 横幅（Explorer 式）：标签条 + 地址行（功能页是页头）+ 命令栏，横贯全宽、贴窗口顶。
         所有页面恒为三行、每行 44px，切页面时内容卡片上缘不跳动。
         标签条那一行是 PWA 窗口按钮所在的标题栏区（WCO），也是拖动窗口的区域 -->
    <div class="cirrus-glass relative z-[1] flex shrink-0 flex-col">
      <TitleBar />
      <!-- 文件页：地址行 + 命令栏作用于当前标签页的聚焦窗格（chrome 未登记的瞬间两行都是空骨架） -->
      <FilesChrome v-if="isFiles" />
      <template v-else>
        <!-- 功能页的地址行：导航按钮组（后退 / 前进走标签页的页面轨迹，上级恒不可用，刷新给当前页面发信号）
             + 与文件页同一个地址框（crumb-bar，同一个位置、同一个宽度），里面放本页的图标 + 名字 + 数量，
             各页经 Teleport 送进 data-view-header-slot -->
        <HeaderRow>
          <template #nav>
            <NavButtons
              :can-back="tabs.pageCanBack"
              :can-forward="tabs.pageCanForward"
              :can-up="false"
              @back="tabs.pageBack()"
              @forward="tabs.pageForward()"
              @refresh="ui.refreshView()"
            />
          </template>
          <div data-view-header-slot class="crumb-bar gap-2 overflow-hidden px-2" />
        </HeaderRow>
        <!-- 功能页把动作按钮 Teleport 进 [data-view-command-slot] -->
        <CommandRow>
          <div data-view-command-slot class="flex min-w-0 flex-1 items-center gap-0.5 overflow-hidden" />
        </CommandRow>
      </template>
    </div>

    <!-- 横幅下面左右分栏：左侧导航窗格贴窗口左缘、通到底；右侧内容卡片四周 8px -->
    <div class="relative z-[1] flex min-h-0 min-w-0 flex-1">
      <SideBar />
      <main class="min-w-0 flex-1 p-2">
        <div class="cirrus-glass flex h-full flex-col overflow-hidden rounded-2xl">
          <FilesWorkspace v-if="isFiles" />
          <GalleryView v-else-if="kind === 'gallery'" />
          <TransferView v-else-if="kind === 'transfer'" />
          <SyncView v-else-if="kind === 'sync'" />
          <RecycleView v-else-if="kind === 'recycle'" />
          <SettingsView v-else-if="kind === 'settings'" />
          <!-- 没有标签页（关掉最后一个标签页而窗口关不掉时） -->
          <div v-else class="flex flex-1 items-center justify-center">
            <div class="flex flex-col items-center gap-3">
              <p class="text-sm text-dim">没有打开的标签页</p>
              <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="tabs.addTab()">
                <Plus :size="15" />
                新建标签页
              </button>
            </div>
          </div>
        </div>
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
