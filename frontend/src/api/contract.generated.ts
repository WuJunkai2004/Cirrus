/* 接口契约的前端类型：由 Rust 类型生成，不要手改。
 * 来源：crates/cirrus/src/api/contract.rs（进契约的类型）→ contract.schema.json → 本文件。
 * 重新生成：npm --prefix frontend run gen:api
 */

/**
 * `GET /api/system/accounts` 的响应：全部账号。
 */
export interface AccountList {
  accounts: AccountView[]
}

/**
 * 账号的创建请求体（`POST /api/system/accounts`）：省略的字段取缺省值。
 *
 * `permissions` 接成字符串数组自己解析：让 serde 的枚举反序列化直接拒绝会回
 * 422 纯文本，而不是统一的 `{code, message}`。
 */
export interface AccountRequest {
  name?: string | null
  password?: string | null
  permissions?: string[] | null
  root?: string | null
}

/**
 * 账号的更新请求体（`POST /api/system/accounts/update`）：`id` 定位账号，
 * 其余字段省略表示「不改」。
 */
export interface AccountUpdateRequest {
  /**
   * 要更新的账号 id。
   */
  id: string
  name?: string | null
  password?: string | null
  permissions?: string[] | null
  root?: string | null
}

/**
 * 单个账号的响应体：不外泄密码哈希，只回是否已设置；权限给补齐隐含项、
 * 按固定顺序排列之后的集合（兼容手改配置里没补齐的表）。
 */
export interface AccountView {
  id: string
  name: string
  password_set: boolean
  permissions: Permission[]
  root: string
}

/**
 * `GET /api/auth/status` 的响应（绝不回传 token 本体）。
 */
export interface AuthStatus {
  /**
   * 登录的 139 账号；未登录或账号会话（不外泄 139 的信息）时为 null。
   */
  account: string | null
  /**
   * 139 凭据是否已配置且可用（账号会话也算已登录）。
   */
  logged_in: boolean
  /**
   * token 是否临近到期、下次取客户端时会续期；账号会话恒为 false。
   */
  refresh_due: boolean
  /**
   * 当前会话（种类 / 名字 / 根文件夹 / 权限）。
   */
  session: SessionInfo
  /**
   * token 到期时间（Unix 毫秒；cloud139 存的就是毫秒）；未登录或账号会话时为 null。
   */
  token_expire_time: number | null
}

/**
 * `POST /api/upload/begin` 的请求体：上传清单。
 */
export interface BeginUploadRequest {
  /**
   * 要上传的文件清单。
   */
  files: PlannedFile[]
  /**
   * 同名冲突时放行（云端给新文件另分配名字）；缺省 false。
   */
  force?: boolean
  /**
   * 云端目标目录（即数据的落点）。
   */
  path: string
}

/**
 * `POST /api/upload/begin` 的响应：登记结果。全部条目都已在云端（同名同大小、
 * 被跳过）时 `task_id` / `name` 为 null——没有要传的，不建任务。
 */
export interface BeginUploadResult {
  /**
   * 任务名；`task_id` 为 null 时同为 null。
   */
  name: string | null
  /**
   * 被跳过的条目（云端已有同名同大小的文件），相对路径。
   */
  skip: string[]
  /**
   * 新建上传任务的 id；数据请求（`POST /api/upload?task=<id>`）要带上它。
   * 全部条目都已在云端时为 null。
   */
  task_id: string | null
}

/**
 * `DELETE /api/transfers/{id}` 的响应。
 */
export interface CancelResult {
  ok: boolean
  status: CancelStatus
}

/**
 * `DELETE /api/transfers/{id}` 对任务做了什么。
 */
export type CancelStatus = 'cancelled' | 'removed'

export interface CopyRequest {
  /**
   * 目标目录里已有同名文件时放行；涉及目录的冲突照旧报错。缺省 false。
   */
  allow_file_conflict?: boolean
  sources: string[]
  target_dir: string
}

export interface CreateDownloadRequest {
  /**
   * 要下发的云端路径（文件或目录）。
   */
  remote_path: string
}

export interface DeleteRequest {
  path: string
  /**
   * 目录连同内容一并移入回收站；缺省 false。
   */
  recursive?: boolean
}

/**
 * `GET /api/files/download` 的响应。
 */
