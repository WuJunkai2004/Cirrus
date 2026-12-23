//! 登录与凭据状态管理。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;

/// `GET /api/auth/status` 的响应（绝不回传 token 本体）。
#[derive(Serialize)]
pub struct AuthStatus {
    pub logged_in: bool,
    pub account: Option<String>,
    pub token_expire_time: Option<i64>,
    pub refresh_due: bool,
    /// 当前会话（种类 / 名字 / 根文件夹 / 权限），见 `Session::json`。
    pub session: serde_json::Value,
}

pub async fn status(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
) -> Json<AuthStatus> {
    // 账号会话不外泄 139 的信息：139 账号名与 token 到期时间一律隐藏，
    // 续期状态同样不给（那是主人凭据的事）。
    let hide_139 = session.is_account();
    let status = match state.credentials() {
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
            session: session.json(),
        },
        None => AuthStatus {
            logged_in: false,
            account: None,
            token_expire_time: None,
            refresh_due: false,
            session: session.json(),
        },
    };
    Json(status)
}

#[derive(Deserialize)]
pub struct LoginDto {
    pub token: String,
}

/// `POST /api/auth/login`：验证并保存凭据。
///
/// 接受原始 authorization 值、带 `Basic ` 前缀的值或整条 Cookie 串
/// （后端负责解析出 `authorization` 的值再交给 cloud139 校验）。
pub async fn login(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<LoginDto>,
) -> ApiResult<Json<serde_json::Value>> {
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
    Ok(Json(json!({"ok": true, "account": config.account})))
}

/// `POST /api/auth/logout`：清除内存与磁盘凭据。
pub async fn logout(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    state.clear_credentials().await;
    Json(json!({"ok": true}))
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

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(_c: &mut crate::api::contract::Contract) {}
