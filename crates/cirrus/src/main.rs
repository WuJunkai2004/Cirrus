//! Cirrus — 中国移动云盘（139）本地 Web 客户端后端入口。
//!
//! 仅监听 `127.0.0.1`；首选端口被占用时自动顺延（最多 +20）。
//! `--open` 或设置 `auto_open = true` 时启动后自动打开浏览器。

mod api;
mod config;
mod error;
mod guard;
mod list_cache;
mod progress;
mod state;
mod transfer;
mod util;
mod webdav;

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use crate::config::default_config_dir;

#[tokio::main]
async fn main() {
    // 日志：默认 info，可用 RUST_LOG 覆盖。
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,cloud139=warn")),
        )
        .init();

    let open_flag = std::env::args().skip(1).any(|arg| arg == "--open");

    let config_dir = default_config_dir();
    let settings = config::load_or_create_settings(&config_dir);
    let cache_dir = settings
        .cache_dir
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| config::default_cache_dir(&config_dir));
    for dir in [&config_dir, &cache_dir] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            tracing::error!("无法创建目录 {}：{e}", dir.display());
            std::process::exit(1);
        }
    }

    let preferred = settings.port;
    let (listener, port) = match bind_listener(preferred).await {
        Ok(pair) => pair,
        Err(e) => {
            tracing::error!("端口 {preferred}~{} 均绑定失败：{e}", preferred + 20);
            std::process::exit(1);
        }
    };

    let state = state::AppState::build(port, settings, config_dir, cache_dir);
    // 启动时清理一次超限的缩略图 / 预览缓存（后台线程，不阻塞启动）。
    state.schedule_cache_trim();
    // 配置里开启了 WebDAV 时自动启动；失败只记录，不影响主服务。
    api::webdav::autostart(Arc::clone(&state)).await;

    let url = format!("http://127.0.0.1:{port}");
    println!("Cirrus 已启动：{url}");
    tracing::info!("Cirrus 监听 {url}");

    if open_flag || state.settings.auto_open {
        open_browser(&url);
    }

    let app = api::router(state);
    let server = axum::serve(listener, app).with_graceful_shutdown(shutdown_signal());
    if let Err(e) = server.await {
        tracing::error!("HTTP 服务异常退出：{e}");
    }
}

/// 从首选端口开始顺延尝试绑定，最多 21 个端口。
async fn bind_listener(preferred: u16) -> std::io::Result<(tokio::net::TcpListener, u16)> {
    let mut last_err = None;
    for offset in 0..=20u16 {
        let port = preferred.saturating_add(offset);
        match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Ok(listener) => return Ok((listener, port)),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("无法绑定端口")))
}

/// 用系统默认浏览器打开 URL（不阻塞、不 panic）。
fn open_browser(url: &str) {
    let result = open_url(url);
    if let Err(e) = result {
        tracing::warn!("自动打开浏览器失败：{e}");
    }
}

#[cfg(target_os = "windows")]
fn open_url(url: &str) -> std::io::Result<()> {
    Command::new("cmd").args(["/C", "start", "", url]).spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn open_url(url: &str) -> std::io::Result<()> {
    Command::new("open").arg(url).spawn()?;
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_url(url: &str) -> std::io::Result<()> {
    Command::new("xdg-open").arg(url).spawn()?;
    Ok(())
}

/// 等待 Ctrl-C 以优雅关闭。
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("收到退出信号，正在关闭…");
}
