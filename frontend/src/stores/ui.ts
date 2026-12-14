import { defineStore } from 'pinia'

export type MainView = 'home' | 'files' | 'transfer' | 'sync' | 'settings'

export const useUiStore = defineStore('ui', {
  state: () => ({ view: 'home' as MainView }),
  actions: {
    go(view: MainView) {
      this.view = view
    },
  },
})
