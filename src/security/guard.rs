//! 请求来源校验中间件：防 DNS 重绑定与跨站请求伪造（CSRF），以及远程访问分类。
//!
//! 服务默认只监听 `127.0.0.1`，但浏览器不会阻止任意网页向
//! `http://127.0.0.1:{port}` 发起请求：恶意域名可把自己解析到
//! 127.0.0.1（DNS 重绑定）后以同源身份读取接口响应；任何网页也都能
//! 伪造针对本机接口的跨站写操作。三层防线：
//! 1. `Host` 必须是回环地址 + 实际端口（防 DNS 重绑定）；
//! 2. GET/HEAD/OPTIONS 以外的方法若携带 `Origin`，必须是同源（防跨站写）；
//! 3. `Sec-Fetch-Site: cross-site` 且 `Sec-Fetch-Mode` 非 navigate 的
//!    请求直接拒绝（防其他页面用 img/script 等嵌入本机接口）；
//!    从外部站点跳转回来的顶层导航（mode=navigate）放行。
//!
//! 开启远程访问（`[remote]` 设置）后，[`classify`] 先把请求分为
//! 本机直连 / 允许的远程 / 拒绝：拒绝的连接被重置（不回任何 HTTP 字节），
//! 远程请求一律要求 Basic 访问密码，并套用适配远程的跨站规则
//! （`Origin` 与 `Host` 主机名一致即算同源，scheme 忽略）。
//!
//! 例外：挂载在 `/dav` 的 WebDAV（见 [`is_dav`]）对上述浏览器规则全部让路——
//! WebDAV 客户端不是浏览器，只认自己的 Basic 账号密码（`webdav::auth`）。
//! 来源分类照常先行：被拒绝的来源到不了 `/dav`。
//!
//! 通过认证的请求带上一条会话（[`Session`]，放进请求扩展）：本机直连是
//! [`Session::local`]，远程按凭据是主人或账号。账号会话按权限受限、只看得到
//! 自己根文件夹内的东西：本模块按「路由需要什么访问」执行权限
//! （[`required_access`] + [`access_denial`]），根文件夹限定由各 handler 调
//! `Session::check_path` 完成。

use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::connect_info::ConnectInfo;
use axum::extract::{Request, State};
use axum::http::header::AsHeaderName;
use axum::http::{HeaderMap, Method, Version, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::core::config::{Permission, RemoteSettings};
use crate::core::error::ApiError;
use crate::core::state::AppState;
use crate::security::remote::Session;

/// 判定请求是否放行；拒绝时返回 `Err(原因描述)`（用于日志与响应消息）。
///
/// 纯函数、不依赖运行时，便于单元测试。
pub fn verify_origin(method: &Method, headers: &HeaderMap, port: u16) -> Result<(), String> {
    // 规则一：Host 必须是回环地址 + 当前端口（HTTP/1.1 必带 Host，
    // hyper 的 HTTP/2 `:authority` 也会映射到 Host 头）。
    let allowed_hosts = [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];
    let host_ok = header_str(headers, header::HOST)
        .is_some_and(|h| allowed_hosts.iter().any(|a| h.eq_ignore_ascii_case(a)));
    if !host_ok {
        return Err(format!(
            "Host 头不是本机服务地址（期望 127.0.0.1:{port} / localhost:{port} / [::1]:{port}）"
        ));
    }

    // 规则三：显式跨站且非导航的嵌入请求（img/script/fetch 等）直接拒绝。
    let cross_site =
        header_str(headers, "sec-fetch-site").is_some_and(|v| v.eq_ignore_ascii_case("cross-site"));
    let navigate =
        header_str(headers, "sec-fetch-mode").is_some_and(|v| v.eq_ignore_ascii_case("navigate"));
    if cross_site && !navigate {
        return Err("跨站非导航请求（Sec-Fetch-Site: cross-site）".into());
    }

    // 规则二：非幂等方法携带 Origin 时必须同源（防跨站写操作，
    // 包括跨站表单 POST 的顶层导航——那是典型 CSRF）。名单与规则一的 Host
    // 一一对应——经 SSH 隧道访问时浏览器用的地址是 `http://[::1]:端口`，
    // 页面自己的写请求带的正是这个 Origin，漏了它整页的写操作都会 403（出过）。
    let idempotent =
        *method == Method::GET || *method == Method::HEAD || *method == Method::OPTIONS;
    if !idempotent && let Some(origin) = header_str(headers, header::ORIGIN) {
        let same_origin = allowed_hosts
            .iter()
            .any(|host| origin.eq_ignore_ascii_case(&format!("http://{host}")));
        if !same_origin {
            return Err(format!("跨站写请求（Origin: {origin}）"));
        }
    }
    Ok(())
}

/// 请求来源分类：本机直连 / 允许的远程访问 / 拒绝（连接重置）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// 本机直连：走 [`verify_origin`] 的全部规则，一字不改。
    Local,
    /// 允许的远程访问：一律要求 Basic 访问密码。
    Remote,
    /// 拒绝：连接直接重置，不回任何 HTTP 字节（表现为端口上没有服务）。
    Reject,
}

