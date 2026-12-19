<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { useResizeObserver } from '@vueuse/core'
import {
  ArrowUpDown,
  Check,
  ChevronDown,
  ClipboardPaste,
  Copy,
  Ellipsis,
  FolderOpen,
  FolderPlus,
  HardDriveUpload,
  LayoutGrid,
  List,
  ListChecks,
  Pencil,
  RefreshCw,
  Scissors,
  SquareSplitHorizontal,
  SquareSplitVertical,
  Trash2,
  X,
} from 'lucide-vue-next'
import Dropdown from '../common/Dropdown.vue'
import { isRemoteSession } from '../../utils/remote'

const props = defineProps<{
  /** 选中条目数（0 时剪切/复制/删除禁用） */
  selCount: number
  /** 标签内仅一个窗格时隐藏「关闭窗格」 */
  solo: boolean
  /** 内部剪贴板可粘贴到当前目录 */
  canPaste: boolean
  sortKey: 'name' | 'size' | 'modified'
  sortAsc: boolean
  viewMode: 'grid' | 'list'
}>()

// 只上报意图不执行：具体动作都在 FileView 里
const emit = defineEmits<{
  newFolder: []
  uploadFile: []
  uploadFolder: []
  cut: []
  copy: []
  paste: []
  rename: []
  delete: []
  sort: [key: 'name' | 'size' | 'modified', asc: boolean]
  view: [mode: 'grid' | 'list']
  split: [dir: 'h' | 'v']
  selectAll: []
  refresh: []
  close: []
}>()

// ---------- 溢出：全部按钮平铺，放不下的从右往左收进「更多」 ----------
const barEl = ref<HTMLElement | null>(null)
const moreBtn = ref<HTMLElement | null>(null)
/** 测量态：所有项与「更多」都渲染出来，才量得到自然宽度 */
const measuring = ref(true)
/** 被收进「更多」的项（按原顺序；分隔线不计） */
const hiddenKeys = ref<string[]>([])
const overflowSet = computed(() => new Set(hiddenKeys.value))
/** 「关闭窗格」是破坏性操作，与前面的项用分隔线隔开；只有它一项时不画 */
const showCloseDivider = computed(() => overflowSet.value.has('close') && hiddenKeys.value.length > 1)

/**
 * 能直接放下的项数：全部放得下返回 widths.length；否则给「更多」让出位置后从左到右尽量多放。
 * minShown 是下限——带子菜单的项收进「更多」后没法呈现，必须留在栏上。
 */
function fitCount(widths: number[], area: number, gap: number, moreW: number, minShown: number): number {
  const total = widths.reduce((s, w) => s + w, 0) + gap * Math.max(0, widths.length - 1)
  if (total <= area) return widths.length
  const room = area - moreW - gap
  let used = -gap
  for (const [i, w] of widths.entries()) {
    used += w + gap
    if (used > room) return Math.max(i, Math.min(minShown, widths.length))
  }
  return widths.length
}

let relayoutSeq = 0

/** 项的显隐由实测宽度决定，不走响应式：直接写 hidden 属性 */
async function relayout() {
  const seq = ++relayoutSeq
  measuring.value = true
  await nextTick()
  const bar = barEl.value
  if (seq !== relayoutSeq || !bar) return
  const els = [...bar.querySelectorAll<HTMLElement>('[data-cb-item]')]
  let minShown = 1
  for (const [i, el] of els.entries()) {
    el.hidden = false
    if (el.dataset.cbKeep !== undefined) minShown = i + 1
  }
  const widths = els.map((el) => el.offsetWidth)
  const cs = getComputedStyle(bar)
  const gap = Number.parseFloat(cs.columnGap) || 0
  const inner =
    bar.clientWidth - (Number.parseFloat(cs.paddingLeft) || 0) - (Number.parseFloat(cs.paddingRight) || 0)
  let k = fitCount(widths, inner, gap, moreBtn.value?.offsetWidth ?? 0, minShown)
  // 末尾孤立的分隔线不显示（它后面已经没有可见项）
  while (k > 1 && els[k - 1].classList.contains('cb-sep')) k--
  els.forEach((el, i) => (el.hidden = i >= k))
  hiddenKeys.value = els.filter((el) => el.hidden && !el.classList.contains('cb-sep')).map((el) => el.dataset.cbItem ?? '')
  measuring.value = false
}

useResizeObserver(barEl, () => void relayout())
// 文字宽度取决于字体：字体就绪后再量一次
void document.fonts?.ready.then(() => void relayout())
// solo 切换（分屏 / 关窗格 / 切标签）改变项列表，容器宽度可能没变，要手动重排
watch(
  () => props.solo,
  () => void relayout(),
)

/** 菜单面板 Teleport 到 body：点下菜单项时拦住焦点转移，键盘焦点全程留在窗格根 */
function preventFocus(e: MouseEvent) {
  e.preventDefault()
}
</script>

