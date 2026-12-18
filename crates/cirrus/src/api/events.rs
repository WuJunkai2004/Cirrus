//! SSE 实时事件流（传输进度）。

use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::State;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures::{Stream, StreamExt};
use tokio_stream::wrappers::BroadcastStream;

use crate::state::AppState;

/// `GET /api/events`：订阅传输进度事件流。
///
/// 连接建立后立即发送一条注释帧便于前端确认链路可用；
/// 之后每个 `transfer` 事件为一行 JSON，与 REST 的任务快照同形：
/// `{id, kind, name, target, total, processed, confirmed, status, error}`。
///
/// 应用退出时流主动结束：这是一条无限流，不断开的话优雅关闭会一直等它，进程退不出去。
pub async fn sse(
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = state.events_tx.subscribe();
    let hello = futures::stream::once(async { Ok(SseEvent::default().comment("connected")) });
    let updates = BroadcastStream::new(rx)
        .take_until(crate::desktop::quit_requested())
        .map(|item| match item {
            Ok(data) => Ok(SseEvent::default().data(data)),
            Err(_) => Ok(SseEvent::default().comment("lagged")),
        });
    Sse::new(hello.chain(updates)).keep_alive(KeepAlive::default())
}
