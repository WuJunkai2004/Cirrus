//! REST API 路由、静态资源（rust-embed 嵌入的前端）与 SPA 回退。

pub mod accounts;
pub mod auth;
// 接口契约的汇总与 schema 落盘：只在测试里编译（`cargo test` 的
// schema_file_is_up_to_date 兼作写盘器，见 contract.rs 顶部说明）。
#[cfg(test)]
mod contract;
pub mod dialog;
pub mod downloads;
pub mod files;
pub mod gallery;
pub mod media;
pub mod recycle;
pub mod remote;
pub mod routes;
pub mod sync;
pub mod sync_tasks;
pub mod system;
pub mod transfers;
pub mod upload;
pub mod webdav;

use std::borrow::Cow;
use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use rust_embed::RustEmbed;
use tower_http::trace::TraceLayer;

use crate::core::error::ApiError;
use crate::core::state::AppState;
use crate::security::guard;

/// 前端构建产物：release 下嵌入二进制，debug 下从磁盘动态读取。
/// 目录当前仅含 `.gitkeep`（前端由前端团队构建）。
#[derive(RustEmbed)]
#[folder = "frontend/dist"]
struct Assets;

pub fn router(state: Arc<AppState>) -> Router {
    crate::service::sync_tasks::init(&state);
    // 全部 /api 路由由 `routes!` 单一来源生成（router + 访问级别 + 契约）。
    routes::build(Router::new())
        // WebDAV 挂在主服务的 `/dav` 路径下：路由永远注册，开关在运行时看
        // `state.webdav` 是否有服务快照（关闭时 `/dav` 一律 404）。
        // （`crate::webdav` 是 WebDAV 服务模块，与 `api::webdav`（设置接口）同
        // 名不同物。）
        // `/dav/`（带尾斜杠）通配路由不收（实测 matchit 0.8 不回溯到
        // `{*path}`），必须显式注册，否则 OPTIONS /dav/ 这类请求会掉进
        // fallback 回 404。
        .route("/dav", any(crate::webdav::serve))
        .route("/dav/", any(crate::webdav::serve))
        .route("/dav/{*path}", any(crate::webdav::serve))
        .fallback(fallback)
        // 请求来源校验（防 DNS 重绑定 / CSRF）：挂在 TraceLayer 之内。
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            guard::origin_guard,
        ))
        // 上传走 multipart 大文件，放开 axum 默认 2MB 限制。
        .layer(DefaultBodyLimit::disable())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// 非 `/api`、非 `/dav` 的 GET 请求：优先返回嵌入的静态文件，否则回退
/// `index.html`（SPA 前端路由）；前端未构建时返回占位页。
async fn fallback(req: Request) -> Response {
    let path = req.uri().path();
    if path.starts_with("/api/") {
        return ApiError::not_found("接口不存在").into_response();
    }
    // 纵深防御：`/dav` 的请求不该走到 fallback（路由永远注册着，服务关闭时
    // 由 `webdav::serve` 回 404）。这里兜住一切漏网的形态，绝不能回 `index.html`。
    if guard::is_dav(path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let rel = path.trim_start_matches('/');
    if !rel.is_empty()
        && let Some(file) = Assets::get(rel)
    {
        return static_file(file.data, rel, cache_control_for(rel));
    }
    match Assets::get("index.html") {
        Some(file) => static_file(file.data, "index.html", "no-cache"),
        None => placeholder_page(),
    }
}

/// 静态资源的缓存策略：
/// - 不带哈希的文件一律 `no-cache`：`index.html`、`sw.js`、`registerSW.js`、
///   `manifest.webmanifest` 这些入口随每次前端构建变化而文件名不变，Service Worker 的
///   更新检查与页面入口要立即看到新版本；`favicon.svg`、`pwa-*.png`、`maskable-*.png`
///   这些图标同理——浏览器为 PWA 安装 / 更新下载清单图标走的是 HTTP 缓存而不是 SW，
///   曾经的一小时缓存意味着改完图标后一小时内重装 PWA 还会拿到旧图；
/// - 带哈希的文件名（`assets/*`、workbox 运行时 `workbox-*.js`）内容一变文件名就变，
///   可长缓存 + `immutable`。
fn cache_control_for(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    if path.starts_with("assets/") || (name.starts_with("workbox-") && name.ends_with(".js")) {
        return "public, max-age=31536000, immutable";
    }
    "no-cache"
}

fn static_file(data: Cow<'static, [u8]>, path: &str, cache_control: &'static str) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    (
        [
            (header::CONTENT_TYPE, mime.as_ref()),
            (header::CACHE_CONTROL, cache_control),
        ],
        data.to_vec(),
    )
        .into_response()
}

/// 前端尚未构建时的占位页（保持 `GET /` 返回 200 HTML）。
fn placeholder_page() -> Response {
    let html = r#"<!doctype html>
<html lang="zh-CN">
<head><meta charset="utf-8"><title>Cirrus</title></head>
<body style="font-family:system-ui,sans-serif;margin:4rem;color:#333">
  <h1>Cirrus 后端已运行</h1>
  <p>前端尚未构建。请在 <code>frontend/</code> 目录执行
     <code>npm install &amp;&amp; npm run build</code> 后重启本程序。</p>
  <p>后端 API 正常可用，例如 <a href="/api/system/info">/api/system/info</a></p>
</body>
</html>"#;
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        html,
    )
        .into_response()
}

#[cfg(test)]
#[path = "../../test/api/mod.rs"]
mod tests;
