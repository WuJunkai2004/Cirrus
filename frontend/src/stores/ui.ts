import { defineStore } from 'pinia'

export type MainView = 'files' | 'gallery' | 'transfer' | 'sync' | 'recycle' | 'settings'

export const useUiStore = defineStore('ui', {
  state: () => ({
    view: 'files' as MainView,
    /** 全屏「已退出」：退出程序后置位，界面不再与后端交互 */
    exited: false,
  }),
  actions: {
    go(view: MainView) {
      this.view = view
    },
  },
})
