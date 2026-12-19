//! 托盘图标：独立线程创建图标并泵 Win32 消息循环，动作经 tokio Handle 交回运行时。
//!
//! 托盘库（tray-icon）在 Windows 上要求「创建图标的线程跑消息循环」；
//! 进度提示 / 菜单 / 点击事件都在该线程的循环里排空，动作再派回 tokio。

use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, SetTimer, TranslateMessage,
};

use super::progress::{TOOLTIP_IDLE, TrayProgress};
use super::{TrayCommand, mark_tray_ready, set_tray_command_tx};
use crate::desktop;
use crate::state::AppState;

/// 菜单项 id（与文案解耦，事件按 id 分发）。
const MENU_OPEN: &str = "open";
const MENU_AUTOSTART: &str = "autostart";
const MENU_QUIT: &str = "quit";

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

    let Some(icon) = load_icon() else {
        tracing::warn!("托盘图标解码失败，降级为无托盘运行");
        release_com(com_initialized);
        return;
    };

    let autostart_checked = state.settings.read().map(|s| s.autostart).unwrap_or(false);
    let open_item = MenuItem::with_id(MENU_OPEN, "打开 Cirrus", true, None);
    let autostart_item =
        CheckMenuItem::with_id(MENU_AUTOSTART, "开机自启", true, autostart_checked, None);
    let quit_item = MenuItem::with_id(MENU_QUIT, "退出", true, None);
    let menu = Menu::new();
    let _ = menu.append(&open_item);
    let _ = menu.append(&autostart_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    // 左键不弹菜单（留给「打开窗口」），右键弹出菜单。
    let tray = match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(TOOLTIP_IDLE)
        .with_icon(icon)
        .with_menu_on_left_click(false)
        .build()
    {
        Ok(tray) => tray,
        Err(e) => {
            tracing::warn!("托盘图标创建失败，降级为无托盘运行：{e}");
            release_com(com_initialized);
            return;
        }
    };
    mark_tray_ready();
    tracing::info!("托盘图标已创建");

    let mut events = state.events_tx.subscribe();
    let mut progress = TrayProgress::default();
    let mut last_tip = String::new();
    // 连击手势判定：窗口取系统双击时长，时刻以线程启动为起点的单调毫秒注入。
    let mut gesture = ClickGesture::new(Duration::from_millis(double_click_time_ms()));
    let clock = Instant::now();

    // 阻塞在 GetMessageW 的循环靠定时器定期醒来，兜底处理进度与菜单事件。
    unsafe { SetTimer(None, TIMER_ID, TIMER_INTERVAL_MS, None) };

    let mut msg = MSG::default();
    loop {
        // 每轮循环排空各类事件；窗口消息（含定时器）负责唤醒循环。
        drain_menu_events(&state, &handle, &autostart_item);
        drain_tray_events(&state, &handle, &mut gesture, &clock);
        drain_commands(&cmd_rx, &autostart_item);
        update_tooltip(&tray, &mut events, &mut progress, &mut last_tip);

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

/// 解码内嵌的 PWA 图标并缩到 32×32 RGBA（托盘图标的标准尺寸）。
fn load_icon() -> Option<tray_icon::Icon> {
    let png = include_bytes!("../../assets/tray-icon.png");
    let img = image::load_from_memory(png).ok()?.resize_exact(
        32,
        32,
        image::imageops::FilterType::Lanczos3,
    );
    let rgba = img.to_rgba8().into_raw();
    tray_icon::Icon::from_rgba(rgba, 32, 32).ok()
}

/// 排空菜单事件（打开 / 开机自启 / 退出）。
fn drain_menu_events(state: &Arc<AppState>, handle: &Handle, autostart_item: &CheckMenuItem) {
    while let Ok(event) = MenuEvent::receiver().try_recv() {
        match event.id().0.as_str() {
            MENU_OPEN => open_window(state, handle),
            MENU_AUTOSTART => {
                // muda 在 Windows 上点击时已自动翻转勾选，读当前值即目标状态。
                let enable = autostart_item.is_checked();
                let state = Arc::clone(state);
                handle.spawn(async move {
                    if let Err(e) = desktop::apply_autostart(&state, enable).await {
                        tracing::warn!("切换开机自启失败：{e}");
                        // 勾选框已被菜单自动翻转，回显实际状态。
                        desktop::sync_tray_autostart(!enable);
                    }
                });
            }
            MENU_QUIT => desktop::request_quit(),
            _ => {}
        }
    }
}

/// 排空托盘点击事件：左键一次点击手势（单击 / 双击 / 三击）只打开一次窗口。
fn drain_tray_events(
    state: &Arc<AppState>,
    handle: &Handle,
    gesture: &mut ClickGesture,
    clock: &Instant,
) {
    while let Ok(event) = TrayIconEvent::receiver().try_recv() {
        let now = clock.elapsed().as_millis() as u64;
        if gesture.feed(&event, now) {
            open_window(state, handle);
        }
    }
}

/// 左键点击手势判定：一次点击手势（单击 / 双击 / 三击）只触发一次「打开窗口」。
///
/// 托盘库的窗口类没有注册 `CS_DBLCLKS`，Windows 不会送出 `WM_LBUTTONDBLCLK`，
/// 双击在事件层就是两组 `Click{Left, Down/Up}`，与两次独立单击无法靠事件
/// 序列区分，只能靠时间窗口：距上一条左键「松开」不足 [`ClickGesture::window_ms`]
/// 的按下视为同一次手势，不再武装。当前时刻由调用方注入（毫秒），便于脱网单测。
#[derive(Debug)]
struct ClickGesture {
    /// 判为同一次手势的时间窗口（系统双击时长）。
    window_ms: u64,
    /// 左键已按下、松开时应打开一次。
    armed: bool,
    /// 上一条左键松开的时刻（任意单调计时起点的毫秒值）。
    last_up: Option<u64>,
}

impl ClickGesture {
    fn new(window: Duration) -> Self {
        Self {
            window_ms: window.as_millis() as u64,
            armed: false,
            last_up: None,
        }
    }

    /// 喂入一条托盘事件与其时刻；返回是否应触发一次「打开窗口」。
    fn feed(&mut self, event: &TrayIconEvent, now: u64) -> bool {
        match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Down,
                ..
            } => {
                // 双击 / 三击的后续按下落在窗口内：属于同一次手势，不武装。
                let chained = self
                    .last_up
                    .is_some_and(|t| now.saturating_sub(t) < self.window_ms);
                self.armed = !chained;
                false
            }
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => {
                let open = std::mem::take(&mut self.armed);
                self.last_up = Some(now);
                open
            }
            // 双击消息、右键 / 中键、悬停等不影响左键的武装状态。
            _ => false,
        }
    }
}

