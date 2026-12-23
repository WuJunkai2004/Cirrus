/* 接口契约的前端类型：由 Rust 类型生成，不要手改。
 * 来源：crates/cirrus/src/api/contract.rs（进契约的类型）→ contract.schema.json → 本文件。
 * 重新生成：npm --prefix frontend run gen:api
 */

/**
 * 所有错误响应的统一形态（`{code, message}`，见 `crate::error::ApiError`）。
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

/**
 * `POST /api/recycle/restore`、`POST /api/recycle/delete` 的请求体。
 */
export interface RecycleIdsDto {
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
export interface SystemSettingsDto {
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
