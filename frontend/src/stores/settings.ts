import { defineStore } from 'pinia'

export type ThemeMode = 'auto' | 'light' | 'dark'

const LS = {
  theme: 'cirrus.theme',
  blur: 'cirrus.blur',
  bg: 'cirrus.bg',
  sidebar: 'cirrus.sidebar',
}

function readLS(key: string): string | null {
  try {
    return window.localStorage.getItem(key)
  } catch {
    return null
  }
}

function writeLS(key: string, value: string | null): void {
  try {
    if (value === null) window.localStorage.removeItem(key)
    else window.localStorage.setItem(key, value)
  } catch {
    /* 隐私模式等场景下静默失败 */
  }
}

function clampBlur(v: number): number {
  if (!Number.isFinite(v)) return 10
  return Math.min(39, Math.max(0, Math.round(v)))
}

export const useSettingsStore = defineStore('settings', {
  state: () => ({
    mode: ((readLS(LS.theme) as ThemeMode | null) ?? 'auto') as ThemeMode,
    blur: clampBlur(Number(readLS(LS.blur) ?? '10')),
    /** localStorage 存 dataURL，null = 关闭 */
    background: readLS(LS.bg),
    systemDark: window.matchMedia('(prefers-color-scheme: dark)').matches,
    sidebarCollapsed: readLS(LS.sidebar) === '1',
  }),
  getters: {
    resolvedTheme(state): 'light' | 'dark' {
      return state.mode === 'auto' ? (state.systemDark ? 'dark' : 'light') : state.mode
    },
  },
  actions: {
    init() {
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
      document.documentElement.style.setProperty('--app-blur', `${this.blur}px`)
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
    setBackground(dataUrl: string | null) {
      this.background = dataUrl
      writeLS(LS.bg, dataUrl)
    },
    toggleSidebar() {
      this.sidebarCollapsed = !this.sidebarCollapsed
      writeLS(LS.sidebar, this.sidebarCollapsed ? '1' : '0')
    },
  },
})
