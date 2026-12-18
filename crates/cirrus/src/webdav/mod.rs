//! WebDAV 服务：挂在主服务的 `/dav` 路径下，Basic 认证，把云盘以 WebDAV 暴露出去。
//!
//! 没有独立监听：`/dav` 路由由主服务注册（`api/mod.rs::router`，启动时一次、
//! 永远在），因此连接层白名单与来源闸门（`remote.rs::GatedListener` +
//! `guard.rs::origin_guard`）自动覆盖 WebDAV。`guard.rs::is_dav` 让 `/dav`
//! 对浏览器侧规则（Host 校验、访问密码、跨站规则）让路——WebDAV 客户端
//! 只认这里的账号密码，主服务的访问密码对它不适用（反之亦然）。
//!
//! 服务本身是一份可整体热替换的不可变快照（[`DavService`]）：认证状态 +
//! 每个账号的 dav 处理器 + OPTIONS 兜底处理器。设置或账号变更时构建新
//! 快照替换 `AppState::webdav`，进行中的请求拿着旧快照自然处理完。
//!
//! - [`fs`]：云盘 → WebDAV 文件系统的适配；
//! - [`auth`]：Basic 认证、密码校验缓存与失败限速；
//! - 本文件：服务快照与 `/dav` 请求的入口处理。

pub mod auth;
pub mod fs;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use dav_server::davpath::DavPath;
use dav_server::fakels::FakeLs;
use dav_server::{DavHandler, DavMethodSet};

use crate::config::WebdavSettings;
use crate::state::AppState;

/// WebDAV 挂载在主服务上的路径前缀。
pub const PREFIX: &str = "/dav";

/// WebDAV 读取缓冲大小：dav-server 默认 16 KiB，对云盘下载太小。
const READ_BUF_SIZE: usize = 256 * 1024;
/// WebDAV 扩展头（`http` crate 的标准头常量里没有）。
const DEPTH: HeaderName = HeaderName::from_static("depth");
const DESTINATION: HeaderName = HeaderName::from_static("destination");

/// WebDAV 服务快照：一份不可变的认证状态 + 各账号的 dav 处理器。
///
/// 开启时放在 `AppState::webdav` 上，`/dav` 的每个请求从共享状态取当前
/// 快照处理；设置或账号变更时整体替换成新快照，进行中的请求拿着旧快照
/// 自然处理完，不需要任何额外的失效逻辑。
pub struct DavService {
    /// Basic 认证（账号表 + 凭据缓存 + 失败限速），见 [`auth::AuthState`]。
    auth: auth::AuthState,
    /// 用户 id → 该账号的 dav 处理器（根目录 / 只读各看各的）。
    handlers: Arc<HashMap<String, DavHandler>>,
    /// 兜底处理器：与任何账号无关，**只**给 OPTIONS 用——认证层对所有
    /// OPTIONS 一律免凭据，WebDAV 客户端的能力探测（无论带没带凭据）都
    /// 落在这里。它挂着 [`PlaceholderFs`]，应答与路径是否存在无关，也拿不
    /// 出任何内容。其余请求拿不到可识别的 id 一律 401，绝不回退到这里
    /// （失败时的默认给最小权限）。
    fallback: DavHandler,
}

impl DavService {
    /// 由设置构建一份服务快照：每个可登录账号各建一个处理器。
    /// 没有账号、密码哈希不合法、用户名或 id 冲突时返回 `Err(原因)`
    /// （校验在 [`auth::AuthState::new`] 里，文案沿用）。纯同步函数。
    pub fn new(state: &Arc<AppState>, settings: &WebdavSettings) -> Result<Self, String> {
        let auth = auth::AuthState::new(settings)?;
        let handlers = settings
            .users
            .iter()
            .map(|user| {
                (
                    user.id.clone(),
                    handler_for(state, &user.root, user.read_only),
                )
            })
            .collect();
        Ok(Self {
            auth,
            handlers: Arc::new(handlers),
            fallback: capability_handler(),
        })
    }

    /// 处理一条 `/dav` 请求。顺序固定（安全契约，不能变）：
    /// 前缀校验 → 认证 → 根目录保护 → 按账号分发。
    async fn handle(&self, peer: IpAddr, mut req: Request) -> Response {
        // 1. 规范化后的路径必须落在 `/dav` 前缀内。axum 的通配路由会把
        //    `/dav/../davx/y` 这样的原始路径接进来，规范化后已不在前缀内，
        //    必须在入口拒掉：dav-server 的前缀匹配是字节前缀匹配，否则
        //    它会把 `/davx/y` 当成账号根下的 `x/y`。
        if !path_in_prefix(req.uri().path()) {
            return StatusCode::NOT_FOUND.into_response();
        }
        // 2. 认证（必须在读取请求体之前完成）。
        if let Err(response) = self.auth.authenticate(&mut req, peer).await {
            return response;
        }
        // 3. 根目录保护与「目录整体删除」。
        let req = match harden(req) {
            Ok(req) => req,
            Err(response) => return response,
        };
        // 4. 按认证出的账号 id 分发；查不到时只有 OPTIONS（一律免凭据）落到
        //    兜底处理器，其余一律 401，绝不回退到兜底。
        let id = req
            .extensions()
            .get::<auth::AuthedUser>()
            .map(|u| u.id.as_str());
        let dav = match id.and_then(|id| self.handlers.get(id)) {
            Some(dav) => dav,
            None if req.method() == Method::OPTIONS => &self.fallback,
            None => return StatusCode::UNAUTHORIZED.into_response(),
        };
        dav.handle(req).await.into_response()
    }
}

/// `/dav` 路由的处理函数（`api/mod.rs::router` 注册）：取当前服务快照并
/// 交给它处理；服务关闭（快照为 `None`）时一律 404 空响应体。
pub async fn serve(
    State(state): State<Arc<AppState>>,
    ConnectInfo(conn): ConnectInfo<crate::remote::ConnInfo>,
    req: Request,
) -> Response {
    dav_response(&state, conn.peer.ip(), req).await
}

/// 从共享状态取当前快照并处理一条 `/dav` 请求。
async fn dav_response(state: &AppState, peer: IpAddr, req: Request) -> Response {
    let snapshot = state.webdav.read().unwrap().clone();
    let Some(service) = snapshot else {
        // 服务关闭：`/dav` 下不存在任何资源。404 空体，不暴露任何信息。
        return StatusCode::NOT_FOUND.into_response();
    };
    service.handle(peer, req).await
}

/// 原始路径经 dav-server 的规则规范化后是否落在 `/dav` 前缀内
/// （等于 `/dav` 或以 `/dav/` 开头）。
///
/// 用 dav-server 自己的解析器 [`DavPath::new`]：逐段解码、合并 `.` / `..`
/// 的规则与它对请求路径的解读完全一致——`/dav/a/..` 规范化为 `/dav`（在
/// 前缀内），`/dav/../davx/y` 规范化为 `/davx/y`（不在）。解析失败（非法
/// 编码、`#`、爬出根等）同样按「不在前缀内」处理：dav-server 之后也收不下它。
fn path_in_prefix(raw: &str) -> bool {
    match DavPath::new(raw) {
        Ok(path) => in_prefix(path.with_prefix().as_bytes()),
        Err(_) => false,
    }
}

/// 路径是否指向「账号根」（WebDAV 视角的根目录）：规范化后等于 `/dav` 或
/// `/dav/`——`/dav/.`、`/dav/a/..`、`/dav//` 都算。解析失败的路径不算根：
/// 它根本进不了前缀（[`path_in_prefix`] 已拒），或会被 dav-server 报 4xx。
fn is_account_root(raw: &str) -> bool {
    match DavPath::new(raw) {
        Ok(path) => {
            let path = path.with_prefix().as_bytes();
            path == b"/dav" || path == b"/dav/"
        }
        Err(_) => false,
    }
}

/// 规范化路径字节是否在前缀内：等于 `/dav` 或以 `/dav/` 开头。
fn in_prefix(path: &[u8]) -> bool {
    path == PREFIX.as_bytes() || path.starts_with(format!("{PREFIX}/").as_bytes())
}

