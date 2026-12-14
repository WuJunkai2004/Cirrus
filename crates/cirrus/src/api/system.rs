//! 系统信息与缓存清理。

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde_json::{json, Value};

use crate::error::ApiResult;
use crate::state::AppState;
use crate::util::display_path;

/// `GET /api/system/info`：版本 / 端口 / 目录 / 凭据状态。
pub async fn info(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "name": "Cirrus",
        "version": env!("CARGO_PKG_VERSION"),
        "port": state.port,
        "base_url": format!("http://127.0.0.1:{}", state.port),
        "config_dir": display_path(&state.config_dir),
        "cache_dir": display_path(&state.cache_dir),
        "logged_in": state.logged_in(),
        "account": state.credentials().map(|c| c.account.clone()),
        "enable_thumbs": state.settings.enable_thumbs,
    }))
}

/// `POST /api/system/clear-cache`：清空临时缓存目录。
///
/// 进行中的传输任务的本地文件会被一并删除（云端不受影响）。
pub async fn clear_cache(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    for dir in [
        &state.downloads_dir,
        &state.uploads_dir,
        &state.thumbs_dir,
        &state.preview_dir,
    ] {
        if dir.exists() {
            tokio::fs::remove_dir_all(dir).await?;
        }
        tokio::fs::create_dir_all(dir).await?;
    }
    Ok(Json(json!({"ok": true})))
}
