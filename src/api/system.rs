//! 系统信息、应用设置、打开窗口与退出。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use super::dto;
use crate::config::AppSettings;
use crate::desktop;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util::display_path;

/// `GET /api/system/info` 的响应：版本 / 端口 / 目录 / 凭据状态 / 桌面集成状态。
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SystemInfo {
    /// 恒为 `Cirrus`。
    pub name: String,
    pub version: String,
    /// 本次实际监听的端口（首选端口被占用时自动 +1 过的最终值）。
    pub port: u16,
    /// 本机访问入口（`http://127.0.0.1:<port>`）。
    pub base_url: String,
    pub config_dir: String,
    pub cache_dir: String,
    /// 139 凭据是否已配置且可用。
    pub logged_in: bool,
    /// 登录的 139 账号；未登录时为 null。
    pub account: Option<String>,
    /// 缩略图代理的总开关（设置项，截图 / 缩略图接口都看它）。
    pub enable_thumbs: bool,
    /// 托盘图标是否已创建（当前平台不支持时为 false）。
    pub tray: bool,
    /// 是否已安装为应用（PWA）。
    pub app_installed: bool,
    /// 日志文件路径；无法写日志时为 null。
    pub log_path: Option<String>,
}

/// `GET /api/system/settings` 的响应：启动相关的应用设置（落在 config.toml）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SystemSettings {
    /// 启动后打开窗口（命令行 `--hidden` 可临时关闭）。
    pub auto_open: bool,
    /// 登录系统时自动启动到托盘；只有托盘可用（`/api/system/info` 的 `tray`）时可开启。
    pub autostart: bool,
}

impl From<&AppSettings> for SystemSettings {
    fn from(settings: &AppSettings) -> Self {
        Self {
            auto_open: settings.auto_open,
            autostart: settings.autostart,
        }
    }
}

/// `PUT /api/system/settings` 的请求体：两个字段都可省略，省略按 false 处理。
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SystemSettingsRequest {
    pub auto_open: bool,
    pub autostart: bool,
}

/// 打开窗口的方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OpenMode {
    /// 已启动 PWA。
    App,
    /// 打开了默认浏览器。
    Browser,
}

/// `POST /api/system/open` 的响应：打开（或聚焦）应用窗口的结果。
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct OpenResult {
    pub ok: bool,
    pub mode: OpenMode,
}

/// `GET /api/system/info`：版本 / 端口 / 目录 / 凭据状态 / 桌面集成状态。
pub async fn info(State(state): State<Arc<AppState>>) -> Json<SystemInfo> {
    Json(SystemInfo {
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
    })
}

/// `GET /api/system/settings`：启动相关的应用设置。
pub async fn settings(State(state): State<Arc<AppState>>) -> ApiResult<Json<SystemSettings>> {
    let s = state.settings.read().unwrap().clone();
    Ok(Json(SystemSettings::from(&s)))
}

/// `PUT /api/system/settings`：保存应用设置；「开机自启」的开关会同步
/// 创建 / 删除启动项快捷方式。
pub async fn update_settings(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SystemSettingsRequest>,
) -> ApiResult<Json<SystemSettings>> {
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
    Ok(Json(SystemSettings::from(&next)))
}

/// `POST /api/system/open`：打开（或聚焦）应用窗口。已安装为 PWA 时启动
/// PWA（mode = `app`），否则打开默认浏览器（mode = `browser`）。
pub async fn open(State(state): State<Arc<AppState>>) -> ApiResult<Json<OpenResult>> {
    // `desktop::open_window` 给的是字符串（`app` / `browser`），在接口边界收敛成枚举。
    let mode = match desktop::open_window(&state).await {
        "browser" => OpenMode::Browser,
        _ => OpenMode::App,
    };
    Ok(Json(OpenResult { ok: true, mode }))
}

/// `POST /api/system/quit`：优雅退出程序（托盘菜单「退出」走同一出口）。
pub async fn quit(State(_state): State<Arc<AppState>>) -> ApiResult<Json<dto::OkResult>> {
    desktop::request_quit();
    Ok(Json(dto::OkResult { ok: true }))
}