/// 表明请求可能经过了反向代理的头：任一存在即视为「带转发头」。
const FORWARDED_HEADERS: [&str; 5] = [
    "x-forwarded-for",
    "x-forwarded-host",
    "x-real-ip",
    "forwarded",
    "via",
];

fn has_forwarded_headers(headers: &HeaderMap) -> bool {
    FORWARDED_HEADERS
        .iter()
        .any(|name| headers.contains_key(*name))
}

/// 从 Host / Origin 的 authority 部分拆出 (主机名小写, 可选端口)。
///
/// IPv6 字面量按方括号解析；不带方括号的 IPv6 本就不是合法的 Host 形式，
/// 按无端口整串处理即可（只会匹配不到，不会误放行）。
fn authority_parts(value: &str) -> Option<(String, Option<String>)> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = rest[..end].to_ascii_lowercase();
        let port = rest[end + 1..].strip_prefix(':').map(str::to_string);
        return Some((host, port));
    }
    match value.rsplit_once(':') {
        // 冒号后全是数字才算端口，否则视为整串主机名。
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            Some((host.to_ascii_lowercase(), Some(port.to_string())))
        }
        _ if value.is_empty() => None,
        _ => Some((value.to_ascii_lowercase(), None)),
    }
}

/// Host 头的主机名部分：去端口、IPv6 去方括号、转小写。
fn host_name(value: &str) -> Option<String> {
    authority_parts(value).map(|(host, _)| host)
}

/// 远程请求的 `Origin` 与 `Host` 是否同源：scheme 忽略（TLS 可能在反向
/// 代理终结），比较主机名与端口；任一侧省略端口时只比较主机名
/// （浏览器对默认端口省略端口）。
fn remote_origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = header_str(headers, header::ORIGIN) else {
        return true;
    };
    let Some(host) = header_str(headers, header::HOST) else {
        return false;
    };
    // Origin 带 scheme（scheme://host[:port]），Host 只有 authority。
    let origin_auth = match origin.split_once("://") {
        Some((_, rest)) => rest,
        None => origin,
    };
    if origin_auth.eq_ignore_ascii_case(host) {
        return true;
    }
    match (authority_parts(origin_auth), authority_parts(host)) {
        (Some((origin_host, origin_port)), Some((host_host, host_port))) => {
            origin_host == host_host
                && match (origin_port, host_port) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                }
        }
        _ => false,
    }
}

/// 远程会话禁用的接口（依赖本机桌面：系统选择器 / 本机路径上传 / 打开窗口）。
fn is_local_only(method: &Method, path: &str) -> bool {
    *method == Method::POST
        && matches!(
            path,
            "/api/upload/local" | "/api/downloads/local" | "/api/dialog/pick" | "/api/system/open"
        )
}

