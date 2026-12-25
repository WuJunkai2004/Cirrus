use super::*;

/// 护栏 6：事件停歇 5 秒后才触发；期间有新事件则重新计时。
#[test]
fn debounce_requires_quiet_period() {
    let mut d = Debounce::new();
    let t0 = Instant::now();
    assert!(!d.take_ready(t0));
    d.note_event(t0);
    assert!(!d.take_ready(t0 + Duration::from_secs(4)));
    assert!(d.take_ready(t0 + Duration::from_secs(5)));
    // 新事件重新计时。
    d.note_event(t0 + Duration::from_secs(6));
    assert!(!d.take_ready(t0 + Duration::from_secs(8)));
    // 停歇虽满（11s - 6s ≥ 5s），但距首次触发（t0+5）不足 30 秒 → 不触发。
    assert!(!d.take_ready(t0 + Duration::from_secs(11)));
    // t0+40：停歇满 + 距首次触发 35 秒 → 触发。
    assert!(d.take_ready(t0 + Duration::from_secs(40)));
}

/// 护栏 6：两次运行之间至少间隔 30 秒。
#[test]
fn debounce_enforces_min_interval() {
    let mut d = Debounce::new();
    let t0 = Instant::now();
    d.note_event(t0);
    assert!(d.take_ready(t0 + QUIET)); // 首次触发，last_fire = t0+5s
    // 10 秒后又有事件：停歇满 5 秒时距上次触发仅 15 秒 < 30 → 不触发。
    let t1 = t0 + Duration::from_secs(15);
    d.note_event(t1);
    assert!(!d.take_ready(t1 + QUIET));
    // 距首次触发 35 秒后（事件已停歇 25 秒）才允许。
    assert!(d.take_ready(t1 + Duration::from_secs(25)));
}

/// wait_duration 的推进逻辑：停歇等待 → 最小间隔短轮询 → 空闲轮询。
#[test]
fn wait_duration_guides_polling() {
    let mut d = Debounce::new();
    let t0 = Instant::now();
    assert_eq!(d.wait_duration(t0), IDLE_POLL);
    d.note_event(t0);
    assert_eq!(
        d.wait_duration(t0 + Duration::from_secs(2)),
        Duration::from_secs(3)
    );
    assert!(d.take_ready(t0 + QUIET));
    d.note_event(t0 + QUIET + Duration::from_secs(1));
    // 事件后 5 秒整：停歇已满，距上次触发 6 秒 → 再等 24 秒满足最小间隔。
    assert_eq!(
        d.wait_duration(t0 + QUIET + Duration::from_secs(6)),
        Duration::from_secs(24)
    );
}
