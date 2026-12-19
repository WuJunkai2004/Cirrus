<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { RefreshCw, Trash2, Undo2 } from 'lucide-vue-next'
import { recycleApi } from '../../api/recycle'
import type { RecycleItem } from '../../api/types'
import { useContextMenuStore } from '../../stores/context'
import { useDialogsStore } from '../../stores/dialogs'
import { useTabsStore } from '../../stores/tabs'
import { useToastStore } from '../../stores/toast'
import { formatBytes, formatShortTime } from '../../utils/format'
import { menuItem } from '../../utils/menu'
import { hasOpenModal } from '../common/modalStack'
import KindIcon from '../explorer/KindIcon.vue'

const ctx = useContextMenuStore()
const dialogs = useDialogsStore()
const tabs = useTabsStore()
const toast = useToastStore()

const items = ref<RecycleItem[]>([])
/** 下一页游标；null = 没有更多页 */
const nextCursor = ref<string | null>(null)
const loading = ref(false)
const loadingMore = ref(false)
const error = ref(false)
/** 选中条目的 id */
const selection = ref<string[]>([])
/** Shift 连选锚点（列表下标） */
const anchor = ref(-1)

onMounted(() => {
  void load()
  // 列头在滚动区外，滚动条出现 / 消失会改变行可见宽度，跟着补齐列头的右缩进
  resizeOb = new ResizeObserver(measureGutter)
  if (scroller.value) resizeOb.observe(scroller.value)
})

onBeforeUnmount(() => {
  resizeOb?.disconnect()
})

// ---------- 布局 ----------
const scroller = ref<HTMLElement | null>(null)
/** 滚动区滚动条占的宽度：列头在滚动区外，右端要补上它才能与行的四列右缘对齐 */
const gutter = ref(0)
let resizeOb: ResizeObserver | null = null

function measureGutter() {
  const el = scroller.value
  if (el) gutter.value = el.offsetWidth - el.clientWidth
}

async function load() {
  loading.value = true
  error.value = false
  try {
    const page = await recycleApi.list()
    items.value = page.items
    nextCursor.value = page.next_cursor
    selection.value = []
    anchor.value = -1
  } catch {
    // 错误已由 client 统一弹 toast
    error.value = true
  } finally {
    loading.value = false
  }
}

function reload() {
  void load()
}

/** 追加下一页 */
async function loadMore() {
  if (!nextCursor.value || loadingMore.value) return
  loadingMore.value = true
  try {
    const page = await recycleApi.list(nextCursor.value)
    items.value = [...items.value, ...page.items]
    nextCursor.value = page.next_cursor
  } catch {
    // 错误已由 client 统一弹 toast
  } finally {
    loadingMore.value = false
  }
}

// ---------- 展示辅助 ----------
/** 是否显示固定列头：有内容，或首次加载中（骨架行与列头共用同一套列模板） */
const showHead = computed(() => items.value.length > 0 || (loading.value && !items.value.length))

/** 剩余天数胶囊的分档样式：>7 灰、1~7 警示、0 今天（红） */
function remainingClass(days: number): string {
  if (days <= 0) return 'bg-error/10 text-error'
  if (days <= 7) return 'bg-warning/12 text-warning'
  return 'bg-base-content/6 text-dim'
}

/** 剩余天数胶囊文案；0 天当天到期 */
function remainingText(days: number): string {
  return days <= 0 ? '今天' : `${days} 天`
}

/** 骨架行名称条的宽度，按行循环取用（避免 8 条齐刷刷） */
const skeletonWidths = ['42%', '58%', '36%', '50%', '44%', '62%', '38%', '54%']

// ---------- 选择 ----------
function onItemClick(e: MouseEvent, it: RecycleItem, idx: number) {
  if (e.shiftKey && anchor.value >= 0) {
    const a = Math.min(anchor.value, idx)
    const b = Math.max(anchor.value, idx)
    selection.value = items.value.slice(a, b + 1).map((i) => i.id)
  } else if (e.ctrlKey || e.metaKey) {
    selection.value = selection.value.includes(it.id)
      ? selection.value.filter((id) => id !== it.id)
      : [...selection.value, it.id]
    anchor.value = idx
  } else {
    selection.value = [it.id]
    anchor.value = idx
  }
}

function onBlankClick() {
  selection.value = []
  anchor.value = -1
}

/** 点列表空白处（行列表内边距 / 滚动容器空区）清空选区；行、按钮、列头除外 */
function onListClick(e: MouseEvent) {
  const el = e.target
  if (!(el instanceof Element)) return
  if (el.closest('[data-recycle-row], [data-recycle-head], button')) return
  onBlankClick()
}

function selectAll() {
  selection.value = items.value.map((i) => i.id)
}