/// 系统双击时长（毫秒），作为连击手势的时间窗口；取不到时用 Windows 默认 500。
fn double_click_time_ms() -> u64 {
    let ms = unsafe { GetDoubleClickTime() };
    if ms == 0 { 500 } else { u64::from(ms) }
}

/// 排空主侧命令：设置接口改了「开机自启」时同步勾选框。
fn drain_commands(cmd_rx: &mpsc::Receiver<TrayCommand>, autostart_item: &CheckMenuItem) {
    while let Ok(command) = cmd_rx.try_recv() {
        match command {
            TrayCommand::SetAutostart(enable) => autostart_item.set_checked(enable),
        }
    }
}

/// 消费传输快照并更新托盘提示（有变化才写）。
fn update_tooltip(
    tray: &TrayIcon,
    events: &mut tokio::sync::broadcast::Receiver<crate::state::TransferEvent>,
    progress: &mut TrayProgress,
    last_tip: &mut String,
) {
    loop {
        match events.try_recv() {
            Ok(event) => progress.apply(&event.json),
            // Lagged：丢了几条过期快照，靠后续快照纠正；Empty / Closed：本轮结束。
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(_) => break,
        }
    }
    let tip = progress.tooltip();
    if tip != *last_tip && tray.set_tooltip(Some(&tip)).is_ok() {
        *last_tip = tip;
    }
}

