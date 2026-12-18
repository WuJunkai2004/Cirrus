//! 应用设置（`config.toml`）与 cloud139 凭据（`credentials.toml`）的持久化。

use std::path::{Path, PathBuf};

use cloud139::Config as CloudConfig;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
///
/// 所有登录账号都是同一种东西（见 [`WebdavUser`]）：名字 + 密码 + 根文件夹 +
/// 只读，根文件夹为 `/` 的就是全盘账号，没有主次之分。旧版顶层的
/// username / password_hash / read_only 在读入时折算成一条普通账号，
/// 见本类型的 `Deserialize` 实现。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebdavSettings {
    /// 开启 WebDAV 服务。
    pub enabled: bool,
    /// 监听 `0.0.0.0`（局域网 / 公网可达）；关闭时只监听 `127.0.0.1`。
    pub public: bool,
    pub port: u16,
    /// 全部登录账号（TOML 里的 `[[webdav.users]]`），见 [`WebdavUser`]。
    pub users: Vec<WebdavUser>,
}

impl Default for WebdavSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            public: false,
            port: DEFAULT_WEBDAV_PORT,
            users: Vec::new(),
        }
    }
}

impl WebdavSettings {
    /// 是否已配置至少一个登录账号。
    pub fn has_users(&self) -> bool {
        !self.users.is_empty()
    }

    /// 把旧版顶层主账号折算成一条普通账号（根目录 `/`、只读沿用），返回是否新增。
    ///
    /// - 只有两个凭据字段都非空才迁移；只填一半的丢弃并 warn（迁出没有密码的账号
    ///   比丢掉它更糟）。
    /// - 已有大小写不敏感同名的账号时不重复添加。迁移幂等：折算结果写回后旧键
    ///   就消失了，再读一次什么都不做。
    fn absorb_legacy_owner(&mut self, legacy: LegacyOwner) -> bool {
        if legacy.is_empty() {
            return false;
        }
        if !legacy.is_complete() {
            tracing::warn!("WebDAV 旧配置的 username / password_hash 只填了一半，已忽略");
            return false;
        }
        if self
            .users
            .iter()
            .any(|u| u.name.to_lowercase() == legacy.username.to_lowercase())
        {
            tracing::info!("WebDAV 旧配置的用户名与现有账号重名，不再重复添加");
            return false;
        }
        let id = fresh_user_id(&self.users);
        let name = legacy.username;
        tracing::info!("已把旧版 WebDAV 主账号「{name}」折算为普通账号（根目录 /）");
        self.users.push(WebdavUser {
            id,
            name,
            password_hash: legacy.password_hash,
            root: "/".to_string(),
            read_only: legacy.read_only,
        });
        true
    }
}

/// 旧版 `[webdav]` 顶层主账号字段（新版配置里已删除，只为兼容读入保留）。
#[derive(Debug, Default)]
struct LegacyOwner {
    read_only: bool,
    username: String,
    password_hash: String,
}

impl LegacyOwner {
    /// 两个凭据字段是否都填了。
    fn is_complete(&self) -> bool {
        !self.username.is_empty() && !self.password_hash.is_empty()
    }

    /// 是否一个凭据字段都没填（`read_only` 单独出现不算旧账号）。
    fn is_empty(&self) -> bool {
        self.username.is_empty() && self.password_hash.is_empty()
    }
}

/// 生成一个与现有账号不冲突的稳定 id（8 位小写字母数字）。
fn fresh_user_id(users: &[WebdavUser]) -> String {
    loop {
        let candidate = Uuid::new_v4().simple().to_string()[..8].to_string();
        if users.iter().all(|u| u.id != candidate) {
            return candidate;
        }
    }
}

/// 反序列化时的中间形态：新字段之外再接住旧版顶层主账号字段。
#[derive(Deserialize)]
#[serde(default)]
struct RawWebdavSettings {
    enabled: bool,
    public: bool,
    port: u16,
    users: Vec<WebdavUser>,
    /// ↓ 以下三个是旧版 `[webdav]` 顶层主账号字段，读入后立刻折算，永不写回。
    read_only: bool,
    username: String,
    password_hash: String,
}

