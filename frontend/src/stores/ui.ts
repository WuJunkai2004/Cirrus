import { defineStore } from 'pinia'

/**
 * 全壳子状态。当前显示哪个页面不在这里：标签页是导航的单位（`stores/tabs.ts`，
 * 每个标签页自带页面种类 `kind`，侧栏点一下顶替当前标签页）。
 */
export const useUiStore = defineStore('ui', {
  state: () => ({
    /** 全屏「已退出」：退出程序后置位，界面不再与后端交互 */
    exited: false,
  }),
})
