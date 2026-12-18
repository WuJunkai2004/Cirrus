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

use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::connect_info::ConnectInfo;
use axum::extract::{Request, State};
use axum::http::header::AsHeaderName;
use axum::http::{HeaderMap, Method, Version, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::config::RemoteSettings;
use crate::error::ApiError;
use crate::state::AppState;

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
    // 包括跨站表单 POST 的顶层导航——那是典型 CSRF）。
    let idempotent =
        *method == Method::GET || *method == Method::HEAD || *method == Method::OPTIONS;
    if !idempotent && let Some(origin) = header_str(headers, header::ORIGIN) {
        let same_origin = origin.eq_ignore_ascii_case(&format!("http://127.0.0.1:{port}"))
            || origin.eq_ignore_ascii_case(&format!("http://localhost:{port}"));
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
    if !peer.is_loopback() && !crate::remote::ip_allowed(remote, peer) {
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
    ConnectInfo(conn): ConnectInfo<crate::remote::ConnInfo>,
    req: Request,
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
            next.run(req).await
        }
        Source::Remote => remote_request(&state, &conn, req, next).await,
    }
}

/// 允许的远程请求：一律 Basic 访问密码 → 禁用本机桌面接口 →
/// 适配远程的跨站规则（scheme 忽略）。PWA 清单与图标例外（见
/// [`is_public_static`]）：免密码，也不套跨站规则。
async fn remote_request(
    state: &Arc<AppState>,
    conn: &crate::remote::ConnInfo,
    req: Request,
    next: Next,
) -> Response {
    if is_public_static(req.method(), req.uri().path()) {
        return next.run(req).await;
    }
    // 访问密码：认证发生在读取请求体之前。
    if let Err(response) = state
        .remote
        .authorize(req.headers().get(header::AUTHORIZATION), conn.peer.ip())
        .await
    {
        return response;
    }
    // 远程会话禁用依赖本机桌面的接口。
    if is_local_only(req.method(), req.uri().path()) {
        return ApiError::new(
            axum::http::StatusCode::FORBIDDEN,
            "local_only",
            "仅本机可用",
        )
        .into_response();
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
mod tests {
    use super::*;

    const PORT: u16 = 13900;

    /// 从 (名字, 值) 数组构造 HeaderMap。
    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            let name: header::HeaderName = name.parse().expect("非法头名字");
            let value: header::HeaderValue = value.parse().expect("非法头值");
            map.insert(name, value);
        }
        map
    }

    fn verify(method: Method, pairs: &[(&str, &str)]) -> Result<(), String> {
        verify_origin(&method, &headers(pairs), PORT)
    }

    /// 正常同源写请求：Host / Origin 均匹配 → 放行。
    #[test]
    fn allows_same_origin_post() {
        verify(
            Method::POST,
            &[
                ("host", "127.0.0.1:13900"),
                ("origin", "http://127.0.0.1:13900"),
            ],
        )
        .unwrap();
    }

    /// Host 大小写不敏感；localhost 同源同样放行。
    #[test]
    fn allows_localhost_host_case_insensitive() {
        verify(
            Method::POST,
            &[
                ("host", "LOCALHOST:13900"),
                ("origin", "http://localhost:13900"),
            ],
        )
        .unwrap();
    }

    /// IPv6 回环形式的 Host 放行。
    #[test]
    fn allows_ipv6_loopback_host() {
        verify(Method::GET, &[("host", "[::1]:13900")]).unwrap();
    }

    /// Host 不是本机地址（DNS 重绑定）→ 拒绝。
    #[test]
    fn rejects_foreign_host() {
        let err = verify(Method::GET, &[("host", "evil.com:13900")]).unwrap_err();
        assert!(err.contains("Host"));
    }

    /// 缺少 Host 头 → 拒绝。
    #[test]
    fn rejects_missing_host() {
        verify(Method::GET, &[]).unwrap_err();
    }

    /// Host 不符时即便 Origin 合法也先拒绝（重绑定域名优先挡下）。
    #[test]
    fn rejects_rebinding_host_even_with_valid_origin() {
        verify(
            Method::POST,
            &[
                ("host", "evil.com:13900"),
                ("origin", "http://127.0.0.1:13900"),
            ],
        )
        .unwrap_err();
    }

    /// 端口不对的 Host → 拒绝。
    #[test]
    fn rejects_wrong_port_host() {
        verify(Method::GET, &[("host", "127.0.0.1:8080")]).unwrap_err();
    }

    /// POST 的 Origin 来自别的站点 → 拒绝（防跨站写）。
    #[test]
    fn rejects_cross_site_post_origin() {
        let err = verify(
            Method::POST,
            &[("host", "127.0.0.1:13900"), ("origin", "http://evil.com")],
        )
        .unwrap_err();
        assert!(err.contains("Origin"));
    }

    /// `Origin: null`（沙箱环境）同样不算同源 → 拒绝。
    #[test]
    fn rejects_null_origin_post() {
        verify(
            Method::DELETE,
            &[("host", "127.0.0.1:13900"), ("origin", "null")],
        )
        .unwrap_err();
    }

    /// 端口不同的同机 Origin 也不算同源 → 拒绝。
    #[test]
    fn rejects_wrong_port_origin() {
        verify(
            Method::POST,
            &[
                ("host", "127.0.0.1:13900"),
                ("origin", "http://127.0.0.1:5173"),
            ],
        )
        .unwrap_err();
    }

    /// 不带 Origin 的写请求（同页 fetch 同源时不一定带）→ 放行。
    #[test]
    fn allows_post_without_origin() {
        verify(Method::POST, &[("host", "127.0.0.1:13900")]).unwrap();
    }

    /// GET 带异源 Origin 但没有 Sec-Fetch 元数据（老浏览器）→ 放行
    /// （规则二只约束写方法，读侧由规则三兜底）。
    #[test]
    fn allows_get_with_foreign_origin_without_fetch_metadata() {
        verify(
            Method::GET,
            &[("host", "127.0.0.1:13900"), ("origin", "http://evil.com")],
        )
        .unwrap();
    }

    /// 跨站 fetch（mode=cors）→ 拒绝。
    #[test]
    fn rejects_cross_site_cors_fetch() {
        verify(
            Method::GET,
            &[
                ("host", "127.0.0.1:13900"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "cors"),
            ],
        )
        .unwrap_err();
    }

    /// 跨站 no-cors 嵌入（img/script）→ 拒绝。
    #[test]
    fn rejects_cross_site_embedded_resource() {
        verify(
            Method::GET,
            &[
                ("host", "127.0.0.1:13900"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "no-cors"),
            ],
        )
        .unwrap_err();
    }

    /// 缺 Sec-Fetch-Mode 的跨站请求同样拒绝。
    #[test]
    fn rejects_cross_site_without_mode() {
        verify(
            Method::GET,
            &[
                ("host", "127.0.0.1:13900"),
                ("sec-fetch-site", "cross-site"),
            ],
        )
        .unwrap_err();
    }

    /// 从外部站点跳转回来的顶层导航（mode=navigate）→ 放行。
    #[test]
    fn allows_cross_site_top_level_navigate() {
        verify(
            Method::GET,
            &[
                ("host", "127.0.0.1:13900"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
            ],
        )
        .unwrap();
    }

    /// 同站（same-site）的非导航请求不属于跨站 → 放行。
    #[test]
    fn allows_same_site_embedded_request() {
        verify(
            Method::GET,
            &[
                ("host", "127.0.0.1:13900"),
                ("sec-fetch-site", "same-site"),
                ("sec-fetch-mode", "no-cors"),
            ],
        )
        .unwrap();
    }

    /// 跨站表单 POST 的顶层导航携带异源 Origin：属于 CSRF 写操作 → 拒绝。
    #[test]
    fn rejects_cross_site_form_post_navigation() {
        verify(
            Method::POST,
            &[
                ("host", "127.0.0.1:13900"),
                ("origin", "http://evil.com"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
            ],
        )
        .unwrap_err();
    }

    /// 同源请求带同站 fetch 元数据 → 放行（回归覆盖）。
    #[test]
    fn allows_same_origin_with_fetch_metadata() {
        verify(
            Method::POST,
            &[
                ("host", "127.0.0.1:13900"),
                ("origin", "http://127.0.0.1:13900"),
                ("sec-fetch-site", "same-origin"),
                ("sec-fetch-mode", "cors"),
            ],
        )
        .unwrap();
    }

    // ---- classify（远程访问的请求分类） ----

    use crate::config::RemoteSettings;

    fn classify_req(
        peer: IpAddr,
        version: Version,
        pairs: &[(&str, &str)],
        remote: &RemoteSettings,
    ) -> Source {
        classify(peer, version, &headers(pairs), PORT, remote)
    }

    fn remote_settings(enabled: bool, ips: &[&str], hosts: &[&str]) -> RemoteSettings {
        RemoteSettings {
            enabled,
            allowed_ips: ips.iter().map(|s| s.to_string()).collect(),
            allowed_hosts: hosts.iter().map(|s| s.to_string()).collect(),
            ..RemoteSettings::default()
        }
    }

    const LOOPBACK: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1));
    const EXTERNAL: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 7));

    /// 本机直连（回环对端 + 本机 Host + HTTP/1.1）→ Local。
    #[test]
    fn classifies_local_direct_as_local() {
        let remote = remote_settings(false, &[], &[]);
        assert_eq!(
            classify_req(
                LOOPBACK,
                Version::HTTP_11,
                &[("host", "127.0.0.1:13900")],
                &remote
            ),
            Source::Local
        );
        assert_eq!(
            classify_req(
                LOOPBACK,
                Version::HTTP_11,
                &[("host", "LOCALHOST:13900")],
                &remote
            ),
            Source::Local
        );
        assert_eq!(
            classify_req(
                LOOPBACK,
                Version::HTTP_11,
                &[("host", "[::1]:13900")],
                &remote
            ),
            Source::Local
        );
        // HTTP/2 同样 ≥ 1.1。
        assert_eq!(
            classify_req(
                LOOPBACK,
                Version::HTTP_2,
                &[("host", "127.0.0.1:13900")],
                &remote
            ),
            Source::Local
        );
    }

    /// HTTP/1.0 不算本机：未开启 → Reject；开启且 Host 命中白名单 → Remote。
    #[test]
    fn classifies_http10_as_not_local() {
        let pairs = [("host", "127.0.0.1:13900")];
        let disabled = remote_settings(false, &[], &[]);
        assert_eq!(
            classify_req(LOOPBACK, Version::HTTP_10, &pairs, &disabled),
            Source::Reject
        );
        let enabled = remote_settings(true, &[], &["127.0.0.1"]);
        assert_eq!(
            classify_req(LOOPBACK, Version::HTTP_10, &pairs, &enabled),
            Source::Remote
        );
        // 开启但 Host 不在白名单：仍然拒绝。
        let enabled_other = remote_settings(true, &[], &["cirrus.example.com"]);
        assert_eq!(
            classify_req(LOOPBACK, Version::HTTP_10, &pairs, &enabled_other),
            Source::Reject
        );
    }

    /// 任一转发头都让请求失去本机身份。
    #[test]
    fn classifies_forwarded_headers_as_not_local() {
        let disabled = remote_settings(false, &[], &[]);
        for name in [
            "x-forwarded-for",
            "x-forwarded-host",
            "x-real-ip",
            "forwarded",
            "via",
        ] {
            assert_eq!(
                classify_req(
                    LOOPBACK,
                    Version::HTTP_11,
                    &[("host", "127.0.0.1:13900"), (name, "1.2.3.4")],
                    &disabled
                ),
                Source::Reject,
                "头 {name} 应使请求不算本机"
            );
        }
        // 开启 + 白名单含本机 Host：带转发头的本机请求按远程对待（要密码）。
        let enabled = remote_settings(true, &[], &["127.0.0.1"]);
        assert_eq!(
            classify_req(
                LOOPBACK,
                Version::HTTP_11,
                &[("host", "127.0.0.1:13900"), ("x-forwarded-for", "1.2.3.4")],
                &enabled
            ),
            Source::Remote
        );
    }

    /// 回环对端 + Host 在白名单 → Remote（伪装 Host 的本机请求要过密码）。
    #[test]
    fn classifies_loopback_with_allowed_host_as_remote() {
        let remote = remote_settings(true, &[], &["cirrus.example.com"]);
        assert_eq!(
            classify_req(
                LOOPBACK,
                Version::HTTP_11,
                &[("host", "cirrus.example.com")],
                &remote
            ),
            Source::Remote
        );
    }

    /// 非回环对端：在 CIDR 内 → Remote，不在 → Reject。
    #[test]
    fn classifies_external_peer_by_ip_whitelist() {
        let remote = remote_settings(true, &["198.51.100.0/24"], &["cirrus.example.com"]);
        let inside = IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, 42));
        let outside = IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 101, 1));
        assert_eq!(
            classify_req(
                inside,
                Version::HTTP_11,
                &[("host", "cirrus.example.com")],
                &remote
            ),
            Source::Remote
        );
        assert_eq!(
            classify_req(
                outside,
                Version::HTTP_11,
                &[("host", "cirrus.example.com")],
                &remote
            ),
            Source::Reject
        );
    }

    /// Host 不在白名单 → Reject；大小写差异不算差异，端口被忽略。
    #[test]
    fn classifies_host_whitelist_case_and_port_insensitive() {
        let remote = remote_settings(true, &["203.0.113.0/24"], &["cirrus.example.com"]);
        assert_eq!(
            classify_req(
                EXTERNAL,
                Version::HTTP_11,
                &[("host", "CIRRUS.EXAMPLE.COM")],
                &remote
            ),
            Source::Remote
        );
        assert_eq!(
            classify_req(
                EXTERNAL,
                Version::HTTP_11,
                &[("host", "cirrus.example.com:8443")],
                &remote
            ),
            Source::Remote
        );
        assert_eq!(
            classify_req(
                EXTERNAL,
                Version::HTTP_11,
                &[("host", "other.example")],
                &remote
            ),
            Source::Reject
        );
        assert_eq!(
            classify_req(
                EXTERNAL,
                Version::HTTP_11,
                &[("host", "cirrus.example.com.evil")],
                &remote
            ),
            Source::Reject
        );
    }

    /// 未开启时一切非本机 → Reject（含白名单里的 Host 与回环伪装）。
    #[test]
    fn classifies_everything_non_local_as_reject_when_disabled() {
        let remote = remote_settings(false, &["203.0.113.0/24"], &["cirrus.example.com"]);
        assert_eq!(
            classify_req(
                EXTERNAL,
                Version::HTTP_11,
                &[("host", "cirrus.example.com")],
                &remote
            ),
            Source::Reject
        );
        assert_eq!(
            classify_req(
                LOOPBACK,
                Version::HTTP_11,
                &[("host", "cirrus.example.com")],
                &remote
            ),
            Source::Reject
        );
    }

    /// 缺 Host 头 → Reject（本机判定与白名单都过不了）。
    #[test]
    fn classifies_missing_host_as_reject() {
        let remote = remote_settings(true, &["203.0.113.0/24"], &["cirrus.example.com"]);
        assert_eq!(
            classify_req(EXTERNAL, Version::HTTP_11, &[], &remote),
            Source::Reject
        );
    }

    // ---- 远程跨站规则的辅助函数 ----

    #[test]
    fn remote_origin_matches_scheme_insensitive() {
        // scheme 忽略：https 经反代终结、本服务是 http。
        let ok = headers(&[
            ("host", "cirrus.example.com"),
            ("origin", "https://cirrus.example.com"),
        ]);
        assert!(remote_origin_allowed(&ok));
        // 端口一致（非默认端口直连）。
        let ok_port = headers(&[
            ("host", "cirrus.example.com:13900"),
            ("origin", "http://cirrus.example.com:13900"),
        ]);
        assert!(remote_origin_allowed(&ok_port));
        // 任一侧省略端口（默认端口）：只比较主机名。
        let default_port = headers(&[
            ("host", "cirrus.example.com:443"),
            ("origin", "https://cirrus.example.com"),
        ]);
        assert!(remote_origin_allowed(&default_port));
        // 端口不一致 → 不同源。
        let bad_port = headers(&[
            ("host", "cirrus.example.com:13900"),
            ("origin", "https://cirrus.example.com:8080"),
        ]);
        assert!(!remote_origin_allowed(&bad_port));
        // 主机名不同 → 不同源。
        let bad_host = headers(&[
            ("host", "cirrus.example.com"),
            ("origin", "https://evil.com"),
        ]);
        assert!(!remote_origin_allowed(&bad_host));
        // `Origin: null`（沙箱环境）→ 不同源。
        let null_origin = headers(&[("host", "cirrus.example.com"), ("origin", "null")]);
        assert!(!remote_origin_allowed(&null_origin));
        // 无 Origin → 放行（同页 fetch 不一定带）。
        let no_origin = headers(&[("host", "cirrus.example.com")]);
        assert!(remote_origin_allowed(&no_origin));
    }

    #[test]
    fn local_only_paths_match_post_exactly() {
        assert!(is_local_only(&Method::POST, "/api/upload/local"));
        assert!(is_local_only(&Method::POST, "/api/downloads/local"));
        assert!(is_local_only(&Method::POST, "/api/dialog/pick"));
        assert!(is_local_only(&Method::POST, "/api/system/open"));
        assert!(!is_local_only(&Method::GET, "/api/system/open"));
        assert!(!is_local_only(&Method::POST, "/api/upload"));
        assert!(!is_local_only(&Method::POST, "/api/system/quit"));
    }

    /// 远程会话免密码的只有 PWA 清单与图标，且仅限 GET / HEAD；接口与其余静态文件
    /// （入口页、脚本、Service Worker）一律不在其列。
    #[test]
    fn public_static_is_manifest_and_icons_only() {
        for path in [
            "/manifest.webmanifest",
            "/favicon.svg",
            "/pwa-192x192.png",
            "/pwa-512x512.png",
            "/maskable-512x512.png",
        ] {
            assert!(is_public_static(&Method::GET, path), "{path}");
            assert!(is_public_static(&Method::HEAD, path), "HEAD {path}");
            assert!(!is_public_static(&Method::POST, path), "POST {path}");
        }
        for path in [
            "/",
            "/index.html",
            "/sw.js",
            "/assets/app.js",
            "/api/system/info",
            "/api/system/remote",
            "/api/thumb",
            "/manifest.webmanifest/",
            "/pwa-192x192.png.bak",
        ] {
            assert!(!is_public_static(&Method::GET, path), "{path}");
        }
    }

    // ---- is_dav（/dav 前缀判定，原始路径不解码） ----

    /// WebDAV 挂载路径的判定：`/dav` 本身与 `/dav/` 下的原始路径都算，
    /// 字节前缀的巧合与别处的同名路径都不算。
    #[test]
    fn is_dav_matches_only_the_dav_prefix() {
        for path in ["/dav", "/dav/", "/dav/a/b", "/dav/%2e%2e"] {
            assert!(is_dav(path), "{path} 应算 /dav 路径");
        }
        for path in [
            "/",
            "/davx",
            "/DAV/x",
            "/%64av/x",
            "/api/dav",
            "/api/system/webdav",
        ] {
            assert!(!is_dav(path), "{path} 不应算 /dav 路径");
        }
    }
}
