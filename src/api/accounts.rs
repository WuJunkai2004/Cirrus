//! 账号管理接口的 HTTP 入口（校验与 WebDAV 快照重建在 [`crate::service::accounts`]）。
//!
//! - `GET  /api/system/accounts`：全部账号（不外泄密码哈希）；
//! - `POST /api/system/accounts`：新建；
//! - `POST /api/system/accounts/update`（body 带 `id`）：更新（省略的字段不改）；
//! - `POST /api/system/accounts/delete`（body 带 `id`）：删除。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::accounts::{AccountList, AccountRequest, AccountUpdateRequest, AccountView};
use crate::schema::base as dto;
use crate::service::accounts as accounts_service;

/// `GET /api/system/accounts`：全部账号。
pub async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<AccountList>> {
    Ok(Json(accounts_service::list(&state).await))
}

/// `POST /api/system/accounts`：新建账号。
pub async fn create(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AccountRequest>,
) -> ApiResult<Json<AccountView>> {
    Ok(Json(accounts_service::create(&state, req).await?))
}

/// `POST /api/system/accounts/update`：更新账号（省略的字段不改）。
pub async fn update(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AccountUpdateRequest>,
) -> ApiResult<Json<AccountView>> {
    let (id, account) = req.into_parts();
    Ok(Json(accounts_service::update(&state, &id, account).await?))
}

/// `POST /api/system/accounts/delete`：删除账号。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Json(req): Json<dto::IdRequest>,
) -> ApiResult<Json<dto::OkResult>> {
    accounts_service::delete(&state, &req.id).await?;
    Ok(Json(dto::OkResult { ok: true }))
}
