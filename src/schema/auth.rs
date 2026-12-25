//! `auth` 域的接口形态（请求 / 响应）。

use serde::{Deserialize, Serialize};

use crate::security::remote::SessionInfo;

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
