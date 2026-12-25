//! 本地文件夹监控（仅 upload 方向）：notify 递归监听 + 防抖触发。
//!
//! 防抖规则（护栏 6）：事件停歇 [`QUIET`] 秒后才触发一次运行，两次运行
//! 之间至少间隔 [`MIN_INTERVAL`] 秒。监控线程内的任何错误只记日志，
//! 绝不 panic；监控句柄 drop（删除任务 / 改目录 / 进程退出）后通道断开，
//! 线程干净退出。

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use notify::{Error as NotifyError, Event as NotifyEvent, EventKind, RecursiveMode, Watcher};
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::core::state::AppState;

use super::model::RunTrigger;
use super::run;

/// 事件停歇多久后触发一次运行。
const QUIET: Duration = Duration::from_secs(5);
/// 两次触发之间的最小间隔。
const MIN_INTERVAL: Duration = Duration::from_secs(30);
/// 无待处理事件时的轮询间隔（单循环 + recv_timeout 的线程结构）。
const IDLE_POLL: Duration = Duration::from_secs(2);
/// 停歇已满足但受最小间隔约束时的检查间隔。
const MIN_TICK: Duration = Duration::from_secs(1);

/// 监控句柄：drop 即移除 notify watcher，监控线程随后自行退出。
pub struct WatchHandle {
    _watcher: notify::RecommendedWatcher,
}

/// 为任务安装 `dir` 的递归监控。需要 tokio 运行时上下文（用于触发运行）。
pub fn install(state: Arc<AppState>, task_id: Uuid, dir: &str) -> Result<WatchHandle, String> {
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |result| {
        let _ = tx.send(result);
    })
    .map_err(|e| format!("创建文件夹监控失败：{e}"))?;
    watcher
        .watch(Path::new(dir), RecursiveMode::Recursive)
        .map_err(|e| format!("监控目录 {dir} 失败：{e}"))?;
    let handle = Handle::current();
    let dir = dir.to_string();
    std::thread::Builder::new()
        .name(format!("sync-watch-{task_id}"))
        .spawn(move || watch_loop(handle, state, task_id, dir, rx))
        .map_err(|e| format!("启动监控线程失败：{e}"))?;
    Ok(WatchHandle { _watcher: watcher })
}

/// 监控线程主循环：防抖满足后触发一次同步运行；通道断开（句柄 drop）即退出。
fn watch_loop(
    handle: Handle,
    state: Arc<AppState>,
    task_id: Uuid,
    dir: String,
    rx: Receiver<Result<NotifyEvent, NotifyError>>,
) {
    tracing::info!("开始监控目录 {dir}");
    let mut debounce = Debounce::new();
    loop {
        let wait = debounce.wait_duration(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(Ok(event)) => {
                // Access 事件（读取 / 打开）不代表内容变化，忽略。
                if !matches!(event.kind, EventKind::Access(_)) {
                    debounce.note_event(Instant::now());
                }
            }
            Ok(Err(e)) => tracing::warn!("监控目录 {dir} 出现事件错误：{e}"),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if debounce.take_ready(Instant::now()) {
                    trigger(&handle, &state, task_id, &dir);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    tracing::info!("停止监控目录 {dir}");
}

/// 触发一次运行；正在运行 / 任务已删除时静默跳过（防抖已限流）。
fn trigger(handle: &Handle, state: &Arc<AppState>, task_id: Uuid, dir: &str) {
    tracing::info!("目录 {dir} 变化，触发同步任务");
    let state = Arc::clone(state);
    handle.spawn(async move {
        let _ = run::trigger_run(state, task_id, RunTrigger::Watch).await;
    });
}

/// 防抖判定（纯逻辑，注入 `Instant` 便于脱网单测）。
struct Debounce {
    last_event: Option<Instant>,
    last_fire: Option<Instant>,
}

impl Debounce {
    fn new() -> Self {
        Self {
            last_event: None,
            last_fire: None,
        }
    }

    fn note_event(&mut self, now: Instant) {
        self.last_event = Some(now);
    }

    /// 事件停歇满 [`QUIET`] 且距上次触发满 [`MIN_INTERVAL`] 时允许触发；触发即记录。
    fn take_ready(&mut self, now: Instant) -> bool {
        let Some(last_event) = self.last_event else {
            return false;
        };
        if now.duration_since(last_event) < QUIET {
            return false;
        }
        if self
            .last_fire
            .is_some_and(|fire| now.duration_since(fire) < MIN_INTERVAL)
        {
            return false;
        }
        self.last_fire = Some(now);
        self.last_event = None;
        true
    }

    /// 线程下一轮 `recv_timeout` 的等待时长：有停歇中的事件就等到临界点，否则空闲轮询。
    fn wait_duration(&self, now: Instant) -> Duration {
        let Some(last_event) = self.last_event else {
            return IDLE_POLL;
        };
        let quiet_left = QUIET.saturating_sub(now.duration_since(last_event));
        if quiet_left > Duration::ZERO {
            return quiet_left;
        }
        // 停歇已满：等最小间隔剩下的部分。
        self.last_fire.map_or(MIN_TICK, |fire| {
            MIN_INTERVAL
                .saturating_sub(now.duration_since(fire))
                .max(MIN_TICK)
        })
    }
}

#[cfg(test)]
mod tests {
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
}
