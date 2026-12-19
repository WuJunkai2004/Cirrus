<script setup lang="ts">
import { computed } from 'vue'
import { useTabsStore } from '../../stores/tabs'
import PaneNode from './PaneNode.vue'

const tabs = useTabsStore()

const tab = computed(() => tabs.activeTab)
</script>

<template>
  <!-- 只在有激活标签页时被外壳渲染（无标签页的空态归 App.vue） -->
  <section v-if="tab" class="flex min-h-0 min-w-0 flex-1 overflow-hidden">
    <PaneNode :node="tab.pane" :tab-id="tab.id" class="min-h-0 min-w-0 flex-1" />
  </section>
</template>
