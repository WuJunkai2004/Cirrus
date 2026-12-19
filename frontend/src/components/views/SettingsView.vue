<script setup lang="ts">
import { ref } from 'vue'
import type { Component } from 'vue'
import {
  AppWindow,
  Database,
  Globe,
  KeyRound,
  Network,
  Palette,
  Settings as SettingsIcon,
  UserRound,
} from 'lucide-vue-next'
import { useUiStore } from '../../stores/ui'
import GeneralPanel from '../settings/GeneralPanel.vue'
import AppearancePanel from '../settings/AppearancePanel.vue'
import AccountPanel from '../settings/AccountPanel.vue'
import SystemPanel from '../settings/SystemPanel.vue'
import NetworkPanel from '../settings/NetworkPanel.vue'
import WebdavPanel from '../settings/WebdavPanel.vue'
import DavUsersPanel from '../settings/DavUsersPanel.vue'

/** 命令栏的面板跳转按钮：文字与面板标题一致，图标与对应面板页头一致 */
interface PanelLink {
  group: string
  label: string
  icon: Component
}

/** 顺序与页面一致：两组之间画分隔线（对应面板网格两列的分界） */
const PANELS_LEFT: PanelLink[] = [
  { group: 'general', label: '常规', icon: AppWindow },
  { group: 'appearance', label: '外观', icon: Palette },
  { group: 'account', label: '139 账号', icon: UserRound },
  { group: 'system', label: '系统', icon: Database },
]
const PANELS_RIGHT: PanelLink[] = [
  { group: 'network', label: '网络', icon: Globe },
  { group: 'webdav', label: 'WebDAV', icon: Network },
  { group: 'dav-users', label: '账号', icon: KeyRound },
]

const scroller = ref<HTMLElement | null>(null)
const ui = useUiStore()

/** 把对应面板平滑滚到滚动区顶部（面板上方 8px 由 scroll-margin-top 留出） */
function scrollToGroup(group: string) {
  scroller.value
    ?.querySelector<HTMLElement>(`[data-settings-group="${group}"]`)
    ?.scrollIntoView({ behavior: 'smooth', block: 'start' })
}
</script>

<template>
  <!-- 页头（横幅第 2 行）：图标 + 标题（目标先于本组件挂载、已存在） -->
  <Teleport to="[data-view-header-slot]">
    <div class="flex min-w-0 flex-1 items-center gap-2">
      <SettingsIcon :size="13" class="shrink-0 opacity-60" />
      <span class="text-[13px] font-medium">设置</span>
    </div>
  </Teleport>

  <!-- 命令栏（横幅第 3 行）：七个面板的跳转按钮 -->
  <Teleport to="[data-view-command-slot]">
    <button
      v-for="p in PANELS_LEFT"
      :key="p.group"
      class="cb-btn"
      :title="p.label"
      @click="scrollToGroup(p.group)"
    >
      <component :is="p.icon" :size="15" />
      <span class="cb-label">{{ p.label }}</span>
    </button>
    <div class="cb-sep" />
    <button
      v-for="p in PANELS_RIGHT"
      :key="p.group"
      class="cb-btn"
      :title="p.label"
      @click="scrollToGroup(p.group)"
    >
      <component :is="p.icon" :size="15" />
      <span class="cb-label">{{ p.label }}</span>
    </button>
  </Teleport>

  <!-- 两列面板，整个区域一起滚动（页头在横幅里不动）；内容区窄于 56rem 折成一列 -->
  <div class="flex min-h-0 min-w-0 flex-1 flex-col">
    <div ref="scroller" class="@container min-h-0 flex-1 overflow-y-auto">
      <!-- 横幅第 2 行的刷新按钮：给网格换 key，七个面板整体重新挂载、重新拉数据（滚动区不动） -->
      <div :key="ui.viewRefresh" class="grid grid-cols-1 items-start gap-2 p-2 @3xl:grid-cols-2">
        <div class="flex flex-col gap-2">
          <GeneralPanel />
          <AppearancePanel />
          <AccountPanel />
          <SystemPanel />
        </div>
        <div class="flex flex-col gap-2">
          <NetworkPanel />
          <WebdavPanel />
          <DavUsersPanel />
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* 命令栏跳转的落点：面板滚到顶部时上方留 8px（与面板网格的间距一致） */
:deep([data-settings-group]) {
  scroll-margin-top: 8px;
}
</style>
