//! 登录与凭据状态管理。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use super::dto;
use crate::error::{ApiError, ApiResult};
use crate::remote::{Session, SessionInfo};
use crate::state::AppState;

/// `GET /api/auth/status` 的响应（绝不回传 token 本体）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AuthStatus {
    /// 139 凭据是否已配置且可用（账号会话也算已登录）。
    pub logged_in: bool,
    /// 登录的 139 账号；未登录或账号会话（不外泄 139 的信息）时为 null。
    pub account: Option<String>,
    /// token 到期时间（Unix 毫秒；cloud139 存的就是毫秒）；未登录或账号会话时为 null。
    pub token_expire_time: Option<i64>,
    /// token 是否临近到期、下次取客户端时会续期；账号会话恒为 false。
    pub refresh_due: bool,
    /// 当前会话（种类 / 名字 / 根文件夹 / 权限）。
    pub session: SessionInfo,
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
            session: session.info(),
        },
        None => AuthStatus {
            logged_in: false,
            account: None,
            token_expire_time: None,
            refresh_due: false,
            session: session.info(),
        },
    };
    Json(status)
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct LoginRequest {
    /// 粘贴的 authorization 值、带 `Basic ` 前缀的值或整条 Cookie 串。
    pub token: String,
}

/// `POST /api/auth/login` 的响应。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct LoginResult {
    pub ok: bool,
    /// 登录成功的 139 账号（手机号）。
    pub account: String,
}

/// `POST /api/auth/login`：验证并保存凭据。
///
/// 接受原始 authorization 值、带 `Basic ` 前缀的值或整条 Cookie 串
/// （后端负责解析出 `authorization` 的值再交给 cloud139 校验）。
pub async fn login(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<LoginRequest>,
) -> ApiResult<Json<LoginResult>> {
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
    Ok(Json(LoginResult {
        ok: true,
        account: config.account,
    }))
}

/// `POST /api/auth/logout`：清除内存与磁盘凭据。
pub async fn logout(State(state): State<Arc<AppState>>) -> Json<dto::OkResult> {
    state.clear_credentials().await;
    Json(dto::OkResult { ok: true })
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
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // GET /api/auth/status（SessionInfo / SessionKind 随它嵌套进 $defs，方向沿用根）
    c.response::<AuthStatus>("GET /api/auth/status");
    // POST /api/auth/login
    c.request::<LoginRequest>("POST /api/auth/login");
    c.response::<LoginResult>("POST /api/auth/login");
    // POST /api/auth/logout
    c.response::<dto::OkResult>("POST /api/auth/logout");
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// 响应的键名与可空性锁死（旧 `json!` 形态，各字段样本值互不相同；
    /// `session` 字段的形态在 `remote.rs` 里另有测试）。
    #[test]
    fn auth_status_shape_is_locked() {
        let status = AuthStatus {
            logged_in: true,
            account: Some("139****0001".to_string()),
            token_expire_time: Some(1_790_000_000_000),
            refresh_due: true,
            session: Session::local().info(),
        };
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value.get("logged_in"), Some(&json!(true)));
        assert_eq!(value.get("account"), Some(&json!("139****0001")));
        assert_eq!(
            value.get("token_expire_time"),
            Some(&json!(1_790_000_000_000i64))
        );
        assert_eq!(value.get("refresh_due"), Some(&json!(true)));
        // session 键恒在、是对象（本机 = kind local / 名字 null / 根 /）。
        let session = value.get("session").expect("session 键恒在");
        assert_eq!(session.get("kind"), Some(&json!("local")));
        assert_eq!(session.get("name"), Some(&Value::Null));
        assert_eq!(session.get("root"), Some(&json!("/")));

        // 未登录：account / token_expire_time 发 null，但键恒在。
        let bare = AuthStatus {
            logged_in: false,
            account: None,
            token_expire_time: None,
            refresh_due: false,
            session: Session::owner_remote().info(),
        };
        let value = serde_json::to_value(&bare).unwrap();
        assert_eq!(value.get("account"), Some(&Value::Null));
        assert_eq!(value.get("token_expire_time"), Some(&Value::Null));
        assert_eq!(
            value.get("session").unwrap().get("kind"),
            Some(&json!("owner"))
        );
    }

    /// `POST /api/auth/login` 的响应形态锁死。
    #[test]
    fn login_result_shape_is_locked() {
        let result = LoginResult {
            ok: true,
            account: "139****0002".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({"ok": true, "account": "139****0002"})
        );
    }

    /// 请求体形态锁死（后端能接受这个形态）。
    #[test]
    fn login_dto_shape_is_locked() {
        let parsed: LoginRequest =
            serde_json::from_value(json!({"token": "Basic Zm9vOmJhcg=="})).expect("应可解析");
        assert_eq!(parsed.token, "Basic Zm9vOmJhcg==");
    }
}
