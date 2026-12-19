<script setup lang="ts">
import { computed } from 'vue'
import { useTabsStore } from '../../stores/tabs'
import HeaderRow from '../titlebar/HeaderRow.vue'
import CommandRow from '../titlebar/CommandRow.vue'
import AddressBar from './AddressBar.vue'
import CommandBar from './CommandBar.vue'
import { paneChromeOf, type PaneChrome } from './paneChrome'

const tabs = useTabsStore()

/** 当前标签页聚焦窗格的取用对象：切标签 / 切聚焦窗格 / 拆分 / 关闭窗格即时跟随；
 * 没有登记的窗格（无标签页 / 文件页未挂载）时两行只剩空骨架 */
const chrome = computed<PaneChrome | undefined>(
  () => paneChromeOf(tabs.focusedPane[tabs.activeTabId] ?? ''),
)

/** 标签内仅一个窗格时隐藏「关闭窗格」 */
const solo = computed(() => tabs.activeTab?.pane.type === 'leaf')
</script>

<template>
  <!-- 文件页横幅：第 2 行地址行 + 第 3 行命令栏，都作用于当前标签页的聚焦窗格。
       动作全在 FileView 里（PaneChrome），这里只取用；chrome 可能为 undefined，
       事件回调里用可选链兜底（按钮存在 ⇔ chrome 存在，仅在卸载竞态下才会落空）。
       两行恒渲染（横幅在所有页面恒三行、每行 44px），chrome 未登记的瞬间只剩空骨架 -->
  <HeaderRow>
    <AddressBar v-if="chrome" :chrome="chrome" />
  </HeaderRow>
  <CommandBar
    v-if="chrome"
    :sel-count="chrome.state.selection.length"
    :solo="solo"
    :can-paste="chrome.canPaste"
    :sort-key="chrome.state.sortKey"
    :sort-asc="chrome.state.sortAsc"
    :view-mode="chrome.state.viewMode"
    @new-folder="chrome?.newFolder()"
    @upload-file="chrome?.uploadFile()"
    @upload-folder="chrome?.uploadFolder()"
    @cut="chrome?.cutSelection()"
    @copy="chrome?.copySelection()"
    @paste="chrome?.pasteFromClip()"
    @rename="chrome?.renameSelection()"
    @delete="chrome?.deleteSelection()"
    @sort="(key, asc) => chrome?.setSort(key, asc)"
    @view="(mode) => chrome?.setViewMode(mode)"
    @split="(dir) => chrome?.split(dir)"
    @select-all="chrome?.selectAll()"
    @refresh="chrome?.refresh()"
    @close="chrome?.closePane()"
  />
  <!-- chrome 未登记（无标签页 / 文件页未挂载）时的空命令行占位 -->
  <CommandRow v-else />
</template>
