//! WebDAV 服务：独立端口 + Basic 认证，把云盘以 WebDAV 暴露出去。
//!
//! 与主 Web 服务完全分离：这个监听上只有 WebDAV 处理器，没有静态资源、没有 REST API，
//! 也不经过 `guard.rs`（对端不是浏览器）。主服务始终只监听 `127.0.0.1`，不受这里影响。
//!
//! - [`fs`]：云盘 → WebDAV 文件系统的适配；
//! - [`auth`]：Basic 认证、密码校验缓存与失败限速；
//! - 本文件：监听的启动 / 停止。

pub mod auth;
pub mod fs;

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use dav_server::davpath::DavPath;
use dav_server::fakels::FakeLs;
use dav_server::{DavHandler, DavMethodSet};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::config::WebdavSettings;
use crate::state::AppState;

/// WebDAV 读取缓冲大小：dav-server 默认 16 KiB，对云盘下载太小。
const READ_BUF_SIZE: usize = 256 * 1024;
/// 停止监听时等待进行中请求收尾的最长时间，超过即强制中断。
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
/// WebDAV 扩展头（`http` crate 的标准头常量里没有）。
const DEPTH: HeaderName = HeaderName::from_static("depth");
const DESTINATION: HeaderName = HeaderName::from_static("destination");

/// 运行中的 WebDAV 监听。
pub struct Instance {
    /// 取消即停止监听。
    pub token: CancellationToken,
    /// 实际绑定的地址（`public` 时为 `0.0.0.0:端口`）。
    pub addr: SocketAddr,
    pub port: u16,
    pub public: bool,
    /// 监听任务句柄：`stop` 时等待收尾，超时强制中断。只能由 [`start`] 创建。
    task: Option<JoinHandle<()>>,
}

/// 启动 WebDAV 监听。绑定失败（端口被占用等）立即返回 `Err`，不会留下后台任务。
pub async fn start(state: Arc<AppState>, settings: &WebdavSettings) -> Result<Instance, String> {
    // 没有账号就拒绝启动：Basic 认证是这个端口唯一的防线（public 时直接暴露公网）。
    let auth = Arc::new(auth::AuthState::new(settings)?);

    let host = if settings.public {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    // 端口被占用时直接失败，不顺延：WebDAV 客户端需要固定端口。
    let listener = TcpListener::bind((host, settings.port))
        .await
        .map_err(|e| format!("WebDAV 监听 {}:{} 失败：{e}", host, settings.port))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("WebDAV 读取监听地址失败：{e}"))?;

    let handlers = handlers_for(&state, settings);
    let app = build_router(auth, handlers);
    let token = CancellationToken::new();
    let shutdown = token.clone();
    let task = tokio::spawn(async move {
        if let Err(e) = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown.cancelled_owned())
        .await
        {
            tracing::warn!("WebDAV HTTP 服务异常退出：{e}");
        }
    });
    tracing::info!("WebDAV 服务已启动，监听 {addr}");
    Ok(Instance {
        token,
        addr,
        port: addr.port(),
        public: settings.public,
        task: Some(task),
    })
}

/// 停止监听：通知退出后最多等待 10 秒让进行中的请求收尾，超时强制断开。
pub async fn stop(instance: Instance) {
    let Instance {
        token, addr, task, ..
    } = instance;
    tracing::info!("正在停止 WebDAV 服务（{addr}）");
    token.cancel();
    let Some(task) = task else {
        return;
    };
    tokio::pin!(task);
    match tokio::time::timeout(STOP_TIMEOUT, &mut task).await {
        Ok(Ok(())) => tracing::info!("WebDAV 服务已停止（{addr}）"),
        Ok(Err(e)) => tracing::warn!("WebDAV 监听任务异常结束：{e}"),
        Err(_) => {
            task.abort();
            tracing::warn!("WebDAV 服务收尾超时，已强制中断监听任务（{addr}）");
        }
    }
}

