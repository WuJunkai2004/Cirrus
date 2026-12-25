//! 同步任务的 REST 入口（业务在 [`crate::service::sync_tasks`]）。
//!
//! - `GET /api/sync/tasks` → `{tasks}`
//! - `GET /api/sync/tasks/{id}/runs?limit=100` → `{runs}`，该任务最近的运行历史
//! - `POST /api/sync/tasks`（body = SyncTaskDef）→ `{task}`，校验失败 400
//! - `POST /api/sync/tasks/update`（body = `{id, ...SyncTaskDef}`）→ `{task}`
//! - `POST /api/sync/tasks/delete`（body = `{id}`）→ `{ok: true}`
//! - `POST /api/sync/tasks/run`（body = `{id}`）→ `{task_id}`，正在运行时 409
//! - `POST /api/sync/tasks/preview`（body = `{id}`）→ `{plan_id, actions}`
//! - `POST /api/sync/tasks/execute`（body = `{id, plan_id}`）→ `{task_id}`

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base::{IdRequest, OkResult, TaskIdResult};
use crate::schema::sync::SyncPlan;
use crate::schema::sync_tasks::{
    ExecuteRequest, SyncRunList, SyncTaskDef, SyncTaskList, SyncTaskUpdateRequest,
    SyncTaskViewResult,
};
use crate::service::sync_tasks as service;

/// 运行历史的查询参数。
#[derive(Debug, Deserialize)]
pub struct SyncRunQuery {
    /// 最多返回多少条（默认 100，后端夹到 1..=200）。
    #[serde(default)]
    pub limit: Option<u32>,
}

/// `GET /api/sync/tasks`：全部任务视图。
pub async fn list(State(_state): State<Arc<AppState>>) -> ApiResult<Json<SyncTaskList>> {
    Ok(Json(service::list()?))
}

/// `GET /api/sync/tasks/{id}/runs`：运行历史（新 → 旧）。
pub async fn runs(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<SyncRunQuery>,
) -> ApiResult<Json<SyncRunList>> {
    let id = crate::utils::parse_uuid(&id)?;
    Ok(Json(service::history(
        &state,
        id,
        query.limit.unwrap_or(100),
    )?))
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
#[path = "../../test/api/sync_tasks.rs"]
mod tests;
