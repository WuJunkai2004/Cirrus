<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Download, Eye, FolderDown, FolderSearch, Images, Play } from 'lucide-vue-next'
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
const toast = useToastStore()
const transfer = useTransferStore()
const ui = useUiStore()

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

/** 横幅第 2 行的刷新按钮（所有页面同一组导航按钮）：每按一次重新拉一遍 */
watch(
  () => ui.viewRefresh,
  () => reload(),
)

// ---------- 月份槽位（卡片顶部的固定行，滚动区外面） ----------
const scroller = ref<HTMLElement | null>(null)
/** 当前显示的月份下标：滚动区顶缘落在哪个月份节内 */
const monthIdx = ref(0)
/** 槽位标签的透明度 = 当前月自带标题滚出滚动区顶缘的比例（第一个月没有标题，恒 1） */
const slotOpacity = ref(1)
/** 月份自带标题的固定行高（.gallery-month-head 的 height，改 CSS 要同步） */
const MONTH_HEAD_H = 40
let rafId = 0
let resizeOb: ResizeObserver | null = null

const currentMonth = computed(() => gallery.months[monthIdx.value] ?? null)
/** 槽位显示时机：骨架期占位（标题条挪进了槽位），有数据后显示当前月；空态 / 失败态不显示 */
const showSlot = computed(() => currentMonth.value != null || (gallery.loading && !gallery.items.length))

/** 「当前滚到最上面的那个月」：最后一个顶缘已滚过滚动区顶缘的月份节；全都还没滚到则取第一个 */
function computeMonthIndex(): number {
  const cont = scroller.value
  const months = gallery.months
  if (!cont || !months.length) return 0
  const top = cont.getBoundingClientRect().top + 1
  const secs = cont.querySelectorAll<HTMLElement>('.gallery-month')
  let idx = 0
  for (let i = 0; i < secs.length; i++) {
    if (secs[i].getBoundingClientRect().top <= top) idx = i
    else break
  }
  return idx
}

/** 标签淡入比例：自带标题占节的开头 MONTH_HEAD_H px（第一个月除外），节顶缘滚过滚动区
    顶缘多少、淡入多少——标题从内容里「挪」进顶部槽位，同一个月不会同屏都清楚 */
function computeSlotOpacity(idx: number): number {
  const cont = scroller.value
  const months = gallery.months
  if (!cont || idx <= 0 || months.length < 2) return 1
  const sec = cont.querySelectorAll<HTMLElement>('.gallery-month')[idx]
  if (!sec) return 1
  // 标题顶缘就是节顶缘（节没有顶部内边距），用节的盒子量——content-visibility 跳过渲染时
  // 子元素量不到，节的盒子恒可量
  const passed = cont.getBoundingClientRect().top - sec.getBoundingClientRect().top
  return Math.min(1, Math.max(0, passed / MONTH_HEAD_H))
}

/** rAF 节流：一帧至多按当前滚动位置重算一次 */
function scheduleRecompute() {
  if (rafId) return
  rafId = requestAnimationFrame(() => {
    rafId = 0
    monthIdx.value = computeMonthIndex()
    slotOpacity.value = computeSlotOpacity(monthIdx.value)
  })
}

// 列表变化（首次加载 / 筛选切换 / 刷新）后滚动位置可能没动、scroll 事件不会来，立即重算
watch(
  () => gallery.months,
  () => {
    void nextTick().then(scheduleRecompute)
  },
)

onMounted(() => {
  resizeOb = new ResizeObserver(scheduleRecompute)
  if (scroller.value) resizeOb.observe(scroller.value)
})

onBeforeUnmount(() => {
  if (rafId) cancelAnimationFrame(rafId)
  resizeOb?.disconnect()
})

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

