//! `auth` 域的业务逻辑：登录状态组装、凭据登录 / 登出。
//!
//! 不依赖 axum；139 凭据的解析与 cloud139 调用照仓规经 [`AppState::blocking`]。

use std::sync::Arc;

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::schema::auth::{AuthStatus, LoginRequest, LoginResult};
use crate::security::remote::Session;

/// `GET /api/auth/status`：组装登录状态。账号会话不外泄 139 的信息。
pub async fn status(state: &Arc<AppState>, session: &Session) -> AuthStatus {
    // 账号会话不外泄 139 的信息：139 账号名与 token 到期时间一律隐藏，
    // 续期状态同样不给（那是主人凭据的事）。
    let hide_139 = session.is_account();
    match state.credentials() {
        Some(config) => AuthStatus {
            logged_in: true,
            account: if hide_139 {
                None
            } else {
                Some(config.account.clone())
            },
            token_expire_time: if hide_139 {
                None
            } else {
                config.token_expire_time
            },
            refresh_due: !hide_139 && config.is_token_refresh_due(),
            session: session.info(),
        },
        None => AuthStatus {
            logged_in: false,
            account: None,
            token_expire_time: None,
            refresh_due: false,
            session: session.info(),
        },
    }
}

/// `POST /api/auth/login`：验证并保存凭据。
///
/// 接受原始 authorization 值、带 `Basic ` 前缀的值或整条 Cookie 串
/// （这里负责解析出 `authorization` 的值再交给 cloud139 校验）。
pub async fn login(state: &Arc<AppState>, dto: LoginRequest) -> ApiResult<LoginResult> {
    let token = extract_authorization(&dto.token);
    if token.is_empty() {
        return Err(ApiError::bad_request(
            "Token 为空，请粘贴 authorization 值或完整 Cookie",
        ));
    }
    // 库调用经阻塞线程桥接（见 AppState::blocking）。
    // 显式标注：1.92 对该闭包的推断不再收敛（1.88 可省略）。
    let config: cloud139::Config = state
        .blocking(move || tokio::runtime::Handle::current().block_on(cloud139::auth::login(&token)))
        .await??;
    state.install_credentials(config.clone()).await?;
    tracing::info!("账号 {} 登录成功", config.account);
    Ok(LoginResult {
        ok: true,
        account: config.account,
    })
}

/// `POST /api/auth/logout`：清除内存与磁盘凭据。
pub async fn logout(state: &Arc<AppState>) {
    state.clear_credentials().await;
}

/// 从用户粘贴的内容中提取 authorization 值（容忍整条 Cookie 串）。
fn extract_authorization(raw: &str) -> String {
    let raw = raw.trim();
    for pair in raw.split(';') {
        let pair = pair.trim();
        if let Some(value) = pair
            .strip_prefix("authorization=")
            .or_else(|| pair.strip_prefix("Authorization="))
            .or_else(|| pair.strip_prefix("AUTHORIZATION="))
        {
            return value.trim().trim_matches('"').to_string();
        }
    }
    raw.to_string()
}
