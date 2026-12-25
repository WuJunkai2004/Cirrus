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
use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use dav_server::davpath::DavPath;
use dav_server::fakels::FakeLs;
use dav_server::{DavHandler, DavMethodSet};

use crate::core::config::Account;
use crate::core::state::AppState;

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
    /// 由账号表构建一份服务快照：每个带 WebDAV 权限的账号各建一个处理器
    /// （只有读权限的挂只读方法集）。
    /// 没有能登的账号、密码哈希不合法、用户名或 id 冲突时返回 `Err(原因)`
    /// （校验在 [`auth::AuthState::new`] 里，文案沿用）。纯同步函数。
    pub fn new(state: &Arc<AppState>, accounts: &[Account]) -> Result<Self, String> {
        let auth = auth::AuthState::new(accounts)?;
        let handlers = accounts
            .iter()
            .filter(|account| account.dav_readable() || account.dav_writable())
            .map(|account| {
                (
                    account.id.clone(),
                    handler_for(
                        state,
                        &account.root,
                        !account.dav_writable(),
                        &account.permissions,
                    ),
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
    ConnectInfo(conn): ConnectInfo<crate::security::remote::ConnInfo>,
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

/// 为一个账号构建 dav 处理器：`root` 是它的可见根目录（`/` = 整个云盘），
/// `read_only` 为真时只挂浏览与下载所需的方法集，`perms` 决定覆盖改 / 删除的
/// 细分级别（见 [`fs::filesystem`]）。请求路径与 `Destination` 都按 [`PREFIX`]
/// 解析（文件系统收到的是去掉前缀后的路径）。
fn handler_for(
    state: &Arc<AppState>,
    root: &str,
    read_only: bool,
    perms: &[crate::core::config::Permission],
) -> DavHandler {
    let mut builder = DavHandler::builder()
        .filesystem(fs::filesystem(Arc::clone(state), root, perms))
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
#[path = "../../test/webdav/mod.rs"]
mod tests;
