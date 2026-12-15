<script setup lang="ts">
import { computed } from 'vue'
import { ArrowLeftRight, Cloud, FolderSync, Images, PanelLeft, Settings, Trash2, User } from 'lucide-vue-next'
import { useAuthStore } from '../../stores/auth'
import { useSettingsStore } from '../../stores/settings'
import { useTabsStore } from '../../stores/tabs'
import { useUiStore, type MainView } from '../../stores/ui'
import { useTitlebarArea } from '../../composables/useTitlebarArea'
import { formatTime } from '../../utils/format'
import PinnedList from './PinnedList.vue'

const ui = useUiStore()
const tabs = useTabsStore()
const auth = useAuthStore()
const settings = useSettingsStore()
const { rect } = useTitlebarArea()

/** 顶部窗口拖拽区高度：跟随 PWA 标题栏，至少 44px */
const dragHeight = computed(() => Math.max(rect.value?.height ?? 0, 44))

const items: Array<{ key: MainView; label: string; icon: unknown }> = [
  { key: 'files', label: '个人云', icon: Cloud },
  { key: 'gallery', label: '图片', icon: Images },
  { key: 'transfer', label: '传输', icon: ArrowLeftRight },
  { key: 'sync', label: '同步', icon: FolderSync },
  { key: 'recycle', label: '回收站', icon: Trash2 },
  { key: 'settings', label: '设置', icon: Settings },
]

const collapsed = computed(() => settings.sidebarCollapsed)

function go(key: MainView) {
  if (key === 'files' && !tabs.tabs.length) tabs.addTab('/')
  ui.go(key)
}
</script>

<template>
  <aside
    class="cirrus-glass relative z-[1] mx-1.5 mb-2 flex shrink-0 flex-col gap-1 overflow-hidden rounded-t-none rounded-b-2xl p-2 transition-all duration-320"
    :style="{ width: collapsed ? '56px' : '220px' }"
  >
    <!-- 顶部：窗口拖拽区（占 PWA 标题栏高度），含侧栏开关与应用名 -->
    <div class="titlebar-drag flex shrink-0 items-center gap-0.5" :style="{ height: `${dragHeight}px` }">
      <button
        class="icon-btn titlebar-nodrag"
        :title="collapsed ? '展开侧栏' : '折叠侧栏'"
        @click="settings.toggleSidebar()"
      >
        <PanelLeft :size="17" />
      </button>
      <div v-if="!collapsed" class="ml-1 flex items-center gap-1.5 pr-1.5">
        <img src="/favicon.svg" alt="" class="h-4 w-4" />
        <span class="text-sm font-semibold tracking-wide">Cirrus</span>
      </div>
    </div>

    <nav class="flex shrink-0 flex-col gap-1">
      <button
        v-for="item in items"
        :key="item.key"
        class="nav-item"
        :class="{ active: ui.view === item.key }"
        :title="item.label"
        @click="go(item.key)"
      >
        <component :is="item.icon" :size="19" class="shrink-0" :stroke-width="1.8" />
        <span v-if="!collapsed" class="truncate">{{ item.label }}</span>
      </button>
    </nav>

    <!-- 已固定的文件夹列表（折叠时只显示图标；无固定项不渲染） -->
    <PinnedList :collapsed="collapsed" />

    <!-- 底部登录状态卡 -->
    <button
      class="mt-auto flex items-center gap-2.5 rounded-xl p-2 text-left transition-colors duration-200 hover:bg-base-content/3"
      :class="{ 'bg-base-content/3': ui.view === 'settings' }"
      :title="auth.account"
      @click="go('settings')"
    >
      <div
        class="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-primary/15 text-primary"
      >
        <User :size="16" />
      </div>
      <div v-if="!collapsed" class="min-w-0">
        <div class="truncate text-[13px] font-medium">{{ auth.account }}</div>
        <div class="truncate text-[11px] text-faint">
          {{ auth.loggedIn ? `token 到期 ${formatTime(auth.tokenExpire)}` : '未登录' }}
        </div>
      </div>
    </button>
  </aside>
</template>