<template>
  <!-- 横幅第 3 行：命令栏，全部操作平铺；容器较窄时只显示图标，仍放不下的收进「更多」。
       项列表与「更多」是两个并列的弹性子项：再窄「更多」也不会被挤出可视区。
       按下即拦焦点转移：键盘焦点全程留在窗格根（栏上没有输入框） -->
  <div
    ref="barEl"
    class="cb flex h-11 flex-nowrap items-center gap-0.5 overflow-hidden border-b border-base-border px-1.5"
    @mousedown.capture="preventFocus"
  >
    <div class="flex min-w-0 flex-1 flex-nowrap items-center gap-0.5 overflow-hidden">
      <!-- 新建 -->
      <Dropdown panel-class="min-w-36" data-cb-item="new" data-cb-keep>
        <template #trigger>
          <button class="cb-btn" title="新建">
            <FolderPlus :size="15" />
            <span class="cb-label">新建</span>
            <ChevronDown :size="13" class="-ml-0.5 opacity-60" />
          </button>
        </template>
        <div class="contents" @mousedown.capture="preventFocus">
          <button class="menu-item" @click="emit('newFolder')">
            <FolderPlus :size="15" class="opacity-70" />
            文件夹
          </button>
          <!-- 上传文件 / 上传文件夹走系统选择器（弹到主机桌面），远程会话里直接不出现 -->
          <template v-if="!isRemoteSession">
            <button class="menu-item" @click="emit('uploadFile')">
              <HardDriveUpload :size="15" class="opacity-70" />
              上传文件
            </button>
            <button class="menu-item" @click="emit('uploadFolder')">
              <FolderOpen :size="15" class="opacity-70" />
              上传文件夹
            </button>
          </template>
        </div>
      </Dropdown>

      <div class="cb-sep" data-cb-item="sep" />

      <!-- 剪贴板 / 编辑 -->
      <button class="cb-btn" data-cb-item="cut" title="剪切" :disabled="selCount === 0" @click="emit('cut')">
        <Scissors :size="15" />
        <span class="cb-label">剪切</span>
      </button>
      <button class="cb-btn" data-cb-item="copy" title="复制" :disabled="selCount === 0" @click="emit('copy')">
        <Copy :size="15" />
        <span class="cb-label">复制</span>
      </button>
      <button class="cb-btn" data-cb-item="paste" title="粘贴" :disabled="!canPaste" @click="emit('paste')">
        <ClipboardPaste :size="15" />
        <span class="cb-label">粘贴</span>
      </button>
      <button class="cb-btn" data-cb-item="rename" title="重命名" :disabled="selCount !== 1" @click="emit('rename')">
        <Pencil :size="15" />
        <span class="cb-label">重命名</span>
      </button>
      <button class="cb-btn" data-cb-item="delete" title="删除" :disabled="selCount === 0" @click="emit('delete')">
        <Trash2 :size="15" />
        <span class="cb-label">删除</span>
      </button>

      <div class="cb-sep" data-cb-item="sep" />

      <!-- 排序 -->
      <Dropdown align="right" panel-class="min-w-40" data-cb-item="sort" data-cb-keep>
        <template #trigger>
          <button class="cb-btn" title="排序方式">
            <ArrowUpDown :size="15" />
            <span class="cb-label">排序</span>
            <ChevronDown :size="13" class="-ml-0.5 opacity-60" />
          </button>
        </template>
        <div class="contents" @mousedown.capture="preventFocus">
          <button class="menu-item" @click="emit('sort', 'name', true)">
            <Check v-if="sortKey === 'name' && sortAsc" :size="15" class="text-primary" />
            <span class="w-[15px]" v-else />
            名称升序
          </button>
          <button class="menu-item" @click="emit('sort', 'name', false)">
            <Check v-if="sortKey === 'name' && !sortAsc" :size="15" class="text-primary" />
            <span class="w-[15px]" v-else />
            名称降序
          </button>
          <button class="menu-item" @click="emit('sort', 'size', true)">
            <Check v-if="sortKey === 'size' && sortAsc" :size="15" class="text-primary" />
            <span class="w-[15px]" v-else />
            大小升序
          </button>
          <button class="menu-item" @click="emit('sort', 'size', false)">
            <Check v-if="sortKey === 'size' && !sortAsc" :size="15" class="text-primary" />
            <span class="w-[15px]" v-else />
            大小降序
          </button>
          <button class="menu-item" @click="emit('sort', 'modified', true)">
            <Check v-if="sortKey === 'modified' && sortAsc" :size="15" class="text-primary" />
            <span class="w-[15px]" v-else />
            时间升序
          </button>
          <button class="menu-item" @click="emit('sort', 'modified', false)">
            <Check v-if="sortKey === 'modified' && !sortAsc" :size="15" class="text-primary" />
            <span class="w-[15px]" v-else />
            时间降序
          </button>
        </div>
      </Dropdown>

      <!-- 查看 -->
      <Dropdown align="right" panel-class="min-w-36" data-cb-item="view" data-cb-keep>
        <template #trigger>
          <button class="cb-btn" title="查看">
            <LayoutGrid v-if="viewMode === 'grid'" :size="15" />
            <List v-else :size="15" />
            <span class="cb-label">查看</span>
            <ChevronDown :size="13" class="-ml-0.5 opacity-60" />
          </button>
        </template>
        <div class="contents" @mousedown.capture="preventFocus">
          <button class="menu-item" @click="emit('view', 'grid')">
            <Check v-if="viewMode === 'grid'" :size="15" class="text-primary" />
            <span class="w-[15px]" v-else />
            网格视图
          </button>
          <button class="menu-item" @click="emit('view', 'list')">
            <Check v-if="viewMode === 'list'" :size="15" class="text-primary" />
            <span class="w-[15px]" v-else />
            列表视图
          </button>
        </div>
      </Dropdown>

      <div class="cb-sep" data-cb-item="sep" />

      <!-- 选择 / 刷新 -->
      <button class="cb-btn" data-cb-item="selectAll" title="全部选中" @click="emit('selectAll')">
        <ListChecks :size="15" />
        <span class="cb-label">全部选中</span>
      </button>
      <button class="cb-btn" data-cb-item="refresh" title="刷新" @click="emit('refresh')">
        <RefreshCw :size="15" />
        <span class="cb-label">刷新</span>
      </button>

      <div class="cb-sep" data-cb-item="sep" />

      <!-- 拆分 -->
      <button class="cb-btn" data-cb-item="splitH" title="向右拆分" @click="emit('split', 'h')">
        <SquareSplitHorizontal :size="15" />
        <span class="cb-label">向右拆分</span>
      </button>
      <button class="cb-btn" data-cb-item="splitV" title="向下拆分" @click="emit('split', 'v')">
        <SquareSplitVertical :size="15" />
        <span class="cb-label">向下拆分</span>
      </button>

      <div class="cb-sep" data-cb-item="sep" />

      <button v-if="!solo" class="cb-btn" data-cb-item="close" title="关闭窗格" @click="emit('close')">
        <X :size="15" />
        <span class="cb-label">关闭窗格</span>
      </button>

      <div class="min-w-1 flex-1" />
    </div>

    <!-- 更多：只装放不下的项 -->
    <Dropdown v-show="measuring || hiddenKeys.length > 0" class="shrink-0" align="right" panel-class="min-w-40">
      <template #trigger>
        <button ref="moreBtn" class="cb-btn" title="更多">
          <Ellipsis :size="16" />
        </button>
      </template>
      <button v-if="overflowSet.has('splitH')" class="menu-item" @click="emit('split', 'h')">
        <SquareSplitHorizontal :size="15" class="opacity-70" />
        向右拆分
      </button>
      <button v-if="overflowSet.has('splitV')" class="menu-item" @click="emit('split', 'v')">
        <SquareSplitVertical :size="15" class="opacity-70" />
        向下拆分
      </button>
      <button v-if="overflowSet.has('selectAll')" class="menu-item" @click="emit('selectAll')">
        <ListChecks :size="15" class="opacity-70" />
        全部选中
      </button>
      <button v-if="overflowSet.has('refresh')" class="menu-item" @click="emit('refresh')">
        <RefreshCw :size="15" class="opacity-70" />
        刷新
      </button>
      <div v-if="showCloseDivider" class="menu-divider" />
      <button v-if="overflowSet.has('close')" class="menu-item" @click="emit('close')">
        <X :size="15" class="opacity-70" />
        关闭窗格
      </button>
    </Dropdown>
  </div>
