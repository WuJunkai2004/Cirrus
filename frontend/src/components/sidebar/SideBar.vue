<script setup lang="ts">
import { computed } from 'vue'
import { ArrowLeftRight, Cloud, FolderSync, Images, Settings, Trash2, User } from 'lucide-vue-next'
import { useAuthStore } from '../../stores/auth'
import { useSettingsStore } from '../../stores/settings'
import { useTabsStore, type TabKind } from '../../stores/tabs'
import { formatTime } from '../../utils/format'
import PinnedList from './PinnedList.vue'

const auth = useAuthStore()
const settings = useSettingsStore()
const tabs = useTabsStore()

/** 导航项 = 页面种类；点一下顶替当前标签页 */
const items: Array<{ key: TabKind; label: string; icon: unknown }> = [
  { key: 'files', label: '个人云', icon: Cloud },
  { key: 'gallery', label: '图片', icon: Images },
  { key: 'transfer', label: '传输', icon: ArrowLeftRight },
  { key: 'sync', label: '同步', icon: FolderSync },
  { key: 'recycle', label: '回收站', icon: Trash2 },
  { key: 'settings', label: '设置', icon: Settings },
]

const collapsed = computed(() => settings.sidebarCollapsed)
/** 当前标签页显示的页面：哪个导航项高亮 */
const activeKind = computed(() => tabs.activeKind)
</script>

<template>
  <!-- 导航窗格（Explorer 式）：在横幅下面贴窗口左缘、通到底，不带外边距：左边不能露出背景条 -->
  <aside
    class="cirrus-glass relative z-[1] flex shrink-0 flex-col gap-1 overflow-hidden p-2 transition-[width] duration-320"
    :style="{ width: collapsed ? '56px' : '220px' }"
  >
    <nav class="flex shrink-0 flex-col gap-1">
      <button
        v-for="item in items"
        :key="item.key"
        class="nav-item"
        :class="{ active: activeKind === item.key }"
        :title="item.label"
        @click="tabs.navigateActive(item.key)"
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
      :class="{ active: activeKind === 'settings' }"
      :title="auth.account"
      @click="tabs.navigateActive('settings')"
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
