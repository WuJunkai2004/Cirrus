import { http } from './client'
import type {
  AppSettings,
  OpenResult,
  RemoteSetRequest,
  RemoteStatus,
  SystemInfo,
  WebdavSetRequest,
  WebdavStatus,
  WebdavUser,
  WebdavUserCreateRequest,
  WebdavUserUpdateRequest,
} from './types'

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
  /** 子用户增删改会让后端重启 WebDAV 监听（运行中时）：成功后要重拉 `webdav()` 刷新状态 */
  createWebdavUser: (body: WebdavUserCreateRequest) =>
    http.post<WebdavUser>('/api/system/webdav/users', body),
  updateWebdavUser: (id: string, body: WebdavUserUpdateRequest) =>
    http.put<WebdavUser>(`/api/system/webdav/users/${id}`, body),
  deleteWebdavUser: (id: string) => http.del<{ ok: boolean }>(`/api/system/webdav/users/${id}`),
  /** 远程访问（白名单 + 独立密码）；保存失败的原因在错误 message */
  remote: () => http.get<RemoteStatus>('/api/system/remote'),
  setRemote: (body: RemoteSetRequest) => http.put<RemoteStatus>('/api/system/remote', body),
}
