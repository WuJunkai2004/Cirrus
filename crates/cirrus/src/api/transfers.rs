//! 传输任务列表与取消/清除。

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};
use tracing::warn;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::transfer::TransferDto;
use crate::util;

/// `GET /api/transfers`：全部任务（按创建时间升序）。
pub async fn list(State(state): State<Arc<AppState>>) -> Json<Vec<TransferDto>> {
    let transfers: Vec<_> = state.transfers.lock().unwrap().values().cloned().collect();
    let mut items: Vec<TransferDto> = transfers.iter().map(|t| t.snapshot()).collect();
    items.sort_by_key(|t| t.created_at);
    Json(items)
}

/// `DELETE /api/transfers/{id}`：运行中任务取消；已结束任务从列表移除。
pub async fn cancel(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = util::parse_uuid(&id)?;
    let transfer = state
        .transfers
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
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
