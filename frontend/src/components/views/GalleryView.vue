<script setup lang="ts">
import { nextTick, onMounted } from 'vue'
import { Download, Eye, FolderDown, FolderSearch, Images, Play, RefreshCw } from 'lucide-vue-next'
import { ApiError } from '../../api/client'
import { pickLocalFolder } from '../../api/dialog'
import { downloadsApi } from '../../api/downloads'
import type { FileItem, GalleryItem } from '../../api/types'
import { useContextMenuStore } from '../../stores/context'
import { useDialogsStore } from '../../stores/dialogs'
import { useGalleryStore } from '../../stores/gallery'
import { useTabsStore } from '../../stores/tabs'
import { useToastStore } from '../../stores/toast'
import { useTransferStore } from '../../stores/transfer'
import { useUiStore } from '../../stores/ui'
import { menuDivider, menuItem } from '../../utils/menu'
import ThumbImg from '../explorer/ThumbImg.vue'

const gallery = useGalleryStore()
const dialogs = useDialogsStore()
const ctx = useContextMenuStore()
const tabs = useTabsStore()
const ui = useUiStore()
const toast = useToastStore()
const transfer = useTransferStore()

onMounted(() => {
  void gallery.load()
})

function reload() {
  void gallery.load(true)
}

/** 预览请求的 item 字段沿用 FileItem 契约（列表条目全部为媒体文件） */
function toFileItem(it: GalleryItem): FileItem {
  return { name: it.name, kind: 'file', size: it.size, modified: it.modified }
}

/** 打开预览：带全表与当前位置，← / → 可跨月份、跨文件夹翻页 */
function open(it: GalleryItem) {
  dialogs.open({
    kind: 'preview',
    item: toFileItem(it),
    path: it.path,
    list: gallery.items,
    index: gallery.indexOf[it.path] ?? 0,
  })
}

function onMenu(e: MouseEvent, it: GalleryItem) {
  ctx.show(e, [
    menuItem('预览', Eye, () => open(it)),
    menuItem('下载', Download, () => void transfer.createDownload(it.path, it.name)),
    menuItem('下载到…', FolderDown, () => void downloadTo(it)),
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
  <div class="h-full overflow-auto p-4">
    <!-- 顶栏：条目数 + 刷新 -->
    <div class="flex items-center gap-2 pb-3">
      <span v-if="gallery.items.length" class="text-sm tabular-nums text-dim">
        {{ gallery.items.length }} 项
      </span>
      <span v-if="gallery.truncated" class="text-xs text-faint">仅显示部分</span>
      <div class="flex-1" />
      <button class="icon-btn" title="刷新" @click="reload">
        <RefreshCw :size="15" :class="{ 'gallery-spinning': gallery.loading }" />
      </button>
    </div>

    <!-- 加载中 -->
    <div
      v-if="gallery.loading && !gallery.items.length"
      class="flex h-64 flex-col items-center justify-center gap-3 text-dim"
    >
      <RefreshCw :size="22" class="gallery-spinning opacity-60" />
      <span class="text-sm">加载中…</span>
    </div>

    <!-- 加载失败 -->
    <div
      v-else-if="gallery.error && !gallery.items.length"
      class="flex h-64 items-center justify-center text-dim"
    >
      <span class="text-sm">加载失败</span>
    </div>

    <!-- 空结果 -->
    <div
      v-else-if="!gallery.items.length"
      class="flex h-64 flex-col items-center justify-center gap-3 text-dim"
    >
      <Images :size="28" class="opacity-40" :stroke-width="1.5" />
      <span class="text-sm">没有图片或视频</span>
    </div>

    <!-- 按月份分节 -->
    <template v-else>
      <section v-for="m in gallery.months" :key="m.key" class="gallery-month">
        <h2 class="gallery-month-title">{{ m.label }}</h2>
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
              <Play :size="11" />
            </span>
          </figure>
        </div>
      </section>
    </template>
  </div>
</template>

<style scoped>
/* 月份分节：整节跳过渲染，几千张时只绘制视口附近（intrinsic-size 为估算占位） */
.gallery-month {
  content-visibility: auto;
  contain-intrinsic-size: auto 480px;
}

/* 月份标题吸顶：玻璃变量做半透明底，盖住滚过的缩略图 */
.gallery-month-title {
  position: sticky;
  top: 0;
  z-index: 10;
  padding: 0.5rem 0.25rem;
  font-size: 0.8125rem;
  font-weight: 600;
  background: color-mix(in srgb, var(--color-base-100) var(--app-glass-alpha, 80%), transparent);
  backdrop-filter: blur(var(--app-blur));
}

.gallery-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
  gap: 4px;
}

.gallery-cell {
  position: relative;
  /* 自成层叠上下文：让下面的占位动画垫在图片之下、格子底色之上 */
  isolation: isolate;
  aspect-ratio: 1 / 1;
  overflow: hidden;
  border-radius: 0.5rem;
  cursor: pointer;
  background: color-mix(in srgb, var(--color-base-content) 3%, transparent);
  transition: opacity 0.15s var(--cirrus-ease);
}
.gallery-cell:hover {
  opacity: 0.85;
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

/* 视频角标：左下角 */
.gallery-badge {
  position: absolute;
  left: 0.375rem;
  bottom: 0.375rem;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 1.25rem;
  height: 1.25rem;
  border-radius: 999px;
  background: rgb(0 0 0 / 0.55);
  color: #fff;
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
