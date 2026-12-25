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
