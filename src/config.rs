//! 应用设置（`config.toml`）与 cloud139 凭据（`credentials.toml`）的持久化。

use std::path::{Path, PathBuf};

use cloud139::Config as CloudConfig;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 默认首选端口。
pub const DEFAULT_PORT: u16 = 13900;

/// `config.toml` 中的应用设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
    /// WebDAV 服务开关（挂在主服务的 `/dav` 路径下）；账号不在这里，见 [`AppSettings::accounts`]。
    pub webdav: WebdavSettings,
    /// 主服务的远程访问设置（白名单 + 独立访问密码）。
    pub remote: RemoteSettings,
    /// 全部账号（TOML 顶层的 `[[accounts]]`）：名字 + 密码 + 根文件夹 + 权限，
    /// 见 [`Account`]。
    pub accounts: Vec<Account>,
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
            accounts: Vec::new(),
        }
    }
}

/// 反序列化时的中间形态：`[webdav]` 段先整体接住——旧版把账号放在 `[[webdav.users]]`、
/// 更早的主账号三键也在这个表里，读入后都要折算进顶层的 `accounts`。
#[derive(Default, Deserialize)]
#[serde(default)]
struct RawAppSettings {
    port: u16,
    cache_dir: Option<String>,
    auto_open: bool,
    autostart: bool,
    enable_thumbs: bool,
    remote: RemoteSettings,
    accounts: Vec<Account>,
    webdav: RawWebdavSettings,
}

impl<'de> Deserialize<'de> for AppSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = RawAppSettings::deserialize(deserializer)?;
        let (webdav, legacy) = raw.webdav.into_parts();
        let mut settings = Self {
            port: raw.port,
            cache_dir: raw.cache_dir,
            auto_open: raw.auto_open,
            autostart: raw.autostart,
            enable_thumbs: raw.enable_thumbs,
            webdav,
            remote: raw.remote,
            accounts: raw.accounts,
        };
        settings.absorb_legacy_accounts(legacy);
        Ok(settings)
    }
}

impl AppSettings {
    /// 把旧版 `[webdav]` 段里的账号折算进 `accounts`。迁移幂等：折算结果写回后
    /// 旧键就消失了，再读一次什么都不做。
    ///
    /// - `[[webdav.users]]` 的条目：权限按 `read_only` 折算（只读 = 读 WebDAV，
    ///   否则读写 WebDAV）；
    /// - 更早的主账号（`username` + `password_hash`）：两个凭据字段都非空才迁移
    ///   （根为 `/`）；只填一半的丢弃并告警（迁出没有密码的账号比丢掉它更糟）；
    /// - 与现有账号用户名大小写不敏感重名的跳过；id 为空或撞车的重新生成。
    fn absorb_legacy_accounts(&mut self, legacy: Vec<LegacyAccount>) {
        for mut old in legacy {
            if old.is_empty() {
                continue;
            }
            if !old.is_complete() {
                tracing::warn!("WebDAV 旧配置的 username / password_hash 只填了一半，已忽略");
                continue;
            }
            if self
                .accounts
                .iter()
                .any(|a| a.name.to_lowercase() == old.name.to_lowercase())
            {
                tracing::info!("WebDAV 旧配置的用户名与现有账号重名，不再重复添加");
                continue;
            }
            let id = if old.id.is_empty() || self.accounts.iter().any(|a| a.id == old.id) {
                fresh_account_id(&self.accounts)
            } else {
                std::mem::take(&mut old.id)
            };
            tracing::info!(
                "已把旧版 WebDAV 账号「{}」折算为账号（根目录 {}）",
                old.name,
                old.root
            );
            let permissions = old.permissions();
            self.accounts.push(Account {
                id,
                name: old.name,
                password_hash: old.password_hash,
                root: old.root,
                permissions,
            });
        }
    }
}

/// `config.toml` 中 `[webdav]` 段：挂在主服务 `/dav` 路径下的 WebDAV 服务开关。
///
/// 账号是全局的（[`AppSettings::accounts`]），不在这个段里。旧版的
/// `[[webdav.users]]`、更早的顶层 username / password_hash / read_only（以及
/// 独立监听时代的 public / port）在读入时折算或丢弃，见 [`RawWebdavSettings`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WebdavSettings {
    /// 开启 WebDAV 服务（挂在主服务的 `/dav` 路径下）。
    pub enabled: bool,
}

/// 反序列化时的中间形态：`enabled` 之外再接住旧版 `[webdav]` 段的全部字段。
#[derive(Default, Deserialize)]
#[serde(default)]
struct RawWebdavSettings {
    enabled: bool,
    /// ↓ 以下都是旧版字段，读入后折算或丢弃，永不写回：
    /// 旧版的账号表（账号还只是 WebDAV 登录账号的时代）；
    users: Vec<LegacyAccount>,
    /// 更早的主账号三键；`public` / `port` 是独立监听时代的开关与端口，
    /// WebDAV 已并入主服务 `/dav` 路径，两者都没有意义了。
    read_only: bool,
    username: String,
    password_hash: String,
    public: bool,
    port: u16,
}

