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
  /** 这次请求是以谁的身份进来的（旧后端 / 旧 mock 没有：当作全权限） */
  session?: SessionInfo
}

/** 账号权限（配置与接口里的写法） */
export type Permission = 'dav-read' | 'dav-write' | 'web' | 'web-upload' | 'web-manage'

/** 全部权限，按展示顺序：WebDAV 两项在前，网页三项在后 */
export const PERMISSIONS: readonly Permission[] = [
  'dav-read',
  'dav-write',
  'web',
  'web-upload',
  'web-manage',
]

/** `/api/auth/status` 里的会话信息 */
export interface SessionInfo {
  /** local = 本机直连；owner = 远程 + 访问密码（主人凭据，全权限）；account = 远程 + 账号 */
  kind: 'local' | 'owner' | 'account'
  /** 账号名（只有 account 有） */
  name: string | null
  /** 可见范围的顶（云盘路径）；本机 / 主人恒为 `/` */
  root: string
  /** 生效的权限（已含隐含项）；本机 / 主人 = 全部 */
  permissions: Permission[]
}

export interface SystemInfo {
  version: string
  port?: number
  cache_dir?: string
  logged_in?: boolean
  /** 托盘图标是否已创建（当前平台不支持时为 false） */
  tray: boolean
  /** 是否已安装为应用（PWA） */
  app_installed: boolean
  /** 日志文件路径；无法写日志时为 null */
  log_path: string | null
}

/** `GET/PUT /api/system/settings`：启动相关的应用设置（落在 config.toml） */
export interface AppSettings {
  /** 启动后打开窗口（命令行 `--hidden` 可临时关闭） */
  auto_open: boolean
  /** 登录系统时自动启动到托盘；只有 `SystemInfo.tray` 为 true 时可开启 */
  autostart: boolean
}

export type OpenResult = { ok: true; mode: 'app' | 'browser' }

export interface WebdavStatus {
  enabled: boolean
  /** 账号（登录名 + 密码 + 根文件夹 + 只读）；根文件夹为 `/` 的就是全盘账号 */
  users: WebdavUser[]
  /** 服务开启时可用的访问地址（恒有回环一项，「允许远程连接」开启时再追加各网卡地址）；关闭时空数组 */
  urls: string[]
}

/** 账号的单项形态（不回传密码，只给 password_set） */
export interface WebdavUser {
  id: string
  name: string
  /** 根目录（云盘路径，`/` = 整个云盘） */
  root: string
  read_only: boolean
  password_set: boolean
}

export interface WebdavUserCreateRequest {
  name: string
  password: string
  /** 缺省 = `/` */
  root?: string
  /** 缺省 = 可写 */
  read_only?: boolean
}

export interface WebdavUserUpdateRequest {
  /** 省略 = 不改 */
  name?: string
  /** 省略 / 空串 = 不改密码 */
  password?: string
  root?: string
  read_only?: boolean
}

export interface WebdavSetRequest {
  enabled: boolean
}

/** 账号的单项形态（不回传密码，只给 password_set） */
export interface AccountView {
  id: string
  name: string
  /** 根文件夹（云盘路径，`/` = 整个云盘）：WebDAV 与网页都以它为可见范围的顶 */
  root: string
  /** 生效的权限（后端已补齐隐含项：写含读、上传 / 管理含访问网页） */
  permissions: Permission[]
  password_set: boolean
}

export interface AccountList {
  accounts: AccountView[]
}

export interface AccountCreateRequest {
  name: string
  password: string
  /** 缺省 = `/` */
  root?: string
  /** 缺省 = `['dav-read']`；空数组 400 */
  permissions?: Permission[]
}

export interface AccountUpdateRequest {
  /** 省略 = 不改 */
  name?: string
  /** 省略 / 空串 = 不改密码 */
  password?: string
  root?: string
  /** 省略 = 不改；空数组 400 */
  permissions?: Permission[]
}

/** `GET /api/system/remote`：远程访问的设置与状态（默认全部关闭） */
export interface RemoteStatus {
  enabled: boolean
  /** 白名单 IP（IPv4 / IPv6 地址或 CIDR） */
  allowed_ips: string[]
  /** 白名单域名（合法主机名，小写） */
  allowed_hosts: string[]
  password_set: boolean
}

export interface RemoteSetRequest {
  enabled: boolean
  allowed_ips: string[]
  allowed_hosts: string[]
  /** 省略 / null / 空串 = 不改密码；非空 = 设置新密码 */
  password?: string | null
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
  /** 成功收尾时的备注（如「2 项已存在，已跳过」）；旧后端 / mock 不带此字段 */
  note?: string | null
}

/** `GET /api/transfers`：全部任务的快照，按创建时间升序的数组（进行中与已结束都在里面）。 */
export type TransferList = TransferEvent[]

