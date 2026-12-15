import { http } from './client'
import type { AppSettings, OpenResult, SystemInfo, WebdavSetRequest, WebdavStatus } from './types'

export const systemApi = {
  info: () => http.get<SystemInfo>('/api/system/info'),
  settings: () => http.get<AppSettings>('/api/system/settings'),
  /** 保存后原样返回；开启开机自启失败时 400，原因在 message */
  setSettings: (body: AppSettings) => http.put<AppSettings>('/api/system/settings', body),
  /** 打开 / 聚焦应用窗口 */
  open: () => http.post<OpenResult>('/api/system/open'),
  /** 退出程序（优雅关闭） */
  quit: () => http.post<{ ok: boolean }>('/api/system/quit'),
  clearCache: () => http.post<{ ok?: boolean }>('/api/system/clear-cache'),
  webdav: () => http.get<WebdavStatus>('/api/system/webdav'),
  setWebdav: (body: WebdavSetRequest) => http.put<WebdavStatus>('/api/system/webdav', body),
}
