<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  ArrowUpDown,
  Check,
  ClipboardPaste,
  Download,
  Eye,
  FolderInput,
  FolderOpen,
  FolderPlus,
  FolderOutput,
  HardDriveUpload,
  LayoutGrid,
  List,
  LoaderCircle,
  Pencil,
  RefreshCw,
  Search,
  Share2,
  SquareSplitHorizontal,
  SquareSplitVertical,
  Trash2,
  TriangleAlert,
  X,
} from 'lucide-vue-next'
import { ApiError } from '../../api/client'
import { filesApi } from '../../api/files'
import { uploadMultipart, type UploadEntry } from '../../api/uploads'
import type { FileItem } from '../../api/types'
import { useContextMenuStore } from '../../stores/context'
import { useDialogsStore } from '../../stores/dialogs'
import { useTabsStore, type FileViewState } from '../../stores/tabs'
import { useToastStore } from '../../stores/toast'
import { useTransferStore } from '../../stores/transfer'
import { useUiStore } from '../../stores/ui'
import { collectDroppedFiles, dragHasFiles, looksLikeLocalPath } from '../../utils/dnd'
import { formatBytes } from '../../utils/format'
import { menuDivider, menuItem, type MenuItem } from '../../utils/menu'
import { joinPath } from '../../utils/path'
import Dropdown from '../common/Dropdown.vue'
import Breadcrumb from './Breadcrumb.vue'
import FileGrid from './FileGrid.vue'
import FileList from './FileList.vue'

const props = defineProps<{
  /** 该 pane 的视图状态（store 内响应式对象） */
  state: FileViewState
  tabId: string
  /** 标签内仅此一个 pane 时隐藏「关闭窗格」 */
  solo: boolean
}>()

const tabs = useTabsStore()
const dialogs = useDialogsStore()
const toast = useToastStore()
const transfer = useTransferStore()
const ui = useUiStore()
const ctx = useContextMenuStore()

// ---------- 数据加载 ----------
const entries = ref<FileItem[]>([])
const loading = ref(false)
const loadError = ref('')
const anchor = ref(-1)

async function load() {
  loading.value = true
  loadError.value = ''
  try {
    entries.value = await filesApi.listAll(props.state.path)
  } catch (e) {
    loadError.value = e instanceof Error ? e.message : '加载失败'
    entries.value = []
  } finally {
    loading.value = false
  }
}

watch(
  () => props.state.path,
  () => {
    anchor.value = -1
    void load()
  },
  { immediate: true },
)
// 任何 mutation（重命名/移动/删除/上传）后全局刷新
watch(() => tabs.refreshTick, () => void load())

// ---------- 排序 + 搜索过滤 ----------
const filtered = computed(() => {
  const s = props.state
  const q = s.search.trim().toLowerCase()
  const base = q ? entries.value.filter((i) => i.name.toLowerCase().includes(q)) : entries.value
  const dirFirst = (a: FileItem, b: FileItem) => Number(b.kind === 'dir') - Number(a.kind === 'dir')
  const mul = s.sortAsc ? 1 : -1
  const cmp = (a: FileItem, b: FileItem): number => {
    if (s.sortKey === 'size') return a.size - b.size
    if (s.sortKey === 'modified') return (Date.parse(a.modified) || 0) - (Date.parse(b.modified) || 0)
    return a.name.localeCompare(b.name, 'zh-Hans-CN')
  }
  return [...base].sort((a, b) => dirFirst(a, b) || cmp(a, b) * mul)
})

const selCount = computed(() => props.state.selection.length)
const selSize = computed(() => {
  const sel = new Set(props.state.selection)
  return entries.value
    .filter((i) => sel.has(i.name) && i.kind !== 'dir')
    .reduce((sum, i) => sum + i.size, 0)
})

const canBack = computed(() => props.state.hIndex > 0)
const canForward = computed(() => props.state.hIndex < props.state.history.length - 1)

function navigate(path: string) {
  tabs.navigate(props.state.id, path)
}
function focusPane() {
  tabs.focusPane(props.tabId, props.state.id)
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
  const full = joinPath(props.state.path, item.name)
  if (item.kind === 'dir') navigate(full)
  else dialogs.open({ kind: 'preview', item, path: full })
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
    void transfer.createDownload(joinPath(props.state.path, t.name), t.name)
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
  const full = joinPath(props.state.path, item.name)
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
      toast.success('已重命名')
      tabs.bumpRefresh()
      void load()
    },
  })
}

