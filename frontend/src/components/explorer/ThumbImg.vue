<script setup lang="ts">
import { computed, ref } from 'vue'
import { Image } from 'lucide-vue-next'
import { thumbUrl } from '../../api/media'

/**
 * 缩略图：经后端代理（磁盘缓存 + 稳定 URL + 7 天浏览器强缓存）。
 * URL 含版本参数（大小+修改时间），文件变了 URL 自动轮换，浏览器重新拉取。
 * 加载失败（网络问题等）回退占位图标。
 */
const props = defineProps<{
  path: string
  /** 版本串（size-modified），文件变更时使 URL 轮换 */
  version?: string
  alt?: string
}>()

const src = computed(() => thumbUrl(props.path, props.version))
const failed = ref(false)
</script>

<template>
  <img
    v-if="!failed"
    :src="src"
    :alt="alt ?? ''"
    loading="lazy"
    decoding="async"
    draggable="false"
    class="h-full w-full object-cover"
    @error="failed = true"
  />
  <div v-else class="flex h-full w-full items-center justify-center">
    <Image :size="26" class="opacity-40" :stroke-width="1.5" />
  </div>
</template>
