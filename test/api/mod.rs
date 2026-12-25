use super::{cache_control_for, fallback};

use axum::body::Body;
use axum::http::{Request as HttpRequest, StatusCode};

#[test]
fn no_cache_for_unhashed_entry_files() {
    assert_eq!(cache_control_for("sw.js"), "no-cache");
    assert_eq!(cache_control_for("registerSW.js"), "no-cache");
    assert_eq!(cache_control_for("manifest.webmanifest"), "no-cache");
    assert_eq!(cache_control_for("index.html"), "no-cache");
}

/// 图标不带哈希，而浏览器为 PWA 安装 / 更新下载清单图标时走的是 HTTP 缓存：
/// 一小时缓存意味着改完图标后一小时内重装 PWA 还会拿到旧图
#[test]
fn no_cache_for_icons() {
    assert_eq!(cache_control_for("favicon.svg"), "no-cache");
    assert_eq!(cache_control_for("pwa-192x192.png"), "no-cache");
    assert_eq!(cache_control_for("pwa-512x512.png"), "no-cache");
    assert_eq!(cache_control_for("maskable-512x512.png"), "no-cache");
}

#[test]
fn long_cache_for_hashed_file_names() {
    assert_eq!(
        cache_control_for("assets/index-tuR5ZfWS.js"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        cache_control_for("assets/index-B0WEfk4s.css"),
        "public, max-age=31536000, immutable"
    );
    // workbox 运行时带内容哈希，但在 dist 根目录
    assert_eq!(
        cache_control_for("workbox-9c191d2f.js"),
        "public, max-age=31536000, immutable"
    );
}

/// 纵深防御：`/dav` 的请求经 fallback 一律 404，绝不能回 SPA 的
/// `index.html`（服务关闭时由 `webdav::serve` 回 404，这里兜漏网形态）。
#[tokio::test]
async fn fallback_never_serves_html_for_dav_paths() {
    for uri in ["/dav", "/dav/", "/dav/x", "/dav/a/b", "/dav/../index.html"] {
        let request = HttpRequest::builder()
            .method("GET")
            .uri(uri)
            .body(Body::empty())
            .expect("构造请求");
        let response = fallback(request).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("读取响应体");
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("<!doctype html>") && !text.contains("<html"),
            "{uri} 不应回 HTML：{text}"
        );
    }
}
