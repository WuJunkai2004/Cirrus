<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  ArrowUpDown,
  ClipboardPaste,
  Copy,
  Download,
  Eye,
  FolderOpen,
  FolderPlus,
  HardDriveDownload,
  HardDriveUpload,
  Info,
  LayoutGrid,
  Link2,
  LoaderCircle,
  Pencil,
  RefreshCw,
  Scissors,
  Trash2,
  TriangleAlert,
  Type,
} from 'lucide-vue-next'
import { ApiError } from '../../api/client'
import { pickLocalFiles, pickLocalFolder } from '../../api/dialog'
import { downloadsApi } from '../../api/downloads'
import { filesApi } from '../../api/files'
import { beginUpload, relPathOf, uploadMultipart, type UploadEntry } from '../../api/uploads'
import type { BeginUploadResult, FileItem } from '../../api/types'
import { hasOpenModal } from '../common/modalStack'
import { useClipStore } from '../../stores/clip'
import { useContextMenuStore } from '../../stores/context'
import { useDialogsStore, type ConfirmRequest } from '../../stores/dialogs'
import { useDirsStore } from '../../stores/dirs'
import { useLabelsStore } from '../../stores/labels'
import { usePinsStore } from '../../stores/pins'
import { useSessionStore } from '../../stores/session'
import { useTabsStore, type FileViewState } from '../../stores/tabs'
import { useToastStore } from '../../stores/toast'
import { useTransferStore } from '../../stores/transfer'
import { hashEntries } from '../../utils/hashPool'
import { runBatchOperation, runTrackedOperation } from '../../composables/operationProgress'
import {
  collectDroppedFiles,
  dragHasFiles,
  dragPayload,
  invalidInto,
  looksLikeLocalPath,
  sameDir,
  setDragPayload,
} from '../../utils/dnd'
import { formatBytes } from '../../utils/format'
import { colorMenuItem, pinMenuItem } from '../../utils/itemMenu'
import { menuDivider, menuSubmenu, menuItem, type MenuItem } from '../../utils/menu'
import { basename, joinPath, parentPath } from '../../utils/path'
import { isRemoteSession } from '../../utils/remote'
import FileGrid from './FileGrid.vue'
import FileList from './FileList.vue'
import {
  registerPaneChrome,
  requestCrumbEdit,
  requestSearchFocus,
  unregisterPaneChrome,
  type PaneChrome,
} from './paneChrome'

const props = defineProps<{
  /** 该 pane 的视图状态（store 内响应式对象） */
  state: FileViewState
  tabId: string
}>()

const tabs = useTabsStore()
const dirs = useDirsStore()
const dialogs = useDialogsStore()
const toast = useToastStore()
const transfer = useTransferStore()
const ctx = useContextMenuStore()
const clip = useClipStore()
const labels = useLabelsStore()
const pins = usePinsStore()
const session = useSessionStore()

/** 删除类写操作（重命名 / 删除 / 剪切 / 复制 / 粘贴 / 内部拖拽）：没有 web-delete 的账号会话入口全部隐藏 */
const canDelete = computed(() => session.can('web-delete'))
/** 上传类写操作（新建文件夹 / 浏览器上传）：没有 web-upload 的账号会话全部隐藏 */
const canUpload = computed(() => session.can('web-upload'))

// ---------- 数据加载（stale-while-revalidate：有缓存瞬间上屏，后台刷新） ----------
const entries = ref<FileItem[]>([])
/**
 * entries 所属的目录。进入没缓存的目录时旧列表会留在屏上直到新列表返回（只有 entries 为空才转圈），
 * 这期间 state.path 已经是新路径——条目的完整路径（颜色标签 / 缩略图 / 各类操作）必须按它算，不能按 state.path
 */
const entriesDir = ref('')
const loading = ref(false)
const loadError = ref('')
const anchor = ref(-1)
/** 只认最后一次发起的加载：连续导航时先发后到的响应不能覆盖当前目录的列表 */
let loadSeq = 0

function setEntries(path: string, items: FileItem[]) {
  entries.value = items
  entriesDir.value = path
}