/// 路径是否落在 WebDAV 的挂载前缀内：`/dav` 或以 `/dav/` 开头。
///
/// 用原始路径（不解码）——这个判定发生在任何解析之前，`/dav/%2e%2e` 这类
/// 原始形态也算（它以 `/dav/` 开头，真伪由 `webdav` 模块的前缀校验负责）。
pub fn is_dav(path: &str) -> bool {
    path == "/dav" || path.starts_with("/dav/")
}

/// 一条路由需要的访问类别（见 [`required_access`]）。四级沿用账号权限的
/// 读 / 写 / 覆盖改 / 删除（链：删除 ⇒ 覆盖改 ⇒ 写 ⇒ 读），外加主人专属与本机专用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// 读：浏览、预览、浏览器下载、传输任务与事件流、图片时间线。登录会话即可
    /// （四级统一后凡有任一权限都能访问网页）。
    Read,
    /// 写：新建目录、上传新文件（不覆盖已有）。
    Write,
    /// 覆盖改：覆盖已有同名、改名、移动、复制（四级里的第三级）。
    Overwrite,
    /// 删除：删除、回收站。
    Delete,
    /// 主人专属（设置、账号管理、同步任务、登录 / 登出）；未知的 `/api`
    /// 路径也归此类（fail closed：以后新增路由忘了归类也不会对账号放开）。
    Owner,
    /// 仅本机（依赖本机桌面 / 本机文件系统）。
    LocalOnly,
}

/// 路由需要的访问类别（纯函数）。
///
/// 访问级别表由 `api::routes` 的 [`routes!`](crate::api::routes) 声明与
/// `api/mod.rs::router` 的注册清单**同源生成**（`crate::api::routes::lookup`），
/// 不再单独维护一份表——曾经「router 加了路由、这张表忘了加」会导致访问级别
/// 静默走 fail closed（新路由对账号一律 403）。
///
/// - 非 `/api` 路径是页面与静态资源（含 SPA 回退），登录会话即可；
/// - `/dav` 在闸门入口已让路（WebDAV 只认自己的账号密码），到不了这里；
/// - 方法按注册口径判：`get` 路由的 `HEAD` 与 `GET` 同类；没注册的方法组合
///   一律 [`Access::Owner`]（本就 405，fail closed 不影响正确性）。
pub fn required_access(method: &Method, path: &str) -> Access {
    if !path.starts_with("/api/") {
        return Access::Read;
    }
    crate::api::routes::lookup(method, path)
}

/// 账号会话被拒时统一返回的业务码与提示。
const DENIED: (&str, &str) = ("forbidden", "账号没有此权限");

/// 路径是否是回收站接口（条目没有路径，无法按账号的根过滤）。
fn is_recycle_api(path: &str) -> bool {
    path == "/api/recycle" || path.starts_with("/api/recycle/")
}

/// 会话能否做这类访问（纯函数，闸门与单测共用）：`Some((code, message))` =
/// 拒绝，`None` = 放行。本机与主人会话除 [`Access::LocalOnly`] 外恒放行。
pub fn access_denial(
    session: &Session,
    access: Access,
    path: &str,
) -> Option<(&'static str, &'static str)> {
    match access {
        // 本机桌面专用：任何远程会话（主人 / 账号）一律不可用。
        Access::LocalOnly => session.is_remote().then_some(("local_only", "仅本机可用")),
        // 主人专属：账号一律不可用。
        Access::Owner => session.is_account().then_some(DENIED),
        // 读：登录会话即可。
        Access::Read => None,
        // 写：新建目录 / 上传新文件，要有「写」。
        Access::Write => (!session.has(Permission::Write)).then_some(DENIED),
        // 覆盖改：改名 / 移动 / 复制 / 覆盖已有，要有「覆盖改」。
        Access::Overwrite => (!session.has(Permission::Overwrite)).then_some(DENIED),
        // 删除：删除 / 回收站，要有「删除」；范围受限的账号碰回收站一律拒绝
        // （回收站条目只有名字不带路径，没法按根过滤）。
        Access::Delete => {
            let allowed =
                session.has(Permission::Delete) && !(is_recycle_api(path) && session.scoped());
            if allowed { None } else { Some(DENIED) }
        }
    }
}

