<script setup lang="ts">
import { markRaw, nextTick, reactive, ref, watch, onMounted, onBeforeUnmount } from 'vue'
import { useContextMenuStore } from '../../stores/context'
import type { MenuItem, MenuSwatch } from '../../utils/menu'
import MenuList from './MenuList.vue'

const ctx = useContextMenuStore()
const panel = ref<HTMLElement | null>(null)
const pos = reactive({ x: 0, y: 0 })

/** 打开的子菜单链：索引即层级，每层是独立定位的浮层（anchor 经 markRaw 存触发行元素） */
const subs = reactive<Array<{ items: MenuItem[]; x: number; y: number; anchor?: HTMLElement }>>([])
const subEls = ref<Array<HTMLElement | null>>([])

watch(
  () => ctx.open,
  async (open) => {
    if (open) {
      pos.x = ctx.x
      pos.y = ctx.y
      closeSubsFrom(0)
      await nextTick()
      clamp()
    }
  },
)

function clamp() {
  const el = panel.value
  if (!el) return
  // 用 offsetWidth/Height：进场过渡的 scale 会让 getBoundingClientRect 缩小，量出不带变换的布局尺寸才准
  pos.x = Math.max(8, Math.min(pos.x, window.innerWidth - el.offsetWidth - 8))
  pos.y = Math.max(8, Math.min(pos.y, window.innerHeight - el.offsetHeight - 8))
}

// ---------- 子菜单 ----------
function setSubEl(d: number, el: unknown) {
  subEls.value[d] = el as HTMLElement | null
}

/** 关闭第 depth 层及更深的子菜单 */
function closeSubsFrom(depth: number) {
  for (const s of subs.splice(depth)) s.anchor?.classList.remove('menu-open')
}

/** 行悬停/点击：有子菜单则在行侧展开，没有则收起更深的层 */
function onHover(item: MenuItem, depth: number, rowEl: HTMLElement) {
  if (item.children?.length) void openSub(item, depth, rowEl)
  else if (subs.length > depth) closeSubsFrom(depth)
}

/** 父面板的左右边缘：用自己写入的布局值 + offsetWidth，不受根面板进场过渡 scale 的影响 */
function parentEdges(depth: number): { left: number; right: number } {
  if (depth === 0) return { left: pos.x, right: pos.x + (panel.value?.offsetWidth ?? 0) }
  const left = subs[depth - 1]?.x ?? 0
  return { left, right: left + (subEls.value[depth - 1]?.offsetWidth ?? 0) }
}

/** 在父面板右侧展开子菜单（与父面板留 SUB_GAP 间隙）；右缘空间不足翻到左侧，上下不出屏 */
async function openSub(item: MenuItem, depth: number, rowEl: HTMLElement) {
  const cur = subs[depth]
  if (cur && cur.anchor === rowEl) return
  const seq = ++subSeq
  closeSubsFrom(depth)
  const r = rowEl.getBoundingClientRect()
  subs.push({ items: item.children ?? [], anchor: markRaw(rowEl), x: r.right + SUB_GAP, y: r.top - 6 })
  rowEl.classList.add('menu-open')
  await nextTick()
  if (seq !== subSeq) return
  const el = subEls.value[depth]
  const st = subs[depth]
  if (!el || !st) return
  const parent = parentEdges(depth)
  const room = window.innerWidth - 8
  let x = parent.right + SUB_GAP
  if (x + el.offsetWidth > room) x = parent.left - el.offsetWidth - SUB_GAP
  if (x < 8) x = Math.max(8, Math.min(room - el.offsetWidth, parent.right + SUB_GAP))
  st.x = x
  st.y = Math.max(8, Math.min(r.top - 6, window.innerHeight - el.offsetHeight - 8))
}

const SUB_GAP = 4

let subSeq = 0

function run(item: MenuItem) {
  ctx.hide()
  item.action?.()
}

function runSwatch(item: MenuItem, sw: MenuSwatch) {
  ctx.hide()
  item.onSwatch?.(sw.value)
}

function onPointerDown(e: PointerEvent) {
  if (!ctx.open) return
  if (!e.target || !(e.target instanceof Node)) return
  if (panel.value && panel.value.contains(e.target)) return
  if (subEls.value.some((el) => el?.contains(e.target as Node))) return
  ctx.hide()
}
function onKeydown(e: KeyboardEvent) {
  if (!ctx.open) return
  // Esc 先关最上层子菜单，全部关完才收起整个菜单
  if (e.key === 'Escape') {
    if (subs.length) closeSubsFrom(subs.length - 1)
    else ctx.hide()
  }
}
function onHide() {
  if (ctx.open) ctx.hide()
}

onMounted(() => {
  window.addEventListener('pointerdown', onPointerDown, true)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('resize', onHide)
  window.addEventListener('blur', onHide)
  window.addEventListener('scroll', onHide, true)
})
onBeforeUnmount(() => {
  window.removeEventListener('pointerdown', onPointerDown, true)
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('resize', onHide)
  window.removeEventListener('blur', onHide)
  window.removeEventListener('scroll', onHide, true)
})
</script>

<template>
  <Teleport to="body">
    <Transition name="menu">
      <div
        v-if="ctx.open"
        ref="panel"
        data-menu-panel
        class="cirrus-glass-strong fixed z-[80] min-w-44 rounded-xl p-1.5"
        :style="{ left: `${pos.x}px`, top: `${pos.y}px` }"
      >
        <MenuList :items="ctx.items" :depth="0" @hover="onHover" @run="run" @swatch="runSwatch" />
      </div>
    </Transition>
    <!-- 子菜单浮层（fixed 独立定位，与父面板间留 4px 走线间隙） -->
    <template v-if="ctx.open">
      <div
        v-for="(s, d) in subs"
        :key="d"
        :ref="(el) => setSubEl(d, el)"
        data-menu-panel
        class="cirrus-glass-strong fixed z-[81] min-w-36 rounded-xl p-1.5"
        :style="{ left: `${s.x}px`, top: `${s.y}px` }"
      >
        <MenuList :items="s.items" :depth="d + 1" @hover="onHover" @run="run" @swatch="runSwatch" />
      </div>
    </template>
  </Teleport>
</template>
