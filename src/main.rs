//! Cirrus — 中国移动云盘（139）本地 Web 客户端后端入口。
//!
//! 默认仅监听 `127.0.0.1`；开启远程访问（`[remote]` 设置：白名单 +
//! 独立访问密码）后改绑 `0.0.0.0`，不合格的来源由 [`remote`] 模块的
//! 连接闸门重置。WebDAV 没有独立监听，挂在主服务的 `/dav` 路径下、受
//! 同一道来源闸门保护。首选端口已有 Cirrus 实例时通知其打开窗口后本进程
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
mod remote;
mod repository;
mod schema;
mod service;
mod state;
mod transfer;
mod util;
mod webdav;
mod zip_stream;

use std::net::{IpAddr, Ipv4Addr};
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

/// 主服务监听的重绑请求：[`serve_loop`] 换绑监听地址后经 `reply` 应答结果。
///
/// 重绑不换端口（只切换回环 ↔ 公网）；`port` 字段存在是为了测试能直接
/// 驱动换端口的重绑。
pub struct RebindRequest {
    /// 新监听地址。
    pub host: IpAddr,
    /// 新监听端口（生产路径恒为 `state.port`）。
    pub port: u16,
    /// 应答：成功时为实际绑定的端口，失败时为原因（监听保持在原地址）。
    pub reply: tokio::sync::oneshot::Sender<Result<u16, String>>,
}

/// 主服务的有效监听地址：应用「只收紧、不放松」的测试钩子。
///
/// 设了环境变量 `CIRRUS_NO_PUBLIC_LISTEN`（任意值，与 `CIRRUS_NO_TRAY`
/// 同一种用法，见 [`no_public_listen`]）时恒为 `127.0.0.1`，无论远程访问
/// 设置如何：测试实例 / 自包含诊断脚本要在回环上模拟远程访问（经反向
/// 代理的形态），而开发机上首次监听非回环地址会弹 Windows 防火墙提示、
/// 还会把端口暴露出去。方向只会更严——设置里开着远程访问时，效果等同
/// 只监听本机，非本机连接根本到不了。
pub fn effective_listen_host(requested: IpAddr, no_public_listen: bool) -> IpAddr {
    if no_public_listen {
        IpAddr::from(Ipv4Addr::LOCALHOST)
    } else {
        requested
    }
}

/// 环境变量 `CIRRUS_NO_PUBLIC_LISTEN` 是否生效：设了任意值即生效。
/// 只在这一处读取（见 [`effective_listen_host`]）。
pub fn no_public_listen() -> bool {
    std::env::var_os("CIRRUS_NO_PUBLIC_LISTEN").is_some()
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
    // 远程访问开启时绑 `0.0.0.0`（对外监听），否则只绑回环；
    // `CIRRUS_NO_PUBLIC_LISTEN` 钩子强制回环（测试实例不暴露端口、不弹防火墙提示）。
    let bind_host = effective_listen_host(settings.remote.listen_host(), no_public_listen());
    let (listener, port) = match bind_listener(preferred, bind_host, &args).await {
        Ok(pair) => pair,
        Err(e) => {
            tracing::error!("端口 {preferred}~{} 均绑定失败：{e}", preferred + 20);
            std::process::exit(1);
        }
    };

    let (rebind_tx, rebind_rx) = tokio::sync::mpsc::unbounded_channel();
    let state = state::AppState::build(port, settings, config_dir, cache_dir, rebind_tx);
    // 启动时清理一次超限的缩略图 / 预览缓存（后台线程，不阻塞启动）。
    state.schedule_cache_trim();
    // 配置里开启了 WebDAV 时自动开启（构建快照放进共享状态，挂在 /dav）；
    // 失败只记录，不影响主服务。
    service::webdav::autostart(Arc::clone(&state));

    // 托盘在独立线程里创建（失败只降级，不影响主服务）；
    // 后台预热 PWA 快捷方式搜索（info 接口的 app_installed）。
    // 设了 `CIRRUS_NO_TRAY`（任意值）就不建托盘：无人值守 / 测试实例不在桌面上多放一个图标。
    if std::env::var_os("CIRRUS_NO_TRAY").is_none() {
        desktop::spawn_tray(Arc::clone(&state), tokio::runtime::Handle::current());
    }
    desktop::prewarm_app_shortcut();

    println!("Cirrus 已启动：http://127.0.0.1:{port}");
    tracing::info!("Cirrus 监听 {bind_host}:{port}");

    let app = api::router(Arc::clone(&state));
    // 退出信号：Ctrl-C 或内部退出请求 → 置位 watch 标志，所有 serve 任务优雅收尾。
    let (quit_tx, quit_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(shutdown_watcher(quit_tx));
    // 服务起来之后再打开窗口（PWA 首屏就能拿到响应）；
    // `--open` 强制打开，`--hidden` 优先于设置的 auto_open。
    let auto_open = state.settings.read().unwrap().auto_open;
    if args.open || (!args.hidden && auto_open) {
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            let mode = desktop::open_window(&state).await;
            tracing::info!("已打开窗口（{mode}）");
        });
    }

    serve_loop(state, app, listener, port, rebind_rx, quit_rx).await;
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
            {
                // stdout 必须吞掉写错误：调试实例的控制台 / 管道断开后
                // （例如从脚本后台拉起），`MakeWriterExt::and` 会把 stdout
                // 的写错误传播给 tracing，tracing 转而向 stderr 上报内部
                // 错误——stderr 若同样断开，`eprintln!` 会 panic 并杀死
                // 正在处理请求的任务。任何写日志的请求都会中招。
                builder
                    .with_writer(file.and(logging_stdout::SafeStdout))
                    .init();
            }
            #[cfg(not(debug_assertions))]
            builder.with_writer(file).init();
        }
        None => {
            builder.with_writer(std::io::stdout).init();
            tracing::warn!("无法创建日志文件，仅输出到控制台");
        }
    }
}

