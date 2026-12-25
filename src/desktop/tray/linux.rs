//! Linux 托盘：`tray-icon` 的 ksni（StatusNotifierItem）后端，自管 D-Bus 工作线程。
//!
//! 不依赖 GTK / libappindicator（musl 静态包友好）；事件用 200ms 轮询排空。
//! GNOME 需要 AppIndicator 扩展，KDE 原生支持。

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use tokio::runtime::Handle;

use super::{TrayRuntime, set_tray_command_tx};
use crate::core::state::AppState;
use crate::desktop::TrayCommand;

const TICK_INTERVAL: Duration = Duration::from_millis(200);

/// 启动托盘线程；创建失败只降级为无托盘并告警。
pub(super) fn spawn(state: Arc<AppState>, handle: Handle) {
    let (tx, rx) = mpsc::sync_channel::<TrayCommand>(8);
    set_tray_command_tx(tx);
    let _ = std::thread::Builder::new()
        .name("cirrus-tray".into())
        .spawn(move || run(state, handle, rx));
}

fn run(state: Arc<AppState>, handle: Handle, cmd_rx: mpsc::Receiver<TrayCommand>) {
    let Some(mut runtime) = TrayRuntime::new(&state, Duration::from_millis(500)) else {
        return;
    };
    loop {
        runtime.tick(&state, &handle, &cmd_rx);
        std::thread::sleep(TICK_INTERVAL);
    }
}
