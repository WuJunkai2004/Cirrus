<script setup lang="ts">
import type { FileItem } from '../../api/types'
import { isImagePath, joinPath } from '../../utils/path'
import KindIcon from './KindIcon.vue'
import ThumbImg from './ThumbImg.vue'

const props = defineProps<{
  items: FileItem[]
  dir: string
  selection: string[]
}>()

const emit = defineEmits<{
  itemClick: [e: MouseEvent, item: FileItem, index: number]
  itemOpen: [item: FileItem]
  itemMenu: [e: MouseEvent, item: FileItem]
  blankClick: [e: MouseEvent]
  blankOpen: []
  blankMenu: [e: MouseEvent]
}>()

function isSelected(item: FileItem): boolean {
  return props.selection.includes(item.name)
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
        class="file-item group flex cursor-default select-none flex-col items-center gap-1 p-2"
        :class="{ selected: isSelected(item) }"
        :title="item.name"
        @click="emit('itemClick', $event, item, idx)"
        @dblclick="emit('itemOpen', item)"
        @contextmenu="emit('itemMenu', $event, item)"
      >
        <div
          class="flex aspect-square w-full items-center justify-center overflow-hidden rounded-lg bg-base-content/3"
        >
          <ThumbImg
            v-if="item.kind !== 'dir' && isImagePath(item.name)"
            :path="joinPath(dir, item.name)"
            :alt="item.name"
          />
          <KindIcon v-else :name="item.name" :kind="item.kind" :size="36" />
        </div>
        <div class="line-clamp-2 w-full break-all text-center text-[11px] leading-4">
          {{ item.name }}
        </div>
      </div>
    </div>
  </div>
</template>
