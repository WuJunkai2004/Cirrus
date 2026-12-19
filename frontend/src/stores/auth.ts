import { defineStore } from 'pinia'
import { authApi } from '../api/auth'
import type { AuthStatus } from '../api/types'
import { useSessionStore } from './session'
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
    /** 自动续期窗口的起点 = 到期前 7 天（与 cloud139 的 TOKEN_REFRESH_THRESHOLD_MS 一致） */
    refreshFrom(state): number | null {
      const expire = state.status?.token_expire_time
      return expire ? expire - 7 * 24 * 60 * 60 * 1000 : null
    },
    /** 全局登录遮罩：状态已拉取（或有错误）且未登录时显示 */
    gateVisible(state): boolean {
      return state.state !== 'loading' && state.status?.logged_in !== true
    },
  },
  actions: {
    /** silent：后台静默刷新（定时 / 回到窗口），不改动加载状态、不触发登录遮罩 */
    async refresh(silent = false) {
      if (!silent) this.state = 'loading'
      try {
        this.status = await authApi.status()
        // 会话身份交给 session store：旧后端没有 session 字段时传 null（当作全权限、根为 /）
        useSessionStore().adopt(this.status.session ?? null)
        if (!silent) this.state = 'ready'
      } catch {
        if (!silent) this.state = 'error'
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
