//! SSE 实时事件流（传输进度）。

use std::convert::Infallible;
use std::sync::Arc;

use axum::Extension;
use axum::extract::State;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures::{Stream, StreamExt};
use tokio_stream::wrappers::BroadcastStream;

use crate::remote::Session;
use crate::state::{AppState, TransferEvent};

/// 事件对该会话是否可见（纯逻辑）：账号会话只收自己发起的任务事件；
/// 本机 / 主人全量（发起者为空的任务——本机 / 主人 / 同步任务——对账号不可见）。
fn event_visible(event: &TransferEvent, account: Option<&str>) -> bool {
    match account {
        None => true,
        Some(name) => event.owner.as_deref() == Some(name),
    }
}

/// `GET /api/events`：订阅传输进度事件流。
///
/// 连接建立后立即发送一条注释帧便于前端确认链路可用；
/// 之后每个 `transfer` 事件为一行 JSON，与 REST 的任务快照同形：
/// `{id, kind, name, target, total, processed, confirmed, status, error}`。
/// 账号会话只收到自己发起的任务事件（任务列表 `GET /api/transfers`
/// 同口径过滤，两边合起来才是账号看到的全部任务）。
///
/// 应用退出时流主动结束：这是一条无限流，不断开的话优雅关闭会一直等它，进程退不出去。
pub async fn sse(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = state.events_tx.subscribe();
    let account = session.account_name().map(str::to_string);
    let hello = futures::stream::once(async { Ok(SseEvent::default().comment("connected")) });
    let updates = BroadcastStream::new(rx)
        .take_until(crate::desktop::quit_requested())
        .filter(move |item| {
            futures::future::ready(match item {
                Ok(event) => event_visible(event, account.as_deref()),
                // Lagged 的注释帧照发，让前端感知丢了几条。
                Err(_) => true,
            })
        })
        .map(|item| match item {
            Ok(event) => Ok(SseEvent::default().data(event.json)),
            Err(_) => Ok(SseEvent::default().comment("lagged")),
        });
    Sse::new(hello.chain(updates)).keep_alive(KeepAlive::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(owner: Option<&str>) -> TransferEvent {
        TransferEvent {
            json: "{}".into(),
            owner: owner.map(str::to_string),
        }
    }

    /// 账号只收自己发起的任务事件；本机 / 主人全量可见。
    #[test]
    fn visibility_follows_owner() {
        let alice = Some("alice");
        assert!(event_visible(&event(Some("alice")), alice));
        assert!(!event_visible(&event(Some("bob")), alice));
        assert!(
            !event_visible(&event(None), alice),
            "无发起者的任务对账号不可见"
        );
        // 本机 / 主人（account 为 `None`）：全量。
        let owner = None;
        assert!(event_visible(&event(Some("alice")), owner));
        assert!(event_visible(&event(None), owner));
    }
}