/// `POST /api/system/clear-cache`：清空临时缓存目录。
///
/// 进行中的传输任务的本地文件会被一并删除（云端不受影响）。
pub async fn clear_cache(State(state): State<Arc<AppState>>) -> ApiResult<Json<dto::OkResult>> {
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
    Ok(Json(dto::OkResult { ok: true }))
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // GET /api/system/info
    c.response::<SystemInfo>("GET /api/system/info");
    // GET /api/system/settings（响应两个字段恒在）
    c.response::<SystemSettings>("GET /api/system/settings");
    // PUT /api/system/settings（请求体两个字段都可省略）
    c.response::<SystemSettings>("PUT /api/system/settings");
    c.request::<SystemSettingsRequest>("PUT /api/system/settings");
    // POST /api/system/open
    c.response::<OpenResult>("POST /api/system/open");
    // POST /api/system/quit、POST /api/system/clear-cache
    c.response::<dto::OkResult>("POST /api/system/quit");
    c.response::<dto::OkResult>("POST /api/system/clear-cache");
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// 响应的键名与可空性锁死（旧 `json!` 形态，各字段样本值互不相同）。
    #[test]
    fn system_info_shape_is_locked() {
        let info = SystemInfo {
            name: "Cirrus".to_string(),
            version: "1.2.3".to_string(),
            port: 13900,
            base_url: "http://127.0.0.1:13900".to_string(),
            config_dir: "C:\\配置\\cirrus".to_string(),
            cache_dir: "C:\\缓存\\cirrus".to_string(),
            logged_in: true,
            account: Some("139****0001".to_string()),
            enable_thumbs: false,
            tray: true,
            app_installed: false,
            log_path: Some("C:\\缓存\\logs\\cirrus.log".to_string()),
        };
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            json!({
                "name": "Cirrus",
                "version": "1.2.3",
                "port": 13900,
                "base_url": "http://127.0.0.1:13900",
                "config_dir": "C:\\配置\\cirrus",
                "cache_dir": "C:\\缓存\\cirrus",
                "logged_in": true,
                "account": "139****0001",
                "enable_thumbs": false,
                "tray": true,
                "app_installed": false,
                "log_path": "C:\\缓存\\logs\\cirrus.log",
            })
        );
        // 未登录 / 写不了日志时 account / log_path 发 null，但键恒在。
        let bare = SystemInfo {
            account: None,
            log_path: None,
            ..info
        };
        let value = serde_json::to_value(&bare).unwrap();
        assert_eq!(value.get("account"), Some(&Value::Null));
        assert_eq!(value.get("log_path"), Some(&Value::Null));
    }

    #[test]
    fn system_settings_shape_is_locked() {
        let settings = SystemSettings {
            auto_open: true,
            autostart: false,
        };
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            json!({"auto_open": true, "autostart": false})
        );
    }

    #[test]
    fn open_result_shape_is_locked() {
        let opened = OpenResult {
            ok: true,
            mode: OpenMode::App,
        };
        assert_eq!(
            serde_json::to_value(&opened).unwrap(),
            json!({"ok": true, "mode": "app"})
        );
        let browser = OpenResult {
            mode: OpenMode::Browser,
            ..opened
        };
        assert_eq!(
            serde_json::to_value(&browser).unwrap(),
            json!({"ok": true, "mode": "browser"})
        );
    }

    /// 请求体两个字段都可省略（省略按 false），与旧的 `SystemSettingsRequest` 行为一致。
    #[test]
    fn settings_request_fields_are_omittable() {
        let empty: SystemSettingsRequest = serde_json::from_value(json!({})).unwrap();
        assert!(!empty.auto_open && !empty.autostart);
        let full: SystemSettingsRequest =
            serde_json::from_value(json!({"auto_open": true, "autostart": true})).unwrap();
        assert!(full.auto_open && full.autostart);
    }
}
