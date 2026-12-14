//! 请求来源校验中间件：防 DNS 重绑定与跨站请求伪造（CSRF）。
//!
//! 服务仅监听 `127.0.0.1`，但浏览器不会阻止任意网页向
//! `http://127.0.0.1:{port}` 发起请求：恶意域名可把自己解析到
//! 127.0.0.1（DNS 重绑定）后以同源身份读取接口响应；任何网页也都能
//! 伪造针对本机接口的跨站写操作。三层防线：
//! 1. `Host` 必须是回环地址 + 实际端口（防 DNS 重绑定）；
//! 2. GET/HEAD/OPTIONS 以外的方法若携带 `Origin`，必须是同源（防跨站写）；
//! 3. `Sec-Fetch-Site: cross-site` 且 `Sec-Fetch-Mode` 非 navigate 的
//!    请求直接拒绝（防其他页面用 img/script 等嵌入本机接口）；
//!    从外部站点跳转回来的顶层导航（mode=navigate）放行。

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::AsHeaderName;
use axum::http::{header, HeaderMap, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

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
    let cross_site = header_str(headers, "sec-fetch-site")
        .is_some_and(|v| v.eq_ignore_ascii_case("cross-site"));
    let navigate =
        header_str(headers, "sec-fetch-mode").is_some_and(|v| v.eq_ignore_ascii_case("navigate"));
    if cross_site && !navigate {
        return Err("跨站非导航请求（Sec-Fetch-Site: cross-site）".into());
    }

    // 规则二：非幂等方法携带 Origin 时必须同源（防跨站写操作，
    // 包括跨站表单 POST 的顶层导航——那是典型 CSRF）。
    let idempotent =
        *method == Method::GET || *method == Method::HEAD || *method == Method::OPTIONS;
    if !idempotent
        && let Some(origin) = header_str(headers, header::ORIGIN)
    {
        let same_origin = origin.eq_ignore_ascii_case(&format!("http://127.0.0.1:{port}"))
            || origin.eq_ignore_ascii_case(&format!("http://localhost:{port}"));
        if !same_origin {
            return Err(format!("跨站写请求（Origin: {origin}）"));
        }
    }
    Ok(())
}

/// 挂在路由最外层（TraceLayer 之内）的中间件：拒绝来源非法的请求。
pub async fn origin_guard(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    if let Err(reason) = verify_origin(req.method(), req.headers(), state.port) {
        tracing::warn!(
            "已拒绝请求 {} {}：{reason}",
            req.method(),
            req.uri().path()
        );
        return ApiError::forbidden(reason).into_response();
    }
    next.run(req).await
}

/// 读取单个头并去除首尾空白。
fn header_str(headers: &HeaderMap, name: impl AsHeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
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
            &[("host", "127.0.0.1:13900"), ("origin", "http://127.0.0.1:13900")],
        )
        .unwrap();
    }

    /// Host 大小写不敏感；localhost 同源同样放行。
    #[test]
    fn allows_localhost_host_case_insensitive() {
        verify(
            Method::POST,
            &[("host", "LOCALHOST:13900"), ("origin", "http://localhost:13900")],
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
            &[("host", "evil.com:13900"), ("origin", "http://127.0.0.1:13900")],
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
            &[
                ("host", "127.0.0.1:13900"),
                ("origin", "http://evil.com"),
            ],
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
            &[("host", "127.0.0.1:13900"), ("origin", "http://127.0.0.1:5173")],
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
            &[("host", "127.0.0.1:13900"), ("sec-fetch-site", "cross-site")],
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
}
