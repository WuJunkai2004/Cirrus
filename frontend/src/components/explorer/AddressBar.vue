<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { ArrowLeft, ArrowRight, ArrowUp, RefreshCw, Search } from 'lucide-vue-next'
import { provideCrumbEdit, provideSearchFocus, type PaneChrome } from './paneChrome'
import Breadcrumb from './Breadcrumb.vue'

defineProps<{ chrome: PaneChrome }>()

/** 横幅按钮一律不接键盘焦点（键盘焦点留在窗格根，Delete / F2 等快捷键才不失效）；输入框例外，聚焦它们是刻意的 */
function onMousedown(e: MouseEvent) {
  if ((e.target as HTMLElement).closest('input')) return
  e.preventDefault()
}

const breadcrumbRef = ref<InstanceType<typeof Breadcrumb> | null>(null)
const searchEl = ref<HTMLInputElement | null>(null)

onMounted(() => {
  provideSearchFocus(() => {
    searchEl.value?.focus()
    searchEl.value?.select()
  })
  provideCrumbEdit(() => void breadcrumbRef.value?.startEdit())
})
onBeforeUnmount(() => {
  provideSearchFocus(null)
  provideCrumbEdit(null)
})
</script>

<template>
  <!-- 横幅第 2 行的地址行内容：导航 + 地址栏 + 搜索；禁止换行，按钮不接键盘焦点 -->
  <div
    class="flex min-w-0 flex-1 flex-nowrap items-center gap-0.5 overflow-hidden"
    @mousedown.capture="onMousedown"
  >
    <button class="icon-btn" title="后退" :disabled="!chrome.canBack" @click="chrome.back()">
      <ArrowLeft :size="16" />
    </button>
    <button class="icon-btn" title="前进" :disabled="!chrome.canForward" @click="chrome.forward()">
      <ArrowRight :size="16" />
    </button>
    <button class="icon-btn shrink-0" title="上级目录" @click="chrome.up()">
      <ArrowUp :size="16" />
    </button>
    <button class="icon-btn shrink-0" title="刷新" @click="chrome.refresh()">
      <RefreshCw :size="15" />
    </button>

    <Breadcrumb
      ref="breadcrumbRef"
      :path="chrome.state.path"
      class="ml-1 min-w-0 flex-1"
      @navigate="chrome.navigate"
      @drop-to="chrome.dropTo"
    />

    <div class="relative ml-1 w-32 min-w-16 shrink transition-all focus-within:w-44">
      <Search :size="13" class="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-faint" />
      <input
        ref="searchEl"
        :value="chrome.state.search"
        placeholder="搜索"
        class="input h-7 min-h-0 w-full rounded-[0.625rem] border-0 bg-base-content/3 pl-7 text-xs focus:bg-base-content/5 focus:outline-none"
        @input="chrome.setSearch(($event.target as HTMLInputElement).value)"
      />
    </div>
  </div>
</template>
