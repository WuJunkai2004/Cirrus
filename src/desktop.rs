//! 桌面集成：托盘图标、单实例、打开窗口、开机自启与优雅退出。
//!
//! Windows 专属能力（托盘 / 快捷方式）失败时降级：记录一次 warn，
//! 程序照常以「无托盘」形态运行，[`tray_available`] 返回 false。

/// 单实例：探测首选端口上是否已有 Cirrus 实例，并通知它打开窗口 / 退出。
pub(crate) mod instance;
mod progress;
#[cfg(target_os = "windows")]
mod shortcut;

#[cfg(target_os = "windows")]
mod tray;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, OnceLock, RwLock};

use tokio_util::sync::CancellationToken;

use crate::config::AppSettings;
use crate::state::AppState;

// ---------- 优雅退出 ----------

/// 退出信号：HTTP `POST /api/system/quit` 与托盘菜单「退出」走同一出口。
static QUIT: OnceLock<CancellationToken> = OnceLock::new();

fn quit_token() -> &'static CancellationToken {
    QUIT.get_or_init(CancellationToken::new)
}

/// 请求优雅退出：服务器停止接收新请求，处理完在途请求后进程结束。
pub fn request_quit() {
    quit_token().cancel();
}

/// 挂起等待退出请求（供 `with_graceful_shutdown` 使用）。
pub async fn quit_requested() {
    quit_token().cancelled().await;
}

// ---------- 托盘 ----------

/// 托盘图标是否已成功创建。
static TRAY_READY: AtomicBool = AtomicBool::new(false);

/// 托盘图标是否已创建（当前平台不支持或创建失败时为 false）。
pub fn tray_available() -> bool {
    TRAY_READY.load(Ordering::Relaxed)
}

/// 主侧发往托盘线程的内部命令。
pub(crate) enum TrayCommand {
    /// 同步「开机自启」勾选状态。
    SetAutostart(bool),
}

/// 设置接口 → 托盘线程的命令通道（托盘线程启动时登记一次）。
static TRAY_CMD_TX: OnceLock<mpsc::SyncSender<TrayCommand>> = OnceLock::new();

/// 托盘线程启动时登记命令通道（仅调用一次）。
fn set_tray_command_tx(tx: mpsc::SyncSender<TrayCommand>) {
    let _ = TRAY_CMD_TX.set(tx);
}

/// 把「开机自启」的最新状态同步到托盘勾选框（托盘不可用时静默忽略）。
pub(crate) fn sync_tray_autostart(enable: bool) {
    if let Some(tx) = TRAY_CMD_TX.get() {
        let _ = tx.try_send(TrayCommand::SetAutostart(enable));
    }
}

/// 启动托盘线程；创建结果（成功与否）经 [`tray_available`] 查询。
pub fn spawn_tray(state: Arc<AppState>, handle: tokio::runtime::Handle) {
    #[cfg(target_os = "windows")]
    tray::spawn(state, handle);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (state, handle);
        tracing::warn!("当前平台不支持托盘图标");
    }
}

/// 托盘线程创建图标成功后调用。
fn mark_tray_ready() {
    TRAY_READY.store(true, Ordering::Relaxed);
}

// ---------- 打开窗口 ----------

/// Windows 文档的 `CREATE_NO_WINDOW`（0x08000000）：不给子进程分配控制台
/// 窗口。std 不导出该常量；取值是稳定的 ABI 约定。
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// PWA 快捷方式缓存（`/api/system/info` 的 `app_installed` 读这里；
/// 启动时预热，`open_window` 每次刷新）。
static APP_SHORTCUT: RwLock<Option<PathBuf>> = RwLock::new(None);

/// 是否已安装为应用（开始菜单里有指向浏览器应用模式启动器的
/// `Cirrus.lnk`，判定规则见 Windows 专属的 `shortcut` 模块）。
pub fn app_installed() -> bool {
    APP_SHORTCUT.read().unwrap().is_some()
}

/// 重新搜索 PWA 快捷方式并写入缓存；返回找到的路径。
#[cfg(target_os = "windows")]
async fn refresh_app_shortcut() -> Option<PathBuf> {
    let roots = shortcut::search_roots();
    let found = tokio::task::spawn_blocking(move || shortcut::find_app_shortcut(&roots))
        .await
        .ok()
        .flatten();
    *APP_SHORTCUT.write().unwrap() = found.clone();
    found
}

/// 其它平台没有 `.lnk`，不存在「已安装为应用」，缓存恒为空。
#[cfg(not(target_os = "windows"))]
async fn refresh_app_shortcut() -> Option<PathBuf> {
    None
}

