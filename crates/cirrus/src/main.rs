//! Cirrus — 中国移动云盘（139）本地 Web 客户端后端入口。
//!
//! 仅监听 `127.0.0.1`。首选端口已有 Cirrus 实例时通知其打开窗口后本进程
//! 退出（单实例）；被其他程序占用时自动顺延（最多 +20）。托盘、日志落盘、
//! 单实例等桌面集成见 [`desktop`] 模块。命令行参数：`--open`（启动后打开
//! 窗口）、`--hidden`（本次启动不打开窗口）、`--quit`（通知已运行实例退出）。

// release 构建隐藏控制台窗口（托盘应用形态）；debug 保留便于开发。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod config;
mod desktop;
mod error;
mod guard;
mod list_cache;
mod progress;
mod state;
mod transfer;
mod util;
mod webdav;

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// 只有 debug 构建把 stdout 并进日志写入器（`MakeWriterExt::and`），release 下不导入以免告警。
#[cfg(debug_assertions)]
use tracing_subscriber::fmt::writer::MakeWriterExt;

use crate::config::default_config_dir;

/// 日志文件路径；日志初始化成功后写入（`/api/system/info` 的 `log_path`）。
static LOG_PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// 当前日志文件路径；无法写日志文件时为 `None`。
pub fn log_path() -> Option<&'static Path> {
    LOG_PATH.get().and_then(|p| p.as_deref())
}

#[tokio::main]
async fn main() {
    let args = CliArgs::parse(std::env::args().skip(1));

    // 设置与目录先于日志初始化（日志路径依赖缓存目录）。
    // `CIRRUS_CONFIG_DIR` / `CIRRUS_CACHE_DIR` 可覆盖两个目录（多实例、服务器部署、测试实例）。
    let config_dir = std::env::var_os("CIRRUS_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(default_config_dir);
    let settings = config::load_or_create_settings(&config_dir);
    let cache_dir = std::env::var_os("CIRRUS_CACHE_DIR")
        .map(PathBuf::from)
        .or_else(|| settings.cache_dir.as_deref().map(PathBuf::from))
        .unwrap_or_else(|| config::default_cache_dir(&config_dir));
    for dir in [&config_dir, &cache_dir] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            tracing::error!("无法创建目录 {}：{e}", dir.display());
            std::process::exit(1);
        }
    }
    init_logging(&cache_dir);

    // `--quit`：通知已运行的实例退出后，本进程直接结束。
    if args.quit {
        if let Some(port) = desktop::instance::find_running(settings.port).await {
            desktop::instance::notify_quit(port).await;
        } else {
            println!("没有正在运行的 Cirrus 实例");
        }
        return;
    }

    let preferred = settings.port;
    let (listener, port) = match bind_listener(preferred, &args).await {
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

    // 托盘在独立线程里创建（失败只降级，不影响主服务）；
    // 后台预热 PWA 快捷方式搜索（info 接口的 app_installed）。
    // 设了 `CIRRUS_NO_TRAY`（任意值）就不建托盘：无人值守 / 测试实例不在桌面上多放一个图标。
    if std::env::var_os("CIRRUS_NO_TRAY").is_none() {
        desktop::spawn_tray(Arc::clone(&state), tokio::runtime::Handle::current());
    }
    desktop::prewarm_app_shortcut();

    let url = format!("http://127.0.0.1:{port}");
    println!("Cirrus 已启动：{url}");
    tracing::info!("Cirrus 监听 {url}");

    let app = api::router(Arc::clone(&state));
    let server = axum::serve(listener, app).with_graceful_shutdown(shutdown_signal());
    // 服务起来之后再打开窗口（PWA 首屏就能拿到响应）；
    // `--open` 强制打开，`--hidden` 优先于设置的 auto_open。
    let auto_open = state.settings.read().unwrap().auto_open;
    if args.open || (!args.hidden && auto_open) {
        tokio::spawn(async move {
            let mode = desktop::open_window(&state).await;
            tracing::info!("已打开窗口（{mode}）");
        });
    }

    if let Err(e) = server.await {
        tracing::error!("HTTP 服务异常退出：{e}");
    }
    tracing::info!("Cirrus 已退出");
}