impl Default for RawWebdavSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            public: false,
            port: DEFAULT_WEBDAV_PORT,
            users: Vec::new(),
            read_only: false,
            username: String::new(),
            password_hash: String::new(),
        }
    }
}

impl<'de> Deserialize<'de> for WebdavSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = RawWebdavSettings::deserialize(deserializer)?;
        let mut settings = Self {
            enabled: raw.enabled,
            public: raw.public,
            port: raw.port,
            users: raw.users,
        };
        settings.absorb_legacy_owner(LegacyOwner {
            read_only: raw.read_only,
            username: raw.username,
            password_hash: raw.password_hash,
        });
        Ok(settings)
    }
}

/// `[webdav]` 段里的一个登录账号：名字 + 密码 + 根文件夹 + 只读。
///
/// 所有账号同权：登录成功后看到的 `/` 就是它的根文件夹，出不去；
/// `root` 为 `/` 的就是全盘账号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebdavUser {
    /// 稳定 id（8 位小写字母数字，随机生成），编辑 / 删除按它定位。
    pub id: String,
    /// 登录名，区分大小写；与其他账号大小写不敏感地唯一。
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
///
/// 旧版 `[webdav]` 顶层主账号字段在读入时折算成普通账号（见 `WebdavSettings`
/// 的 `Deserialize` 实现）；文件里还留着旧键就立刻写回一次，让折算出的 id
/// 固定下来、旧键从文件里消失（写失败只记录，不中断启动）。
pub fn load_or_create_settings(dir: &Path) -> AppSettings {
    let path = dir.join("config.toml");
    if let Ok(text) = std::fs::read_to_string(&path) {
        match toml::from_str::<AppSettings>(&text) {
            Ok(settings) => {
                if has_legacy_webdav_owner(&text)
                    && let Err(e) = save_settings(dir, &settings)
                {
                    tracing::warn!("写回迁移后的设置失败：{e}");
                }
                return settings;
            }
            Err(e) => tracing::warn!("config.toml 解析失败，使用默认设置：{e}"),
        }
    }
    let settings = AppSettings::default();
    if let Err(e) = save_settings(dir, &settings) {
        tracing::warn!("写入默认设置失败：{e}");
    }
    settings
}

