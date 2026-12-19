<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { Search } from 'lucide-vue-next'
import { useSessionStore } from '../../stores/session'
import HeaderRow from '../titlebar/HeaderRow.vue'
import NavButtons from '../titlebar/NavButtons.vue'
import { provideCrumbEdit, provideSearchFocus, type PaneChrome } from './paneChrome'
import Breadcrumb from './Breadcrumb.vue'

defineProps<{ chrome: PaneChrome }>()

const session = useSessionStore()

/** 上级的下限：账号会话限定根文件夹时在根处停住（本机 / 主人为 `/`） */
const floor = computed(() => (session.scoped ? session.root : '/'))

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
  <!-- 文件页的地址行：导航按钮组 + 地址栏 + 搜索，装进 HeaderRow 的三列骨架里。
       按下不接键盘焦点由 HeaderRow 统一拦（输入框例外，聚焦它们是刻意的） -->
  <HeaderRow>
    <template #nav>
      <NavButtons
        :can-back="chrome.canBack"
        :can-forward="chrome.canForward"
        :can-up="chrome.state.path !== floor"
        @back="chrome.back()"
        @forward="chrome.forward()"
        @up="chrome.up()"
        @refresh="chrome.refresh()"
      />
    </template>

    <Breadcrumb
      ref="breadcrumbRef"
      :path="chrome.state.path"
      @navigate="chrome.navigate"
      @drop-to="chrome.dropTo"
    />

    <template #tail>
      <div class="relative min-w-16">
        <Search :size="13" class="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-faint" />
        <input
          ref="searchEl"
          :value="chrome.state.search"
          placeholder="搜索"
          class="input h-7 min-h-0 w-full rounded-[0.625rem] border-0 bg-base-content/3 pl-7 text-xs focus:bg-base-content/5 focus:outline-none"
          @input="chrome.setSearch(($event.target as HTMLInputElement).value)"
        />
      </div>
    </template>
  </HeaderRow>
</template>
