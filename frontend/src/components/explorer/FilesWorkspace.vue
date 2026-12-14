<script setup lang="ts">
import { computed } from 'vue'
import { Plus } from 'lucide-vue-next'
import { useTabsStore } from '../../stores/tabs'
import PaneNode from './PaneNode.vue'

const tabs = useTabsStore()

const tab = computed(() => tabs.activeTab)
const solo = computed(() => tab.value?.pane.type === 'leaf')
</script>

<template>
  <div class="flex min-h-0 min-w-0 flex-1">
    <section v-if="tab" class="flex min-h-0 min-w-0 flex-1 overflow-hidden">
      <PaneNode :node="tab.pane" :tab-id="tab.id" :solo="solo" class="min-h-0 min-w-0 flex-1" />
    </section>

    <!-- 无标签页空态 -->
    <div v-else class="flex flex-1 items-center justify-center">
      <div class="cirrus-glass flex flex-col items-center gap-3 rounded-2xl px-10 py-8">
        <p class="text-sm text-dim">没有打开的标签页</p>
        <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="tabs.addTab('/')">
          <Plus :size="15" />
          新建标签页
        </button>
      </div>
    </div>
  </div>
</template>