impl RawWebdavSettings {
    /// 拆成新设置与待折算的旧账号：`public` / `port` 读入即丢弃（WebDAV 不再有
    /// 独立监听）；更早的主账号排在 `[[webdav.users]]` 之后、没有 id。
    fn into_parts(self) -> (WebdavSettings, Vec<LegacyAccount>) {
        let mut legacy = self.users;
        legacy.push(LegacyAccount {
            id: String::new(),
            name: self.username,
            password_hash: self.password_hash,
            root: "/".to_string(),
            read_only: self.read_only,
        });
        (
            WebdavSettings {
                enabled: self.enabled,
            },
            legacy,
        )
    }
}

/// 旧版账号的凭据：`[[webdav.users]]` 的一条，或更早的 `[webdav]` 主账号。
/// 与 [`Account`] 同形，只是还没有权限、用 `read_only` 表达。只为兼容读入保留。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyAccount {
    id: String,
    name: String,
    password_hash: String,
    root: String,
    read_only: bool,
}

impl LegacyAccount {
    /// 两个凭据字段是否都填了。
    fn is_complete(&self) -> bool {
        !self.name.is_empty() && !self.password_hash.is_empty()
    }

    /// 是否一个凭据字段都没填（`read_only` 单独出现不算旧账号）。
    fn is_empty(&self) -> bool {
        self.name.is_empty() && self.password_hash.is_empty()
    }

    /// 按 `read_only` 折算出的权限：只读 = 读 WebDAV，否则读写 WebDAV。
    fn permissions(&self) -> Vec<Permission> {
        if self.read_only {
            vec![Permission::DavRead]
        } else {
            vec![Permission::DavRead, Permission::DavWrite]
        }
    }
}

/// 生成一个与现有账号不冲突的稳定 id（8 位小写字母数字）。
fn fresh_account_id(accounts: &[Account]) -> String {
    loop {
        let candidate = Uuid::new_v4().simple().to_string()[..8].to_string();
        if accounts.iter().all(|a| a.id != candidate) {
            return candidate;
        }
    }
}

/// 账号权限。配置与接口里都写成 kebab-case 字符串（`dav-read`、`web-upload` 等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    /// 读 WebDAV：浏览、下载。
    DavRead,
    /// 写 WebDAV：上传、改名、移动、删除（隐含读）。
    DavWrite,
    /// 访问网页：登录网页界面，浏览、预览、浏览器下载（范围 = 根文件夹）。
    Web,
    /// 网页上传：浏览器上传、新建目录（隐含访问网页）。
    WebUpload,
    /// 网页删除：改名、移动、复制、删除、回收站（隐含上传与访问网页）。
    /// 单独设一项的目的是防篡改：没有它的账号上传时不能覆盖云端已有条目，
    /// 也动不了改名 / 移动 / 删除 / 回收站。
    WebDelete,
    /// 网页管理：兼容别名，等价 `web-delete`（隐含删除、上传与访问网页）。
    /// 只为旧配置保留——旧账号里可能只有它（甚至没有 web-upload），读取与
    /// 保存时按隐含链补齐，接口里不应再新授。
    WebManage,
}

/// 全部权限，固定顺序（配置、接口与界面都按它排列）。
pub const ALL_PERMISSIONS: [Permission; 6] = [
    Permission::DavRead,
    Permission::DavWrite,
    Permission::Web,
    Permission::WebUpload,
    Permission::WebDelete,
    Permission::WebManage,
];

impl Permission {
    /// 这项权限直接隐含的另一项（隐含链的相邻一级）；链尾没有。
    ///
    /// 网页侧是一条链：`web-manage`（兼容别名）⇒ `web-delete` ⇒ `web-upload`
    /// ⇒ `web`；WebDAV 侧 `dav-write` ⇒ `dav-read`。只表达一级，跨级判定请
    /// 用 [`Permission::implies`]。
    pub fn implied(self) -> Option<Permission> {
        match self {
            Permission::DavWrite => Some(Permission::DavRead),
            Permission::WebManage => Some(Permission::WebDelete),
            Permission::WebDelete => Some(Permission::WebUpload),
            Permission::WebUpload => Some(Permission::Web),
            Permission::DavRead | Permission::Web => None,
        }
    }

    /// 是否（直接或沿隐含链传递地）具备另一项；对自身恒真。
    ///
    /// [`Account::has`] 与 [`normalize_permissions`] 用它认整条链——配置里
    /// 只有 `web-manage` 的老账号要能一路推到 `web-upload` 与 `web`。
    pub fn implies(self, other: Permission) -> bool {
        let mut current = Some(self);
        while let Some(p) = current {
            if p == other {
                return true;
            }
            current = p.implied();
        }
        false
    }
}

/// 补齐隐含项（沿隐含链整条认）、去重、按固定顺序排列（纯函数）。
///
/// 手改过的配置里权限可能没补齐（只有 `dav-write`、只有 `web-manage`），
/// 保存时统一过一遍；读取侧的 [`Account`] 反序列化也走它（见
/// [`deserialize_closed_permissions`]），两边不依赖彼此。
pub fn normalize_permissions(raw: &[Permission]) -> Vec<Permission> {
    ALL_PERMISSIONS
        .iter()
        .copied()
        .filter(|p| raw.iter().any(|r| r.implies(*p)))
        .collect()
}

