//! 同步任务的 REST 接口（契约见 `api::contract`）。
//!
//! - `GET /api/sync/tasks` → `{tasks}`
//! - `POST /api/sync/tasks`（body = SyncTaskDef）→ `{task}`，校验失败 400
//! - `POST /api/sync/tasks/update`（body = `{id, ...SyncTaskDef}`）→ `{task}`，目录 / 方向 / 计划 / 监控立即生效
//! - `POST /api/sync/tasks/delete`（body = `{id}`）→ `{ok: true}`，正在运行的那一次跑完不记结果
//! - `POST /api/sync/tasks/run`（body = `{id}`）→ `{task_id}`，正在运行时 409
//! - `POST /api/sync/tasks/preview`（body = `{id}`）→ `{plan_id, actions}`
//! - `POST /api/sync/tasks/execute`（body = `{id, plan_id}`）→ `{task_id}`

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::schema::base::{IdRequest, OkResult, TaskIdResult};
use crate::schema::sync::SyncPlan;
use crate::state::AppState;
use crate::utils;

use super::model::{self, SyncTask, SyncTaskDef, SyncTaskView};
use super::run;
use super::store::{self, Runtime};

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

fn runtime() -> ApiResult<&'static Runtime> {
    store::runtime().ok_or_else(|| ApiError::internal("同步任务模块未初始化"))
}

/// `POST /api/sync/tasks/update` 的请求体：`id` 定位任务，其余字段是整份新定义。
#[derive(Deserialize, schemars::JsonSchema)]
pub struct SyncTaskUpdateRequest {
    /// 要更新的任务 id。
    pub id: String,
    #[serde(flatten)]
    pub def: SyncTaskDef,
}

/// `GET /api/sync/tasks`：全部任务视图。
pub async fn list(State(_state): State<Arc<AppState>>) -> ApiResult<Json<SyncTaskList>> {
    let tasks = runtime()?.view_list();
    Ok(Json(SyncTaskList { tasks }))
}

/// `POST /api/sync/tasks`：新建任务（校验失败 400，message 说明原因）。
pub async fn create(
    State(_state): State<Arc<AppState>>,
    Json(def): Json<SyncTaskDef>,
) -> ApiResult<Json<SyncTaskViewResult>> {
    let rt = runtime()?;
    let def = model::validate_def(def).map_err(ApiError::bad_request)?;
    let schedule = model::parse_schedule(&def.schedule).unwrap_or(model::SyncSchedule::Manual);
    let task = SyncTask {
        id: Uuid::new_v4(),
        created_at: chrono::Local::now(),
        def,
        last_run: None,
        next_run: model::next_run_after(&schedule, model::now_naive()).map(model::to_local),
        last_error: None,
    };
    let id = task.id;
    rt.insert_task(task);
    let view = rt
        .task_view(id)
        .ok_or_else(|| ApiError::internal("任务创建后不可见"))?;
    Ok(Json(SyncTaskViewResult { task: view }))
}

/// `POST /api/sync/tasks/update`：替换定义；正在运行的那一次用旧配置跑完。
pub async fn update(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<SyncTaskUpdateRequest>,
) -> ApiResult<Json<SyncTaskViewResult>> {
    let rt = runtime()?;
    let id = utils::parse_uuid(&req.id)?;
    let def = model::validate_def(req.def).map_err(ApiError::bad_request)?;
    let view = rt
        .update_task(id, def)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    Ok(Json(SyncTaskViewResult { task: view }))
}

/// `POST /api/sync/tasks/delete`：删除任务（停监控与调度；运行中的那一次跑完不记结果）。
pub async fn remove(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<IdRequest>,
) -> ApiResult<Json<OkResult>> {
    let rt = runtime()?;
    let id = utils::parse_uuid(&req.id)?;
    // 监控句柄在锁外 drop（remove_entry 内部已把保存也放在锁外）。
    let watcher = rt
        .remove_entry(id)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    drop(watcher);
    Ok(Json(OkResult { ok: true }))
}

