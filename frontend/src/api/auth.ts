import { http } from './client'
import type { AuthStatus, LoginDto, LoginResult, OkResult } from './types'

export const authApi = {
  status: () => http.get<AuthStatus>('/api/auth/status'),
  /** 接受原始 authorization 值或完整 Cookie 串（后端解析） */
  login: (token: string) => http.post<LoginResult, LoginDto>('/api/auth/login', { token }),
  logout: () => http.post<OkResult>('/api/auth/logout'),
}
