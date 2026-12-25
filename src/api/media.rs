//! 媒体预览 / 缩略图的 HTTP 入口（缓存与生成决策在 [`crate::service::media`]）。

use std::sync::Arc;

use axum::Extension;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use axum::response::Response;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::media::MediaQuery;
use crate::security::remote::Session;
use crate::service::media as media_service;
use crate::utils;

/// `GET /api/preview?path=`：原文件缓存后以 Range 方式流式服务（视频 seek）。
pub async fn preview(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<MediaQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let range = range_header(&headers).map(str::to_string);
    let file = media_service::preview(&state, &session, q, range).await?;
    utils::file_response(
        &file.path,
        utils::inline_disposition(&file.name),
        file.mime,
        file.cache_control,
        file.range.as_deref(),
    )
    .await
}

/// `GET /api/thumb?path=`：缩略图代理。
pub async fn thumb(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<MediaQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let range = range_header(&headers).map(str::to_string);
    let file = media_service::thumb(&state, &session, q, range).await?;
    utils::file_response(
        &file.path,
        utils::inline_disposition(&file.name),
        file.mime,
        file.cache_control,
        file.range.as_deref(),
    )
    .await
}

fn range_header(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::RANGE).and_then(|v| v.to_str().ok())
}
