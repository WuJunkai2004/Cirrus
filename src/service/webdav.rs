//! `webdav` 域业务逻辑：WebDAV 服务开关的校验、持久化与快照热替换。
//!
//! 不依赖 axum。顺序固定「先构建新快照（失败即拒绝，什么都不落盘）→ 落盘 →
//! 替换快照」，失败时不留半成品。账号是全局的（见 `service::accounts`）。

use std::sync::Arc;

use crate::core::config::{Account, AppSettings, WebdavSettings};
use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::schema::webdav::{WebdavSettingsRequest, WebdavStatus};
use crate::webdav;

/// `GET /api/system/webdav`：当前设置与运行状态。
pub async fn get(state: &Arc<AppState>) -> ApiResult<WebdavStatus> {
    Ok(status(state))
}

/// `PUT /api/system/webdav`：更新设置并立即生效。
pub async fn put(state: &Arc<AppState>, dto: WebdavSettingsRequest) -> ApiResult<WebdavStatus> {
    let accounts = state.remote.accounts();
    // 构建与校验保持纯函数，便于单测。
    let next = build_settings(&dto, &accounts)?;

    // 先构建新快照：失败 → 400，此时什么都不落盘、状态不变。
    let next_service = if next.enabled {
        Some(Arc::new(
            webdav::DavService::new(state, &accounts).map_err(ApiError::bad_request)?,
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

    Ok(status(state))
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
    dto: &WebdavSettingsRequest,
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
fn status(state: &AppState) -> WebdavStatus {
    WebdavStatus {
        enabled: state.webdav_settings.read().unwrap().enabled,
    }
}

#[cfg(test)]
#[path = "../../test/service/webdav.rs"]
mod tests;