export interface DownloadLink {
  /**
   * 对象存储的预签名直链（约 15 分钟有效，不绑定 IP / UA）。
   */
  url: string
}

export type EndpointKindRequest = 'local' | 'cloud'

export interface EndpointRequest {
  /**
   * 本机目录或云端目录的路径（按 `type`）。
   */
  path: string
  type: EndpointKindRequest
}

/**
 * 所有错误响应的统一形态（`{code, message}`，见 `crate::core::error::ApiError`）。
 */
export interface ErrorBody {
  /**
   * 业务错误码（如 `bad_request` / `forbidden` / `not_logged_in`）。
   */
  code: string
  /**
   * 面向用户的原因说明（全中文）。
   */
  message: string
}

/**
 * `POST /api/sync/tasks/execute` 的请求体：任务 id + 此前预览得到的 plan id。
 */
export interface ExecuteRequest {
  id: string
  plan_id: string
}

/**
 * 目录列表的单个条目（`GET /api/files/list` 的 `items` 元素）。
 */
export interface FileItem {
  /**
   * 服务端提供的内容摘要；云端没给时为 null。
   */
  content_hash: string | null
  /**
   * 内容摘要使用的算法；云端没给时为 null。
   */
  content_hash_algorithm: string | null
  /**
   * 条目的种类：文件或目录。
   */
  kind: ItemKind
  /**
   * 修改时间（东八区墙钟）。
   */
  modified: string
  /**
   * 条目名称，不含父路径。
   */
  name: string
  /**
   * 文件大小（字节）；云端没给时按 0。
   */
  size: number
  /**
   * 官方 CDN 缩略图直链（预签名有时效，每次列目录刷新）；没有时为 null。
   */
  thumb_url: string | null
}

/**
 * `GET /api/files/list` 的响应：一页目录缓存切片。
 */
export interface FileListResult {
  /**
   * 本页条目。
   */
  items: FileItem[]
  /**
   * 归一化后的目录路径。
   */
  path: string
  /**
   * 目录条目总数（分页只切 `items`）。
   */
  total: number
}

/**
 * 汇总结果里的单个媒体条目（`GET /api/gallery` 的 `items` 元素）。
 */
export interface GalleryItem {
  /**
   * 媒体类型：图片或视频。
   */
  media: Media
  /**
   * 修改时间（东八区墙钟）。
   */
  modified: string
  /**
   * 文件名，不含父路径。
   */
  name: string
  /**
   * 所在目录。
   */
  parent: string
  /**
   * 条目的完整路径。
   */
  path: string
  /**
   * 文件大小（字节）。
   */
  size: number
}

/**
 * `GET /api/gallery` 的响应：按修改时间倒序的媒体时间线。
 */
export interface GalleryResult {
  /**
   * 成功取得列表的目录数（拉取失败的不计）。
   */
  dirs: number
  /**
   * 媒体条目（已按修改时间倒序）。
   */
  items: GalleryItem[]
  /**
   * 目录数超过上限，遍历提前停止，结果不完整。
   */
  truncated: boolean
}

/**
 * 以条目 id 定位的写操作（取消传输 / 取消下载 / 删除账号 / 运行同步任务等）的
 * 统一请求体：全站 RPC 把 id 放进 body，不再走路径参数。
 */
export interface IdRequest {
  /**
   * 目标条目的 id（传输任务 id、账号 id、同步任务 id 等）。
   */
  id: string
}

/**
 * 目录条目的种类（`GET /api/files/list` 的 `kind`）。
 */
export type ItemKind = 'file' | 'dir'

export interface LocalDownloadRequest {
  /**
   * 已存在的本机目标目录。
   */
  local_dir: string
  /**
   * 覆盖同名目标；缺省跳过。
   */
  overwrite?: boolean
  /**
   * 云端路径（文件或目录）。
   */
  paths: string[]
}

/**
 * `POST /api/upload/local` 的请求体：后端直读本机路径上传。
 */
export interface LocalUploadRequest {
  /**
   * 同名冲突时放行；缺省 false。
   */
  force?: boolean
  /**
   * 本机的文件或目录路径。
   */
  local_path: string
  /**
   * 云端目标目录。
   */
  remote_dir: string
}

export interface LoginRequest {
  /**
   * 粘贴的 authorization 值、带 `Basic ` 前缀的值或整条 Cookie 串。
   */
  token: string
}

