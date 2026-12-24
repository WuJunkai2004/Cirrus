//! 账号管理接口的 HTTP 入口（校验与 WebDAV 快照重建在 [`crate::service::accounts`]）。
//!
//! - `GET  /api/system/accounts`：全部账号（不外泄密码哈希）；
//! - `POST /api/system/accounts`：新建；
//! - `PUT  /api/system/accounts/{id}`：更新（省略的字段不改）；
//! - `DELETE /api/system/accounts/{id}`：删除。

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};

use crate::error::ApiResult;
use crate::schema::accounts::{AccountList, AccountRequest, AccountView};
use crate::schema::base as dto;
use crate::service::accounts as accounts_service;
use crate::state::AppState;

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

/// `PUT /api/system/accounts/{id}`：更新账号（省略的字段不改）。
pub async fn update(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<AccountRequest>,
) -> ApiResult<Json<AccountView>> {
    Ok(Json(accounts_service::update(&state, &id, req).await?))
}

/// `DELETE /api/system/accounts/{id}`：删除账号。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<dto::OkResult>> {
    accounts_service::delete(&state, &id).await?;
    Ok(Json(dto::OkResult { ok: true }))
}
