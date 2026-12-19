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

/** 点外框任意位置把焦点给添加框（× 按钮与「添加」段的点击除外） */
function onRootClick(e: MouseEvent) {
  if ((e.target as HTMLElement | null)?.closest?.('[data-tag-remove],[data-tag-commit]')) return
  inputEl.value?.focus()
}

/**
 * 右端的「添加」段：有草稿就提交，没有草稿把焦点给添加框。
 * 按下不抢焦点（模板里的 mousedown.prevent），提交后焦点仍留在添加框。
 */
function commitDraft() {
  if (draft.value.trim()) {
    commit(draft.value)
    draft.value = ''
  } else {
    inputEl.value?.focus()
  }
}
</script>

<template>
  <!--
    外框直接挂 daisyUI 的 .input：它本来就支持当容器（内部 input 的重置、:focus-within 的聚焦
    样式都在里面），与普通输入框永远一致；聚焦环画在整框（含右端「添加」段）外面。h-auto 让它
    随胶囊换行变高，min-h-7 保证只有一行时与同卡的密码框（input input-sm h-7）同高。
    items-stretch 让「添加」段随整框拉伸；overflow-hidden 把它的直角裁进外框圆角，与框连成一体。
  -->
  <div
    class="input input-sm flex h-auto min-h-7 w-full cursor-text items-stretch overflow-hidden rounded-[0.625rem]"
    @click="onRootClick"
  >
    <!--
      .input 自带 padding-inline .75rem：左内缩由它出，wrapper 不再补；右端靠按钮的负外边距
      顶掉 padding，让「添加」段贴住右边缘（连成一体，分隔线与右圆角都在同一外轮廓里）。
      注意添加框必须有 h-auto：.input 的后代规则给内部 input 设了 height:100%，多行时与
      外框的 auto 高度互相依赖，浏览器收敛出的框高小于真实内容，第二行胶囊会被裁掉。
    -->
    <div class="flex min-w-0 flex-1 flex-wrap items-center gap-1 py-0.5 pr-2">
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
        class="tag-add h-auto min-w-32 flex-1 border-0 bg-transparent p-0 font-mono text-xs leading-5 outline-none"
        autocomplete="off"
        spellcheck="false"
        data-tag-add
        @input="onInput"
        @keydown="onKeydown"
        @paste="onPaste"
        @blur="onBlur"
      />
    </div>
    <!-- 与框一体的「添加」段；mousedown.prevent 不抢添加框的焦点 -->
    <button
      type="button"
      class="-mr-3 shrink-0 cursor-pointer border-l border-base-content/10 bg-base-content/3 py-1 pr-3 pl-2.5 text-xs text-dim transition-colors duration-150 hover:bg-base-content/8 hover:text-base-content"
      data-tag-commit
      @mousedown.prevent
      @click="commitDraft"
    >
      添加
    </button>
  </div>
</template>
