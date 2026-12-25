//! 定时调度（护栏 7）：启动错峰首跑 + 周期检查到点任务。
//!
//! 节奏：每 [`TICK`] 秒检查一次；启动后对所有非 manual 任务按索引错开
//! [`BOOT_STAGGER`] 各跑一次，之后按 schedule 轮转。触发前先推进
//! next_run，这次运行无论成败（含未登录 skipped）都不会形成重试风暴。

use std::sync::Arc;
use std::time::Duration;

use uuid::Uuid;

use crate::core::state::AppState;

use super::model::{self, RunTrigger};
use super::run;
use super::store::{self, Runtime};

/// 调度检查间隔。
const TICK: Duration = Duration::from_secs(15);
/// 启动首跑相邻任务之间的间隔（按索引错开）。
const BOOT_STAGGER: Duration = Duration::from_secs(5);

/// 启动调度（在 tokio 运行时上下文中调用，`store::init` 里）。
pub fn start(rt: &'static Runtime) {
    // 启动首跑：所有非 manual 任务按索引错开几秒各跑一次。
    let boot_ids = rt.scheduled_ids();
    for (index, task_id) in boot_ids.into_iter().enumerate() {
        let delay = BOOT_STAGGER * (index as u32 + 1);
        let state = Arc::clone(&rt.state);
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let Some(rt) = store::runtime() else {
                return;
            };
            // 先推进 next_run 再首跑，之后按计划正常轮转。
            rt.advance_next_run(task_id);
            run_scheduled(state, task_id).await;
        });
    }
    // 周期检查到点任务。
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(TICK).await;
            let Some(rt) = store::runtime() else {
                break;
            };
            let now = model::now_naive();
            for task_id in rt.due_ids(now) {
                // 先推进 next_run：这次运行无论成败都不重试。
                rt.advance_next_run(task_id);
                run_scheduled(Arc::clone(&rt.state), task_id).await;
            }
        }
    });
}

/// 触发一次计划运行；已在运行 / 任务已删除都是预期内的跳过。
async fn run_scheduled(state: Arc<AppState>, task_id: Uuid) {
    let _ = run::trigger_run(state, task_id, RunTrigger::Schedule).await;
}
