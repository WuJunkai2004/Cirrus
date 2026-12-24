//! 图片时间线的 HTTP 入口（遍历与汇总在 [`crate::service::gallery`]）。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Query, State};

use crate::error::ApiResult;
use crate::remote::Session;
use crate::schema::gallery::{GalleryQuery, GalleryResult};
use crate::service::gallery as gallery_service;
use crate::state::AppState;

/// `GET /api/gallery?path=/`：`{items, dirs, truncated}`。
pub async fn gallery(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<GalleryQuery>,
) -> ApiResult<Json<GalleryResult>> {
    Ok(Json(gallery_service::gallery(&state, &session, q).await?))
}
