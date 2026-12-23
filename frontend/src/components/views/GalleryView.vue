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
  () => reload()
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

/** rAF 节流：一帧至多按当前滚动位置重算一次（顺带刷新刻度条的几何） */
function scheduleRecompute() {
  if (rafId) return
  rafId = requestAnimationFrame(() => {
    rafId = 0
    monthIdx.value = computeMonthIndex()
    slotOpacity.value = computeSlotOpacity(monthIdx.value)
    refreshRailGeo()
  })
}

// 列表变化（首次加载 / 筛选切换 / 刷新）后滚动位置可能没动、scroll 事件不会来，立即重算
watch(
  () => gallery.months,
  () => {
    hoverIdx.value = -1
    void nextTick().then(scheduleRecompute)
  }
)

onMounted(() => {
  resizeOb = new ResizeObserver(scheduleRecompute)
  if (scroller.value) resizeOb.observe(scroller.value)
  refreshRailGeo()
})

onBeforeUnmount(() => {
  if (rafId) cancelAnimationFrame(rafId)
  resizeOb?.disconnect()
  if (nearTimer) window.clearTimeout(nearTimer)
  if (scrollTimer) window.clearTimeout(scrollTimer)
})

// ---------- 月份刻度条（滚动区右缘的覆盖层：指针靠到右缘 / 正在滚动时淡入，其余时间完全不可见） ----------
/** 等距间距（相邻两条中心距，默认 16、放不下缩到最小 4）、第一条中心的 y（相对根）
    与两种刻度的长度（实测格子右缘放不下时按比例缩短；右端锚在滚动条左侧 2px） */
const railGap = ref(16)
const railTop = ref(16)
const tickLong = ref(10)
const tickShort = ref(6)
const sbWidth = ref(0)
/** 指针在右缘区（距滚动区右缘 ≤ 24px、落在滚动区上下范围内）；离开后留 160ms 缓冲防边界抖动 */
const pointerNearRight = ref(false)
/** 因滚动而显示：最后一次滚动事件 800ms 后淡出（指针在右缘区时 railShown 不受它影响） */
const scrollGlow = ref(false)
/** 悬停的刻度下标（-1 = 无） */
const hoverIdx = ref(-1)
/** 逻辑状态：决定显示才写 shown；开始淡出立刻写 hidden（淡入 150ms / 淡出 200ms 交给 CSS） */
const railShown = computed(() => dialogs.stack.length === 0 && (pointerNearRight.value || scrollGlow.value))
/** 右缘判定用的滚动区矩形缓存：rAF 重算时刷新，pointermove 只读缓存、不强制布局 */
let edgeRect: { right: number; top: number; bottom: number } | null = null
let nearTimer = 0
let scrollTimer = 0

/** 刻度几何全在这里实测：滚动条宽度（offsetWidth − clientWidth）、可用高度里的等距间距、
    长刻度可用宽度（格子右缘到刻度右端）。滚动 / 尺寸变化都经 scheduleRecompute 走 rAF */
function refreshRailGeo() {
  const cont = scroller.value
  if (!cont) return
  const r = cont.getBoundingClientRect()
  edgeRect = { right: r.right, top: r.top, bottom: r.bottom }
  const sb = cont.offsetWidth - cont.clientWidth
  sbWidth.value = sb
  const months = gallery.months
  if (months.length < 2) return
  // 等距：默认中心距 16px，整组超出「上 16 / 下 48」的可用高度时缩小间距（最小 4px）；整组垂直居中
  const avail = Math.max(0, cont.clientHeight - 16 - 48)
  const gap = Math.min(16, Math.max(4, Math.floor(avail / (months.length - 1))))
  railGap.value = gap
  railTop.value = 16 + (avail - (months.length - 1) * gap) / 2
  // 长刻度的左端不许进入格子区域：可用宽度 = 刻度右端（滚动条左侧 2px）到格子右缘（实测网格矩形）的距离
  const grid = cont.querySelector<HTMLElement>('.gallery-grid')
  const room = grid ? r.right - sb - 2 - grid.getBoundingClientRect().right : 16
  const long = Math.max(2, Math.min(10, (room * 10) / 16))
  tickLong.value = long
  tickShort.value = long * 0.6
}

/** 第 i 条刻度的 top（相对根）：中心对齐在等距网格上，可点击区恒 16px 高 */
function tickTop(i: number): number {
  return railTop.value + i * railGap.value - 8
}