/// 启动时后台预热一次快捷方式搜索，让 `app_installed` 尽早可用。
pub fn prewarm_app_shortcut() {
    tokio::spawn(refresh_app_shortcut());
}

/// 打开（或聚焦）应用窗口：已安装 PWA 时启动其快捷方式（系统会聚焦
/// 已运行的窗口），否则一律退回默认浏览器，不报错。返回打开方式
/// （`app` / `browser`）。
///
/// 这里只会启动 `shortcut::find_app_shortcut` 认可的快捷方式——绝不
/// 包括指向本程序 exe 的自启项，因此不存在「拉起第二个实例、单实例
/// 逻辑又反过来请求本实例开窗」的循环。
pub async fn open_window(state: &AppState) -> &'static str {
    if let Some(lnk) = refresh_app_shortcut().await
        && launch_shortcut(&lnk).is_ok()
    {
        tracing::info!("已通过应用快捷方式打开窗口");
        return "app";
    }
    let url = format!("http://127.0.0.1:{}", state.port);
    match open_url(&url) {
        Ok(()) => tracing::info!("应用快捷方式不可用，已改用浏览器打开 {url}"),
        Err(e) => tracing::warn!("打开浏览器失败：{e}"),
    }
    "browser"
}

/// 用 `start` 启动快捷方式（不阻塞、不 panic）。
///
/// release 版主程序没有控制台，拉起的 cmd.exe 默认会新建一个控制台窗口
/// 闪现；[`CREATE_NO_WINDOW`] 让它无控制台运行，目标（GUI 程序）不受影响。
#[cfg(target_os = "windows")]
fn launch_shortcut(lnk: &Path) -> std::io::Result<()> {
    let path = lnk.as_os_str().to_string_lossy().into_owned();
    Command::new("cmd")
        .args(["/C", "start", "", &path])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn launch_shortcut(_lnk: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("当前平台不支持"))
}

// ---------- 打开 URL ----------

/// 用系统默认浏览器打开 URL（不阻塞、不 panic）。
#[cfg(target_os = "windows")]
pub fn open_url(url: &str) -> std::io::Result<()> {
    Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(())
}

/// 用系统默认浏览器打开 URL（不阻塞、不 panic）。
#[cfg(target_os = "macos")]
pub fn open_url(url: &str) -> std::io::Result<()> {
    Command::new("open").arg(url).spawn()?;
    Ok(())
}

/// 用系统默认浏览器打开 URL（不阻塞、不 panic）。
#[cfg(all(unix, not(target_os = "macos")))]
pub fn open_url(url: &str) -> std::io::Result<()> {
    Command::new("xdg-open").arg(url).spawn()?;
    Ok(())
}

// ---------- 开机自启 ----------

/// 当前平台是否支持「开机自启」。
pub fn autostart_supported() -> bool {
    cfg!(target_os = "windows")
}

/// 只做「开机自启」的快捷方式副作用（不落盘设置）。
#[cfg(target_os = "windows")]
pub async fn set_autostart(enable: bool) -> Result<(), String> {
    shortcut::set_autostart(enable).await
}

/// 其它平台不支持（[`autostart_supported`] 为 false，正常到不了这里）。
#[cfg(not(target_os = "windows"))]
pub async fn set_autostart(_enable: bool) -> Result<(), String> {
    Err("当前平台不支持开机自启".into())
}

/// 托盘勾选「开机自启」：更新快捷方式 + 落盘设置 + 同步勾选状态。
///
/// 顺序为「先副作用、再落盘」：落盘失败时回滚副作用（恢复原启动项状态），
/// 保证 `config.toml` 与实际的启动项都不会停在半截状态。
pub async fn apply_autostart(state: &AppState, enable: bool) -> Result<(), String> {
    let current = state.settings.read().unwrap().autostart;
    if enable == current {
        return Ok(());
    }
    if enable && !autostart_supported() {
        return Err("当前平台不支持开机自启".into());
    }
    set_autostart(enable).await?;
    let next = AppSettings {
        autostart: enable,
        ..state.settings.read().unwrap().clone()
    };
    if let Err(e) = state.replace_settings(next) {
        // 落盘失败：回滚刚才的副作用，让启动项与已保存的设置保持一致。
        if autostart_supported()
            && let Err(e) = set_autostart(current).await
        {
            tracing::warn!("回滚启动项失败：{e}");
        }
        return Err(format!("保存设置失败：{e}"));
    }
    sync_tray_autostart(enable);
    tracing::info!("开机自启已{}", if enable { "开启" } else { "关闭" });
    Ok(())
}
