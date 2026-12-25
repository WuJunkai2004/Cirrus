//! 传输任务列表与取消 / 清除的 HTTP 入口（业务在 [`crate::service::transfers`]）。

use std::convert::Infallible;
use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::State;
use axum::response::sse::{Event as SseEvent, Sse};
use futures::Stream;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base as dto;
use crate::schema::transfers::{CancelResult, TransferList};
use crate::security::remote::Session;
use crate::service::transfers as transfers_service;

/// `GET /api/transfers`：全部任务（按创建时间升序）；账号会话只返回自己发起的。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
) -> Json<TransferList> {
    Json(transfers_service::list(&state, &session).await)
}

/// `POST /api/transfers/cancel`（body 带 `id`）：运行中任务取消；已结束任务从列表移除。
pub async fn cancel(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(req): Json<dto::IdRequest>,
) -> ApiResult<Json<CancelResult>> {
    Ok(Json(
        transfers_service::cancel(&state, &session, &req.id).await?,
    ))
}

/// `GET /api/events`：订阅传输进度事件流（过滤与流生命周期在 `service::transfers`）。
pub async fn sse(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    transfers_service::sse(state, session).await
}

#[cfg(test)]
#[path = "../../test/api/transfers.rs"]
mod tests;
