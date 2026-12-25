//! `system` 域业务逻辑：系统信息、应用设置（含开机自启副作用）、打开窗口、退出、清缓存。
//!
//! 不依赖 axum；桌面集成（托盘 / 自启 / 打开窗口）经 [`crate::desktop`]。

use std::sync::Arc;

use crate::core::config::AppSettings;
use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::desktop;
use crate::schema::system::{
    OpenMode, OpenResult, SystemInfo, SystemSettings, SystemSettingsRequest,
};
use crate::utils::display_path;

/// `GET /api/system/info`：版本 / 端口 / 目录 / 凭据状态 / 桌面集成状态。
pub async fn info(state: &Arc<AppState>) -> SystemInfo {
    SystemInfo {
        name: "Cirrus".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        port: state.port,
        base_url: format!("http://127.0.0.1:{}", state.port),
        config_dir: display_path(&state.config_dir),
        cache_dir: display_path(&state.cache_dir),
        logged_in: state.logged_in(),
        account: state.credentials().map(|c| c.account.clone()),
        enable_thumbs: state.settings.read().unwrap().enable_thumbs,
        tray: desktop::tray_available(),
        app_installed: desktop::app_installed(),
        log_path: crate::log_path().map(|p| p.display().to_string()),
    }
}

/// `GET /api/system/settings`：启动相关的应用设置。
pub async fn settings(state: &Arc<AppState>) -> SystemSettings {
    let s = state.settings.read().unwrap().clone();
    SystemSettings::from(&s)
}

/// `PUT /api/system/settings`：保存应用设置；「开机自启」的开关会同步
/// 创建 / 删除启动项快捷方式。
pub async fn update_settings(
    state: &Arc<AppState>,
    dto: SystemSettingsRequest,
) -> ApiResult<SystemSettings> {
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
        if autostart_changed && let Err(e) = desktop::set_autostart(current.autostart).await {
            tracing::warn!("回滚启动项失败：{e}");
        }
        return Err(ApiError::internal(format!("保存设置失败：{e}")));
    }
    desktop::sync_tray_autostart(next.autostart);
    Ok(SystemSettings::from(&next))
}

/// `POST /api/system/open`：打开（或聚焦）应用窗口。已安装为 PWA 时启动
/// PWA（mode = `app`），否则打开默认浏览器（mode = `browser`）。
pub async fn open(state: &Arc<AppState>) -> ApiResult<OpenResult> {
    // `desktop::open_window` 给的是字符串（`app` / `browser`），在接口边界收敛成枚举。
    let mode = match desktop::open_window(state).await {
        "browser" => OpenMode::Browser,
        _ => OpenMode::App,
    };
    Ok(OpenResult { ok: true, mode })
}

/// `POST /api/system/quit`：优雅退出程序（托盘菜单「退出」走同一出口）。
pub fn quit() {
    desktop::request_quit();
}

/// `POST /api/system/clear-cache`：清空临时缓存目录。
///
/// 进行中的传输任务的本地文件会被一并删除（云端不受影响）。
pub async fn clear_cache(state: &Arc<AppState>) -> ApiResult<()> {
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
    Ok(())
}
