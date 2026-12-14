<script setup lang="ts">
import FileView from './FileView.vue'
import PaneSplitter from './PaneSplitter.vue'
import type { PaneTree } from '../../stores/tabs'

defineProps<{
  node: PaneTree
  tabId: string
  solo: boolean
}>()
</script>

<template>
  <!-- leaf：一个 FileView -->
  <div v-if="node.type === 'leaf'" class="flex h-full min-h-0 min-w-0 flex-col">
    <FileView :state="node.view" :tab-id="tabId" :solo="solo" />
  </div>

  <!-- split：可递归任意分割；最小 pane 320×240 -->
  <div
    v-else
    class="flex h-full min-h-0 min-w-0 overflow-auto"
    :class="node.dir === 'h' ? 'flex-row' : 'flex-col'"
  >
    <div
      class="flex min-h-[240px] min-w-[320px] shrink-0 grow-0 basis-0"
      :style="{ flexBasis: `${node.ratio * 100}%` }"
    >
      <PaneNode :node="node.children[0]" :tab-id="tabId" :solo="false" class="min-h-0 min-w-0 flex-1" />
    </div>
    <PaneSplitter v-model="node.ratio" :dir="node.dir" />
    <div class="min-h-[240px] min-w-[320px] flex-1">
      <PaneNode :node="node.children[1]" :tab-id="tabId" :solo="false" class="h-full min-h-0 min-w-0" />
    </div>
  </div>
</template>
