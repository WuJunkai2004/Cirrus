<script setup lang="ts">
import { computed, nextTick } from 'vue'
import { ArrowDown, ArrowUp, FolderOpen, PinOff } from 'lucide-vue-next'
import { useContextMenuStore } from '../../stores/context'
import { useLabelsStore } from '../../stores/labels'
import { usePinsStore } from '../../stores/pins'
import { useTabsStore } from '../../stores/tabs'
import { useUiStore } from '../../stores/ui'
import { menuDivider, menuItem } from '../../utils/menu'
import { basename } from '../../utils/path'
import KindIcon from '../explorer/KindIcon.vue'

defineProps<{ collapsed: boolean }>()

const pins = usePinsStore()
const labels = useLabelsStore()
const tabs = useTabsStore()
const ui = useUiStore()
const ctx = useContextMenuStore()

/** 当前标签聚焦窗格的路径（高亮判断用） */
const activePath = computed(() => {
  const paneId = tabs.focusedPane[tabs.activeTabId] ?? ''
  return tabs.findView(paneId)?.path ?? ''
})

/** 仅当当前窗格路径与固定项路径完全相等时高亮（进入其子目录不高亮）；比较前归一化结尾斜杠，不动已存数据 */
function isActive(path: string): boolean {
  const norm = (p: string) => (p === '/' ? p : p.replace(/\/+$/, ''))
  const p = activePath.value
  if (!p) return false
  return norm(p) === norm(path)
}

/** 切到 files 视图并在当前标签的聚焦窗格导航（无标签则新建） */
function open(path: string) {
  ui.go('files')
  if (!tabs.tabs.length) {
    const tab = tabs.addTab(path)
    focusPaneRoot(tabs.focusedPane[tab.id] ?? '')
    return
  }
  const tab = tabs.activeTab ?? tabs.tabs[0]
  if (!tab) return
  if (tab.id !== tabs.activeTabId) tabs.activateTab(tab.id)
  const paneId = tabs.focusedPane[tab.id] ?? ''
  if (paneId) tabs.navigate(paneId, path)
  focusPaneRoot(paneId)
}

/** 导航完成后把焦点交给目标窗格根节点，剪切/粘贴/删除等快捷键即时可用（正在输入框输入时不打扰） */
function focusPaneRoot(paneId: string) {
  if (!paneId) return
  void nextTick().then(() => {
    const ae = document.activeElement
    if (ae instanceof HTMLElement && (ae.tagName === 'INPUT' || ae.tagName === 'TEXTAREA' || ae.isContentEditable))
      return
    document.querySelector<HTMLElement>(`[data-pane-root="${paneId}"]`)?.focus({ preventScroll: true })
  })
}

function onItemMenu(e: MouseEvent, index: number, path: string) {
  ctx.show(e, [
    menuItem('打开', FolderOpen, () => open(path)),
    menuDivider(),
    menuItem('上移', ArrowUp, () => pins.move(index, index - 1), { disabled: index === 0 }),
    menuItem('下移', ArrowDown, () => pins.move(index, index + 1), {
      disabled: index === pins.list.length - 1,
    }),
    menuDivider(),
    menuItem('从侧边栏取消固定', PinOff, () => pins.remove(path), { danger: true }),
  ])
}
</script>

<template>
  <!-- 无固定项时什么都不渲染 -->
  <div v-if="pins.list.length" class="flex min-h-0 flex-1 flex-col">
    <!-- 小标题行：两态同高（h-7），固定项纵向位置不随折叠变化。展开：文字左缘对齐标签列
         （侧栏内边距 8 + pl 44 = 52px）；缩起：图标列内一条淡分隔线（宽 = 图标槽 24px，
         mx-auto 后中心正好落在图标列上），色用标签条底部分隔线同款 bg-base-border -->
    <div class="flex h-7 shrink-0 items-center px-2">
      <div v-if="!collapsed" class="flex-1 pl-9 text-[11px] font-medium leading-4 text-faint">
        已固定
      </div>
      <div v-else class="mx-auto h-px w-6 rounded-full bg-base-border"></div>
    </div>
    <div class="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto">
      <button
        v-for="(path, i) in pins.list"
        :key="path"
        class="nav-item"
        :class="{ active: isActive(path) }"
        :title="path"
        @click="open(path)"
        @contextmenu="onItemMenu($event, i, path)"
      >
        <span class="nav-icon">
          <KindIcon
            :name="basename(path)"
            kind="dir"
            :size="19"
            :color="labels.colorOf(path)"
          />
        </span>
        <span v-if="!collapsed" class="truncate">{{ basename(path) }}</span>
      </button>
    </div>
  </div>
</template>
