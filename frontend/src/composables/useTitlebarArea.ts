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

function refreshRect() {
  const wco = getWco()
  if (!wco) return
  const r = wco.getTitlebarAreaRect()
  if (r) {
    rect.value = { x: r.x, y: r.y, width: r.width, height: r.height }
    wcoSupported.value = true
  }
}

function refreshStandalone() {
  standalone.value =
    window.matchMedia('(display-mode: standalone)').matches ||
    window.matchMedia('(display-mode: window-controls-overlay)').matches
}

let inited = false

function ensureInit() {
  if (inited) return
  inited = true
  refreshStandalone()
  window.matchMedia('(display-mode: standalone)').addEventListener('change', refreshStandalone)
  window.matchMedia('(display-mode: window-controls-overlay)').addEventListener('change', refreshStandalone)
}

export interface TitlebarArea {
  rect: Ref<{ x: number; y: number; width: number; height: number } | null>
  wcoSupported: Ref<boolean>
  standalone: Ref<boolean>
  /** standalone 但 WCO 不可用时，为原生窗口按钮预留的右侧宽度 */
  reserveRight: Ref<number>
}

/**
 * 标题栏几何：
 * - PWA window-controls-overlay 生效时跟随 geometrychange 实时更新；
 * - 浏览器直开（非 standalone）不预留；
 * - standalone 但 WCO 不可用时右侧预留 padding。
 */
export function useTitlebarArea(): TitlebarArea {
  ensureInit()
  const wco = getWco()
  if (wco) {
    refreshRect()
    wco.addEventListener('geometrychange', refreshRect)
    onScopeDispose(() => wco.removeEventListener('geometrychange', refreshRect))
  }
  const reserveRight = ref(standalone.value && !wcoSupported.value ? 150 : 0)
  return { rect, wcoSupported, standalone, reserveRight }
}