/// 破坏性请求的根目录保护，以及「目录整体删除」。
///
/// dav-server 对 `DELETE <目录>` 的默认做法是自己递归：`read_dir` 之后把每个子项逐个
/// 交给文件系统删，遇到错误只是跳过继续。放到云盘上有两个后果：`DELETE /dav`（账号根）
/// 等于清空整个根文件夹（它对根目录没有任何保护，文件系统层只能拒绝删根目录本身，
/// 拦不住它去删子项）；删一个普通文件夹时，里面的文件是一个个进回收站的，
/// 还原时不是一个整体。所以在请求到达它之前：
///
/// - 目标是账号根、或 COPY / MOVE 的目标是账号根时，只放行 GET / HEAD / OPTIONS /
///   PROPFIND；
/// - 所有 DELETE 一律改写成 `Depth: 0`：dav-server 见到它就只调一次 `fs.remove_dir`，
///   它那段递归遍历的代码永远走不到，整个文件夹由一次云端调用移入回收站。
///
/// 返回 `Err(响应)` 表示请求被拒绝（403），调用方直接把它发回去。
fn harden(mut req: Request) -> Result<Request, Response> {
    let method = req.method().clone();
    let at_root = is_account_root(req.uri().path())
        || (matches!(method.as_str(), "COPY" | "MOVE") && destination_is_root(req.headers()));
    if at_root && !(method.is_safe() || method.as_str() == "PROPFIND") {
        tracing::warn!("WebDAV 拒绝针对根目录的 {method} 请求");
        return Err(StatusCode::FORBIDDEN.into_response());
    }
    if method == Method::DELETE {
        req.headers_mut()
            .insert(DEPTH, HeaderValue::from_static("0"));
    }
    Ok(req)
}

/// `Destination` 头（绝对 URI 或绝对路径）是否指向账号根。
///
/// 路径不在 `/dav` 前缀内时不算根：交给 dav-server 去报错（它自己的
/// 前缀校验会拒掉跨前缀的搬运目标）。
fn destination_is_root(headers: &HeaderMap) -> bool {
    let Some(dest) = headers.get(DESTINATION).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let path = match dest.split_once("://") {
        Some((_, rest)) => match rest.split_once('/') {
            Some((_, path)) => format!("/{path}"),
            None => "/".to_string(),
        },
        None => dest.to_string(),
    };
    is_account_root(&path)
}

/// 可用的访问地址：主服务端口上的 `/dav`。回环地址恒有一个；
/// `remote_enabled`（允许远程连接，即主服务监听 `0.0.0.0`）时再列出各网卡
/// 的局域网 IPv4 地址。纯函数。
pub fn urls(port: u16, remote_enabled: bool) -> Vec<String> {
    let mut urls = vec![format!("http://127.0.0.1:{port}{PREFIX}/")];
    if remote_enabled {
        urls.extend(
            lan_ipv4s()
                .into_iter()
                .map(|ip| format!("http://{ip}:{port}{PREFIX}/")),
        );
    }
    urls
}

/// 各网卡上可供局域网 / 公网访问的 IPv4 地址，私有网段（10 / 172.16 / 192.168）排在前面。
///
/// 不能靠「UDP connect 探测默认路由」：装了代理虚拟网卡的机器上默认路由在虚拟网卡上
/// （常见的是 198.18.0.0/15 的 fake-ip 网段），探出来的地址别的设备根本连不上。
fn lan_ipv4s() -> Vec<Ipv4Addr> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut out: Vec<Ipv4Addr> = interfaces
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => Some(v4.ip),
            _ => None,
        })
        .filter(is_lan_candidate)
        .collect();
    out.sort_by_key(|ip| !ip.is_private());
    out.dedup();
    out
}

/// 这个地址是否可能被别的设备访问：排除回环、链路本地、未指定、组播、文档用地址，
/// 以及常被虚拟网卡占用的保留网段（198.18.0.0/15 基准测试 / fake-ip、240.0.0.0/4）。
fn is_lan_candidate(ip: &Ipv4Addr) -> bool {
    let o = ip.octets();
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_documentation()
        && !ip.is_broadcast()
        && !(o[0] == 198 && (o[1] & 0xFE) == 18)
        && o[0] < 240
}

/// 为一个账号构建 dav 处理器：`root` 是它的可见根目录（`/` = 整个云盘），
/// `read_only` 为真时只挂浏览与下载所需的方法集。请求路径与 `Destination`
/// 都按 [`PREFIX`] 解析（文件系统收到的是去掉前缀后的路径）。
fn handler_for(state: &Arc<AppState>, root: &str, read_only: bool) -> DavHandler {
    let mut builder = DavHandler::builder()
        .filesystem(fs::filesystem(Arc::clone(state), root))
        .locksystem(FakeLs::new()) // Windows 映射网络盘需要 LOCK / UNLOCK 有处安放
        .strip_prefix(PREFIX)
        .autoindex(false)
        .read_buf_size(READ_BUF_SIZE);
    if read_only {
        builder = builder.methods(method_set(true));
    }
    builder.build_handler()
}

/// 兜底处理器：与任何账号无关，**只**服务 OPTIONS（每一个 OPTIONS——客户端
/// 的能力探测，无论带没带凭据——都会落到这里，没有「已认证的 OPTIONS」）。
/// 应答头（`DAV` / `MS-Author-Via` / `Allow`）全部由 dav-server 照常给出，不自己拼：
///
/// - `Allow` 与路径是否存在无关：[`PlaceholderFs`] 对任何路径都报「已存在的
///   目录」，客户端得到的是旧版根目录式的方法集——根 `OPTIONS,PROPFIND,COPY,
///   LOCK,UNLOCK`，其余路径再多 `MOVE,DELETE`——探不出云盘里任何路径是否存在；
/// - 除 OPTIONS 外的一切方法都被拒绝，拿不出任何内容（见 [`PlaceholderFs`]）。
fn capability_handler() -> DavHandler {
    DavHandler::builder()
        .filesystem(Box::new(PlaceholderFs))
        .locksystem(FakeLs::new()) // Allow 里要能报 LOCK / UNLOCK
        .strip_prefix(PREFIX)
        // PROPFIND / GET / DELETE 走 `symlink_metadata`（拒绝），与 OPTIONS 的
        // `metadata`（报目录）分开，见 [`PlaceholderFs`]。
        .hide_symlinks(true)
        .build_handler()
}

/// 兜底处理器的占位元数据：任何路径都是一个零长度的目录。
#[derive(Debug, Clone)]
struct PlaceholderDirMeta;

impl dav_server::fs::DavMetaData for PlaceholderDirMeta {
    fn len(&self) -> u64 {
        0
    }
    fn modified(&self) -> dav_server::fs::FsResult<std::time::SystemTime> {
        Ok(std::time::SystemTime::UNIX_EPOCH)
    }
    fn is_dir(&self) -> bool {
        true
    }
    fn is_symlink(&self) -> bool {
        false
    }
}

/// 兜底处理器的占位文件系统：进程内空壳，绝不接触 [`AppState`] / 云盘。
///
/// 它只为 OPTIONS 的能力探测提供「路径存在且是目录」的元数据（dav-server 的
/// `handle_options` 按元数据挑 `Allow` 方法集）；其余能力一律拒绝：
///
/// - `metadata`：任何路径都返回 [`PlaceholderDirMeta`]，让 `Allow` 与路径是否
///   存在无关；
/// - `symlink_metadata`：返回 `Forbidden`。dav-server 0.12 里 `metadata` 一旦
///   成功，PROPFIND 就会回 207（多状态），所以给 GET / PROPFIND / DELETE 走的
///   `symlink_metadata`（处理器开了 `hide_symlinks`）单独挂拒绝——空壳连
///   「这是个目录」都不确认；
/// - `open` / `read_dir`：返回 `NotImplemented`，拿不出任何内容；
/// - `remove_dir` / `remove_file`：返回 `Forbidden`；`create_dir` 用 trait 缺省
///   的 `NotImplemented`。
#[derive(Clone)]
struct PlaceholderFs;