function onPointerMove(e: PointerEvent) {
  const rt = edgeRect
  if (!rt) return
  const near = e.clientX >= rt.right - 24 && e.clientY >= rt.top && e.clientY <= rt.bottom
  if (near) {
    if (nearTimer) {
      window.clearTimeout(nearTimer)
      nearTimer = 0
    }
    pointerNearRight.value = true
  } else if (pointerNearRight.value && !nearTimer) {
    nearTimer = window.setTimeout(() => {
      nearTimer = 0
      pointerNearRight.value = false
    }, 160)
  }
}

function onPointerLeave() {
  if (nearTimer) {
    window.clearTimeout(nearTimer)
    nearTimer = 0
  }
  pointerNearRight.value = false
  hoverIdx.value = -1
}

function onTickLeave(i: number) {
  if (hoverIdx.value === i) hoverIdx.value = -1
}

/** 滚动区自己的 scroll 处理：既重算槽位，也让刻度条显示 800ms */
function onRailScroll() {
  scheduleRecompute()
  scrollGlow.value = true
  if (scrollTimer) window.clearTimeout(scrollTimer)
  scrollTimer = window.setTimeout(() => {
    scrollTimer = 0
    scrollGlow.value = false
  }, 800)
}

/** 刻度条在滚动区外面：把 wheel 转给滚动区，落在刻度上时列表照常滚 */
function onRailWheel(e: WheelEvent) {
  const cont = scroller.value
  if (!cont) return
  e.preventDefault()
  cont.scrollTop += e.deltaY
}

/** 点刻度立即跳月（不平滑滚动）：第一个月回顶；第二个月起滚到「自带标题刚好整行滚出顶缘」
    （节顶缘在滚动区顶缘上方 MONTH_HEAD_H）——落点与第一个月静止时同一个观感：槽位显示该月、
    网格上方留 12px。只把节顶缘对齐滚动区顶缘不行：标题会留在滚动区顶部，而槽位标签按淡入
    规则此刻是透明的，标题上面就多出一行空白。
    月份节带 content-visibility，远处节的估算高度在落地后才修正——后续几帧里复测，偏差
    > 1px 就再校正（连续 6 帧） */
function jumpToMonth(i: number) {
  const cont = scroller.value
  if (!cont) return
  if (i <= 0) {
    cont.scrollTo(0, 0)
    return
  }
  const sec = cont.querySelectorAll<HTMLElement>('.gallery-month')[i]
  if (!sec) return
  const off = () => sec.getBoundingClientRect().top - cont.getBoundingClientRect().top + MONTH_HEAD_H
  cont.scrollTop += off()
  // 之后连续几帧都复测：远处节的估算高度可能在下一帧才被真实高度顶掉，偏了就再校正
  let frames = 0
  const settle = () => {
    const d = off()
    if (Math.abs(d) > 1) cont.scrollTop += d
    frames += 1
    if (frames < 6) requestAnimationFrame(settle)
  }
  requestAnimationFrame(settle)
}

/** `YYYY-MM` → 「2026」 */
function yearOf(key: string): string {
  return key.slice(0, 4)
}

/** `YYYY-MM` → 「12 月」 */
function monthOf(key: string): string {
  return `${Number(key.slice(5, 7))} 月`
}

