//! 同步任务：持久化、调度、本地文件夹监控与业务动作。
//!
//! 与 [`crate::service::sync`]（一次性「预览计划 → 执行」）共用计划与执行链路。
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

pub(crate) mod model;
mod run;
mod schedule;
mod store;
mod watcher;

use std::sync::Arc;

use uuid::Uuid;

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::schema::base::{IdRequest, OkResult, TaskIdResult};
use crate::schema::sync::SyncPlan;
use crate::schema::sync_tasks::{
    ExecuteRequest, SyncRunList, SyncTaskDef, SyncTaskList, SyncTaskUpdateRequest,
    SyncTaskViewResult,
};
use crate::utils;

use model::SyncTask;
use store::Runtime;

/// 进程启动时调用一次（在 `api::router` 组装时）：加载已保存的任务并启动调度。
pub fn init(state: &Arc<AppState>) {
    store::init(state);
}

fn runtime() -> ApiResult<&'static Runtime> {
    store::runtime().ok_or_else(|| ApiError::internal("同步任务模块未初始化"))
}

/// `GET /api/sync/tasks`：全部任务视图。
pub fn list() -> ApiResult<SyncTaskList> {
    Ok(SyncTaskList {
        tasks: runtime()?.view_list(),
    })
}

/// `POST /api/sync/tasks`：新建任务（校验失败 400，message 说明原因）。
pub fn create(def: SyncTaskDef) -> ApiResult<SyncTaskViewResult> {
    let rt = runtime()?;
    let def = model::validate_def(def).map_err(ApiError::bad_request)?;
    let schedule = model::parse_schedule(&def.schedule).unwrap_or(model::SyncSchedule::Manual);
    let task = SyncTask {
        id: Uuid::new_v4(),
        created_at: chrono::Local::now(),
        def,
        last_run: None,
        next_run: model::next_run_after(&schedule, model::now_naive()).map(model::to_local),
        last_error: None,
    };
    let id = task.id;
    rt.insert_task(task);
    let view = rt
        .task_view(id)
        .ok_or_else(|| ApiError::internal("任务创建后不可见"))?;
    Ok(SyncTaskViewResult { task: view })
}

/// `POST /api/sync/tasks/update`：替换定义；正在运行的那一次用旧配置跑完。
pub fn update(req: SyncTaskUpdateRequest) -> ApiResult<SyncTaskViewResult> {
    let rt = runtime()?;
    let id = utils::parse_uuid(&req.id)?;
    let def = model::validate_def(req.def).map_err(ApiError::bad_request)?;
    let view = rt
        .update_task(id, def)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    Ok(SyncTaskViewResult { task: view })
}

/// `POST /api/sync/tasks/delete`：删除任务（停监控与调度；运行中的那一次跑完不记结果）。
pub fn remove(req: IdRequest) -> ApiResult<OkResult> {
    let rt = runtime()?;
    let id = utils::parse_uuid(&req.id)?;
    // 监控句柄在锁外 drop（remove_entry 内部已把保存也放在锁外）。
    let watcher = rt
        .remove_entry(id)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    drop(watcher);
    Ok(OkResult { ok: true })
}

/// `GET /api/sync/tasks/{id}/runs`：该任务最近若干次运行（新 → 旧）。
pub fn history(state: &Arc<AppState>, id: Uuid, limit: u32) -> ApiResult<SyncRunList> {
    if runtime()?.get_task(id).is_none() {
        return Err(ApiError::not_found("任务不存在"));
    }
    let db = state
        .db
        .as_ref()
        .ok_or_else(|| ApiError::internal("状态数据库未启用"))?;
    let runs = db
        .list_sync_runs(&id.to_string(), limit.clamp(1, 200))
        .map_err(|e| ApiError::internal(format!("读取同步运行历史失败：{e}")))?;
    Ok(SyncRunList { runs })
}

/// `POST /api/sync/tasks/run`：立即手动运行一次；正在运行时 409。
pub async fn run_now(state: &Arc<AppState>, req: IdRequest) -> ApiResult<TaskIdResult> {
    let id = utils::parse_uuid(&req.id)?;
    let transfer = run::trigger_run(Arc::clone(state), id, model::RunTrigger::Manual)
        .await
        .map_err(|e| match e {
            run::TriggerError::Missing => ApiError::not_found("任务不存在"),
            run::TriggerError::Conflict => ApiError::conflict("任务正在运行"),
        })?;
    Ok(TaskIdResult {
        task_id: transfer.id.to_string(),
    })
}

/// `POST /api/sync/tasks/preview`：只读扫描（不动两端），返回 plan_id 与动作列表。
pub async fn preview(state: &Arc<AppState>, req: IdRequest) -> ApiResult<SyncPlan> {
    let rt = runtime()?;
    let id = utils::parse_uuid(&req.id)?;
    let task = rt
        .get_task(id)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    let (plan_id, actions) = run::build_preview(Arc::clone(state), &task).await?;
    Ok(SyncPlan {
        plan_id: plan_id.to_string(),
        actions,
    })
}

/// `POST /api/sync/tasks/execute`：执行该任务此前预览的计划，结果记入 last_run。
pub async fn execute(state: &Arc<AppState>, dto: ExecuteRequest) -> ApiResult<TaskIdResult> {
    let id = utils::parse_uuid(&dto.id)?;
    let plan_id =
        Uuid::parse_str(dto.plan_id.trim()).map_err(|_| ApiError::bad_request("无效的 plan_id"))?;
    let transfer = run::execute_preview(Arc::clone(state), id, plan_id).await?;
    Ok(TaskIdResult {
        task_id: transfer.id.to_string(),
    })
}
