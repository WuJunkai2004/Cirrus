//! 应用设置（`config.toml`）与 cloud139 凭据（`credentials.toml`）的持久化。

use std::path::{Path, PathBuf};

use cloud139::Config as CloudConfig;
use serde::{Deserialize, Serialize};

/// 默认首选端口。
pub const DEFAULT_PORT: u16 = 13900;
/// WebDAV 服务默认端口（与 mock 的 13901 错开，开发时两者会同时运行）。
pub const DEFAULT_WEBDAV_PORT: u16 = 13980;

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
    /// 登录系统时自动启动（托盘形态，快捷方式带 `--hidden`）。
    pub autostart: bool,
    /// 是否生成图片缩略图（关闭后 `/api/thumb` 直接返回原图）。
    pub enable_thumbs: bool,
    /// WebDAV 服务设置。
    pub webdav: WebdavSettings,
    /// 主服务的远程访问设置（白名单 + 独立访问密码）。
    pub remote: RemoteSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            cache_dir: None,
            auto_open: true,
            autostart: false,
            enable_thumbs: true,
            webdav: WebdavSettings::default(),
            remote: RemoteSettings::default(),
        }
    }
}

/// `config.toml` 中 `[webdav]` 段：独立端口的 WebDAV 服务（Basic 认证）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WebdavSettings {
    /// 开启 WebDAV 服务。
    pub enabled: bool,
    /// 监听 `0.0.0.0`（局域网 / 公网可达）；关闭时只监听 `127.0.0.1`。
    pub public: bool,
    /// 只读：只允许浏览和下载，拒绝一切写操作。
    pub read_only: bool,
    pub port: u16,
    pub username: String,
    /// 密码的 argon2id PHC 字符串，不是明文；为空表示尚未设置密码。
    pub password_hash: String,
    /// 子用户列表（TOML 里的 `[[webdav.users]]`），见 [`WebdavUser`]。
    pub users: Vec<WebdavUser>,
}

impl Default for WebdavSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            public: false,
            read_only: false,
            port: DEFAULT_WEBDAV_PORT,
            username: String::new(),
            password_hash: String::new(),
            users: Vec::new(),
        }
    }
}

impl WebdavSettings {
    /// 是否已设置可用的登录凭据。
    pub fn has_credentials(&self) -> bool {
        !self.username.is_empty() && !self.password_hash.is_empty()
    }
}

/// `[webdav]` 段里的一个子用户：名字 + 密码 + 根文件夹 + 只读。
///
/// 登录成功后这个用户看到的 `/` 就是它的根文件夹，出不去；设置里的
/// `username` / `password_hash` 是「主账号」（根目录为整个云盘），不在此列表里。
/// 旧版 `config.toml` 没有 `users`，按空列表读回，不需要迁移。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebdavUser {
    /// 稳定 id（8 位小写字母数字，随机生成），编辑 / 删除按它定位。
    pub id: String,
    /// 登录名，区分大小写；与主账号用户名及其他子用户大小写不敏感地唯一。
    pub name: String,
    /// 密码的 argon2id PHC 字符串，不是明文。
    pub password_hash: String,
    /// 根文件夹的云端路径，如 `/相册/旅行`；`/` 表示整个云盘。
    pub root: String,
    /// 只读：只允许浏览和下载，拒绝一切写操作。
    pub read_only: bool,
}

impl Default for WebdavUser {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            password_hash: String::new(),
            root: "/".to_string(),
            read_only: false,
        }
    }
}

/// 远程访问的监听地址形态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteListen {
    /// 只监听 `127.0.0.1`。
    #[default]
    Loopback,
    /// 监听 `0.0.0.0`（配合 IP / 域名白名单与访问密码）。
    Public,
}

/// `config.toml` 中 `[remote]` 段：主服务的远程访问（IP / 域名白名单 + 独立访问密码）。
///
/// 全部默认关闭：未开启时任何非本机请求一律被连接重置，主服务表现与
/// 只监听回环的旧版本完全一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteSettings {
    /// 开启远程访问。关闭时一切「不像本机直连」的请求都被重置。
    pub enabled: bool,
    /// 有效监听地址：`enabled` 且 `public` 时为 `0.0.0.0`，否则 `127.0.0.1`。
    pub listen: RemoteListen,
    /// 允许的对端 IP / CIDR 白名单，如 `"203.0.113.7"`、`"198.51.100.0/24"`。
    pub allowed_ips: Vec<String>,
    /// 允许的 Host 主机名白名单（不带 scheme 与端口）。
    pub allowed_hosts: Vec<String>,
    /// 访问密码的 argon2id PHC 字符串，不是明文；为空表示尚未设置密码。
    pub password_hash: String,
}

impl Default for RemoteSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            listen: RemoteListen::Loopback,
            allowed_ips: Vec::new(),
            allowed_hosts: Vec::new(),
            password_hash: String::new(),
        }
    }
}

impl RemoteSettings {
    /// 是否已设置访问密码。
    pub fn has_password(&self) -> bool {
        !self.password_hash.is_empty()
    }

    /// 有效监听地址：开启且 `listen = public` 时为 `0.0.0.0`，否则 `127.0.0.1`。
    ///
    /// 未开启时永远回环——远程访问的公网暴露必须显式开启。
    pub fn listen_host(&self) -> std::net::IpAddr {
        use std::net::{IpAddr, Ipv4Addr};
        if self.enabled && self.listen == RemoteListen::Public {
            IpAddr::from(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::from(Ipv4Addr::LOCALHOST)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 含子用户的 `[webdav]` 段按 `[[webdav.users]]` 序列化，且能原样读回。
    #[test]
    fn webdav_users_roundtrip_toml() {
        let settings = AppSettings {
            webdav: WebdavSettings {
                enabled: true,
                username: "owner".into(),
                password_hash: "$argon2id$hash".into(),
                users: vec![WebdavUser {
                    id: "ab12cd34".into(),
                    name: "alice".into(),
                    password_hash: "$argon2id$hash2".into(),
                    root: "/相册/旅行".into(),
                    read_only: true,
                }],
                ..WebdavSettings::default()
            },
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&settings).expect("序列化");
        assert!(
            text.contains("[[webdav.users]]"),
            "应序列化为数组表：{text}"
        );
        let back: AppSettings = toml::from_str(&text).expect("反序列化");
        assert_eq!(back.webdav.users, settings.webdav.users);
        assert_eq!(back.webdav.users[0].root, "/相册/旅行");
    }

    /// 旧版 `config.toml` 没有 `users` 段：按空列表读回。
    #[test]
    fn webdav_without_users_reads_as_empty() {
        let text = r#"
port = 13900
[webdav]
enabled = true
port = 13980
username = "owner"
password_hash = "$argon2id$hash"
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert!(settings.webdav.users.is_empty());
    }
}
