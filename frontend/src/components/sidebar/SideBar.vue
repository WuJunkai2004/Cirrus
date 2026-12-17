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

/** 外壳两形态：files 视图侧栏是四周留白的悬浮玻璃卡；其他视图贴窗口左缘、通到上下边，标题条紧接其右缘 */
const flush = computed(() => ui.view !== 'files')

function go(key: MainView) {
  if (key === 'files' && !tabs.tabs.length) tabs.addTab('/')
  ui.go(key)
}
</script>

<template>
  <aside
    class="cirrus-glass relative z-[1] flex shrink-0 flex-col gap-1 overflow-hidden p-2 transition-[width] duration-320"
    :class="flush ? 'rounded-none' : 'mx-1.5 mb-2 rounded-t-none rounded-b-2xl'"
    :style="{ width: collapsed ? '56px' : '220px' }"
  >
    <!-- 顶部：窗口拖拽区（占 PWA 标题栏高度）。展开：logo + 应用名靠左、「缩起」在行尾；缩起：整行只剩居中对齐图标列的开关 -->
    <div
      class="titlebar-drag flex shrink-0 items-center px-2"
      :class="collapsed ? 'justify-center' : 'justify-between'"
      :style="{ height: `${dragHeight}px` }"
    >
      <div v-if="!collapsed" class="flex min-w-0 items-center gap-3">
        <span class="nav-icon"><img src="/favicon.svg" alt="" class="h-4 w-4" /></span>
        <span class="truncate text-sm font-semibold tracking-wide">Cirrus</span>
      </div>
      <button
        class="icon-btn titlebar-nodrag"
        :title="collapsed ? '展开侧栏' : '折叠侧栏'"
        @click="settings.toggleSidebar()"
      >
        <PanelLeft :size="17" />
      </button>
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
        <span class="nav-icon">
          <component :is="item.icon" :size="19" :stroke-width="1.8" />
        </span>
        <span v-if="!collapsed" class="truncate">{{ item.label }}</span>
      </button>
    </nav>

    <!-- 已固定的文件夹列表（折叠时只显示图标；无固定项不渲染） -->
    <PinnedList :collapsed="collapsed" />

    <!-- 底部登录状态卡：外框与导航项一致（同行高同内边距），头像圆心对齐图标列 -->
    <button
      class="nav-item mt-auto"
      :class="{ active: ui.view === 'settings' }"
      :title="auth.account"
      @click="go('settings')"
    >
      <span class="nav-icon">
        <span class="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-primary/15 text-primary">
          <User :size="16" />
        </span>
      </span>
      <span v-if="!collapsed" class="min-w-0 flex-1 text-left">
        <span class="block truncate text-[13px] font-medium leading-tight">{{ auth.account }}</span>
        <span class="block truncate text-[11px] leading-tight text-faint">
          {{ auth.loggedIn ? `token 到期 ${formatTime(auth.tokenExpire)}` : '未登录' }}
        </span>
      </span>
    </button>
  </aside>
</template>