function onItemMenu(e: MouseEvent, it: RecycleItem) {
  if (!selection.value.includes(it.id)) {
    selection.value = [it.id]
    anchor.value = items.value.indexOf(it)
  }
  ctx.show(e, [
    menuItem('还原', Undo2, () => void restoreSelection()),
    menuItem('彻底删除', Trash2, () => confirmDeleteSelection(), { danger: true }),
  ])
}

// ---------- 还原 / 彻底删除 ----------
/** 后端单次最多 100 个 id：分批顺序执行，返回成功的 id */
async function runBatches(ids: string[], call: (batch: string[]) => Promise<unknown>): Promise<string[]> {
  const okIds: string[] = []
  for (let i = 0; i < ids.length; i += 100) {
    const batch = ids.slice(i, i + 100)
    try {
      await call(batch)
      okIds.push(...batch)
    } catch {
      // 失败原因已由 client 统一弹 toast
    }
  }
  return okIds
}

function removeItems(ids: string[]) {
  const gone = new Set(ids)
  items.value = items.value.filter((i) => !gone.has(i.id))
  selection.value = selection.value.filter((id) => !gone.has(id))
  anchor.value = -1
}

async function restoreSelection() {
  const ids = [...selection.value]
  if (!ids.length) return
  const okIds = await runBatches(ids, (b) => recycleApi.restore(b))
  if (okIds.length) {
    removeItems(okIds)
    // 还原回原位置，文件视图要重新拉列表
    tabs.bumpRefresh()
    toast.success(okIds.length === 1 ? '已还原' : `已还原 ${okIds.length} 项`)
  }
  if (okIds.length < ids.length) toast.error(`${ids.length - okIds.length} 项还原失败`)
}

function confirmDeleteSelection() {
  const ids = [...selection.value]
  if (!ids.length) return
  dialogs.open({
    kind: 'confirm',
    title: `彻底删除 ${ids.length} 项？`,
    message: '无法撤销。',
    confirmText: '彻底删除',
    danger: true,
    submit: async () => {
      const okIds = await runBatches(ids, (b) => recycleApi.delete(b))
      if (okIds.length) {
        removeItems(okIds)
        toast.success(okIds.length === 1 ? '已彻底删除' : `已彻底删除 ${okIds.length} 项`)
      }
      if (okIds.length < ids.length) toast.error(`${ids.length - okIds.length} 项删除失败`)
    },
  })
}

// ---------- 键盘 ----------
function onKeydown(e: KeyboardEvent) {
  // 弹窗开着时（如删除确认框，焦点可能仍在列表按钮上）底层视图快捷键不动作
  if (hasOpenModal()) return
  const el = e.target
  if (el instanceof HTMLElement && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable)) return
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'a') {
    e.preventDefault()
    selectAll()
  } else if (e.key === 'Delete') {
    e.preventDefault()
    confirmDeleteSelection()
  }
}
</script>

