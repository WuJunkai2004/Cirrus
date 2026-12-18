//! REST API 路由、静态资源（rust-embed 嵌入的前端）与 SPA 回退。

pub mod auth;
pub mod dialog;
pub mod downloads;
pub mod events;
pub mod files;
pub mod gallery;
pub mod media;
pub mod recycle;
pub mod remote;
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
use axum::routing::{delete, get, post};
use rust_embed::RustEmbed;
use tower_http::trace::TraceLayer;

use crate::error::ApiError;
use crate::guard;
use crate::state::AppState;

/// 前端构建产物：release 下嵌入二进制，debug 下从磁盘动态读取。
/// 目录当前仅含 `.gitkeep`（前端由前端团队构建）。
#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
struct Assets;

pub fn router(state: Arc<AppState>) -> Router {
    sync_tasks::init(&state);
    Router::new()
        .route("/api/auth/status", get(auth::status))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/files/list", get(files::list))
        .route("/api/files/mkdir", post(files::mkdir))
        .route("/api/files/rename", post(files::rename))
        .route("/api/files/move", post(files::move_entries))
        .route("/api/files/copy", post(files::copy))
        .route("/api/files/delete", post(files::delete))
        .route("/api/recycle", get(recycle::list))
        .route("/api/recycle/restore", post(recycle::restore))
        .route("/api/recycle/delete", post(recycle::delete))
        .route("/api/downloads", post(downloads::create))
        .route(
            "/api/downloads/{id}",
            get(downloads::serve).delete(downloads::remove),
        )
        .route("/api/upload", post(upload::multipart))
        .route("/api/upload/local", post(upload::local))
        .route("/api/transfers", get(transfers::list))
        .route("/api/transfers/{id}", delete(transfers::cancel))
        .route("/api/events", get(events::sse))
        .route("/api/downloads/local", post(downloads::local))
        .route("/api/sync/plan", post(sync::plan))
        .route("/api/sync/execute", post(sync::execute))
        .route("/api/preview", get(media::preview))
        .route("/api/thumb", get(media::thumb))
        .route("/api/gallery", get(gallery::gallery))
        .route("/api/system/info", get(system::info))
        .route(
            "/api/system/settings",
            get(system::settings).put(system::update_settings),
        )
        .route("/api/system/open", post(system::open))
        .route("/api/system/quit", post(system::quit))
        .route("/api/system/clear-cache", post(system::clear_cache))
        .route("/api/system/remote", get(remote::get).put(remote::put))
        .route("/api/system/webdav", get(webdav::get).put(webdav::put))
        .route("/api/system/webdav/users", post(webdav::create_user))
        .route(
            "/api/system/webdav/users/{id}",
            axum::routing::put(webdav::update_user).delete(webdav::delete_user),
        )
        // 各功能模块自带的状态在这里初始化（`router` 只在启动时调用一次）。
        .merge(dialog::router())
        .merge(sync_tasks::router())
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

/// 非 `/api` 的 GET 请求：优先返回嵌入的静态文件，否则回退 `index.html`
/// （SPA 前端路由）；前端未构建时返回占位页。
async fn fallback(req: Request) -> Response {
    let path = req.uri().path();
    if path.starts_with("/api/") {
        return ApiError::not_found("接口不存在").into_response();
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
mod tests {
    use super::cache_control_for;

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
}
