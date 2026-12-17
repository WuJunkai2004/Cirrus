<script setup lang="ts">
import { onMounted, ref } from 'vue'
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
})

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
  <div
    class="h-full overflow-auto p-4 outline-none"
    tabindex="0"
    @keydown="onKeydown"
    @click.self="onBlankClick"
  >
    <!-- 顶栏：标题 + 数量 + 动作 -->
    <div class="flex items-center gap-2 pb-3">
      <h2 class="flex items-center gap-2 text-sm font-semibold">
        <Trash2 :size="16" class="text-primary" />
        回收站
      </h2>
      <span v-if="items.length" class="text-sm tabular-nums text-dim">{{ items.length }} 项</span>
      <div class="flex-1" />
      <button
        class="btn btn-ghost btn-sm rounded-[0.625rem]"
        :disabled="!selection.length"
        @click="restoreSelection"
      >
        <Undo2 :size="14" />
        还原
      </button>
      <button
        class="btn btn-ghost btn-sm rounded-[0.625rem] text-error"
        :disabled="!selection.length"
        @click="confirmDeleteSelection"
      >
        <Trash2 :size="14" />
        彻底删除
      </button>
      <button class="icon-btn" title="刷新" @click="reload">
        <RefreshCw :size="15" :class="{ 'recycle-spinning': loading }" />
      </button>
    </div>

    <!-- 加载中 -->
    <div
      v-if="loading && !items.length"
      class="flex h-64 flex-col items-center justify-center gap-3 text-dim"
    >
      <RefreshCw :size="22" class="recycle-spinning opacity-60" />
      <span class="text-sm">加载中…</span>
    </div>

    <!-- 加载失败 -->
    <div
      v-else-if="error && !items.length"
      class="flex h-64 items-center justify-center text-dim"
    >
      <span class="text-sm">加载失败</span>
    </div>

    <!-- 空状态 -->
    <div
      v-else-if="!items.length"
      class="flex h-64 flex-col items-center justify-center gap-3 text-dim"
    >
      <Trash2 :size="28" class="opacity-40" :stroke-width="1.5" />
      <span class="text-sm">回收站是空的</span>
    </div>

    <!-- 条目列表 -->
    <template v-else>
      <div
        v-for="(it, idx) in items"
        :key="it.id"
        class="file-item grid cursor-default select-none grid-cols-[minmax(0,1fr)_96px_150px_64px] items-center gap-2 rounded-md px-2 py-1 text-sm"
        :class="{ selected: selection.includes(it.id) }"
        :title="it.name"
        @click="onItemClick($event, it, idx)"
        @contextmenu="onItemMenu($event, it)"
      >
        <div class="flex min-w-0 items-center gap-2">
          <KindIcon :name="it.name" :kind="it.is_dir ? 'dir' : 'file'" :size="17" />
          <span class="truncate">{{ it.name }}</span>
        </div>
        <div class="text-right text-xs text-dim">
          <span v-if="!it.is_dir" class="tabular-nums">{{ formatBytes(it.size) }}</span>
          <span v-else>—</span>
        </div>
        <div class="truncate text-xs text-dim" :title="it.trashed_at">{{ formatShortTime(it.trashed_at) }}</div>
        <div v-if="it.remaining_days != null" class="text-right text-xs tabular-nums text-dim">
          {{ it.remaining_days }} 天
        </div>
      </div>

      <!-- 游标翻页 -->
      <div v-if="nextCursor" class="flex justify-center pt-2">
        <button
          class="btn btn-ghost btn-sm rounded-[0.625rem]"
          :disabled="loadingMore"
          @click="loadMore"
        >
          加载更多
        </button>
      </div>
    </template>
  </div>
</template>

<style scoped>
.recycle-spinning {
  animation: recycle-spin 1s linear infinite;
}
@keyframes recycle-spin {
  to {
    transform: rotate(360deg);
  }
}
</style>
