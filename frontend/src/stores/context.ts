import { defineStore } from 'pinia'
import type { MenuItem } from '../utils/menu'

export const useContextMenuStore = defineStore('contextMenu', {
  state: () => ({
    open: false,
    x: 0,
    y: 0,
    items: [] as MenuItem[],
  }),
  actions: {
    show(e: MouseEvent, items: MenuItem[]) {
      if (!items.length) return
      e.preventDefault()
      e.stopPropagation()
      this.x = e.clientX
      this.y = e.clientY
      this.items = items
      this.open = true
    },
    hide() {
      this.open = false
      this.items = []
    },
  },
})
