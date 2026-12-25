use super::*;
use crate::test_support::account_session_for_test;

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

/// 经 SSH 隧道以 `http://[::1]:端口` 打开页面：写请求带的 Origin 也是
/// `http://[::1]:端口`，必须按同源放行（Host 与 Origin 名单一一对应）。
#[test]
fn allows_ipv6_loopback_origin_on_write() {
    verify(
        Method::POST,
        &[("host", "[::1]:13900"), ("origin", "http://[::1]:13900")],
    )
    .unwrap();
}

/// IPv6 回环只认同一端口：别的端口的 `[::1]` 页面发来的写请求仍是跨站。
#[test]
fn rejects_ipv6_loopback_origin_on_another_port() {
    let err = verify(
        Method::POST,
        &[("host", "[::1]:13900"), ("origin", "http://[::1]:5173")],
    )
    .unwrap_err();
    assert!(err.contains("跨站写请求"), "{err}");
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

use crate::core::config::RemoteSettings;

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

// ---- required_access（路由 × 访问类别，表与 router 注册清单一一对应） ----

/// 覆盖 `api/mod.rs::router` 注册的全部路由（含 `dialog` 与 `sync_tasks`
/// 的子 router）、页面与静态资源、以及未知路径与未注册方法的兜底。
#[test]
fn required_access_covers_every_registered_route() {
    use Access::{Delete, LocalOnly, Overwrite, Owner, Read, Write};
    let table: &[(Method, &str, Access)] = &[
        // 认证。
        (Method::GET, "/api/auth/status", Read),
        (Method::POST, "/api/auth/login", Owner),
        (Method::POST, "/api/auth/logout", Owner),
        // 文件：mkdir 归上传档；改名 / 移动 / 复制 / 删除归删除档。
        (Method::GET, "/api/files/list", Read),
        // 取下载直链：只读，与列目录同级；同路径的写方法 fail closed。
        (Method::GET, "/api/files/download", Read),
        (Method::POST, "/api/files/download", Owner),
        (Method::POST, "/api/files/mkdir", Write),
        (Method::POST, "/api/files/rename", Overwrite),
        (Method::POST, "/api/files/move", Overwrite),
        (Method::POST, "/api/files/copy", Overwrite),
        (Method::POST, "/api/files/delete", Delete),
        // 回收站。
        (Method::GET, "/api/recycle", Delete),
        (Method::POST, "/api/recycle/restore", Delete),
        (Method::POST, "/api/recycle/delete", Delete),
        // 下载。
        (Method::POST, "/api/downloads", Read),
        (Method::GET, "/api/downloads/e7b8a1", Read),
        (Method::POST, "/api/downloads/cancel", Read),
        (Method::POST, "/api/downloads/local", LocalOnly),
        // 上传。
        (Method::POST, "/api/upload", Write),
        (Method::POST, "/api/upload/begin", Write),
        (Method::POST, "/api/upload/local", LocalOnly),
        // 传输任务与事件流。
        (Method::GET, "/api/transfers", Read),
        (Method::POST, "/api/transfers/cancel", Read),
        (Method::GET, "/api/events", Read),
        // 同步：一次性执行与任务管理。
        (Method::POST, "/api/sync/plan", Owner),
        (Method::POST, "/api/sync/execute", Owner),
        (Method::GET, "/api/sync/tasks", Owner),
        (Method::POST, "/api/sync/tasks", Owner),
        (Method::POST, "/api/sync/tasks/update", Owner),
        (Method::POST, "/api/sync/tasks/delete", Owner),
        (Method::POST, "/api/sync/tasks/run", Owner),
        (Method::POST, "/api/sync/tasks/preview", Owner),
        (Method::POST, "/api/sync/tasks/execute", Owner),
        // 媒体。
        (Method::GET, "/api/preview", Read),
        (Method::GET, "/api/thumb", Read),
        (Method::GET, "/api/gallery", Read),
        // 系统。
        (Method::GET, "/api/system/info", Owner),
        (Method::GET, "/api/system/settings", Owner),
        (Method::POST, "/api/system/settings", Owner),
        (Method::POST, "/api/system/open", LocalOnly),
        (Method::POST, "/api/system/quit", Owner),
        (Method::POST, "/api/system/clear-cache", Owner),
        (Method::GET, "/api/system/remote", Owner),
        (Method::POST, "/api/system/remote", Owner),
        (Method::GET, "/api/system/webdav", Owner),
        (Method::POST, "/api/system/webdav", Owner),
        // 账号管理（路由由另一路变更加入，归类先行写死）。
        (Method::GET, "/api/system/accounts", Owner),
        (Method::POST, "/api/system/accounts", Owner),
        (Method::POST, "/api/system/accounts/update", Owner),
        (Method::POST, "/api/system/accounts/delete", Owner),
        // 系统选择器。
        (Method::POST, "/api/dialog/pick", LocalOnly),
        // HEAD 与 GET 同类（axum 的 get 路由自动处理 HEAD）。
        (Method::HEAD, "/api/files/list", Read),
        (Method::HEAD, "/api/files/download", Read),
        (Method::HEAD, "/api/auth/status", Read),
        (Method::HEAD, "/api/gallery", Read),
        (Method::HEAD, "/api/system/info", Owner),
        // 页面与静态资源（含 SPA 回退与任意非 /api 路径）→ Web。
        (Method::GET, "/", Read),
        (Method::GET, "/index.html", Read),
        (Method::GET, "/assets/app-a1b2c3.js", Read),
        (Method::GET, "/manifest.webmanifest", Read),
        (Method::GET, "/随便什么路径", Read),
        // 未注册的方法组合与未知 /api 路径：fail closed → Owner。
        (Method::GET, "/api/auth/login", Owner),
        (Method::POST, "/api/files/list", Owner),
        (Method::PUT, "/api/downloads/e7b8a1", Owner),
        (Method::GET, "/api/transfers/e7b8a1", Owner),
        (Method::GET, "/api/system/accounts/e7b8a1", Owner),
        (Method::GET, "/api/未知接口", Owner),
        (Method::POST, "/api/新加的路由", Owner),
    ];
    for (method, path, want) in table {
        assert_eq!(required_access(method, path), *want, "{method} {path}");
    }
}

// ---- access_denial（会话 × 访问类别） ----

/// 本机 / 主人 / 只读 / 读写 / 覆盖改 / 全权 / 受限 各类会话 × 四级访问的
/// 代表组合：写看「写」、覆盖改看「覆盖改」、删除看「删除」；本机 / 主人恒放行。
#[tokio::test]
async fn access_denial_by_session_kind() {
    let local = Session::local();
    let owner = Session::owner_remote();
    let full = account_session_for_test(
        "/",
        &[
            Permission::Read,
            Permission::Write,
            Permission::Overwrite,
            Permission::Delete,
        ],
    )
    .await;
    // 只读：只能浏览。
    let reader = account_session_for_test("/", &[Permission::Read]).await;
    // 读写（没有覆盖改）：能新建目录与上传新文件，动不了已有条目。
    let writer = account_session_for_test("/", &[Permission::Read, Permission::Write]).await;
    // 覆盖改（没有删除）：能改名 / 移动 / 复制 / 覆盖，不能删除。
    let overwriter = account_session_for_test(
        "/",
        &[Permission::Read, Permission::Write, Permission::Overwrite],
    )
    .await;
    let limited = account_session_for_test("/相册", &[Permission::Read]).await;
    // 有删除但范围受限的账号：专测回收站的根限定规则。
    let scoped_deleter = account_session_for_test(
        "/相册",
        &[
            Permission::Read,
            Permission::Write,
            Permission::Overwrite,
            Permission::Delete,
        ],
    )
    .await;

    // 读：登录会话都可做（含受限账号）。
    for session in [&local, &owner, &full, &reader, &limited] {
        assert_eq!(
            access_denial(session, Access::Read, "/api/files/list"),
            None,
            "{}",
            session.account_name().unwrap_or("本机 / 主人")
        );
    }
    // LocalOnly：本机可以；远程会话（主人 / 账号）一律拒绝。
    assert_eq!(
        access_denial(&local, Access::LocalOnly, "/api/dialog/pick"),
        None
    );
    for session in [&owner, &full, &limited] {
        let (code, _) = access_denial(session, Access::LocalOnly, "/api/dialog/pick").unwrap();
        assert_eq!(code, "local_only");
    }
    // Owner：本机与主人可以；账号一律拒绝。
    assert_eq!(
        access_denial(&local, Access::Owner, "/api/system/info"),
        None
    );
    assert_eq!(
        access_denial(&owner, Access::Owner, "/api/system/info"),
        None
    );
    for session in [&full, &limited] {
        let (code, _) = access_denial(session, Access::Owner, "/api/system/info").unwrap();
        assert_eq!(code, "forbidden");
    }
    // 写（mkdir / 上传）：要有「写」。只读 / 受限账号不行。
    for session in [&local, &owner, &full, &writer, &overwriter] {
        assert_eq!(
            access_denial(session, Access::Write, "/api/files/mkdir"),
            None,
            "{}",
            session.account_name().unwrap_or("本机 / 主人")
        );
        assert_eq!(access_denial(session, Access::Write, "/api/upload"), None);
    }
    for session in [&reader, &limited] {
        assert_eq!(
            access_denial(session, Access::Write, "/api/files/mkdir").map(|(code, _)| code),
            Some("forbidden")
        );
    }
    // 覆盖改（改名 / 移动 / 复制）：要有「覆盖改」。只读 / 只写账号不行。
    for session in [&local, &owner, &full, &overwriter] {
        for path in ["/api/files/rename", "/api/files/move", "/api/files/copy"] {
            assert_eq!(
                access_denial(session, Access::Overwrite, path),
                None,
                "{} {path}",
                session.account_name().unwrap_or("本机 / 主人")
            );
        }
    }
    for session in [&reader, &writer, &limited] {
        assert_eq!(
            access_denial(session, Access::Overwrite, "/api/files/rename").map(|(code, _)| code),
            Some("forbidden")
        );
    }
    // 删除（删除 / 回收站）：要有「删除」。只读 / 只写 / 只覆盖改账号不行。
    for session in [&local, &owner, &full] {
        assert_eq!(
            access_denial(session, Access::Delete, "/api/files/delete"),
            None,
            "{}",
            session.account_name().unwrap_or("本机 / 主人")
        );
    }
    for session in [&reader, &writer, &overwriter, &limited] {
        assert_eq!(
            access_denial(session, Access::Delete, "/api/files/delete").map(|(code, _)| code),
            Some("forbidden")
        );
    }
    // 回收站：全盘删除账号可做；范围受限的账号即使有删除也一律拒绝；
    // 但目录删除按根限定，权限上放行。
    assert_eq!(access_denial(&full, Access::Delete, "/api/recycle"), None);
    assert_eq!(
        access_denial(&full, Access::Delete, "/api/recycle/restore"),
        None
    );
    assert_eq!(
        access_denial(&scoped_deleter, Access::Delete, "/api/recycle").map(|(code, _)| code),
        Some("forbidden")
    );
    assert_eq!(
        access_denial(&scoped_deleter, Access::Delete, "/api/files/delete"),
        None,
        "范围受限但目录操作按根限定，权限上放行"
    );
}
