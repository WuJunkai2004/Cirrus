<script setup lang="ts">
import { computed, ref } from 'vue'
import type { Component } from 'vue'
import { ArrowLeftRight, Cloud, FolderSync, Images, Settings, Trash2, User } from 'lucide-vue-next'
import { useAuthStore } from '../../stores/auth'
import { useSessionStore } from '../../stores/session'
import { clampSidebarWidth, useSettingsStore } from '../../stores/settings'
import { useTabsStore, type TabKind } from '../../stores/tabs'
import PinnedList from './PinnedList.vue'

const auth = useAuthStore()
const session = useSessionStore()
const settings = useSettingsStore()
const tabs = useTabsStore()

/** 导航项 = 页面种类；点一下顶替当前标签页。账号会话按权限隐藏（同步 / 设置 / 回收站） */
const allItems: Array<{ key: TabKind; label: string; icon: Component }> = [
  { key: 'files', label: '个人云', icon: Cloud },
  { key: 'gallery', label: '图片', icon: Images },
  { key: 'transfer', label: '传输', icon: ArrowLeftRight },
  { key: 'sync', label: '同步', icon: FolderSync },
  { key: 'recycle', label: '回收站', icon: Trash2 },
  { key: 'settings', label: '设置', icon: Settings },
]
const items = computed(() => allItems.filter((it) => session.kindVisible(it.key)))

/** 当前标签页显示的页面：哪个导航项高亮 */
const activeKind = computed(() => tabs.activeKind)

// ---------- 右缘拖拽调宽 ----------
const dragging = ref(false)
let startX = 0
let startWidth = 0

function onResizeStart(e: PointerEvent) {
  // 按下即拦默认行为：不抢键盘焦点、不触发文字选择、也不派生点击
  e.preventDefault()
  dragging.value = true
  startX = e.clientX
  startWidth = settings.sidebarWidth
  const el = e.currentTarget as HTMLElement
  el.setPointerCapture(e.pointerId)
  // 拖动中把光标与禁选挂到 body：指针甩出把手热区时样式不跳变
  document.body.style.cursor = 'col-resize'
  document.body.style.userSelect = 'none'
}

function onResizeMove(e: PointerEvent) {
  if (!dragging.value) return
  // 拖动中只改内存（跟手、不写盘），松开 / 取消时经 setSidebarWidth 落盘
  settings.sidebarWidth = clampSidebarWidth(startWidth + (e.clientX - startX))
}

function onResizeEnd() {
  if (!dragging.value) return
  dragging.value = false
  document.body.style.cursor = ''
  document.body.style.userSelect = ''
  settings.setSidebarWidth(settings.sidebarWidth)
}
</script>

<template>
  <!-- 导航窗格（Explorer 式）：在横幅下面贴窗口左缘、通到底，不带外边距：左边不能露出背景条。
       宽度默认 220px，可用右缘把手拖拽调整（160–400px、不超过窗口一半）；不加过渡动画，拖动要跟手 -->
  <aside
    class="cirrus-glass relative z-[1] flex shrink-0 flex-col gap-1 overflow-hidden p-2"
    :style="{ width: `${settings.sidebarWidth}px`, maxWidth: '50%' }"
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
        <span class="truncate">{{ item.label }}</span>
      </button>
    </nav>

    <!-- 固定项列表（无固定项不渲染） -->
    <PinnedList />

    <!-- 底部账号按钮：进设置页（139 登录 / 退出）。账号会话没有设置页，整个按钮不出现 -->
    <button
      v-if="!session.isAccount"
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
      <span class="min-w-0 flex-1 truncate text-left text-[13px] font-medium leading-tight">{{ auth.account }}</span>
    </button>

    <!-- 右缘拖拽把手：贴右缘 6px 热区，落在侧栏内边距里、不遮挡导航项；
         悬停 / 拖动中亮出右缘 2px 主题色细线作提示（平时不显示） -->
    <div
      class="sidebar-resize"
      :class="{ dragging }"
      @pointerdown="onResizeStart"
      @pointermove="onResizeMove"
      @pointerup="onResizeEnd"
      @pointercancel="onResizeEnd"
    />
  </aside>
</template>

<style scoped>
/* 把手热区：贴右缘 6px、上下通高；touch-action: none 让指针序列不被触摸滚动打断 */
.sidebar-resize {
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  width: 6px;
  cursor: col-resize;
  touch-action: none;
}
/* 提示线：右缘 2px，平时透明，悬停 / 拖动中为主题色 */
.sidebar-resize::after {
  content: '';
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  width: 2px;
  background: transparent;
}
.sidebar-resize:hover::after {
  background: color-mix(in srgb, var(--color-primary) 50%, transparent);
}
.sidebar-resize.dragging::after {
  background: var(--color-primary);
}
</style>
