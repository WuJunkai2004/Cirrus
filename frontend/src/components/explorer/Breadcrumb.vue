<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { ChevronRight, HardDrive } from 'lucide-vue-next'

const props = defineProps<{ path: string }>()
const emit = defineEmits<{ navigate: [path: string] }>()

interface Segment {
  name: string
  path: string
}

const segments = computed<Segment[]>(() => {
  const out: Segment[] = [{ name: '根目录', path: '/' }]
  if (props.path === '/' || !props.path) return out
  const parts = props.path.replace(/^\//, '').split('/').filter(Boolean)
  let acc = ''
  for (const p of parts) {
    acc += `/${p}`
    out.push({ name: p, path: acc })
  }
  return out
})

const scroller = ref<HTMLElement | null>(null)
watch(
  () => props.path,
  async () => {
    await nextTick()
    if (scroller.value) scroller.value.scrollLeft = scroller.value.scrollWidth
  },
  { immediate: true },
)
</script>

<template>
  <div class="flex h-full min-w-0 flex-1 items-center">
    <div ref="scroller" class="no-scrollbar flex min-w-0 flex-1 items-center overflow-x-auto">
      <template v-for="(seg, i) in segments" :key="seg.path">
        <button
          class="group flex shrink-0 items-center gap-0.5 rounded-[0.5rem] px-1.5 py-0.5 text-[13px] transition-colors duration-150 hover:bg-base-content/3"
          :class="i === segments.length - 1 ? 'font-medium' : 'text-dim'"
          @click="emit('navigate', seg.path)"
        >
          <HardDrive v-if="i === 0" :size="13" class="opacity-60" />
          <span class="max-w-36 truncate">{{ seg.name }}</span>
        </button>
        <ChevronRight v-if="i < segments.length - 1" :size="13" class="shrink-0 text-faint" />
      </template>
    </div>
  </div>
</template>