/// config.toml 文本里是否还带着旧版 `[webdav]` 顶层主账号键
/// （username / password_hash / read_only）。只看键是否存在，不看取值——
/// 旧键哪怕是空串也说明这份文件是旧格式，值得写回一次。
fn has_legacy_webdav_owner(text: &str) -> bool {
    let Ok(value) = toml::from_str::<toml::Value>(text) else {
        return false;
    };
    value
        .get("webdav")
        .and_then(|w| w.as_table())
        .is_some_and(|t| {
            t.contains_key("username")
                || t.contains_key("password_hash")
                || t.contains_key("read_only")
        })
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

    /// 含账号的 `[webdav]` 段按 `[[webdav.users]]` 序列化，且能原样读回。
    #[test]
    fn webdav_users_roundtrip_toml() {
        let settings = AppSettings {
            webdav: WebdavSettings {
                enabled: true,
                users: vec![WebdavUser {
                    id: "ab12cd34".into(),
                    name: "alice".into(),
                    password_hash: "$argon2id$hash".into(),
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
        assert_eq!(back.webdav, settings.webdav);
    }

    /// 完整旧配置：顶层主账号折成一条根为 `/` 的账号，只读沿用，
    /// id 是 8 位小写字母数字。
    #[test]
    fn legacy_owner_migrates_to_full_disk_account() {
        let text = r#"
port = 13900

[webdav]
enabled = true
port = 13980
read_only = true
username = "owner"
password_hash = "$argon2id$hash"
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert!(settings.webdav.has_users());
        assert_eq!(settings.webdav.users.len(), 1);
        let user = &settings.webdav.users[0];
        assert_eq!(user.name, "owner");
        assert_eq!(user.password_hash, "$argon2id$hash");
        assert_eq!(user.root, "/");
        assert!(user.read_only);
        assert_eq!(user.id.len(), 8);
        assert!(
            user.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
    }

    /// 旧字段为空：不添加账号，已有账号原样保留。
    #[test]
    fn legacy_fields_empty_keep_existing_users() {
        let text = r#"
[webdav]
enabled = true

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = true
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert_eq!(settings.webdav.users.len(), 1);
        assert_eq!(settings.webdav.users[0].id, "ab12cd34");
        assert_eq!(settings.webdav.users[0].name, "alice");
    }

    /// 只填一半（缺 password_hash / 缺 username）：不迁移。
    #[test]
    fn legacy_half_filled_is_discarded() {
        let text = |username: &str, password_hash: &str| {
            format!(
                r#"
[webdav]
enabled = true
username = "{username}"
password_hash = "{password_hash}"
"#
            )
        };
        for (username, password_hash) in [("owner", ""), ("", "$argon2id$hash")] {
            let settings: AppSettings =
                toml::from_str(&text(username, password_hash)).expect("反序列化");
            assert!(
                settings.webdav.users.is_empty(),
                "{username:?} / {password_hash:?} 不应迁移出账号"
            );
        }
    }

    /// 旧用户名与已有账号大小写不敏感重名：不重复添加。
    #[test]
    fn legacy_owner_name_clash_is_skipped() {
        let text = r#"
[webdav]
username = "Alice"
password_hash = "$argon2id$hash"

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = false
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert_eq!(settings.webdav.users.len(), 1);
        assert_eq!(settings.webdav.users[0].password_hash, "$argon2id$alice");
    }

    /// 迁移结果序列化再读回完全一致（id 稳定、迁移幂等），
    /// 且 `[webdav]` 表里不再有任何旧键。
    #[test]
    fn migrated_config_roundtrips_without_legacy_keys() {
        let text = r#"
[webdav]
enabled = true
read_only = true
username = "owner"
password_hash = "$argon2id$hash"
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        let rewritten = toml::to_string_pretty(&settings).expect("序列化");
        let back: AppSettings = toml::from_str(&rewritten).expect("再读回");
        assert_eq!(back.webdav, settings.webdav);
        // `[webdav]` 表只剩新字段，没有任何旧键。
        let value: toml::Value = toml::from_str(&rewritten).expect("解析");
        let table = value["webdav"].as_table().expect("表");
        let keys: Vec<&str> = table.iter().map(|(k, _)| k.as_str()).collect();
        assert!(!keys.contains(&"username"));
        assert!(!keys.contains(&"password_hash"));
        assert!(!keys.contains(&"read_only"));
        assert_eq!(keys.len(), 4);
        // 旧键检测对新格式不再报警，对旧文本仍能识别。
        assert!(!has_legacy_webdav_owner(&rewritten));
        assert!(has_legacy_webdav_owner(text));
    }

    /// 折算出的 id 与已有账号不冲突。
    #[test]
    fn migrated_id_avoids_clash_with_existing_ids() {
        let text = r#"
[webdav]
username = "owner"
password_hash = "$argon2id$hash"

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = false
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert_eq!(settings.webdav.users.len(), 2);
        let ids: Vec<&str> = settings
            .webdav
            .users
            .iter()
            .map(|u| u.id.as_str())
            .collect();
        assert!(ids.contains(&"ab12cd34"));
        assert_ne!(ids[0], ids[1]);
    }

    /// `load_or_create_settings`：旧配置读入即迁移并立刻写回——文件里的旧键
    /// 消失、折算出的 id 固定，再读一次结果不变。
    #[test]
    fn load_migrates_legacy_config_and_writes_it_back() {
        let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let text = r#"
[webdav]
enabled = true
read_only = true
username = "owner"
password_hash = "$argon2id$hash"
"#;
        std::fs::write(dir.join("config.toml"), text).expect("写旧配置");
        let settings = load_or_create_settings(&dir);
        assert_eq!(settings.webdav.users.len(), 1);
        assert_eq!(settings.webdav.users[0].name, "owner");
        // 写回后：旧键消失，再读一次结果不变（id 稳定）。
        let rewritten = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
        assert!(!has_legacy_webdav_owner(&rewritten));
        let again = load_or_create_settings(&dir);
        assert_eq!(again.webdav, settings.webdav);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
