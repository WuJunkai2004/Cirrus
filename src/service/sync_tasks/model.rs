//! 同步任务的类型与纯逻辑：定义校验（含安全护栏 4）、计划时刻计算、来源计数。
//!
//! 校验、`next_run` 计算、来源计数等都是可脱网单测的纯函数；
//! 依赖 tokio / 云端的执行链路在 [`super::run`]。

use std::path::Path;

pub use crate::schema::sync_tasks::{
    RunStatus, RunTrigger, SyncDirection, SyncRunSummary, SyncScheduleRequest, SyncScheduleView,
    SyncTaskDef, SyncTaskView,
};
use chrono::{
    DateTime, Duration as ChronoDuration, Local, NaiveDateTime, NaiveTime, SecondsFormat,
};
use uuid::Uuid;

use crate::utils;

/// 已校验的计划配置。
#[derive(Debug, Clone, PartialEq)]
pub enum SyncSchedule {
    Manual,
    Interval { minutes: u32 },
    Daily { time: NaiveTime },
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
#[path = "../../../test/service/sync_tasks/model.rs"]
mod tests;