/** 顶替当前标签页为文件页：聚焦窗格导航到所在文件夹并选中该文件 */
function locate(it: GalleryItem) {
  const paneId = tabs.navigateActive('files', it.parent)
  const view = tabs.findView(paneId)
  if (view) view.selection = [it.name]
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
  <div class="flex min-h-0 min-w-0 flex-1 flex-col">
    <!-- 页头（横幅第 2 行）：图标 + 标题 + 数量胶囊 -->
    <Teleport to="[data-view-header-slot]">
      <div class="flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
        <Images :size="13" class="shrink-0 opacity-60" />
        <h2 class="shrink-0 whitespace-nowrap text-[13px] font-medium">图片</h2>
        <span
          v-if="gallery.filtered.length"
          class="whitespace-nowrap rounded-full bg-base-content/5 px-2 py-0.5 text-xs text-dim tabular-nums"
        >
          {{ gallery.filtered.length }} 项
        </span>
        <span v-if="gallery.truncated" class="whitespace-nowrap text-xs text-faint">仅显示部分</span>
      </div>
    </Teleport>

    <!-- 命令栏（横幅第 3 行）：分段筛选（刷新在横幅第 2 行的导航按钮里，所有页面同一组） -->
    <Teleport to="[data-view-command-slot]">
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
    </Teleport>

    <!-- 月份槽位：卡片顶部固定行，显示当前滚到最上面的那个月（替代旧的吸顶标题，没有自己的底色）；
         标签透明度跟随该月自带标题滚出顶缘的比例，第一个月 / 骨架期恒 1 -->
    <div v-if="showSlot" class="gallery-month-slot" :class="{ 'is-skeleton': !currentMonth }">
      <div v-if="currentMonth" class="gallery-month-line" :style="{ opacity: slotOpacity }">
        <span class="text-xs font-medium text-faint">{{ yearOf(currentMonth.key) }}</span>
        <span class="text-[15px] font-semibold">{{ monthOf(currentMonth.key) }}</span>
        <span class="text-xs text-dim tabular-nums">{{ currentMonth.items.length }} 项</span>
      </div>
      <template v-else>
        <span class="gallery-sk-bar h-3 w-16" />
        <span class="gallery-sk-bar h-2.5 w-10" />
      </template>
    </div>

    <!-- 滚动内容：不给上下 padding（留白在月份节上），月份节之间 20px 间距；
         除第一个月外每月节开头自带一行标题（随内容滚走，第一个月的标题就是上面的槽位） -->
    <div ref="scroller" class="min-h-0 flex-1 overflow-y-auto px-5" @scroll.passive="scheduleRecompute">
      <!-- 首次加载：骨架屏（与正式版面同列数，加载完不跳） -->
      <div v-if="gallery.loading && !gallery.items.length" class="gallery-skeleton" aria-hidden="true">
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

      <!-- 按月份分节：除第一个月外，节开头自带一行月份标题（静态、随内容滚走、绝不吸顶） -->
      <template v-else>
        <section
          v-for="(m, mi) in gallery.months"
          :key="m.key"
          class="gallery-month"
          :data-gallery-month="m.key"
        >
          <div v-if="mi > 0" class="gallery-month-head" :data-gallery-month-head="m.key">
            <div class="gallery-month-line">
              <span class="text-xs font-medium text-faint">{{ yearOf(m.key) }}</span>
              <span class="text-[15px] font-semibold">{{ monthOf(m.key) }}</span>
              <span class="text-xs text-dim tabular-nums">{{ m.items.length }} 项</span>
            </div>
          </div>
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
  </div>
</template>

<style scoped>
/* ---------- 页头（横幅里）与月份槽位 ---------- */
/* 分段筛选：底槽 + 激活药丸；胶囊 24px + 底槽 2px 内边距 = 28px，与命令栏其它按钮同高 */
.gallery-seg {
  display: inline-flex;
  padding: 2px;
  border-radius: 0.625rem;
  background: color-mix(in srgb, var(--color-base-content) 5%, transparent);
}
.gallery-seg-item {
  height: 24px;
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

/* 当前月份槽位：卡片顶部的固定行（在滚动区外面），没有自己的底色，
   底边线把槽位和滚动区分开；padding 与滚动区的 px-5 对齐。
   外层行只负责 40px 高与垂直居中；三个文字片段的基线对齐在内层 .gallery-month-line
   （is-skeleton 现在只是探针标记：骨架期没有内层行，占位条由外层行直接居中） */
.gallery-month-slot {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
  height: 40px;
  padding: 0 20px;
  border-bottom: 1px solid var(--color-base-border);
}
/* 槽位文字与月份自带标题共用的内层行：年 / 月 / 项数之间基线对齐 */
.gallery-month-line {
  display: flex;
  align-items: baseline;
  gap: 8px;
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

/* 滚动区里每个月自带标题（第一个月不放——顶部槽位就是它的标题）：
   静态行、随内容滚走、无底色无边框，绝不吸顶（吸顶条需要底色，玻璃卡盖不住下面滚过的
   内容）；高 40 与槽位一致，底下留 12px 再接网格。左右内边距为 0：滚动区的 px-5 已经
   把它和网格、槽位文字对齐在同一列（槽位在滚动区外面，所以槽位自己才有 20px） */
.gallery-month-head {
  display: flex;
  align-items: center;
  height: 40px;
  margin-bottom: 12px;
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
</style>
