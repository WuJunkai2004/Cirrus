//! WebDAV 设置的读写（`GET` / `PUT /api/system/webdav`）：校验、持久化、启停服务。

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::{AppSettings, WebdavSettings};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::webdav;

/// `PUT /api/system/webdav` 的请求体。
///
/// `password` 可省略：省略 / null / 空串 = 不改密码；非空 = 设置新密码。
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct WebdavSettingsDto {
    pub enabled: bool,
    pub public: bool,
    pub read_only: bool,
    /// 用宽类型接收，范围由 `build_settings` 校验：serde 层拒绝的话，错误是纯文本而不是统一的 JSON。
    pub port: i64,
    pub username: String,
    pub password: Option<String>,
}

/// `GET /api/system/webdav`：当前设置与运行状态。
pub async fn get(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    Ok(Json(snapshot_json(&state)))
}

/// `PUT /api/system/webdav`：更新设置并立即生效。
pub async fn put(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<WebdavSettingsDto>,
) -> ApiResult<Json<Value>> {
    let current = state.webdav_settings.read().unwrap().clone();
    // 新密码先过 argon2（可能失败）；构建与校验保持纯函数，便于单测。
    let next = match dto.password.as_deref() {
        Some(password) if !password.is_empty() => {
            let hash = webdav::auth::hash_password(password)
                .map_err(|e| ApiError::internal(format!("密码哈希失败：{e}")))?;
            build_settings(&current, &dto, Some(&hash))?
        }
        _ => build_settings(&current, &dto, None)?,
    };

    // 先落盘（其他字段原样保留），失败时不做任何状态调整。
    // 读锁的克隆必须先绑定成局部变量：写进 replace_settings 的实参里，守卫会活到语句结束，
    // 和它内部的写锁自锁，之后所有读设置的请求全部挂起。
    let base = state.settings.read().unwrap().clone();
    state
        .replace_settings(AppSettings {
            webdav: next.clone(),
            ..base
        })
        .map_err(|e| ApiError::internal(format!("保存设置失败：{e}")))?;
    *state.webdav_settings.write().unwrap() = next.clone();

    // 按新设置调整监听。std 锁不能跨 await，先把实例 take 出来再决定停 / 起 / 保持。
    let running = state.webdav.lock().unwrap().take();
    if !next.enabled {
        if let Some(instance) = running {
            webdav::stop(instance).await;
            tracing::info!("WebDAV 服务已关闭");
        }
        *state.webdav_error.lock().unwrap() = None;
    } else if let Some(instance) = running {
        if need_restart(&current, &next) {
            webdav::stop(instance).await;
            start_and_store(&state, &next).await;
        } else {
            // 运行相关字段没变：放回实例，监听不中断。
            *state.webdav.lock().unwrap() = Some(instance);
            *state.webdav_error.lock().unwrap() = None;
        }
    } else {
        start_and_store(&state, &next).await;
    }

    Ok(Json(snapshot_json(&state)))
}

/// 启动时按配置自动开启 WebDAV（失败只记录，不影响主服务）。
pub async fn autostart(state: Arc<AppState>) {
    let settings = state.webdav_settings.read().unwrap().clone();
    if !settings.enabled {
        return;
    }
    tracing::info!("WebDAV 服务随主服务启动");
    start_and_store(&state, &settings).await;
}

/// 启动 WebDAV 监听并把结果写入共享状态；失败只记录原因，不返回错误。
///
/// 设置此时已经落盘，下次启动会按 `enabled` 再次尝试。
async fn start_and_store(state: &Arc<AppState>, settings: &WebdavSettings) {
    match webdav::start(Arc::clone(state), settings).await {
        Ok(instance) => {
            *state.webdav.lock().unwrap() = Some(instance);
            *state.webdav_error.lock().unwrap() = None;
            tracing::info!("WebDAV 服务已启动（端口 {}）", settings.port);
        }
        Err(reason) => {
            *state.webdav.lock().unwrap() = None;
            *state.webdav_error.lock().unwrap() = Some(reason.clone());
            tracing::warn!("WebDAV 服务启动失败：{reason}");
        }
    }
}

/// 根据请求体构建新设置（纯函数）。
///
/// `new_password_hash` 是本次显式提供的新密码的哈希；未提供时沿用当前哈希。
/// 校验失败返回 400，调用方保证此时不改动任何状态。
fn build_settings(
    current: &WebdavSettings,
    dto: &WebdavSettingsDto,
    new_password_hash: Option<&str>,
) -> Result<WebdavSettings, ApiError> {
    if !(1..=65535).contains(&dto.port) {
        return Err(ApiError::bad_request("端口必须在 1~65535 之间"));
    }
    let username = dto.username.trim();
    if username.contains(':') {
        return Err(ApiError::bad_request("用户名不能包含冒号"));
    }
    let password_hash = match new_password_hash {
        Some(hash) => hash.to_string(),
        None => current.password_hash.clone(),
    };
    let next = WebdavSettings {
        enabled: dto.enabled,
        public: dto.public,
        read_only: dto.read_only,
        port: dto.port as u16,
        username: username.to_string(),
        password_hash,
    };
    if dto.enabled && !next.has_credentials() {
        let missing = if next.username.is_empty() && next.password_hash.is_empty() {
            "用户名和密码"
        } else if next.username.is_empty() {
            "用户名"
        } else {
            "密码"
        };
        return Err(ApiError::bad_request(format!("开启服务需要先设置{missing}")));
    }
    Ok(next)
}

