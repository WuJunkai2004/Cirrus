//! SSE 实时事件流（传输进度）的 HTTP 入口（过滤逻辑在 [`crate::service::events`]）。

use std::convert::Infallible;
use std::sync::Arc;

use axum::Extension;
use axum::extract::State;
use axum::response::sse::{Event as SseEvent, Sse};
use futures::Stream;

use crate::remote::Session;
use crate::service::events as events_service;
use crate::state::AppState;

/// `GET /api/events`：订阅传输进度事件流。
pub async fn sse(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    events_service::sse(state, session).await
}
