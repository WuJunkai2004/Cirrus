import { http } from './client'
import type { SystemInfo, WebdavSetRequest, WebdavStatus } from './types'

export const systemApi = {
  info: () => http.get<SystemInfo>('/api/system/info'),
  clearCache: () => http.post<{ ok?: boolean }>('/api/system/clear-cache'),
  webdav: () => http.get<WebdavStatus>('/api/system/webdav'),
  setWebdav: (body: WebdavSetRequest) => http.put<WebdavStatus>('/api/system/webdav', body),
}