/**
 * `POST /api/auth/login` 的响应。
 */
export interface LoginResult {
  /**
   * 登录成功的 139 账号（手机号）。
   */
  account: string
  ok: boolean
}

/**
 * 媒体类型（`GET /api/gallery` 的 `media`）。
 */
export type Media = 'image' | 'video'

export interface MoveRequest {
  sources: string[]
  target_dir: string
}

/**
 * `POST /api/system/quit`、`POST /api/system/clear-cache` 的响应。
 */
export interface OkResult {
  ok: boolean
}

/**
 * 打开窗口的方式。
 */
export type OpenMode = 'app' | 'browser'

/**
 * `POST /api/system/open` 的响应：打开（或聚焦）应用窗口的结果。
 */
export interface OpenResult {
  mode: OpenMode
  ok: boolean
}

export interface PathRequest {
  path: string
}

/**
 * 账号权限。统一四级，隐含链：删除 ⇒ 覆盖改 ⇒ 写 ⇒ 读（只表达相邻一级，
 * 跨级判定用 [`Permission::implies`]）。网页会话与 WebDAV 共用这一套四级：
 * 拥有某级即在两处都拥有对应能力，可见范围都限定在账号的 `root` 内。
 *
 * 旧配置（`dav-read` / `dav-write` / `web` / `web-upload` / `web-delete` /
 * `web-manage`）读入时按各变体上的 `alias` 折算：
 * - `dav-read`、`web` → 读；
 * - `web-upload` → 写；
 * - `dav-write`、`web-delete`、`web-manage` → 删除（含覆盖改，与旧的“读写 WebDAV
 *   含删除”“网页删除含上传”一致）。`dav-write` 折算到删除，旧 WebDAV 读写账号的
 *   删除能力不丢；`web-manage` 是兼容别名，同样折到删除。
 */
export type Permission = 'read' | 'write' | 'overwrite' | 'delete'

/**
 * `POST /api/dialog/pick` 的请求体。
 */
export interface PickRequest {
  /**
   * 对话框初始目录（本机路径）。
   */
  dir?: string | null
  /**
   * `"files"`（选文件）或 `"folder"`（选文件夹）。
   */
  kind: string
  /**
   * 仅 `kind == "files"` 时有意义：允许一次选多个文件；缺省 false。
   */
  multiple?: boolean
  /**
   * 对话框标题。
   */
  title?: string | null
}

/**
 * `POST /api/dialog/pick` 的响应：所选的本机路径。
 */
export interface PickResult {
  /**
   * 选中的路径（原样的本机路径）；用户取消时为空数组。
   */
  paths: string[]
}

/**
 * 清单里的一个文件：相对路径（即 multipart 的 `filename`）、浏览器给出的大小，
 * 以及可选的内容 SHA-256（64 位十六进制，begin 时统一按小写存）。
 *
 * 带哈希的文件走流式直传（`stream_field`）：不落盘、不占暂存额度，云端秒传时
 * 库不读输入；没带哈希的走落盘暂存的旧路径，行为不变。
 */
export interface PlannedFile {
  name: string
  sha256?: string | null
  size: number
}

/**
 * `POST /api/recycle/restore`、`POST /api/recycle/delete` 的请求体。
 */
export interface RecycleIdsRequest {
  /**
   * 要操作的回收站条目 id（非空，一次最多 100 个）。
   */
  ids: string[]
}

/**
 * 回收站条目（`GET /api/recycle` 的 `items` 元素）。云端可能保留多个同名条目。
 */
export interface RecycleItem {
  /**
   * 同一账号下用于还原或彻底删除的条目标识。
   */
  id: string
  /**
   * 是否目录。
   */
  is_dir: boolean
  /**
   * 条目名称，不含原路径。
   */
  name: string
  /**
   * 剩余保留天数；云端没给时为 null。
   */
  remaining_days: number | null
  /**
   * 文件大小（字节）；云端没给时按 0。
   */
  size: number
  /**
   * 移入回收站的时间（东八区墙钟，与目录列表的 `modified` 同一格式）。
   */
  trashed_at: string
}

/**
 * `GET /api/recycle` 的响应：回收站的一页（游标翻页）。
 */
export interface RecycleList {
  /**
   * 本页条目。
   */
  items: RecycleItem[]
  /**
   * 原样传给下一次查询的游标；已到末页时为 null。
   */
  next_cursor: string | null
}

