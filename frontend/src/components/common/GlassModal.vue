<script setup lang="ts">
import { X } from 'lucide-vue-next'
import { onBeforeUnmount, onMounted } from 'vue'

const props = defineProps<{
  open: boolean
  title?: string
  wide?: boolean
}>()

const emit = defineEmits<{ close: [] }>()

function onKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape' && props.open) emit('close')
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
</script>

<template>
  <Teleport to="body">
    <Transition name="modal">
      <div
        v-if="open"
        class="fixed inset-0 z-[70] flex items-center justify-center bg-black/25 p-4 backdrop-blur-[2px] md:p-8"
        @click.self="emit('close')"
      >
        <div
          class="cirrus-glass-strong flex max-h-full w-full flex-col rounded-2xl"
          :class="wide ? 'max-w-3xl' : 'max-w-lg'"
        >
          <div class="flex items-center justify-between gap-2 px-5 pt-4">
            <h2 class="min-w-0 truncate text-[15px] font-semibold">{{ title }}</h2>
            <button class="icon-btn" title="关闭" @click="emit('close')">
              <X :size="16" />
            </button>
          </div>
          <div class="flex-1 overflow-auto px-5 py-4">
            <slot />
          </div>
          <div v-if="$slots.footer" class="flex justify-end gap-2 px-5 pb-4">
            <slot name="footer" />
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>