async function load(opts: { fresh?: boolean } = {}) {
  const path = props.state.path
  const seq = ++loadSeq
  const cached = opts.fresh ? null : dirs.get(path)
  if (cached) setEntries(path, cached)
  loading.value = !cached
  loadError.value = ''
  try {
    const items = await filesApi.listAll(path)
    if (seq !== loadSeq) return
    setEntries(path, items)
    dirs.put(path, items)
  } catch (e) {
    if (seq !== loadSeq) return
    // 已有缓存内容时保留旧数据，不打断浏览
    if (!cached) {
      loadError.value = e instanceof Error ? e.message : '加载失败'
      setEntries(path, [])
    }
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

const rootEl = ref<HTMLElement | null>(null)

/** 导航后把键盘焦点落回窗格根节点，快捷键即时可用（正在输入框输入时不打扰） */
async function focusRoot() {
  await nextTick()
  const ae = document.activeElement
  if (
    ae instanceof HTMLElement &&
    ae !== rootEl.value &&
    (ae.tagName === 'INPUT' || ae.tagName === 'TEXTAREA' || ae.isContentEditable)
  )
    return
  rootEl.value?.focus({ preventScroll: true })
}

let firstPath = true
watch(
  () => props.state.path,
  () => {
    anchor.value = -1
    void load()
    // 首次挂载不抢焦点；之后的导航（侧栏固定项 / 面包屑 / 前进后退）都把焦点带回窗格
    if (!firstPath) void focusRoot()
    firstPath = false
  },
  { immediate: true }
)
// 任何 mutation（重命名/移动/删除/上传）后全局强制走网络（后端已精准失效）
watch(
  () => tabs.refreshTick,
  () => void load({ fresh: true })
)

// ---------- 排序 + 搜索过滤 ----------
/** 后缀名：文件名最后一个点之后的部分（小写）；点开头的文件名（.gitignore）视为没有后缀 */
function extOf(name: string): string {
  const i = name.lastIndexOf('.')
  return i > 0 ? name.slice(i + 1).toLowerCase() : ''
}

const filtered = computed(() => {
  const s = props.state
  const q = s.search.trim().toLowerCase()
  const base = q ? entries.value.filter((i) => i.name.toLowerCase().includes(q)) : entries.value
  const byName = (a: FileItem, b: FileItem) => a.name.localeCompare(b.name, 'zh-Hans-CN')
  const mul = s.sortAsc ? 1 : -1
  return [...base].sort((a, b) => {
    // 目录永远排在文件前面（不随排序键与方向翻转）
    const d = Number(b.kind === 'dir') - Number(a.kind === 'dir')
    if (d) return d
    if (s.sortKey === 'size') return (a.size - b.size) * mul
    if (s.sortKey === 'modified') return ((Date.parse(a.modified) || 0) - (Date.parse(b.modified) || 0)) * mul
    if (s.sortKey === 'type') {
      // 类型：递增 / 递减只翻转后缀组的先后（没有后缀的组递增在最前、递减在最后），
      // 同一个后缀内恒按名称升序
      const ea = extOf(a.name)
      const eb = extOf(b.name)
      if (ea !== eb) return ea.localeCompare(eb, 'zh-Hans-CN') * mul
      return byName(a, b)
    }
    return byName(a, b) * mul
  })
})

const selCount = computed(() => props.state.selection.length)
const selSize = computed(() => {
  const sel = new Set(props.state.selection)
  return entries.value.filter((i) => sel.has(i.name) && i.kind !== 'dir').reduce((sum, i) => sum + i.size, 0)
})

const canBack = computed(() => props.state.hIndex > 0)
const canForward = computed(() => props.state.hIndex < props.state.history.length - 1)
/** 所属标签页的页面轨迹上还有没有别的页面（本窗格只在激活的标签页里挂载，问 store 的当前标签页即可） */
const pageCanBack = computed(() => tabs.pageCanBack)
const pageCanForward = computed(() => tabs.pageCanForward)

function navigate(path: string) {
  tabs.navigate(props.state.id, path)
}
function focusPane() {
  tabs.focusPane(props.tabId, props.state.id)
}

/**
 * 后退 / 前进合起来是一条线：页面轨迹（文件页 ↔ 功能页）与窗格内的目录历史接在一起。
 * 后退先退到上一个页面（如从图片页退回文件页），已在轨迹起点时退目录历史；
 * 前进先走目录历史里更近的那一步，走完了再前进到轨迹上的下一个页面。横幅按钮与 Alt+方向键共用。
 */
function back() {
  if (pageCanBack.value) tabs.pageBack()
  else tabs.goBack(props.state.id)
}
function forward() {
  if (canForward.value) tabs.goForward(props.state.id)
  else if (pageCanForward.value) tabs.pageForward()
}

// ---------- 选择 ----------
function onItemClick(e: MouseEvent, item: FileItem, idx: number) {
  const s = props.state
  if (e.shiftKey && anchor.value >= 0) {
    const a = Math.min(anchor.value, idx)
    const b = Math.max(anchor.value, idx)
    s.selection = filtered.value.slice(a, b + 1).map((i) => i.name)
  } else if (e.ctrlKey || e.metaKey) {
    s.selection = s.selection.includes(item.name)
      ? s.selection.filter((n) => n !== item.name)
      : [...s.selection, item.name]
    anchor.value = idx
  } else {
    s.selection = [item.name]
    anchor.value = idx
  }
}

function onBlankClick() {
  props.state.selection = []
  anchor.value = -1
}

function selectAll() {
  props.state.selection = filtered.value.map((i) => i.name)
}

function openItem(item: FileItem) {
  const full = joinPath(entriesDir.value, item.name)
  if (item.kind === 'dir') navigate(full)
  else dialogs.open({ kind: 'preview', item, path: full })
}

// ---------- 框选（空白处按下拖出选框，网格/列表通用） ----------
const contentEl = ref<HTMLElement | null>(null)
const marquee = ref<{ x: number; y: number; w: number; h: number } | null>(null)
const suppressClick = ref(false)
let marqueeSt: {
  sx: number
  sy: number
  additive: boolean
  base: string[]
  moved: boolean
} | null = null
let marqueeRaf = 0
let marqueeLast = { x: 0, y: 0 }

function onContentMouseDown(e: MouseEvent) {
  if (e.button !== 0 || marqueeSt) return
  const el = contentEl.value
  if (!el) return
  const t = e.target as HTMLElement
  // 条目/控件上的按下交给条目自身逻辑
  if (t.closest('.file-item, button, input, a')) return
  const rect = el.getBoundingClientRect()
  marqueeSt = {
    sx: e.clientX - rect.left + el.scrollLeft,
    sy: e.clientY - rect.top + el.scrollTop,
    additive: e.ctrlKey || e.shiftKey,
    base: [...props.state.selection],
    moved: false,
  }
  marqueeLast = { x: e.clientX, y: e.clientY }
  if (!marqueeSt.additive) {
    props.state.selection = []
    anchor.value = -1
  }
  window.addEventListener('mousemove', onMarqueeMove)
  window.addEventListener('mouseup', onMarqueeUp)
  e.preventDefault()
  marqueeRaf = requestAnimationFrame(marqueeFrame)
}

function applyMarqueeSelection() {
  const el = contentEl.value
  const m = marquee.value
  if (!el || !m || !marqueeSt) return
  const er = el.getBoundingClientRect()
  const names: string[] = []
  for (const node of el.querySelectorAll<HTMLElement>('[data-file-item]')) {
    const r = node.getBoundingClientRect()
    const x1 = r.left - er.left + el.scrollLeft
    const y1 = r.top - er.top + el.scrollTop
    if (x1 < m.x + m.w && x1 + r.width > m.x && y1 < m.y + m.h && y1 + r.height > m.y) {
      const name = node.dataset.fileItem
      if (name) names.push(name)
    }
  }
  props.state.selection = marqueeSt.additive ? Array.from(new Set([...marqueeSt.base, ...names])) : names
}

function marqueeFrame() {
  if (!marqueeSt) return
  const el = contentEl.value
  if (el) {
    const rect = el.getBoundingClientRect()
    // 近上下边缘自动滚动
    const EDGE = 48
    let dy = 0
    if (marqueeLast.y < rect.top + EDGE) {
      dy = -Math.min(28, (rect.top + EDGE - marqueeLast.y) / 2.5)
    } else if (marqueeLast.y > rect.bottom - EDGE) {
      dy = Math.min(28, (marqueeLast.y - (rect.bottom - EDGE)) / 2.5)
    }
    if (dy) el.scrollTop += dy
    const cx = marqueeLast.x - rect.left + el.scrollLeft
    const cy = marqueeLast.y - rect.top + el.scrollTop
    if (!marqueeSt.moved && (Math.abs(cx - marqueeSt.sx) > 3 || Math.abs(cy - marqueeSt.sy) > 3)) {
      marqueeSt.moved = true
    }
    if (marqueeSt.moved) {
      marquee.value = {
        x: Math.min(marqueeSt.sx, cx),
        y: Math.min(marqueeSt.sy, cy),
        w: Math.abs(cx - marqueeSt.sx),
        h: Math.abs(cy - marqueeSt.sy),
      }
    }
  }
  if (marqueeSt.moved) applyMarqueeSelection()
  marqueeRaf = requestAnimationFrame(marqueeFrame)
}

function onMarqueeMove(e: MouseEvent) {
  marqueeLast = { x: e.clientX, y: e.clientY }
}

function onMarqueeUp() {
  window.removeEventListener('mousemove', onMarqueeMove)
  window.removeEventListener('mouseup', onMarqueeUp)
  if (marqueeRaf) cancelAnimationFrame(marqueeRaf)
  marqueeRaf = 0
  const st = marqueeSt
  marqueeSt = null
  marquee.value = null
  if (st?.moved) {
    // 吞掉紧随的 click，避免 blankClick 清空刚选中的结果；并设置 shift 锚点
    suppressClick.value = true
    const first = props.state.selection[0]
    if (first) anchor.value = filtered.value.findIndex((i) => i.name === first)
  }
}

/** 框选结束后吞掉紧随的 click */
function onContentClickCapture(e: MouseEvent) {
  if (suppressClick.value) {
    suppressClick.value = false
    e.stopPropagation()
    e.preventDefault()
  }
}

// ---------- 内部拖拽（移动/复制；默认移动，Ctrl = 复制） ----------
async function performDragInto(targetDir: string, e: DragEvent) {
  const p = dragPayload()
  setDragPayload(null)
  if (!p) return
  const op = e.ctrlKey ? 'copy' : 'move'
  if (op === 'move' && sameDir(targetDir, p.dir)) return
  if (invalidInto(targetDir, p)) {
    toast.warning('不能移动到其自身或其子目录内')
    return
  }
  dirs.invalidate(targetDir)
  dirs.invalidate(p.dir)
  const sources = p.names.map((n) => joinPath(p.dir, n))
  if (op === 'copy') await performCopy(sources, targetDir)
  else await performMove(sources, targetDir)
}

function onItemDrop(e: DragEvent, item: FileItem) {
  void performDragInto(joinPath(entriesDir.value, item.name), e)
}

function onBreadcrumbDrop(e: DragEvent, path: string) {
  void performDragInto(path, e)
}

// ---------- 右键菜单 ----------
function targetsOf(item: FileItem): FileItem[] {
  if (!props.state.selection.includes(item.name)) {
    props.state.selection = [item.name]
    anchor.value = filtered.value.findIndex((i) => i.name === item.name)
  }
  const sel = entries.value.filter((i) => props.state.selection.includes(i.name))
  return sel.length > 1 ? sel : [item]
}

function onItemMenu(e: MouseEvent, item: FileItem) {
  ctx.show(e, buildItemMenu(targetsOf(item)))
}

function onBlankMenu(e: MouseEvent) {
  onBlankClick()
  ctx.show(e, buildBlankMenu())
}

function downloadTargets(targets: FileItem[]) {
  for (const t of targets) {
    void transfer.createDownload(joinPath(entriesDir.value, t.name), t.name, t.kind === 'dir')
  }
}

/** 「下载到…」：选本机文件夹，云端文件 / 目录由后端直接落盘（后台任务，进度走 SSE） */
async function downloadToTargets(targets: FileItem[]) {
  const localDir = await pickLocalFolder()
  if (!localDir) return
  await startLocalDownload(
    targets.map((t) => joinPath(entriesDir.value, t.name)),
    localDir,
    false
  )
}

/** 下载到本机文件夹；目标已有同名项时（后端 409 冲突）询问是否覆盖 */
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

function newFolder() {
  dialogs.open({
    kind: 'prompt',
    title: '新建文件夹',
    label: '文件夹名称',
    value: '新建文件夹',
    confirmText: '创建',
    submit: async (name) => {
      const trimmed = name.trim()
      if (!trimmed) throw new Error('名称不能为空')
      await filesApi.mkdir(joinPath(props.state.path, trimmed))
      toast.success('文件夹已创建')
      tabs.bumpRefresh()
      void load()
    },
  })
}

function renameItem(item: FileItem) {
  const dir = entriesDir.value
  const full = joinPath(dir, item.name)
  dialogs.open({
    kind: 'prompt',
    title: '重命名',
    label: '新名称',
    value: item.name,
    confirmText: '重命名',
    withForce: true,
    forceLabel: '覆盖同名文件',
    submit: async (name, force) => {
      const trimmed = name.trim()
      if (!trimmed) throw new Error('名称不能为空')
      await filesApi.rename(full, trimmed, force)
      // 颜色标签与固定项跟随文件夹迁移到新路径
      const newPath = joinPath(dir, trimmed)
      labels.repath(full, newPath)
      pins.repath(full, newPath)
      toast.success('已重命名')
      tabs.bumpRefresh()
      void load()
    },
  })
}

function deleteItems(targets: FileItem[]) {
  const dir = entriesDir.value
  const paths = targets.map((t) => joinPath(dir, t.name))
  dialogs.open({
    kind: 'confirm',
    title: targets.length === 1 ? `删除「${targets[0].name}」？` : `删除 ${targets.length} 项？`,
    confirmText: '删除',
    danger: true,
    submit: () => {
      // 不等批量跑完：确认框立即关，进度交给「操作进度」弹窗（超过 400ms 仍在删才出现）
      void deleteBatch(paths, targets.length)
    },
  })
}

/** 批量删除进行中：某项删掉后立刻从当前列表移掉（列表仍属被删目录才移；导航后 load 会整表替换） */
function removeEntryImmediately(path: string) {
  if (parentPath(path) !== entriesDir.value) return
  const name = basename(path)
  entries.value = entries.value.filter((i) => i.name !== name)
  props.state.selection = props.state.selection.filter((n) => n !== name)
}

/** 批量删除：受控并发 + 进度弹窗；单项成功即清标签 / 固定项并从列表消失；失败汇总不逐条 toast */
async function deleteBatch(paths: string[], count: number) {
  const outcome = await runBatchOperation({
    action: '删除',
    concurrency: 8,
    items: paths.map((p) => ({
      run: async () => {
        // silent：失败不逐条弹 toast（汇总在进度弹窗的停留态里，或收尾补一条）
        await filesApi.delete(p, true, { silent: true })
        // 删除成功：同步清除其下（含子目录）的颜色标签与固定项，并让列表项随删随消失
        labels.removeTree(p)
        pins.removeTree(p)
        removeEntryImmediately(p)
      },
    })),
  })
  // 取消 = 弹窗已关，结果（含在途请求的失败）并进一条提示；没取消而有失败时弹窗留在原地显示汇总，
  // 只有弹窗没来得及出现（整批瞬失败）才补一条 toast
  const { done, failed, firstError, cancelled, dialogShown } = outcome
  const reason = firstError ? `：${firstError}` : ''
  if (cancelled) {
    if (failed > 0)
      toast.error(
        done > 0 ? `已删除 ${done} 项，${failed} 项删除失败，已取消${reason}` : `${failed} 项删除失败，已取消${reason}`
      )
    else toast.info(done > 0 ? `已删除 ${done} 项，已取消` : '已取消')
  } else if (failed > 0) {
    if (!dialogShown) toast.error(`${failed} 项删除失败${reason}`)
  } else {
    toast.success(count === 1 ? '已删除' : `已删除 ${done} 项`)
  }
  tabs.bumpRefresh()
  // 本窗格直接走网络：列表刚被随删随改过，普通 load 会命中删前的缓存把它顶回来
  void load({ fresh: true })
}

/** 复制请求的进度弹窗元信息：首次请求与覆盖确认后的重试同一套 */
function copyProgressMeta(sources: string[], dir: string) {
  return { action: '复制', total: sources.length, from: parentPath(sources[0] ?? ''), to: dir }
}

/** 单次复制（force = 覆盖同名冲突），返回是否成功 */
async function copyOnce(sources: string[], dir: string, force: boolean): Promise<boolean> {
  try {
    // 整批一个请求、云端异步执行拿不到进度：不确定态进度条；不可取消（请求发出就停不下来）
    await runTrackedOperation(copyProgressMeta(sources, dir), () => filesApi.copy(sources, dir, force))
    toast.success(sources.length === 1 ? '已复制' : `已复制 ${sources.length} 项`)
    tabs.bumpRefresh()
    dirs.invalidate(dir)
    return true
  } catch (e) {
    toast.error(e instanceof Error ? e.message : '复制失败')
    return false
  }
}

/** 执行移动（菜单/拖拽/粘贴共用），含冲突提示与缓存失效，返回是否成功 */
async function performMove(sources: string[], dir: string): Promise<boolean> {
  try {
    // 整批一个请求、云端异步执行拿不到进度：不确定态进度条；不可取消（请求发出就停不下来）
    await runTrackedOperation(
      { action: '移动', total: sources.length, from: parentPath(sources[0] ?? ''), to: dir },
      () => filesApi.move(sources, dir)
    )
    // 颜色标签与固定项跟随移动，迁移到目标目录下的同名路径
    for (const src of sources) {
      const dest = joinPath(dir, basename(src))
      labels.repath(src, dest)
      pins.repath(src, dest)
    }
    toast.success(sources.length === 1 ? '已移动' : `已移动 ${sources.length} 项`)
    tabs.bumpRefresh()
    dirs.invalidate(dir)
    return true
  } catch (e) {
    if (e instanceof ApiError && e.isConflict) toast.warning('目标存在同名冲突，移动未执行')
    else toast.error(e instanceof Error ? e.message : '移动失败')
    return false
  }
}

/** 执行复制（菜单/拖拽/粘贴共用），冲突时询问覆盖，返回是否成功 */
async function performCopy(sources: string[], dir: string): Promise<boolean> {
  try {
    // 整批一个请求、云端异步执行拿不到进度：不确定态进度条；不可取消（请求发出就停不下来）
    await runTrackedOperation(copyProgressMeta(sources, dir), () => filesApi.copy(sources, dir, false))
    toast.success(sources.length === 1 ? '已复制' : `已复制 ${sources.length} 项`)
    tabs.bumpRefresh()
    dirs.invalidate(dir)
    return true
  } catch (e) {
    if (!(e instanceof ApiError && e.isConflict)) {
      toast.error(e instanceof Error ? e.message : '复制失败')
      return false
    }
    // 冲突 → 询问是否覆盖；对话框被取消按失败处理
    return await new Promise<boolean>((resolve) => {
      let settled = false
      const request: ConfirmRequest = {
        kind: 'confirm',
        title: '目标存在同名文件',
        message: '是否覆盖目标目录中的同名文件？',
        confirmText: '覆盖复制',
        submit: async () => {
          settled = true
          stop()
          resolve(await copyOnce(sources, dir, true))
        },
      }
      const stop = watch(
        // 这一层的确认框离开弹窗栈 = 被取消（Esc / 取消按钮）。不看整个栈是否清空：
        // 弹窗是栈，底下可能还压着别的弹窗。
        () => dialogs.stack.some((entry) => entry.req === request),
        (shown) => {
          if (shown || settled) return
          settled = true
          stop()
          resolve(false)
        }
      )
      dialogs.open(request)
    })
  }
}

// ---------- 内部剪贴板（剪切 / 复制 / 粘贴） ----------
const canPaste = computed(() => clip.has && clip.canPasteInto(props.state.path))

function cutSelection() {
  if (!props.state.selection.length) return
  clip.cut(entriesDir.value, props.state.selection)
  toast.info(`已剪切 ${props.state.selection.length} 项`)
}

function copySelection() {
  if (!props.state.selection.length) return
  clip.copy(entriesDir.value, props.state.selection)
  toast.info(`已复制 ${props.state.selection.length} 项`)
}

function renameSelection() {
  if (props.state.selection.length !== 1) return
  const it = entries.value.find((i) => i.name === props.state.selection[0])
  if (it) renameItem(it)
}

function deleteSelection() {
  if (!props.state.selection.length) return
  deleteItems(entries.value.filter((i) => props.state.selection.includes(i.name)))
}

/** 内部剪贴板粘贴到当前目录（命令栏 / 右键菜单 / Ctrl+V 兜底） */
async function pasteFromClip() {
  const p = clip.payload
  if (!p) return
  if (invalidInto(props.state.path, p)) {
    toast.warning('不能粘贴到其自身或其子目录内')
    return
  }
  if (p.op === 'cut' && sameDir(props.state.path, p.dir)) {
    toast.info('要移动的项目已在当前目录')
    return
  }
  const sources = p.names.map((n) => joinPath(p.dir, n))
  const ok =
    p.op === 'copy' ? await performCopy(sources, props.state.path) : await performMove(sources, props.state.path)
  // 剪切粘贴成功后清空剪贴板
  if (ok && p.op === 'cut') clip.clear()
}

/** 复制文本到系统剪贴板（复制路径 / 复制名称共用） */
async function copyText(text: string, okMsg: string) {
  try {
    await navigator.clipboard.writeText(text)
    toast.success(okMsg)
  } catch {
    toast.error('复制失败')
  }
}

function buildItemMenu(targets: FileItem[]): MenuItem[] {
  const single = targets.length === 1 ? targets[0] : null
  // 菜单针对的是打开它时屏上的列表：目录在构建时就定下来
  const dir = entriesDir.value
  const full = single ? joinPath(dir, single.name) : ''
  const isDir = single?.kind === 'dir'
  // 固定 / 颜色仅对文件夹有意义（对非文件夹与多选返回 null，不放进菜单）
  const pinItem = single ? pinMenuItem(single, dir) : null
  const colorItem = single ? colorMenuItem(single, dir) : null
  return [
    single && !isDir
      ? menuItem('预览', Eye, () => dialogs.open({ kind: 'preview', item: single, path: full }))
      : menuItem('打开', FolderOpen, single ? () => openItem(single) : undefined, { disabled: !single }),
    menuItem('下载', Download, () => downloadTargets(targets)),
    // 「下载到…」落盘到运行 Cirrus 那台电脑的本机文件夹，远程会话没有这个能力
    ...(!isRemoteSession ? [menuItem('下载到…', HardDriveDownload, () => void downloadToTargets(targets))] : []),
    ...(pinItem ? [pinItem] : []),
    ...(colorItem ? [colorItem] : []),
    // 剪切 / 复制 / 重命名 / 删除要删除权限：没有 web-delete 的账号会话整组不出现
    ...(canDelete.value
      ? [
          menuDivider(),
          menuItem('剪切', Scissors, () =>
            clip.cut(
              dir,
              targets.map((t) => t.name)
            )
          ),
          menuItem('复制', Copy, () =>
            clip.copy(
              dir,
              targets.map((t) => t.name)
            )
          ),
          menuItem('重命名', Pencil, single ? () => renameItem(single) : undefined, {
            disabled: targets.length !== 1,
          }),
          menuItem('删除', Trash2, () => deleteItems(targets), { danger: true }),
        ]
      : []),
    menuDivider(),
    menuItem('属性', Info, single ? () => dialogs.open({ kind: 'props', item: single, path: full }) : undefined, {
      disabled: !single,
    }),
    menuItem('复制路径', Link2, single ? () => void copyText(full, '路径已复制') : undefined, { disabled: !single }),
    menuItem('复制名称', Type, single ? () => void copyText(single.name, '名称已复制') : undefined, {
      disabled: !single,
    }),
    menuDivider(),
    menuItem('刷新', RefreshCw, () => void load()),
  ]
}

function buildBlankMenu(): MenuItem[] {
  const s = props.state
  const items: MenuItem[] = []
  // 粘贴（内部剪贴板）要删除权限；粘贴上传（系统剪贴板文件）要上传权限，各自按权限出现
  if (canDelete.value) {
    items.push(menuItem('粘贴', ClipboardPaste, () => void pasteFromClip(), { disabled: !canPaste.value }))
  }
  if (canUpload.value) {
    items.push(menuItem('粘贴上传', ClipboardPaste, () => void pasteFromSystemClipboard()))
  }
  const newChildren: MenuItem[] = [
    // 新建文件夹归上传权限（后端把 mkdir 归在 web-upload）
    ...(canUpload.value ? [menuItem('文件夹', FolderPlus, newFolder)] : []),
    // 上传文件 / 上传文件夹走系统选择器（弹到主机桌面），远程会话里直接不出现
    ...(!isRemoteSession && canUpload.value
      ? [
          menuItem('上传文件', HardDriveUpload, () => void pickAndUploadFiles()),
          menuItem('上传文件夹', FolderOpen, () => void pickAndUploadFolder()),
        ]
      : []),
  ]
  if (newChildren.length) {
    items.push(menuDivider(), menuSubmenu('新建', FolderPlus, newChildren))
  }
  if (items.length) items.push(menuDivider())
  items.push(
    menuSubmenu('排序', ArrowUpDown, [
      menuItem('名称', null, () => tabs.setSort(s.id, 'name', s.sortAsc), { checked: s.sortKey === 'name' }),
      menuItem('修改时间', null, () => tabs.setSort(s.id, 'modified', s.sortAsc), {
        checked: s.sortKey === 'modified',
      }),
      menuItem('类型', null, () => tabs.setSort(s.id, 'type', s.sortAsc), { checked: s.sortKey === 'type' }),
      menuItem('大小', null, () => tabs.setSort(s.id, 'size', s.sortAsc), { checked: s.sortKey === 'size' }),
      menuDivider(),
      menuItem('递增', null, () => tabs.setSort(s.id, s.sortKey, true), { checked: s.sortAsc }),
      menuItem('递减', null, () => tabs.setSort(s.id, s.sortKey, false), { checked: !s.sortAsc }),
    ]),
    menuSubmenu('查看', LayoutGrid, [
      menuItem('网格', null, () => tabs.setViewMode(s.id, 'grid'), { checked: s.viewMode === 'grid' }),
      menuItem('列表', null, () => tabs.setViewMode(s.id, 'list'), { checked: s.viewMode === 'list' }),
    ]),
    menuDivider(),
    menuItem('全部选中', null, selectAll),
    menuItem('刷新', RefreshCw, () => void load())
  )
  return items
}

// ---------- 上传 ----------
const dragging = ref(false)

/** 系统选择器选本机文件（可多选），确认后由后端直读上传；取消不动 */
async function pickAndUploadFiles() {
  const paths = await pickLocalFiles()
  if (!paths.length) return
  dialogs.open({ kind: 'uploadLocal', localPaths: paths, remoteDir: props.state.path })
}

/** 系统选择器选本机文件夹，确认后由后端直读上传；取消不动 */
async function pickAndUploadFolder() {
  const dir = await pickLocalFolder()
  if (!dir) return
  dialogs.open({ kind: 'uploadLocal', localPaths: [dir], remoteDir: props.state.path })
}

/** 拖放 / 粘贴的条目按相对路径去重（后端的清单不许重名） */
function uniqueEntries(list: UploadEntry[]): UploadEntry[] {
  const seen = new Set<string>()
  return list.filter((e) => {
    const key = relPathOf(e)
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

/** 上传任务行的名字：单个文件用它的文件名，多个是「N 个文件」 */
function uploadName(list: UploadEntry[]): string {
  return list.length === 1 ? relPathOf(list[0]) : `${list.length} 个文件`
}

async function startUpload(raw: UploadEntry[], force: boolean) {
  const list = uniqueEntries(raw)
  if (!list.length) return
  // 事件通道在线：先算哈希、再登记（预检 + 续传判定），然后流式发数据。行在拖入当下就
  // 建出来（哈希和登记都要时间，不能这段时间里什么反馈都没有），登记响应一到就并进后端
  // 任务，之后进度按云端确认的字节走。
  // 通道离线、或后端还没有登记接口（404）：退回老流程。
  if (transfer.sseState === 'open') {
    // 算哈希期间行是「不确定态」：条在动，不显示百分比与字节、也到不了 100%
    //（算完等登记的那几秒同样如此），并入后端任务后才恢复真实百分比
    const rowId = transfer.addLocalUpload(
      uploadName(list),
      list.reduce((s, e) => s + e.file.size, 0),
      { indeterminate: true }
    )
    // 浏览器先把每个文件的 SHA-256 流式算好（Worker 后台分块算，不占主线程、内存只跟
    // 分块有关）；这期间可以取消这一行。个别文件算不出来就省略它的哈希，后端对它退回
    // 落盘路径。
    const job = hashEntries(list.map((e) => ({ key: relPathOf(e), file: e.file })))
    transfer.registerHashingCancel(rowId, job.cancel)
    let hashes: Map<string, string>
    try {
      const out = await job.result
      if (out.cancelled) {
        // 用户取消：行已被标成已取消，槽位作废，不发登记
        transfer.releaseUploadSlot(rowId)
        return
      }
      hashes = out.hashes
    } finally {
      transfer.disposeHashingCancel(rowId)
    }
    let plan: BeginUploadResult
    try {
      plan = await beginUpload(props.state.path, list, force, hashes)
    } catch (e) {
      transfer.dropLocalUpload(rowId)
      if (e instanceof ApiError && e.status === 404) return startUploadLegacy(list, force)
      if (e instanceof ApiError && e.isConflict && !force) {
        dialogs.open({
          kind: 'confirm',
          title: '存在同名文件',
          message: `${e.message}，是否覆盖上传？`,
          confirmText: '覆盖上传',
          submit: () => startUpload(list, true),
        })
        return
      }
      toast.error(e instanceof Error ? e.message : '上传失败')
      return
    }
    if (!plan.task_id) {
      transfer.dropLocalUpload(rowId)
      toast.info(`已在云端，跳过 ${plan.skip.length} 项`)
      return
    }
    transfer.adoptUpload(rowId, plan.task_id)
    const skip = new Set(plan.skip)
    const sending = list.filter((e) => !skip.has(relPathOf(e)))
    try {
      // 响应只代表本地服务收完了数据；完成提示与目录刷新都等任务的终态事件
      await uploadMultipart(props.state.path, sending, force, undefined, plan.task_id)
    } catch {
      // 数据流断了：任务怎么收尾由后端定（见 settleBrokenUpload），这里不重复提示
      void transfer.settleBrokenUpload(plan.task_id)
    }
    return
  }
  return startUploadLegacy(list, force)
}

/** 老流程：一次请求整批发给后端，它落完盘再上传（事件通道离线、或旧后端） */
async function startUploadLegacy(list: UploadEntry[], force: boolean) {
  const total = list.reduce((s, e) => s + e.file.size, 0)
  const name = uploadName(list)
  const rowId = transfer.addLocalUpload(name, total)
  try {
    // 响应只代表本地服务收下了文件，云端上传在后台任务里继续：
    // 交给后端任务后，「上传完成」提示与目录刷新都等真正的终态事件
    const taskId = await uploadMultipart(props.state.path, list, force, (loaded) =>
      transfer.updateLocalUpload(rowId, loaded)
    )
    if (transfer.adoptUpload(rowId, taskId)) return
    // 旧后端（无 task_id）或事件通道离线：保持原有立即收尾
    transfer.finishLocalUpload(rowId, true)
    transfer.releaseUploadSlot(rowId)
    toast.success(`上传完成：${name}`)
    tabs.bumpRefresh()
  } catch (e) {
    transfer.releaseUploadSlot(rowId)
    const status = (e as { status?: number }).status
    if (status === 409 && !force) {
      transfer.finishLocalUpload(rowId, false, '存在同名文件')
      dialogs.open({
        kind: 'confirm',
        title: '存在同名文件',
        message: `「${name}」在当前目录已存在，是否覆盖上传？`,
        confirmText: '覆盖上传',
        submit: () => startUploadLegacy(list, true),
      })
    } else {
      const msg = e instanceof Error ? e.message : '上传失败'
      transfer.finishLocalUpload(rowId, false, msg)
      toast.error(msg)
    }
  }
}

function onDragOver(e: DragEvent) {
  if (dragPayload()) {
    // 内部拖拽（移动/复制）要删除权限：没有 web-delete 时不作落点
    if (!canDelete.value) return
    // 内部拖拽：整块内容区可作落点（空白 = 移动/复制到当前目录）
    e.preventDefault()
    if (e.dataTransfer) e.dataTransfer.dropEffect = e.ctrlKey ? 'copy' : 'move'
    return
  }
  if (dragHasFiles(e)) {
    // 外部文件拖放上传需要 web-upload
    if (!canUpload.value) return
    e.preventDefault()
    dragging.value = true
  }
}
function onDragLeave() {
  dragging.value = false
}
function onDrop(e: DragEvent) {
  dragging.value = false
  const dt = e.dataTransfer
  if (!dt) return
  e.preventDefault()
  if (dragPayload()) {
    if (canDelete.value) void performDragInto(props.state.path, e)
    return
  }
  if (!canUpload.value) return
  void collectDroppedFiles(dt).then((list) => {
    if (list.length) void startUpload(list, false)
  })
}

/** 系统剪贴板读取（右键「粘贴上传」入口；Ctrl+V 走 paste 事件） */
async function pasteFromSystemClipboard() {
  try {
    const clipItems = await navigator.clipboard.read()
    const files: File[] = []
    let text = ''
    for (const ci of clipItems) {
      const fileTypes = ci.types.filter((t) => t.startsWith('image/') || t === 'Files' || t.startsWith('application/'))
      if (fileTypes.length) {
        for (const t of fileTypes) {
          const blob = await ci.getType(t)
          const ext = (t.split('/')[1] ?? 'bin').split('+')[0]
          files.push(new File([blob], `剪贴板.${ext}`, { type: t }))
        }
      } else if (ci.types.includes('text/plain')) {
        text = await (await ci.getType('text/plain')).text()
      }
    }
    if (files.length) {
      void startUpload(
        files.map((f) => ({ file: f })),
        false
      )
      return
    }
    // 本机路径上传只在本机会话可用；远程会话里像本机路径的文本不处理
    if (!isRemoteSession && text && looksLikeLocalPath(text)) {
      dialogs.open({ kind: 'uploadLocal', localPaths: [text.trim()], remoteDir: props.state.path })
      return
    }
    toast.info(isRemoteSession ? '剪贴板中没有可上传的文件' : '剪贴板中没有可上传的文件或本地路径')
  } catch {
    toast.info('无法读取剪贴板，请直接按 Ctrl+V 粘贴')
  }
}

/** Ctrl+V：系统剪贴板有文件/本地路径 → 上传（优先）；否则交由内部剪贴板兜底 */
function onWindowPaste(e: ClipboardEvent) {
  // 只有当前标签页是文件页、且本窗格聚焦时才处理（功能页上的粘贴不落到文件窗格）
  if (tabs.activeKind !== 'files' || !tabs.isFocused(props.tabId, props.state.id)) return
  // 弹窗开着时（焦点可能仍留在窗格行上）系统剪贴板粘贴不动作
  if (hasOpenModal()) return
  const dt = e.clipboardData
  if (!dt) return
  const files = Array.from(dt.files ?? [])
  const text = (dt.getData('text/plain') ?? '').trim()
  // 本机路径上传只在本机会话可用：远程会话里像本机路径的文本不算可上传内容
  const pathText = !isRemoteSession && canUpload.value && !!text && looksLikeLocalPath(text)
  // 系统剪贴板没有可上传内容时不拦，留给内部剪贴板兜底（armInternalPaste）
  if (!files.length && !pathText) return
  // 上传分支需要 web-upload：没有权限时不处理（内部剪贴板兜底自行判断 web-delete）
  if (!canUpload.value) return
  pastePending = false
  const active = document.activeElement
  if (
    active &&
    (active.tagName === 'INPUT' || active.tagName === 'TEXTAREA' || (active as HTMLElement).isContentEditable)
  ) {
    return
  }
  e.preventDefault()
  if (files.length) {
    void startUpload(
      files.map((f) => ({ file: f })),
      false
    )
    return
  }
  dialogs.open({ kind: 'uploadLocal', localPaths: [text], remoteDir: props.state.path })
}

function onOnline() {
  void load()
}

// ---------- 键盘 ----------
/** 焦点在输入框（搜索 / 地址编辑 / 弹窗输入）时不处理窗格快捷键 */
function inEditable(): boolean {
  const a = document.activeElement
  return !!a && (a.tagName === 'INPUT' || a.tagName === 'TEXTAREA' || (a as HTMLElement).isContentEditable)
}

/** Ctrl+V 兜底标记：浏览器仅在系统剪贴板可读时才派发 paste 事件 */
let pastePending = false

/** Ctrl+V：先等 paste 事件（系统剪贴板优先），短时间未到则按内部剪贴板粘贴 */
function armInternalPaste() {
  pastePending = true
  window.setTimeout(() => {
    if (!pastePending) return
    pastePending = false
    // 内部剪贴板粘贴要删除权限
    if (!canDelete.value) return
    void pasteFromClip()
  }, 150)
}

function onKeydown(e: KeyboardEvent) {
  if (!tabs.isFocused(props.tabId, props.state.id)) return
  // 弹窗栈非空时底下窗格快捷键一律不动作（含 Esc 的清选区分支：Esc 只归最上层弹窗）
  if (hasOpenModal()) return
  if (inEditable()) return
  // Alt+←/→/↑：后退 / 前进 / 上级（后退 / 前进与横幅按钮走同一条线）
  if (e.altKey) {
    if (e.key === 'ArrowLeft') {
      e.preventDefault()
      back()
    } else if (e.key === 'ArrowRight') {
      e.preventDefault()
      forward()
    } else if (e.key === 'ArrowUp') {
      e.preventDefault()
      tabs.goUp(props.state.id)
    }
    return
  }
  if (e.ctrlKey || e.metaKey) {
    switch (e.key.toLowerCase()) {
      case 'a':
        e.preventDefault()
        selectAll()
        break
      case 'c':
        // 内部剪贴板复制是删除类写操作的前半段（与剪切 / 粘贴同属 web-delete）
        if (!canDelete.value) break
        copySelection()
        break
      case 'x':
        if (!canDelete.value) break
        cutSelection()
        break
      case 'v':
        // 不 preventDefault，让原生 paste 事件照常派发（系统剪贴板优先）
        armInternalPaste()
        break
      case 'l':
        e.preventDefault()
        // 地址栏在横幅上：经动作槽请求 AddressBar 进入编辑
        requestCrumbEdit()
        break
      case 'f':
      case 'e':
        e.preventDefault()
        // 搜索框在横幅上：经动作槽请求 AddressBar 聚焦搜索框
        requestSearchFocus()
        break
    }
    return
  }
  switch (e.key) {
    case 'Escape':
      props.state.selection = []
      break
    case 'F2':
      if (!canDelete.value) break
      renameSelection()
      break
    case 'F5':
      e.preventDefault()
      void load()
      break
    case 'Delete':
      if (!canDelete.value) break
      e.preventDefault()
      deleteSelection()
      break
    case 'Backspace':
      e.preventDefault()
      tabs.goUp(props.state.id)
      break
    case 'Enter': {
      if (props.state.selection.length === 1) {
        const it = entries.value.find((i) => i.name === props.state.selection[0])
        if (it) openItem(it)
      }
      break
    }
  }
}

// ---------- 横幅登记（地址行 + 命令栏在 FilesChrome，动作全部仍归本组件） ----------
// getter 让横幅每次渲染时求值并收集依赖；方法引用 setup 闭包，不依赖 this。
// state / tabId 也必须是 getter：切换标签页时本组件**不重新挂载、只换 props**（两个标签页的
// 窗格树形状相同时 Vue 复用实例），登记对象要始终指向当前的窗格。
const chrome: PaneChrome = {
  get state() {
    return props.state
  },
  get tabId() {
    return props.tabId
  },
  get canBack() {
    return pageCanBack.value || canBack.value
  },
  get canForward() {
    return canForward.value || pageCanForward.value
  },
  get canPaste() {
    return canPaste.value
  },
  refresh: () => void load(),
  navigate,
  dropTo: onBreadcrumbDrop,
  back,
  forward,
  up: () => tabs.goUp(props.state.id),
  setSearch: (q) => tabs.setSearch(props.state.id, q),
  newFolder,
  uploadFile: () => void pickAndUploadFiles(),
  uploadFolder: () => void pickAndUploadFolder(),
  cutSelection,
  copySelection,
  pasteFromClip: () => void pasteFromClip(),
  renameSelection,
  deleteSelection,
  setSort: (key, asc) => tabs.setSort(props.state.id, key, asc),
  setViewMode: (mode) => tabs.setViewMode(props.state.id, mode),
  split: (dir) => tabs.splitPane(props.tabId, props.state.id, dir),
  selectAll,
  closePane: () => tabs.closePane(props.tabId, props.state.id),
}
registerPaneChrome(chrome)
// 实例被复用到另一个窗格（切到别的标签页）时按新的窗格 id 重新登记、旧 id 注销，横幅才会跟过去
watch(
  () => props.state.id,
  (_, old) => {
    unregisterPaneChrome(old)
    registerPaneChrome(chrome)
  }
)

/** 标签内有多个窗格时给聚焦窗格画内描边（单窗格不画） */
const paneFocused = computed(() => tabs.activeTab?.pane.type === 'split' && tabs.isFocused(props.tabId, props.state.id))

onMounted(() => {
  window.addEventListener('paste', onWindowPaste)
  window.addEventListener('online', onOnline)
})
onBeforeUnmount(() => {
  window.removeEventListener('paste', onWindowPaste)
  window.removeEventListener('online', onOnline)
  unregisterPaneChrome(props.state.id)
})
</script>

<template>
  <div
    ref="rootEl"
    class="flex h-full min-h-0 min-w-0 flex-1 flex-col outline-none"
    tabindex="0"
    :data-pane-root="state.id"
    :class="{ 'pane-focused': paneFocused }"
    @mousedown.capture="focusPane"
    @keydown="onKeydown"
  >
    <!-- 内容区 -->
    <div
      ref="contentEl"
      class="relative min-h-0 flex-1 overflow-auto"
      @dragover="onDragOver"
      @dragleave="onDragLeave"
      @drop="onDrop"
      @mousedown="onContentMouseDown"
      @click.capture="onContentClickCapture"
    >
      <div v-if="loading && !entries.length" class="flex h-full items-center justify-center">
        <LoaderCircle :size="22" class="animate-spin text-faint" />
      </div>

      <div
        v-else-if="loadError && !entries.length"
        class="flex h-full flex-col items-center justify-center gap-2 text-sm text-dim"
      >
        <TriangleAlert :size="26" class="text-warning" />
        <span>{{ loadError }}</span>
        <button class="btn btn-sm rounded-[0.625rem]" @click="load()">重试</button>
      </div>

      <div
        v-else-if="!filtered.length"
        class="flex h-full flex-col items-center justify-center gap-2 text-sm text-faint"
      >
        <FolderOpen :size="30" class="opacity-40" :stroke-width="1.4" />
        <span>{{ state.search ? '无匹配结果' : '空目录' }}</span>
      </div>

      <FileGrid
        v-else-if="state.viewMode === 'grid'"
        :items="filtered"
        :dir="entriesDir"
        :selection="state.selection"
        @item-click="onItemClick"
        @item-open="openItem"
        @item-menu="onItemMenu"
        @blank-click="onBlankClick"
        @blank-open="tabs.goUp(state.id)"
        @blank-menu="onBlankMenu"
        @item-drop="onItemDrop"
      />
      <FileList
        v-else
        :items="filtered"
        :dir="entriesDir"
        :selection="state.selection"
        :sort-key="state.sortKey"
        :sort-asc="state.sortAsc"
        @item-click="onItemClick"
        @item-open="openItem"
        @item-menu="onItemMenu"
        @blank-click="onBlankClick"
        @blank-menu="onBlankMenu"
        @item-drop="onItemDrop"
        @sort="(key) => tabs.setSort(state.id, key)"
      />

      <!-- 拖拽上传覆盖层 -->
      <div
        v-if="dragging"
        class="pointer-events-none absolute inset-2 z-20 flex items-center justify-center rounded-2xl border-2 border-dashed border-primary/50 bg-primary/5 text-sm font-medium text-primary"
      >
        松开以上传到此目录
      </div>

      <!-- 框选矩形 -->
      <div
        v-if="marquee"
        class="pointer-events-none absolute z-30 rounded-[0.5rem] border border-primary/60 bg-primary/10"
        :style="{
          left: `${marquee.x}px`,
          top: `${marquee.y}px`,
          width: `${marquee.w}px`,
          height: `${marquee.h}px`,
        }"
      />
    </div>

    <!-- 状态条 -->
    <div class="flex items-center gap-3 border-t border-base-border px-3 py-1 text-[11px] text-faint">
      <span>{{ filtered.length }} 项</span>
      <span v-if="selCount">已选 {{ selCount }} 项 · {{ formatBytes(selSize) }}</span>
      <span v-if="loadError" class="text-error">{{ loadError }}</span>
      <div class="flex-1" />
      <span v-if="transfer.sseState === 'error'" class="text-warning">连接已断开，重连中</span>
    </div>
  </div>
</template>

<style scoped>
/* 分屏时聚焦窗格的内描边：不占布局（不位移），主题色浅色 / 深色下都可见 */
.pane-focused {
  box-shadow: inset 0 0 0 1.5px color-mix(in srgb, var(--color-primary) 55%, transparent);
}
</style>
