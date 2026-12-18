<script setup lang="ts">
import { nextTick, onMounted } from 'vue'
import { Download, Eye, FolderDown, FolderSearch, Images, Play, RefreshCw } from 'lucide-vue-next'
import { ApiError } from '../../api/client'
import { pickLocalFolder } from '../../api/dialog'
import { downloadsApi } from '../../api/downloads'
import type { FileItem, GalleryItem } from '../../api/types'
import { useContextMenuStore } from '../../stores/context'
import { useDialogsStore } from '../../stores/dialogs'
import { useGalleryStore, type GalleryFilter } from '../../stores/gallery'
import { useTabsStore } from '../../stores/tabs'
import { useToastStore } from '../../stores/toast'
import { useTransferStore } from '../../stores/transfer'
import { useUiStore } from '../../stores/ui'
import { menuDivider, menuItem } from '../../utils/menu'
import { isRemoteSession } from '../../utils/remote'
import ThumbImg from '../explorer/ThumbImg.vue'

const gallery = useGalleryStore()
const dialogs = useDialogsStore()
const ctx = useContextMenuStore()
const tabs = useTabsStore()
const ui = useUiStore()
const toast = useToastStore()
const transfer = useTransferStore()

/** 页头分段筛选选项 */
const FILTERS: Array<{ value: GalleryFilter; label: string }> = [
  { value: 'all', label: '全部' },
  { value: 'image', label: '图片' },
  { value: 'video', label: '视频' },
]

onMounted(() => {
  void gallery.load()
})

function reload() {
  void gallery.load(true)
}

/** `YYYY-MM` → 「2026」 */
function yearOf(key: string): string {
  return key.slice(0, 4)
}

/** `YYYY-MM` → 「12 月」 */
function monthOf(key: string): string {
  return `${Number(key.slice(5, 7))} 月`
}

/** 预览请求的 item 字段沿用 FileItem 契约（列表条目全部为媒体文件） */
function toFileItem(it: GalleryItem): FileItem {
  return { name: it.name, kind: 'file', size: it.size, modified: it.modified }
}

/** 打开预览：带当前筛选结果与位置，← / → 只在筛选内翻页 */
function open(it: GalleryItem) {
  dialogs.open({
    kind: 'preview',
    item: toFileItem(it),
    path: it.path,
    list: gallery.filtered,
    index: gallery.indexOf[it.path] ?? 0,
  })
}

function onMenu(e: MouseEvent, it: GalleryItem) {
  ctx.show(e, [
    menuItem('预览', Eye, () => open(it)),
    menuItem('下载', Download, () => void transfer.createDownload(it.path, it.name)),
    // 「下载到…」落盘到运行 Cirrus 那台电脑的本机文件夹，远程会话没有这个能力
    ...(!isRemoteSession ? [menuItem('下载到…', FolderDown, () => void downloadTo(it))] : []),
    menuDivider(),
    menuItem('定位到文件夹', FolderSearch, () => locate(it)),
  ])
}

/** 下载到本机文件夹；目标已有同名项时（后端 409 冲突）询问是否覆盖 */
async function downloadTo(it: GalleryItem) {
  const localDir = await pickLocalFolder()
  if (!localDir) return
  await startLocalDownload([it.path], localDir, false)
}

async function startLocalDownload(paths: string[], localDir: string, overwrite: boolean) {
  try {
    await downloadsApi.local({ paths, local_dir: localDir, overwrite })
    toast.success('已开始下载')
  } catch (e) {
    if (e instanceof ApiError && e.isConflict && !overwrite) {
      dialogs.open({
        kind: 'confirm',
        title: '目标文件夹已有同名项',
        message: '是否覆盖目标文件夹中的同名文件？',
        confirmText: '覆盖',
        submit: () => startLocalDownload(paths, localDir, true),
      })
    }
    // 其余错误已由 client 统一弹 toast
  }
}

/** 切到 files 视图，当前标签的聚焦窗格导航到所在文件夹并尝试选中该文件 */
function locate(it: GalleryItem) {
  ui.go('files')
  if (!tabs.tabs.length) {
    const tab = tabs.addTab(it.parent)
    focusPaneRoot(tabs.focusedPane[tab.id] ?? '')
    return
  }
  const tab = tabs.activeTab ?? tabs.tabs[0]
  if (!tab) return
  if (tab.id !== tabs.activeTabId) tabs.activateTab(tab.id)
  const paneId = tabs.focusedPane[tab.id] ?? ''
  if (paneId) {
    tabs.navigate(paneId, it.parent)
    const view = tabs.findView(paneId)
    if (view) view.selection = [it.name]
  }
  focusPaneRoot(paneId)
}

/** 导航完成后把焦点交给目标窗格根节点（正在输入框输入时不打扰） */
function focusPaneRoot(paneId: string) {
  if (!paneId) return
  void nextTick().then(() => {
    const ae = document.activeElement
    if (ae instanceof HTMLElement && (ae.tagName === 'INPUT' || ae.tagName === 'TEXTAREA' || ae.isContentEditable))
      return
    document.querySelector<HTMLElement>(`[data-pane-root="${paneId}"]`)?.focus({ preventScroll: true })
  })
}
</script>