/// 远程会话免密码的静态资源：PWA 清单与图标（`GET` / `HEAD`）。
///
/// 浏览器抓取 PWA 清单时不带凭据（credentials 模式为 omit），Basic 密码会让远程站点
/// 装不成应用、控制台每次加载都报「清单抓取失败」。这几样不含任何用户数据；非白名单
/// 来源早在 [`classify`] 那一层就被重置，走不到这里。
fn is_public_static(method: &Method, path: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD)
        && matches!(
            path,
            "/manifest.webmanifest"
                | "/favicon.svg"
                | "/pwa-192x192.png"
                | "/pwa-512x512.png"
                | "/maskable-512x512.png"
        )
}

/// 请求分类：本机直连 → [`Source::Local`]；其余按远程对待——
/// 远程访问未开启、对端 IP 不在白名单或 Host 不在白名单时拒绝（重置）。
///
/// 「带转发头或 HTTP/1.0 不算本机」的原因：nginx 之类反向代理默认把 Host
/// 改写成 `127.0.0.1:端口` 并用 HTTP/1.0 回源，远程请求会因此伪装成本机
/// 请求而免密；这条规则把这个洞堵上——这类请求必须显式进白名单并携带
/// 访问密码。
///
/// 纯函数、不依赖运行时，便于单元测试。
pub fn classify(
    peer: IpAddr,
    version: Version,
    headers: &HeaderMap,
    port: u16,
    remote: &RemoteSettings,
) -> Source {
    // 本机直连：回环对端 + 本机 Host + HTTP/1.1+ + 无转发头。
    let local_hosts = [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];
    let host_ok = header_str(headers, header::HOST)
        .is_some_and(|h| local_hosts.iter().any(|a| h.eq_ignore_ascii_case(a)));
    if peer.is_loopback()
        && host_ok
        && version >= Version::HTTP_11
        && !has_forwarded_headers(headers)
    {
        return Source::Local;
    }

    // 其余一律按远程对待。
    if !remote.enabled {
        return Source::Reject;
    }
    // IP 白名单：回环豁免（它没过本机判定，必然是伪装 Host / 转发头 / HTTP/1.0）。
    if !peer.is_loopback() && !crate::security::remote::ip_allowed(remote, peer) {
        return Source::Reject;
    }
    // Host 白名单（主机名部分，忽略端口与大小写）。
    let Some(host) = header_str(headers, header::HOST).and_then(host_name) else {
        return Source::Reject;
    };
    if remote
        .allowed_hosts
        .iter()
        .any(|entry| entry.trim().eq_ignore_ascii_case(&host))
    {
        Source::Remote
    } else {
        Source::Reject
    }
}

/// 挂在路由最外层（TraceLayer 之内）的中间件：先按来源分类，
/// 再按分类套用各自的规则。
///
/// [`Source::Reject`] 不回 HTTP 响应：把每连接的重置标志置位后，
/// IO 包装层会让这条连接以 `ConnectionReset` 收场——构造出来的 403
/// 响应体一个字节都发不出去。
pub async fn origin_guard(
    State(state): State<Arc<AppState>>,
    ConnectInfo(conn): ConnectInfo<crate::security::remote::ConnInfo>,
    mut req: Request,
    next: Next,
) -> Response {
    let snapshot = state.remote.snapshot();
    let source = classify(
        conn.peer.ip(),
        req.version(),
        req.headers(),
        state.port,
        &snapshot,
    );
    match source {
        // 连接层 IP 闸在 accept 后就重置、不看路径（classify 也不看路径）：
        // 非白名单来源到不了 `/dav`，这正是 WebDAV 并入主服务端口的目的。
        Source::Reject => {
            conn.reset_connection();
            tracing::debug!("已重置来源非法的连接（{}）", conn.peer.ip());
            // 响应写不出去（连接已被判死），返回什么不重要。
            ApiError::forbidden("请求来源不被允许").into_response()
        }
        // `/dav` 对浏览器规则让路：不套 verify_origin、不要访问密码、
        // 不套远程跨站规则——WebDAV 只认自己的账号密码（客户端发来的
        // `Authorization` 是 WebDAV 账号凭据，不能被拿去当访问密码校验）。
        _ if is_dav(req.uri().path()) => next.run(req).await,
        Source::Local => {
            if let Err(reason) = verify_origin(req.method(), req.headers(), state.port) {
                tracing::warn!("已拒绝请求 {} {}：{reason}", req.method(), req.uri().path());
                return ApiError::forbidden(reason).into_response();
            }
            // 本机直连是全权限会话；handler 经 `Extension<Session>` 取用。
            req.extensions_mut().insert(Session::local());
            next.run(req).await
        }
        Source::Remote => remote_request(&state, &conn, req, next).await,
    }
}