export interface DownloadCreated {
  task_id: string
}

/** `POST /api/downloads/local`：下载到本机文件夹（后台任务，进度走 SSE） */
export interface DownloadLocalRequest {
  /** 云端路径（文件或目录） */
  paths: string[]
  local_dir: string
  /** 覆盖同名文件；缺省跳过 */
  overwrite?: boolean
}

// ---------- 图片时间线 ----------

export type GalleryMedia = 'image' | 'video'

export interface GalleryItem {
  /** 云端完整路径 */
  path: string
  parent: string
  name: string
  size: number
  modified: string
  media: GalleryMedia
}

/** `GET /api/gallery?path=/`；`items` 按修改时间倒序 */
export interface GalleryResult {
  items: GalleryItem[]
  /** 实际扫描的目录数 */
  dirs: number
  /** 目录数超过上限，结果不完整 */
  truncated: boolean
}

// ---------- 同步任务 ----------

/** `upload` = 本地 → 云端；`download` = 云端 → 本地 */
export type SyncDirection = 'upload' | 'download'

/** `daily.time` 为本地时间 `HH:MM`；`interval.minutes` 最小 5 */
export type SyncSchedule =
  | { type: 'manual' }
  | { type: 'interval'; minutes: number }
  | { type: 'daily'; time: string }

/** 同步任务定义（创建 / 编辑时提交的内容） */
export interface SyncTaskDef {
  /** 留空时后端按文件夹名生成 */
  name: string
  direction: SyncDirection
  local_dir: string
  cloud_dir: string
  recursive: boolean
  /** 镜像：删除目标端多余项。只对手动执行生效，自动执行永不删除 */
  delete: boolean
  exclude: string[]
  schedule: SyncSchedule
  /** 本地目录变化时自动同步（仅 upload 方向） */
  watch: boolean
}

export interface SyncTask extends SyncTaskDef {
  id: string
  created_at: string
}

export interface SyncRunSummary {
  at: string
  trigger: 'manual' | 'schedule' | 'watch'
  /** `skipped` = 未执行（未登录、来源为空等），原因见 message */
  status: 'ok' | 'partial' | 'failed' | 'skipped'
  message: string | null
  uploaded: number
  downloaded: number
  deleted: number
  failed: number
  skipped: number
}

export interface SyncTaskView extends SyncTask {
  running: boolean
  /** 当前这次运行对应的传输任务 id（进度走 SSE）；没在运行时为 null */
  run_task_id: string | null
  last_run: SyncRunSummary | null
  /** 下一次定时执行的时刻（ISO）；没有定时时为 null */
  next_run: string | null
  /** 最近一次失败的原因；成功后清空 */
  last_error: string | null
}

export interface SyncTaskList {
  tasks: SyncTaskView[]
}

export type SyncActionName =
  | 'upload'
  | 'download'
  | 'create_dir'
  | 'delete'
  | 'skip'
  | 'conflict'

export interface SyncAction {
  action: SyncActionName
  /** 相对任务根目录的路径 */
  path: string
  size?: number
  change?: 'new' | 'changed' | 'verify'
  /** create_dir / delete：作用在哪一端 */
  target?: 'local' | 'cloud'
  /** conflict：原因 */
  reason?: string
}

export interface SyncPlan {
  plan_id: string
  actions: SyncAction[]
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

/** 一次性同步（`POST /api/sync/plan`）的请求体 */
export interface SyncPlanRequest {
  source: SyncEndpoint
  dest: SyncEndpoint
  options: SyncOptions
}

// ---------- 回收站 ----------

/** 回收站中的单个条目（只列顶层被删条目，目录是一个整体） */
export interface RecycleItem {
  /** 条目 ID，还原和彻底删除都使用它 */
  id: string
  /** 删除前的名字 */
  name: string
  is_dir: boolean
  /** 字节数；目录为 0 */
  size: number
  /** 移入回收站的时间，格式与 `FileItem.modified` 一致（`YYYY-MM-DD HH:MM:SS`；云端未返回时为空串） */
  trashed_at: string
  /** 剩余保留天数；云端未返回时为 null */
  remaining_days: number | null
  /** 删除前所在父目录的 ID；云端未返回时为 null */
  parent_id: string | null
}

/** `GET /api/recycle?cursor=&limit=`：一页列表 */
export interface RecycleList {
  items: RecycleItem[]
  /** 下一页游标；null = 没有更多页 */
  next_cursor: string | null
}

/** `POST /api/recycle/restore` / `POST /api/recycle/delete`：task_id 非空时进度走 SSE，null 表示已完成 */
export interface RecycleMutationResult {
  ok: boolean
  task_id: string | null
}
