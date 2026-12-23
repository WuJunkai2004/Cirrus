//! 同步任务的 REST 接口（契约见 `frontend/src/api/types.ts` 的同步类型）。
//!
//! - `GET /api/sync/tasks` → `{tasks}`
//! - `POST /api/sync/tasks`（body = SyncTaskDef）→ `{task}`，校验失败 400
//! - `PUT /api/sync/tasks/{id}` → `{task}`，目录 / 方向 / 计划 / 监控立即生效
//! - `DELETE /api/sync/tasks/{id}` → `{ok: true}`，正在运行的那一次跑完不记结果
//! - `POST /api/sync/tasks/{id}/run` → `{task_id}`，正在运行时 409
//! - `POST /api/sync/tasks/{id}/preview` → `{plan_id, actions}`
//! - `POST /api/sync/tasks/{id}/execute`（`{plan_id}`）→ `{task_id}`

use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util;

use super::model::{self, SyncTask, SyncTaskDef};
use super::run;
use super::store::{self, Runtime};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/sync/tasks", get(list).post(create))
        .route("/api/sync/tasks/{id}", put(update).delete(remove))
        .route("/api/sync/tasks/{id}/run", post(run_now))
        .route("/api/sync/tasks/{id}/preview", post(preview))
        .route("/api/sync/tasks/{id}/execute", post(execute))
}

fn runtime() -> ApiResult<&'static Runtime> {
    store::runtime().ok_or_else(|| ApiError::internal("同步任务模块未初始化"))
}

/// `GET /api/sync/tasks`：全部任务视图。
pub async fn list(State(_state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let tasks = runtime()?.view_list();
    Ok(Json(json!({ "tasks": tasks })))
}

/// `POST /api/sync/tasks`：新建任务（校验失败 400，message 说明原因）。
pub async fn create(
    State(_state): State<Arc<AppState>>,
    Json(def): Json<SyncTaskDef>,
) -> ApiResult<Json<Value>> {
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
    Ok(Json(json!({ "task": view })))
}

/// `PUT /api/sync/tasks/{id}`：替换定义；正在运行的那一次用旧配置跑完。
pub async fn update(
    State(_state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(def): Json<SyncTaskDef>,
) -> ApiResult<Json<Value>> {
    let rt = runtime()?;
    let id = util::parse_uuid(&id)?;
    let def = model::validate_def(def).map_err(ApiError::bad_request)?;
    let view = rt
        .update_task(id, def)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    Ok(Json(json!({ "task": view })))
}

/// `DELETE /api/sync/tasks/{id}`：删除任务（停监控与调度；运行中的那一次跑完不记结果）。
pub async fn remove(
    State(_state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let rt = runtime()?;
    let id = util::parse_uuid(&id)?;
    // 监控句柄在锁外 drop（remove_entry 内部已把保存也放在锁外）。
    let watcher = rt
        .remove_entry(id)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    drop(watcher);
    Ok(Json(json!({ "ok": true })))
}

/// `POST /api/sync/tasks/{id}/run`：立即手动运行一次；正在运行时 409。
pub async fn run_now(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let id = util::parse_uuid(&id)?;
    let transfer = run::trigger_run(state, id, model::RunTrigger::Manual)
        .await
        .map_err(|e| match e {
            run::TriggerError::Missing => ApiError::not_found("任务不存在"),
            run::TriggerError::Conflict => ApiError::conflict("任务正在运行"),
        })?;
    Ok(Json(json!({ "task_id": transfer.id.to_string() })))
}

/// `POST /api/sync/tasks/{id}/preview`：只读扫描（不动两端），返回 plan_id 与动作列表。
pub async fn preview(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let rt = runtime()?;
    let id = util::parse_uuid(&id)?;
    let task = rt
        .get_task(id)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    let (plan_id, actions) = run::build_preview(state, &task).await?;
    Ok(Json(
        json!({ "plan_id": plan_id.to_string(), "actions": actions }),
    ))
}

#[derive(Deserialize)]
pub struct ExecuteDto {
    plan_id: String,
}

/// `POST /api/sync/tasks/{id}/execute`：执行该任务此前预览的计划，结果记入 last_run。
pub async fn execute(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(dto): Json<ExecuteDto>,
) -> ApiResult<Json<Value>> {
    let id = util::parse_uuid(&id)?;
    let plan_id =
        Uuid::parse_str(dto.plan_id.trim()).map_err(|_| ApiError::bad_request("无效的 plan_id"))?;
    let transfer = run::execute_preview(state, id, plan_id).await?;
    Ok(Json(json!({ "task_id": transfer.id.to_string() })))
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(_c: &mut crate::api::contract::Contract) {}
