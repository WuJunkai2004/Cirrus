<script setup lang="ts">
import { X } from 'lucide-vue-next'
import { computed, onBeforeUnmount, onMounted, watch } from 'vue'
import { isTopModal, pushModal } from './modalStack'

// closable 必须给默认值：Boolean prop 缺省时 Vue 直接 cast 成 false，`?? true` 兜不住
const props = withDefaults(
  defineProps<{
    open: boolean
    title?: string
    wide?: boolean
    /** 可否经 X / Esc / 点背景关闭（缺省可）；「操作进度」的不可取消操作用它锁住 */
    closable?: boolean
  }>(),
  { closable: true }
)

const emit = defineEmits<{ close: [] }>()

const closable = computed(() => props.closable)

// 打开期间的栈身份（每次打开建一个新 symbol，只比身份）：入栈 / 出栈跟随 open 翻转（open 已关即出栈，不等淡出动画）
let entry: symbol | null = null
let removeFromStack: (() => void) | null = null

function onKeydown(e: KeyboardEvent) {
  // 每个打开的弹窗都在 window 上监听 keydown，同一次 Esc 全都会收到；
  // 只有栈顶那层响应，下层不动作（多层叠放时 Esc 逐层关闭）
  if (e.key === 'Escape' && props.open && closable.value && entry && isTopModal(entry)) emit('close')
}

function onBackdrop() {
  if (closable.value) emit('close')
}

watch(
  () => props.open,
  (open) => {
    if (open && !removeFromStack) {
      entry = Symbol('GlassModal')
      removeFromStack = pushModal(entry)
    } else if (!open && removeFromStack) {
      removeFromStack()
      removeFromStack = null
      entry = null
    }
  },
  { immediate: true }
)

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  removeFromStack?.()
})
</script>

<template>
  <Teleport to="body">
    <Transition name="modal">
      <div
        v-if="open"
        class="fixed inset-0 z-[70] flex items-center justify-center bg-black/25 p-4 backdrop-blur-[2px] md:p-8"
        @click.self="onBackdrop"
      >
        <div
          class="cirrus-glass-strong flex max-h-full w-full flex-col rounded-2xl"
          :class="wide ? 'max-w-3xl' : 'max-w-lg'"
        >
          <div class="flex items-center justify-between gap-2 px-5 pt-4">
            <h2 class="min-w-0 truncate text-[15px] font-semibold">{{ title }}</h2>
            <button v-if="closable" class="icon-btn" title="关闭" @click="emit('close')">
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
