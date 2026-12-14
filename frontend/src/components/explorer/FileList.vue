<script setup lang="ts">
import { ArrowDown, ArrowUp } from 'lucide-vue-next'
import type { FileItem } from '../../api/types'
import { formatBytes, formatShortTime } from '../../utils/format'
import KindIcon from './KindIcon.vue'

const props = defineProps<{
  items: FileItem[]
  selection: string[]
  sortKey: 'name' | 'size' | 'modified'
  sortAsc: boolean
}>()

const emit = defineEmits<{
  itemClick: [e: MouseEvent, item: FileItem, index: number]
  itemOpen: [item: FileItem]
  itemMenu: [e: MouseEvent, item: FileItem]
  blankClick: [e: MouseEvent]
  blankMenu: [e: MouseEvent]
  sort: [key: 'name' | 'size' | 'modified']
}>()

function isSelected(item: FileItem): boolean {
  return props.selection.includes(item.name)
}

function headClass(key: 'name' | 'size' | 'modified'): string {
  return props.sortKey === key ? 'text-base-content font-medium' : 'text-faint hover:text-dim'
}
</script>

<template>
  <div
    class="min-h-full"
    @click.self="emit('blankClick', $event)"
    @contextmenu="emit('blankMenu', $event)"
  >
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
        class="file-item grid cursor-default select-none grid-cols-[minmax(0,1fr)_96px_150px] items-center gap-2 px-2 py-1 text-sm"
        :class="{ selected: isSelected(item) }"
        :title="item.name"
        @click="emit('itemClick', $event, item, idx)"
        @dblclick="emit('itemOpen', item)"
        @contextmenu="emit('itemMenu', $event, item)"
      >
        <div class="flex min-w-0 items-center gap-2">
          <KindIcon :name="item.name" :kind="item.kind" :size="17" />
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
