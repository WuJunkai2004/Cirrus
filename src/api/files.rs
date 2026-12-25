//! 云端文件浏览与目录操作的 HTTP 入口。
//!
//! 只做「提取参数 → 调 [`crate::service::files`] → 包 `Json`」；分页、路径权限、
//! 目录缓存失效、墓碑等业务规则都在 service 层。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Query, State};

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base as dto;
use crate::schema::files::{
    CopyRequest, DeleteRequest, DownloadLink, DownloadQuery, FileListResult, ListQuery,
    MoveRequest, PathRequest, RenameRequest,
};
use crate::security::remote::Session;
use crate::service::files as files_service;

/// `GET /api/files/list?path=/&page=1&page_size=100`。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<FileListResult>> {
    Ok(Json(files_service::list(&state, &session, q).await?))
}

/// `GET /api/files/download?path=`：取单个文件的下载直链 → `{url}`。
pub async fn download(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<DownloadQuery>,
) -> ApiResult<Json<DownloadLink>> {
    Ok(Json(files_service::download(&state, &session, q).await?))
}

/// `POST /api/files/mkdir`：递归创建云端目录。
pub async fn mkdir(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(body): Json<PathRequest>,
) -> ApiResult<Json<dto::OkResult>> {
    files_service::mkdir(&state, &session, body).await?;
    Ok(Json(dto::OkResult { ok: true }))
}

/// `POST /api/files/rename`：重命名云端条目。
pub async fn rename(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(body): Json<RenameRequest>,
) -> ApiResult<Json<dto::OkResult>> {
    files_service::rename(&state, &session, body).await?;
    Ok(Json(dto::OkResult { ok: true }))
}

/// `POST /api/files/move`：批量移动到目标目录。
pub async fn move_entries(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(body): Json<MoveRequest>,
) -> ApiResult<Json<dto::OkResult>> {
    files_service::move_entries(&state, &session, body).await?;
    Ok(Json(dto::OkResult { ok: true }))
}

/// `POST /api/files/copy`：批量复制到目标目录。
pub async fn copy(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(body): Json<CopyRequest>,
) -> ApiResult<Json<dto::OkResult>> {
    files_service::copy(&state, &session, body).await?;
    Ok(Json(dto::OkResult { ok: true }))
}

/// `POST /api/files/delete`：移入回收站。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(body): Json<DeleteRequest>,
) -> ApiResult<Json<dto::OkResult>> {
    files_service::delete(&state, &session, body).await?;
    Ok(Json(dto::OkResult { ok: true }))
}
