<script setup lang="ts">
import { computed, ref } from 'vue'
import { X } from 'lucide-vue-next'

const props = defineProps<{
  /** 白名单 IP（地址或 CIDR）；编辑器只负责展示与收集，保存由父级即存 */
  ips: string[]
  /** 白名单域名 */
  hosts: string[]
  /**
   * 保存请求在途：「添加」与行尾删除 × 禁用，防重入。输入框刻意不禁——
   * 浏览器会夺走被禁用输入框的焦点，加完一条就没法接着打下一条。
   */
  disabled?: boolean
}>()

const emit = defineEmits<{
  /** 一次增删改出的两张新表；只在实际有变化时发出 */
  change: [value: { ips: string[]; hosts: string[] }]
}>()

/** 分隔符：逗号 / 分号 / 任意空白（含粘贴文本里的换行、制表）；回车在 keydown 里单独提交 */
const SEPARATOR = /[,;\s]/

/**
 * IP 还是域名：IPv4 / IPv6 地址、可带 /前缀长度（CIDR）→ IP；其余一律域名。
 * 判得粗是刻意的：999.1.1.1 这类形状像 IP 但非法的也归 IP，错误交给后端校验。
 */
function isIpEntry(s: string): boolean {
  const t = s.trim()
  const slash = t.indexOf('/')
  if (slash !== -1 && slash !== t.lastIndexOf('/')) return false
  const addr = slash === -1 ? t : t.slice(0, slash)
  if (/^(?:\d{1,3})(?:\.\d{1,3}){3}$/.test(addr)) return true
  return /^[0-9a-fA-F:]+$/.test(addr) && addr.includes(':')
}

/** 表行：先全部 IP、再全部域名（后端就是两张表），各自保持加入顺序 */
const rows = computed(() => [
  ...props.ips.map((value) => ({ type: 'ip' as const, value })),
  ...props.hosts.map((value) => ({ type: 'host' as const, value })),
])

const inputEl = ref<HTMLInputElement | null>(null)
/** 添加框的草稿（:value + 单个 @input 手动同步，避免与 v-model 的监听顺序耦合） */
const draft = ref('')

/** 有可添加的内容（剔除分隔符后非空）：控制清除 × 显隐与「添加」是否可点 */
const canAdd = computed(() => /[^\s,;]/.test(draft.value))

/**
 * 提交一批文本：按分隔符拆、去首尾空白、丢空条；按内容判型入对应的表，
 * 大小写不敏感去重、已在表里的不再加（保留已有写法）。没有实际新增就不发 change。
 */
function commit(text: string) {
  const parts = text
    .split(SEPARATOR)
    .map((s) => s.trim())
    .filter(Boolean)
  if (!parts.length) return
  const nextIps = [...props.ips]
  const nextHosts = [...props.hosts]
  for (const part of parts) {
    const target = isIpEntry(part) ? nextIps : nextHosts
    const key = part.toLowerCase()
    if (target.some((s) => s.toLowerCase() === key)) continue
    target.push(part)
  }
  if (nextIps.length !== props.ips.length || nextHosts.length !== props.hosts.length)
    emit('change', { ips: nextIps, hosts: nextHosts })
}

/** 提交后清空添加框（DOM 与草稿一起清） */
function clearBox() {
  draft.value = ''
  if (inputEl.value) inputEl.value.value = ''
}

/** 输入中出现分隔符（键入的逗号 / 空白）即整批提交并清空添加框 */
function onInput(e: Event) {
  const el = e.target as HTMLInputElement
  // 输入法组合期间只同步草稿（驱动清除 × 与「添加」态），不拆分提交
  draft.value = el.value
  if ((e as InputEvent).isComposing) return
  if (!SEPARATOR.test(el.value)) return
  commit(el.value)
  clearBox()
}

function onKeydown(e: KeyboardEvent) {
  // 输入法组合中的回车是确认候选，不提交
  if (e.isComposing || e.keyCode === 229) return
  if (e.key === 'Enter') {
    e.preventDefault()
    commit(draft.value)
    clearBox()
  }
}

/**
 * 粘贴含分隔符的文本（多行 / 逗号分隔）整批提交。
 * 单行输入框会被浏览器剥掉换行，多行粘贴只能在这里拦住处理；
 * 不含分隔符的粘贴走默认插入，照常等回车 / 分隔符提交。
 */
function onPaste(e: ClipboardEvent) {
  const text = e.clipboardData?.getData('text') ?? ''
  if (!text || !SEPARATOR.test(text)) return
  e.preventDefault()
  commit(draft.value + text)
  clearBox()
}

/** 「添加」按钮：提交当前草稿（无可添加内容时按钮本身是禁用的） */
function commitDraft() {
  if (!canAdd.value) return
  commit(draft.value)
  clearBox()
}