impl dav_server::fs::DavFileSystem for PlaceholderFs {
    fn open<'a>(
        &'a self,
        _path: &'a DavPath,
        _options: dav_server::fs::OpenOptions,
    ) -> dav_server::fs::FsFuture<'a, Box<dyn dav_server::fs::DavFile>> {
        Box::pin(async move { Err(dav_server::fs::FsError::NotImplemented) })
    }
    fn read_dir<'a>(
        &'a self,
        _path: &'a DavPath,
        _meta: dav_server::fs::ReadDirMeta,
    ) -> dav_server::fs::FsFuture<'a, dav_server::fs::FsStream<Box<dyn dav_server::fs::DavDirEntry>>>
    {
        Box::pin(async move { Err(dav_server::fs::FsError::NotImplemented) })
    }
    fn metadata<'a>(
        &'a self,
        _path: &'a DavPath,
    ) -> dav_server::fs::FsFuture<'a, Box<dyn dav_server::fs::DavMetaData>> {
        Box::pin(
            async move { Ok(Box::new(PlaceholderDirMeta) as Box<dyn dav_server::fs::DavMetaData>) },
        )
    }
    fn symlink_metadata<'a>(
        &'a self,
        _path: &'a DavPath,
    ) -> dav_server::fs::FsFuture<'a, Box<dyn dav_server::fs::DavMetaData>> {
        Box::pin(async move { Err(dav_server::fs::FsError::Forbidden) })
    }
    fn remove_dir<'a>(&'a self, _path: &'a DavPath) -> dav_server::fs::FsFuture<'a, ()> {
        Box::pin(async move { Err(dav_server::fs::FsError::Forbidden) })
    }
    fn remove_file<'a>(&'a self, _path: &'a DavPath) -> dav_server::fs::FsFuture<'a, ()> {
        Box::pin(async move { Err(dav_server::fs::FsError::Forbidden) })
    }
}

