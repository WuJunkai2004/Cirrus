<script setup lang="ts">
import { computed } from 'vue'
import { ArrowLeftRight, Cloud, FolderSync, House, Settings, User } from 'lucide-vue-next'
import { useAuthStore } from '../../stores/auth'
import { useSettingsStore } from '../../stores/settings'
import { useTabsStore } from '../../stores/tabs'
import { useUiStore, type MainView } from '../../stores/ui'
import { formatTime } from '../../utils/format'

const ui = useUiStore()
const tabs = useTabsStore()
const auth = useAuthStore()
const settings = useSettingsStore()

const items: Array<{ key: MainView; label: string; icon: unknown }> = [
  { key: 'files', label: '个人云', icon: Cloud },
  { key: 'home', label: '主页', icon: House },
  { key: 'transfer', label: '传输', icon: ArrowLeftRight },
  { key: 'sync', label: '同步', icon: FolderSync },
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
    class="glass m-2 ml-1.5 flex shrink-0 flex-col gap-1 overflow-hidden rounded-2xl p-2 transition-all duration-320"
    :style="{ width: collapsed ? '56px' : '220px' }"
  >
    <nav class="flex flex-col gap-1">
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
