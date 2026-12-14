import { defineStore } from 'pinia'

/** 固定到侧边栏的文件夹（字符串云端路径，保持顺序），localStorage 持久化 */

const LS_KEY = 'cirrus.pins'

function readLS(): string[] {
  try {
    const v: unknown = JSON.parse(window.localStorage.getItem(LS_KEY) ?? '[]')
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : []
  } catch {
    return []
  }
}

function writeLS(list: string[]) {
  try {
    window.localStorage.setItem(LS_KEY, JSON.stringify(list))
  } catch {
    /* ignore */
  }
}

export const usePinsStore = defineStore('pins', {
  state: () => ({
    list: readLS(),
  }),
  actions: {
    has(path: string): boolean {
      return this.list.includes(path)
    },
    add(path: string) {
      if (this.list.includes(path)) return
      this.list.push(path)
      writeLS(this.list)
    },
    remove(path: string) {
      const i = this.list.indexOf(path)
      if (i === -1) return
      this.list.splice(i, 1)
      writeLS(this.list)
    },
    /** 切换固定状态，返回 toggle 后是否已固定 */
    toggle(path: string): boolean {
      if (this.has(path)) {
        this.remove(path)
        return false
      }
      this.add(path)
      return true
    },
    /** 调整顺序 */
    move(from: number, to: number) {
      if (from === to) return
      if (from < 0 || to < 0 || from >= this.list.length || to >= this.list.length) return
      const [p] = this.list.splice(from, 1)
      this.list.splice(to, 0, p)
      writeLS(this.list)
    },
    /** 重命名/移动后迁移固定项（含后代目录），保持原有顺序 */
    repath(oldPath: string, newPath: string) {
      if (!newPath) return
      const norm = oldPath === '/' ? '/' : oldPath.replace(/\/+$/, '')
      if (newPath === norm) return
      const prefix = norm === '/' ? '/' : `${norm}/`
      let changed = false
      const next = this.list.map((p) => {
        if (p === norm || p.startsWith(prefix)) {
          changed = true
          return `${newPath}${p.slice(norm.length)}`
        }
        return p
      })
      if (!changed) return
      this.list = next
      writeLS(this.list)
    },
    /** 删除目录及其后代的固定项 */
    removeTree(path: string) {
      const norm = path === '/' ? '/' : path.replace(/\/+$/, '')
      const prefix = norm === '/' ? '/' : `${norm}/`
      const next = this.list.filter((p) => p !== norm && !p.startsWith(prefix))
      if (next.length === this.list.length) return
      this.list = next
      writeLS(this.list)
    },
  },
})