function deleteItems(targets: FileItem[]) {
  const paths = targets.map((t) => joinPath(props.state.path, t.name))
  dialogs.open({
    kind: 'confirm',
    title: targets.length === 1 ? `删除「${targets[0].name}」？` : `删除 ${targets.length} 项？`,
    message: '项目将移入云盘回收站。',
    confirmText: '删除',
    danger: true,
    submit: async () => {
      const results = await Promise.allSettled(paths.map((p) => filesApi.delete(p, true)))
      const failed = results.filter((r) => r.status === 'rejected').length
      if (failed) toast.error(`${failed} 项删除失败`)
      else toast.success(targets.length === 1 ? '已删除' : `已删除 ${targets.length} 项`)
      tabs.bumpRefresh()
      void load()
    },
  })
}

function moveItems(targets: FileItem[]) {
  const sources = targets.map((t) => joinPath(props.state.path, t.name))
  dialogs.open({
    kind: 'picker',
    title: `移动 ${sources.length} 项到…`,
    mode: 'move',
    sources,
    initial: props.state.path,
    submit: async (dir) => {
      try {
        await filesApi.move(sources, dir)
        toast.success('已移动')
        tabs.bumpRefresh()
      } catch (e) {
        if (e instanceof ApiError && e.isConflict) toast.warning('目标存在同名冲突，移动未执行')
        else throw e
      }
    },
  })
}

function copyItems(targets: FileItem[]) {
  const sources = targets.map((t) => joinPath(props.state.path, t.name))
  dialogs.open({
    kind: 'picker',
    title: `复制 ${sources.length} 项到…`,
    mode: 'copy',
    sources,
    initial: props.state.path,
    submit: async (dir) => {
      try {
        await filesApi.copy(sources, dir, false)
        toast.success('已复制')
        tabs.bumpRefresh()
      } catch (e) {
        if (e instanceof ApiError && e.isConflict) {
          dialogs.open({
            kind: 'confirm',
            title: '目标存在同名文件',
            message: '是否覆盖目标目录中的同名文件？',
            confirmText: '覆盖复制',
            submit: async () => {
              await filesApi.copy(sources, dir, true)
              toast.success('已复制（覆盖）')
              tabs.bumpRefresh()
            },
          })
        } else throw e
      }
    },
  })
}

function buildItemMenu(targets: FileItem[]): MenuItem[] {
  const single = targets.length === 1 ? targets[0] : null
  const full = single ? joinPath(props.state.path, single.name) : ''
  const isDir = single?.kind === 'dir'
  return [
    single && !isDir
      ? menuItem('预览', Eye, () => dialogs.open({ kind: 'preview', item: single, path: full }))
      : menuItem('打开', FolderOpen, single ? () => openItem(single) : undefined, { disabled: !single }),
    menuItem('下载', Download, () => downloadTargets(targets)),
    menuItem('分享', Share2, undefined, { disabled: true }),
    menuDivider(),
    menuItem('重命名', Pencil, single ? () => renameItem(single) : undefined, { disabled: targets.length !== 1 }),
    menuItem('移动到…', FolderInput, () => moveItems(targets)),
    menuItem('复制到…', FolderOutput, () => copyItems(targets)),
    menuItem('删除', Trash2, () => deleteItems(targets), { danger: true }),
    menuDivider(),
    menuItem('刷新', RefreshCw, () => void load()),
  ]
}

function buildBlankMenu(): MenuItem[] {
  const s = props.state
  return [
    menuItem('粘贴上传', ClipboardPaste, () => void pasteFromSystemClipboard()),
    menuItem('新建文件夹', FolderPlus, newFolder),
    menuItem('上传文件', HardDriveUpload, () => fileInput.value?.click()),
    menuDivider(),
    menuItem('按名称排序', s.sortKey === 'name' ? Check : null, () => tabs.setSort(s.id, 'name')),
    menuItem('按大小排序', s.sortKey === 'size' ? Check : null, () => tabs.setSort(s.id, 'size')),
    menuItem('按修改时间排序', s.sortKey === 'modified' ? Check : null, () => tabs.setSort(s.id, 'modified')),
    menuItem(s.sortAsc ? '当前：升序（切换为降序）' : '当前：降序（切换为升序）', ArrowUpDown, () => tabs.setSort(s.id, s.sortKey)),
    menuDivider(),
    menuItem('网格视图', s.viewMode === 'grid' ? Check : null, () => tabs.setViewMode(s.id, 'grid')),
    menuItem('列表视图', s.viewMode === 'list' ? Check : null, () => tabs.setViewMode(s.id, 'list')),
    menuDivider(),
    menuItem('全部选中', null, selectAll),
    menuItem('刷新', RefreshCw, () => void load()),
  ]
}

