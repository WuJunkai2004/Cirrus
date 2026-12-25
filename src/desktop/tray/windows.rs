//! Windows 托盘：独立线程创建图标并泵 Win32 消息循环。
//!
//! `tray-icon` 在 Windows 上要求「创建图标的线程跑消息循环」；进度提示 / 菜单 /
//! 点击事件都在该线程的循环里排空，动作再派回 tokio。

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use tokio::runtime::Handle;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, SetTimer, TranslateMessage,
};

use super::{TrayRuntime, set_tray_command_tx};
use crate::core::state::AppState;
use crate::desktop::TrayCommand;

/// 消息循环的兜底唤醒定时器 id 与周期（进度提示的刷新节奏）。
const TIMER_ID: usize = 1;
const TIMER_INTERVAL_MS: u32 = 500;

/// 启动托盘线程；线程内部失败只降级为无托盘并告警，不影响主服务。
pub(super) fn spawn(state: Arc<AppState>, handle: Handle) {
    let (tx, rx) = mpsc::sync_channel::<TrayCommand>(8);
    set_tray_command_tx(tx);
    let _ = std::thread::Builder::new()
        .name("cirrus-tray".into())
        .spawn(move || run(state, handle, rx));
}

fn run(state: Arc<AppState>, handle: Handle, cmd_rx: mpsc::Receiver<TrayCommand>) {
    // 本线程专用的 COM 生命周期：托盘 / 菜单用完即卸。
    let com_initialized = init_com();
    let Some(mut runtime) = TrayRuntime::new(&state, Duration::from_millis(double_click_time_ms()))
    else {
        release_com(com_initialized);
        return;
    };

    // 阻塞在 GetMessageW 的循环靠定时器定期醒来，兜底处理进度与菜单事件。
    unsafe { SetTimer(None, TIMER_ID, TIMER_INTERVAL_MS, None) };

    let mut msg = MSG::default();
    loop {
        // 每轮循环排空各类事件；窗口消息（含定时器）负责唤醒循环。
        runtime.tick(&state, &handle, &cmd_rx);
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        // 0 = WM_QUIT，-1 = 出错：退出循环（进程退出时托盘随行清理）。
        if ret.0 == 0 || ret.0 == -1 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    release_com(com_initialized);
}

/// 本线程的 COM 初始化；返回是否需要配对释放。
fn init_com() -> bool {
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    // RPC_E_CHANGED_MODE：线程已被初始化成其他套间模型，直接复用，不配对释放。
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        tracing::warn!("托盘线程 COM 初始化失败：{hr:?}");
        return false;
    }
    hr.is_ok()
}

fn release_com(initialized: bool) {
    if initialized {
        unsafe { CoUninitialize() };
    }
}

/// 系统双击时长（毫秒），作为连击手势的时间窗口；取不到时用 Windows 默认 500。
fn double_click_time_ms() -> u64 {
    let ms = unsafe { GetDoubleClickTime() };
    if ms == 0 { 500 } else { u64::from(ms) }
}
