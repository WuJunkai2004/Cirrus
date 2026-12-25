//! `system` 域的接口形态（请求 / 响应）。

use serde::{Deserialize, Serialize};

use crate::core::config::AppSettings;

/// `GET /api/system/info` 的响应：版本 / 端口 / 目录 / 凭据状态 / 桌面集成状态。
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SystemInfo {
    /// 恒为 `Cirrus`。
    pub name: String,
    pub version: String,
    /// 本次实际监听的端口（首选端口被占用时自动 +1 过的最终值）。
    pub port: u16,
    /// 本机访问入口（`http://127.0.0.1:<port>`）。
    pub base_url: String,
    pub config_dir: String,
    pub cache_dir: String,
    /// 139 凭据是否已配置且可用。
    pub logged_in: bool,
    /// 登录的 139 账号；未登录时为 null。
    pub account: Option<String>,
    /// 缩略图代理的总开关（设置项，截图 / 缩略图接口都看它）。
    pub enable_thumbs: bool,
    /// 托盘图标是否已创建（当前平台不支持时为 false）。
    pub tray: bool,
    /// 是否已安装为应用（PWA）。
    pub app_installed: bool,
    /// 日志文件路径；无法写日志时为 null。
    pub log_path: Option<String>,
}

/// `GET /api/system/settings` 的响应：启动相关的应用设置（落在 config.toml）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SystemSettings {
    /// 启动后打开窗口（命令行 `--hidden` 可临时关闭）。
    pub auto_open: bool,
    /// 登录系统时自动启动到托盘；只有托盘可用（`/api/system/info` 的 `tray`）时可开启。
    pub autostart: bool,
}

impl From<&AppSettings> for SystemSettings {
    fn from(settings: &AppSettings) -> Self {
        Self {
            auto_open: settings.auto_open,
            autostart: settings.autostart,
        }
    }
}

/// `PUT /api/system/settings` 的请求体：两个字段都可省略，省略按 false 处理。
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SystemSettingsRequest {
    pub auto_open: bool,
    pub autostart: bool,
}

/// 打开窗口的方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OpenMode {
    /// 已启动 PWA。
    App,
    /// 打开了默认浏览器。
    Browser,
}

/// `POST /api/system/open` 的响应：打开（或聚焦）应用窗口的结果。
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct OpenResult {
    pub ok: bool,
    pub mode: OpenMode,
}
