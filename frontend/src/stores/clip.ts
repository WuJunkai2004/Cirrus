import { defineStore } from 'pinia'

/** 内部剪贴板载荷（会话内，不持久化） */
export interface ClipPayload {
  op: 'copy' | 'cut'
  dir: string
  names: string[]
}

export const useClipStore = defineStore('clip', {
  state: () => ({
    payload: null as ClipPayload | null,
  }),
  getters: {
    /** 是否有待粘贴内容 */
    has(state): boolean {
      return state.payload !== null
    },
    /** 该条目是否处于剪切待粘贴状态（用于界面弱化显示） */
    isCut(): (dir: string, name: string) => boolean {
      return (dir, name) => {
        const p = this.payload
        return p?.op === 'cut' && p.dir === dir && p.names.includes(name)
      }
    },
  },
  actions: {
    copy(dir: string, names: string[]) {
      this.payload = { op: 'copy', dir, names: [...names] }
    },
    cut(dir: string, names: string[]) {
      this.payload = { op: 'cut', dir, names: [...names] }
    },
    clear() {
      this.payload = null
    },
    /** 目标目录是否可粘贴：空剪贴板不行；剪切回源目录不行 */
    canPasteInto(targetDir: string): boolean {
      const p = this.payload
      if (!p) return false
      if (p.op === 'cut' && p.dir === targetDir) return false
      return true
    },
  },
})
