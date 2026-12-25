//! 同步任务的持久化（`<config_dir>/sync-tasks.toml`）与运行时任务表。
//!
//! 运行时状态（任务表、监控句柄、预览计划归属）挂在模块级 [`RUNTIME`]
//! 单例上，由 [`init`] 在进程启动时创建；不改 `state.rs`。
//! `[[tasks]]` 记录逐字段平铺（不经 serde flatten），避免 toml 与
//! flatten 组合的边角问题。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use chrono::{Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::state::AppState;
use crate::core::transfer::Transfer;

use super::model;
use super::watcher::{self, WatchHandle};

/// `sync-tasks.toml` 文件形状：`[[tasks]]` 数组。
#[derive(Debug, Default, Serialize, Deserialize)]
struct TaskFile {
    #[serde(default)]
    tasks: Vec<TaskRecord>,
}

/// `[[tasks]]` 里的一条记录：任务定义逐字段平铺 + 最近一次运行结果。
#[derive(Debug, Serialize, Deserialize)]
struct TaskRecord {
    id: String,
    created_at: String,
    name: String,
    direction: model::SyncDirection,
    local_dir: String,
    cloud_dir: String,
    recursive: bool,
    delete: bool,
    #[serde(default)]
    exclude: Vec<String>,
    schedule: model::SyncScheduleRequest,
    watch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_run: Option<model::SyncRunSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_error: Option<String>,
}

impl TaskRecord {
    fn from_task(task: &model::SyncTask) -> Self {
        let def = &task.def;
        Self {
            id: task.id.to_string(),
            created_at: model::iso_of(task.created_at),
            name: def.name.clone(),
            direction: def.direction,
            local_dir: def.local_dir.clone(),
            cloud_dir: def.cloud_dir.clone(),
            recursive: def.recursive,
            delete: def.delete,
            exclude: def.exclude.clone(),
            schedule: def.schedule.clone(),
            watch: def.watch,
            last_run: task.last_run.clone(),
            last_error: task.last_error.clone(),
        }
    }

    fn into_task(self) -> model::SyncTask {
        let def = model::SyncTaskDef {
            name: self.name,
            direction: self.direction,
            local_dir: self.local_dir,
            cloud_dir: self.cloud_dir,
            recursive: self.recursive,
            delete: self.delete,
            exclude: self.exclude,
            schedule: self.schedule,
            watch: self.watch,
        };
        model::SyncTask {
            id: Uuid::parse_str(&self.id).unwrap_or_else(|_| Uuid::new_v4()),
            created_at: model::parse_iso(&self.created_at).unwrap_or_else(Local::now),
            def,
            last_run: self.last_run,
            // next_run 不落盘：由 init 按当前计划与时间重算。
            next_run: None,
            last_error: self.last_error,
        }
    }
}

/// 预览计划的归属（执行时用于校验计划属于哪个任务、并复查删除护栏）。
pub struct PreviewRef {
    pub task_id: Uuid,
    /// 生成计划时使用的 delete 选项：true 表示计划里可能含删除动作。
    pub delete: bool,
}

/// 一个任务的运行时条目。
pub struct TaskEntry {
    pub task: model::SyncTask,
    /// 正在运行的传输任务；`Some` 期间不接受新的运行（手动触发 409 / 自动触发跳过），
    /// 其 id 即视图里的 `run_task_id`。
    pub running: Option<Arc<Transfer>>,
    /// 本地文件夹监控句柄；drop 即停止监控。
    pub watcher: Option<WatchHandle>,
}

impl TaskEntry {
    fn view(&self) -> model::SyncTaskView {
        self.task.to_view(
            self.running.is_some(),
            self.running.as_ref().map(|t| t.id.to_string()),
        )
    }
}

/// 运行时状态：任务表、监控句柄、预览计划归属与持久化路径。
/// 进程内唯一（[`RUNTIME`]），由 [`init`] 在启动时创建。
pub struct Runtime {
    pub state: Arc<AppState>,
    path: PathBuf,
    entries: Mutex<Vec<TaskEntry>>,
    previews: Mutex<HashMap<Uuid, PreviewRef>>,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// 已初始化的运行时（`init` 之后恒为 `Some`）。
pub fn runtime() -> Option<&'static Runtime> {
    RUNTIME.get()
}

/// 进程启动时调用一次：建运行时、加载任务、启动调度。
/// `api::router` 在 tokio 运行时上下文内调用，后续的 spawn / 监控安装均可用。
pub fn init(state: &Arc<AppState>) {
    let rt = RUNTIME.get_or_init(|| Runtime {
        state: Arc::clone(state),
        path: state.config_dir.join("sync-tasks.toml"),
        entries: Mutex::new(Vec::new()),
        previews: Mutex::new(HashMap::new()),
    });
    rt.load();
    super::schedule::start(rt);
    tracing::info!("同步任务模块已启动");
}

