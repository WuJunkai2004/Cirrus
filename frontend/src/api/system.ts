import { http } from './client'
import type { SystemInfo } from './types'

export const systemApi = {
  info: () => http.get<SystemInfo>('/api/system/info'),
  clearCache: () => http.post<{ ok?: boolean }>('/api/system/clear-cache'),
}
