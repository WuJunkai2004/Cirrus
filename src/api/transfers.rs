//! 传输任务列表与取消/清除。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Path, State};
use serde::Serialize;
use tracing::warn;

use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;
use crate::transfer::{Transfer, TransferDto};
use crate::util;

/// `GET /api/transfers` 的响应：任务快照数组（按创建时间升序）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct TransferList(pub Vec<TransferDto>);

/// `DELETE /api/transfers/{id}` 对任务做了什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CancelStatus {
    /// 运行中的任务被取消。
    Cancelled,
    /// 已结束的任务从列表移除。
    Removed,
}

/// `DELETE /api/transfers/{id}` 的响应。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CancelResult {
    pub ok: bool,
    pub status: CancelStatus,
}

/// 任务对该会话是否可见（纯逻辑）：账号会话只看得到自己发起的任务；
/// 本机 / 主人全量可见。
fn visible_to(transfer: &Transfer, account: Option<&str>) -> bool {
    match account {
        None => true,
        Some(name) => transfer.owner().as_deref() == Some(name),
    }
}

/// `GET /api/transfers`：全部任务（按创建时间升序）；账号会话只返回自己发起的。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
) -> Json<TransferList> {
    let account = session.account_name().map(str::to_string);
    let transfers: Vec<_> = state
        .transfers
        .lock()
        .unwrap()
        .values()
        .filter(|t| visible_to(t, account.as_deref()))
        .cloned()
        .collect();
    let mut items: Vec<TransferDto> = transfers.iter().map(|t| t.snapshot()).collect();
    items.sort_by_key(|t| t.created_at);
    Json(TransferList(items))
}

/// `DELETE /api/transfers/{id}`：运行中任务取消；已结束任务从列表移除。
/// 账号会话对不是自己发起的任务按「不存在」回（不泄露存在与否）。
pub async fn cancel(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> ApiResult<Json<CancelResult>> {
    let id = util::parse_uuid(&id)?;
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
        Ok(Json(CancelResult {
            ok: true,
            status: CancelStatus::Cancelled,
        }))
    } else {
        state.transfers.lock().unwrap().remove(&id);
        Ok(Json(CancelResult {
            ok: true,
            status: CancelStatus::Removed,
        }))
    }
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // GET /api/transfers：任务快照数组（TransferDto 随它嵌套进 $defs）
    c.response::<TransferList>("GET /api/transfers");
    // DELETE /api/transfers/{id}：取消 / 移除
    c.response::<CancelResult>("DELETE /api/transfers/{id}");
    // SSE 的数据形态：每条 transfer 事件的数据就是一份任务快照
    c.response::<TransferDto>("GET /api/events");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::{TransferKind, TransferStatus};
    use serde_json::json;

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

    /// 取消响应的两种形态锁死（status 是 `cancelled` / `removed` 二选一）。
    #[test]
    fn cancel_result_shape_is_locked() {
        let cancelled = CancelResult {
            ok: true,
            status: CancelStatus::Cancelled,
        };
        assert_eq!(
            serde_json::to_value(&cancelled).unwrap(),
            json!({"ok": true, "status": "cancelled"})
        );
        let removed = CancelResult {
            ok: false,
            status: CancelStatus::Removed,
        };
        assert_eq!(
            serde_json::to_value(&removed).unwrap(),
            json!({"ok": false, "status": "removed"})
        );
    }

    /// 列表序列化仍是 JSON 数组（newtype 不改变线上形态）。
    #[test]
    fn transfer_list_serializes_as_array() {
        let running = Transfer::new(TransferKind::Upload, "任务", "/目标");
        running.set_status(TransferStatus::Running, None);
        let list = TransferList(vec![running.snapshot()]);
        let value = serde_json::to_value(&list).unwrap();
        let items = value.as_array().expect("列表应序列化为数组");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["kind"], json!("upload"));
        assert_eq!(items[0]["status"], json!("running"));
        assert!(items[0].get("createdAt").is_some(), "实际：{}", items[0]);
    }
}
