import { defineStore } from 'pinia'

export type ToastKind = 'info' | 'success' | 'warning' | 'error'

export interface ToastItem {
  id: number
  kind: ToastKind
  message: string
}

let seq = 0

export const useToastStore = defineStore('toast', {
  state: () => ({ items: [] as ToastItem[] }),
  actions: {
    push(kind: ToastKind, message: string, timeout = 3600) {
      const id = ++seq
      this.items.push({ id, kind, message })
      if (this.items.length > 6) this.items.splice(0, this.items.length - 6)
      window.setTimeout(() => this.dismiss(id), timeout)
    },
    info(message: string) {
      this.push('info', message)
    },
    success(message: string) {
      this.push('success', message)
    },
    warning(message: string) {
      this.push('warning', message)
    },
    error(message: string) {
      this.push('error', message, 5200)
    },
    dismiss(id: number) {
      this.items = this.items.filter((t) => t.id !== id)
    },
  },
})