/// 允许的远程请求：一律 Basic 访问密码 → 会话放进请求扩展 → 禁用本机桌面
/// 接口 → 按路由需要的访问类别执行权限（[`required_access`] +
/// [`access_denial`]）→ 适配远程的跨站规则（scheme 忽略）。PWA 清单与图标
/// 例外（见 [`is_public_static`]）：免密码，也不套跨站规则。
async fn remote_request(
    state: &Arc<AppState>,
    conn: &crate::security::remote::ConnInfo,
    mut req: Request,
    next: Next,
) -> Response {
    if is_public_static(req.method(), req.uri().path()) {
        return next.run(req).await;
    }
    // 访问密码：认证发生在读取请求体之前。
    let session = match state
        .remote
        .authorize(req.headers().get(header::AUTHORIZATION), conn.peer.ip())
        .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    req.extensions_mut().insert(session.clone());
    // 远程会话禁用依赖本机桌面的接口。
    if is_local_only(req.method(), req.uri().path()) {
        return ApiError::new(
            axum::http::StatusCode::FORBIDDEN,
            "local_only",
            "仅本机可用",
        )
        .into_response();
    }
    // 按路由需要的访问类别执行权限（LocalOnly 已在上面拦下）。
    let path = req.uri().path();
    if let Some((code, message)) =
        access_denial(&session, required_access(req.method(), path), path)
    {
        tracing::warn!(
            "已拒绝远程请求 {} {path}：{code}（{}）",
            req.method(),
            session.account_name().unwrap_or("主人会话")
        );
        return ApiError::new(axum::http::StatusCode::FORBIDDEN, code, message).into_response();
    }
    // 跨站规则（适配远程）：Host 已在 classify 中确认命中白名单；
    // 非幂等方法携带 Origin 时，Origin 的主机与端口须与 Host 一致（scheme 忽略）。
    let cross_site = header_str(req.headers(), "sec-fetch-site")
        .is_some_and(|v| v.eq_ignore_ascii_case("cross-site"));
    let navigate = header_str(req.headers(), "sec-fetch-mode")
        .is_some_and(|v| v.eq_ignore_ascii_case("navigate"));
    if cross_site && !navigate {
        tracing::warn!("已拒绝远程跨站请求 {} {}", req.method(), req.uri().path());
        return ApiError::forbidden("跨站非导航请求（Sec-Fetch-Site: cross-site）").into_response();
    }
    let idempotent = *req.method() == Method::GET
        || *req.method() == Method::HEAD
        || *req.method() == Method::OPTIONS;
    if !idempotent && !remote_origin_allowed(req.headers()) {
        let origin = header_str(req.headers(), header::ORIGIN).unwrap_or("-");
        tracing::warn!(
            "已拒绝远程跨站写请求 {} {}（Origin: {origin}）",
            req.method(),
            req.uri().path()
        );
        return ApiError::forbidden(format!("跨站写请求（Origin: {origin}）")).into_response();
    }
    next.run(req).await
}

/// 读取单个头并去除首尾空白。
fn header_str(headers: &HeaderMap, name: impl AsHeaderName) -> Option<&str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
}

#[cfg(test)]
#[path = "../../test/security/guard.rs"]
mod tests;
