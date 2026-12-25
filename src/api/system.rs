//! 系统信息 / 设置 / 打开窗口 / 退出 / 清缓存的 HTTP 入口（业务在 [`crate::service::system`]）。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base as dto;
use crate::schema::system::{OpenResult, SystemInfo, SystemSettings, SystemSettingsRequest};
use crate::service::system as system_service;

/// `GET /api/system/info`。
pub async fn info(State(state): State<Arc<AppState>>) -> Json<SystemInfo> {
    Json(system_service::info(&state).await)
}

/// `GET /api/system/settings`。
pub async fn settings(State(state): State<Arc<AppState>>) -> ApiResult<Json<SystemSettings>> {
    Ok(Json(system_service::settings(&state).await))
}

/// `POST /api/system/settings`：保存应用设置（开机自启同步启动项）。
pub async fn update_settings(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SystemSettingsRequest>,
) -> ApiResult<Json<SystemSettings>> {
    Ok(Json(system_service::update_settings(&state, dto).await?))
}

/// `POST /api/system/open`：打开（或聚焦）应用窗口。
pub async fn open(State(state): State<Arc<AppState>>) -> ApiResult<Json<OpenResult>> {
    Ok(Json(system_service::open(&state).await?))
}

/// `POST /api/system/quit`：优雅退出程序。
pub async fn quit(State(_state): State<Arc<AppState>>) -> ApiResult<Json<dto::OkResult>> {
    system_service::quit();
    Ok(Json(dto::OkResult { ok: true }))
}

/// `POST /api/system/clear-cache`：清空临时缓存目录。
pub async fn clear_cache(State(state): State<Arc<AppState>>) -> ApiResult<Json<dto::OkResult>> {
    system_service::clear_cache(&state).await?;
    Ok(Json(dto::OkResult { ok: true }))
}

#[cfg(test)]
#[path = "../../test/api/system.rs"]
mod tests;
