<script setup lang="ts">
import { computed, nextTick } from 'vue'
import { ArrowDown, ArrowUp, FolderOpen, PinOff } from 'lucide-vue-next'
import { useContextMenuStore } from '../../stores/context'
import { useLabelsStore } from '../../stores/labels'
import { usePinsStore } from '../../stores/pins'
import { useSessionStore } from '../../stores/session'
import { useTabsStore } from '../../stores/tabs'
import { menuDivider, menuItem } from '../../utils/menu'
import { basename, isInRoot } from '../../utils/path'
import KindIcon from '../explorer/KindIcon.vue'

const pins = usePinsStore()
const labels = useLabelsStore()
const session = useSessionStore()
const tabs = useTabsStore()
const ctx = useContextMenuStore()

/** 只显示根文件夹内的固定项（账号会话限定可见范围；本机 / 主人恒原样） */
const visible = computed(() =>
  session.scoped ? pins.list.filter((p) => isInRoot(session.root, p)) : pins.list,
)

/** 当前标签聚焦窗格的路径（高亮判断用）；当前标签不是文件页时不高亮 */
const activePath = computed(() => {
  if (tabs.activeKind !== 'files') return ''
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

/** 顶替当前标签页为文件页，并在聚焦窗格导航到该目录（没有标签页则新建） */
function open(path: string) {
  focusPaneRoot(tabs.navigateActive('files', path))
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

function onItemMenu(e: MouseEvent, path: string) {
  // 固定项可能被根文件夹限定过滤（显示下标 ≠ 存储下标），一律按路径反查
  const index = pins.list.indexOf(path)
  if (index === -1) return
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
  <!-- 无固定项时整块不渲染（含分组线）；账号会话只统计根文件夹内的 -->
  <div v-if="visible.length" class="flex min-h-0 flex-1 flex-col">
    <!-- 分组线：主导航与固定项之间只画一条细线、不放文字。横贯侧栏全宽：
         侧栏有 p-2 内边距，用负水平外边距把线顶到侧栏左右边缘，上下各留 6px -->
    <div class="-mx-2 my-1.5 h-px shrink-0 bg-base-border" />
    <div class="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto">
      <button
        v-for="path in visible"
        :key="path"
        class="nav-item"
        :class="{ active: isActive(path) }"
        :title="path"
        @click="open(path)"
        @contextmenu="onItemMenu($event, path)"
      >
        <span class="nav-icon">
          <KindIcon
            :name="basename(path)"
            kind="dir"
            :size="19"
            :color="labels.colorOf(path)"
          />
        </span>
        <span class="truncate">{{ basename(path) }}</span>
      </button>
    </div>
  </div>
</template>
