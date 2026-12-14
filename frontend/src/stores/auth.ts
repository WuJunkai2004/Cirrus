import { defineStore } from 'pinia'
import { authApi } from '../api/auth'
import type { AuthStatus } from '../api/types'
import { useToastStore } from './toast'

type LoadState = 'loading' | 'ready' | 'error'

export const useAuthStore = defineStore('auth', {
  state: () => ({
    status: null as AuthStatus | null,
    state: 'loading' as LoadState,
    loginBusy: false,
    loginError: '',
  }),
  getters: {
    loggedIn(state): boolean {
      return state.status?.logged_in === true
    },
    account(state): string {
      return state.status?.account ?? '未登录'
    },
    tokenExpire(state): number | null {
      return state.status?.token_expire_time ?? null
    },
    /** 全局登录遮罩：状态已拉取（或有错误）且未登录时显示 */
    gateVisible(state): boolean {
      return state.state !== 'loading' && state.status?.logged_in !== true
    },
  },
  actions: {
    async refresh() {
      this.state = 'loading'
      try {
        this.status = await authApi.status()
        this.state = 'ready'
      } catch {
        // 网络失败：client 已 toast；保留 status=null 以便显示连接失败引导
        this.state = 'error'
      }
    },
    async login(token: string): Promise<boolean> {
      const toast = useToastStore()
      this.loginBusy = true
      this.loginError = ''
      try {
        await authApi.login(token)
        await this.refresh()
        if (this.loggedIn) {
          toast.success(`登录成功，欢迎 ${this.account}`)
          return true
        }
        this.loginError = '登录后状态异常，请重试'
        return false
      } catch (e) {
        this.loginError = e instanceof Error ? e.message : '登录失败，请检查 token'
        return false
      } finally {
        this.loginBusy = false
      }
    },
    async logout() {
      const toast = useToastStore()
      try {
        await authApi.logout()
        toast.info('已退出登录')
      } finally {
        await this.refresh()
      }
    },
  },
})