/// 读入账号时补齐隐含项（`Account::permissions` 的 `deserialize_with`）：
/// 手改配置里只有 `web-manage`（甚至没有 web-upload）的老账号，进内存就是
/// 整条链齐全的表——账号接口的返回（`AccountView` / `SessionInfo`）与
/// 远程闸门的会话判定直接用它，不用各处再处理隐含链。
fn deserialize_closed_permissions<'de, D>(deserializer: D) -> Result<Vec<Permission>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(normalize_permissions(&Vec::<Permission>::deserialize(
        deserializer,
    )?))
}

/// 一个账号（TOML 顶层 `[[accounts]]`）：名字 + 密码 + 根文件夹 + 权限。
///
/// 既能登 WebDAV（挂在主服务 `/dav`），也能在远程会话里代替访问密码登网页
/// （要有 `web`）；两边都以 `root` 为可见范围的顶：WebDAV 里看到的 `/` 就是它，
/// 网页里到它为止、出不去。`root` 为 `/` 的就是全盘账号，没有主次之分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    /// 稳定 id（8 位小写字母数字，随机生成），编辑 / 删除按它定位。
    pub id: String,
    /// 登录名，区分大小写；与其他账号大小写不敏感地唯一。
    pub name: String,
    /// 密码的 argon2id PHC 字符串，不是明文。
    pub password_hash: String,
    /// 根文件夹的云端路径，如 `/相册/旅行`；`/` 表示整个云盘。
    pub root: String,
    /// 权限（保存时已补齐隐含项并按固定顺序排列；读取时同样补齐，见
    /// [`deserialize_closed_permissions`]）。
    #[serde(default, deserialize_with = "deserialize_closed_permissions")]
    pub permissions: Vec<Permission>,
}

impl Default for Account {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            password_hash: String::new(),
            root: "/".to_string(),
            permissions: Vec::new(),
        }
    }
}

impl Account {
    /// 是否有某项权限：沿隐含链认整条（只有 `dav-write` 也算能读、只有
    /// `web-manage` 也算能上传能删除）。
    pub fn has(&self, permission: Permission) -> bool {
        self.permissions.iter().any(|p| p.implies(permission))
    }

    /// 能否经 WebDAV 浏览 / 下载。
    pub fn dav_readable(&self) -> bool {
        self.has(Permission::DavRead)
    }

    /// 能否经 WebDAV 写（上传、改名、移动、删除）。
    pub fn dav_writable(&self) -> bool {
        self.has(Permission::DavWrite)
    }

    /// 能否登录网页。
    pub fn web(&self) -> bool {
        self.has(Permission::Web)
    }
}

/// `config.toml` 中 `[remote]` 段：主服务的远程访问（IP / 域名白名单 + 独立访问密码）。
///
/// 一道开关：`enabled` 开启时主服务对外监听 `0.0.0.0`，关闭时只绑
/// `127.0.0.1`、任何非本机请求一律被连接重置——主服务表现与只监听回环的
/// 旧版本完全一致。旧版还有一道 `listen`（loopback / public）决定监听
/// 地址，读入时按 [`migrated_enabled`] 折算，见本类型的 `Deserialize` 实现。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RemoteSettings {
    /// 开启远程访问 = 主服务对外监听 `0.0.0.0`；关闭时只绑回环，
    /// 一切「不像本机直连」的请求都被重置。
    pub enabled: bool,
    /// 允许的对端 IP / CIDR 白名单，如 `"203.0.113.7"`、`"198.51.100.0/24"`。
    pub allowed_ips: Vec<String>,
    /// 允许的 Host 主机名白名单（不带 scheme 与端口）。
    pub allowed_hosts: Vec<String>,
    /// 访问密码的 argon2id PHC 字符串，不是明文；为空表示尚未设置密码。
    pub password_hash: String,
}

/// 反序列化时的中间形态：新字段之外再接住旧版 `[remote]` 的 `listen` 键。
#[derive(Default, Deserialize)]
#[serde(default)]
struct RawRemoteSettings {
    enabled: bool,
    allowed_ips: Vec<String>,
    allowed_hosts: Vec<String>,
    password_hash: String,
    /// 旧版的第二道开关（loopback / public），读入即折算，永不写回。
    /// 用 `toml::Value` 接而不限定成字符串：值被手改坏了类型也不能让整个
    /// 文件解析失败（见 [`migrated_enabled`]）。
    listen: Option<toml::Value>,
}

impl<'de> Deserialize<'de> for RemoteSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = RawRemoteSettings::deserialize(deserializer)?;
        Ok(Self {
            enabled: migrated_enabled(raw.enabled, raw.listen.as_ref()),
            allowed_ips: raw.allowed_ips,
            allowed_hosts: raw.allowed_hosts,
            password_hash: raw.password_hash,
        })
    }
}

