//! 本地 ↔ 云端单向同步的 HTTP 入口（计划生成与后台执行在 [`crate::service::sync`]）。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base::TaskIdResult;
use crate::schema::sync::{SyncExecuteRequest, SyncPlan, SyncPlanRequest};
use crate::service::sync as sync_service;

/// `POST /api/sync/plan`：扫描差异并生成计划，返回 plan_id 与动作列表。
pub async fn plan(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SyncPlanRequest>,
) -> ApiResult<Json<SyncPlan>> {
    Ok(Json(sync_service::plan(&state, dto).await?))
}

/// `POST /api/sync/execute`：后台执行已生成的计划，SSE 推送进度。
pub async fn execute(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SyncExecuteRequest>,
) -> ApiResult<Json<TaskIdResult>> {
    Ok(Json(sync_service::execute(&state, dto).await?))
}