impl Runtime {
    fn load(&self) {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return; // 文件缺失 = 尚无任务
        };
        let file: TaskFile = match toml::from_str(&text) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!("sync-tasks.toml 解析失败，已忽略：{e}");
                return;
            }
        };
        let now = model::now_naive();
        let mut entries = Vec::new();
        for record in file.tasks {
            let mut task = record.into_task();
            let schedule = task.schedule();
            task.next_run = model::next_run_after(&schedule, now).map(model::to_local);
            // 文件夹监控随任务恢复；目录不存在等原因失败只记日志，不影响启动。
            let watcher = self.install_watcher(&task);
            entries.push(TaskEntry {
                task,
                running: None,
                watcher,
            });
        }
        tracing::info!("已加载 {} 个同步任务", entries.len());
        *self.entries.lock().unwrap() = entries;
    }

    /// 按 watch 配置安装监控（需要 tokio 运行时上下文，只在启动 / 接口处理时调用）。
    fn install_watcher(&self, task: &model::SyncTask) -> Option<WatchHandle> {
        if !task.def.watch || task.def.direction != model::SyncDirection::Upload {
            return None;
        }
        match watcher::install(Arc::clone(&self.state), task.id, &task.def.local_dir) {
            Ok(handle) => Some(handle),
            Err(e) => {
                tracing::warn!("同步任务「{}」的监控未启动：{e}", task.def.name);
                None
            }
        }
    }

    /// 收集 + 落盘（小文件，同步写即可；失败只记日志，不影响运行）。
    pub fn save(&self) {
        let records: Vec<TaskRecord> = {
            let entries = self.entries.lock().unwrap();
            entries
                .iter()
                .map(|e| TaskRecord::from_task(&e.task))
                .collect()
        };
        let content = match toml::to_string_pretty(&TaskFile { tasks: records }) {
            Ok(content) => content,
            Err(e) => {
                tracing::error!("sync-tasks.toml 序列化失败：{e}");
                return;
            }
        };
        if let Err(e) = std::fs::write(&self.path, content) {
            tracing::error!("保存 sync-tasks.toml 失败：{e}");
        }
    }

    pub fn view_list(&self) -> Vec<model::SyncTaskView> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .map(TaskEntry::view)
            .collect()
    }

    pub fn task_view(&self, id: Uuid) -> Option<model::SyncTaskView> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find(|e| e.task.id == id)
            .map(TaskEntry::view)
    }

    pub fn get_task(&self, id: Uuid) -> Option<model::SyncTask> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find(|e| e.task.id == id)
            .map(|e| e.task.clone())
    }

    pub fn is_running(&self, id: Uuid) -> bool {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.task.id == id && e.running.is_some())
    }

    /// 新增任务（含监控安装与落盘）。
    pub fn insert_task(&self, task: model::SyncTask) {
        let watcher = self.install_watcher(&task);
        self.entries.lock().unwrap().push(TaskEntry {
            task,
            running: None,
            watcher,
        });
        self.save();
    }

    /// 替换任务定义：重算 next_run、按需重装监控，立即生效。
    /// 正在运行的那一次用旧配置跑完（运行体持有定义快照）。返回更新后的视图。
    pub fn update_task(&self, id: Uuid, def: model::SyncTaskDef) -> Option<model::SyncTaskView> {
        let (view, old_watcher) = {
            let mut entries = self.entries.lock().unwrap();
            let entry = entries.iter_mut().find(|e| e.task.id == id)?;
            entry.task.def = def.clone();
            let schedule =
                model::parse_schedule(&def.schedule).unwrap_or(model::SyncSchedule::Manual);
            entry.task.next_run =
                model::next_run_after(&schedule, model::now_naive()).map(model::to_local);
            let old_watcher = entry.watcher.take();
            entry.watcher = self.install_watcher(&entry.task);
            (entry.view(), old_watcher)
        };
        drop(old_watcher); // 锁外停掉旧监控
        self.save();
        Some(view)
    }

    /// 删除任务：停监控、作废该任务未执行的预览计划（计划本体在 `state.sync_plans`）。
    /// 运行中的那一次继续跑完，结果不再记录（运行体按 id 找不到任务即跳过写入）。
    /// 返回被停掉的监控句柄（调用方 drop 即可）。
    pub fn remove_entry(&self, id: Uuid) -> Option<WatchHandle> {
        let watcher;
        {
            let mut entries = self.entries.lock().unwrap();
            let pos = entries.iter().position(|e| e.task.id == id)?;
            watcher = entries.remove(pos).watcher;
            let stale: Vec<Uuid> = {
                let previews = self.previews.lock().unwrap();
                previews
                    .iter()
                    .filter(|(_, p)| p.task_id == id)
                    .map(|(k, _)| *k)
                    .collect()
            };
            for plan_id in stale {
                self.previews.lock().unwrap().remove(&plan_id);
                self.state.sync_plans.lock().unwrap().remove(&plan_id);
            }
        }
        self.save();
        watcher
    }

    /// 原子地「检查未在运行 → 标记运行」；false 表示已在运行或任务已删除。
    pub fn try_mark_running(&self, id: Uuid, transfer: Arc<Transfer>) -> bool {
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.iter_mut().find(|e| e.task.id == id) else {
            return false;
        };
        if entry.running.is_some() {
            return false;
        }
        entry.running = Some(transfer);
        true
    }

    /// 运行结束：写回结果、清运行标记（`run_task_id` 一并清空）并落盘。
    /// 任务已被删除时返回 false（结果不记录）。
    pub fn finish_running(
        &self,
        id: Uuid,
        last_run: model::SyncRunSummary,
        last_error: Option<String>,
    ) -> bool {
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.iter_mut().find(|e| e.task.id == id) else {
            return false;
        };
        entry.task.last_run = Some(last_run);
        entry.task.last_error = last_error;
        entry.running = None;
        drop(entries);
        self.save();
        true
    }

    /// 运行体异常退出时解除运行标记（结果未知，不写 last_run）。
    pub fn clear_running(&self, id: Uuid) {
        let mut entries = self.entries.lock().unwrap();
        if let Some(entry) = entries.iter_mut().find(|e| e.task.id == id) {
            entry.running = None;
        }
    }

    /// 登记预览计划的归属。
    pub fn insert_preview(&self, plan_id: Uuid, task_id: Uuid, delete: bool) {
        self.previews
            .lock()
            .unwrap()
            .insert(plan_id, PreviewRef { task_id, delete });
    }

    /// 取走预览计划的归属；计划不属于该任务时返回 `None` 且不动登记。
    pub fn take_preview(&self, plan_id: Uuid, task_id: Uuid) -> Option<PreviewRef> {
        let mut previews = self.previews.lock().unwrap();
        if previews.get(&plan_id)?.task_id == task_id {
            previews.remove(&plan_id)
        } else {
            None
        }
    }

    /// 所有启用了定时（非 manual）的任务 id（保持保存顺序）。
    pub fn scheduled_ids(&self) -> Vec<Uuid> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .filter(|e| !e.task.schedule().is_manual())
            .map(|e| e.task.id)
            .collect()
    }

    /// 到点且未在运行的定时任务 id。
    pub fn due_ids(&self, now: NaiveDateTime) -> Vec<Uuid> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.running.is_none())
            .filter(|e| !e.task.schedule().is_manual())
            .filter(|e| e.task.next_run.is_some_and(|nr| nr.naive_local() <= now))
            .map(|e| e.task.id)
            .collect()
    }

    /// 推进任务的 next_run（按当前计划从现在起算）。
    pub fn advance_next_run(&self, id: Uuid) {
        let now = model::now_naive();
        let mut entries = self.entries.lock().unwrap();
        if let Some(entry) = entries.iter_mut().find(|e| e.task.id == id) {
            let schedule = entry.task.schedule();
            entry.task.next_run = model::next_run_after(&schedule, now).map(model::to_local);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::sync_tasks::model::{RunStatus, RunTrigger, SyncDirection, SyncRunSummary};

    /// `[[tasks]]` 记录落盘再读回，定义与运行结果保持一致（含 watch / delete 等）。
    #[test]
    fn task_record_roundtrip() {
        let task = model::SyncTask {
            id: Uuid::new_v4(),
            created_at: Local::now(),
            def: model::SyncTaskDef {
                name: "备份照片".into(),
                direction: SyncDirection::Upload,
                local_dir: "C:/data/照片".into(),
                cloud_dir: "/备份/照片".into(),
                recursive: true,
                delete: true,
                exclude: vec!["*.tmp".into(), "  ".into()],
                schedule: model::SyncScheduleRequest {
                    kind: "interval".into(),
                    minutes: Some(30),
                    time: None,
                },
                watch: true,
            },
            last_run: Some(SyncRunSummary {
                at: model::now_iso(),
                trigger: RunTrigger::Schedule,
                status: RunStatus::Partial,
                message: Some("同步完成，但有 1 项失败".into()),
                uploaded: 3,
                downloaded: 0,
                deleted: 1,
                failed: 1,
                skipped: 0,
            }),
            next_run: None,
            last_error: Some("同步完成，但有 1 项失败".into()),
        };
        let file = TaskFile {
            tasks: vec![TaskRecord::from_task(&task)],
        };
        let text = toml::to_string_pretty(&file).unwrap();
        let parsed: TaskFile = toml::from_str(&text).unwrap();
        let back = parsed.tasks.into_iter().next().unwrap().into_task();
        assert_eq!(back.id, task.id);
        assert_eq!(back.def, task.def);
        assert_eq!(back.last_run, task.last_run);
        assert_eq!(back.last_error, task.last_error);
    }
}
