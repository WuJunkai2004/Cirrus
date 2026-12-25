//! 同步任务的 REST 入口（业务在 [`crate::service::sync_tasks`]）。
//!
//! - `GET /api/sync/tasks` → `{tasks}`
//! - `POST /api/sync/tasks`（body = SyncTaskDef）→ `{task}`，校验失败 400
//! - `POST /api/sync/tasks/update`（body = `{id, ...SyncTaskDef}`）→ `{task}`
//! - `POST /api/sync/tasks/delete`（body = `{id}`）→ `{ok: true}`
//! - `POST /api/sync/tasks/run`（body = `{id}`）→ `{task_id}`，正在运行时 409
//! - `POST /api/sync/tasks/preview`（body = `{id}`）→ `{plan_id, actions}`
//! - `POST /api/sync/tasks/execute`（body = `{id, plan_id}`）→ `{task_id}`

use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base::{IdRequest, OkResult, TaskIdResult};
use crate::schema::sync::SyncPlan;
use crate::schema::sync_tasks::{
    ExecuteRequest, SyncTaskDef, SyncTaskList, SyncTaskUpdateRequest, SyncTaskViewResult,
};
use crate::service::sync_tasks as service;

/// `GET /api/sync/tasks`：全部任务视图。
pub async fn list(State(_state): State<Arc<AppState>>) -> ApiResult<Json<SyncTaskList>> {
    Ok(Json(service::list()?))
}

/// `POST /api/sync/tasks`：新建任务。
pub async fn create(
    State(_state): State<Arc<AppState>>,
    Json(def): Json<SyncTaskDef>,
) -> ApiResult<Json<SyncTaskViewResult>> {
    Ok(Json(service::create(def)?))
}

/// `POST /api/sync/tasks/update`：整份替换任务定义。
pub async fn update(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<SyncTaskUpdateRequest>,
) -> ApiResult<Json<SyncTaskViewResult>> {
    Ok(Json(service::update(req)?))
}

/// `POST /api/sync/tasks/delete`：删除任务。
pub async fn remove(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<IdRequest>,
) -> ApiResult<Json<OkResult>> {
    Ok(Json(service::remove(req)?))
}

/// `POST /api/sync/tasks/run`：立即运行一次。
pub async fn run_now(
    State(state): State<Arc<AppState>>,
    Json(req): Json<IdRequest>,
) -> ApiResult<Json<TaskIdResult>> {
    Ok(Json(service::run_now(&state, req).await?))
}

/// `POST /api/sync/tasks/preview`：只读扫描并返回计划。
pub async fn preview(
    State(state): State<Arc<AppState>>,
    Json(req): Json<IdRequest>,
) -> ApiResult<Json<SyncPlan>> {
    Ok(Json(service::preview(&state, req).await?))
}

/// `POST /api/sync/tasks/execute`：执行此前预览的计划。
pub async fn execute(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<ExecuteRequest>,
) -> ApiResult<Json<TaskIdResult>> {
    Ok(Json(service::execute(&state, dto).await?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::schema::sync_tasks::{SyncDirection, SyncScheduleView, SyncTaskView};

    /// 一个字段值互不相同的任务视图样本。
    fn sample_view() -> SyncTaskView {
        SyncTaskView {
            id: "00000000-0000-0000-0000-000000000002".into(),
            name: "下载照片".into(),
            direction: SyncDirection::Download,
            local_dir: "D:/照片".into(),
            cloud_dir: "/手机图片".into(),
            recursive: false,
            delete: true,
            exclude: vec!["*.tmp".into()],
            schedule: SyncScheduleView::Daily {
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
