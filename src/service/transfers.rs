//! `transfers` 域的业务逻辑：按会话过滤可见任务、取消 / 移除。
//!
//! 传输任务存在内存注册表（[`AppState::transfers`]）里，没有云端调用，故没有
//! repository——service 直接操作内存注册表。不依赖 axum。

use std::sync::Arc;

use tracing::warn;

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::core::transfer::{Transfer, TransferView};
use crate::schema::transfers::{CancelResult, CancelStatus, TransferList};
use crate::security::remote::Session;
use crate::utils;

/// 任务对该会话是否可见（纯逻辑）：账号会话只看得到自己发起的任务；
/// 本机 / 主人全量可见。
fn visible_to(transfer: &Transfer, account: Option<&str>) -> bool {
    match account {
        None => true,
        Some(name) => transfer.owner().as_deref() == Some(name),
    }
}

/// `GET /api/transfers`：全部任务（按创建时间升序）；账号会话只返回自己发起的。
pub async fn list(state: &Arc<AppState>, session: &Session) -> TransferList {
    let account = session.account_name().map(str::to_string);
    let transfers: Vec<_> = state
        .transfers
        .lock()
        .unwrap()
        .values()
        .filter(|t| visible_to(t, account.as_deref()))
        .cloned()
        .collect();
    let mut items: Vec<TransferView> = transfers.iter().map(|t| t.snapshot()).collect();
    items.sort_by_key(|t| t.created_at);
    TransferList(items)
}

/// `DELETE /api/transfers/{id}`：运行中任务取消；已结束任务从列表移除。
/// 账号会话对不是自己发起的任务按「不存在」回（不泄露存在与否）。
pub async fn cancel(state: &Arc<AppState>, session: &Session, id: &str) -> ApiResult<CancelResult> {
    let id = utils::parse_uuid(id)?;
    let account = session.account_name().map(str::to_string);
    let transfer = state
        .transfers
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .filter(|t| visible_to(t, account.as_deref()))
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    if transfer.is_active() {
        transfer.abort();
        state.emit_transfer(&transfer, true);
        // abort 不会执行任务体内的清理逻辑，这里负责清理临时产物。
        let cleanups = transfer.take_cleanup();
        if !cleanups.is_empty() {
            tokio::task::spawn_blocking(move || {
                for path in cleanups {
                    if let Err(e) = std::fs::remove_dir_all(&path)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        warn!("清理任务目录 {} 失败：{e}", path.display());
                    }
                }
            });
        }
        Ok(CancelResult {
            ok: true,
            status: CancelStatus::Cancelled,
        })
    } else {
        state.transfers.lock().unwrap().remove(&id);
        Ok(CancelResult {
            ok: true,
            status: CancelStatus::Removed,
        })
    }
}

// ---------- SSE 实时事件流（GET /api/events） ----------

use std::convert::Infallible;

use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures::{Stream, StreamExt};
use tokio_stream::wrappers::BroadcastStream;

use crate::core::state::TransferEvent;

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
/// 连接建立后立即发送一条注释帧便于前端确认链路可用；之后每个 `transfer`
/// 事件为一行 JSON，与 REST 的任务快照同形。账号会话只收到自己发起的任务事件。
/// 应用退出时流主动结束（无限流不结束的话优雅关闭会一直等它）。
pub async fn sse(
    state: Arc<AppState>,
    session: Session,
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
mod sse_tests {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::transfer::TransferKind;

    /// 可见性：本机 / 主人（account 为 `None`）全量可见；
    /// 账号只看得到自己发起的（发起者为空的任务对账号不可见）。
    #[test]
    fn visibility_follows_owner() {
        let owned = Transfer::new(TransferKind::Upload, "账号的任务", "/相册");
        owned.set_owner(Some("alice".into()));
        let orphan = Transfer::new(TransferKind::Sync, "同步任务", "/");
        assert!(visible_to(&owned, Some("alice")));
        assert!(!visible_to(&owned, Some("bob")));
        assert!(
            !visible_to(&orphan, Some("alice")),
            "无发起者的任务对账号不可见"
        );
        assert!(visible_to(&owned, None), "本机 / 主人全量可见");
        assert!(visible_to(&orphan, None));
    }
}
