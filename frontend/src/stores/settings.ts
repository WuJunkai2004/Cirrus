import { defineStore } from 'pinia'

export type ThemeMode = 'auto' | 'light' | 'dark'

const LS = {
  theme: 'cirrus.theme',
  blur: 'cirrus.blur',
  transparency: 'cirrus.transparency',
  bg: 'cirrus.bg',
  notify: 'cirrus.notify',
}

/** 旧版侧栏开关的残留键（存 0 / 1），已废弃：init() 里清一次，失败忽略 */
const LS_SIDEBAR_LEGACY = 'cirrus.sidebar'
/** 侧栏宽度（px）：右缘拖拽调宽，松开时落盘 */
const LS_SIDEBAR_WIDTH = 'cirrus.sidebarWidth'

/** 侧栏宽度可调范围与默认值（读盘夹取与 SideBar 的拖拽把手共用） */
export const SIDEBAR_WIDTH = { min: 160, max: 400, default: 220 } as const

/** 夹到可调范围内并取整；非法值回默认值 */
export function clampSidebarWidth(v: number): number {
  if (!Number.isFinite(v)) return SIDEBAR_WIDTH.default
  return Math.min(SIDEBAR_WIDTH.max, Math.max(SIDEBAR_WIDTH.min, Math.round(v)))
}

function readLS(key: string): string | null {
  try {
    return window.localStorage.getItem(key)
  } catch {
    return null
  }
}

function writeLS(key: string, value: string | null): boolean {
  try {
    if (value === null) window.localStorage.removeItem(key)
    else window.localStorage.setItem(key, value)
    return true
  } catch {
    /* 配额超限（QuotaExceededError）或隐私模式 */
    return false
  }
}

function clampBlur(v: number): number {
  if (!Number.isFinite(v)) return 10
  return Math.min(39, Math.max(0, Math.round(v)))
}

function clampTransparency(v: number): number {
  if (!Number.isFinite(v)) return 20
  return Math.min(70, Math.max(0, Math.round(v)))
}

export const useSettingsStore = defineStore('settings', {
  state: () => ({
    mode: ((readLS(LS.theme) as ThemeMode | null) ?? 'auto') as ThemeMode,
    blur: clampBlur(Number(readLS(LS.blur) ?? '10')),
    transparency: clampTransparency(Number(readLS(LS.transparency) ?? '20')),
    /** localStorage 存 dataURL，null = 关闭 */
    background: readLS(LS.bg),
    systemDark: window.matchMedia('(prefers-color-scheme: dark)').matches,
    /** 侧栏宽度（px），拖拽把手调整 */
    sidebarWidth: clampSidebarWidth(Number(readLS(LS_SIDEBAR_WIDTH) ?? String(SIDEBAR_WIDTH.default))),
    /** 任务完成时发系统通知（权限授予后才实际发送），缺省开启 */
    transferNotify: readLS(LS.notify) !== '0',
  }),
  getters: {
    resolvedTheme(state): 'light' | 'dark' {
      return state.mode === 'auto' ? (state.systemDark ? 'dark' : 'light') : state.mode
    },
  },
  actions: {
    init() {
      // 旧版侧栏开关的键已废弃，顺手清一次（隐私模式等场景失败忽略）
      try {
        window.localStorage.removeItem(LS_SIDEBAR_LEGACY)
      } catch {
        /* 忽略 */
      }
      window
        .matchMedia('(prefers-color-scheme: dark)')
        .addEventListener('change', (e) => {
          this.systemDark = e.matches
        })
      this.apply()
    },
    /** data-theme + meta theme-color 同步 */
    apply() {
      const theme = this.resolvedTheme
      document.documentElement.dataset.theme = theme
      const style = document.documentElement.style
      style.setProperty('--app-blur', `${this.blur}px`)
      // 玻璃不透明度 = 100 − 透明度；strong 面取更高下限；split 为「两层叠加等效于 alpha」的单层值
      const alpha = (100 - this.transparency) / 100
      style.setProperty('--app-glass-alpha', `${100 - this.transparency}%`)
      style.setProperty('--app-glass-strong-alpha', `${Math.max(100 - this.transparency, 88)}%`)
      style.setProperty('--app-glass-split', `${Math.round((1 - Math.sqrt(1 - alpha)) * 100)}%`)
      document
        .querySelector('meta[name="theme-color"]')
        ?.setAttribute('content', theme === 'dark' ? '#1d1d1f' : '#f6f6f9')
    },
    setMode(mode: ThemeMode) {
      this.mode = mode
      writeLS(LS.theme, mode === 'auto' ? null : mode)
      this.apply()
    },
    setBlur(v: number) {
      this.blur = clampBlur(v)
      writeLS(LS.blur, String(this.blur))
      this.apply()
    },
    setTransparency(v: number) {
      this.transparency = clampTransparency(v)
      writeLS(LS.transparency, String(this.transparency))
      this.apply()
    },
    /** 写入背景图 dataURL；返回 false 表示持久化失败（配额超限） */
    setBackground(dataUrl: string | null): boolean {
      this.background = dataUrl
      return writeLS(LS.bg, dataUrl)
    },
    /** 拖拽结束后落盘侧栏宽度（拖动过程中只改内存，避免高频写 localStorage） */
    setSidebarWidth(w: number) {
      this.sidebarWidth = clampSidebarWidth(w)
      writeLS(LS_SIDEBAR_WIDTH, String(this.sidebarWidth))
    },
    setTransferNotify(v: boolean) {
      this.transferNotify = v
      writeLS(LS.notify, v ? '1' : '0')
    },
  },
})
