//! 回收站的 HTTP 入口（列表 / 还原 / 彻底删除）。
//!
//! 只做「提取参数 → 调 [`crate::service::recycle`] → 包 `Json`」；分页上限 / id
//! 校验 / 缓存清理等业务规则都在 service 层。

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::recycle::{RecycleIdsRequest, RecycleList, RecycleMutationResult, RecycleQuery};
use crate::service::recycle as recycle_service;

/// `GET /api/recycle?cursor=&limit=`：回收站的一页（游标翻页）。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<RecycleQuery>,
) -> ApiResult<Json<RecycleList>> {
    Ok(Json(recycle_service::list(&state, q).await?))
}

/// `POST /api/recycle/restore`：批量还原到删除前的原位置。
pub async fn restore(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RecycleIdsRequest>,
) -> ApiResult<Json<RecycleMutationResult>> {
    Ok(Json(recycle_service::restore(&state, dto).await?))
}

/// `POST /api/recycle/delete`：批量彻底删除（不可恢复）。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RecycleIdsRequest>,
) -> ApiResult<Json<RecycleMutationResult>> {
    Ok(Json(recycle_service::delete(&state, dto).await?))
}

#[cfg(test)]
#[path = "../../test/api/recycle.rs"]
mod tests;
