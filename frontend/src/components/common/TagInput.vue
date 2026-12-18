<script setup lang="ts">
import { ref } from 'vue'
import { X } from 'lucide-vue-next'

const props = defineProps<{
  /** 标签列表（v-model；每次更新发新数组，不原地改） */
  modelValue: string[]
}>()

const emit = defineEmits<{
  'update:modelValue': [value: string[]]
}>()

/** 添加框的草稿文本（:value + 单个 @input 手动同步，避免与 v-model 的监听顺序耦合） */
const draft = ref('')
const inputEl = ref<HTMLInputElement | null>(null)

/** 分隔符：逗号 / 分号 / 任意空白（含粘贴文本里的换行、制表）；回车在 keydown 里单独提交 */
const SEPARATOR = /[,;\s]/

/** 提交一批文本：按分隔符拆、去首尾空白、丢空条、大小写不敏感去重（保留首个写法） */
function commit(text: string) {
  const parts = text.split(SEPARATOR).map((s) => s.trim()).filter(Boolean)
  if (!parts.length) return
  const seen = new Set(props.modelValue.map((s) => s.toLowerCase()))
  const added: string[] = []
  for (const part of parts) {
    const key = part.toLowerCase()
    if (seen.has(key)) continue
    seen.add(key)
    added.push(part)
  }
  if (added.length) emit('update:modelValue', [...props.modelValue, ...added])
}

/** 输入中出现分隔符（含键入的逗号 / 空白）即整批提交并清空添加框 */
function onInput(e: Event) {
  // 输入法组合期间不拆分，等合成结束的下一次 input
  if ((e as InputEvent).isComposing) return
  const el = e.target as HTMLInputElement
  draft.value = el.value
  if (!SEPARATOR.test(el.value)) return
  commit(el.value)
  el.value = ''
  draft.value = ''
}

/**
 * 粘贴含分隔符的文本（多行 / 逗号分隔）整批提交。
 * 单行输入框会被浏览器剥掉换行，多行粘贴只能在这里拦住处理；
 * 不含分隔符的粘贴走默认插入，照常等回车 / 空白提交。
 */
function onPaste(e: ClipboardEvent) {
  const text = e.clipboardData?.getData('text') ?? ''
  if (!text || !SEPARATOR.test(text)) return
  e.preventDefault()
  commit(draft.value + text)
  draft.value = ''
  const el = e.target as HTMLInputElement
  el.value = ''
}

function onKeydown(e: KeyboardEvent) {
  // 输入法组合期间的回车是确认候选，不提交
  if (e.isComposing || e.keyCode === 229) return
  if (e.key === 'Enter') {
    e.preventDefault()
    commit(draft.value)
    draft.value = ''
  } else if (e.key === 'Backspace' && !draft.value && props.modelValue.length) {
    e.preventDefault()
    emit('update:modelValue', props.modelValue.slice(0, -1))
  }
}

/** 失焦时提交残留文字（只剩空白就清空） */
function onBlur() {
  if (draft.value.trim()) commit(draft.value)
  draft.value = ''
}

function removeAt(index: number) {
  emit('update:modelValue', props.modelValue.filter((_, i) => i !== index))
}

/** 点外框任意位置把焦点给添加框（× 按钮的点击除外） */
function onRootClick(e: MouseEvent) {
  if ((e.target as HTMLElement | null)?.closest?.('[data-tag-remove]')) return
  inputEl.value?.focus()
}
</script>

<template>
  <!--
    外框直接挂 daisyUI 的 .input：它本来就支持当容器（内部 input 的重置、占位色、
    :focus-within 的聚焦样式都在里面），与普通输入框永远一致。h-auto 让它随胶囊换行变高，
    min-h-7 保证只有一行时与同卡的密码框（input input-sm h-7）同高。
  -->
  <div
    class="input input-sm flex h-auto min-h-7 w-full cursor-text flex-wrap items-center gap-1 rounded-[0.625rem]"
    @click="onRootClick"
  >
    <span
      v-for="(tag, i) in modelValue"
      :key="`${i}-${tag}`"
      class="flex max-w-full items-center gap-0.5 rounded-full bg-base-content/8 py-0.5 pr-1 pl-2 font-mono text-xs leading-4"
      :data-tag="tag"
    >
      <span class="min-w-0 truncate">{{ tag }}</span>
      <button
        type="button"
        class="flex h-4 w-4 shrink-0 items-center justify-center rounded-full text-faint transition-colors duration-150 hover:bg-base-content/10 hover:text-error"
        title="删除"
        data-tag-remove
        @click="removeAt(i)"
      >
        <X :size="12" />
      </button>
    </span>
    <input
      ref="inputEl"
      :value="draft"
      type="text"
      class="tag-add min-w-32 flex-1 border-0 bg-transparent p-0 font-mono text-xs leading-5 outline-none"
      autocomplete="off"
      spellcheck="false"
      placeholder="添加"
      data-tag-add
      @input="onInput"
      @keydown="onKeydown"
      @paste="onPaste"
      @blur="onBlur"
    />
  </div>
</template>

<style scoped>
/* 占位文字与 text-faint 同档，不用浏览器默认灰 */
.tag-add::placeholder {
  color: color-mix(in srgb, var(--color-base-content) 40%, transparent);
}
</style>