/// debug 构建专用的 stdout 日志写入器：写失败时按成功处理（丢弃输出）。
#[cfg(debug_assertions)]
mod logging_stdout {
    use std::io;
    use tracing_subscriber::fmt::MakeWriter;

    pub struct SafeStdout;

    impl<'a> MakeWriter<'a> for SafeStdout {
        type Writer = SafeStdoutWriter;

        fn make_writer(&'a self) -> Self::Writer {
            SafeStdoutWriter
        }
    }

    pub struct SafeStdoutWriter;

    impl io::Write for SafeStdoutWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            // 管道断开等错误按「已写完」处理：只丢弃这一条控制台输出。
            Ok(std::io::stdout().write(buf).unwrap_or(buf.len()))
        }

        fn flush(&mut self) -> io::Result<()> {
            let _ = std::io::stdout().flush();
            Ok(())
        }
    }
}

/// 绑定监听端口：首选端口被占用时，若那里跑着 Cirrus 实例则通知其打开
/// 窗口（除非 `--hidden`）后让本进程退出；否则视为被其他程序占用，顺延绑定。
///
/// `host` 来自远程访问设置（开启时 `0.0.0.0`，否则回环；
/// `CIRRUS_NO_PUBLIC_LISTEN` 钩子可强制回环），首选端口与顺延端口都按它绑定。
async fn bind_listener(
    preferred: u16,
    host: IpAddr,
    args: &CliArgs,
) -> std::io::Result<(tokio::net::TcpListener, u16)> {
    match tokio::net::TcpListener::bind((host, preferred)).await {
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
                match tokio::net::TcpListener::bind((host, port)).await {
                    Ok(listener) => return Ok((listener, port)),
                    Err(e) => last_err = Some(e),
                }
            }
            Err(last_err.unwrap_or_else(|| std::io::Error::other("无法绑定端口")))
        }
    }
}

/// 退出信号：Ctrl-C 或内部退出请求（`POST /api/system/quit` / 托盘菜单）。
///
/// 置位 watch 标志让所有 serve 任务优雅收尾；随后启动看门狗——优雅关闭要
/// 等所有在途请求结束，万一有连接不结束，进程会一直留着（端口已释放、
/// 托盘图标变幽灵），独立线程兜底强制退出，正常退出时随进程一起结束。
async fn shutdown_watcher(quit_tx: tokio::sync::watch::Sender<bool>) {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => tracing::info!("收到 Ctrl-C，正在关闭…"),
        _ = desktop::quit_requested() => tracing::info!("收到退出请求，正在关闭…"),
    }
    let _ = quit_tx.send(true);
    std::thread::spawn(|| {
        std::thread::sleep(SHUTDOWN_GRACE);
        tracing::warn!("优雅关闭超时，强制退出");
        std::process::exit(0);
    });
}