/// 只读模式只放行浏览与下载所需的方法（GET / HEAD / OPTIONS / PROPFIND）。
fn method_set(read_only: bool) -> DavMethodSet {
    if read_only {
        DavMethodSet::WEBDAV_RO
    } else {
        DavMethodSet::all()
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use std::time::Duration;

    use axum::body::Body;
    use axum::extract::Request;
    use axum::http::{HeaderValue, Request as HttpRequest, StatusCode, header};
    use axum::response::Response;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use dav_server::DavMethod;

    use super::*;
    use crate::config::{AppSettings, RemoteSettings, WebdavUser};
    use crate::state::AppState;

    /// 测试对端地址（本机回环）。
    fn peer() -> IpAddr {
        IpAddr::from([127, 0, 0, 1])
    }

    fn basic(user: &str, password: &str) -> String {
        format!("Basic {}", BASE64.encode(format!("{user}:{password}")))
    }

    /// 测试用的两份合法密码哈希（argon2 全测试进程只跑一次）。
    fn sample_hashes() -> (String, String) {
        static HASHES: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
        HASHES
            .get_or_init(|| {
                (
                    auth::hash_password("secret").expect("hash_password"),
                    auth::hash_password("sub-secret").expect("hash_password"),
                )
            })
            .clone()
    }

    /// 主服务远程访问密码的哈希（集成测试用，全测试进程只跑一次）。
    fn gate_hash() -> String {
        static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        HASH.get_or_init(|| crate::remote::hash_password("gate-secret").expect("hash_password"))
            .clone()
    }

    /// 构造一个测试账号（根 `/`）。
    fn test_user(id: &str, name: &str, password_hash: &str, read_only: bool) -> WebdavUser {
        WebdavUser {
            id: id.into(),
            name: name.into(),
            password_hash: password_hash.into(),
            root: "/".into(),
            read_only,
        }
    }

    /// 测试用设置：单个账号（`user` / `secret`，id `u1234567`，根 `/`，可写）。
    fn test_settings() -> WebdavSettings {
        WebdavSettings {
            enabled: true,
            users: vec![test_user("u1234567", "user", &sample_hashes().0, false)],
        }
    }

    /// 两个账号（`user` 全盘可写 + `alice` 根 `/相册`，id `subid001`）的测试设置。
    fn settings_with_two_accounts(alice_read_only: bool) -> WebdavSettings {
        WebdavSettings {
            enabled: true,
            users: vec![
                test_user("u1234567", "user", &sample_hashes().0, false),
                test_user("subid001", "alice", &sample_hashes().1, alice_read_only),
            ],
        }
    }

    /// 临时目录里的 AppState（每个测试一份，服务快照默认为空，各测试自己放）。
    fn test_state() -> Arc<AppState> {
        let dir = std::env::temp_dir().join(format!("cirrus-dav-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("config")).expect("建临时目录");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        AppState::build(
            13900,
            AppSettings::default(),
            dir.join("config"),
            dir.join("cache"),
            tx,
        )
    }

    /// 按设置在临时 AppState 上构建服务快照。
    fn service_with(settings: &WebdavSettings) -> DavService {
        DavService::new(&test_state(), settings).expect("DavService")
    }

    fn request(method: &'static str, uri: &'static str, authorization: Option<&str>) -> Request {
        let mut builder = HttpRequest::builder().method(method).uri(uri);
        if let Some(value) = authorization {
            builder = builder.header(header::AUTHORIZATION, value);
        }
        builder.body(Body::empty()).expect("构造请求")
    }

    /// 走完整入口（前缀校验 → 认证 → 根目录保护 → 分发）。
    async fn send(
        service: &DavService,
        method: &'static str,
        uri: &'static str,
        authorization: Option<&str>,
    ) -> Response {
        service
            .handle(peer(), request(method, uri, authorization))
            .await
    }

    async fn status_of(response: Response) -> StatusCode {
        response.status()
    }

    async fn body_of(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("读取响应体");
        String::from_utf8_lossy(&bytes).into_owned()
    }

    // ---------- 认证与分发 ----------

    /// OPTIONS 是 WebDAV 客户端探测能力的预检，无凭据也放行。
    #[tokio::test]
    async fn allows_options_without_credentials() {
        let service = service_with(&test_settings());
        let response = send(&service, "OPTIONS", "/dav", None).await;
        assert_eq!(status_of(response).await, StatusCode::OK);
    }

    /// PROPFIND 无凭据 → 401 + WWW-Authenticate。
    #[tokio::test]
    async fn rejects_propfind_without_credentials() {
        let service = service_with(&test_settings());
        let response = send(&service, "PROPFIND", "/dav/x", None).await;
        let status = response.status();
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let www = response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .expect("应带 WWW-Authenticate")
            .clone();
        assert_eq!(www, HeaderValue::from_static(auth::WWW_AUTHENTICATE));
    }

    /// 错密码 → 401。
    #[tokio::test]
    async fn rejects_wrong_password() {
        let service = service_with(&test_settings());
        let response = send(
            &service,
            "PROPFIND",
            "/dav/x",
            Some(&basic("user", "wrong")),
        )
        .await;
        assert_eq!(status_of(response).await, StatusCode::UNAUTHORIZED);
    }

    /// 未知用户名 → 401（快路径，不为它消耗 argon2）。
    #[tokio::test]
    async fn rejects_unknown_username() {
        let service = service_with(&test_settings());
        let response = send(
            &service,
            "PROPFIND",
            "/dav/x",
            Some(&basic("nobody", "secret")),
        )
        .await;
        assert_eq!(status_of(response).await, StatusCode::UNAUTHORIZED);
    }

    /// 同一 IP 连错 10 次后 → 429（错用户名走快路径，避免重复跑 argon2）；
    /// 第 11 次即使带正确凭据也被 429 挡下。
    #[tokio::test]
    async fn blocks_ip_after_ten_failures() {
        let service = service_with(&test_settings());
        for _ in 0..auth::FAILURE_LIMIT {
            let response = send(
                &service,
                "PROPFIND",
                "/dav/x",
                Some(&basic("who", "secret")),
            )
            .await;
            assert_eq!(status_of(response).await, StatusCode::UNAUTHORIZED);
        }
        let response = send(
            &service,
            "PROPFIND",
            "/dav/x",
            Some(&basic("user", "secret")),
        )
        .await;
        assert_eq!(status_of(response).await, StatusCode::TOO_MANY_REQUESTS);
    }

    /// 密码正确 → 通过认证；之后进入 dav 处理器（VoidFs 兜底），
    /// 状态码与认证无关（不是 401 / 429 即可）。
    #[tokio::test]
    async fn accepts_correct_password() {
        let service = service_with(&test_settings());
        let response = send(
            &service,
            "PROPFIND",
            "/dav/x",
            Some(&basic("user", "secret")),
        )
        .await;
        let status = status_of(response).await;
        assert_ne!(status, StatusCode::UNAUTHORIZED);
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS);
    }

    /// OPTIONS 的能力探测应答（走完整入口，带不带凭据都一样——认证层对
    /// OPTIONS 一律免凭据，全部落到兜底处理器）：任何路径都 200，`DAV` 头
    /// 报 1 / 2 / 3，`Allow` 与路径是否存在无关——三个非根路径完全相同且含
    /// MOVE / DELETE，根路径不含（dav-server 不在根上列这两个）。
    #[tokio::test]
    async fn options_capability_matches_legacy_root_answer() {
        let service = service_with(&test_settings());
        // 读出 OPTIONS 应答的状态与 DAV / Allow 头。
        async fn options_via(
            service: &DavService,
            authorization: Option<&str>,
            uri: &'static str,
        ) -> (StatusCode, String, String) {
            let response = send(service, "OPTIONS", uri, authorization).await;
            let status = response.status();
            let header_of = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .unwrap_or_else(|| panic!("OPTIONS 应带 {name} 头"))
                    .to_str()
                    .expect("头是文本")
                    .to_string()
            };
            (status, header_of("dav"), header_of("allow"))
        }

        let user_credentials = basic("user", "secret");
        let mut non_root_allows = Vec::new();
        for (uri, authorization) in [
            ("/dav", None),
            ("/dav/a/b", None),
            ("/dav/missing/x", None),
            ("/dav/a/b", Some(user_credentials.as_str())),
        ] {
            let (status, dav, allow) = options_via(&service, authorization, uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            // DAV 兼容级别 1 / 2 / 3。
            let classes = dav.split(',').collect::<Vec<_>>();
            for level in ["1", "2", "3"] {
                assert!(classes.contains(&level), "DAV 头应含 {level}：{dav}");
            }
            if uri == "/dav" {
                // 账号根：dav-server 不在根上列 MOVE / DELETE。
                for method in ["PROPFIND", "COPY", "LOCK", "UNLOCK"] {
                    assert!(allow.contains(method), "根 Allow 应含 {method}：{allow}");
                }
                for method in ["MOVE", "DELETE", "PUT", "MKCOL"] {
                    assert!(!allow.contains(method), "根 Allow 不应含 {method}：{allow}");
                }
            } else {
                non_root_allows.push((uri, authorization.is_some(), allow));
            }
        }
        // 三个非根路径（存在与否、带不带凭据）的 Allow 完全相同。
        let (_, _, first) = &non_root_allows[0];
        for (uri, authed, allow) in &non_root_allows[1..] {
            assert_eq!(allow, first, "{uri}（带凭据：{authed}）的 Allow 不一致");
        }
        for method in ["PROPFIND", "COPY", "MOVE", "DELETE", "LOCK", "UNLOCK"] {
            assert!(first.contains(method), "非根 Allow 应含 {method}：{first}");
        }
        for method in ["PUT", "MKCOL"] {
            assert!(
                !first.contains(method),
                "非根 Allow 不应含 {method}：{first}"
            );
        }
    }

    /// 只读账号：PUT 在协议层就没有（405，处理器根本没建写方法），
    /// 浏览类请求照常进入处理器。
    #[tokio::test]
    async fn read_only_account_has_no_write_methods() {
        let service = service_with(&settings_with_two_accounts(true));
        // 只读账号的 PUT → 405（不是认证问题）。
        let response = send(
            &service,
            "PUT",
            "/dav/x.txt",
            Some(&basic("alice", "sub-secret")),
        )
        .await;
        assert_eq!(status_of(response).await, StatusCode::METHOD_NOT_ALLOWED);
        // 同一请求走可写账号 → 到得了处理器（VoidFs 兜底，不是 405）。
        let response = send(
            &service,
            "PUT",
            "/dav/x.txt",
            Some(&basic("user", "secret")),
        )
        .await;
        let status = status_of(response).await;
        assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert_ne!(status, StatusCode::UNAUTHORIZED);
    }

    /// 各账号认证通过后都被分发到自己的处理器。
    #[tokio::test]
    async fn dispatches_each_account_to_its_own_handler() {
        let service = service_with(&settings_with_two_accounts(false));
        for (name, password) in [("alice", "sub-secret"), ("user", "secret")] {
            let response = send(&service, "PROPFIND", "/dav/", Some(&basic(name, password))).await;
            let status = status_of(response).await;
            assert_ne!(status, StatusCode::UNAUTHORIZED, "{name}");
            assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{name}");
        }
    }

    /// 失败时的默认给最小权限：处理器表里查不到认证出的用户 id 时，非 OPTIONS
    /// 请求一律 401，绝不落到兜底处理器上；无凭据的 OPTIONS 仍交给兜底
    /// 处理器（客户端用它探测能力）。
    ///
    /// 为了把「绝不落到兜底处理器」做成可观察的断言，这里把快照的处理器表
    /// 换成空表并给兜底处理器挂上会记录调用的文件系统：请求若真的落到它头上，
    /// 调用记录不会是空的。生产代码里两者同源于一份设置，永远对得上；
    /// 这条用例证明的是分发规则本身。
    #[tokio::test]
    async fn unknown_user_never_reaches_the_fallback_handler() {
        let mut service = service_with(&test_settings());
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        // 空表：连唯一账号的 id 都查不到；兜底处理器换成会记录调用的。
        service.handlers = Arc::new(HashMap::new());
        service.fallback = DavHandler::builder()
            .filesystem(Box::new(RecordingFs {
                calls: Arc::clone(&calls),
                entries: Arc::default(),
            }))
            .locksystem(FakeLs::new())
            .build_handler();
        // 账号凭据通过认证，但分发不到处理器 → 401，兜底处理器一次都没被碰。
        let response = send(
            &service,
            "DELETE",
            "/dav/a/b",
            Some(&basic("user", "secret")),
        )
        .await;
        assert_eq!(status_of(response).await, StatusCode::UNAUTHORIZED);
        assert!(calls.lock().unwrap().is_empty());
        // 无凭据的 OPTIONS → 不是 401。
        let response = send(&service, "OPTIONS", "/dav", None).await;
        assert_ne!(status_of(response).await, StatusCode::UNAUTHORIZED);
    }

    /// 兜底处理器是进程内空壳：直接对它发 PROPFIND / GET / PUT / MKCOL /
    /// DELETE，没有任何一个是 207 或带出内容的成功应答；MKCOL 造不出任何东西
    /// （之后再 PROPFIND 仍不是 207）。只有 OPTIONS 的能力探测会拿到应答。
    #[tokio::test]
    async fn capability_handler_serves_no_content() {
        for method in ["PROPFIND", "GET", "PUT", "MKCOL", "DELETE"] {
            let body = if method == "PUT" {
                Body::from("hi")
            } else {
                Body::empty()
            };
            let request = HttpRequest::builder()
                .method(method)
                .uri("/x")
                .body(body)
                .expect("构造请求");
            let response = capability_handler().handle(request).await.into_response();
            let status = response.status();
            assert!(
                status.is_client_error() || status.is_server_error(),
                "{method} 不应成功，实际 {status}"
            );
            // 207 MultiStatus 是 PROPFIND 的成功应答，只有真文件系统才给得出来。
            assert_ne!(status.as_u16(), 207, "{method}");
        }
        // MKCOL 是错误且造不出任何东西：之后再 PROPFIND 仍不是 207。
        let request = HttpRequest::builder()
            .method("MKCOL")
            .uri("/new")
            .body(Body::empty())
            .expect("构造请求");
        let response = capability_handler().handle(request).await.into_response();
        assert!(
            response.status().is_client_error() || response.status().is_server_error(),
            "MKCOL 不应成功，实际 {}",
            response.status()
        );
        let request = HttpRequest::builder()
            .method("PROPFIND")
            .uri("/new")
            .body(Body::empty())
            .expect("构造请求");
        let response = capability_handler().handle(request).await.into_response();
        assert_ne!(response.status().as_u16(), 207);
    }

    // ---------- 方法集 ----------

    /// 只读方法集：放行 GET / HEAD / OPTIONS / PROPFIND，拒绝一切写方法。
    #[test]
    fn read_only_method_set_only_allows_reads() {
        let methods = method_set(true);
        for allowed in [
            DavMethod::Get,
            DavMethod::Head,
            DavMethod::Options,
            DavMethod::PropFind,
        ] {
            assert!(methods.contains(allowed), "应放行 {allowed:?}");
        }
        for denied in [
            DavMethod::Put,
            DavMethod::Delete,
            DavMethod::MkCol,
            DavMethod::Copy,
            DavMethod::Move,
            DavMethod::PropPatch,
            DavMethod::Lock,
            DavMethod::Unlock,
        ] {
            assert!(!methods.contains(denied), "只读模式应拒绝 {denied:?}");
        }
    }

    /// 读写模式放行全部方法。
    #[test]
    fn read_write_method_set_allows_all() {
        let methods = method_set(false);
        for method in [
            DavMethod::Put,
            DavMethod::Delete,
            DavMethod::MkCol,
            DavMethod::Lock,
        ] {
            assert!(methods.contains(method), "读写模式应放行 {method:?}");
        }
    }

    // ---------- urls ----------

    /// urls：主服务端口上的 `/dav`，回环地址恒有且排第一。
    #[test]
    fn urls_loopback_first() {
        assert_eq!(urls(13900, false), vec!["http://127.0.0.1:13900/dav/"]);
    }

    /// 允许远程连接时回环地址仍在首位，其余（若有）都指向同一端口。
    #[test]
    fn urls_remote_appends_lan_addresses() {
        let urls = urls(13900, true);
        assert_eq!(urls[0], "http://127.0.0.1:13900/dav/");
        for url in &urls[1..] {
            assert!(url.ends_with(":13900/dav/"), "意外的地址：{url}");
        }
    }

    /// 局域网地址候选：真实网卡的要，虚拟 / 保留网段的不要。
    #[test]
    fn lan_candidates_exclude_virtual_and_reserved_ranges() {
        for ip in ["192.168.1.2", "10.0.0.5", "172.16.3.4", "8.8.8.8"] {
            assert!(is_lan_candidate(&ip.parse().unwrap()), "{ip} 应列为候选");
        }
        for ip in [
            "127.0.0.1",
            "0.0.0.0",
            "169.254.1.1",
            "198.18.0.1",
            "198.19.255.254",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_lan_candidate(&ip.parse().unwrap()), "{ip} 不应列为候选");
        }
    }

    // ---------- 前缀与账号根判定（纯函数） ----------

    /// 前缀判定用 dav-server 自己的解析器：`..` 合并后爬出前缀的写法一律
    /// 不在前缀内（这正是必须查的原因——dav-server 的前缀匹配是字节匹配）。
    #[test]
    fn path_in_prefix_uses_normalized_path() {
        for raw in [
            "/dav",
            "/dav/",
            "/dav/a/b",
            "/dav/a/..",
            "/dav/.",
            "/dav//",
            "/dav/a/./b",
        ] {
            assert!(path_in_prefix(raw), "{raw} 应在前缀内");
        }
        for raw in [
            "/",
            "/davx",
            "/davx/y",
            "/DAV/x",
            "/dav/..",
            "/dav/../x",
            "/dav/../davx/y",
            "/dav/%2e%2e",
        ] {
            assert!(!path_in_prefix(raw), "{raw} 不应在前缀内");
        }
    }

    /// 解析失败的路径按「不在前缀内」处理（非可打印 ASCII、`#`、段内 `/`）。
    #[test]
    fn path_in_prefix_rejects_unparsable_paths() {
        for raw in ["/dav/a#b", "/dav/a\0b", "/dav/a/b\0"] {
            assert!(!path_in_prefix(raw), "{raw:?} 应视为不在前缀内");
        }
    }

    /// 账号根的判定：`/dav`、`/dav/`、`/dav/.`、`/dav/a/..`、`/dav//` 都算，
    /// 其余（哪怕只差一段）不算。
    #[test]
    fn account_root_cases() {
        for raw in [
            "/dav",
            "/dav/",
            "/dav/.",
            "/dav/a/..",
            "/dav//",
            "/dav/x/..",
        ] {
            assert!(is_account_root(raw), "{raw} 应算账号根");
        }
        for raw in [
            "/",
            "/davx",
            "/dav/a",
            "/dav/a/",
            "/dav/a/b",
            "/dav/..",
            "/dav/../x",
            "/dav/%2e%2e",
        ] {
            assert!(!is_account_root(raw), "{raw} 不应算账号根");
        }
    }

    // ---------- 根目录保护与目录整体删除（harden，纯函数探针） ----------

    /// 账号根上的破坏性请求一律 403，到不了处理器。
    #[tokio::test]
    async fn harden_rejects_destructive_requests_on_account_root() {
        for (method, uri) in [
            ("DELETE", "/dav"),
            ("DELETE", "/dav/"),
            ("DELETE", "/dav//"),
            ("DELETE", "/dav/a/.."),
            ("DELETE", "/dav/./"),
            ("PUT", "/dav"),
            ("MKCOL", "/dav/"),
            ("MOVE", "/dav/"),
            ("COPY", "/dav/"),
            ("POST", "/dav/"),
            ("PROPPATCH", "/dav/"),
            ("PATCH", "/dav/"),
        ] {
            let result = harden(request(method, uri, None));
            assert!(
                matches!(result, Err(ref r) if r.status() == StatusCode::FORBIDDEN),
                "{method} {uri} 应 403"
            );
        }
    }

    /// COPY / MOVE 的 Destination 指向账号根 → 403（绝对 URI 与绝对路径都认）。
    #[tokio::test]
    async fn harden_rejects_copy_move_onto_account_root() {
        for method in ["COPY", "MOVE"] {
            for dest in [
                "/dav/",
                "/dav",
                "/dav/a/..",
                "http://h:13900/dav/",
                "http://h:13900/dav",
            ] {
                let mut builder = HttpRequest::builder().method(method).uri("/dav/a.txt");
                builder = builder.header(DESTINATION, dest);
                let req = builder.body(Body::empty()).expect("构造请求");
                let result = harden(req);
                assert!(
                    matches!(result, Err(ref r) if r.status() == StatusCode::FORBIDDEN),
                    "{method} → {dest} 应 403"
                );
            }
        }
    }

    /// Destination 不在前缀内时不算根：交给 dav-server 去报错，harden 放行。
    #[tokio::test]
    async fn destination_outside_prefix_is_not_root() {
        for dest in ["http://h/other/x", "/other/x", "http://h:13900/"] {
            let mut builder = HttpRequest::builder().method("MOVE").uri("/dav/a.txt");
            builder = builder.header(DESTINATION, dest);
            let req = builder.body(Body::empty()).expect("构造请求");
            assert!(harden(req).is_ok(), "MOVE → {dest} 不该被根目录保护拦下");
        }
    }

    /// 账号根上的只读请求照常放行。
    #[tokio::test]
    async fn harden_allows_read_requests_on_account_root() {
        for (method, uri) in [
            ("GET", "/dav"),
            ("OPTIONS", "/dav/"),
            ("PROPFIND", "/dav/"),
            ("PROPFIND", "/dav/a/.."),
        ] {
            let result = harden(request(method, uri, None));
            assert!(result.is_ok(), "{method} {uri} 应放行");
        }
        // HEAD 没有响应体，这里只看放行。
        assert!(harden(request("HEAD", "/dav/", None)).is_ok());
    }

    /// DELETE 一律改写成 `Depth: 0`（客户端自己带了 infinity 也覆盖）；
    /// 其它方法的 Depth 头原样保留（PROPFIND 依赖它）。
    #[tokio::test]
    async fn depth_header_rules() {
        let depth_of = |req: Request| match harden(req) {
            Ok(req) => req
                .headers()
                .get(DEPTH)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-")
                .to_string(),
            Err(_) => "<403>".to_string(),
        };
        assert_eq!(depth_of(request("DELETE", "/dav/a/b/", None)), "0");
        let mut with_depth = request("DELETE", "/dav/a.txt", None);
        with_depth
            .headers_mut()
            .insert(DEPTH, HeaderValue::from_static("infinity"));
        assert_eq!(depth_of(with_depth), "0");
        let mut propfind = request("PROPFIND", "/dav/", None);
        propfind
            .headers_mut()
            .insert(DEPTH, HeaderValue::from_static("1"));
        assert_eq!(depth_of(propfind), "1");
        assert_eq!(depth_of(request("GET", "/dav/a", None)), "-");
    }

    // ---------- 与 dav-server 的对接（RecordingFs） ----------

    /// 记录调用的最小文件系统：所有路径都当成目录；read_dir 可返回预置条目。
    #[derive(Clone, Default)]
    struct RecordingFs {
        calls: Arc<std::sync::Mutex<Vec<String>>>,
        /// read_dir 返回的预置条目（名字, 是否目录）；缺省为空目录。
        entries: Arc<Vec<(&'static str, bool)>>,
    }

    impl RecordingFs {
        fn note(&self, call: String) {
            self.calls.lock().unwrap().push(call);
        }
    }

    /// 测试元数据：目录与否可配。
    #[derive(Debug, Clone)]
    struct TestMeta {
        dir: bool,
    }

    impl dav_server::fs::DavMetaData for TestMeta {
        fn len(&self) -> u64 {
            0
        }
        fn modified(&self) -> dav_server::fs::FsResult<std::time::SystemTime> {
            Ok(std::time::SystemTime::UNIX_EPOCH)
        }
        fn is_dir(&self) -> bool {
            self.dir
        }
        fn is_symlink(&self) -> bool {
            false
        }
    }

    /// 预置条目（PROPFIND 列目录用）。
    struct TestDirEntry {
        name: &'static str,
        dir: bool,
    }

    impl dav_server::fs::DavDirEntry for TestDirEntry {
        fn name(&self) -> Vec<u8> {
            self.name.as_bytes().to_vec()
        }
        fn metadata<'a>(
            &'a self,
        ) -> dav_server::fs::FsFuture<'a, Box<dyn dav_server::fs::DavMetaData>> {
            Box::pin(async move {
                Ok(Box::new(TestMeta { dir: self.dir }) as Box<dyn dav_server::fs::DavMetaData>)
            })
        }
        fn is_dir<'a>(&'a self) -> dav_server::fs::FsFuture<'a, bool> {
            Box::pin(async move { Ok(self.dir) })
        }
    }

    impl dav_server::fs::DavFileSystem for RecordingFs {
        fn open<'a>(
            &'a self,
            _path: &'a DavPath,
            _options: dav_server::fs::OpenOptions,
        ) -> dav_server::fs::FsFuture<'a, Box<dyn dav_server::fs::DavFile>> {
            Box::pin(async move { Err(dav_server::fs::FsError::NotImplemented) })
        }
        fn read_dir<'a>(
            &'a self,
            path: &'a DavPath,
            _meta: dav_server::fs::ReadDirMeta,
        ) -> dav_server::fs::FsFuture<
            'a,
            dav_server::fs::FsStream<Box<dyn dav_server::fs::DavDirEntry>>,
        > {
            self.note(format!("read_dir {}", path.as_pathbuf().display()));
            let entries: Vec<Box<dyn dav_server::fs::DavDirEntry>> = self
                .entries
                .iter()
                .map(|(name, dir)| {
                    Box::new(TestDirEntry { name, dir: *dir })
                        as Box<dyn dav_server::fs::DavDirEntry>
                })
                .collect();
            let stream: dav_server::fs::FsStream<Box<dyn dav_server::fs::DavDirEntry>> =
                Box::pin(futures::stream::iter(entries.into_iter().map(Ok)));
            Box::pin(async move { Ok(stream) })
        }
        fn metadata<'a>(
            &'a self,
            path: &'a DavPath,
        ) -> dav_server::fs::FsFuture<'a, Box<dyn dav_server::fs::DavMetaData>> {
            self.note(format!("metadata {}", path.as_pathbuf().display()));
            Box::pin(async move { Ok(Box::new(TestMeta { dir: true }) as _) })
        }
        fn symlink_metadata<'a>(
            &'a self,
            path: &'a DavPath,
        ) -> dav_server::fs::FsFuture<'a, Box<dyn dav_server::fs::DavMetaData>> {
            dav_server::fs::DavFileSystem::metadata(self, path)
        }
        fn remove_dir<'a>(&'a self, path: &'a DavPath) -> dav_server::fs::FsFuture<'a, ()> {
            self.note(format!("remove_dir {}", path.as_pathbuf().display()));
            Box::pin(async move { Ok(()) })
        }
        fn remove_file<'a>(&'a self, path: &'a DavPath) -> dav_server::fs::FsFuture<'a, ()> {
            self.note(format!("remove_file {}", path.as_pathbuf().display()));
            Box::pin(async move { Ok(()) })
        }
    }

    /// 带记录文件系统、可指定账号根的服务快照，连同调用记录的句柄。
    fn service_with_recording(
        root: &str,
        entries: &[(&'static str, bool)],
    ) -> (DavService, Arc<std::sync::Mutex<Vec<String>>>) {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut settings = test_settings();
        settings.users[0].root = root.into();
        let mut service = DavService::new(&test_state(), &settings).expect("DavService");
        // 只把该账号的处理器换成记录文件系统（其余逻辑保持生产形态）。
        let handlers = HashMap::from([(
            "u1234567".to_string(),
            DavHandler::builder()
                .filesystem(Box::new(RecordingFs {
                    calls: Arc::clone(&calls),
                    entries: Arc::new(entries.to_vec()),
                }))
                .locksystem(FakeLs::new())
                .strip_prefix(PREFIX)
                .build_handler(),
        )]);
        service.handlers = Arc::new(handlers);
        (service, calls)
    }

    /// 双账号快照：alice（根 `/相册`，id `subid001`）挂记录文件系统，
    /// user（根 `/`）保持生产形态。
    fn service_alice_with_recording() -> (DavService, Arc<std::sync::Mutex<Vec<String>>>) {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let settings = settings_with_two_accounts(false);
        let mut service = DavService::new(&test_state(), &settings).expect("DavService");
        let handlers = HashMap::from([(
            "subid001".to_string(),
            DavHandler::builder()
                .filesystem(Box::new(RecordingFs {
                    calls: Arc::clone(&calls),
                    entries: Arc::default(),
                }))
                .locksystem(FakeLs::new())
                .strip_prefix(PREFIX)
                .build_handler(),
        )]);
        service.handlers = Arc::new(handlers);
        (service, calls)
    }

    /// 根目录保护对每个账号各自生效（各账号根目录各不相同）：alice 的云端
    /// 根目录是 `/相册`，她的「账号根」同样表现为 `/dav`——DELETE `/dav`
    /// （等于清空整个 `/相册`）403，COPY / MOVE 目标指向 `/dav` 也 403；
    /// 整体删除照常只调一次 remove_dir。
    #[tokio::test]
    async fn harden_applies_to_each_account() {
        let (service, calls) = service_alice_with_recording();
        let creds = basic("alice", "sub-secret");
        // 根目录保护：DELETE /dav（= 她的 /相册 根）与 COPY / MOVE 到根都 403。
        for (method, uri, dest) in [
            ("DELETE", "/dav", ""),
            ("DELETE", "/dav/", ""),
            ("MKCOL", "/dav/", ""),
            ("MOVE", "/dav/a.txt", "/dav/"),
            ("COPY", "/dav/a.txt", "http://h:13900/dav/"),
        ] {
            let mut builder = HttpRequest::builder().method(method).uri(uri);
            if !dest.is_empty() {
                builder = builder.header(DESTINATION, dest);
            }
            let req = builder
                .header(header::AUTHORIZATION, creds.clone())
                .body(Body::empty())
                .expect("构造请求");
            let response = service.handle(peer(), req).await;
            assert_eq!(
                status_of(response).await,
                StatusCode::FORBIDDEN,
                "{method} {uri} → {dest}"
            );
        }
        assert!(
            calls.lock().unwrap().is_empty(),
            "被拒的请求不应触达文件系统"
        );
        // 整体删除：Depth 被改写为 0，dav-server 只调一次 remove_dir。
        let response = send(&service, "DELETE", "/dav/a/b/", Some(&creds)).await;
        assert_eq!(status_of(response).await, StatusCode::NO_CONTENT);
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["metadata /a/b".to_string(), "remove_dir /a/b".to_string(),]
        );
    }

    /// 经过完整入口：DELETE 目录只调一次 `remove_dir`（Depth 被改写为 0），
    /// 没有 `read_dir`、没有逐个删子项；文件系统收到的是去掉 `/dav` 前缀的
    /// 路径。
    #[tokio::test]
    async fn delete_on_collection_is_a_single_remove_dir() {
        let (service, calls) = service_with_recording("/", &[]);
        let response = send(
            &service,
            "DELETE",
            "/dav/dir/",
            Some(&basic("user", "secret")),
        )
        .await;
        assert_eq!(status_of(response).await, StatusCode::NO_CONTENT);
        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                "metadata /dir".to_string(), // DELETE 先经 symlink_metadata（委托给 metadata）
                "remove_dir /dir".to_string(), // Depth: 0 → 整个文件夹一次移入回收站
            ]
        );
    }

    /// 对照（说明 `harden` 为什么必须存在）：绕过入口、不经过 `harden` 时，
    /// dav-server 自己去遍历目录——放到真实云盘上就是逐个删除子项。
    /// （直接对处理器发请求，Depth 保持 infinity。）
    #[tokio::test]
    async fn without_harden_dav_server_walks_the_directory() {
        let (service, calls) = service_with_recording("/", &[]);
        let dav = service.handlers.get("u1234567").expect("处理器").clone();
        let mut req = HttpRequest::builder()
            .method("DELETE")
            .uri("/dav/a/b/")
            .header(header::AUTHORIZATION, basic("user", "secret"))
            .body(Body::empty())
            .expect("构造请求");
        req.headers_mut()
            .insert(DEPTH, HeaderValue::from_static("infinity"));
        let response = dav.handle(req).await.into_response();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let calls = calls.lock().unwrap().clone();
        // dav-server 自己递归：先查元数据，然后 read_dir 逐个删子项
        // （`harden` 改写 Depth: 0 后这两步都不会发生，见上一条用例）。
        assert!(
            calls.contains(&"metadata /a/b".to_string()),
            "实际调用：{calls:?}"
        );
        assert!(
            calls.contains(&"read_dir /a/b".to_string()),
            "dav-server 应自己遍历目录：{calls:?}"
        );
    }

    /// 爬出前缀的路径在入口就被拒掉：dav-server 的字节前缀匹配会把
    /// `/dav/../davx/y`（规范化后 `/davx/y`）当成账号根下的 `x/y`，
    /// 绝不能放它进来。4xx，且文件系统一次都没被碰。
    #[tokio::test]
    async fn prefix_escape_paths_never_touch_the_fs() {
        let (service, calls) = service_with_recording("/", &[]);
        for uri in ["/dav/..", "/dav/../x", "/dav/../davx/y", "/dav/%2e%2e"] {
            let response = send(&service, "DELETE", uri, Some(&basic("user", "secret"))).await;
            let status = status_of(response).await;
            assert!(status.is_client_error(), "{uri} 应 4xx，实际 {status}");
            assert!(
                calls.lock().unwrap().is_empty(),
                "{uri} 不应触达文件系统：{:?}",
                calls.lock().unwrap()
            );
        }
    }

    /// PROPFIND 返回的 href 带 `/dav` 前缀，文件系统收到的是不带前缀的路径。
    #[tokio::test]
    async fn propfind_hrefs_carry_prefix_and_fs_paths_do_not() {
        let (service, calls) = service_with_recording("/", &[("文件.txt", false), ("相册", true)]);
        let mut req = request("PROPFIND", "/dav/", Some(&basic("user", "secret")));
        req.headers_mut()
            .insert(DEPTH, HeaderValue::from_static("1"));
        let response = service.handle(peer(), req).await;
        let status = response.status();
        assert_eq!(status, StatusCode::MULTI_STATUS);
        let body = body_of(response).await;
        // href 带 `/dav` 前缀（相对引用按 URL 解析规则可换算为完整地址）。
        assert!(
            body.contains("/dav/%E6%96%87%E4%BB%B6.txt"),
            "href 应带前缀：{body}"
        );
        assert!(
            body.contains("/dav/%E7%9B%B8%E5%86%8C"),
            "href 应带前缀：{body}"
        );
        // 文件系统收到的路径不带前缀。
        let calls = calls.lock().unwrap().clone();
        assert!(
            calls.iter().any(|c| c == "read_dir /"),
            "应列账号根（不带前缀）：{calls:?}"
        );
        assert!(
            calls.iter().all(|c| !c.contains("/dav")),
            "文件系统路径不应带前缀：{calls:?}"
        );
    }

    // ---------- 快照热替换与服务关闭 ----------

    /// 服务关闭（共享状态里没有快照）时，`/dav` 一律 404 且响应体为空。
    #[tokio::test]
    async fn closed_service_answers_404_with_empty_body() {
        let state = test_state();
        assert!(state.webdav.read().unwrap().is_none());
        let response = dav_response(&state, peer(), request("GET", "/dav/x", None)).await;
        let status = response.status();
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body_of(response).await, "", "404 应是空响应体");
    }

    /// 快照热替换：换成账号不同的新快照后，新请求按新表认证
    /// （旧账号 401、新账号通过）；已经拿着旧快照的请求仍能处理完。
    #[tokio::test]
    async fn snapshot_swap_takes_effect_and_old_snapshot_finishes() {
        let state = test_state();
        let old = DavService::new(&state, &test_settings()).expect("DavService");
        // 新快照：换成另一个账号（bob / bob-secret）。
        let new_settings = WebdavSettings {
            enabled: true,
            users: vec![test_user("u7654321", "bob", &sample_hashes().1, false)],
        };
        let new = Arc::new(DavService::new(&state, &new_settings).expect("DavService"));
        *state.webdav.write().unwrap() = Some(Arc::new(old));
        // 有人已经拿到旧快照（模拟进行中的请求）。
        let held = state.webdav.read().unwrap().clone().expect("快照");
        // 换成新快照。
        *state.webdav.write().unwrap() = Some(Arc::clone(&new));
        // 新请求从共享状态取快照：旧账号 401，新账号通过。
        let response = dav_response(
            &state,
            peer(),
            request("PROPFIND", "/dav/x", Some(&basic("user", "secret"))),
        )
        .await;
        assert_eq!(
            status_of(response).await,
            StatusCode::UNAUTHORIZED,
            "旧账号"
        );
        let response = dav_response(
            &state,
            peer(),
            request("PROPFIND", "/dav/x", Some(&basic("bob", "sub-secret"))),
        )
        .await;
        let status = status_of(response).await;
        assert_ne!(status, StatusCode::UNAUTHORIZED, "新账号");
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "新账号");
        // 旧快照仍然自洽：拿着它的请求照常处理完（旧账号在新快照里 401，
        // 在旧快照里不是 401）。
        let response = held
            .handle(
                peer(),
                request("PROPFIND", "/dav/x", Some(&basic("user", "secret"))),
            )
            .await;
        assert_ne!(
            status_of(response).await,
            StatusCode::UNAUTHORIZED,
            "旧快照"
        );
    }

    // ---------- 集成：真实的 origin_guard + api::router（回环 socket） ----------
    //
    // `ConnectInfo<crate::remote::ConnInfo>` 无法在测试里凭空构造（重置标志是
    // 私有字段），所以这几条用例起真实的回环服务：GatedListener + 主路由，
    // 与生产 serve_loop 完全同一条链路，用原始 HTTP 请求打过去。

    /// 起一个真实的回环服务（GatedListener + api::router），返回状态、端口。
    ///
    /// 先绑定再构建 `AppState`：`state.port` 必须是实际端口，`origin_guard`
    /// 的本机判定（Host 校验）与分类都以它为准。
    async fn spawn_server(
        settings: AppSettings,
    ) -> (Arc<AppState>, u16, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("绑定回环端口");
        let port = listener.local_addr().expect("本地地址").port();
        let state = state_with(settings, port);
        let gated = crate::remote::GatedListener::new(listener, Arc::clone(&state.remote));
        let app = crate::api::router(Arc::clone(&state))
            .into_make_service_with_connect_info::<crate::remote::ConnInfo>();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(gated, app).await;
        });
        (state, port, handle)
    }

    /// 发送一段原始 HTTP 请求文本，读回全部响应字节。连接被重置时
    /// `read_to_end` 会出错，那里拿到多少算多少（预期是 0 字节）。
    async fn raw_request(port: u16, request_text: &str) -> Vec<u8> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .expect("连接");
        stream
            .write_all(request_text.as_bytes())
            .await
            .expect("写请求");
        let mut buf = Vec::new();
        // 最多等 10 秒：正常请求以 close 收尾，被重置的连接立即出错。
        let _ = tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut buf)).await;
        buf
    }

    /// 临时目录里按给定设置构建 AppState（集成测试用）。
    fn state_with(settings: AppSettings, port: u16) -> Arc<AppState> {
        let dir = std::env::temp_dir().join(format!("cirrus-dav-it-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("config")).expect("建临时目录");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        AppState::build(port, settings, dir.join("config"), dir.join("cache"), tx)
    }

    /// ① 远程来源（回环对端 + 白名单 Host + 开启远程访问）打 `/dav`：
    /// 只带 WebDAV 账号凭据、不带访问密码 → 不会被主服务的访问密码拦下
    /// （响应没有 `Basic realm="Cirrus"` 那个头）；WebDAV 密码正确时放行，
    /// 错误时 401 的是 WebDAV 自己的 WWW-Authenticate。
    #[tokio::test]
    async fn remote_source_on_dav_uses_webdav_credentials_only() {
        let settings = AppSettings {
            remote: RemoteSettings {
                enabled: true,
                allowed_hosts: vec!["loopback.test".into()],
                password_hash: gate_hash(),
                ..RemoteSettings::default()
            },
            webdav: test_settings(),
            ..AppSettings::default()
        };
        let (state, port, server) = spawn_server(settings).await;
        crate::api::webdav::autostart(Arc::clone(&state));

        // WebDAV 账号凭据正确：放行（不是主服务访问密码的 401）。
        let request = format!(
            "PROPFIND /dav/ HTTP/1.1\r\nHost: loopback.test\r\nAuthorization: Basic {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            BASE64.encode("user:secret")
        );
        let text = String::from_utf8_lossy(&raw_request(port, &request).await).into_owned();
        assert!(
            !text.contains(r#"realm="Cirrus""#),
            "不应要求主服务访问密码：{text}"
        );
        let status_line = text.lines().next().unwrap_or_default().to_string();
        assert!(
            !status_line.contains(" 401 "),
            "WebDAV 凭据正确应放行：{status_line}"
        );

        // 对照：WebDAV 密码错误 → 401，挑战头是 WebDAV 自己的 realm。
        let request = format!(
            "PROPFIND /dav/ HTTP/1.1\r\nHost: loopback.test\r\nAuthorization: Basic {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            BASE64.encode("user:wrong")
        );
        let text = String::from_utf8_lossy(&raw_request(port, &request).await).into_owned();
        assert!(text.contains(" 401 "), "WebDAV 密码错误应 401：{text}");
        assert!(
            text.contains("Cirrus WebDAV"),
            "应是 WebDAV 的 WWW-Authenticate：{text}"
        );

        server.abort();
    }

    /// ② 本机直连打 `/dav`：带一个会让 `verify_origin` 拒绝的 `Origin` 头
    /// （PROPFIND 非幂等 + 异源 Origin）→ 不被 403，而是穿过浏览器规则
    /// 到达 WebDAV 认证（无凭据 → 401 + WebDAV 挑战头）。
    #[tokio::test]
    async fn local_browser_rules_yield_for_dav() {
        let (state, port, server) = spawn_server(AppSettings {
            webdav: test_settings(),
            ..AppSettings::default()
        })
        .await;
        crate::api::webdav::autostart(Arc::clone(&state));

        let request = format!(
            "PROPFIND /dav/ HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let text = String::from_utf8_lossy(&raw_request(port, &request).await).into_owned();
        assert!(!text.contains(" 403 "), "浏览器规则不应拦 /dav：{text}");
        assert!(
            text.contains(" 401 "),
            "应到达 WebDAV 认证（无凭据 401）：{text}"
        );
        assert!(
            text.contains("Cirrus WebDAV"),
            "挑战头应是 WebDAV 的：{text}"
        );

        server.abort();
    }

    /// ③ `Source::Reject` 优先于让路：远程访问未开启 + 回环对端 + 非本机
    /// Host → 连接被判重置，一个响应字节都发不出来（哪怕 `/dav` 让路）。
    #[tokio::test]
    async fn reject_precedes_dav_yield() {
        let (state, port, server) = spawn_server(AppSettings::default()).await; // 远程访问未开启
        crate::api::webdav::autostart(Arc::clone(&state)); // 服务开着也无济于事

        let request = "GET /dav/ HTTP/1.1\r\nHost: evil.test\r\n\r\n";
        let bytes = raw_request(port, request).await;
        assert!(
            bytes.is_empty() || !bytes.starts_with(b"HTTP/"),
            "被重置的连接不应回任何 HTTP 字节：{}",
            String::from_utf8_lossy(&bytes)
        );

        server.abort();
    }

    /// ④ 路由注册：服务开着时 OPTIONS `/dav`、`/dav/`、`/dav/a/b` 经完整
    /// 路由（origin_guard → 路由 → webdav::serve）都拿到 200 + DAV 头，
    /// 不会落进 SPA 的 index.html；服务关着时同样的请求一律 404 空体。
    #[tokio::test]
    async fn options_reach_dav_through_the_router() {
        // 服务开着。
        let (state, port, server) = spawn_server(AppSettings {
            webdav: test_settings(),
            ..AppSettings::default()
        })
        .await;
        crate::api::webdav::autostart(Arc::clone(&state));
        for target in ["/dav", "/dav/", "/dav/a/b"] {
            let request = format!(
                "OPTIONS {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            let text = String::from_utf8_lossy(&raw_request(port, &request).await).into_owned();
            assert!(text.contains(" 200 "), "OPTIONS {target} 应 200：{text}");
            // 响应头名按小写展示（`dav: 1,2,3,…`），与 `ms-author-via: DAV` 区分开。
            assert!(
                text.to_lowercase().contains("dav: 1,2,3"),
                "OPTIONS {target} 应带 DAV 兼容级别头：{text}"
            );
        }
        server.abort();

        // 服务关着：同样的 OPTIONS 一律 404，且不是 SPA 页面。
        let (_state, port, server) = spawn_server(AppSettings::default()).await;
        for target in ["/dav", "/dav/"] {
            let request = format!(
                "OPTIONS {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            let bytes = raw_request(port, &request).await;
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.contains(" 404 "), "OPTIONS {target} 应 404：{text}");
            assert!(
                !text.contains("<!doctype html>") && !text.contains("<html"),
                "{target} 不应回 HTML：{text}"
            );
        }
        server.abort();
    }
}
