//! `webdav` 域的接口形态：WebDAV 服务开关。

use serde::{Deserialize, Serialize};

/// `PUT /api/system/webdav` 的请求体。请求里多出来的旧字段（public / port /
/// username / password / read_only / users）由 serde 忽略。
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct WebdavSettingsRequest {
    pub enabled: bool,
}

/// `GET` / `PUT /api/system/webdav` 的响应：服务开关的当前状态。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct WebdavStatus {
    pub enabled: bool,
}