/// `POST /api/sync/tasks/run`：立即手动运行一次；正在运行时 409。
pub async fn run_now(
    State(state): State<Arc<AppState>>,
    Json(req): Json<IdRequest>,
) -> ApiResult<Json<TaskIdResult>> {
    let id = utils::parse_uuid(&req.id)?;
    let transfer = run::trigger_run(state, id, model::RunTrigger::Manual)
        .await
        .map_err(|e| match e {
            run::TriggerError::Missing => ApiError::not_found("任务不存在"),
            run::TriggerError::Conflict => ApiError::conflict("任务正在运行"),
        })?;
    Ok(Json(TaskIdResult {
        task_id: transfer.id.to_string(),
    }))
}

/// `POST /api/sync/tasks/preview`：只读扫描（不动两端），返回 plan_id 与动作列表。
pub async fn preview(
    State(state): State<Arc<AppState>>,
    Json(req): Json<IdRequest>,
) -> ApiResult<Json<SyncPlan>> {
    let rt = runtime()?;
    let id = utils::parse_uuid(&req.id)?;
    let task = rt
        .get_task(id)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    let (plan_id, actions) = run::build_preview(state, &task).await?;
    Ok(Json(SyncPlan {
        plan_id: plan_id.to_string(),
        actions,
    }))
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ExecuteRequest {
    pub id: String,
    pub plan_id: String,
}

/// `POST /api/sync/tasks/execute`：执行该任务此前预览的计划，结果记入 last_run。
pub async fn execute(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<ExecuteRequest>,
) -> ApiResult<Json<TaskIdResult>> {
    let id = utils::parse_uuid(&dto.id)?;
    let plan_id =
        Uuid::parse_str(dto.plan_id.trim()).map_err(|_| ApiError::bad_request("无效的 plan_id"))?;
    let transfer = run::execute_preview(state, id, plan_id).await?;
    Ok(Json(TaskIdResult {
        task_id: transfer.id.to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// 一个字段值互不相同的任务视图样本。
    fn sample_view() -> SyncTaskView {
        SyncTaskView {
            id: "00000000-0000-0000-0000-000000000002".into(),
            name: "下载照片".into(),
            direction: model::SyncDirection::Download,
            local_dir: "D:/照片".into(),
            cloud_dir: "/手机图片".into(),
            recursive: false,
            delete: true,
            exclude: vec!["*.tmp".into()],
            schedule: model::SyncScheduleView::Daily {
                time: "07:15".into(),
            },
            watch: false,
            created_at: "2026-02-03T04:05:06+08:00".into(),
            running: false,
            run_task_id: None,
            last_run: None,
            next_run: None,
            last_error: None,
        }
    }

    /// 列表响应的包裹形态（旧 `json!({ "tasks": ... })`）。
    #[test]
    fn sync_task_list_shape_is_locked() {
        let list = SyncTaskList {
            tasks: vec![sample_view()],
        };
        assert_eq!(
            serde_json::to_value(&list).unwrap(),
            json!({
                "tasks": [{
                    "id": "00000000-0000-0000-0000-000000000002",
                    "name": "下载照片",
                    "direction": "download",
                    "local_dir": "D:/照片",
                    "cloud_dir": "/手机图片",
                    "recursive": false,
                    "delete": true,
                    "exclude": ["*.tmp"],
                    "schedule": {"type": "daily", "time": "07:15"},
                    "watch": false,
                    "created_at": "2026-02-03T04:05:06+08:00",
                    "running": false,
                    "run_task_id": null,
                    "last_run": null,
                    "next_run": null,
                    "last_error": null,
                }],
            })
        );
    }

    /// 新建 / 更新响应的包裹形态（旧 `json!({ "task": ... })`）。
    #[test]
    fn sync_task_view_result_shape_is_locked() {
        let result = SyncTaskViewResult {
            task: sample_view(),
        };
        let value = serde_json::to_value(&result).unwrap();
        let task = value.get("task").expect("响应应含 task 键");
        assert_eq!(task["name"], json!("下载照片"));
        assert_eq!(task["direction"], json!("download"));
    }
}
