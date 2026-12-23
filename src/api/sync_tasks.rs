//! 同步任务：任务的持久化、定时调度与本地文件夹监控。
//!
//! 与 [`crate::api::sync`]（一次性「预览计划 → 执行」）共用计划与执行链路。
//! 底层库只支持单向同步（源 / 目标一端本地、一端云端），任务的
//! `upload`（本地 → 云端）/ `download`（云端 → 本地）方向即据此映射；
//! 不在这里实现双向同步。
//!
//! 安全护栏（脱网单测锁定，见各子模块）：
//! 1. 自动执行（定时 / 监控）永不删除；
//! 2. delete 时来源端为空 → 整次运行 skipped，不生成也不执行任何删除；
//! 3. upload 方向本地目录不存在 → failed，不调用任何云端接口；
//! 4. 危险组合（delete + 根目录目标）在保存时拒绝；
//! 5. 自动触发未登录 → skipped，无重试风暴；
//! 6. 监控防抖：停歇 5 秒触发、两次运行至少间隔 30 秒；
//! 7. 调度：启动错峰首跑 + 每 15 秒检查，触发前先推进 next_run。

// handlers 里的登记桩要被 api::contract 引用（仅测试编译），模块本身保持
// 对 crate 内可见即可。
pub(crate) mod handlers;
mod model;
mod run;
mod schedule;
mod store;
mod watcher;

use std::sync::Arc;

use axum::Router;

use crate::state::AppState;

/// 进程启动时调用一次（在 `api::router` 组装时）：加载已保存的任务并启动调度。
pub fn init(state: &Arc<AppState>) {
    store::init(state);
}

pub fn router() -> Router<Arc<AppState>> {
    handlers::router()
}