/// 运行中的监听是否需要重启才能应用新设置（纯函数）。
///
/// 只比较影响监听与认证的字段；`enabled` 的启停由调用方单独处理。
fn need_restart(old: &WebdavSettings, new: &WebdavSettings) -> bool {
    old.port != new.port
        || old.public != new.public
        || old.read_only != new.read_only
        || old.username != new.username
        || old.password_hash != new.password_hash
}

/// 当前设置与运行状态的响应体（GET / PUT 共用）。
fn snapshot_json(state: &AppState) -> Value {
    let settings = state.webdav_settings.read().unwrap().clone();
    let (running, urls) = match &*state.webdav.lock().unwrap() {
        Some(instance) => (true, webdav::urls(instance)),
        None => (false, Vec::new()),
    };
    let error = state.webdav_error.lock().unwrap().clone();
    json!({
        "enabled": settings.enabled,
        "public": settings.public,
        "read_only": settings.read_only,
        "port": settings.port,
        "username": settings.username,
        "password_set": !settings.password_hash.is_empty(),
        "running": running,
        "error": error,
        "urls": urls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    fn dto(username: &str, password: Option<&str>) -> WebdavSettingsDto {
        WebdavSettingsDto {
            enabled: true,
            public: false,
            read_only: false,
            port: i64::from(config::DEFAULT_WEBDAV_PORT),
            username: username.to_string(),
            password: password.map(str::to_string),
        }
    }

    fn current() -> WebdavSettings {
        WebdavSettings {
            enabled: false,
            public: false,
            read_only: false,
            port: config::DEFAULT_WEBDAV_PORT,
            username: String::new(),
            password_hash: String::new(),
        }
    }

    #[test]
    fn builds_valid_settings_and_trims_username() {
        let mut cur = current();
        cur.password_hash = "$argon2id$old".to_string();
        let next = build_settings(&cur, &dto("  me  ", None), None).unwrap();
        assert_eq!(next.username, "me");
        assert_eq!(next.port, config::DEFAULT_WEBDAV_PORT);
        assert!(next.enabled);
        assert!(!next.public);
        assert!(!next.read_only);
        assert_eq!(next.password_hash, "$argon2id$old");
    }

    #[test]
    fn keeps_existing_hash_without_new_password() {
        let mut cur = current();
        cur.password_hash = "$argon2id$old".to_string();
        let next = build_settings(&cur, &dto("me", None), None).unwrap();
        assert_eq!(next.password_hash, "$argon2id$old");
        // 显式空串同样表示不改密码。
        let next = build_settings(&cur, &dto("me", Some("")), None).unwrap();
        assert_eq!(next.password_hash, "$argon2id$old");
    }

    #[test]
    fn accepts_new_password_hash() {
        // 新密码的真实哈希走 argon2（webdav::auth::hash_password），单测里直接传哈希值。
        let next = build_settings(&current(), &dto("me", None), Some("$argon2id$new")).unwrap();
        assert_eq!(next.password_hash, "$argon2id$new");
    }

    #[test]
    fn rejects_zero_port() {
        let mut d = dto("me", None);
        d.port = 0;
        let err = build_settings(&current(), &d, None).unwrap_err();
        assert!(err.message.contains("端口"), "实际消息：{}", err.message);
    }

    #[test]
    fn rejects_out_of_range_port() {
        for port in [-1, 70000] {
            let mut d = dto("me", None);
            d.port = port;
            let err = build_settings(&current(), &d, None).unwrap_err();
            assert!(err.message.contains("端口"), "实际消息：{}", err.message);
        }
    }

    #[test]
    fn rejects_username_with_colon() {
        let err = build_settings(&current(), &dto("a:b", None), None).unwrap_err();
        assert!(err.message.contains("冒号"), "实际消息：{}", err.message);
    }

    #[test]
    fn rejects_enable_without_credentials() {
        // 两者都缺。
        let err = build_settings(&current(), &dto("", None), None).unwrap_err();
        assert!(err.message.contains("用户名和密码"), "实际消息：{}", err.message);
        // 只缺用户名（密码已设置过）。
        let mut cur = current();
        cur.password_hash = "$argon2id$old".to_string();
        let err = build_settings(&cur, &dto("  ", None), None).unwrap_err();
        assert!(
            err.message.contains("用户名") && !err.message.contains("密码"),
            "实际消息：{}",
            err.message
        );
        // 只缺密码（本次也没提供新密码）。
        let err = build_settings(&current(), &dto("me", None), None).unwrap_err();
        assert!(
            err.message.contains("密码") && !err.message.contains("用户名"),
            "实际消息：{}",
            err.message
        );
    }

    #[test]
    fn allows_disable_without_credentials() {
        let mut d = dto("", None);
        d.enabled = false;
        let next = build_settings(&current(), &d, None).unwrap();
        assert!(!next.enabled);
        assert!(next.username.is_empty());
    }

    #[test]
    fn restarts_only_when_runtime_fields_change() {
        let old = WebdavSettings {
            enabled: true,
            public: false,
            read_only: false,
            port: 13980,
            username: "me".to_string(),
            password_hash: "h".to_string(),
        };
        // 仅 enabled 变化：由调用方直接启停，不走重启判定。
        let mut new = old.clone();
        new.enabled = false;
        assert!(!need_restart(&old, &new));
        // 运行相关字段逐一变化：都需要重启。
        let mut new = old.clone();
        new.port = 13981;
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.public = true;
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.read_only = true;
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.username = "you".to_string();
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.password_hash = "h2".to_string();
        assert!(need_restart(&old, &new));
        // 完全相同：不重启。
        assert!(!need_restart(&old, &old));
    }
}
