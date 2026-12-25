//! 远程访问设置的 HTTP 入口（校验与重绑逻辑在 [`crate::service::remote`]）。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::remote::{RemoteSettingsRequest, RemoteStatus};
use crate::service::remote as remote_service;

/// `GET /api/system/remote`：当前设置（不回密码本身，只回是否已设置）。
pub async fn get(State(state): State<Arc<AppState>>) -> ApiResult<Json<RemoteStatus>> {
    Ok(Json(remote_service::get(&state).await))
}

/// `POST /api/system/remote`：更新设置并立即生效。
pub async fn put(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RemoteSettingsRequest>,
) -> ApiResult<Json<RemoteStatus>> {
    Ok(Json(remote_service::put(&state, dto).await?))
}
