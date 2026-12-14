import { onScopeDispose, ref, type Ref } from 'vue'

interface WindowControlsOverlayLike {
  visible: boolean
  getTitlebarAreaRect(): DOMRect | null
  addEventListener(type: 'geometrychange', listener: () => void): void
  removeEventListener(type: 'geometrychange', listener: () => void): void
}

function getWco(): WindowControlsOverlayLike | null {
  if (!('windowControlsOverlay' in navigator)) return null
  return (navigator as Navigator & { windowControlsOverlay: WindowControlsOverlayLike })
    .windowControlsOverlay
}

/** 模块级单例：标题栏可用区域几何信息 */
const rect = ref<{ x: number; y: number; width: number; height: number } | null>(null)
const wcoSupported = ref(false)
const standalone = ref(false)
/** 标签条右侧需为原生窗口控制按钮预留的宽度 */
const controlsInset = ref(0)

function refreshRect() {
  const wco = getWco()
  // 普通标签页里 getTitlebarAreaRect() 返回全零矩形而非 null，
  // 必须以 visible 为准，否则会把整窗宽度误当成窗口按钮预留区。
  const r = wco?.visible ? wco.getTitlebarAreaRect() : null
  if (r) {
    rect.value = { x: r.x, y: r.y, width: r.width, height: r.height }
    wcoSupported.value = true
  } else {
    rect.value = null
    wcoSupported.value = false
  }
  refreshInset()
}

/** 预留宽度 = 窗口内宽 − 标题栏可用区右边界；WCO 不可用时沿用固定预留 */
function refreshInset() {
  const raw =
    wcoSupported.value && rect.value
      ? Math.max(0, Math.round(window.innerWidth - rect.value.x - rect.value.width))
      : standalone.value && !wcoSupported.value
        ? 150
        : 0
  // 兜底上限：无论浏览器报什么几何，都不能把标签条挤没
  controlsInset.value = Math.min(raw, Math.floor(window.innerWidth * 0.4))
}

function refreshStandalone() {
  standalone.value =
    window.matchMedia('(display-mode: standalone)').matches ||
    window.matchMedia('(display-mode: window-controls-overlay)').matches
  refreshInset()
}

let inited = false

function ensureInit() {
  if (inited) return
  inited = true
  refreshStandalone()
  window.addEventListener('resize', refreshInset)
  window.matchMedia('(display-mode: standalone)').addEventListener('change', refreshStandalone)
  window.matchMedia('(display-mode: window-controls-overlay)').addEventListener('change', refreshStandalone)
}

export interface TitlebarArea {
  rect: Ref<{ x: number; y: number; width: number; height: number } | null>
  wcoSupported: Ref<boolean>
  standalone: Ref<boolean>
  /** 标签条右侧需为原生窗口控制按钮预留的宽度（随 geometrychange / 窗口 resize 更新） */
  controlsInset: Ref<number>
}

/**
 * 标题栏几何：
 * - PWA window-controls-overlay 生效时跟随 geometrychange 实时更新；
 * - 浏览器直开（非 standalone）不预留；
 * - standalone 但 WCO 不可用时右侧固定预留 150px。
 */
export function useTitlebarArea(): TitlebarArea {
  ensureInit()
  const wco = getWco()
  if (wco) {
    refreshRect()
    wco.addEventListener('geometrychange', refreshRect)
    onScopeDispose(() => wco.removeEventListener('geometrychange', refreshRect))
  }
  return { rect, wcoSupported, standalone, controlsInset }
}
