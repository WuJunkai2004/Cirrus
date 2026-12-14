//! 应用设置（`config.toml`）与 cloud139 凭据（`credentials.toml`）的持久化。

use std::path::{Path, PathBuf};

use cloud139::Config as CloudConfig;
use serde::{Deserialize, Serialize};

/// 默认首选端口。
pub const DEFAULT_PORT: u16 = 13900;

/// `config.toml` 中的应用设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// 首选监听端口，被占用时自动顺延（最多 +20）。
    pub port: u16,
    /// 自定义缓存目录；缺省使用系统缓存目录下的 `cirrus`。
    pub cache_dir: Option<String>,
    /// 启动后自动打开浏览器。
    pub auto_open: bool,
    /// 是否生成图片缩略图（关闭后 `/api/thumb` 直接返回原图）。
    pub enable_thumbs: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            cache_dir: None,
            auto_open: true,
            enable_thumbs: true,
        }
    }
}

/// 默认配置目录：`%APPDATA%/cirrus`（dirs::config_dir）。
pub fn default_config_dir() -> PathBuf {
    dirs::config_dir()
        .map(|d| d.join("cirrus"))
        .unwrap_or_else(|| PathBuf::from(".cirrus"))
}

/// 默认缓存目录：`%LOCALAPPDATA%/cirrus`（dirs::cache_dir）。
pub fn default_cache_dir(config_dir: &Path) -> PathBuf {
    dirs::cache_dir()
        .map(|d| d.join("cirrus"))
        .unwrap_or_else(|| config_dir.join("cache"))
}

/// 读取设置；文件缺失或损坏时写入默认设置并返回默认值。
pub fn load_or_create_settings(dir: &Path) -> AppSettings {
    let path = dir.join("config.toml");
    if let Ok(text) = std::fs::read_to_string(&path) {
        match toml::from_str::<AppSettings>(&text) {
            Ok(settings) => return settings,
            Err(e) => tracing::warn!("config.toml 解析失败，使用默认设置：{e}"),
        }
    }
    let settings = AppSettings::default();
    if let Err(e) = save_settings(dir, &settings) {
        tracing::warn!("写入默认设置失败：{e}");
    }
    settings
}

/// 保存设置到 `<dir>/config.toml`。
pub fn save_settings(dir: &Path, settings: &AppSettings) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let content = toml::to_string_pretty(settings).map_err(std::io::Error::other)?;
    std::fs::write(dir.join("config.toml"), content)
}

/// 读取已保存的 cloud139 凭据；文件缺失或损坏时返回 `None`。
pub fn load_credentials(path: &Path) -> Option<CloudConfig> {
    let text = std::fs::read_to_string(path).ok()?;
    match toml::from_str::<CloudConfig>(&text) {
        Ok(config) => Some(config),
        Err(e) => {
            tracing::warn!("credentials.toml 解析失败，已忽略：{e}");
            None
        }
    }
}

/// 原子保存 cloud139 凭据（阻塞 IO，放入后台线程执行）。
pub async fn save_credentials(path: PathBuf, config: CloudConfig) -> Result<(), String> {
    tokio::task::spawn_blocking(move || config.save_to(&path).map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("后台任务失败：{e}"))?
}