// ---------- 上传 ----------
const fileInput = ref<HTMLInputElement | null>(null)
const dirInput = ref<HTMLInputElement | null>(null)
const dragging = ref(false)

function onFilePick(e: Event) {
  const input = e.target as HTMLInputElement
  const list = Array.from(input.files ?? []).map((f) => ({ file: f }))
  input.value = ''
  if (list.length) void startUpload(list, false)
}

function onDirPick(e: Event) {
  const input = e.target as HTMLInputElement
  const list = Array.from(input.files ?? []).map((f) => ({
    file: f,
    relPath: (f as File & { webkitRelativePath?: string }).webkitRelativePath || f.name,
  }))
  input.value = ''
  if (list.length) void startUpload(list, false)
}

async function startUpload(list: UploadEntry[], force: boolean) {
  const total = list.reduce((s, e) => s + e.file.size, 0)
  const name = list.length === 1 ? (list[0].relPath ?? list[0].file.name) : `${list.length} 个文件`
  const taskId = transfer.addLocalUpload(name, total)
  try {
    await uploadMultipart(props.state.path, list, force, (loaded) =>
      transfer.updateLocalUpload(taskId, loaded),
    )
    transfer.finishLocalUpload(taskId, true)
    toast.success(`上传完成：${name}`)
    tabs.bumpRefresh()
    void load()
  } catch (e) {
    const status = (e as { status?: number }).status
    if (status === 409 && !force) {
      transfer.finishLocalUpload(taskId, false, '存在同名文件')
      dialogs.open({
        kind: 'confirm',
        title: '存在同名文件',
        message: `「${name}」在当前目录已存在，是否覆盖上传？`,
        confirmText: '覆盖上传',
        submit: () => startUpload(list, true),
      })
    } else {
      const msg = e instanceof Error ? e.message : '上传失败'
      transfer.finishLocalUpload(taskId, false, msg)
      toast.error(msg)
    }
  }
}

function onDragOver(e: DragEvent) {
  if (dragHasFiles(e)) {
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
      const fileTypes = ci.types.filter(
        (t) => t.startsWith('image/') || t === 'Files' || t.startsWith('application/'),
      )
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
      void startUpload(files.map((f) => ({ file: f })), false)
      return
    }
    if (text && looksLikeLocalPath(text)) {
      dialogs.open({ kind: 'uploadLocal', localPath: text.trim(), remoteDir: props.state.path })
      return
    }
    toast.info('剪贴板中没有可上传的文件或本地路径')
  } catch {
    toast.info('无法读取剪贴板，请直接按 Ctrl+V 粘贴')
  }
}

/** Ctrl+V：文件对象直接上传；纯文本且像本地路径 → 确认后走 /api/upload/local */
function onWindowPaste(e: ClipboardEvent) {
  if (!tabs.isFocused(props.tabId, props.state.id) || ui.view !== 'files') return
  const active = document.activeElement
  if (
    active &&
    (active.tagName === 'INPUT' || active.tagName === 'TEXTAREA' || (active as HTMLElement).isContentEditable)
  ) {
    return
  }
  const dt = e.clipboardData
  if (!dt) return
  const files = Array.from(dt.files ?? [])
  if (files.length) {
    e.preventDefault()
    void startUpload(files.map((f) => ({ file: f })), false)
    return
  }
  const text = (dt.getData('text/plain') ?? '').trim()
  if (text && looksLikeLocalPath(text)) {
    e.preventDefault()
    dialogs.open({ kind: 'uploadLocal', localPath: text, remoteDir: props.state.path })
  }
}

function onOffline() {
  toast.warning('网络已断开，操作可能失败')
}
function onOnline() {
  toast.success('网络已恢复')
  void load()
}

