<script setup lang="ts">
import { ref } from 'vue'
import { useIntersectionObserver } from '@vueuse/core'
import { Image } from 'lucide-vue-next'
import { thumbUrl } from '../../api/media'

const props = defineProps<{
  path: string
  alt?: string
}>()

const el = ref<HTMLImageElement | null>(null)
const src = ref('')
const failed = ref(false)

// IntersectionObserver 懒加载：进入视口前 300px 才请求 /api/thumb
const { stop } = useIntersectionObserver(
  el,
  (entries) => {
    if (entries.some((e) => e.isIntersecting)) {
      src.value = thumbUrl(props.path)
      stop()
    }
  },
  { rootMargin: '300px' },
)
</script>

<template>
  <img
    v-if="!failed"
    ref="el"
    :src="src"
    :alt="alt ?? ''"
    loading="lazy"
    draggable="false"
    class="h-full w-full object-cover transition-opacity duration-300"
    :class="src ? 'opacity-100' : 'opacity-0'"
    @error="failed = true"
  />
  <div v-else class="flex h-full w-full items-center justify-center">
    <Image :size="26" class="opacity-40" :stroke-width="1.5" />
  </div>
</template>