<template>
  <div class="h-full p-2 pt-0">
    <section class="cirrus-glass flex h-full flex-col overflow-hidden rounded-2xl">
      <!-- 页头：标题 + 数量 / 分段筛选 + 刷新 -->
      <header class="gallery-header">
        <div class="flex min-w-0 items-center gap-2">
          <Images :size="17" class="shrink-0 text-primary" />
          <h2 class="text-sm font-semibold">图片</h2>
          <span
            v-if="gallery.filtered.length"
            class="rounded-full bg-base-content/5 px-2 py-0.5 text-xs text-dim tabular-nums"
          >
            {{ gallery.filtered.length }} 项
          </span>
          <span v-if="gallery.truncated" class="text-xs text-faint">仅显示部分</span>
        </div>
        <div class="flex shrink-0 items-center gap-2">
          <div class="gallery-seg">
            <button
              v-for="f in FILTERS"
              :key="f.value"
              type="button"
              class="gallery-seg-item"
              :class="{ active: gallery.filter === f.value }"
              @click="gallery.filter = f.value"
            >
              {{ f.label }}
            </button>
          </div>
          <button class="icon-btn" title="刷新" @click="reload">
            <RefreshCw :size="15" :class="{ 'gallery-spinning': gallery.loading }" />
          </button>
        </div>
      </header>

      <!-- 滚动内容：不给上下 padding，吸顶标题贴住容器顶缘；留白在月份节上 -->
      <div class="min-h-0 flex-1 overflow-y-auto px-5">
        <!-- 首次加载：骨架屏（与正式版面同列数，加载完不跳） -->
        <div v-if="gallery.loading && !gallery.items.length" class="gallery-skeleton" aria-hidden="true">
          <div class="gallery-sk-row">
            <span class="gallery-sk-bar h-3 w-16" />
            <span class="gallery-sk-bar h-2.5 w-10" />
          </div>
          <div class="gallery-grid">
            <div v-for="i in 21" :key="i" class="gallery-cell" />
          </div>
        </div>

        <!-- 加载失败 -->
        <div v-else-if="gallery.error && !gallery.items.length" class="gallery-state">
          <div class="gallery-state-icon bg-error/10 text-error">
            <Images :size="26" :stroke-width="1.5" />
          </div>
          <p class="text-sm font-medium">加载失败</p>
          <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="reload">重试</button>
        </div>

        <!-- 空结果（含筛选后为空） -->
        <div v-else-if="!gallery.filtered.length" class="gallery-state">
          <div class="gallery-state-icon bg-primary/10 text-primary">
            <Images :size="26" :stroke-width="1.5" />
          </div>
          <p class="text-sm font-medium">没有图片或视频</p>
        </div>

        <!-- 按月份分节 -->
        <template v-else>
          <section v-for="m in gallery.months" :key="m.key" class="gallery-month">
            <h2 class="gallery-month-title">
              <span class="text-xs font-medium text-faint">{{ yearOf(m.key) }}</span>
              <span class="text-[15px] font-semibold">{{ monthOf(m.key) }}</span>
              <span class="text-xs text-dim tabular-nums">{{ m.items.length }} 项</span>
            </h2>
            <div class="gallery-grid">
              <figure
                v-for="it in m.items"
                :key="it.path"
                class="gallery-cell"
                :title="it.name"
                @click="open(it)"
                @contextmenu="onMenu($event, it)"
              >
                <ThumbImg :path="it.path" :version="`${it.size}-${it.modified}`" :alt="it.name" />
                <span v-if="it.media === 'video'" class="gallery-badge">
                  <Play :size="11" fill="currentColor" />
                </span>
              </figure>
            </div>
          </section>
        </template>
      </div>
    </section>
  </div>
</template>

<style scoped>
/* ---------- 页头 ---------- */
.gallery-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-shrink: 0;
  height: 52px;
  padding: 0 20px;
  border-bottom: 1px solid var(--color-base-border);
}

/* 分段筛选：底槽 + 激活药丸 */
.gallery-seg {
  display: inline-flex;
  padding: 2px;
  border-radius: 0.625rem;
  background: color-mix(in srgb, var(--color-base-content) 5%, transparent);
}
.gallery-seg-item {
  height: 28px;
  padding: 0 12px;
  border-radius: 0.5rem;
  font-size: 12px;
  cursor: pointer;
  color: color-mix(in srgb, var(--color-base-content) 55%, transparent);
  transition:
    background-color 0.2s var(--cirrus-ease),
    color 0.2s var(--cirrus-ease);
}
.gallery-seg-item:hover {
  color: color-mix(in srgb, var(--color-base-content) 78%, transparent);
}
.gallery-seg-item.active {
  background: var(--color-base-100);
  font-weight: 500;
  color: var(--color-base-content);
  box-shadow: 0 1px 2px rgb(0 0 0 / 0.05);
}

