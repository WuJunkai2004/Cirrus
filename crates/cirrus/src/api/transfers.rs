//! 传输任务列表与取消/清除。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};
use tracing::warn;

use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;
use crate::transfer::{Transfer, TransferDto};
use crate::util;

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
) -> Json<Vec<TransferDto>> {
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
    Json(items)
}

/// `DELETE /api/transfers/{id}`：运行中任务取消；已结束任务从列表移除。
/// 账号会话对不是自己发起的任务按「不存在」回（不泄露存在与否）。
pub async fn cancel(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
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
        Ok(Json(json!({"ok": true, "status": "cancelled"})))
    } else {
        state.transfers.lock().unwrap().remove(&id);
        Ok(Json(json!({"ok": true, "status": "removed"})))
    }
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(_c: &mut crate::api::contract::Contract) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::TransferKind;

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