/// 旧配置的两道开关折算成一道：只有「启用 + 公网监听」折算成开启。
///
/// 旧语义下「启用 + 仅本机」是个没有意义的中间状态（端口根本没暴露出去），
/// 新语义里「开启 = 对外监听」，所以按关闭处理；白名单与密码哈希不受影响，
/// 用户以后再打开时还在。`listen` 的值不认识（不是那两个字符串，甚至
/// 类型都不对）时按 loopback 处理并告警——绝不能让整个配置解析失败
/// （那会走到「默认设置覆盖写回」，抹掉用户的白名单与密码哈希）。
fn migrated_enabled(enabled: bool, listen: Option<&toml::Value>) -> bool {
    match listen {
        // 新格式：文件里没有 `listen` 键，开关语义原样。
        None => enabled,
        Some(toml::Value::String(value)) => match value.trim() {
            "public" => enabled,
            "loopback" => false,
            other => {
                tracing::warn!(
                    "远程访问旧配置的 listen = {other:?} 不是 loopback / public，按 loopback 处理"
                );
                false
            }
        },
        Some(other) => {
            tracing::warn!("远程访问旧配置的 listen = {other} 类型不对，按 loopback 处理");
            false
        }
    }
}

impl RemoteSettings {
    /// 是否已设置访问密码。
    pub fn has_password(&self) -> bool {
        !self.password_hash.is_empty()
    }