/// 把「打开窗口」交回 tokio 执行（快捷方式搜索含磁盘 IO）。
fn open_window(state: &Arc<AppState>, handle: &Handle) {
    let state = Arc::clone(state);
    handle.spawn(async move {
        desktop::open_window(&state).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tray_icon::{Rect, TrayIconId};

    /// 构造一条托盘事件（坐标 / 图标矩形与判定无关，全零即可）。
    fn ev(button: MouseButton, state: MouseButtonState) -> TrayIconEvent {
        TrayIconEvent::Click {
            id: TrayIconId::default(),
            position: Default::default(),
            rect: Rect::default(),
            button,
            button_state: state,
        }
    }

    /// 双击消息变体（当前托盘库实际不会送达，但状态机同样要正确处理）。
    fn dbl(button: MouseButton) -> TrayIconEvent {
        TrayIconEvent::DoubleClick {
            id: TrayIconId::default(),
            position: Default::default(),
            rect: Rect::default(),
            button,
        }
    }

    fn ldown() -> TrayIconEvent {
        ev(MouseButton::Left, MouseButtonState::Down)
    }

    fn lup() -> TrayIconEvent {
        ev(MouseButton::Left, MouseButtonState::Up)
    }

    /// 按时刻（毫秒）依次喂入事件，返回触发「打开窗口」的次数。
    fn drive(window_ms: u64, events: &[(TrayIconEvent, u64)]) -> usize {
        let mut gesture = ClickGesture::new(Duration::from_millis(window_ms));
        events
            .iter()
            .filter(|(event, at)| gesture.feed(event, *at))
            .count()
    }

    #[test]
    fn single_click_opens_once() {
        let events = [(ldown(), 0), (lup(), 40)];
        assert_eq!(drive(500, &events), 1);
    }

    #[test]
    fn double_click_message_sequence_opens_once() {
        // 库文档声称的双击序列：Down、Up、DoubleClick、Up，只开一次。
        let events = [
            (ldown(), 0),
            (lup(), 50),
            (dbl(MouseButton::Left), 120),
            (lup(), 160),
        ];
        assert_eq!(drive(500, &events), 1);
    }

    #[test]
    fn double_click_without_dblclk_opens_once() {
        // 现实情况：托盘窗口类缺 CS_DBLCLKS，双击就是两组 Down / Up。
        let events = [(ldown(), 0), (lup(), 50), (ldown(), 120), (lup(), 160)];
        assert_eq!(drive(500, &events), 1);
    }

    #[test]
    fn triple_click_opens_once() {
        let events = [
            (ldown(), 0),
            (lup(), 40),
            (ldown(), 90),
            (lup(), 130),
            (ldown(), 180),
            (lup(), 220),
        ];
        assert_eq!(drive(500, &events), 1);
    }

    #[test]
    fn quadruple_click_opens_once() {
        let events = [
            (ldown(), 0),
            (lup(), 40),
            (ldown(), 90),
            (lup(), 130),
            (ldown(), 180),
            (lup(), 220),
            (ldown(), 270),
            (lup(), 310),
        ];
        assert_eq!(drive(500, &events), 1);
    }

    #[test]
    fn down_without_up_does_not_open() {
        assert_eq!(drive(500, &[(ldown(), 0)]), 0);
        // 连按两下都没有松开也不开。
        assert_eq!(drive(500, &[(ldown(), 0), (ldown(), 100)]), 0);
    }

    #[test]
    fn distinct_single_clicks_each_open_once() {
        // 间隔足够久（窗口之外）的两次单击各开一次。
        let events = [(ldown(), 0), (lup(), 40), (ldown(), 2000), (lup(), 2040)];
        assert_eq!(drive(500, &events), 2);
    }

    #[test]
    fn window_boundary_separates_gestures() {
        // 恰好落在窗口边界上（500ms）不算连击：两次各开一次。
        let events = [(ldown(), 0), (lup(), 40), (ldown(), 540), (lup(), 580)];
        assert_eq!(drive(500, &events), 2);
        // 差 1ms 则仍算同一次手势。
        let events = [(ldown(), 0), (lup(), 40), (ldown(), 539), (lup(), 580)];
        assert_eq!(drive(500, &events), 1);
    }

    #[test]
    fn right_and_middle_events_do_not_affect_left() {
        // 右键 / 中键夹在左键单击前后，左键仍恰好开一次。
        let events = [
            (ev(MouseButton::Right, MouseButtonState::Down), 0),
            (ev(MouseButton::Right, MouseButtonState::Up), 10),
            (ldown(), 20),
            (ev(MouseButton::Middle, MouseButtonState::Down), 30),
            (ev(MouseButton::Middle, MouseButtonState::Up), 40),
            (lup(), 50),
            (dbl(MouseButton::Right), 60),
        ];
        assert_eq!(drive(500, &events), 1);
        // 纯右键 / 中键序列不触发打开。
        let others = [
            (ev(MouseButton::Right, MouseButtonState::Down), 0),
            (ev(MouseButton::Right, MouseButtonState::Up), 10),
            (ev(MouseButton::Middle, MouseButtonState::Down), 20),
            (ev(MouseButton::Middle, MouseButtonState::Up), 30),
        ];
        assert_eq!(drive(500, &others), 0);
    }
}
