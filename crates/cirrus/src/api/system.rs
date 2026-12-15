//! 系统信息、应用设置、打开窗口与退出。

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::AppSettings;
use crate::desktop;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util::display_path;

/// `GET /api/system/info`：版本 / 端口 / 目录 / 凭据状态 / 桌面集成状态。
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
        "enable_thumbs": state.settings.read().unwrap().enable_thumbs,
        "tray": desktop::tray_available(),
        "app_installed": desktop::app_installed(),
        "log_path": crate::log_path().map(|p| p.display().to_string()),
    }))
}

/// `GET/PUT /api/system/settings` 的请求 / 响应体。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SystemSettingsDto {
    pub auto_open: bool,
    pub autostart: bool,
}

/// `GET /api/system/settings`：启动相关的应用设置。
pub async fn settings(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let s = state.settings.read().unwrap();
    Ok(Json(settings_json(&s)))
}

/// `PUT /api/system/settings`：保存应用设置；「开机自启」的开关会同步
/// 创建 / 删除启动项快捷方式。
pub async fn update_settings(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SystemSettingsDto>,
) -> ApiResult<Json<Value>> {
    let current = state.settings.read().unwrap().clone();
    if dto.autostart && !desktop::autostart_supported() {
        return Err(ApiError::bad_request("当前平台不支持开机自启"));
    }
    // 顺序为「先副作用、再一次性落盘」：落盘失败时回滚副作用，保证
    // config.toml 与实际的启动项始终保持一致，不停在半截状态。
    let autostart_changed = dto.autostart != current.autostart;
    if autostart_changed {
        desktop::set_autostart(dto.autostart)
            .await
            .map_err(|e| ApiError::bad_request(format!("更新启动项失败：{e}")))?;
    }
    let next = AppSettings {
        auto_open: dto.auto_open,
        autostart: dto.autostart,
        ..current.clone()
    };
    if let Err(e) = state.replace_settings(next.clone()) {
        if autostart_changed
            && let Err(e) = desktop::set_autostart(current.autostart).await
        {
            tracing::warn!("回滚启动项失败：{e}");
        }
        return Err(ApiError::internal(format!("保存设置失败：{e}")));
    }
    desktop::sync_tray_autostart(next.autostart);
    Ok(Json(settings_json(&next)))
}

/// `POST /api/system/open`：打开（或聚焦）应用窗口。已安装为 PWA 时启动
/// PWA（mode = `app`），否则打开默认浏览器（mode = `browser`）。
pub async fn open(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let mode = desktop::open_window(&state).await;
    Ok(Json(json!({ "ok": true, "mode": mode })))
}

/// `POST /api/system/quit`：优雅退出程序（托盘菜单「退出」走同一出口）。
pub async fn quit(State(_state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    desktop::request_quit();
    Ok(Json(json!({ "ok": true })))
}

/// 设置的响应体（GET / PUT 共用）。
fn settings_json(settings: &AppSettings) -> Value {
    json!({
        "auto_open": settings.auto_open,
        "autostart": settings.autostart,
    })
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
