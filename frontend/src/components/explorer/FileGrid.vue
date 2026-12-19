<script setup lang="ts">
import { ref } from 'vue'
import type { FileItem } from '../../api/types'
import {
  DND_MIME,
  dragPayload,
  invalidInto,
  setDragPayload,
} from '../../utils/dnd'
import { joinPath, kindOf } from '../../utils/path'
import { useClipStore } from '../../stores/clip'
import { useLabelsStore } from '../../stores/labels'
import { useSessionStore } from '../../stores/session'
import KindIcon from './KindIcon.vue'
import ThumbImg from './ThumbImg.vue'

const props = defineProps<{
  items: FileItem[]
  dir: string
  selection: string[]
}>()

const labels = useLabelsStore()
const clip = useClipStore()
const session = useSessionStore()

const emit = defineEmits<{
  itemClick: [e: MouseEvent, item: FileItem, index: number]
  itemOpen: [item: FileItem]
  itemMenu: [e: MouseEvent, item: FileItem]
  blankClick: [e: MouseEvent]
  blankOpen: []
  blankMenu: [e: MouseEvent]
  /** 把条目拖放到某文件夹上（已校验合法） */
  itemDrop: [e: DragEvent, item: FileItem]
}>()

function isSelected(item: FileItem): boolean {
  return props.selection.includes(item.name)
}

// ---------- 内部拖拽（移动/复制） ----------
const dropTarget = ref<string | null>(null)

function onItemDragStart(e: DragEvent, item: FileItem) {
  // 内部拖拽（移动/复制）是写操作：没有管理权限的账号会话直接取消拖拽
  if (!session.can('web-manage')) {
    e.preventDefault()
    return
  }
  // Explorer 语义：拖已选项 = 拖整个选区；拖未选项 = 只拖该项（并顺手选中它）
  const names = props.selection.includes(item.name)
    ? [...props.selection]
    : [item.name]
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
  <div
    class="min-h-full"
    @click.self="emit('blankClick', $event)"
    @dblclick.self="emit('blankOpen')"
    @contextmenu="emit('blankMenu', $event)"
  >
    <div class="grid grid-cols-[repeat(auto-fill,minmax(104px,1fr))] gap-1 p-2">
      <div
        v-for="(item, idx) in items"
        :key="item.name"
        :data-file-item="item.name"
        class="file-item group flex cursor-default select-none flex-col items-center gap-1 rounded-lg p-2"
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
        <div
          class="flex aspect-square w-full items-center justify-center overflow-hidden rounded-lg bg-base-content/3"
        >
          <!-- 图片/视频走缩略图代理（稳定 URL + 磁盘缓存）；其余用类型图标 -->
          <ThumbImg
            v-if="item.kind !== 'dir' && ['image', 'video'].includes(kindOf(item.name, item.kind))"
            :path="joinPath(dir, item.name)"
            :version="`${item.size}-${item.modified}`"
            :alt="item.name"
          />
          <KindIcon
            v-else
            :name="item.name"
            :kind="item.kind"
            :size="36"
            :color="labels.colorOf(joinPath(dir, item.name))"
          />
        </div>
        <div class="line-clamp-2 w-full break-all text-center text-[11px] leading-4">
          {{ item.name }}
        </div>
      </div>
    </div>
  </div>
</template>