/// 可用的访问地址：本机回环地址恒有一个；`public` 时再列出各网卡的局域网 IPv4 地址。
pub fn urls(instance: &Instance) -> Vec<String> {
    let port = instance.port;
    let mut urls = vec![format!("http://127.0.0.1:{port}/")];
    if instance.public {
        urls.extend(
            lan_ipv4s()
                .into_iter()
                .map(|ip| format!("http://{ip}:{port}/")),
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

/// 每个可登录账号一个 dav 处理器：文件系统带着各自的根目录前缀，
/// 只读账号在协议层就没有写方法。认证层解析出用户 id 后按它分发。
#[derive(Clone)]
struct UserHandlers {
    /// 用户 id → 该账号的处理器。
    map: Arc<HashMap<String, DavHandler>>,
    /// 兜底处理器：与任何账号无关，**只**给 OPTIONS 用——认证层对所有
    /// OPTIONS 一律免凭据，WebDAV 客户端的能力探测（无论带没带凭据）都
    /// 落在这里。它挂着 [`PlaceholderFs`]，应答与路径是否存在无关，也拿不
    /// 出任何内容。其余请求拿不到可识别的 id 一律 401，绝不回退到这里
    /// （失败时的默认给最小权限）。
    fallback: DavHandler,
}

/// 为一个账号构建 dav 处理器：`root` 是它的可见根目录（`/` = 整个云盘），
/// `read_only` 为真时只挂浏览与下载所需的方法集。
fn handler_for(state: &Arc<AppState>, root: &str, read_only: bool) -> DavHandler {
    let mut builder = DavHandler::builder()
        .filesystem(fs::filesystem(Arc::clone(state), root))
        .locksystem(FakeLs::new()) // Windows 映射网络盘需要 LOCK / UNLOCK 有处安放
        .autoindex(false)
        .read_buf_size(READ_BUF_SIZE);
    if read_only {
        builder = builder.methods(method_set(true));
    }
    builder.build_handler()
}

/// 按设置为每个可登录账号各建一个处理器：根目录 / 只读各看各的；
/// 兜底处理器与任何账号无关（占位文件系统，只服务 OPTIONS）。
fn handlers_for(state: &Arc<AppState>, settings: &WebdavSettings) -> UserHandlers {
    let map = settings
        .users
        .iter()
        .map(|user| {
            (
                user.id.clone(),
                handler_for(state, &user.root, user.read_only),
            )
        })
        .collect();
    UserHandlers {
        map: Arc::new(map),
        fallback: capability_handler(),
    }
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

/// WebDAV 专用路由：`fallback` 里按认证解析出的用户 id 选 dav 处理器，
/// 外面两层中间件——认证，然后是 [`harden`]（根目录保护 + 目录整体删除）。
///
/// `harden` 在分发层之上，对每个用户的根目录（DavPath `/`）同样生效：
/// `DELETE /`、`COPY /x /` 这类请求到不了任何处理器就被拦下。
///
/// 刻意不挂任何别的：没有静态资源、没有 `/api`，也不经过 `guard.rs`
/// （对端不是浏览器，Host 校验会把所有 WebDAV 请求拦掉）。
fn build_router(auth: Arc<auth::AuthState>, handlers: UserHandlers) -> Router {
    Router::new()
        .fallback(any(move |req: Request| {
            let handlers = handlers.clone();
            async move {
                // 认证层解析出的用户 id → 该账号的处理器。查不到时给最小权限：
                // 只有 OPTIONS（一律免凭据）落到与任何账号无关的兜底处理器上，
                // 其余一律 401。
                let id = req
                    .extensions()
                    .get::<auth::AuthedUser>()
                    .map(|u| u.id.as_str());
                let dav = match id.and_then(|id| handlers.map.get(id)) {
                    Some(dav) => dav,
                    None if req.method() == Method::OPTIONS => &handlers.fallback,
                    None => return StatusCode::UNAUTHORIZED.into_response(),
                };
                dav.clone().handle(req).await.into_response()
            }
        }))
        .layer(middleware::from_fn(harden))
        .layer(axum::middleware::from_fn_with_state(
            auth,
            auth::require_auth,
        ))
}

/// 破坏性请求的根目录保护，以及「目录整体删除」。
///
/// dav-server 对 `DELETE <目录>` 的默认做法是自己递归：`read_dir` 之后把每个子项逐个
/// 交给文件系统删，遇到错误只是跳过继续。放到云盘上有两个后果：`DELETE /` 等于清空
/// 整个云盘（它对根目录没有任何保护，文件系统层只能拒绝删根目录本身，拦不住它去删
/// 子项）；删一个普通文件夹时，里面的文件是一个个进回收站的，还原时不是一个整体。
/// 所以在请求到达它之前：
///
/// - 目标是根目录、或 COPY / MOVE 的目标是根目录时，只放行 GET / HEAD / OPTIONS / PROPFIND；
/// - 所有 DELETE 一律改写成 `Depth: 0`：dav-server 见到它就只调一次 `fs.remove_dir`，
///   它那段递归遍历的代码永远走不到，整个文件夹由一次云端调用移入回收站。
async fn harden(mut req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let at_root = is_root(req.uri().path())
        || (matches!(method.as_str(), "COPY" | "MOVE") && destination_is_root(req.headers()));
    if at_root && !(method.is_safe() || method.as_str() == "PROPFIND") {
        tracing::warn!("WebDAV 拒绝针对根目录的 {method} 请求");
        return StatusCode::FORBIDDEN.into_response();
    }
    if method == Method::DELETE {
        req.headers_mut()
            .insert(DEPTH, HeaderValue::from_static("0"));
    }
    next.run(req).await
}

/// 路径是否指向根目录。用 dav-server 自己的解析器：解码、合并 `.` / `..` 的规则与它
/// 完全一致（`/a/..`、`//` 都是根目录）。
fn is_root(path: &str) -> bool {
    match DavPath::new(path) {
        Ok(p) => p.as_bytes() == b"/",
        // 解析失败的 dav-server 会报 400。这里多防一手：`..` 爬回根目录的写法
        // （如 `/%2e%2e`）也算根目录，宁可 403 不放行。
        Err(_) => climbs_to_root(path),
    }
}

/// 按「解码后逐段计数」判断路径是否爬回了根目录。
fn climbs_to_root(path: &str) -> bool {
    let mut depth: i64 = 0;
    for segment in path.split('/') {
        match percent_encoding::percent_decode_str(segment)
            .decode_utf8_lossy()
            .as_ref()
        {
            "" | "." => {}
            ".." => depth = (depth - 1).max(0),
            _ => depth += 1,
        }
    }
    depth == 0
}

/// `Destination` 头（绝对 URI 或绝对路径）是否指向根目录。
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
    is_root(&path)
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
    use std::sync::Arc;

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{HeaderValue, Request as HttpRequest, StatusCode, header};
    use axum::response::Response;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use dav_server::DavMethod;
    use tower::ServiceExt;

    use super::*;
    use crate::config::WebdavUser;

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
            port: 13980,
            users: vec![test_user("u1234567", "user", &sample_hashes().0, false)],
            ..WebdavSettings::default()
        }
    }

    fn test_auth() -> Arc<auth::AuthState> {
        Arc::new(auth::AuthState::new(&test_settings()).expect("AuthState"))
    }

    /// 两个账号（`user` 全盘可写 + `alice` 根 `/相册`，id `subid001`）的测试设置。
    fn settings_with_two_accounts(alice_read_only: bool) -> WebdavSettings {
        WebdavSettings {
            users: vec![
                test_user("u1234567", "user", &sample_hashes().0, false),
                test_user("subid001", "alice", &sample_hashes().1, alice_read_only),
            ],
            ..test_settings()
        }
    }

    /// 单账号的处理器表：老用例与单用户场景用。
    fn bare_handlers(id: &str, dav: DavHandler) -> UserHandlers {
        UserHandlers {
            map: Arc::new(HashMap::from([(id.to_string(), dav)])),
            fallback: capability_handler(),
        }
    }

    /// 与生产 [`build_router`] 同一条中间件链，但 dav 处理器不带文件系统
    /// （缺省时 dav-server 用 VoidFs 兜底，PROPFIND 返回错误状态但不 panic）。
    fn test_router(auth: Arc<auth::AuthState>) -> Router {
        let dav = DavHandler::builder()
            .locksystem(FakeLs::new())
            .build_handler();
        build_router(auth, bare_handlers("u1234567", dav))
    }

    /// 按设置的账号建路由：指定 id 的账号挂传入的处理器，
    /// 其余账号挂不带文件系统的占位处理器。
    fn router_with_accounts(
        settings: &WebdavSettings,
        special_id: &str,
        special: DavHandler,
    ) -> Router {
        let auth = Arc::new(auth::AuthState::new(settings).expect("AuthState"));
        let map = settings
            .users
            .iter()
            .map(|user| {
                let dav = if user.id == special_id {
                    special.clone()
                } else {
                    DavHandler::builder()
                        .locksystem(FakeLs::new())
                        .build_handler()
                };
                (user.id.clone(), dav)
            })
            .collect();
        build_router(
            auth,
            UserHandlers {
                map: Arc::new(map),
                fallback: capability_handler(),
            },
        )
    }

    /// 构造一个带 `ConnectInfo`（对端 127.0.0.1:50000）的请求，模拟
    /// `into_make_service_with_connect_info` 注入的对端地址。
    fn request(method: &'static str, authorization: Option<&str>) -> HttpRequest<Body> {
        let mut builder = HttpRequest::builder().method(method).uri("/");
        if let Some(value) = authorization {
            builder = builder.header(header::AUTHORIZATION, value);
        }
        let mut request = builder.body(Body::empty()).expect("构造请求");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50_000))));
        request
    }

    async fn send(
        auth: Arc<auth::AuthState>,
        method: &'static str,
        authorization: Option<&str>,
    ) -> Response {
        test_router(auth)
            .oneshot(request(method, authorization))
            .await
            .expect("oneshot")
    }

    /// OPTIONS 是 WebDAV 客户端探测能力的预检，无凭据也放行。
    #[tokio::test]
    async fn allows_options_without_credentials() {
        let response = send(test_auth(), "OPTIONS", None).await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// PROPFIND 无凭据 → 401 + WWW-Authenticate。
    #[tokio::test]
    async fn rejects_propfind_without_credentials() {
        let response = send(test_auth(), "PROPFIND", None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers().get(header::WWW_AUTHENTICATE),
            Some(&HeaderValue::from_static(auth::WWW_AUTHENTICATE))
        );
    }

    /// 错密码 → 401。
    #[tokio::test]
    async fn rejects_wrong_password() {
        let response = send(test_auth(), "PROPFIND", Some(&basic("user", "wrong"))).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    /// 同一 IP 连错 10 次后 → 429（错用户名走快路径，避免重复跑 argon2）。
    #[tokio::test]
    async fn blocks_ip_after_ten_failures() {
        let auth = test_auth();
        let router = test_router(Arc::clone(&auth));
        for _ in 0..auth::FAILURE_LIMIT {
            let response = router
                .clone()
                .oneshot(request("PROPFIND", Some(&basic("who", "secret"))))
                .await
                .expect("oneshot");
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        // 第 11 次：即使带正确凭据也被 429 挡下。
        let response = router
            .oneshot(request("PROPFIND", Some(&basic("user", "secret"))))
            .await
            .expect("oneshot");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    /// 密码正确 → 通过认证；之后进入 dav 处理器（VoidFs 兜底），
    /// 状态码与认证无关（不是 401 / 429 即可）。
    #[tokio::test]
    async fn accepts_correct_password() {
        let response = send(test_auth(), "PROPFIND", Some(&basic("user", "secret"))).await;
        let status = response.status();
        assert_ne!(status, StatusCode::UNAUTHORIZED);
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS);
    }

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

    /// urls：回环地址恒有且排第一；非 public 时只有这一个。
    #[test]
    fn urls_loopback_first() {
        let instance = Instance {
            token: CancellationToken::new(),
            addr: SocketAddr::from(([127, 0, 0, 1], 13980)),
            port: 13980,
            public: false,
            task: None,
        };
        assert_eq!(urls(&instance), vec!["http://127.0.0.1:13980/"]);
    }

    /// public 时回环地址仍在首位，其余（若有）都指向同一端口。
    #[test]
    fn urls_public_keeps_loopback_first() {
        let instance = Instance {
            token: CancellationToken::new(),
            addr: SocketAddr::from(([0, 0, 0, 0], 13980)),
            port: 13980,
            public: true,
            task: None,
        };
        let urls = urls(&instance);
        assert_eq!(urls[0], "http://127.0.0.1:13980/");
        for url in &urls[1..] {
            assert!(url.ends_with(":13980/"), "意外的地址：{url}");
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

    // ---------- 目录整体删除：dav-server 实际调了文件系统的什么 ----------
    // 用一个只记录调用的假文件系统接在 dav-server 上。服务端日志在这个环境里有缓冲、
    // 不能拿来断言，所以这条性质在这里锁定。

    /// 记录调用的最小文件系统：所有路径都当成目录。
    #[derive(Clone, Default)]
    struct RecordingFs {
        calls: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl RecordingFs {
        fn note(&self, call: String) {
            self.calls.lock().unwrap().push(call);
        }
    }

    #[derive(Debug, Clone)]
    struct DirMeta;

    impl dav_server::fs::DavMetaData for DirMeta {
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
            Box::pin(async move {
                let empty: dav_server::fs::FsStream<Box<dyn dav_server::fs::DavDirEntry>> =
                    Box::pin(futures::stream::empty());
                Ok(empty)
            })
        }
        fn metadata<'a>(
            &'a self,
            _path: &'a DavPath,
        ) -> dav_server::fs::FsFuture<'a, Box<dyn dav_server::fs::DavMetaData>> {
            Box::pin(async move { Ok(Box::new(DirMeta) as Box<dyn dav_server::fs::DavMetaData>) })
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

    fn delete_request(uri: &'static str) -> HttpRequest<Body> {
        let mut request = HttpRequest::builder()
            .method("DELETE")
            .uri(uri)
            .header(header::AUTHORIZATION, basic("user", "secret"))
            .body(Body::empty())
            .expect("构造请求");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50_000))));
        request
    }

    /// 经过 `harden`：DELETE 目录只调一次 `remove_dir`，没有 `read_dir`、没有逐个删子项。
    #[tokio::test]
    async fn delete_on_collection_is_a_single_remove_dir() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dav = DavHandler::builder()
            .filesystem(Box::new(RecordingFs {
                calls: Arc::clone(&calls),
            }))
            .locksystem(FakeLs::new())
            .build_handler();
        let response = build_router(test_auth(), bare_handlers("u1234567", dav))
            .oneshot(delete_request("/a/b/"))
            .await
            .expect("oneshot");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(*calls.lock().unwrap(), vec!["remove_dir /a/b".to_string()]);
    }

    /// 对照（说明 `harden` 为什么必须存在）：同一个请求不经过 `harden` 时，
    /// dav-server 自己去遍历目录——放到真实云盘上就是逐个删除子项。
    #[tokio::test]
    async fn without_harden_dav_server_walks_the_directory() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dav = DavHandler::builder()
            .filesystem(Box::new(RecordingFs {
                calls: Arc::clone(&calls),
            }))
            .locksystem(FakeLs::new())
            .build_handler();
        let bare = Router::new().fallback(any(move |req: Request| {
            let dav = dav.clone();
            async move { dav.handle(req).await }
        }));
        bare.oneshot(delete_request("/a/b/"))
            .await
            .expect("oneshot");
        let calls = calls.lock().unwrap().clone();
        assert_eq!(
            calls.first().map(String::as_str),
            Some("read_dir /a/b"),
            "实际调用：{calls:?}"
        );
    }

    // ---------- 根目录保护 + 目录整体删除（harden）----------
    // 这些断言只在这里做：对真实云盘发「预期被拒绝」的破坏性请求不是验收手段。

    /// 只挂 `harden` 的探针路由：到达处理器的请求回显路径和它看到的 Depth 头。
    fn probe_router() -> Router {
        Router::new()
            .fallback(|uri: axum::http::Uri, headers: HeaderMap| async move {
                let depth = headers
                    .get(DEPTH)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-");
                format!("{}|{depth}", uri.path())
            })
            .layer(middleware::from_fn(harden))
    }

    async fn probe(
        method: &'static str,
        uri: &'static str,
        headers: &[(&'static str, String)],
    ) -> String {
        let mut builder = HttpRequest::builder().method(method).uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, value);
        }
        let response = probe_router()
            .oneshot(builder.body(Body::empty()).expect("构造请求"))
            .await
            .expect("oneshot");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("读取响应体");
        format!("{status}|{}", String::from_utf8_lossy(&bytes))
    }

    /// 根目录上的破坏性请求一律 403，到不了处理器。
    #[tokio::test]
    async fn rejects_destructive_requests_targeting_root() {
        for (method, uri) in [
            ("DELETE", "/"),
            ("DELETE", "//"),
            ("DELETE", "/a/.."),
            ("DELETE", "/%2e%2e"),
            ("DELETE", "/./"),
            ("PUT", "/"),
            ("MKCOL", "/"),
            ("MOVE", "/"),
            ("COPY", "/"),
            ("POST", "/"),
            ("PROPPATCH", "/"),
            ("PATCH", "/"),
        ] {
            assert_eq!(
                probe(method, uri, &[]).await,
                "403 Forbidden|",
                "{method} {uri}"
            );
        }
    }

    /// COPY / MOVE 的 Destination 指向根目录 → 403。
    #[tokio::test]
    async fn rejects_copy_move_onto_root() {
        for method in ["COPY", "MOVE"] {
            for dest in [
                "/",
                "http://127.0.0.1:13980/",
                "http://127.0.0.1:13980",
                "http://h/a/..",
            ] {
                let out = probe(method, "/a.txt", &[("Destination", dest.to_string())]).await;
                assert_eq!(out, "403 Forbidden|", "{method} → {dest}");
            }
        }
        // 目标不是根目录的照常放行。
        let out = probe(
            "MOVE",
            "/a.txt",
            &[("Destination", "http://h/b.txt".to_string())],
        )
        .await;
        assert_eq!(out, "200 OK|/a.txt|-");
    }

    /// 根目录上的只读请求照常放行。
    #[tokio::test]
    async fn allows_read_requests_on_root() {
        for method in ["GET", "OPTIONS", "PROPFIND"] {
            assert_eq!(probe(method, "/", &[]).await, "200 OK|/|-", "{method} /");
        }
        // HEAD 没有响应体，只看状态码。
        assert_eq!(probe("HEAD", "/", &[]).await, "200 OK|");
    }

    /// DELETE 一律改写成 `Depth: 0`（客户端自己带了 infinity 也覆盖）。
    #[tokio::test]
    async fn forces_depth_zero_on_delete() {
        assert_eq!(probe("DELETE", "/a/b/", &[]).await, "200 OK|/a/b/|0");
        assert_eq!(
            probe("DELETE", "/a.txt", &[("Depth", "infinity".to_string())]).await,
            "200 OK|/a.txt|0"
        );
    }

    /// 非 DELETE 请求的 Depth 头原样保留（PROPFIND 依赖它）。
    #[tokio::test]
    async fn keeps_depth_for_other_methods() {
        assert_eq!(
            probe("PROPFIND", "/", &[("Depth", "1".to_string())]).await,
            "200 OK|/|1"
        );
    }

    /// 走完整中间件链：已认证的 `DELETE /` 也是 403，根本到不了 dav 处理器。
    #[tokio::test]
    async fn authenticated_delete_on_root_is_forbidden() {
        let response = send(test_auth(), "DELETE", Some(&basic("user", "secret"))).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    // ---------- 账号分发与根目录保护 ----------

    /// 只读账号：PUT 在协议层就没有（405，处理器根本没建写方法），
    /// 浏览类请求照常进入处理器。
    #[tokio::test]
    async fn read_only_account_has_no_write_methods() {
        let settings = settings_with_two_accounts(true);
        let alice = DavHandler::builder()
            .locksystem(FakeLs::new())
            .methods(method_set(true))
            .build_handler();
        let router = router_with_accounts(&settings, "subid001", alice);
        let alice_basic = basic("alice", "sub-secret");
        // 只读账号的 PUT → 405（不是认证问题）。
        let mut request = HttpRequest::builder()
            .method("PUT")
            .uri("/x.txt")
            .header(header::AUTHORIZATION, alice_basic.clone())
            .body(Body::from("hi"))
            .expect("构造请求");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50_000))));
        let response = router.clone().oneshot(request).await.expect("oneshot");
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        // 同一请求走可写账号 → 到得了处理器（VoidFs 兜底，不是 405）。
        let mut request = HttpRequest::builder()
            .method("PUT")
            .uri("/x.txt")
            .header(header::AUTHORIZATION, basic("user", "secret"))
            .body(Body::from("hi"))
            .expect("构造请求");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50_000))));
        let response = router.oneshot(request).await.expect("oneshot");
        assert_ne!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    /// 各账号认证通过后都被分发到自己的处理器。
    #[tokio::test]
    async fn dispatches_each_account_to_its_own_handler() {
        let settings = settings_with_two_accounts(false);
        let alice = DavHandler::builder()
            .locksystem(FakeLs::new())
            .build_handler();
        let router = router_with_accounts(&settings, "subid001", alice);
        for (name, password) in [("alice", "sub-secret"), ("user", "secret")] {
            let response =
                send_with_router(&router, "PROPFIND", Some(&basic(name, password)), "/").await;
            assert_ne!(response.status(), StatusCode::UNAUTHORIZED, "{name}");
            assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS, "{name}");
        }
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
                .uri("/")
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

    /// OPTIONS 的能力探测应答（走完整路由，带不带凭据都一样——认证层对
    /// OPTIONS 一律免凭据，全部落到兜底处理器）：任何路径都 200，`DAV` 头
    /// 报 1 / 2 / 3，`Allow` 与路径是否存在无关——三个非根路径完全相同且含
    /// MOVE / DELETE，根路径不含（dav-server 不在根上列这两个）；都不是旧版
    /// VoidFs 的「OPTIONS,MKCOL,PUT」，也不随云盘内容变化。
    #[tokio::test]
    async fn options_capability_matches_legacy_root_answer() {
        let router = test_router(test_auth());
        // 读出 OPTIONS 应答的状态与 DAV / Allow 头。
        async fn options_via(
            router: &Router,
            authorization: Option<&str>,
            uri: &'static str,
        ) -> (StatusCode, String, String) {
            let response = send_with_router(router, "OPTIONS", authorization, uri).await;
            let status = response.status();
            let header = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .unwrap_or_else(|| panic!("OPTIONS 应带 {name} 头"))
                    .to_str()
                    .expect("头是文本")
                    .to_string()
            };
            (status, header("dav"), header("allow"))
        }

        let user_credentials = basic("user", "secret");
        let mut non_root_allows = Vec::new();
        for (uri, authorization) in [
            ("/", None),
            ("/a/b", None),
            ("/missing/x", None),
            ("/a/b", Some(user_credentials.as_str())),
        ] {
            let (status, dav, allow) = options_via(&router, authorization, uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            // DAV 兼容级别 1 / 2 / 3。
            let classes = dav.split(',').collect::<Vec<_>>();
            for level in ["1", "2", "3"] {
                assert!(classes.contains(&level), "DAV 头应含 {level}：{dav}");
            }
            if uri == "/" {
                // 根路径：dav-server 不在根上列 MOVE / DELETE。
                for method in ["PROPFIND", "COPY", "LOCK", "UNLOCK"] {
                    assert!(
                        allow.contains(method),
                        "根路径 Allow 应含 {method}：{allow}"
                    );
                }
                for method in ["MOVE", "DELETE", "PUT", "MKCOL"] {
                    assert!(
                        !allow.contains(method),
                        "根路径 Allow 不应含 {method}：{allow}"
                    );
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
            assert!(
                first.contains(method),
                "非根路径 Allow 应含 {method}：{first}"
            );
        }
        for method in ["PUT", "MKCOL"] {
            assert!(
                !first.contains(method),
                "非根路径 Allow 不应含 {method}：{first}"
            );
        }
    }

    /// 失败时的默认给最小权限：处理器表里查不到认证出的用户 id 时，非 OPTIONS
    /// 请求一律 401，绝不落到兜底处理器上；无凭据的 OPTIONS 仍交给兜底
    /// 处理器（客户端用它探测能力）。
    ///
    /// 为了把「绝不落到兜底处理器」做成可观察的断言，这里给兜底处理器挂上
    /// 会记录调用的文件系统：请求若真的落到它头上，调用记录不会是空的。
    /// 生产代码里的兜底处理器由 [`capability_handler`] 构建（占位文件系统，
    /// 与账号无关）；这条用例证明的是分发规则本身。
    #[tokio::test]
    async fn unknown_user_never_reaches_the_fallback_handler() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let fallback = DavHandler::builder()
            .filesystem(Box::new(RecordingFs {
                calls: Arc::clone(&calls),
            }))
            .locksystem(FakeLs::new())
            .build_handler();
        let router = build_router(
            test_auth(),
            UserHandlers {
                // 空表：连唯一账号的 id 都查不到。
                map: Arc::new(HashMap::new()),
                fallback,
            },
        );
        // 账号凭据通过认证，但分发不到处理器 → 401，兜底处理器一次都没被碰。
        let response =
            send_with_router(&router, "DELETE", Some(&basic("user", "secret")), "/a/b").await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(calls.lock().unwrap().is_empty());
        // 无凭据的 OPTIONS → 不是 401。
        let response = send_with_router(&router, "OPTIONS", None, "/").await;
        assert_ne!(response.status(), StatusCode::UNAUTHORIZED);
    }

    /// `harden` 在分发层之上：任何账号的根目录保护与「整体删除」照常生效——
    /// `DELETE /`（= 它的根文件夹 `/相册`）403，`DELETE /a/b/` 只调一次 `remove_dir`。
    #[tokio::test]
    async fn harden_applies_to_all_accounts() {
        let settings = settings_with_two_accounts(false);
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let alice = DavHandler::builder()
            .filesystem(Box::new(RecordingFs {
                calls: Arc::clone(&calls),
            }))
            .locksystem(FakeLs::new())
            .build_handler();
        let router = router_with_accounts(&settings, "subid001", alice);
        let creds = basic("alice", "sub-secret");
        // 根目录保护：DELETE / 与 COPY 到根目录都 403。
        for (method, uri, headers) in [
            ("DELETE", "/", &[] as &[(&'static str, String)]),
            ("MKCOL", "/", &[]),
            (
                "MOVE",
                "/a.txt",
                &[("Destination", "http://h/".to_string())],
            ),
        ] {
            let mut builder = HttpRequest::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, creds.clone());
            for (name, value) in headers {
                builder = builder.header(*name, value);
            }
            let mut request = builder.body(Body::empty()).expect("构造请求");
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50_000))));
            let response = router.clone().oneshot(request).await.expect("oneshot");
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
        }
        // 目录整体删除：Depth 被改写为 0，dav-server 只调一次 remove_dir。
        let mut request = HttpRequest::builder()
            .method("DELETE")
            .uri("/a/b/")
            .header(header::AUTHORIZATION, creds)
            .body(Body::empty())
            .expect("构造请求");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50_000))));
        let response = router.oneshot(request).await.expect("oneshot");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(*calls.lock().unwrap(), vec!["remove_dir /a/b".to_string()]);
    }

    /// 与 [`send`] 相同，但用指定的路由（分发测试用）。
    async fn send_with_router(
        router: &Router,
        method: &'static str,
        authorization: Option<&str>,
        uri: &'static str,
    ) -> Response {
        let mut builder = HttpRequest::builder().method(method).uri(uri);
        if let Some(value) = authorization {
            builder = builder.header(header::AUTHORIZATION, value);
        }
        let mut request = builder.body(Body::empty()).expect("构造请求");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50_000))));
        router.clone().oneshot(request).await.expect("oneshot")
    }
}
