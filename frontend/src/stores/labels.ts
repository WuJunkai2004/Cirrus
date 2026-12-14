import { defineStore } from 'pinia'

/** 文件夹颜色标签：云端路径 → 颜色键，localStorage 持久化 */

const LS_KEY = 'cirrus.labels'

export interface LabelColor {
  key: string
  name: string
  /** 直接可用于 CSS 的颜色值 */
  hex: string
}

/** 预设色板（刻意不含黄色：默认文件夹图标即为黄色） */
export const LABEL_COLORS: LabelColor[] = [
  { key: 'red', name: '红色', hex: '#ef4444' },
  { key: 'orange', name: '橙色', hex: '#f97316' },
  { key: 'green', name: '绿色', hex: '#22c55e' },
  { key: 'blue', name: '蓝色', hex: '#3b82f6' },
  { key: 'purple', name: '紫色', hex: '#a855f7' },
  { key: 'pink', name: '粉色', hex: '#ec4899' },
  { key: 'gray', name: '灰色', hex: '#6b7280' },
]

const KEY_SET = new Set(LABEL_COLORS.map((c) => c.key))

/** 色板精简时移除的颜色：读取旧标签时映射到相近的保留色，已标注的文件夹不会掉色 */
const LEGACY_KEYS: Record<string, string> = { cyan: 'blue', brown: 'orange' }

function readLS(): Record<string, string> {
  try {
    const v: unknown = JSON.parse(window.localStorage.getItem(LS_KEY) ?? '{}')
    if (v && typeof v === 'object' && !Array.isArray(v)) {
      const out: Record<string, string> = {}
      for (const [k, val] of Object.entries(v)) {
        if (typeof val !== 'string') continue
        const key = LEGACY_KEYS[val] ?? val
        if (KEY_SET.has(key)) out[k] = key
      }
      return out
    }
  } catch {
    /* ignore */
  }
  return {}
}

function writeLS(map: Record<string, string>) {
  try {
    window.localStorage.setItem(LS_KEY, JSON.stringify(map))
  } catch {
    /* ignore */
  }
}

/** 前缀匹配用的规范化：去尾斜杠；根目录即 '/' */
function prefixOf(path: string): { norm: string; prefix: string } {
  const norm = path === '/' ? '/' : path.replace(/\/+$/, '')
  return { norm, prefix: norm === '/' ? '/' : `${norm}/` }
}

export const useLabelsStore = defineStore('labels', {
  state: () => ({
    map: readLS() as Record<string, string>,
  }),
  actions: {
    /** 颜色键；未标注返回 null */
    get(path: string): string | null {
      return this.map[path] ?? null
    },
    /** 可直接用于样式的 CSS 颜色；未标注返回 null */
    colorOf(path: string): string | null {
      const key = this.map[path]
      if (!key) return null
      return LABEL_COLORS.find((c) => c.key === key)?.hex ?? null
    },
    /** 设置标签；key 传 null 清除 */
    set(path: string, key: string | null) {
      if (key === null) {
        if (!(path in this.map)) return
        delete this.map[path]
      } else {
        if (!KEY_SET.has(key)) return
        this.map[path] = key
      }
      writeLS(this.map)
    },
    /** 重命名/移动后迁移标签（含后代目录） */
    repath(oldPath: string, newPath: string) {
      if (!newPath) return
      const { norm, prefix } = prefixOf(oldPath)
      if (newPath === norm) return
      const moved: Array<[string, string]> = []
      for (const k of Object.keys(this.map)) {
        if (k === norm || k.startsWith(prefix)) moved.push([k, `${newPath}${k.slice(norm.length)}`])
      }
      if (!moved.length) return
      for (const [k] of moved) delete this.map[k]
      for (const [k, v] of moved) this.map[k] = v
      writeLS(this.map)
    },
    /** 删除目录及其后代的所有标签 */
    removeTree(path: string) {
      const { norm, prefix } = prefixOf(path)
      let changed = false
      for (const k of Object.keys(this.map)) {
        if (k === norm || k.startsWith(prefix)) {
          delete this.map[k]
          changed = true
        }
      }
      if (changed) writeLS(this.map)
    },
  },
})
