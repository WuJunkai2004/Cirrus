import { defineStore } from 'pinia'
import type { FileItem } from '../api/types'

/**
 * 目录列表的会话内缓存（stale-while-revalidate）：
 * - 进入有缓存的目录：瞬间上屏旧数据，后台刷新替换（消除空白等待）；
 * - 分屏关闭窗格后幸存窗格组件重建：直接吃缓存，不再闪动。
 * 后端另有 5 分钟 TTL 列表缓存，重复进入零网络往返。
 */

interface CachedDir {
  items: FileItem[]
  /** 写入时间戳，用于 TTL 与容量淘汰 */
  at: number
}

/** 前端缓存寿命：仅覆盖"短时间内回到同一目录"的场景，过期后直接等网络 */
const TTL_MS = 60_000
/** 最多缓存目录数，超出按写入时间淘汰最旧 */
const MAX_DIRS = 256

export const useDirsStore = defineStore('dirs', {
  state: () => ({
    map: {} as Record<string, CachedDir>,
  }),
  actions: {
    /** 未过期才返回，否则视为无缓存 */
    get(path: string): FileItem[] | null {
      const c = this.map[path]
      if (!c) return null
      if (Date.now() - c.at > TTL_MS) return null
      return c.items
    },
    put(path: string, items: FileItem[]) {
      this.map[path] = { items, at: Date.now() }
      const keys = Object.keys(this.map)
      if (keys.length > MAX_DIRS) {
        keys.sort((a, b) => this.map[a].at - this.map[b].at)
        for (const k of keys.slice(0, keys.length - MAX_DIRS)) delete this.map[k]
      }
    },
    /** 失效目录及其后代（供 mutation 场景手动调用） */
    invalidate(path: string) {
      const norm = path === '/' ? '/' : path.replace(/\/+$/, '')
      const prefix = norm === '/' ? '/' : `${norm}/`
      for (const k of Object.keys(this.map)) {
        if (k === norm || k.startsWith(prefix)) delete this.map[k]
      }
    },
  },
})
