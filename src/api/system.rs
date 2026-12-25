//! 系统信息 / 设置 / 打开窗口 / 退出 / 清缓存的 HTTP 入口（业务在 [`crate::service::system`]）。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::base as dto;
use crate::schema::system::{OpenResult, SystemInfo, SystemSettings, SystemSettingsRequest};
use crate::service::system as system_service;

/// `GET /api/system/info`。
pub async fn info(State(state): State<Arc<AppState>>) -> Json<SystemInfo> {
    Json(system_service::info(&state).await)
}

/// `GET /api/system/settings`。
pub async fn settings(State(state): State<Arc<AppState>>) -> ApiResult<Json<SystemSettings>> {
    Ok(Json(system_service::settings(&state).await))
}

/// `POST /api/system/settings`：保存应用设置（开机自启同步启动项）。
pub async fn update_settings(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SystemSettingsRequest>,
) -> ApiResult<Json<SystemSettings>> {
    Ok(Json(system_service::update_settings(&state, dto).await?))
}

/// `POST /api/system/open`：打开（或聚焦）应用窗口。
pub async fn open(State(state): State<Arc<AppState>>) -> ApiResult<Json<OpenResult>> {
    Ok(Json(system_service::open(&state).await?))
}

/// `POST /api/system/quit`：优雅退出程序。
pub async fn quit(State(_state): State<Arc<AppState>>) -> ApiResult<Json<dto::OkResult>> {
    system_service::quit();
    Ok(Json(dto::OkResult { ok: true }))
}

/// `POST /api/system/clear-cache`：清空临时缓存目录。
pub async fn clear_cache(State(state): State<Arc<AppState>>) -> ApiResult<Json<dto::OkResult>> {
    system_service::clear_cache(&state).await?;
    Ok(Json(dto::OkResult { ok: true }))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::schema::system::{
        OpenMode, OpenResult, SystemInfo, SystemSettings, SystemSettingsRequest,
    };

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
