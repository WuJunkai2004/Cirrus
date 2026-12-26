//! 上传的 HTTP 入口（浏览器 multipart 与本地路径直传的实现在 [`crate::service::upload`]）。
//!
//! - `POST /api/upload`：浏览器上传的 multipart 数据（必须带 `?task=`，走两步流式）。
//! - `POST /api/upload/begin`：登记上传清单。
//! - `POST /api/upload/local`：本机路径直传。

use std::sync::Arc;

use axum::extract::{Multipart, RawQuery, State};
use axum::{Extension, Json};

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base as dto;
use crate::schema::upload::{BeginUploadRequest, BeginUploadResult, LocalUploadRequest};
use crate::security::remote::Session;
use crate::service::upload as upload_service;

/// `POST /api/upload?task=<id>`：浏览器上传的 multipart 数据。
pub async fn multipart(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    RawQuery(query): RawQuery,
    multipart: Multipart,
) -> ApiResult<Json<dto::TaskIdResult>> {
    Ok(Json(
        upload_service::multipart(state, session, query, multipart).await?,
    ))
}

/// `POST /api/upload/begin`：登记上传清单。
pub async fn begin(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(req): Json<BeginUploadRequest>,
) -> ApiResult<Json<BeginUploadResult>> {
    Ok(Json(upload_service::begin(state, session, req).await?))
}

/// `POST /api/upload/local`：本机路径直传。
pub async fn local(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LocalUploadRequest>,
) -> ApiResult<Json<dto::TaskIdResult>> {
    Ok(Json(upload_service::local(state, req).await?))
}