/* ---------- 月份节 ---------- */
/* 整节跳过渲染，几千张时只绘制视口附近（intrinsic-size 为估算占位） */
.gallery-month {
  padding-bottom: 20px;
  content-visibility: auto;
  contain-intrinsic-size: auto 480px;
}
.gallery-month:first-child {
  padding-top: 12px;
}
.gallery-month:last-child {
  padding-bottom: 24px;
}

/* 标题吸顶：浮层级的不透明底（与卡面同色），盖住滚过的缩略图 */
.gallery-month-title {
  position: sticky;
  top: 0;
  z-index: 10;
  height: 40px;
  display: flex;
  align-items: baseline;
  gap: 8px;
  padding: 0 2px;
  border-bottom: 1px solid var(--color-base-border);
  background: color-mix(in srgb, var(--color-base-100) var(--app-glass-strong-alpha, 88%), transparent);
  backdrop-filter: blur(var(--app-blur));
}

/* ---------- 网格与格子 ---------- */
.gallery-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(148px, 1fr));
  gap: 8px;
}

.gallery-cell {
  position: relative;
  margin: 0;
  /* 自成层叠上下文：让下面的占位动画垫在图片之下、格子底色之上 */
  isolation: isolate;
  aspect-ratio: 1 / 1;
  overflow: hidden;
  border-radius: 0.75rem;
  cursor: pointer;
  background: color-mix(in srgb, var(--color-base-content) 4%, transparent);
  transition: box-shadow 0.35s var(--cirrus-ease);
}

/* 内描边覆盖层：浅色照片不至于和卡面糊在一起 */
.gallery-cell::after {
  content: '';
  position: absolute;
  inset: 0;
  border-radius: inherit;
  pointer-events: none;
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--color-base-content) 8%, transparent);
  transition: box-shadow 0.35s var(--cirrus-ease);
}

.gallery-cell :deep(img) {
  transition: transform 0.35s var(--cirrus-ease);
}
.gallery-cell:hover {
  box-shadow: 0 4px 14px rgb(0 0 0 / 0.12);
}
.gallery-cell:hover::after {
  box-shadow: inset 0 0 0 2px color-mix(in srgb, var(--color-primary) 45%, transparent);
}
.gallery-cell:hover :deep(img) {
  transform: scale(1.04);
}
.gallery-cell:active :deep(img) {
  transform: scale(0.98);
  transition-duration: 0.12s;
}

/* 加载中的占位：缩略图首次生成要下载原图，先以扫光提示「在加载」；图片（不透明）加载后盖在上面。
   回退成图标（子元素为 div）时不需要 */
.gallery-cell:not(:has(> div))::before {
  content: '';
  position: absolute;
  inset: 0;
  z-index: -1;
  background: linear-gradient(
    100deg,
    transparent 20%,
    color-mix(in srgb, var(--color-base-content) 7%, transparent) 50%,
    transparent 80%
  );
  background-size: 200% 100%;
  animation: gallery-shimmer 1.4s linear infinite;
}
@keyframes gallery-shimmer {
  to {
    background-position: -200% 0;
  }
}
@media (prefers-reduced-motion: reduce) {
  .gallery-cell::before {
    animation: none;
  }
}

/* 视频角标：左下角毛玻璃胶囊 */
.gallery-badge {
  position: absolute;
  left: 8px;
  bottom: 8px;
  display: flex;
  align-items: center;
  justify-content: center;
  height: 22px;
  min-width: 22px;
  padding: 0 7px;
  border-radius: 999px;
  background: rgb(0 0 0 / 0.45);
  backdrop-filter: blur(8px);
  box-shadow: inset 0 0 0 1px rgb(255 255 255 / 0.18);
  color: #fff;
}

/* ---------- 骨架屏 ---------- */
.gallery-skeleton {
  padding-top: 12px;
}
.gallery-sk-row {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 40px;
  padding: 0 2px;
}
.gallery-sk-bar {
  border-radius: 999px;
  background-color: color-mix(in srgb, var(--color-base-content) 7%, transparent);
  background-image: linear-gradient(
    100deg,
    transparent 20%,
    color-mix(in srgb, var(--color-base-content) 8%, transparent) 50%,
    transparent 80%
  );
  background-size: 200% 100%;
  animation: gallery-shimmer 1.4s linear infinite;
}
.gallery-skeleton .gallery-cell {
  cursor: default;
}
@media (prefers-reduced-motion: reduce) {
  .gallery-sk-bar {
    animation: none;
  }
}

/* ---------- 空态 / 失败态 ---------- */
.gallery-state {
  display: flex;
  height: 100%;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 12px;
}
.gallery-state-icon {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 56px;
  height: 56px;
  border-radius: 999px;
}

.gallery-spinning {
  animation: gallery-spin 1s linear infinite;
}
@keyframes gallery-spin {
  to {
    transform: rotate(360deg);
  }
}
</style>