/** 预览请求的 item 字段沿用 FileItem 契约（列表条目全部为媒体文件）；哈希 / 缩略图字段汇总接口不给，占位 null */
function toFileItem(it: GalleryItem): FileItem {
  return {
    name: it.name,
    kind: 'file',
    size: it.size,
    modified: it.modified,
    content_hash: null,
    content_hash_algorithm: null,
    thumb_url: null,
  }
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
    menuItem('下载', Download, () => void transfer.createDownload(it.path, it.name, false)),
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
  <div class="flex min-h-0 min-w-0 flex-1 flex-col" @pointermove="onPointerMove" @pointerleave="onPointerLeave">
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

    <!-- 滚动区 + 月份刻度条：刻度是滚动区右缘的覆盖层（不随内容滚动、不占布局，显隐只改透明度），
         指针靠到卡片右缘 / 正在滚动时淡入，移开 / 停下后淡出；右端锚在滚动条左侧 2px（实测） -->
    <div class="relative min-h-0 flex-1">
      <div ref="scroller" class="h-full overflow-y-auto px-5" @scroll.passive="onRailScroll">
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
          <section v-for="(m, mi) in gallery.months" :key="m.key" class="gallery-month" :data-gallery-month="m.key">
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

      <!-- 月份刻度：一个月一条、上 = 第一个月、等距不按内容高度；根不接收指针事件，
           只有指针在右缘区时各条放行（只因滚动而显示时不抢格子 / 滚动条的指针事件） -->
      <div
        v-if="gallery.months.length >= 2"
        class="gallery-rail"
        :class="{ 'can-click': pointerNearRight }"
        data-gallery-rail
        :data-state="railShown ? 'shown' : 'hidden'"
        :style="{ right: `calc(${sbWidth}px + 2px)`, '--tick-long': `${tickLong}px`, '--tick-short': `${tickShort}px` }"
      >
        <button
          v-for="(m, i) in gallery.months"
          :key="m.key"
          type="button"
          class="gallery-rail-tick"
          :class="{ current: i === monthIdx, hovered: hoverIdx === i }"
          :data-gallery-rail-tick="m.key"
          :data-current="i === monthIdx ? '1' : undefined"
          :style="{ top: `${tickTop(i)}px` }"
          :tabindex="pointerNearRight && railShown ? 0 : -1"
          :aria-label="`跳到 ${yearOf(m.key)} ${monthOf(m.key)}`"
          @click="jumpToMonth(i)"
          @pointerenter="hoverIdx = i"
          @pointerleave="onTickLeave(i)"
          @wheel="onRailWheel"
        >
          <span class="gallery-rail-line" aria-hidden="true" />
          <span v-if="hoverIdx === i" class="gallery-rail-label" data-gallery-rail-label>
            {{ yearOf(m.key) }} {{ monthOf(m.key) }}
          </span>
        </button>
      </div>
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

/* ---------- 月份刻度条（滚动区右缘的覆盖层） ---------- */
/* 根不接收指针事件；显隐只改透明度（淡入 150ms / 淡出 200ms），绝不引起布局变化。
   right 由模板按实测滚动条宽度写（右端 = 滚动条左侧 2px，可交互区域不压住滚动条）；
   刻度线向左延伸，长度走 --tick-long / --tick-short（实测格子右缘放不下时按比例缩短） */
.gallery-rail {
  position: absolute;
  top: 0;
  bottom: 0;
  width: 16px;
  pointer-events: none;
  opacity: 0;
  transition: opacity 0.2s var(--cirrus-ease);
}
.gallery-rail[data-state='shown'] {
  opacity: 1;
  transition-duration: 0.15s;
}
/* 一条刻度：整条是 16×16 的可点击区（只向左延展），线画在右端 */
.gallery-rail-tick {
  position: absolute;
  right: 0;
  width: 16px;
  height: 16px;
  padding: 0;
  border: 0;
  background: none;
  cursor: pointer;
  pointer-events: none;
}
/* 只有指针在右缘区时各条才接收事件：只因滚动而显示时不抢格子 / 滚动条的指针 */
.gallery-rail.can-click .gallery-rail-tick {
  pointer-events: auto;
}
.gallery-rail-line {
  position: absolute;
  right: 0;
  top: 7px;
  height: 2px;
  width: var(--tick-short, 6px);
  border-radius: 1px;
  background: color-mix(in srgb, var(--color-base-content) 25%, transparent);
  transition:
    width 0.15s var(--cirrus-ease),
    background-color 0.15s var(--cirrus-ease);
}
.gallery-rail-tick.current .gallery-rail-line {
  width: var(--tick-long, 10px);
  background: var(--color-primary);
}
.gallery-rail-tick.hovered .gallery-rail-line,
.gallery-rail-tick:focus-visible .gallery-rail-line {
  width: var(--tick-long, 10px);
  background: color-mix(in srgb, var(--color-base-content) 70%, transparent);
}
/* 悬停月份胶囊：右缘离长刻度的左端 6px（刻度向左延伸，离「右端」留 6px 会盖住长刻度的左半截）、
   垂直居中于该条；底色近卡片底色 + 轻投影，盖在图片上读得清 */
.gallery-rail-label {
  position: absolute;
  right: calc(var(--tick-long, 10px) + 6px);
  top: 50%;
  transform: translateY(-50%);
  padding: 3px 8px;
  border-radius: 8px;
  font-size: 12px;
  line-height: 1.25;
  white-space: nowrap;
  color: var(--color-base-content);
  background: color-mix(in srgb, var(--color-base-100) 90%, transparent);
  box-shadow: 0 2px 8px rgb(0 0 0 / 0.18);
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
