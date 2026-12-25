//! 登录与凭据状态管理的 HTTP 入口（业务在 [`crate::service::auth`]）。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::auth::{AuthStatus, LoginRequest, LoginResult};
use crate::schema::base as dto;
use crate::security::remote::Session;
use crate::service::auth as auth_service;

/// `GET /api/auth/status`。
pub async fn status(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
) -> Json<AuthStatus> {
    Json(auth_service::status(&state, &session).await)
}

/// `POST /api/auth/login`：验证并保存凭据。
pub async fn login(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<LoginRequest>,
) -> ApiResult<Json<LoginResult>> {
    Ok(Json(auth_service::login(&state, dto).await?))
}

/// `POST /api/auth/logout`：清除内存与磁盘凭据。
pub async fn logout(State(state): State<Arc<AppState>>) -> Json<dto::OkResult> {
    auth_service::logout(&state).await;
    Json(dto::OkResult { ok: true })
}

#[cfg(test)]
#[path = "../../test/api/auth.rs"]
mod tests;