/**
 * `POST /api/recycle/restore`、`POST /api/recycle/delete` 的响应：
 * 操作同步完成，`task_id` 恒为 null（形态与传输类响应保持一致）。
 */
export interface RecycleMutationResult {
  ok: boolean
  task_id: string | null
}

/**
 * `PUT /api/system/remote` 的请求体。**整份替换**：省略 `enabled` 就是关闭、省略
 * 白名单就是清空，所以要改就四项一起发。
 *
 * `password` 是例外：省略 / null / 空串 = 不改密码；非空 = 设置新密码。
 * 两道开关合成一道后，请求体里多出来的旧字段 `listen` 由 serde 忽略。
 */
export interface RemoteSettingsRequest {
  /**
   * 允许连接的域名（经反向代理 / 穿透时用，请求的 Host 必须在表里）。
   */
  allowed_hosts?: string[]
  /**
   * 允许连接的来源：单个 IP 地址或 CIDR（如 `192.168.1.0/24`）。
   */
  allowed_ips?: string[]
  /**
   * 允许远程连接；开启要求已设置密码且白名单非空。
   */
  enabled?: boolean
  /**
   * 新密码；省略 / null / 空串 = 不改。
   */
  password?: string | null
}

/**
 * `GET` / `PUT /api/system/remote` 的响应：当前设置（不回密码本身，只回
 * 是否已设置）。
 */
export interface RemoteStatus {
  allowed_hosts: string[]
  allowed_ips: string[]
  enabled: boolean
  password_set: boolean
}

export interface RenameRequest {
  /**
   * 新名字已被别的文件占用时放行；涉及目录的冲突照旧报错。缺省 false。
   */
  force?: boolean
  source: string
  target_name: string
}

/**
 * 单次运行结果状态（`skipped` = 未执行，原因见 `message`）。
 */
export type RunStatus = 'ok' | 'partial' | 'failed' | 'skipped'

/**
 * 运行触发方式。
 */
export type RunTrigger = 'manual' | 'schedule' | 'watch'

/**
 * `/api/auth/status` 里 `session` 字段的形态：会话的种类 / 名字 / 根文件夹 / 权限。
 */
export interface SessionInfo {
  /**
   * 会话的种类：本机 / 主人 / 账号。
   */
  kind: SessionKind
  /**
   * 账号会话的账号名；本机 / 主人会话为 null。
   */
  name: string | null
  /**
   * 补齐隐含项之后的权限集合（本机 / 主人 = 全部）。
   */
  permissions: Permission[]
  /**
   * 可见范围的顶：本机 / 主人是 `/`，账号是它的根文件夹。
   */
  root: string
}

/**
 * 会话种类（`SessionInfo` 的 `kind`）。
 */
export type SessionKind = 'local' | 'owner' | 'account'

/**
 * 同步动作计划传输的原因（`new` / `changed` / `verify`）。
 */
export type SyncChange = 'new' | 'changed' | 'verify'

/**
 * 同步方向：`upload` = 本地 → 云端；`download` = 云端 → 本地。
 */
export type SyncDirection = 'upload' | 'download'

export interface SyncExecuteRequest {
  plan_id: string
}

/**
 * 同步选项（`SyncPlanRequest.options`），全部可省略。
 */
export interface SyncOptionsRequest {
  /**
   * 删除目标端里来源端没有的条目；缺省 false。
   */
  delete?: boolean
  /**
   * 执行这份计划时只列出动作、不实际传输；缺省 false。
   */
  dry_run?: boolean
  /**
   * 不同步的相对路径模式（如 `*.tmp`）。
   */
  exclude?: string[]
  /**
   * 同时传输的文件数（1 ~ 32）；省略按 32，启用 `verify` 时固定为 1。
   */
  jobs?: number | null
  /**
   * 连子目录一起同步；缺省 false。
   */
  recursive?: boolean
  /**
   * 比对并修复目标端的文件内容，仅支持本地 → 云端；缺省 false。
   */
  verify?: boolean
}

/**
 * `POST /api/sync/plan`、`POST /api/sync/tasks/{id}/preview` 的响应：同步计划。
 */