/// 初始化日志：写入 `<cache_dir>/logs/cirrus.log`（每次启动截断），
/// debug 构建同时保留 stdout 输出。目录建不出来时退回纯 stdout 并告警。
fn init_logging(cache_dir: &Path) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,cloud139=warn"));
    let logs_dir = cache_dir.join("logs");
    let log_path = logs_dir.join("cirrus.log");
    let file = std::fs::create_dir_all(&logs_dir)
        .ok()
        .and_then(|()| std::fs::File::create(&log_path).ok());
    let _ = LOG_PATH.set(file.as_ref().map(|_| log_path));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    match file {
        // Mutex 串行化多线程对同一文件句柄的写入；`.and()` 组合多写入器。
        Some(file) => {
            let file = std::sync::Mutex::new(file);
            #[cfg(debug_assertions)]
            builder.with_writer(file.and(std::io::stdout)).init();
            #[cfg(not(debug_assertions))]
            builder.with_writer(file).init();
        }
        None => {
            builder.with_writer(std::io::stdout).init();
            tracing::warn!("无法创建日志文件，仅输出到控制台");
        }
    }
}

/// 绑定监听端口：首选端口被占用时，若那里跑着 Cirrus 实例则通知其打开
/// 窗口（除非 `--hidden`）后让本进程退出；否则视为被其他程序占用，顺延绑定。
async fn bind_listener(
    preferred: u16,
    args: &CliArgs,
) -> std::io::Result<(tokio::net::TcpListener, u16)> {
    match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, preferred)).await {
        Ok(listener) => Ok((listener, preferred)),
        Err(first_err) => {
            // 首选端口被占用：判断是不是已在运行的 Cirrus。
            if let Some(port) = desktop::instance::detect_at(preferred).await {
                tracing::info!("已有 Cirrus 实例运行在端口 {port}");
                if !args.hidden {
                    desktop::instance::notify_open(port).await;
                }
                std::process::exit(0);
            }
            let mut last_err = Some(first_err);
            for offset in 1..=20u16 {
                let port = preferred.saturating_add(offset);
                match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
                    Ok(listener) => return Ok((listener, port)),
                    Err(e) => last_err = Some(e),
                }
            }
            Err(last_err.unwrap_or_else(|| std::io::Error::other("无法绑定端口")))
        }
    }
}

/// 等待退出信号：Ctrl-C 或内部退出请求（`POST /api/system/quit` / 托盘菜单）。
async fn shutdown_signal() {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => tracing::info!("收到 Ctrl-C，正在关闭…"),
        _ = desktop::quit_requested() => tracing::info!("收到退出请求，正在关闭…"),
    }
    // 看门狗：优雅关闭要等所有在途请求结束，万一有连接不结束，进程会一直留着
    // （端口已释放、托盘图标变幽灵）。独立线程兜底，正常退出时随进程一起结束。
    std::thread::spawn(|| {
        std::thread::sleep(SHUTDOWN_GRACE);
        tracing::warn!("优雅关闭超时，强制退出");
        std::process::exit(0);
    });
}

/// 优雅关闭的宽限期，超过后看门狗强制退出进程。
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// 命令行参数（纯解析函数，便于单测；未知参数一律忽略）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct CliArgs {
    /// `--open`：启动后打开窗口（覆盖设置的 auto_open）。
    open: bool,
    /// `--hidden`：本次启动不打开窗口（优先于 auto_open）。
    hidden: bool,
    /// `--quit`：通知已运行实例退出，自身立即结束。
    quit: bool,
}

impl CliArgs {
    fn parse<I: IntoIterator<Item = String>>(args: I) -> Self {
        let mut parsed = Self::default();
        for arg in args {
            match arg.as_str() {
                "--open" => parsed.open = true,
                "--hidden" => parsed.hidden = true,
                "--quit" => parsed.quit = true,
                _ => {}
            }
        }
        parsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> CliArgs {
        CliArgs::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_flags() {
        assert_eq!(parse(&[]), CliArgs::default());
        assert!(parse(&["--open"]).open);
        assert!(parse(&["--hidden"]).hidden);
        assert!(parse(&["--quit"]).quit);
        let both = parse(&["--hidden", "--open"]);
        assert!(both.open && both.hidden);
    }

    #[test]
    fn ignores_unknown_and_positional_arguments() {
        let args = parse(&["--wat", "--open", "extra"]);
        assert!(args.open && !args.hidden && !args.quit);
    }
}
