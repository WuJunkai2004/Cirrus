//! 托盘门面：菜单 / 图标 / 进度逻辑跨平台共用，平台模块只负责启动与事件循环。
//!
//! - Windows：Win32 消息循环（`windows` 子模块）。
//! - Linux：`tray-icon` 的 ksni（StatusNotifierItem）后端，自管 D-Bus 工作线程（`linux`）。
//! - macOS：NSStatusItem 必须在主线程创建并运行 run loop；需要 macOS 专用的主线程引导
//!   （tokio 移到后台线程），当前先降级为无托盘（见 `desktop::spawn_tray`）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::core::state::AppState;
use crate::desktop;
use crate::desktop::progress::{TOOLTIP_IDLE, TrayProgress};

use super::TrayCommand;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

/// 菜单项 id（与文案解耦，事件按 id 分发）。
const MENU_OPEN: &str = "open";
const MENU_AUTOSTART: &str = "autostart";
const MENU_QUIT: &str = "quit";

/// 托盘图标是否已成功创建。
static TRAY_READY: AtomicBool = AtomicBool::new(false);

/// 托盘图标是否已创建（当前平台不支持或创建失败时为 false）。
pub(super) fn tray_available() -> bool {
    TRAY_READY.load(Ordering::Relaxed)
}

/// 设置接口 → 托盘线程的命令通道（托盘线程启动时登记一次）。
static TRAY_CMD_TX: OnceLock<mpsc::SyncSender<TrayCommand>> = OnceLock::new();

/// 托盘线程启动时登记命令通道（仅调用一次）。
pub(super) fn set_tray_command_tx(tx: mpsc::SyncSender<TrayCommand>) {
    let _ = TRAY_CMD_TX.set(tx);
}

/// 把「开机自启」的最新状态同步到托盘勾选框（托盘不可用时静默忽略）。
pub(super) fn sync_autostart(enable: bool) {
    if let Some(tx) = TRAY_CMD_TX.get() {
        let _ = tx.try_send(TrayCommand::SetAutostart(enable));
    }
}

/// 托盘线程创建图标成功后调用。
fn mark_tray_ready() {
    TRAY_READY.store(true, Ordering::Relaxed);
}

/// 按当前平台启动托盘。
pub(super) fn spawn(state: Arc<AppState>, handle: Handle) {
    #[cfg(target_os = "windows")]
    windows::spawn(state, handle);
    #[cfg(target_os = "linux")]
    linux::spawn(state, handle);
}

/// 托盘事件循环里的公共状态。
pub(super) struct TrayRuntime {
    tray: TrayIcon,
    autostart_item: CheckMenuItem,
    events: tokio::sync::broadcast::Receiver<crate::core::state::TransferEvent>,
    progress: TrayProgress,
    last_tip: String,
    gesture: ClickGesture,
    clock: Instant,
}

impl TrayRuntime {
    /// 创建托盘图标与菜单；失败时记录原因并返回 `None`（调用方降级为无托盘）。
    pub(super) fn new(state: &Arc<AppState>, click_window: Duration) -> Option<Self> {
        let Some(icon) = load_icon() else {
            tracing::warn!("托盘图标解码失败，降级为无托盘运行");
            return None;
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
                return None;
            }
        };
        mark_tray_ready();
        tracing::info!("托盘图标已创建");
        Some(Self {
            tray,
            autostart_item,
            events: state.events_tx.subscribe(),
            progress: TrayProgress::default(),
            last_tip: String::new(),
            gesture: ClickGesture::new(click_window),
            clock: Instant::now(),
        })
    }

    /// 排空菜单 / 托盘 / 命令事件并刷新 tooltip（由平台事件循环每轮调用）。
    pub(super) fn tick(
        &mut self,
        state: &Arc<AppState>,
        handle: &Handle,
        cmd_rx: &mpsc::Receiver<TrayCommand>,
    ) {
        self.drain_menu_events(state, handle);
        self.drain_tray_events(state, handle);
        self.drain_commands(cmd_rx);
        self.update_tooltip();
    }

    /// 排空菜单事件（打开 / 开机自启 / 退出）。
    fn drain_menu_events(&self, state: &Arc<AppState>, handle: &Handle) {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id().0.as_str() {
                MENU_OPEN => open_window(state, handle),
                MENU_AUTOSTART => {
                    // 菜单点击时库已自动翻转勾选，读当前值即目标状态。
                    let enable = self.autostart_item.is_checked();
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
    fn drain_tray_events(&mut self, state: &Arc<AppState>, handle: &Handle) {
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            let now = self.clock.elapsed().as_millis() as u64;
            if self.gesture.feed(&event, now) {
                open_window(state, handle);
            }
        }
    }

    /// 排空主侧命令：设置接口改了「开机自启」时同步勾选框。
    fn drain_commands(&self, cmd_rx: &mpsc::Receiver<TrayCommand>) {
        while let Ok(command) = cmd_rx.try_recv() {
            match command {
                TrayCommand::SetAutostart(enable) => self.autostart_item.set_checked(enable),
            }
        }
    }

    /// 消费传输快照并更新托盘提示（有变化才写）。
    fn update_tooltip(&mut self) {
        loop {
            match self.events.try_recv() {
                Ok(event) => self.progress.apply(&event.json),
                // Lagged：丢了几条过期快照，靠后续快照纠正；Empty / Closed：本轮结束。
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
        let tip = self.progress.tooltip();
        if tip != self.last_tip && self.tray.set_tooltip(Some(&tip)).is_ok() {
            self.last_tip = tip;
        }
    }
}

/// 解码内嵌的 PWA 图标并缩到 32×32 RGBA（托盘图标的标准尺寸）。
fn load_icon() -> Option<tray_icon::Icon> {
    let png = include_bytes!("../../../assets/tray-icon.png");
    let img = image::load_from_memory(png).ok()?.resize_exact(
        32,
        32,
        image::imageops::FilterType::Lanczos3,
    );
    let rgba = img.to_rgba8().into_raw();
    tray_icon::Icon::from_rgba(rgba, 32, 32).ok()
}

/// 把「打开窗口」交回 tokio 执行（快捷方式搜索含磁盘 IO）。
fn open_window(state: &Arc<AppState>, handle: &Handle) {
    let state = Arc::clone(state);
    handle.spawn(async move {
        desktop::open_window(&state).await;
    });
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
            activation_token: None,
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
