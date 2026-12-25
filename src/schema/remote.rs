//! `remote` 域的接口形态（请求 / 响应）。

use serde::{Deserialize, Serialize};

use crate::core::config::RemoteSettings;

/// `GET` / `PUT /api/system/remote` 的响应：当前设置（不回密码本身，只回
/// 是否已设置）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RemoteStatus {
    pub enabled: bool,
    pub allowed_ips: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub password_set: bool,
}

impl From<&RemoteSettings> for RemoteStatus {
    fn from(settings: &RemoteSettings) -> Self {
        Self {
            enabled: settings.enabled,
            allowed_ips: settings.allowed_ips.clone(),
            allowed_hosts: settings.allowed_hosts.clone(),
            password_set: settings.has_password(),
        }
    }
}

/// `PUT /api/system/remote` 的请求体。**整份替换**：省略 `enabled` 就是关闭、省略
/// 白名单就是清空，所以要改就四项一起发。
///
/// `password` 是例外：省略 / null / 空串 = 不改密码；非空 = 设置新密码。
/// 两道开关合成一道后，请求体里多出来的旧字段 `listen` 由 serde 忽略。
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct RemoteSettingsRequest {
    /// 允许远程连接；开启要求已设置密码且白名单非空。
    pub enabled: bool,
    /// 允许连接的来源：单个 IP 地址或 CIDR（如 `192.168.1.0/24`）。
    pub allowed_ips: Vec<String>,
    /// 允许连接的域名（经反向代理 / 穿透时用，请求的 Host 必须在表里）。
    pub allowed_hosts: Vec<String>,
    /// 新密码；省略 / null / 空串 = 不改。
    pub password: Option<String>,
}