/// 主服务 serve 循环：在当前监听上服务，直到收到退出标志或换绑请求。
///
/// 换绑（有效监听地址变化，如回环 ↔ 公网）时直接中止旧的 serve 任务
/// （在途连接随之中断，前端 SSE 会自己重连），绑定新地址后继续服务，
/// 进程不重启。新地址绑定失败时回绑旧地址并应答原因；旧地址也恢复失败
/// 则进程退出（启动期同样的失败路径）。
async fn serve_loop(
    state: Arc<state::AppState>,
    app: axum::Router,
    mut listener: tokio::net::TcpListener,
    mut port: u16,
    mut rebind_rx: tokio::sync::mpsc::UnboundedReceiver<RebindRequest>,
    quit_rx: tokio::sync::watch::Receiver<bool>,
) {
    let mut host = listener
        .local_addr()
        .map(|a| a.ip())
        .unwrap_or(IpAddr::from(Ipv4Addr::LOCALHOST));
    loop {
        // serve 任务结束时通知本循环（收尾完成 = 所有在途连接已结束）。
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        // 连接层闸门：accept 时按对端 IP 过远程访问白名单，不合格直接重置。
        let gated = remote::GatedListener::new(listener, Arc::clone(&state.remote));
        let serve = {
            let app = app.clone();
            let mut quit_rx = quit_rx.clone();
            tokio::spawn(async move {
                let result = axum::serve(
                    gated,
                    app.into_make_service_with_connect_info::<remote::ConnInfo>(),
                )
                .with_graceful_shutdown(async move {
                    // 退出标志置位后优雅收尾；发送端随进程消失时同样收尾。
                    let _ = quit_rx.wait_for(|quit| *quit).await;
                })
                .await;
                if let Err(e) = result {
                    tracing::error!("HTTP 服务异常退出：{e}");
                }
                let _ = done_tx.send(());
            })
        };
        tokio::select! {
            // serve 任务结束（退出收尾完成或异常终止）→ 进程退出。
            result = done_rx => {
                if result.is_err() {
                    tracing::error!("HTTP 服务任务异常终止");
                }
                break;
            }
            request = rebind_rx.recv() => {
                let Some(request) = request else { break; };
                tracing::info!(
                    "主服务监听换绑：{host}:{port} → {}:{}",
                    request.host,
                    request.port
                );
                // 中止旧 serve 并等它释放旧监听（同端口换绑必须等旧套接字关闭）。
                serve.abort();
                if let Err(e) = serve.await
                    && !e.is_cancelled()
                {
                    tracing::warn!("旧 serve 任务异常结束：{e}");
                }
                match tokio::net::TcpListener::bind((request.host, request.port)).await {
                    Ok(new_listener) => {
                        let bound = new_listener.local_addr().map(|a| a.port()).unwrap_or(request.port);
                        tracing::info!("主服务监听已换绑到 {}:{bound}", request.host);
                        listener = new_listener;
                        host = request.host;
                        port = bound;
                        let _ = request.reply.send(Ok(bound));
                    }
                    Err(e) => {
                        tracing::warn!("重绑 {}:{} 失败：{e}", request.host, request.port);
                        // 回绑旧地址（端口刚释放，理应成功；失败则进程退出）。
                        match tokio::net::TcpListener::bind((host, port)).await {
                            Ok(old_listener) => {
                                tracing::info!("监听保持在原地址 {host}:{port}");
                                listener = old_listener;
                                let _ = request.reply.send(Err(format!(
                                    "绑定 {}:{} 失败：{e}，监听保持在原地址",
                                    request.host, request.port
                                )));
                            }
                            Err(e2) => {
                                tracing::error!("恢复监听 {host}:{port} 失败：{e2}，进程退出");
                                let _ = request.reply.send(Err(format!(
                                    "绑定 {}:{} 失败：{e}，恢复原监听也失败：{e2}",
                                    request.host, request.port
                                )));
                                std::process::exit(1);
                            }
                        }
                    }
                }
            }
        }
    }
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

    // ---- 测试钩子：CIRRUS_NO_PUBLIC_LISTEN ----

    /// 钩子只收紧不放松：未设时监听地址原样；设了之后无论请求什么都回环。
    #[test]
    fn effective_listen_host_hook_only_tightens() {
        let loopback = IpAddr::from(Ipv4Addr::LOCALHOST);
        let unspecified = IpAddr::from(Ipv4Addr::UNSPECIFIED);
        // 未设钩子：两种地址都原样。
        assert_eq!(effective_listen_host(loopback, false), loopback);
        assert_eq!(effective_listen_host(unspecified, false), unspecified);
        // 设了钩子：无论请求什么都回 127.0.0.1。
        assert_eq!(effective_listen_host(loopback, true), loopback);
        assert_eq!(effective_listen_host(unspecified, true), loopback);
    }

    // ---- 在线重绑 ----

    /// 在回环的临时端口上起服务 → 触发重绑（换一个临时端口）
    /// → 旧端口不再应答、新端口应答；丢弃退出标志后循环正常收尾。
    #[tokio::test]
    async fn serve_loop_rebinds_to_new_port() {
        let tmp = std::env::temp_dir().join(format!("cirrus-rebind-test-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("config")).unwrap();
        let (rebind_tx, rebind_rx) = tokio::sync::mpsc::unbounded_channel();
        let state = state::AppState::build(
            0,
            crate::config::AppSettings::default(),
            tmp.join("config"),
            tmp.join("cache"),
            rebind_tx.clone(),
        );
        let app = axum::Router::new().route("/ping", axum::routing::get(|| async { "ok" }));
        // 不读代理环境变量：测试只打回环。
        let http = reqwest::Client::builder().no_proxy().build().unwrap();

        let first = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let old_port = first.local_addr().unwrap().port();
        let (quit_tx, quit_rx) = tokio::sync::watch::channel(false);
        let loop_task = tokio::spawn(serve_loop(
            Arc::clone(&state),
            app,
            first,
            old_port,
            rebind_rx,
            quit_rx,
        ));

        // 旧端口应答。
        assert_eq!(
            http.get(format!("http://127.0.0.1:{old_port}/ping"))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        // 预占一个新端口（绑了再放，拿到可用端口号）。
        let second = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let new_port = second.local_addr().unwrap().port();
        drop(second);

        // 触发重绑，应答实际端口。
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        rebind_tx
            .send(RebindRequest {
                host: IpAddr::from(Ipv4Addr::LOCALHOST),
                port: new_port,
                reply: reply_tx,
            })
            .unwrap();
        assert_eq!(reply_rx.await.unwrap().unwrap(), new_port);

        // 新端口应答、旧端口不再应答。
        assert_eq!(
            http.get(format!("http://127.0.0.1:{new_port}/ping"))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert!(
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, old_port))
                .await
                .is_err(),
            "旧端口应拒绝连接"
        );

        // 结束：丢弃退出标志的发送端 → 优雅收尾未来解出 → serve_loop 返回。
        drop(quit_tx);
        loop_task.await.unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 有效监听地址换算已经由设置层覆盖；这里锁定 serve_loop 对重绑失败
    /// 的回退路径：换绑到不可能绑定的地址时，监听留在原端口并应答原因。
    #[tokio::test]
    async fn serve_loop_keeps_old_listener_on_failed_rebind() {
        let tmp = std::env::temp_dir().join(format!("cirrus-rebind-fail-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("config")).unwrap();
        let (rebind_tx, rebind_rx) = tokio::sync::mpsc::unbounded_channel();
        let state = state::AppState::build(
            0,
            crate::config::AppSettings::default(),
            tmp.join("config"),
            tmp.join("cache"),
            rebind_tx.clone(),
        );
        let app = axum::Router::new().route("/ping", axum::routing::get(|| async { "ok" }));
        let http = reqwest::Client::builder().no_proxy().build().unwrap();

        let first = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let old_port = first.local_addr().unwrap().port();
        let (quit_tx, quit_rx) = tokio::sync::watch::channel(false);
        let loop_task = tokio::spawn(serve_loop(
            Arc::clone(&state),
            app,
            first,
            old_port,
            rebind_rx,
            quit_rx,
        ));

        // 占住另一个端口，让换绑必然失败（同端口冲突）。
        let blocker = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let blocked_port = blocker.local_addr().unwrap().port();

        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        rebind_tx
            .send(RebindRequest {
                host: IpAddr::from(Ipv4Addr::LOCALHOST),
                port: blocked_port,
                reply: reply_tx,
            })
            .unwrap();
        let reason = reply_rx.await.unwrap().unwrap_err();
        assert!(reason.contains("失败"), "应答应说明原因：{reason}");

        // 旧端口仍在服务。
        assert_eq!(
            http.get(format!("http://127.0.0.1:{old_port}/ping"))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );

        drop(quit_tx);
        loop_task.await.unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
