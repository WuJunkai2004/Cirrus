//! WebDAV 服务开关的 HTTP 入口（校验与快照热替换在 [`crate::service::webdav`]）。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::webdav::{WebdavSettingsRequest, WebdavStatus};
use crate::service::webdav as webdav_service;

/// `GET /api/system/webdav`：当前设置与运行状态。
pub async fn get(State(state): State<Arc<AppState>>) -> ApiResult<Json<WebdavStatus>> {
    Ok(Json(webdav_service::get(&state).await?))
}

/// `POST /api/system/webdav`：更新设置并立即生效。
pub async fn put(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<WebdavSettingsRequest>,
) -> ApiResult<Json<WebdavStatus>> {
    Ok(Json(webdav_service::put(&state, dto).await?))
}
