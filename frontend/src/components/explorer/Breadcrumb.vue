<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { ChevronRight, HardDrive } from 'lucide-vue-next'
import { dragPayload, invalidInto, sameDir } from '../../utils/dnd'
import { useLabelsStore } from '../../stores/labels'
import { useSessionStore } from '../../stores/session'
import { basename } from '../../utils/path'

const props = defineProps<{ path: string }>()
const emit = defineEmits<{
  navigate: [path: string]
  /** 内部拖拽放到某段路径上（已校验合法） */
  dropTo: [e: DragEvent, path: string]
}>()

const labels = useLabelsStore()
const session = useSessionStore()

// ---------- 内部拖拽落点 ----------
const dropSeg = ref<string | null>(null)

function segAccept(path: string): boolean {
  const p = dragPayload()
  if (!p) return false
  return !sameDir(path, p.dir) && !invalidInto(path, p)
}

function onSegOver(e: DragEvent, seg: Segment) {
  if (!segAccept(seg.path)) return
  e.preventDefault()
  if (e.dataTransfer) e.dataTransfer.dropEffect = e.ctrlKey ? 'copy' : 'move'
  dropSeg.value = seg.path
}

function onSegDrop(e: DragEvent, seg: Segment) {
  const ok = segAccept(seg.path)
  dropSeg.value = null
  if (!ok) return
  e.preventDefault()
  e.stopPropagation()
  emit('dropTo', e, seg.path)
}

interface Segment {
  name: string
  path: string
}

const segments = computed<Segment[]>(() => {
  // 账号会话限定根文件夹：首段是根文件夹本身（名字 = 路径最后一段），整个可见范围从它开始
  const out: Segment[] = [session.scoped
    ? { name: basename(session.root), path: session.root }
    : { name: '根目录', path: '/' }]
  const base = session.scoped ? session.root : ''
  if (props.path === base || !props.path) return out
  const rest = props.path.startsWith(base) ? props.path.slice(base.length) : props.path
  const parts = rest.replace(/^\//, '').split('/').filter(Boolean)
  let acc = base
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

// ---------- 地址框编辑（点击空白处 / Ctrl+L 触发，回车跳转、Esc 取消） ----------
const editing = ref(false)
const editText = ref('')
const editEl = ref<HTMLInputElement | null>(null)

async function startEdit() {
  editText.value = props.path
  editing.value = true
  await nextTick()
  editEl.value?.focus()
  editEl.value?.select()
}

function commitEdit() {
  const target = editText.value.trim()
  editing.value = false
  if (target) emit('navigate', target)
}

function onEditKeydown(e: KeyboardEvent) {
  if (e.isComposing) return
  if (e.key === 'Enter') {
    e.preventDefault()
    commitEdit()
  } else if (e.key === 'Escape') {
    e.preventDefault()
    editing.value = false
  }
}

/** 点击地址框空白处（非面包屑段）进入编辑 */
function onBoxClick(e: MouseEvent) {
  if ((e.target as HTMLElement).closest('button')) return
  void startEdit()
}

defineExpose({ startEdit })
</script>

<template>
  <div class="flex h-full min-w-0 flex-1 items-center">
    <!-- 地址框：面包屑模式（crumb-bar 浅底圆角条，功能页的页头用的是同一个框；点击空白处转编辑） -->
    <div
      v-if="!editing"
      ref="scroller"
      class="crumb-bar no-scrollbar overflow-x-auto px-1"
      @click="onBoxClick"
    >
      <template v-for="(seg, i) in segments" :key="seg.path">
        <button
          class="group flex shrink-0 items-center gap-0.5 rounded-[0.5rem] px-1.5 py-0.5 text-[13px] transition-colors duration-150 hover:bg-base-content/5"
          :class="[
            i === segments.length - 1 ? 'font-medium' : 'text-dim',
            dropSeg === seg.path ? 'drop-target' : '',
          ]"
          :style="{ color: labels.colorOf(seg.path) ?? undefined }"
          @click="emit('navigate', seg.path)"
          @dragover="onSegOver($event, seg)"
          @dragleave="dropSeg === seg.path && (dropSeg = null)"
          @drop="onSegDrop($event, seg)"
        >
          <HardDrive v-if="i === 0" :size="13" class="opacity-60" />
          <span class="max-w-36 truncate">{{ seg.name }}</span>
        </button>
        <ChevronRight v-if="i < segments.length - 1" :size="13" class="shrink-0 text-faint" />
      </template>
    </div>
    <!-- 地址框：编辑模式（输入路径回车跳转） -->
    <input
      v-else
      ref="editEl"
      v-model="editText"
      class="input h-7 min-h-0 flex-1 rounded-[0.625rem] px-2.5 text-[13px]"
      spellcheck="false"
      @keydown="onEditKeydown"
      @blur="editing = false"
    />
  </div>
</template>