</template>

<style scoped>
/* 命令栏按钮：icon-btn 的幽灵风格 + 文字标签，容器查询控制标签显隐 */
.cb {
  container-type: inline-size;
}
/* 按钮是 inline-flex，hidden 属性默认压不住它的 display */
.cb [hidden] {
  display: none;
}
.cb-btn {
  display: inline-flex;
  align-items: center;
  gap: 0.375rem;
  height: 1.75rem;
  padding: 0 0.5rem;
  flex-shrink: 0;
  border-radius: 0.5rem;
  font-size: 0.75rem;
  line-height: 1;
  color: color-mix(in srgb, var(--color-base-content) 70%, transparent);
  transition:
    background-color 0.15s var(--cirrus-ease),
    color 0.15s var(--cirrus-ease);
}
.cb-btn:hover {
  background: color-mix(in srgb, var(--color-base-content) 4%, transparent);
  color: var(--color-base-content);
}
.cb-btn:active {
  background: color-mix(in srgb, var(--color-base-content) 6%, transparent);
}
.cb-btn:disabled {
  opacity: 0.35;
  pointer-events: none;
}
.cb-sep {
  height: 1rem;
  width: 1px;
  margin: 0 0.25rem;
  flex-shrink: 0;
  background: var(--color-base-border);
}
.cb-label {
  display: none;
  white-space: nowrap;
}
/* 带文字也全放得下才显示文字（实测全宽约 991px，留一点字体余量）；否则只留图标，仍放不下的由溢出逻辑收进「更多」 */
@container (min-width: 63rem) {
  .cb-label {
    display: inline;
  }
}
</style>
