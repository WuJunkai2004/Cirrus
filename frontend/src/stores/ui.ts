import { defineStore } from 'pinia'

/**
 * 全壳子状态。当前显示哪个页面不在这里：标签页是导航的单位（`stores/tabs.ts`，
 * 每个标签页自带页面种类 `kind`，侧栏点一下顶替当前标签页）。
 */
export const useUiStore = defineStore('ui', {
  state: () => ({
    /** 全屏「已退出」：退出程序后置位，界面不再与后端交互 */
    exited: false,
    /**
     * 功能页的「刷新」信号：横幅上的刷新按钮每按一次 +1，各功能页盯着它重新拉数据
     * （文件页的刷新走窗格自己的 PaneChrome::refresh，不经过这里）
     */
    viewRefresh: 0,
  }),
  actions: {
    refreshView() {
      this.viewRefresh += 1
    },
  },
})