// ---------- 键盘 ----------
function onKeydown(e: KeyboardEvent) {
  if (!tabs.isFocused(props.tabId, props.state.id)) return
  if (e.ctrlKey || e.metaKey) {
    if (e.key.toLowerCase() === 'a') {
      e.preventDefault()
      selectAll()
    }
    return
  }
  switch (e.key) {
    case 'Escape':
      props.state.selection = []
      break
    case 'Delete':
      if (props.state.selection.length) {
        e.preventDefault()
        deleteItems(entries.value.filter((i) => props.state.selection.includes(i.name)))
      }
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

function onSearchInput(e: Event) {
  tabs.setSearch(props.state.id, (e.target as HTMLInputElement).value)
}

onMounted(() => {
  // webkitdirectory 无标准属性写法，挂载后设置
  dirInput.value?.setAttribute('webkitdirectory', '')
  window.addEventListener('paste', onWindowPaste)
  window.addEventListener('online', onOnline)
  window.addEventListener('offline', onOffline)
})
onBeforeUnmount(() => {
  window.removeEventListener('paste', onWindowPaste)
  window.removeEventListener('online', onOnline)
  window.removeEventListener('offline', onOffline)
})
</script>

<template>
  <div
    class="flex h-full min-h-0 min-w-0 flex-1 flex-col outline-none"
    tabindex="0"
    @mousedown.capture="focusPane"
    @keydown="onKeydown"
  >
    <!-- 工具条 -->
    <div class="flex flex-wrap items-center gap-0.5 border-b border-base-border px-1.5 py-1">
      <button class="icon-btn" title="后退" :disabled="!canBack" @click="tabs.goBack(state.id)">
        <ArrowLeft :size="16" />
      </button>
      <button class="icon-btn" title="前进" :disabled="!canForward" @click="tabs.goForward(state.id)">
        <ArrowRight :size="16" />
      </button>
      <button class="icon-btn" title="上级目录 (Backspace)" @click="tabs.goUp(state.id)">
        <ArrowUp :size="16" />
      </button>

      <Breadcrumb :path="state.path" class="ml-1 min-w-24" @navigate="navigate" />

      <div class="relative ml-1 w-28 transition-all focus-within:w-36">
        <Search :size="13" class="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-faint" />
        <input
          :value="state.search"
          placeholder="搜索"
          class="input h-7 min-h-0 w-full rounded-[0.625rem] border-0 bg-base-content/3 pl-7 text-xs focus:bg-base-content/5 focus:outline-none"
          @input="onSearchInput"
        />
      </div>

      <!-- 排序 -->
      <Dropdown align="right" panel-class="min-w-40">
        <template #trigger>
          <button class="icon-btn" title="排序方式">
            <ArrowUpDown :size="16" />
          </button>
        </template>
        <button class="menu-item" @click="tabs.setSort(state.id, 'name', true)">
          <Check v-if="state.sortKey === 'name' && state.sortAsc" :size="15" class="text-primary" />
          <span class="w-[15px]" v-else />
          名称升序
        </button>
        <button class="menu-item" @click="tabs.setSort(state.id, 'name', false)">
          <Check v-if="state.sortKey === 'name' && !state.sortAsc" :size="15" class="text-primary" />
          <span class="w-[15px]" v-else />
          名称降序
        </button>
        <button class="menu-item" @click="tabs.setSort(state.id, 'size', true)">
          <Check v-if="state.sortKey === 'size' && state.sortAsc" :size="15" class="text-primary" />
          <span class="w-[15px]" v-else />
          大小升序
        </button>
        <button class="menu-item" @click="tabs.setSort(state.id, 'size', false)">
          <Check v-if="state.sortKey === 'size' && !state.sortAsc" :size="15" class="text-primary" />
          <span class="w-[15px]" v-else />
          大小降序
        </button>
        <button class="menu-item" @click="tabs.setSort(state.id, 'modified', true)">
          <Check v-if="state.sortKey === 'modified' && state.sortAsc" :size="15" class="text-primary" />
          <span class="w-[15px]" v-else />
          时间升序
        </button>
        <button class="menu-item" @click="tabs.setSort(state.id, 'modified', false)">
          <Check v-if="state.sortKey === 'modified' && !state.sortAsc" :size="15" class="text-primary" />
          <span class="w-[15px]" v-else />
          时间降序
        </button>
      </Dropdown>

      <!-- 视图切换 -->
      <button
        class="icon-btn"
        :class="{ 'bg-base-content/5': state.viewMode === 'grid' }"
        title="网格视图"
        @click="tabs.setViewMode(state.id, 'grid')"
      >
        <LayoutGrid :size="16" />
      </button>
      <button
        class="icon-btn"
        :class="{ 'bg-base-content/5': state.viewMode === 'list' }"
        title="列表视图"
        @click="tabs.setViewMode(state.id, 'list')"
      >
        <List :size="16" />
      </button>

      <!-- 拆分 -->
      <Dropdown align="right" panel-class="min-w-36">
        <template #trigger>
          <button class="icon-btn" title="拆分窗格">
            <SquareSplitHorizontal :size="16" />
          </button>
        </template>
        <button class="menu-item" @click="tabs.splitPane(tabId, state.id, 'h')">
          <SquareSplitHorizontal :size="15" class="opacity-70" />
          向右拆分
        </button>
        <button class="menu-item" @click="tabs.splitPane(tabId, state.id, 'v')">
          <SquareSplitVertical :size="15" class="opacity-70" />
          向下拆分
        </button>
      </Dropdown>

      <button class="icon-btn" title="刷新" @click="load()">
        <RefreshCw :size="15" />
      </button>

      <!-- 上传 -->
      <Dropdown align="right" panel-class="min-w-36">
        <template #trigger>
          <button class="icon-btn" title="上传">
            <HardDriveUpload :size="16" />
          </button>
        </template>
        <button class="menu-item" @click="fileInput?.click()">
          <HardDriveUpload :size="15" class="opacity-70" />
          上传文件
        </button>
        <button class="menu-item" @click="dirInput?.click()">
          <FolderOpen :size="15" class="opacity-70" />
          上传文件夹
        </button>
      </Dropdown>

      <button class="icon-btn" title="新建文件夹" @click="newFolder">
        <FolderPlus :size="16" />
      </button>

      <div class="flex-1" />

      <button
        v-if="!solo"
        class="icon-btn"
        title="关闭此窗格"
        @click="tabs.closePane(tabId, state.id)"
      >
        <X :size="15" />
      </button>
    </div>

    <!-- 隐藏的文件选择 inputs -->
    <input ref="fileInput" type="file" multiple hidden @change="onFilePick" />
    <input ref="dirInput" type="file" multiple hidden @change="onDirPick" />

    <!-- 内容区 -->
    <div
      class="relative min-h-0 flex-1 overflow-auto"
      @dragover="onDragOver"
      @dragleave="onDragLeave"
      @drop="onDrop"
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
        :dir="state.path"
        :selection="state.selection"
        @item-click="onItemClick"
        @item-open="openItem"
        @item-menu="onItemMenu"
        @blank-click="onBlankClick"
        @blank-open="tabs.goUp(state.id)"
        @blank-menu="onBlankMenu"
      />
      <FileList
        v-else
        :items="filtered"
        :selection="state.selection"
        :sort-key="state.sortKey"
        :sort-asc="state.sortAsc"
        @item-click="onItemClick"
        @item-open="openItem"
        @item-menu="onItemMenu"
        @blank-click="onBlankClick"
        @blank-menu="onBlankMenu"
        @sort="(key) => tabs.setSort(state.id, key)"
      />

      <!-- 拖拽上传覆盖层 -->
      <div
        v-if="dragging"
        class="pointer-events-none absolute inset-2 z-20 flex items-center justify-center rounded-2xl border-2 border-dashed border-primary/50 bg-primary/5 text-sm font-medium text-primary"
      >
        松开以上传到此目录
      </div>
    </div>

    <!-- 状态条 -->
    <div class="flex items-center gap-3 border-t border-base-border px-3 py-1 text-[11px] text-faint">
      <span>{{ filtered.length }} 项</span>
      <span v-if="selCount">已选 {{ selCount }} 项 · {{ formatBytes(selSize) }}</span>
      <span v-if="loadError" class="text-error">{{ loadError }}</span>
      <div class="flex-1" />
      <span v-if="transfer.sseState === 'error'" class="text-warning">事件通道已断开，自动重连中</span>
    </div>
  </div>
</template>