<template>
  <div class="flex min-h-0 min-w-0 flex-1 flex-col">
    <!-- 页头：经 Teleport 放进横幅第 2 行（44px 行与底边线由外壳提供） -->
    <Teleport to="[data-view-header-slot]">
      <div class="flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
        <Trash2 :size="17" class="shrink-0 text-primary" />
        <h2 class="shrink-0 whitespace-nowrap text-sm font-semibold">回收站</h2>
        <span
          v-if="items.length"
          class="whitespace-nowrap rounded-full bg-base-content/5 px-2 py-0.5 text-xs text-dim tabular-nums"
        >
          {{ items.length }} 项
        </span>
        <span
          v-if="selection.length"
          class="whitespace-nowrap rounded-full bg-primary/12 px-2 py-0.5 text-xs text-primary tabular-nums"
        >
          已选 {{ selection.length }} 项
        </span>
      </div>
      <div class="flex shrink-0 items-center gap-1">
        <button
          class="recycle-tight btn btn-ghost btn-sm rounded-[0.625rem]"
          :disabled="!selection.length"
          @click="restoreSelection"
        >
          <Undo2 :size="14" />
          还原
        </button>
        <button
          class="recycle-tight btn btn-ghost btn-sm rounded-[0.625rem] text-error"
          :disabled="!selection.length"
          @click="confirmDeleteSelection"
        >
          <Trash2 :size="14" />
          彻底删除
        </button>
        <button class="recycle-tight icon-btn" title="刷新" @click="reload">
          <RefreshCw :size="15" :class="{ 'recycle-spinning': loading }" />
        </button>
      </div>
    </Teleport>

    <!-- 列头：卡片顶部的固定行（滚动区外面，没有自己的底色，行在滚动区里从它下方滚过） -->
    <div v-if="showHead" data-recycle-head class="shrink-0 border-b border-base-border">
      <div
        class="recycle-grid mx-3 h-9 items-center px-2 text-xs text-faint"
        :style="{ marginRight: `calc(0.75rem + ${gutter}px)` }"
      >
        <span class="truncate">名称</span>
        <span class="text-right">大小</span>
        <span class="truncate">删除时间</span>
        <span class="text-right">剩余</span>
      </div>
    </div>

    <!-- 列表区：行列表上下各留 8px -->
    <div
      ref="scroller"
      class="min-h-0 flex-1 overflow-y-auto outline-none"
      tabindex="0"
      @keydown="onKeydown"
      @click="onListClick"
    >

        <!-- 首次加载：骨架行 + 扫光 -->
        <div v-if="loading && !items.length" class="py-2">
          <div v-for="i in 8" :key="i" class="recycle-grid mx-3 h-9 items-center px-2">
            <div class="recycle-skel h-2.5 rounded-full" :style="{ width: skeletonWidths[(i - 1) % skeletonWidths.length] }" />
            <div class="recycle-skel ml-auto h-2.5 w-10 rounded-full" />
            <div class="recycle-skel h-2.5 w-24 rounded-full" />
            <div class="recycle-skel ml-auto h-2.5 w-9 rounded-full" />
          </div>
        </div>

        <!-- 加载失败 -->
        <div v-else-if="error && !items.length" class="flex h-full flex-col items-center justify-center gap-3">
          <div class="flex size-14 items-center justify-center rounded-full bg-error/10 text-error">
            <Trash2 :size="26" :stroke-width="1.5" />
          </div>
          <span class="text-sm font-medium">加载失败</span>
          <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="reload">重试</button>
        </div>

        <!-- 空状态 -->
        <div v-else-if="!items.length" class="flex h-full flex-col items-center justify-center gap-3">
          <div class="flex size-14 items-center justify-center rounded-full bg-base-content/6 text-dim">
            <Trash2 :size="26" :stroke-width="1.5" />
          </div>
          <span class="text-sm font-medium">回收站是空的</span>
        </div>

        <!-- 条目列表 -->
        <template v-else>
          <div class="py-2">
            <div
              v-for="(it, idx) in items"
              :key="it.id"
              data-recycle-row
              class="recycle-grid file-item mx-3 h-9 cursor-default select-none items-center px-2 text-sm"
              :class="{ selected: selection.includes(it.id) }"
              :title="it.name"
              @click="onItemClick($event, it, idx)"
              @contextmenu="onItemMenu($event, it)"
            >
              <div class="flex min-w-0 items-center gap-2">
                <KindIcon :name="it.name" :kind="it.is_dir ? 'dir' : 'file'" :size="17" />
                <span class="truncate">{{ it.name }}</span>
              </div>
              <div class="text-right text-xs text-dim tabular-nums">
                <span v-if="!it.is_dir">{{ formatBytes(it.size) }}</span>
                <span v-else>—</span>
              </div>
              <div class="truncate text-xs text-dim" :title="it.trashed_at">{{ formatShortTime(it.trashed_at) }}</div>
              <div class="flex justify-end">
                <span
                  v-if="it.remaining_days != null"
                  class="flex h-[18px] items-center rounded-full px-2 text-[11px] tabular-nums"
                  :class="remainingClass(it.remaining_days)"
                >
                  {{ remainingText(it.remaining_days) }}
                </span>
                <span v-else class="text-xs text-faint">—</span>
              </div>
            </div>
          </div>

          <!-- 游标翻页 -->
          <div v-if="nextCursor" class="my-3 flex justify-center">
            <button
              class="btn btn-ghost btn-sm rounded-[0.625rem]"
              :disabled="loadingMore"
              @click="loadMore"
            >
              <span v-if="loadingMore" class="loading loading-spinner loading-xs" />
              <template v-else>加载更多</template>
            </button>
          </div>
        </template>
    </div>
  </div>
</template>

<style scoped>
/* 横幅行高 44px，控件统一收紧到 28px（.btn-sm / .icon-btn 默认更高） */
.recycle-tight.btn,
.recycle-tight.icon-btn {
  height: 1.75rem;
  min-height: 1.75rem;
}
.recycle-tight.icon-btn {
  width: 1.75rem;
}

.recycle-spinning {
  animation: recycle-spin 1s linear infinite;
}
@keyframes recycle-spin {
  to {
    transform: rotate(360deg);
  }
}

/* 表格列模板：列头 / 行 / 骨架共用同一套，保证四列左右边缘对齐。
   列间距 16px：「大小」右对齐、「删除时间」左对齐，两个列头之间才不至于挤成一句 */
.recycle-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 96px 150px 72px;
  gap: 1rem;
}

/* 骨架条与扫光 */
.recycle-skel {
  position: relative;
  overflow: hidden;
  background: color-mix(in srgb, var(--color-base-content) 6%, transparent);
}
.recycle-skel::after {
  content: '';
  position: absolute;
  inset: 0;
  transform: translateX(-100%);
  background: linear-gradient(
    90deg,
    transparent,
    color-mix(in srgb, var(--color-base-content) 10%, transparent),
    transparent
  );
  animation: recycle-shimmer 1.4s linear infinite;
}
@keyframes recycle-shimmer {
  to {
    transform: translateX(100%);
  }
}
</style>
