import { http } from './client'
import type {
  OkResult,
  OpenResult,
  RemoteSetRequest,
  RemoteSettingsDto,
  RemoteStatus,
  SystemInfo,
  SystemSettings,
  SystemSettingsDto,
  WebdavSettingsDto,
  WebdavStatus,
} from './types'

export const systemApi = {
  info: () => http.get<SystemInfo>('/api/system/info'),
  settings: () => http.get<SystemSettings>('/api/system/settings'),
  /** 保存后原样返回；开启开机自启失败时 400，原因在 message */
  setSettings: (body: SystemSettings) => http.put<SystemSettings, SystemSettingsDto>('/api/system/settings', body),
  /** 打开 / 聚焦应用窗口 */
  open: () => http.post<OpenResult>('/api/system/open'),
  /** 退出程序（优雅关闭） */
  quit: () => http.post<OkResult>('/api/system/quit'),
  clearCache: () => http.post<OkResult>('/api/system/clear-cache'),
  webdav: () => http.get<WebdavStatus>('/api/system/webdav'),
  setWebdav: (body: Required<WebdavSettingsDto>) =>
    http.put<WebdavStatus, WebdavSettingsDto>('/api/system/webdav', body),
  /** 远程访问（白名单 + 独立密码）；保存失败的原因在错误 message */
  remote: () => http.get<RemoteStatus>('/api/system/remote'),
  setRemote: (body: RemoteSetRequest) => http.put<RemoteStatus, RemoteSettingsDto>('/api/system/remote', body),
}
