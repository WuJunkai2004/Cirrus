//! `sync_tasks` 域的接口形态：任务定义、任务视图与各动作的请求 / 响应。
//!
//! 领域枚举 / 结构（`SyncDirection` / `SyncTaskDef` / `SyncTaskView` 等）放这里，
//! 校验与调度逻辑在 `crate::service::sync_tasks`；契约从这里取类型。

use serde::{Deserialize, Serialize};

/// 同步方向：`upload` = 本地 → 云端；`download` = 云端 → 本地。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SyncDirection {
    Upload,
    Download,
}

/// 计划配置的宽 DTO（请求形态：`{"type": ...}` + 可选 `minutes` / `time`）。
///
/// 用宽类型接收、由后端校验（`parse_schedule`），不让 serde 层直接拒绝——那样
/// 会回不带 JSON 错误体的 422。`type` 现在是任意字符串，合法的组合只有三种：
/// `manual`（不带 `minutes` / `time`）、`interval`（带 `minutes`，≥ 5）、
/// `daily`（带 `time`，`HH:MM`）；其余回 400。只作为请求侧的形态，任务视图里
/// 给的是精确形态 `SyncScheduleView`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SyncScheduleRequest {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
}

impl Default for SyncScheduleRequest {
    /// 缺省是手动计划（与 `SyncTaskDef` 的 `default_schedule` 一致）。
    fn default() -> Self {
        Self {
            kind: "manual".into(),
            minutes: None,
            time: None,
        }
    }
}

/// 任务视图里的计划配置（已校验后的精确形态，`type` 字段判别）。
///
/// 请求侧是宽类型 `SyncScheduleRequest`（宽容解析、后端校验）；响应侧给前端可判别联合。
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SyncScheduleView {
    /// 手动触发，不排程。
    Manual,
    /// 每隔 `minutes` 分钟一次。
    Interval {
        /// 间隔分钟数（≥ 5）。
        minutes: u32,
    },
    /// 每天固定时刻一次。
    Daily {
        /// 本地钟面时间，`HH:MM`。
        time: String,
    },
}

/// 任务定义（`POST /api/sync/tasks` 的请求体；`PUT /api/sync/tasks/{id}` 整份替换，
/// 可省略的字段省略即取缺省值；`sync-tasks.toml` 里按字段平铺持久化）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SyncTaskDef {
    /// 任务名；省略或为空时按来源文件夹名生成。
    #[serde(default)]
    pub name: String,
    pub direction: SyncDirection,
    /// 本机文件夹；不能为空。
    #[serde(default)]
    pub local_dir: String,
    /// 云端文件夹；不能为空。
    #[serde(default)]
    pub cloud_dir: String,
    /// 连子目录一起同步；缺省 true。
    #[serde(default = "default_true")]
    pub recursive: bool,
    /// 镜像删除：删掉目标端里来源端没有的条目，目标端不能是根。只有手动运行会删，
    /// 定时与监控触发的运行永不删除。缺省 false。
    #[serde(default)]
    pub delete: bool,
    /// 不同步的相对路径模式（如 `*.tmp`）。
    #[serde(default)]
    pub exclude: Vec<String>,
    /// 计划配置；缺省手动。
    #[serde(default = "default_schedule")]
    pub schedule: SyncScheduleRequest,
    /// 监控本机文件夹，有变化就上传；仅 upload 方向可用。缺省 false。
    #[serde(default)]
    pub watch: bool,
}

fn default_true() -> bool {
    true
}

fn default_schedule() -> SyncScheduleRequest {
    SyncScheduleRequest {
        kind: "manual".into(),
        minutes: None,
        time: None,
    }
}

/// 运行触发方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RunTrigger {
    Manual,
    Schedule,
    Watch,
}

/// 单次运行结果状态（`skipped` = 未执行，原因见 `message`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Ok,
    Partial,
    Failed,
    Skipped,
}

