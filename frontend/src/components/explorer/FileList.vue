<script setup lang="ts">
import { ref } from 'vue'
import { ArrowDown, ArrowUp } from 'lucide-vue-next'
import type { FileItem } from '../../api/types'
import type { FileSortKey } from '../../stores/tabs'
import { DND_MIME, dragPayload, invalidInto, setDragPayload } from '../../utils/dnd'
import { formatBytes, formatShortTime } from '../../utils/format'
import { joinPath } from '../../utils/path'
import { useClipStore } from '../../stores/clip'
import { useLabelsStore } from '../../stores/labels'
import { useSessionStore } from '../../stores/session'
import KindIcon from './KindIcon.vue'

const props = defineProps<{
  items: FileItem[]
  dir: string
  selection: string[]
  /** 当前排序键：列头只有名称 / 大小 / 修改时间三列——「类型」键下任何列都不亮箭头（没有对应的列） */
  sortKey: FileSortKey
  sortAsc: boolean
}>()

const labels = useLabelsStore()
const clip = useClipStore()
const session = useSessionStore()

const emit = defineEmits<{
  itemClick: [e: MouseEvent, item: FileItem, index: number]
  itemOpen: [item: FileItem]
  itemMenu: [e: MouseEvent, item: FileItem]
  blankClick: [e: MouseEvent]
  blankMenu: [e: MouseEvent]
  sort: [key: FileSortKey]
  itemDrop: [e: DragEvent, item: FileItem]
}>()

function isSelected(item: FileItem): boolean {
  return props.selection.includes(item.name)
}

function headClass(key: FileSortKey): string {
  return props.sortKey === key ? 'text-base-content font-medium' : 'text-faint hover:text-dim'
}

// ---------- 内部拖拽（移动/复制），与 FileGrid 同一套语义 ----------
const dropTarget = ref<string | null>(null)

function onItemDragStart(e: DragEvent, item: FileItem) {
  // 内部拖拽（移动/复制）要删除权限：没有 web-delete 的账号会话直接取消拖拽
  if (!session.can('web-delete')) {
    e.preventDefault()
    return
  }
  const names = props.selection.includes(item.name) ? [...props.selection] : [item.name]
  if (!props.selection.includes(item.name)) {
    emit('itemClick', { ctrlKey: false, shiftKey: false } as MouseEvent, item, props.items.indexOf(item))
  }
  setDragPayload({ dir: props.dir, names })
  const dt = e.dataTransfer
  if (dt) {
    dt.setData(DND_MIME, JSON.stringify({ dir: props.dir, names }))
    dt.setData('text/plain', names.join('\n'))
    dt.effectAllowed = 'copyMove'
  }
}

function onItemDragEnd() {
  setDragPayload(null)
  dropTarget.value = null
}

function onItemDragOver(e: DragEvent, item: FileItem) {
  const p = dragPayload()
  if (!p || item.kind !== 'dir') return
  if (invalidInto(joinPath(props.dir, item.name), p)) return
  e.preventDefault()
  if (e.dataTransfer) e.dataTransfer.dropEffect = e.ctrlKey ? 'copy' : 'move'
  dropTarget.value = item.name
}

function onItemDragLeave(item: FileItem) {
  if (dropTarget.value === item.name) dropTarget.value = null
}

function onItemDrop(e: DragEvent, item: FileItem) {
  const p = dragPayload()
  if (!p || item.kind !== 'dir') return
  if (invalidInto(joinPath(props.dir, item.name), p)) return
  e.preventDefault()
  e.stopPropagation()
  dropTarget.value = null
  emit('itemDrop', e, item)
}
</script>

<template>
  <div class="min-h-full" @click.self="emit('blankClick', $event)" @contextmenu="emit('blankMenu', $event)">
    <!-- 列头（可点击排序） -->
    <div
      class="sticky top-0 z-10 grid grid-cols-[minmax(0,1fr)_96px_150px] items-center gap-2 border-b border-base-border bg-base-100/60 px-3 py-1.5 text-xs backdrop-blur-sm"
      @contextmenu.prevent="emit('blankMenu', $event)"
    >
      <button class="flex items-center gap-1 text-left" :class="headClass('name')" @click="emit('sort', 'name')">
        名称
        <ArrowUp v-if="sortKey === 'name' && sortAsc" :size="12" />
        <ArrowDown v-else-if="sortKey === 'name'" :size="12" />
      </button>
      <button class="text-right" :class="headClass('size')" @click="emit('sort', 'size')">
        <span class="inline-flex items-center gap-1">
          大小
          <ArrowUp v-if="sortKey === 'size' && sortAsc" :size="12" />
          <ArrowDown v-else-if="sortKey === 'size'" :size="12" />
        </span>
      </button>
      <button class="flex items-center gap-1" :class="headClass('modified')" @click="emit('sort', 'modified')">
        修改时间
        <ArrowUp v-if="sortKey === 'modified' && sortAsc" :size="12" />
        <ArrowDown v-else-if="sortKey === 'modified'" :size="12" />
      </button>
    </div>

    <div class="p-1">
      <div
        v-for="(item, idx) in items"
        :key="item.name"
        :data-file-item="item.name"
        class="file-item grid cursor-default select-none grid-cols-[minmax(0,1fr)_96px_150px] items-center gap-2 rounded-md px-2 py-1 text-sm"
        :class="{
          selected: isSelected(item),
          'drop-target': dropTarget === item.name,
          cut: clip.isCut(dir, item.name),
        }"
        :title="item.name"
        draggable="true"
        @click="emit('itemClick', $event, item, idx)"
        @dblclick="emit('itemOpen', item)"
        @contextmenu="emit('itemMenu', $event, item)"
        @dragstart="onItemDragStart($event, item)"
        @dragend="onItemDragEnd"
        @dragover="onItemDragOver($event, item)"
        @dragleave="onItemDragLeave(item)"
        @drop="onItemDrop($event, item)"
      >
        <div class="flex min-w-0 items-center gap-2">
          <KindIcon :name="item.name" :kind="item.kind" :size="17" :color="labels.colorOf(joinPath(dir, item.name))" />
          <span class="truncate">{{ item.name }}</span>
        </div>
        <div class="text-right text-xs text-dim">
          <span v-if="item.kind !== 'dir'" class="tabular-nums">{{ formatBytes(item.size) }}</span>
          <span v-else>—</span>
        </div>
        <div class="truncate text-xs text-dim" :title="item.modified">{{ formatShortTime(item.modified) }}</div>
      </div>
    </div>
  </div>
</template>