export interface SyncPlan {
  /**
   * 计划包含的动作。
   */
  actions: SyncPlanAction[]
  /**
   * 交给 `POST /api/sync/execute`（或 `POST /api/sync/tasks/{id}/execute`）执行的计划 id。
   */
  plan_id: string
}

/**
 * 同步计划里的一条动作（`POST /api/sync/plan`、`POST /api/sync/tasks/{id}/preview`
 * 响应 `actions` 的元素，`action` 字段判别类型）。
 */
export type SyncPlanAction =
  | {
      action: 'upload'
      /**
       * 计划传输的原因。
       */
      change: SyncChange
      /**
       * 相对同步根目录的路径。
       */
      path: string
      /**
       * 源文件字节数。
       */
      size: number
    }
  | {
      action: 'download'
      /**
       * 计划传输的原因。
       */
      change: SyncChange
      /**
       * 相对同步根目录的路径。
       */
      path: string
      /**
       * 源文件字节数。
       */
      size: number
    }
  | {
      action: 'create_dir'
      /**
       * 相对同步根目录的路径。
       */
      path: string
      /**
       * 在哪一端创建。
       */
      target: SyncTarget
    }
  | {
      action: 'delete'
      /**
       * 相对同步根目录的路径。
       */
      path: string
      /**
       * 删除哪一端的条目。
       */
      target: SyncTarget
    }
  | {
      action: 'skip'
      /**
       * 相对同步根目录的路径。
       */
      path: string
    }
  | {
      action: 'conflict'
      /**
       * 相对同步根目录的路径。
       */
      path: string
      /**
       * 冲突说明。
       */
      reason: string
    }
  | {
      action: 'unknown'
    }

export interface SyncPlanRequest {
  dest: EndpointRequest
  options?: SyncOptionsRequest
  source: EndpointRequest
}

/**
 * 单条同步运行失败明细（执行阶段按文件记录）。
 */
export interface SyncRunFailure {
  /**
   * 失败原因。
   */
  error: string
  /**
   * 相对于同步根目录的路径。
   */
  path: string
  /**
   * 已发生的重试次数。
   */
  retries: number
}

/**
 * `GET /api/sync/tasks/{id}/runs` 的响应：该任务最近若干次运行（新 → 旧）。
 */
export interface SyncRunList {
  runs: SyncRunRecord[]
}

/**
 * 一次同步任务运行的历史记录（`GET /api/sync/tasks/{id}/runs`）。
 */
export interface SyncRunRecord {
  /**
   * 运行结束时刻（本地时区 ISO 8601，秒精度）。
   */
  at: string
  /**
   * 运行时的云端目录快照。
   */
  cloud_dir: string
  deleted: number
  direction: SyncDirection
  downloaded: number
  /**
   * 本次运行耗时（毫秒）。
   */
  duration_ms: number
  failed: number
  /**
   * 逐文件失败明细；只有执行阶段能给出。
   */
  failures: SyncRunFailure[]
  /**
   * 自增主键。
   */
  id: number
  /**
   * 运行时的本地目录快照。
   */
  local_dir: string
  /**
   * 失败 / 部分失败的原因；成功时 null。
   */
  message: string | null
  skipped: number
  status: RunStatus
  task_id: string
  /**
   * 运行时的任务名（任务后来改名 / 删除，历史仍按当时的名字展示）。
   */
  task_name: string
  trigger: RunTrigger
  uploaded: number
}

/**
 * 单次运行的结果摘要（`SyncRunSummary` 契约）。
 */
export interface SyncRunSummary {
  at: string
  deleted: number
  downloaded: number
  failed: number
  message: string | null
  skipped: number
  status: RunStatus
  trigger: RunTrigger
  uploaded: number
}

/**
 * 计划配置的宽 DTO（请求形态：`{"type": ...}` + 可选 `minutes` / `time`）。
 *
 * 用宽类型接收、由后端校验（`parse_schedule`），不让 serde 层直接拒绝——那样
 * 会回不带 JSON 错误体的 422。`type` 现在是任意字符串，合法的组合只有三种：
 * `manual`（不带 `minutes` / `time`）、`interval`（带 `minutes`，≥ 5）、
 * `daily`（带 `time`，`HH:MM`）；其余回 400。只作为请求侧的形态，任务视图里
 * 给的是精确形态 `SyncScheduleView`。
 */
export interface SyncScheduleRequest {
  minutes?: number | null
  time?: string | null
  type?: string
}

