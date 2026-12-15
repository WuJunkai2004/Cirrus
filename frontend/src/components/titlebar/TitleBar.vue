<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { ArrowRightToLine, Cloud, CopyX, Plus, X } from 'lucide-vue-next'
import { useLabelsStore } from '../../stores/labels'
import { useTabsStore, type Tab } from '../../stores/tabs'
import { useUiStore, type MainView } from '../../stores/ui'
import { useTitlebarArea } from '../../composables/useTitlebarArea'
import { useContextMenuStore } from '../../stores/context'
import { menuDivider, menuItem } from '../../utils/menu'

const tabs = useTabsStore()
const labels = useLabelsStore()
const ui = useUiStore()
const ctxMenu = useContextMenuStore()
const { rect, controlsInset } = useTitlebarArea()

/** 非 files 视图时标题栏显示的页面名（标签条仅属于网盘视图） */
const VIEW_TITLES: Record<MainView, string> = {
  files: '个人云',
  gallery: '图片',
  transfer: '传输',
  sync: '同步',
  recycle: '回收站',
  settings: '设置',
}
const viewTitle = computed(() => VIEW_TITLES[ui.view] ?? '')

const dragging = ref(-1)

const titlebarHeight = computed(() => Math.max(rect.value?.height ?? 0, 44))

const isFiles = computed(() => ui.view === 'files')

/** 标签第一个窗格的路径（颜色标签圆点依据该路径） */
function firstLeafPath(pane: Tab['pane']): string {
  let n = pane
  while (n.type === 'split') n = n.children[0]
  return n.view.path
}

/** 标签 id → 第一个窗格路径的颜色标签（无标签为 null） */
const tabDots = computed<Record<string, string | null>>(() => {
  const out: Record<string, string | null> = {}
  for (const t of tabs.tabs) out[t.id] = labels.colorOf(firstLeafPath(t.pane))
  return out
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

/** 标签右键菜单（新建 / 关闭 / 关闭其他 / 关闭右侧） */
function onTabContextMenu(e: MouseEvent, tabId: string) {
  const idx = tabs.tabs.findIndex((t) => t.id === tabId)
  ctxMenu.show(e, [
    menuItem('新建标签页', Plus, () => tabs.addTab('/')),
    menuDivider(),
    menuItem('关闭标签页', X, () => tabs.closeTab(tabId)),
    menuItem('关闭其他标签页', CopyX, () => tabs.closeOtherTabs(tabId), {
      disabled: tabs.tabs.length <= 1,
    }),
    menuItem('关闭右侧标签页', ArrowRightToLine, () => tabs.closeTabsToRight(tabId), {
      disabled: idx === -1 || idx >= tabs.tabs.length - 1,
    }),
  ])
}

/** 按偏移循环切换到相邻标签 */
function cycleTab(delta: number) {
  const count = tabs.tabs.length
  if (!count) return
  const cur = tabs.tabs.findIndex((t) => t.id === tabs.activeTabId)
  const start = cur === -1 ? 0 : cur
  const tab = tabs.tabs[(((start + delta) % count) + count) % count]
  if (tab) tabs.activateTab(tab.id)
}

/** 标签页键盘快捷键（仅 files 视图且焦点不在输入框） */
function onKeydown(e: KeyboardEvent) {
  if (!isFiles.value) return
  const el = e.target
  if (el instanceof HTMLElement && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable)) return
  if (!e.ctrlKey || e.altKey || e.metaKey) return
  const key = e.key
  if (key === 'Tab') {
    e.preventDefault()
    cycleTab(e.shiftKey ? -1 : 1)
  } else if (key === 'PageDown') {
    e.preventDefault()
    cycleTab(1)
  } else if (key === 'PageUp') {
    e.preventDefault()
    cycleTab(-1)
  } else if (key >= '1' && key <= '9') {
    e.preventDefault()
    const count = tabs.tabs.length
    if (!count) return
    const tab = key === '9' ? tabs.tabs[count - 1] : tabs.tabs[Number(key) - 1]
    if (tab) tabs.activateTab(tab.id)
  } else if (key === 't' || key === 'T') {
    e.preventDefault()
    tabs.addTab('/')
  } else if (key === 'w' || key === 'W') {
    e.preventDefault()
    if (tabs.activeTabId) tabs.closeTab(tabs.activeTabId)
  }
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
</script>

<template>
  <header
    class="relative z-30 flex shrink-0 select-none items-stretch gap-1 rounded-none px-1.5 titlebar-drag"
    :class="isFiles ? '' : 'cirrus-glass border-b border-base-border'"
    :style="{ height: `${titlebarHeight}px` }"
  >
    <!-- 标签条仅属于网盘视图；其他视图显示页面名（Win11：标签是文件视图的一部分） -->
    <nav
      v-if="isFiles"
      class="no-scrollbar flex min-w-0 flex-1 items-stretch overflow-x-auto"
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
        @contextmenu="onTabContextMenu($event, tab.id)"
        @dragstart="onDragStart($event, i)"
        @dragover="onDragOver($event)"
        @drop="onDrop($event, i)"
        @dragend="onDragEnd"
      >
        <!-- 有颜色标签时以色点代替云朵图标，与标签页路径对应 -->
        <span
          v-if="tabDots[tab.id]"
          class="h-2 w-2 shrink-0 rounded-full"
          :style="{ background: tabDots[tab.id] ?? undefined }"
        />
        <Cloud v-else :size="13" class="shrink-0 opacity-60" />
        <span class="min-w-0 flex-1 truncate">{{ tab.title }}</span>
        <button
          class="icon-btn tab-close h-5 w-5"
          title="关闭标签页"
          @click.stop="tabs.closeTab(tab.id)"
          @pointerdown.stop
        >
          <X :size="13" />
        </button>
      </div>
      <button
        class="icon-btn titlebar-nodrag my-0.5 ml-0.5 shrink-0 self-center"
        title="新建标签页"
        @click="tabs.addTab('/')"
      >
        <Plus :size="15" />
      </button>
    </nav>
    <div v-else class="flex min-w-0 flex-1 items-center pl-1.5">
      <span class="text-sm text-dim">{{ viewTitle }}</span>
    </div>

    <!-- files：标签条底部 1px 分隔线，激活标签（z-index:1）盖住自己那段，与内容连成一体 -->
    <div
      v-if="isFiles"
      class="pointer-events-none absolute inset-x-0 bottom-0 h-px bg-base-border"
      aria-hidden="true"
    />

    <!-- 右侧：为原生窗口控制按钮预留宽度，标签条不得伸入 -->
    <div class="shrink-0" :style="{ width: `${controlsInset}px` }" aria-hidden="true" />
  </header>
</template>