/// 单次运行的结果摘要（`SyncRunSummary` 契约）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SyncRunSummary {
    pub at: String,
    pub trigger: RunTrigger,
    pub status: RunStatus,
    pub message: Option<String>,
    pub uploaded: u64,
    pub downloaded: u64,
    pub deleted: u64,
    pub failed: u64,
    pub skipped: u64,
}

/// 单条同步运行失败明细（执行阶段按文件记录）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SyncRunFailure {
    /// 相对于同步根目录的路径。
    pub path: String,
    /// 失败原因。
    pub error: String,
    /// 已发生的重试次数。
    pub retries: u32,
}

/// 一次同步任务运行的历史记录（`GET /api/sync/tasks/{id}/runs`）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SyncRunRecord {
    /// 自增主键。
    pub id: i64,
    pub task_id: String,
    /// 运行时的任务名（任务后来改名 / 删除，历史仍按当时的名字展示）。
    pub task_name: String,
    pub direction: SyncDirection,
    /// 运行时的本地目录快照。
    pub local_dir: String,
    /// 运行时的云端目录快照。
    pub cloud_dir: String,
    pub trigger: RunTrigger,
    pub status: RunStatus,
    /// 运行结束时刻（本地时区 ISO 8601，秒精度）。
    pub at: String,
    /// 本次运行耗时（毫秒）。
    pub duration_ms: u64,
    /// 失败 / 部分失败的原因；成功时 null。
    pub message: Option<String>,
    pub uploaded: u64,
    pub downloaded: u64,
    pub deleted: u64,
    pub failed: u64,
    pub skipped: u64,
    /// 逐文件失败明细；只有执行阶段能给出。
    pub failures: Vec<SyncRunFailure>,
}

/// `GET /api/sync/tasks/{id}/runs` 的响应：该任务最近若干次运行（新 → 旧）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SyncRunList {
    pub runs: Vec<SyncRunRecord>,
}

/// 任务视图（`GET /api/sync/tasks`、`POST /api/sync/tasks`、`PUT /api/sync/tasks/{id}`
/// 响应里 `task` 字段的形态）：定义字段平铺 + 运行态字段。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SyncTaskView {
    pub id: String,
    pub name: String,
    pub direction: SyncDirection,
    pub local_dir: String,
    pub cloud_dir: String,
    pub recursive: bool,
    pub delete: bool,
    pub exclude: Vec<String>,
    pub schedule: SyncScheduleView,
    pub watch: bool,
    /// 创建时刻（本地时区 ISO 8601，秒精度）。
    pub created_at: String,
    /// 是否正在运行。
    pub running: bool,
    /// 当前运行的传输任务 id（进度走 SSE）；未运行时为 null。
    pub run_task_id: Option<String>,
    /// 最近一次运行的结果；从未运行时为 null。
    pub last_run: Option<SyncRunSummary>,
    /// 下一次定时执行时刻（本地时区 ISO 8601，秒精度）；manual 计划为 null。
    pub next_run: Option<String>,
    /// 最近一次失败 / 部分失败的原因；成功或从未运行时为 null。
    pub last_error: Option<String>,
}

/// `GET /api/sync/tasks` 的响应：全部任务视图。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SyncTaskList {
    /// 所有已保存的任务（按保存顺序）。
    pub tasks: Vec<SyncTaskView>,
}

/// `POST /api/sync/tasks`、`PUT /api/sync/tasks/{id}` 的响应：新建 / 更新后的任务视图。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SyncTaskViewResult {
    pub task: SyncTaskView,
}

/// `POST /api/sync/tasks/update` 的请求体：`id` 定位任务，其余字段是整份新定义。
#[derive(Deserialize, schemars::JsonSchema)]
pub struct SyncTaskUpdateRequest {
    /// 要更新的任务 id。
    pub id: String,
    #[serde(flatten)]
    pub def: SyncTaskDef,
}

/// `POST /api/sync/tasks/execute` 的请求体：任务 id + 此前预览得到的 plan id。
#[derive(Deserialize, schemars::JsonSchema)]
pub struct ExecuteRequest {
    pub id: String,
    pub plan_id: String,
}
