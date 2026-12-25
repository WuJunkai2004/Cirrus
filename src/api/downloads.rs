//! 云端下载的 HTTP 入口（登记 / 流式下发 / 取消 / 下载到本机的逻辑在
//! [`crate::service::downloads`]）。
//!
//! - `POST /api/downloads` 登记待下发任务；
//! - `GET /api/downloads/{id}` 流式下发（单文件透传 / 目录打包 zip）；
//! - `POST /api/downloads/cancel`（body 带 `id`）取消并移除；
//! - `POST /api/downloads/local` 下载到运行 Cirrus 的本机文件夹。

use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::response::Response;
use axum::{Extension, Json};

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base as dto;
use crate::schema::downloads::{CreateDownloadRequest, LocalDownloadRequest};
use crate::security::remote::Session;
use crate::service::downloads as downloads_service;

/// `POST /api/downloads`：登记一个待下发任务（`pending`）。
pub async fn create(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(req): Json<CreateDownloadRequest>,
) -> ApiResult<Json<dto::TaskIdResult>> {
    Ok(Json(
        downloads_service::create(&state, &session, req).await?,
    ))
}

/// `GET /api/downloads/{id}`：流式下发任务对应的云端条目。
pub async fn serve(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Response> {
    downloads_service::serve(&state, &id).await
}

/// `POST /api/downloads/cancel`（body 带 `id`）：取消任务并从列表移除。
pub async fn remove(
    State(state): State<Arc<AppState>>,
    Json(req): Json<dto::IdRequest>,
) -> ApiResult<Json<dto::OkResult>> {
    downloads_service::remove(&state, &req.id).await?;
    Ok(Json(dto::OkResult { ok: true }))
}

/// `POST /api/downloads/local`：下载到本机文件夹（后台任务，进度走 SSE）。
pub async fn local(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LocalDownloadRequest>,
) -> ApiResult<Json<dto::TaskIdResult>> {
    Ok(Json(downloads_service::local(&state, req).await?))
}
