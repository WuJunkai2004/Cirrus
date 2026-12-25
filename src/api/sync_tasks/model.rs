//! 同步任务的类型与纯逻辑：定义校验（含安全护栏 4）、计划时刻计算、来源计数。
//!
//! 校验、`next_run` 计算、来源计数等都是可脱网单测的纯函数；
//! 依赖 tokio / 云端的执行链路在 [`super::run`]。

use std::path::Path;

use chrono::{
    DateTime, Duration as ChronoDuration, Local, NaiveDateTime, NaiveTime, SecondsFormat,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::utils;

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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct SyncScheduleRequest {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
}

/// 已校验的计划配置。
#[derive(Debug, Clone, PartialEq)]
pub enum SyncSchedule {
    Manual,
    Interval { minutes: u32 },
    Daily { time: NaiveTime },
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

impl SyncSchedule {
    pub fn is_manual(&self) -> bool {
        matches!(self, Self::Manual)
    }

    fn to_dto(&self) -> SyncScheduleRequest {
        match self {
            Self::Manual => SyncScheduleRequest {
                kind: "manual".into(),
                minutes: None,
                time: None,
            },
            Self::Interval { minutes } => SyncScheduleRequest {
                kind: "interval".into(),
                minutes: Some(i64::from(*minutes)),
                time: None,
            },
            Self::Daily { time } => SyncScheduleRequest {
                kind: "daily".into(),
                minutes: None,
                time: Some(time.format("%H:%M").to_string()),
            },
        }
    }

    /// 视图里的精确形态（序列化结果与 [`SyncSchedule::to_dto`] 的 JSON 一致）。
    fn to_view(&self) -> SyncScheduleView {
        match self {
            Self::Manual => SyncScheduleView::Manual,
            Self::Interval { minutes } => SyncScheduleView::Interval { minutes: *minutes },
            Self::Daily { time } => SyncScheduleView::Daily {
                time: time.format("%H:%M").to_string(),
            },
        }
    }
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

/// 一个已保存的任务：定义 + 运行态结果。
///
/// `next_run` 不落盘：重启后按当前计划与当前时间重算。
#[derive(Debug, Clone)]
pub struct SyncTask {
    pub id: Uuid,
    pub created_at: DateTime<Local>,
    pub def: SyncTaskDef,
    pub last_run: Option<SyncRunSummary>,
    pub next_run: Option<DateTime<Local>>,
    pub last_error: Option<String>,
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

impl SyncTask {
    /// 前端视图（`task` 字段的形态，见 [`SyncTaskView`]）。
    /// `run_task_id` 是当前运行的传输任务 id（进度走 SSE），未运行时为 `null`。
    /// `schedule` 走已校验的精确形态：保存过的任务定义都已通过
    /// [`parse_schedule`]（toml 里手改成非法值时按 manual 呈现）。
    pub fn to_view(&self, running: bool, run_task_id: Option<String>) -> SyncTaskView {
        SyncTaskView {
            id: self.id.to_string(),
            name: self.def.name.clone(),
            direction: self.def.direction,
            local_dir: self.def.local_dir.clone(),
            cloud_dir: self.def.cloud_dir.clone(),
            recursive: self.def.recursive,
            delete: self.def.delete,
            exclude: self.def.exclude.clone(),
            schedule: self.schedule().to_view(),
            watch: self.def.watch,
            created_at: iso_of(self.created_at),
            running,
            run_task_id,
            last_run: self.last_run.clone(),
            next_run: self.next_run.as_ref().map(|t| iso_of(*t)),
            last_error: self.last_error.clone(),
        }
    }

    /// 已解析的计划配置（保存时已校验，解析失败按 manual 处理）。
    pub fn schedule(&self) -> SyncSchedule {
        parse_schedule(&self.def.schedule).unwrap_or(SyncSchedule::Manual)
    }
}

/// 校验并规整任务定义；`Err` 的信息面向用户（映射为 400）。
pub fn validate_def(dto: SyncTaskDef) -> Result<SyncTaskDef, String> {
    let local_dir = dto.local_dir.trim().to_string();
    let cloud_dir = dto.cloud_dir.trim().to_string();
    if local_dir.is_empty() {
        return Err("local_dir 不能为空".into());
    }
    if cloud_dir.is_empty() {
        return Err("cloud_dir 不能为空".into());
    }
    // 安全护栏 4：delete 的目标端绝不允许是根 —— 等于用来源镜像清空整个云盘 / 整块盘。
    if dto.delete && dto.direction == SyncDirection::Upload && cloud_dir == "/" {
        return Err("upload 方向启用 delete 时 cloud_dir 不能为根目录 /".into());
    }
    if dto.delete && dto.direction == SyncDirection::Download && is_local_root(&local_dir) {
        return Err("download 方向启用 delete 时 local_dir 不能为盘符根或文件系统根".into());
    }
    if dto.watch && dto.direction != SyncDirection::Upload {
        return Err("watch 仅支持 upload 方向".into());
    }
    let schedule = parse_schedule(&dto.schedule)?;
    let name = match dto.name.trim() {
        "" => default_name(dto.direction, &local_dir, &cloud_dir),
        trimmed => trimmed.to_string(),
    };
    Ok(SyncTaskDef {
        name,
        direction: dto.direction,
        local_dir,
        cloud_dir,
        recursive: dto.recursive,
        delete: dto.delete,
        exclude: dto
            .exclude
            .iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        schedule: schedule.to_dto(),
        watch: dto.watch,
    })
}

/// 名称为空时按来源文件夹名生成（upload 取本地文件夹名，download 取云端文件夹名）。
pub fn default_name(direction: SyncDirection, local_dir: &str, cloud_dir: &str) -> String {
    let source = match direction {
        SyncDirection::Upload => Path::new(local_dir)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string(),
        SyncDirection::Download => utils::basename_of(cloud_dir),
    };
    if source.is_empty() {
        "同步任务".into()
    } else {
        source
    }
}

/// 解析计划配置；错误信息面向用户（映射为 400）。
pub fn parse_schedule(dto: &SyncScheduleRequest) -> Result<SyncSchedule, String> {
    match dto.kind.as_str() {
        "manual" => Ok(SyncSchedule::Manual),
        "interval" => {
            let minutes = dto.minutes.ok_or("interval 计划缺少 minutes")?;
            if minutes < 5 {
                return Err("interval.minutes 不能小于 5".into());
            }
            Ok(SyncSchedule::Interval {
                minutes: minutes.clamp(5, u32::MAX as i64) as u32,
            })
        }
        "daily" => {
            let time = dto.time.as_deref().ok_or("daily 计划缺少 time")?;
            let time = parse_daily_time(time).ok_or("daily.time 应为 HH:MM（例如 08:30）")?;
            Ok(SyncSchedule::Daily { time })
        }
        other => Err(format!("未知的计划类型：{other}")),
    }
}

/// 严格解析 `HH:MM`（两位小时 + 两位分钟）。
fn parse_daily_time(s: &str) -> Option<NaiveTime> {
    let (h, m) = s.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}

/// 是否为文件系统根 / 盘符根（`/`、`C:\`、UNC 共享根等）：`Path::parent` 为 `None` 即根。
pub fn is_local_root(path: &str) -> bool {
    let trimmed = path.trim();
    !trimmed.is_empty() && Path::new(trimmed).parent().is_none()
}

/// 计划的下一次执行时刻（本地钟面时间，严格晚于 `now`；daily 不补跑错过的时刻）。
pub fn next_run_after(schedule: &SyncSchedule, now: NaiveDateTime) -> Option<NaiveDateTime> {
    match schedule {
        SyncSchedule::Manual => None,
        SyncSchedule::Interval { minutes } => {
            Some(now + ChronoDuration::minutes(i64::from(*minutes)))
        }
        SyncSchedule::Daily { time } => {
            let mut candidate = now.date().and_time(*time);
            if candidate <= now {
                candidate += ChronoDuration::days(1);
            }
            Some(candidate)
        }
    }
}

/// 本地钟面时间 → 带时区的时刻（DST 歧义取较早解，理论上极少遇到）。
pub fn to_local(naive: NaiveDateTime) -> DateTime<Local> {
    use chrono::TimeZone;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .unwrap_or_else(Local::now)
}

pub fn now_naive() -> NaiveDateTime {
    Local::now().naive_local()
}

pub fn now_iso() -> String {
    iso_of(Local::now())
}

pub fn iso_of(t: DateTime<Local>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// 解析 ISO 时间（`sync-tasks.toml` 里持久化的 `created_at`）。
pub fn parse_iso(s: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Local))
}

/// 统计本地目录下的文件总数（递归、忽略 exclude）。
///
/// 仅用于「来源是否为空」的安全判定（护栏 2）：任何读取失败都返回
/// `Err` —— 无法确认为非空时宁可不删。
pub fn count_local_files(root: &str) -> std::io::Result<usize> {
    let mut count = 0usize;
    for entry in walkdir::WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(|e| std::io::Error::other(e.to_string()))?;
        if entry.file_type().is_file() {
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn def(direction: SyncDirection) -> SyncTaskDef {
        SyncTaskDef {
            name: String::new(),
            direction,
            local_dir: "C:/data/照片".into(),
            cloud_dir: "/备份/照片".into(),
            recursive: true,
            delete: false,
            exclude: Vec::new(),
            schedule: default_schedule(),
            watch: false,
        }
    }

    #[test]
    fn validate_rejects_empty_dirs() {
        let mut d = def(SyncDirection::Upload);
        d.local_dir = "  ".into();
        assert!(validate_def(d.clone()).is_err());
        d.local_dir = "C:/x".into();
        d.cloud_dir = "".into();
        assert!(validate_def(d).is_err());
    }

    /// 护栏 4：upload + delete 不允许镜像到云盘根目录。
    #[test]
    fn validate_rejects_delete_on_cloud_root() {
        let mut d = def(SyncDirection::Upload);
        d.delete = true;
        d.cloud_dir = "/".into();
        assert!(validate_def(d.clone()).is_err());
        d.cloud_dir = "/备份".into();
        assert!(validate_def(d).is_ok());
    }

    /// 护栏 4：download + delete 不允许以盘符根 / 文件系统根为目标。
    #[test]
    fn validate_rejects_delete_on_local_root() {
        let mut d = def(SyncDirection::Download);
        d.delete = true;
        d.local_dir = "C:\\".into();
        assert!(validate_def(d.clone()).is_err());
        d.local_dir = "/".into();
        assert!(validate_def(d.clone()).is_err());
        d.local_dir = "D:/backup".into();
        assert!(validate_def(d).is_ok());
    }

    /// 护栏 4：根路径判定。
    #[test]
    fn local_root_detection() {
        assert!(is_local_root("/"));
        assert!(is_local_root("C:\\"));
        assert!(is_local_root("C:/"));
        assert!(!is_local_root("C:\\Users\\x"));
        assert!(!is_local_root("/home/x"));
        assert!(!is_local_root(""));
    }

    /// watch 仅 upload 方向。
    #[test]
    fn validate_rejects_watch_on_download() {
        let mut d = def(SyncDirection::Download);
        d.watch = true;
        assert!(validate_def(d).is_err());
    }

    /// 名称缺省按来源文件夹生成。
    #[test]
    fn name_defaults_to_source_folder() {
        let mut d = def(SyncDirection::Upload);
        d.name = " ".into();
        assert_eq!(validate_def(d).unwrap().name, "照片");
        let mut d = def(SyncDirection::Download);
        d.cloud_dir = "/备份/照片".into();
        assert_eq!(validate_def(d).unwrap().name, "照片");
    }

    /// 计划配置校验：interval 下限、daily 时间格式、未知类型、缺省 manual。
    #[test]
    fn schedule_validation() {
        let mut d = def(SyncDirection::Upload);
        d.schedule = SyncScheduleRequest {
            kind: "interval".into(),
            minutes: Some(4),
            time: None,
        };
        assert!(validate_def(d.clone()).is_err());
        d.schedule.minutes = Some(5);
        assert!(matches!(
            parse_schedule(&validate_def(d.clone()).unwrap().schedule),
            Ok(SyncSchedule::Interval { minutes: 5 })
        ));
        d.schedule = SyncScheduleRequest {
            kind: "daily".into(),
            minutes: None,
            time: Some("24:00".into()),
        };
        assert!(validate_def(d.clone()).is_err());
        d.schedule.time = Some("8:30".into());
        assert!(validate_def(d.clone()).is_err());
        d.schedule.time = Some("08:30".into());
        assert!(validate_def(d).is_ok());
        // schedule 字段缺失时默认 manual。
        let json =
            serde_json::json!({"direction": "upload", "local_dir": "C:/x", "cloud_dir": "/x"});
        let parsed: SyncTaskDef = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.schedule.kind, "manual");
    }

    /// next_run 计算：interval / daily / manual。
    #[test]
    fn next_run_computation() {
        let day = |h: u32, m: u32| {
            NaiveDate::from_ymd_opt(2026, 1, 10)
                .unwrap()
                .and_hms_opt(h, m, 0)
                .unwrap()
        };
        let eight = NaiveTime::from_hms_opt(8, 0, 0).unwrap();
        let daily = SyncSchedule::Daily { time: eight };
        // 时刻未到 → 当天。
        assert_eq!(next_run_after(&daily, day(7, 0)), Some(day(8, 0)));
        // 已过 / 恰好到点 → 明天（严格晚于 now，daily 不补跑错过的时刻）。
        assert_eq!(
            next_run_after(&daily, day(9, 0)),
            Some(day(8, 0) + ChronoDuration::days(1))
        );
        assert_eq!(
            next_run_after(&daily, day(8, 0)),
            Some(day(8, 0) + ChronoDuration::days(1))
        );
        let interval = SyncSchedule::Interval { minutes: 10 };
        assert_eq!(next_run_after(&interval, day(7, 0)), Some(day(7, 10)));
        assert_eq!(next_run_after(&SyncSchedule::Manual, day(7, 0)), None);
    }

    /// 护栏 2 的来源计数：非空 / 空目录 / 不存在。
    #[test]
    fn count_local_files_scenarios() {
        let root = std::env::temp_dir().join(format!("cirrus-sync-count-{}", Uuid::new_v4()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.txt"), b"x").unwrap();
        std::fs::write(root.join("sub").join("b.txt"), b"x").unwrap();
        assert_eq!(count_local_files(root.to_str().unwrap()).unwrap(), 2);
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(count_local_files(empty.to_str().unwrap()).unwrap(), 0);
        assert!(count_local_files(root.join("missing").to_str().unwrap()).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 计划配置视图的三种形态锁死（与旧宽 DTO 序列化出的 JSON 完全一致）。
    #[test]
    fn schedule_view_shapes_are_locked() {
        use serde_json::json;
        assert_eq!(
            serde_json::to_value(SyncSchedule::Manual.to_view()).unwrap(),
            json!({"type": "manual"})
        );
        assert_eq!(
            serde_json::to_value(SyncSchedule::Interval { minutes: 30 }.to_view()).unwrap(),
            json!({"type": "interval", "minutes": 30})
        );
        let time = NaiveTime::from_hms_opt(8, 30, 0).unwrap();
        assert_eq!(
            serde_json::to_value(SyncSchedule::Daily { time }.to_view()).unwrap(),
            json!({"type": "daily", "time": "08:30"})
        );
    }

    /// 任务视图的键名、取值与可空性锁死（旧 `to_view` 的 `json!` 形态，样本值互不相同）。
    /// `created_at` / `next_run` 带本地时区偏移，钟面值与格式单独断言。
    #[test]
    fn sync_task_view_shape_is_locked() {
        use serde_json::{Value, json};
        let created = to_local(
            NaiveDate::from_ymd_opt(2026, 1, 2)
                .unwrap()
                .and_hms_opt(8, 30, 0)
                .unwrap(),
        );
        let next = to_local(
            NaiveDate::from_ymd_opt(2026, 1, 3)
                .unwrap()
                .and_hms_opt(9, 40, 0)
                .unwrap(),
        );
        let task = SyncTask {
            id: Uuid::nil(),
            created_at: created,
            def: SyncTaskDef {
                name: "备份照片".into(),
                direction: SyncDirection::Upload,
                local_dir: "C:/data/照片".into(),
                cloud_dir: "/备份/照片".into(),
                recursive: true,
                delete: false,
                exclude: vec!["*.tmp".into()],
                schedule: SyncScheduleRequest {
                    kind: "interval".into(),
                    minutes: Some(30),
                    time: None,
                },
                watch: true,
            },
            last_run: Some(SyncRunSummary {
                at: "2026-01-02T09:00:00+08:00".into(),
                trigger: RunTrigger::Schedule,
                status: RunStatus::Partial,
                message: Some("同步完成，但有 1 项失败".into()),
                uploaded: 3,
                downloaded: 2,
                deleted: 1,
                failed: 1,
                skipped: 4,
            }),
            next_run: Some(next),
            last_error: Some("同步完成，但有 1 项失败".into()),
        };
        let view = task.to_view(true, Some("tr-9".into()));
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            json!({
                "id": "00000000-0000-0000-0000-000000000000",
                "name": "备份照片",
                "direction": "upload",
                "local_dir": "C:/data/照片",
                "cloud_dir": "/备份/照片",
                "recursive": true,
                "delete": false,
                "exclude": ["*.tmp"],
                "schedule": {"type": "interval", "minutes": 30},
                "watch": true,
                "created_at": iso_of(created),
                "running": true,
                "run_task_id": "tr-9",
                "last_run": {
                    "at": "2026-01-02T09:00:00+08:00",
                    "trigger": "schedule",
                    "status": "partial",
                    "message": "同步完成，但有 1 项失败",
                    "uploaded": 3,
                    "downloaded": 2,
                    "deleted": 1,
                    "failed": 1,
                    "skipped": 4,
                },
                "next_run": iso_of(next),
                "last_error": "同步完成，但有 1 项失败",
            })
        );
        // 钟面值与格式（ISO 8601、秒精度）。
        let value = serde_json::to_value(&view).unwrap();
        assert!(
            value["created_at"]
                .as_str()
                .unwrap()
                .starts_with("2026-01-02T08:30:00")
        );
        assert!(
            value["next_run"]
                .as_str()
                .unwrap()
                .starts_with("2026-01-03T09:40:00")
        );

        // 未运行 / 从未跑过：可空键恒在、值为 null（旧 json! 的行为）。
        let idle = SyncTask {
            last_run: None,
            next_run: None,
            last_error: None,
            ..task
        };
        let value = serde_json::to_value(idle.to_view(false, None)).unwrap();
        assert_eq!(value.get("running"), Some(&json!(false)));
        assert_eq!(value.get("run_task_id"), Some(&Value::Null));
        assert_eq!(value.get("last_run"), Some(&Value::Null));
        assert_eq!(value.get("next_run"), Some(&Value::Null));
        assert_eq!(value.get("last_error"), Some(&Value::Null));
    }
}
