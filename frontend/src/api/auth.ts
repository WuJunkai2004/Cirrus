import { http } from './client'
import type { AuthStatus } from './types'

export const authApi = {
  status: () => http.get<AuthStatus>('/api/auth/status'),
  /** 接受原始 authorization 值或完整 Cookie 串（后端解析） */
  login: (token: string) => http.post<{ ok?: boolean }>('/api/auth/login', { token }),
  logout: () => http.post<{ ok?: boolean }>('/api/auth/logout'),
}
