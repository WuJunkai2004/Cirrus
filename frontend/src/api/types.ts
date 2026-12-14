/** 与 DESIGN.md API 契约一一对应的类型定义 */

export interface FileItem {
  name: string
  kind: 'file' | 'dir' | string
  size: number
  modified: string
  content_hash?: string
  /** 官方 CDN 缩略图直链（预签名有时效；仅文件可能有，目录恒无） */
  thumb_url?: string | null
}

export interface FileListResult {
  path: string
  total: number
  items: FileItem[]
}

export interface AuthStatus {
  logged_in: boolean
  account: string | null
  token_expire_time: number | null
  /** 是否已到自动续期窗口（剩余 ≤ 7 天） */
  refresh_due: boolean
}

export interface SystemInfo {
  version: string
  port?: number
  cache_dir?: string
  logged_in?: boolean
}

export interface WebdavStatus {
  enabled: boolean
  public: boolean
  read_only: boolean
  port: number
  username: string
  password_set: boolean
  running: boolean
  /** 最近一次启停失败的原因 */
  error: string | null
  /** 运行中时可用的访问地址；没运行为空数组 */
  urls: string[]
}

export interface WebdavSetRequest {
  enabled: boolean
  public: boolean
  read_only: boolean
  port: number
  username: string
  /** 省略 / 空串 = 不改密码；非空 = 设置新密码 */
  password?: string
}

export type TransferStatus = string

export interface TransferEvent {
  id: string
  kind: string
  name: string
  total: number
  processed: number
  confirmed: boolean
  status: TransferStatus
  error: string | null
}

export interface TransferList {
  active?: TransferEvent[]
  finished?: TransferEvent[]
}

export interface DownloadCreated {
  task_id: string
}

export type SyncEndpointType = 'local' | 'cloud'

export interface SyncEndpoint {
  type: SyncEndpointType
  path: string
}

export interface SyncOptions {
  recursive?: boolean
  delete?: boolean
  dry_run?: boolean
  exclude?: string[]
}

export interface SyncPlanRequest {
  source: SyncEndpoint
  dest: SyncEndpoint
  options: SyncOptions
}

export interface SyncAction {
  action: string
  source?: string
  dest?: string
  size?: number
  note?: string
}

export interface SyncPlan {
  plan_id: string
  actions: SyncAction[]
}
