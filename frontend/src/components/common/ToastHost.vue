<script setup lang="ts">
import { CircleAlert, CircleCheck, Info, TriangleAlert } from 'lucide-vue-next'
import { useToastStore, type ToastKind } from '../../stores/toast'

const toast = useToastStore()

const icons: Record<ToastKind, unknown> = {
  info: Info,
  success: CircleCheck,
  warning: TriangleAlert,
  error: CircleAlert,
}
const colors: Record<ToastKind, string> = {
  info: 'text-info',
  success: 'text-success',
  warning: 'text-warning',
  error: 'text-error',
}
</script>

<template>
  <div class="pointer-events-none fixed right-3 top-[52px] z-[90] flex w-80 flex-col gap-2">
    <TransitionGroup name="toast">
      <div
        v-for="item in toast.items"
        :key="item.id"
        class="cirrus-glass-strong pointer-events-auto flex cursor-pointer items-start gap-2.5 rounded-xl px-3.5 py-2.5 text-sm"
        @click="toast.dismiss(item.id)"
      >
        <component :is="icons[item.kind]" :size="17" class="mt-px shrink-0" :class="colors[item.kind]" />
        <span class="min-w-0 break-words leading-snug">{{ item.message }}</span>
      </div>
    </TransitionGroup>
  </div>
</template>
