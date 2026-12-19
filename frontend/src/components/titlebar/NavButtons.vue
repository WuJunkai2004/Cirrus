<script setup lang="ts">
import { ArrowLeft, ArrowRight, ArrowUp, RefreshCw } from 'lucide-vue-next'

/**
 * 横幅第 2 行最左的四个导航按钮：后退 / 前进 / 上级 / 刷新。所有页面同一组、同一位置
 * （文件页由 AddressBar 放进 HeaderRow 的导航列，功能页由 App.vue 放）。
 * 只上报意图；能不能用、按了做什么由使用方决定——文件页问聚焦窗格，功能页问标签页的页面轨迹。
 * 上级在功能页 / 根目录不可用，按用户要求保留按钮、置灰。
 */
defineProps<{
  canBack: boolean
  canForward: boolean
  canUp: boolean
}>()

const emit = defineEmits<{ back: []; forward: []; up: []; refresh: [] }>()
</script>

<template>
  <button class="icon-btn" title="后退" :disabled="!canBack" @click="emit('back')">
    <ArrowLeft :size="16" />
  </button>
  <button class="icon-btn" title="前进" :disabled="!canForward" @click="emit('forward')">
    <ArrowRight :size="16" />
  </button>
  <button class="icon-btn shrink-0" title="上级目录" :disabled="!canUp" @click="emit('up')">
    <ArrowUp :size="16" />
  </button>
  <button class="icon-btn shrink-0" title="刷新" @click="emit('refresh')">
    <RefreshCw :size="15" />
  </button>
</template>
