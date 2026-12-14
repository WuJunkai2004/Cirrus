/** 与 DESIGN.md API 契约一一对应的类型定义 */

export interface FileItem {
  name: string
  kind: 'file' | 'dir' | string
  size: number
  modified: string
  content_hash?: string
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
  refresh_due: string | null
}

export interface SystemInfo {
  version: string
  port?: number
  cache_dir?: string
  logged_in?: boolean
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
