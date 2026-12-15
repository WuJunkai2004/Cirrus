import { defineStore } from 'pinia'
import { galleryApi } from '../api/gallery'
import type { GalleryItem, GalleryResult } from '../api/types'

/** 单个月份分节（顺序沿用接口的修改时间倒序，新月份在前） */
export interface GalleryMonth {
  /** `YYYY-MM` */
  key: string
  /** `YYYY 年 M 月` */
  label: string
  items: GalleryItem[]
}

/** 60 秒内不重复请求（stale-while-revalidate 由刷新按钮强制） */
const TTL = 60 * 1000

export const useGalleryStore = defineStore('gallery', {
  state: () => ({
    items: [] as GalleryItem[],
    loading: false,
    error: '',
    /** 目录数超上限，结果不完整 */
    truncated: false,
    /** 最近一次成功加载的时间戳；0 = 从未加载 */
    loadedAt: 0,
  }),
  getters: {
    /** 按月份分组：`modified` 形如 `YYYY-MM-DD HH:MM:SS`，前 7 位即月份 */
    months(state): GalleryMonth[] {
      const out: GalleryMonth[] = []
      const byKey = new Map<string, GalleryMonth>()
      for (const it of state.items) {
        const key = it.modified.slice(0, 7)
        let m = byKey.get(key)
        if (!m) {
          m = { key, label: monthLabel(key), items: [] }
          byKey.set(key, m)
          out.push(m)
        }
        m.items.push(it)
      }
      return out
    },
    /** path → 全表下标（预览翻页用） */
    indexOf(state): Record<string, number> {
      const map: Record<string, number> = {}
      state.items.forEach((it, i) => {
        if (!(it.path in map)) map[it.path] = i
      })
      return map
    },
  },
  actions: {
    /** force = 忽略 60 秒去重；请求在飞时连续调用合并为同一次 */
    async load(force = false) {
      if (this.loading) return
      if (!force && this.loadedAt && Date.now() - this.loadedAt < TTL) return
      this.loading = true
      this.error = ''
      try {
        const r: GalleryResult = await galleryApi.list('/')
        this.items = r.items
        this.truncated = r.truncated
        this.loadedAt = Date.now()
      } catch (e) {
        this.error = e instanceof Error ? e.message : '加载失败'
      } finally {
        this.loading = false
      }
    },
  },
})

function monthLabel(key: string): string {
  const [y, m] = key.split('-')
  return `${y} 年 ${Number(m)} 月`
}