/**
 * 任务视图里的计划配置（已校验后的精确形态，`type` 字段判别）。
 *
 * 请求侧是宽类型 `SyncScheduleRequest`（宽容解析、后端校验）；响应侧给前端可判别联合。
 */
export type SyncScheduleView =
  | {
      type: 'manual'
    }
  | {
      /**
       * 间隔分钟数（≥ 5）。
       */
      minutes: number
      type: 'interval'
    }
  | {
      /**
       * 本地钟面时间，`HH:MM`。
       */
      time: string
      type: 'daily'
    }

/**
 * 同步动作作用的一端（`local` / `cloud`）。
 */
export type SyncTarget = 'local' | 'cloud'

/**
 * 任务定义（`POST /api/sync/tasks` 的请求体；`PUT /api/sync/tasks/{id}` 整份替换，
 * 可省略的字段省略即取缺省值；`sync-tasks.toml` 里按字段平铺持久化）。
 */
export interface SyncTaskDef {
  /**
   * 云端文件夹；不能为空。
   */
  cloud_dir?: string
  /**
   * 镜像删除：删掉目标端里来源端没有的条目，目标端不能是根。只有手动运行会删，
   * 定时与监控触发的运行永不删除。缺省 false。
   */
  delete?: boolean
  direction: SyncDirection
  /**
   * 不同步的相对路径模式（如 `*.tmp`）。
   */
  exclude?: string[]
  /**
   * 本机文件夹；不能为空。
   */
  local_dir?: string
  /**
   * 任务名；省略或为空时按来源文件夹名生成。
   */
  name?: string
  /**
   * 连子目录一起同步；缺省 true。
   */
  recursive?: boolean
  /**
   * 计划配置；缺省手动。
   */
  schedule?: SyncScheduleRequest
  /**
   * 监控本机文件夹，有变化就上传；仅 upload 方向可用。缺省 false。
   */
  watch?: boolean
}

/**
 * `GET /api/sync/tasks` 的响应：全部任务视图。
 */
export interface SyncTaskList {
  /**
   * 所有已保存的任务（按保存顺序）。
   */
  tasks: SyncTaskView[]
}

/**
 * `POST /api/sync/tasks/update` 的请求体：`id` 定位任务，其余字段是整份新定义。
 */
export interface SyncTaskUpdateRequest {
  /**
   * 云端文件夹；不能为空。
   */
  cloud_dir?: string
  /**
   * 镜像删除：删掉目标端里来源端没有的条目，目标端不能是根。只有手动运行会删，
   * 定时与监控触发的运行永不删除。缺省 false。
   */
  delete?: boolean
  direction: SyncDirection
  /**
   * 不同步的相对路径模式（如 `*.tmp`）。
   */
  exclude?: string[]
  /**
   * 要更新的任务 id。
   */
  id: string
  /**
   * 本机文件夹；不能为空。
   */
  local_dir?: string
  /**
   * 任务名；省略或为空时按来源文件夹名生成。
   */
  name?: string
  /**
   * 连子目录一起同步；缺省 true。
   */
  recursive?: boolean
  /**
   * 计划配置；缺省手动。
   */
  schedule?: SyncScheduleRequest
  /**
   * 监控本机文件夹，有变化就上传；仅 upload 方向可用。缺省 false。
   */
  watch?: boolean
}

/**
 * 任务视图（`GET /api/sync/tasks`、`POST /api/sync/tasks`、`PUT /api/sync/tasks/{id}`
 * 响应里 `task` 字段的形态）：定义字段平铺 + 运行态字段。
 */
export interface SyncTaskView {
  cloud_dir: string
  /**
   * 创建时刻（本地时区 ISO 8601，秒精度）。
   */
  created_at: string
  delete: boolean
  direction: SyncDirection
  exclude: string[]
  id: string
  /**
   * 最近一次失败 / 部分失败的原因；成功或从未运行时为 null。
   */
  last_error: string | null
  /**
   * 最近一次运行的结果；从未运行时为 null。
   */
  last_run: SyncRunSummary | null
  local_dir: string
  name: string
  /**
   * 下一次定时执行时刻（本地时区 ISO 8601，秒精度）；manual 计划为 null。
   */
  next_run: string | null
  recursive: boolean
  /**
   * 当前运行的传输任务 id（进度走 SSE）；未运行时为 null。
   */
  run_task_id: string | null
  /**
   * 是否正在运行。
   */
  running: boolean
  schedule: SyncScheduleView
  watch: boolean
}