/** 清除草稿；mousedown.prevent 让焦点一直留在添加框里 */
function clearDraft() {
  clearBox()
  inputEl.value?.focus()
}

/**
 * 切一行类型：从当前的表移到另一张表（保持其余顺序、追加到目标表末尾）。
 * 兜底纠正自动判型——用 IP 地址访问时 Host 就是那个 IP，得放进域名表；
 * 目标表里已有同一条（大小写不敏感）就不动、不发。
 */
function switchRow(row: { type: 'ip' | 'host'; value: string }) {
  const target = row.type === 'ip' ? props.hosts : props.ips
  const key = row.value.toLowerCase()
  if (target.some((s) => s.toLowerCase() === key)) return
  const source = row.type === 'ip' ? props.ips : props.hosts
  const rest = source.filter((s) => s !== row.value)
  emit('change', {
    ips: row.type === 'ip' ? rest : [...props.ips, row.value],
    hosts: row.type === 'ip' ? [...props.hosts, row.value] : rest,
  })
}

/** 删一行：按类型从对应的表里移除该条 */
function removeRow(row: { type: 'ip' | 'host'; value: string }) {
  const pick = row.type === 'ip' ? props.ips : props.hosts
  const rest = pick.filter((s) => s !== row.value)
  if (rest.length === pick.length) return
  emit('change', {
    ips: row.type === 'ip' ? rest : props.ips,
    hosts: row.type === 'host' ? rest : props.hosts,
  })
}
</script>

<template>
  <div data-whitelist class="w-full">
    <!--
      外框直接挂 daisyUI 的 .input（内部 input 的重置、:focus-within 的聚焦样式都在里面），
      固定 h-7，与同卡「访问密码」框同高同观感；右端「添加」段用负外边距贴住 .input 的右内缩、
      border-l 分隔、随框同高，overflow-hidden 把直角裁进外框圆角，与框连成一体。
    -->
    <div class="input input-sm flex h-7 min-h-0 w-full items-stretch overflow-hidden rounded-[0.625rem]">
      <input
        ref="inputEl"
        :value="draft"
        type="text"
        class="min-w-0 flex-1 border-0 bg-transparent p-0 font-mono text-xs outline-none"
        autocomplete="off"
        spellcheck="false"
        data-whitelist-input
        @input="onInput"
        @keydown="onKeydown"
        @paste="onPaste"
      />
      <!-- 清除 ×：只有草稿可提交时出现；点了清空并保持焦点 -->
      <button
        v-if="canAdd"
        type="button"
        class="flex w-6 shrink-0 items-center justify-center text-faint transition-colors duration-150 enabled:hover:text-base-content"
        :disabled="disabled"
        title="清除"
        data-whitelist-clear
        @mousedown.prevent
        @click="clearDraft"
      >
        <X :size="13" />
      </button>
      <button
        type="button"
        class="-mr-3 shrink-0 border-l border-base-content/10 bg-base-content/3 py-1 pr-3 pl-2.5 text-xs text-dim transition-colors duration-150 enabled:cursor-pointer enabled:hover:bg-base-content/8 enabled:hover:text-base-content"
        :disabled="!canAdd || disabled"
        data-whitelist-add
        @mousedown.prevent
        @click="commitDraft"
      >
        添加
      </button>
    </div>
    <!-- 一行一条，没有表头；行与行之间一条细分隔线（divide-y：首行之上、末行之下都没有）；空表不渲染 -->
    <div
      v-if="rows.length"
      class="mt-1.5 divide-y divide-base-content/10 overflow-hidden rounded-[0.625rem] border border-base-content/10"
    >
      <div
        v-for="row in rows"
        :key="`${row.type}-${row.value}`"
        class="flex h-7 items-center gap-2 px-2.5 transition-colors duration-150 hover:bg-base-content/5"
        data-whitelist-row
        :data-type="row.type"
        :data-value="row.value"
      >
        <!-- 行首类型小字：点它在 IP ⇄ 域名之间切换（纠正自动判型），观感与普通小字一致 -->
        <button
          type="button"
          class="w-9 shrink-0 cursor-pointer text-left text-faint transition-colors duration-150 enabled:hover:text-base-content"
          :disabled="disabled"
          title="切换类型"
          data-whitelist-type
          @click="switchRow(row)"
        >
          {{ row.type === 'ip' ? 'IP' : '域名' }}
        </button>
        <span class="min-w-0 flex-1 truncate font-mono text-xs" :title="row.value">{{ row.value }}</span>
        <button
          type="button"
          class="flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-faint transition-colors duration-150 enabled:hover:bg-base-content/10 enabled:hover:text-error"
          :disabled="disabled"
          title="删除"
          data-whitelist-remove
          @click="removeRow(row)"
        >
          <X :size="12" />
        </button>
      </div>
    </div>
  </div>
</template>
