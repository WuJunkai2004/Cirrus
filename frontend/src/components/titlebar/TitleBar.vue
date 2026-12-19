<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import {
  ArrowLeftRight,
  ArrowRightToLine,
  Cloud,
  CopyX,
  FolderSync,
  Images,
  Plus,
  Settings,
  Trash2,
  X,
} from 'lucide-vue-next'
import { useLabelsStore } from '../../stores/labels'
import { useTabsStore, type Tab, type TabKind } from '../../stores/tabs'
import { useTitlebarArea } from '../../composables/useTitlebarArea'
import { useContextMenuStore } from '../../stores/context'
import { menuDivider, menuItem } from '../../utils/menu'

const tabs = useTabsStore()
const labels = useLabelsStore()
const ctxMenu = useContextMenuStore()
const { rect, controlsInset } = useTitlebarArea()

/** 标签图标随页面种类变（文件页是云朵，有颜色标签时换成色点） */
const KIND_ICONS: Record<TabKind, unknown> = {
  files: Cloud,
  gallery: Images,
  transfer: ArrowLeftRight,
  sync: FolderSync,
  recycle: Trash2,
  settings: Settings,
}

const dragging = ref(-1)

/** 标签条高度 = PWA 标题栏可用区的高度（WCO），至少 44px */
const titlebarHeight = computed(() => Math.max(rect.value?.height ?? 0, 44))

/** 标签第一个窗格的路径（颜色标签圆点依据该路径） */
function firstLeafPath(pane: Tab['pane']): string {
  let n = pane
  while (n.type === 'split') n = n.children[0]
  return n.view.path
}

/** 标签 id → 第一个窗格路径的颜色标签（无标签为 null） */
const tabDots = computed<Record<string, string | null>>(() => {
  const out: Record<string, string | null> = {}
  for (const t of tabs.tabs) out[t.id] = t.kind === 'files' ? labels.colorOf(firstLeafPath(t.pane)) : null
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
  tabs.addTab()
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
    menuItem('新建标签页', Plus, () => tabs.addTab()),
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

/** 标签页键盘快捷键（焦点不在输入框时；任何页面都生效） */
function onKeydown(e: KeyboardEvent) {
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
    tabs.addTab()
  } else if (key === 'w' || key === 'W') {
    e.preventDefault()
    if (tabs.activeTabId) tabs.closeTab(tabs.activeTabId)
  }
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
</script>

<template>
  <!-- 横幅第 1 行 = 标题栏区：整行可拖动窗口（WCO），控件自己 no-drag -->
  <header
    class="relative z-30 flex shrink-0 select-none items-stretch gap-1 border-b border-base-border px-1.5 titlebar-drag"
    :style="{ height: `${titlebarHeight}px` }"
  >
    <nav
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
        :title="tabs.tabTitle(tab)"
        @click="tabs.activateTab(tab.id)"
        @auxclick="onAuxClick($event, tab.id)"
        @contextmenu="onTabContextMenu($event, tab.id)"
        @dragstart="onDragStart($event, i)"
        @dragover="onDragOver($event)"
        @drop="onDrop($event, i)"
        @dragend="onDragEnd"
      >
        <!-- 文件页：有颜色标签时以色点代替云朵图标，与标签页路径对应；功能页用自己的图标 -->
        <span
          v-if="tabDots[tab.id]"
          class="h-2 w-2 shrink-0 rounded-full"
          :style="{ background: tabDots[tab.id] ?? undefined }"
        />
        <component :is="KIND_ICONS[tab.kind]" v-else :size="13" class="shrink-0 opacity-60" />
        <span class="min-w-0 flex-1 truncate">{{ tabs.tabTitle(tab) }}</span>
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
        class="icon-btn my-0.5 ml-0.5 shrink-0 self-center titlebar-nodrag"
        title="新建标签页"
        @click="tabs.addTab()"
      >
        <Plus :size="15" />
      </button>
    </nav>

    <!-- 激活标签（z-index:1）盖住这条分隔线，与下方地址行连成一体 -->
    <div class="pointer-events-none absolute inset-x-0 bottom-0 h-px bg-base-border" aria-hidden="true" />

    <!-- 右侧：为原生窗口控制按钮预留宽度，标签条不得伸入 -->
    <div class="shrink-0" :style="{ width: `${controlsInset}px` }" aria-hidden="true" />
  </header>
</template>
