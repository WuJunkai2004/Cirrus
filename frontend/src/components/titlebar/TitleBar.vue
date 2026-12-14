<script setup lang="ts">
import { computed, ref } from 'vue'
import { Cloud, PanelLeft, Plus, X } from 'lucide-vue-next'
import { useSettingsStore } from '../../stores/settings'
import { useTabsStore } from '../../stores/tabs'
import { useTitlebarArea } from '../../composables/useTitlebarArea'

const tabs = useTabsStore()
const settings = useSettingsStore()
const { rect, wcoSupported, standalone, reserveRight } = useTitlebarArea()

const dragging = ref(-1)

const titlebarHeight = computed(() => Math.max(rect.value?.height ?? 0, 44))

const tabStripStyle = computed(() => {
  // WCO 生效时 titlebar-area-* 已排除窗口控制区；浏览器直开时不预留
  const reserve = standalone.value && !wcoSupported.value ? reserveRight.value : 0
  return { paddingRight: `${reserve}px` }
})

function onDragStart(e: DragEvent, index: number) {
  dragging.value = index
  e.dataTransfer?.setData('text/cirrus-tab', String(index))
  if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move'
}
function onDragOver(e: DragEvent) {
  if (dragging.value === -1) return
  e.preventDefault()
  if (e.dataTransfer) e.dataTransfer.dropEffect = 'move'
}
function onDrop(e: DragEvent, index: number) {
  if (dragging.value === -1) return
  e.preventDefault()
  tabs.moveTab(dragging.value, index)
  dragging.value = -1
}
function onDragEnd() {
  dragging.value = -1
}
function onAuxClick(e: MouseEvent, tabId: string) {
  // 中键关闭
  if (e.button === 1) tabs.closeTab(tabId)
}
function onStripDblClick() {
  tabs.addTab('/')
}
function onStripDragOver(e: DragEvent) {
  if (dragging.value === -1) return
  e.preventDefault()
}
function onStripDrop() {
  if (dragging.value === -1) return
  tabs.moveTab(dragging.value, tabs.tabs.length - 1)
  dragging.value = -1
}
</script>

<template>
  <header
    class="glass relative z-30 flex shrink-0 select-none items-end gap-1 rounded-none border-b border-base-border px-1.5 titlebar-drag"
    :style="{ height: `${titlebarHeight}px`, paddingLeft: `${rect?.x ? rect.x : 0}px` }"
  >
    <!-- 左侧：侧栏开关 + 应用名 -->
    <div class="flex shrink-0 items-center gap-0.5 self-center pb-1">
      <button
        class="icon-btn titlebar-nodrag"
        :title="settings.sidebarCollapsed ? '展开侧栏' : '折叠侧栏'"
        @click="settings.toggleSidebar()"
      >
        <PanelLeft :size="17" />
      </button>
      <div class="ml-1 flex items-center gap-1.5 pr-1.5">
        <Cloud :size="16" class="text-primary" />
        <span class="text-sm font-semibold tracking-wide">Cirrus</span>
      </div>
    </div>

    <!-- 中间：标签条（标题栏即标签条，Win11 Explorer 模型） -->
    <nav
      class="no-scrollbar flex min-w-0 flex-1 items-end self-stretch overflow-x-auto pb-1"
      @dblclick.self="onStripDblClick"
      @dragover="onStripDragOver"
      @drop="onStripDrop"
    >
      <div
        v-for="(tab, i) in tabs.tabs"
        :key="tab.id"
        class="tab-pill titlebar-nodrag shrink-0 cursor-default"
        :class="{ active: tab.id === tabs.activeTabId, dragover: dragging === i }"
        draggable="true"
        :title="tab.title"
        @click="tabs.activateTab(tab.id)"
        @auxclick="onAuxClick($event, tab.id)"
        @dragstart="onDragStart($event, i)"
        @dragover="onDragOver($event)"
        @drop="onDrop($event, i)"
        @dragend="onDragEnd"
      >
        <Cloud :size="13" class="shrink-0 opacity-60" />
        <span class="min-w-0 flex-1 truncate">{{ tab.title }}</span>
        <button
          class="icon-btn h-5 w-5 opacity-0"
          title="关闭标签页 (Ctrl+W)"
          :class="{ 'opacity-60 hover:opacity-100': tab.id === tabs.activeTabId }"
          @click.stop="tabs.closeTab(tab.id)"
          @pointerdown.stop
        >
          <X :size="13" />
        </button>
      </div>
      <button
        class="icon-btn titlebar-nodrag mb-0.5 ml-0.5 shrink-0"
        title="新建标签页 (Ctrl+T)"
        @click="tabs.addTab('/')"
      >
        <Plus :size="15" />
      </button>
    </nav>

    <!-- 右侧：standalone 且 WCO 不可用时预留原生窗口按钮区 -->
    <div class="h-px shrink-0" :style="tabStripStyle" aria-hidden="true" />
  </header>
</template>