    /// 有效监听地址：开启远程访问时为 `0.0.0.0`（对外监听），否则 `127.0.0.1`。
    ///
    /// 未开启时永远回环——远程访问的公网暴露必须显式开启。
    pub fn listen_host(&self) -> std::net::IpAddr {
        use std::net::{IpAddr, Ipv4Addr};
        if self.enabled {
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

/// 读取设置；文件缺失时写入默认设置。**文件损坏（解析失败）时先把原文件
/// 挪到旁边备份，再写入默认设置**——配置里有 WebDAV 账号的密码哈希、
/// 远程访问的白名单与密码，直接覆盖等于把它们全抹掉；备份失败则只在本次
/// 使用默认设置、不动原文件。三种情况都返回要使用的设置。
///
/// 旧版 `[webdav]` 段（账号表 `[[webdav.users]]`、主账号三键与独立监听时代的
/// `port` / `public`）与旧版 `[remote]` 的 `listen`（两道开关合成一道后已删除）
/// 在读入时折算或丢弃（见 `RawWebdavSettings` / `RemoteSettings` 的 `Deserialize`）；
/// 文件里还留着这些旧键就立刻写回一次，让折算结果固定下来、旧键从文件里
/// 消失（写失败只记录，不中断启动）。
pub fn load_or_create_settings(dir: &Path) -> AppSettings {
    let path = dir.join("config.toml");
    if let Ok(text) = std::fs::read_to_string(&path) {
        match toml::from_str::<AppSettings>(&text) {
            Ok(settings) => {
                if has_legacy_keys(&text)
                    && let Err(e) = save_settings(dir, &settings)
                {
                    tracing::warn!("写回迁移后的设置失败：{e}");
                }
                return settings;
            }
            Err(e) => match backup_broken_config(&path) {
                Ok(backup) => {
                    tracing::error!(
                        "config.toml 解析失败，原文件已备份到 {}，改用默认设置：{e}",
                        backup.display()
                    );
                }
                Err(backup_err) => {
                    tracing::error!(
                        "config.toml 解析失败且无法备份原文件（{backup_err}），本次改用默认设置、不覆盖原文件：{e}"
                    );
                    return AppSettings::default();
                }
            },
        }
    }
    let settings = AppSettings::default();
    if let Err(e) = save_settings(dir, &settings) {
        tracing::warn!("写入默认设置失败：{e}");
    }
    settings
}

/// 把解析失败的配置文件改名挪开（`config.toml.broken`，已存在则追加序号），
/// 返回备份路径。只改名不复制：与原文件同目录、同样的访问权限。
fn backup_broken_config(path: &Path) -> std::io::Result<PathBuf> {
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();
    let broken = |n: u32| {
        let name = if n == 0 {
            format!("{file_name}.broken")
        } else {
            format!("{file_name}.broken-{n}")
        };
        path.with_file_name(name)
    };
    let mut n = 0;
    let target = loop {
        let candidate = broken(n);
        if !candidate.exists() {
            break candidate;
        }
        n += 1;
    };
    std::fs::rename(path, &target)?;
    Ok(target)
}

/// config.toml 文本里是否还带着需要写回迁移的旧键：
/// 旧版 `[webdav]` 顶层键（username / password_hash / read_only / public / port）、
/// 旧版的账号表 `[[webdav.users]]`（账号已是全局的 `[[accounts]]`）
/// 或旧版 `[remote]` 的 `listen`（两道开关合成一道后已删除）。只看键是否
/// 存在，不看取值——旧键哪怕是空值也说明这份文件是旧格式，值得写回一次。
fn has_legacy_keys(text: &str) -> bool {
    let Ok(value) = toml::from_str::<toml::Value>(text) else {
        return false;
    };
    let webdav_legacy = value
        .get("webdav")
        .and_then(|w| w.as_table())
        .is_some_and(|t| LEGACY_WEBDAV_KEYS.iter().any(|key| t.contains_key(*key)));
    let remote_legacy = value
        .get("remote")
        .and_then(|r| r.as_table())
        .is_some_and(|t| t.contains_key("listen"));
    webdav_legacy || remote_legacy
}

/// 旧版 `[webdav]` 段键的名单（见 [`has_legacy_keys`]）：顶层旧键与账号表 `users`。
const LEGACY_WEBDAV_KEYS: [&str; 6] = [
    "username",
    "password_hash",
    "read_only",
    "public",
    "port",
    "users",
];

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

    fn account(
        id: &str,
        name: &str,
        password_hash: &str,
        root: &str,
        permissions: &[Permission],
    ) -> Account {
        Account {
            id: id.into(),
            name: name.into(),
            password_hash: password_hash.into(),
            root: root.into(),
            permissions: permissions.to_vec(),
        }
    }

    /// 账号按顶层 `[[accounts]]` 序列化（权限是 kebab-case 字符串），且能原样读回。
    #[test]
    fn accounts_roundtrip_toml() {
        let settings = AppSettings {
            webdav: WebdavSettings { enabled: true },
            accounts: vec![account(
                "ab12cd34",
                "alice",
                "$argon2id$hash",
                "/相册/旅行",
                &[Permission::DavRead, Permission::Web, Permission::WebUpload],
            )],
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&settings).expect("序列化");
        assert!(text.contains("[[accounts]]"), "应序列化为数组表：{text}");
        assert!(text.contains("\"dav-read\""), "权限应是 kebab-case：{text}");
        assert!(
            text.contains("\"web-upload\""),
            "权限应是 kebab-case：{text}"
        );
        assert!(
            !text.contains("webdav.users"),
            "账号不再挂在 [webdav] 下：{text}"
        );
        let back: AppSettings = toml::from_str(&text).expect("反序列化");
        assert_eq!(back.accounts, settings.accounts);
        assert_eq!(back.webdav, settings.webdav);
    }

    /// 权限字符串不认识：解析不能悄悄放行成别的权限——整个文件解析失败，
    /// 走「备份后重置」而不是给账号一个错的权限表。
    #[test]
    fn unknown_permission_fails_to_parse() {
        let text = "[[accounts]]\nid = \"ab12cd34\"\nname = \"alice\"\npassword_hash = \"x\"\npermissions = [\"root\"]\n";
        assert!(toml::from_str::<AppSettings>(text).is_err());
    }

    /// 完整旧配置：顶层主账号折成一条根为 `/` 的账号，只读沿用（= 读 WebDAV），
    /// id 是 8 位小写字母数字；独立监听时代的 `port` 读入即丢弃。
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
        assert_eq!(settings.accounts.len(), 1);
        let user = &settings.accounts[0];
        assert_eq!(user.name, "owner");
        assert_eq!(user.password_hash, "$argon2id$hash");
        assert_eq!(user.root, "/");
        assert_eq!(user.permissions, [Permission::DavRead]);
        assert_eq!(user.id.len(), 8);
        assert!(
            user.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
        assert!(settings.webdav.enabled);
    }

    /// 旧主账号不是只读：折算成读写 WebDAV。
    #[test]
    fn legacy_writable_owner_gets_read_write() {
        let text = r#"
[webdav]
username = "owner"
password_hash = "$argon2id$hash"
read_only = false
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert_eq!(
            settings.accounts[0].permissions,
            [Permission::DavRead, Permission::DavWrite]
        );
    }

    /// 旧版账号表 `[[webdav.users]]`：id / 名字 / 密码哈希 / 根目录原样，权限按
    /// `read_only` 折算；`[webdav]` 段只剩 `enabled`。
    #[test]
    fn legacy_users_migrate_into_accounts() {
        let text = r#"
[webdav]
enabled = true

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = true

[[webdav.users]]
id = "ef56gh78"
name = "bob"
password_hash = "$argon2id$bob"
root = "/音乐"
read_only = false
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert!(settings.webdav.enabled);
        assert_eq!(settings.accounts.len(), 2);
        assert_eq!(
            settings.accounts[0],
            account(
                "ab12cd34",
                "alice",
                "$argon2id$alice",
                "/相册",
                &[Permission::DavRead]
            )
        );
        assert_eq!(
            settings.accounts[1],
            account(
                "ef56gh78",
                "bob",
                "$argon2id$bob",
                "/音乐",
                &[Permission::DavRead, Permission::DavWrite]
            )
        );
    }

    /// 新旧账号并存：旧表按顺序接在已有账号后面；主账号排在最后。
    #[test]
    fn legacy_users_append_after_existing_accounts() {
        let text = r#"
[webdav]
username = "owner"
password_hash = "$argon2id$owner"

[[accounts]]
id = "newacc01"
name = "carol"
password_hash = "$argon2id$carol"
root = "/"
permissions = ["web"]

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = false
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        let names: Vec<&str> = settings.accounts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["carol", "alice", "owner"]);
        assert_eq!(settings.accounts[0].permissions, [Permission::Web]);
        assert_eq!(settings.accounts[2].root, "/");
    }

    /// 旧字段为空：不添加账号。
    #[test]
    fn legacy_fields_empty_add_nothing() {
        let text = r#"
[webdav]
enabled = true
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert!(settings.accounts.is_empty());
        assert!(!has_legacy_keys(text));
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
                settings.accounts.is_empty(),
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
        assert_eq!(settings.accounts.len(), 1);
        assert_eq!(settings.accounts[0].password_hash, "$argon2id$alice");
    }

    /// 迁移结果序列化再读回完全一致（id 稳定、迁移幂等），
    /// 且 `[webdav]` 表里不再有任何旧键、账号落在顶层 `[[accounts]]`。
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
        assert_eq!(back, settings);
        // `[webdav]` 表只剩新字段（enabled），没有任何旧键。
        let value: toml::Value = toml::from_str(&rewritten).expect("解析");
        let table = value["webdav"].as_table().expect("表");
        let keys: Vec<&str> = table.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["enabled"]);
        assert!(
            rewritten.contains("[[accounts]]"),
            "账号应在顶层：{rewritten}"
        );
        // 旧键检测对新格式不再报警，对旧文本仍能识别。
        assert!(!has_legacy_keys(&rewritten));
        assert!(has_legacy_keys(text));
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
        assert_eq!(settings.accounts.len(), 2);
        let ids: Vec<&str> = settings.accounts.iter().map(|a| a.id.as_str()).collect();
        assert!(ids.contains(&"ab12cd34"));
        assert_ne!(ids[0], ids[1]);
    }

    /// 旧账号表里的 id 撞上已有账号：给旧账号换一个 id，其余字段不动。
    #[test]
    fn legacy_user_with_clashing_id_gets_fresh_id() {
        let text = r#"
[[accounts]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/"

[[webdav.users]]
id = "ab12cd34"
name = "bob"
password_hash = "$argon2id$bob"
root = "/相册"
read_only = true
"#;
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert_eq!(settings.accounts.len(), 2);
        assert_eq!(settings.accounts[0].id, "ab12cd34");
        assert_eq!(settings.accounts[1].name, "bob");
        assert_ne!(settings.accounts[1].id, "ab12cd34");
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
        assert_eq!(settings.accounts.len(), 1);
        assert_eq!(settings.accounts[0].name, "owner");
        // 写回后：旧键消失，再读一次结果不变（id 稳定）。
        let rewritten = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
        assert!(!has_legacy_keys(&rewritten));
        let again = load_or_create_settings(&dir);
        assert_eq!(again.accounts, settings.accounts);
        assert_eq!(again.webdav, settings.webdav);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `load_or_create_settings`：带 `port` / `public` 的旧配置读入——两个值
    /// 被丢弃、`enabled` 与账号原样保留（只是挪到了顶层），写回后的文本不再有
    /// 这两个键，再读一次结果不变（幂等）。
    #[test]
    fn load_drops_legacy_listen_keys_and_writes_back() {
        let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let text = r#"
[webdav]
enabled = true
port = 13980
public = true

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = true
"#;
        std::fs::write(dir.join("config.toml"), text).expect("写旧配置");
        let settings = load_or_create_settings(&dir);
        // 值被丢弃，`enabled` 与账号原样。
        assert!(settings.webdav.enabled);
        assert_eq!(
            settings.accounts,
            [account(
                "ab12cd34",
                "alice",
                "$argon2id$alice",
                "/相册",
                &[Permission::DavRead]
            )]
        );
        // 写回后：旧键消失，再读一次结果不变。
        let rewritten = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
        assert!(
            !has_legacy_keys(&rewritten),
            "写回后不应再有旧键：{rewritten}"
        );
        assert!(!rewritten.contains("13980"), "端口不应写回：{rewritten}");
        let again = load_or_create_settings(&dir);
        assert_eq!(again.accounts, settings.accounts);
        assert_eq!(again.webdav, settings.webdav);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `load_or_create_settings`：新格式配置（无旧键）读入时不触发写回。
    /// 可观察的证据：手写的注释原样保留（写回会重排并抹掉注释）。
    #[test]
    fn load_keeps_new_format_config_untouched() {
        let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let text = "# 手写的注释不应被抹掉\n\n[webdav]\nenabled = true\n\n[[accounts]]\nid = \"ab12cd34\"\nname = \"alice\"\npassword_hash = \"$argon2id$alice\"\nroot = \"/相册\"\npermissions = [\"dav-read\"]\n";
        std::fs::write(dir.join("config.toml"), text).expect("写新配置");
        let settings = load_or_create_settings(&dir);
        assert!(settings.webdav.enabled);
        assert_eq!(settings.accounts.len(), 1);
        assert_eq!(settings.accounts[0].permissions, [Permission::DavRead]);
        let after = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
        assert_eq!(after, text, "新格式配置不应被写回");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 补齐隐含项：写含读、上传含访问网页；去重；按固定顺序输出。
    #[test]
    fn normalize_permissions_closes_implications_in_order() {
        assert_eq!(normalize_permissions(&[]), Vec::<Permission>::new());
        assert_eq!(
            normalize_permissions(&[Permission::DavWrite]),
            [Permission::DavRead, Permission::DavWrite]
        );
        assert_eq!(
            normalize_permissions(&[Permission::WebUpload]),
            [Permission::Web, Permission::WebUpload]
        );
        assert_eq!(
            normalize_permissions(&[Permission::WebManage, Permission::WebUpload]),
            [
                Permission::Web,
                Permission::WebUpload,
                Permission::WebDelete,
                Permission::WebManage
            ]
        );
        assert_eq!(
            normalize_permissions(&[
                Permission::WebManage,
                Permission::DavWrite,
                Permission::Web,
                Permission::DavRead,
                Permission::DavWrite,
                Permission::WebUpload,
                Permission::WebDelete,
            ]),
            ALL_PERMISSIONS.to_vec()
        );
    }

    /// 网页侧的隐含链（防篡改权限的兼容契约）：只有 `web-manage` 的老账号要
    /// 补出 `web`、`web-upload`、`web-delete`；只有 `web-delete` 补出
    /// `web`、`web-upload`；输出顺序恒与 `ALL_PERMISSIONS` 一致。
    #[test]
    fn normalize_permissions_closes_web_chain() {
        assert_eq!(
            normalize_permissions(&[Permission::WebManage]),
            [
                Permission::Web,
                Permission::WebUpload,
                Permission::WebDelete,
                Permission::WebManage
            ]
        );
        assert_eq!(
            normalize_permissions(&[Permission::WebDelete]),
            [
                Permission::Web,
                Permission::WebUpload,
                Permission::WebDelete
            ]
        );
        // 顺序只由 ALL_PERMISSIONS 决定，与输入顺序无关。
        let expected: Vec<Permission> = ALL_PERMISSIONS.to_vec();
        assert_eq!(normalize_permissions(&expected), expected);
        let reversed: Vec<Permission> = expected.iter().rev().copied().collect();
        assert_eq!(normalize_permissions(&reversed), expected);
    }

    /// 手改配置里没补齐的老账号读入即补齐：只有 `web-manage`（甚至没有
    /// web-upload）的权限表，进内存就是整条链——账号接口的返回与会话判定
    /// 都直接受益，不需要各处再补。`web-delete` 的 kebab-case 名字往返不丢。
    #[test]
    fn unclosed_permissions_close_on_deserialize() {
        let text = "[[accounts]]\nid = \"ab12cd34\"\nname = \"old\"\npassword_hash = \"$argon2id$h\"\nroot = \"/\"\npermissions = [\"web-manage\"]\n";
        let settings: AppSettings = toml::from_str(text).expect("反序列化");
        assert_eq!(
            settings.accounts[0].permissions,
            [
                Permission::Web,
                Permission::WebUpload,
                Permission::WebDelete,
                Permission::WebManage
            ]
        );
        let written = toml::to_string_pretty(&settings).expect("序列化");
        assert!(
            written.contains("\"web-delete\""),
            "应含 web-delete：{written}"
        );
        let back: AppSettings = toml::from_str(&written).expect("再读回");
        assert_eq!(back.accounts, settings.accounts);
    }

    /// 读取侧不依赖权限表是否补齐：`has` 沿隐含链认整条——只有 `web-manage`
    /// 的老账号照旧能上传、能删除；只有 `web-delete` 能上传但不是管理别名。
    #[test]
    fn account_accessors_tolerate_unclosed_permissions() {
        let a = account(
            "id",
            "n",
            "h",
            "/",
            &[Permission::DavWrite, Permission::WebUpload],
        );
        assert!(a.dav_readable());
        assert!(a.dav_writable());
        assert!(a.web());
        assert!(!a.has(Permission::WebManage));
        assert!(!a.has(Permission::WebDelete));
        let legacy = account("id", "n", "h", "/", &[Permission::WebManage]);
        assert!(legacy.has(Permission::Web));
        assert!(legacy.has(Permission::WebUpload));
        assert!(legacy.has(Permission::WebDelete));
        assert!(legacy.web());
        let deleter = account("id", "n", "h", "/", &[Permission::WebDelete]);
        assert!(deleter.has(Permission::Web));
        assert!(deleter.has(Permission::WebUpload));
        assert!(!deleter.has(Permission::WebManage));
        let b = account("id", "n", "h", "/", &[Permission::Web]);
        assert!(b.web());
        assert!(!b.dav_readable());
        assert!(!b.dav_writable());
    }

    /// `load_or_create_settings`：旧版 `[remote]` 的 `listen` 键读入即折算并
    /// 写回——两道开关合成一道，只有「启用 + 公网」折算成开启；白名单与
    /// 密码哈希逐字保留（哪怕折算成关闭也不丢）；写回后的文本不再有
    /// `listen`，再读一次结果不变（幂等）。不认识的 `listen` 值按 loopback
    /// 处理、解析不能失败——否则会走到「默认设置覆盖写回」，抹掉白名单
    /// 与密码哈希。
    #[test]
    fn load_migrates_legacy_remote_listen_and_writes_back() {
        let legacy = |enabled: bool, listen: &str| {
            format!(
                "[remote]\nenabled = {enabled}\nlisten = \"{listen}\"\nallowed_ips = [\"203.0.113.7\"]\nallowed_hosts = [\"proxy.example.com\"]\npassword_hash = \"$argon2id$hash\"\n"
            )
        };
        let cases = [
            (legacy(true, "public"), true),
            (legacy(true, "loopback"), false),
            (legacy(false, "public"), false),
            // 手改坏掉的值：按 loopback 折算，解析不能失败。
            (legacy(true, "all"), false),
        ];
        for (text, expect_enabled) in cases {
            let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(&dir).expect("建临时目录");
            std::fs::write(dir.join("config.toml"), &text).expect("写旧配置");
            let settings = load_or_create_settings(&dir);
            assert_eq!(settings.remote.enabled, expect_enabled, "配置：{text}");
            // 白名单与密码哈希逐字保留。
            assert_eq!(settings.remote.allowed_ips, ["203.0.113.7"]);
            assert_eq!(settings.remote.allowed_hosts, ["proxy.example.com"]);
            assert_eq!(settings.remote.password_hash, "$argon2id$hash");
            // 写回后文本里不应再有 listen。
            let rewritten = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
            assert!(
                !rewritten.contains("listen"),
                "写回后不应再有 listen：{rewritten}"
            );
            // 再读一次结果不变（幂等）。
            let again = load_or_create_settings(&dir);
            assert_eq!(again.remote, settings.remote);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// 旧 `listen` 键的值连类型都不对（被手改成了数组 / 整数 / 布尔）：
    /// 仍然解析成功、按关闭折算，白名单与密码哈希逐字保留——绝不能走到
    /// 「解析失败 → 默认设置覆盖」那一步。
    #[test]
    fn load_tolerates_legacy_listen_of_wrong_type() {
        for bad in ["[]", "1", "true", "1.5"] {
            let text = format!(
                "[remote]\nenabled = true\nlisten = {bad}\nallowed_ips = [\"203.0.113.7\"]\nallowed_hosts = [\"proxy.example.com\"]\npassword_hash = \"$argon2id$hash\"\n"
            );
            let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(&dir).expect("建临时目录");
            std::fs::write(dir.join("config.toml"), &text).expect("写旧配置");
            let settings = load_or_create_settings(&dir);
            assert!(!settings.remote.enabled, "listen = {bad} 应折算为关闭");
            assert_eq!(settings.remote.allowed_ips, ["203.0.113.7"]);
            assert_eq!(settings.remote.allowed_hosts, ["proxy.example.com"]);
            assert_eq!(settings.remote.password_hash, "$argon2id$hash");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// 配置文件解析失败（类型不对）：原文件被改名备份、内容一字不差，
    /// 随后写入的是默认设置；再读一次不再产生新的备份。
    #[test]
    fn broken_config_is_backed_up_before_defaults_are_written() {
        let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let text = "port = \"not-a-number\"\n[webdav]\nenabled = true\n";
        std::fs::write(dir.join("config.toml"), text).expect("写坏配置");
        let settings = load_or_create_settings(&dir);
        assert_eq!(settings.port, DEFAULT_PORT, "应回退到默认设置");
        // 原文件被挪到 config.toml.broken，内容一字不差。
        let backup = dir.join("config.toml.broken");
        assert_eq!(std::fs::read_to_string(&backup).expect("备份"), text);
        // 现在的 config.toml 是默认设置。
        let now = load_or_create_settings(&dir);
        assert_eq!(now.port, DEFAULT_PORT);
        assert!(
            !dir.join("config.toml.broken-1").exists(),
            "第二次不应再备份"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 新格式配置（`[remote]` 没有 `listen` 键）读入时不触发写回，
    /// `enabled` 原样生效。
    #[test]
    fn load_keeps_new_format_remote_without_listen_untouched() {
        let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let text = "# 手写的注释不应被抹掉\n\n[remote]\nenabled = true\nallowed_ips = [\"203.0.113.7\"]\nallowed_hosts = []\npassword_hash = \"$argon2id$hash\"\n";
        std::fs::write(dir.join("config.toml"), text).expect("写新配置");
        let settings = load_or_create_settings(&dir);
        assert!(settings.remote.enabled);
        assert_eq!(settings.remote.allowed_ips, ["203.0.113.7"]);
        let after = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
        assert_eq!(after, text, "新格式配置不应被写回");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 有效监听地址：开启远程访问 = `0.0.0.0`（对外监听），关闭 = `127.0.0.1`。
    #[test]
    fn listen_host_follows_enabled_switch() {
        assert_eq!(
            RemoteSettings::default().listen_host().to_string(),
            "127.0.0.1"
        );
        let enabled = RemoteSettings {
            enabled: true,
            ..RemoteSettings::default()
        };
        assert_eq!(enabled.listen_host().to_string(), "0.0.0.0");
    }
}