/**
 * `POST /api/sync/tasks`、`PUT /api/sync/tasks/{id}` 的响应：新建 / 更新后的任务视图。
 */
export interface SyncTaskViewResult {
  task: SyncTaskView
}

/**
 * `GET /api/system/info` 的响应：版本 / 端口 / 目录 / 凭据状态 / 桌面集成状态。
 */
export interface SystemInfo {
  /**
   * 登录的 139 账号；未登录时为 null。
   */
  account: string | null
  /**
   * 是否已安装为应用（PWA）。
   */
  app_installed: boolean
  /**
   * 本机访问入口（`http://127.0.0.1:<port>`）。
   */
  base_url: string
  cache_dir: string
  config_dir: string
  /**
   * 缩略图代理的总开关（设置项，截图 / 缩略图接口都看它）。
   */
  enable_thumbs: boolean
  /**
   * 日志文件路径；无法写日志时为 null。
   */
  log_path: string | null
  /**
   * 139 凭据是否已配置且可用。
   */
  logged_in: boolean
  /**
   * 恒为 `Cirrus`。
   */
  name: string
  /**
   * 本次实际监听的端口（首选端口被占用时自动 +1 过的最终值）。
   */
  port: number
  /**
   * 托盘图标是否已创建（当前平台不支持时为 false）。
   */
  tray: boolean
  version: string
}

/**
 * `GET /api/system/settings` 的响应：启动相关的应用设置（落在 config.toml）。
 */
export interface SystemSettings {
  /**
   * 启动后打开窗口（命令行 `--hidden` 可临时关闭）。
   */
  auto_open: boolean
  /**
   * 登录系统时自动启动到托盘；只有托盘可用（`/api/system/info` 的 `tray`）时可开启。
   */
  autostart: boolean
}

/**
 * `PUT /api/system/settings` 的请求体：两个字段都可省略，省略按 false 处理。
 */
export interface SystemSettingsRequest {
  auto_open?: boolean
  autostart?: boolean
}

/**
 * `POST /api/downloads`（登记浏览器保存的目录下发任务）的响应。
 */
export interface TaskIdResult {
  /**
   * 新建传输任务的 id，可凭它取流（`GET /api/downloads/{id}`）或取消。
   */
  task_id: string
}

/**
 * 任务类型。
 */
export type TransferKind = 'upload' | 'download' | 'sync'

/**
 * `GET /api/transfers` 的响应：任务快照数组（按创建时间升序）。
 */
export type TransferList = TransferView[]

/**
 * 任务状态。
 */
export type TransferStatus = 'pending' | 'running' | 'finished' | 'failed' | 'cancelled'

/**
 * 传输任务的 JSON 快照：`GET /api/transfers` 的元素，也是 `GET /api/events`
 * 每条 `transfer` 事件的数据（REST 与 SSE 共用同一形状）。
 */
export interface TransferView {
  /**
   * 已确认的字节数（不是布尔；不经确认链路的任务恒为 0）。
   */
  confirmed: number
  /**
   * 创建时刻（Unix 毫秒）。
   */
  createdAt: number
  /**
   * 失败原因；非失败状态为 null。
   */
  error: string | null
  id: string
  kind: TransferKind
  /**
   * 任务名（如「上传 3 个文件」）。
   */
  name: string
  /**
   * 成功收尾时的备注（见 `Transfer::set_note`）；失败原因走 `error`。
   */
  note: string | null
  /**
   * 已传字节。
   */
  processed: number
  status: TransferStatus
  /**
   * 位置说明：上传是云端目录，下载是云端路径（浏览器保存）或本机目录（落盘），
   * 同步是「源 → 目标」。
   */
  target: string
  /**
   * 总量（字节）；还没算出来时为 0。
   */
  total: number
}

/**
 * `PUT /api/system/webdav` 的请求体。请求里多出来的旧字段（public / port /
 * username / password / read_only / users）由 serde 忽略。
 */
export interface WebdavSettingsRequest {
  enabled?: boolean
}

/**
 * `GET` / `PUT /api/system/webdav` 的响应：服务开关的当前状态。
 */
export interface WebdavStatus {
  enabled: boolean
}
