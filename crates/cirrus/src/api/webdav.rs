//! WebDAV 服务开关的读写：校验、持久化、快照热替换。
//!
//! - `GET / PUT /api/system/webdav`：服务开关。账号是全局的（既能登 WebDAV 也能
//!   登网页），不归这个接口管，见 `api::accounts`。
//!
//! 服务挂在主服务的 `/dav` 路径下（没有独立监听）：生效 = 把一份
//! [`webdav::DavService`] 快照放进共享状态。顺序固定为「先构建新快照
//! （失败即拒绝，什么都不落盘）→ 落盘 → 替换快照」，保证失败时不留半成品。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::{Account, AppSettings, WebdavSettings};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::webdav;

/// `PUT /api/system/webdav` 的请求体。请求里多出来的旧字段（public / port /
/// username / password / read_only / users）由 serde 忽略。
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct WebdavSettingsDto {
    pub enabled: bool,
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
    let accounts = state.remote.accounts();
    // 构建与校验保持纯函数，便于单测。
    let next = build_settings(&dto, &accounts)?;

    // 先构建新快照：失败 → 400，此时什么都不落盘、状态不变。
    let next_service = if next.enabled {
        Some(Arc::new(
            webdav::DavService::new(&state, &accounts).map_err(ApiError::bad_request)?,
        ))
    } else {
        None
    };

    // 落盘（其他字段原样保留），失败时不做任何状态调整。
    // 读锁的克隆必须先绑定成局部变量：写进 replace_settings 的实参里，守卫会活到语句结束，
    // 和它内部的写锁自锁，之后所有读设置的请求全部挂起。
    let base = state.settings.read().unwrap().clone();
    state
        .replace_settings(AppSettings {
            webdav: next.clone(),
            ..base
        })
        .map_err(|e| ApiError::internal(format!("保存设置失败：{e}")))?;

    // 替换服务快照：开启 = 新快照，关闭 = None。进行中的请求拿着旧快照继续处理完。
    *state.webdav.write().unwrap() = next_service;

    Ok(Json(snapshot_json(&state)))
}

/// 启动时按配置自动开启 WebDAV（挂在 `/dav`；构建失败只记录并保持关闭，
/// 不改配置，下次启动按 `enabled` 再试）。
pub fn autostart(state: Arc<AppState>) {
    let settings = state.webdav_settings.read().unwrap().clone();
    if !settings.enabled {
        return;
    }
    let accounts = state.remote.accounts();
    match webdav::DavService::new(&state, &accounts) {
        Ok(service) => {
            *state.webdav.write().unwrap() = Some(Arc::new(service));
            tracing::info!("WebDAV 服务已随主服务开启（/dav）");
        }
        Err(reason) => {
            tracing::error!("WebDAV 服务开启失败：{reason}");
        }
    }
}

/// 根据请求体构建新设置（纯函数）。
///
/// 请求里多出来的旧字段（public / port）由 serde 忽略——WebDAV 已并入主服务
/// `/dav` 路径，没有独立监听了。校验失败返回 400，调用方保证此时不改动任何状态。
/// 不变量：开启服务 ⇒ 至少一个带 WebDAV 权限的账号。
fn build_settings(
    dto: &WebdavSettingsDto,
    accounts: &[Account],
) -> Result<WebdavSettings, ApiError> {
    let next = WebdavSettings {
        enabled: dto.enabled,
    };
    if dto.enabled
        && !accounts
            .iter()
            .any(|a| a.dav_readable() || a.dav_writable())
    {
        return Err(ApiError::bad_request("开启服务需要先添加 WebDAV 账号"));
    }
    Ok(next)
}

/// 当前设置与运行状态的响应体（GET / PUT 共用）。
fn snapshot_json(state: &AppState) -> Value {
    let settings = state.webdav_settings.read().unwrap().clone();
    json!({
        "enabled": settings.enabled,
    })
}

/// 归一化根目录（纯函数）：合并多余的 `/`、去掉末尾的 `/`，根本身保留 `/`。
/// 必须以 `/` 开头，段不能是 `.` / `..`——根目录必须是明确的文件夹路径，
/// 这也保证它拼进任何子路径都不会越出根目录。不校验它在云端是否存在
/// （用户从「选择云端文件夹」对话框里选）。
pub(crate) fn normalize_root(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('/') {
        return Err(ApiError::bad_request("根目录必须以 / 开头"));
    }
    let mut segments = Vec::new();
    for segment in trimmed.split('/') {
        match segment {
            "" => {}
            "." | ".." => return Err(ApiError::bad_request("根目录不能包含 . 或 .. 段")),
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return Ok("/".to_string());
    }
    Ok(format!("/{}", segments.join("/")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Permission;

    fn dto(enabled: bool) -> WebdavSettingsDto {
        WebdavSettingsDto { enabled }
    }

    fn account(permissions: &[Permission]) -> Account {
        Account {
            id: "subid001".into(),
            name: "alice".into(),
            password_hash: "$argon2id$alice".into(),
            permissions: permissions.to_vec(),
            ..Account::default()
        }
    }

    // ---------- 服务设置（PUT 的纯函数部分） ----------

    #[test]
    fn builds_valid_settings() {
        let next = build_settings(&dto(true), &[account(&[Permission::DavRead])]).unwrap();
        assert!(next.enabled);
    }

    /// 不变量：开启服务 ⇒ 至少一个带 WebDAV 权限的账号（只有网页权限的不算）。
    #[test]
    fn rejects_enable_without_dav_accounts() {
        let err = build_settings(&dto(true), &[]).unwrap_err();
        assert!(
            err.message.contains("开启服务需要先添加 WebDAV 账号"),
            "实际消息：{}",
            err.message
        );
        let web_only = account(&[Permission::Web, Permission::WebUpload]);
        assert!(build_settings(&dto(true), std::slice::from_ref(&web_only)).is_err());
    }

    /// 账号的权限表没补齐隐含项（手改的配置）也算带 WebDAV 权限。
    #[test]
    fn allows_enable_with_unclosed_dav_permission() {
        let next = build_settings(&dto(true), &[account(&[Permission::DavWrite])]).unwrap();
        assert!(next.enabled);
    }

    /// 服务没开时不要求有账号。
    #[test]
    fn allows_disable_without_accounts() {
        let next = build_settings(&dto(false), &[]).unwrap();
        assert!(!next.enabled);
    }

    // ---------- 根目录归一化 ----------

    #[test]
    fn normalizes_root() {
        assert_eq!(normalize_root("/").unwrap(), "/");
        assert_eq!(normalize_root("//").unwrap(), "/");
        assert_eq!(normalize_root("/相册/旅行").unwrap(), "/相册/旅行");
        assert_eq!(normalize_root("/相册//旅行/").unwrap(), "/相册/旅行");
        assert_eq!(normalize_root("  /相册  ").unwrap(), "/相册");
        assert!(normalize_root("相册").is_err());
        assert!(normalize_root("/相册/../秘密").is_err());
        assert!(normalize_root("/.").is_err());
        assert!(normalize_root("").is_err());
    }
}
