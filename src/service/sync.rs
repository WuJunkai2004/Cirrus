//! `sync` 域业务逻辑：本地 ↔ 云端单向同步的「生成计划 → 后台执行」。
//!
//! 不依赖 axum。库 future 的 Send 推断受 rustc #102472 影响，与全仓一致经
//! [`AppState::blocking`] 桥接。

use std::sync::Arc;

// 库的 `SyncPlan` 是扫描产物；本模块的响应类型 `SyncPlan` 与它同名，导入时改名区分。
use cloud139::sync::{SyncEndpoint, SyncOptions, SyncPlan as LibSyncPlan, SyncRequest};
use uuid::Uuid;

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::core::transfer::{Transfer, TransferKind, TransferStatus};
use crate::schema::base::TaskIdResult;
use crate::schema::sync::*;

/// 存入 AppState 的同步计划及展示信息（库的 `SyncPlan` 不可 Clone，执行时取走）。
pub struct StoredSyncPlan {
    pub plan: LibSyncPlan,
    pub name: String,
    pub target: String,
}

/// `POST /api/sync/plan`：扫描差异并生成计划，返回 plan_id 与动作列表。
pub async fn plan(state: &Arc<AppState>, dto: SyncPlanRequest) -> ApiResult<SyncPlan> {
    let client = state.client().await?;
    let source = to_endpoint(&dto.source)?;
    let dest = to_endpoint(&dto.dest)?;

    let mut options = SyncOptions::default();
    options.recursive = dto.options.recursive;
    options.exclude = dto.options.exclude.clone();
    options.dry_run = dto.options.dry_run;
    options.delete = dto.options.delete;
    options.verify = dto.options.verify;
    options.jobs = dto
        .options
        .jobs
        .unwrap_or(cloud139::sync::MAX_JOBS)
        .clamp(1, cloud139::sync::MAX_JOBS);
    if options.verify {
        options.jobs = 1;
    }

    let request = SyncRequest::new(source, dest, options)?;
    // 库 future 的 Send 推断受 rustc #102472 影响，与其他端点一样经阻塞线程桥接。
    let client = Arc::clone(&client);
    let plan = state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().plan_sync(request))
        })
        .await??;
    let name = format!("同步 {} → {}", dto.source.path.trim(), dto.dest.path.trim());
    let actions: Vec<SyncPlanAction> = plan.actions().iter().map(SyncPlanAction::from).collect();
    let id = Uuid::new_v4();
    state.sync_plans.lock().unwrap().insert(
        id,
        StoredSyncPlan {
            plan,
            name,
            target: format!("{} → {}", dto.source.path.trim(), dto.dest.path.trim()),
        },
    );
    Ok(SyncPlan {
        plan_id: id.to_string(),
        actions,
    })
}

/// `POST /api/sync/execute`：后台执行已生成的计划，SSE 推送进度。
pub async fn execute(state: &Arc<AppState>, dto: SyncExecuteRequest) -> ApiResult<TaskIdResult> {
    let id =
        Uuid::parse_str(dto.plan_id.trim()).map_err(|_| ApiError::not_found("无效的 plan_id"))?;
    let stored = state
        .sync_plans
        .lock()
        .unwrap()
        .remove(&id)
        .ok_or_else(|| ApiError::not_found("计划不存在或已执行"))?;
    let transfer = state.register_transfer(TransferKind::Sync, stored.name, stored.target);

    let task_transfer = Arc::clone(&transfer);
    let task = sync_task(Arc::clone(state), task_transfer, stored.plan);
    let handle = tokio::spawn(task);
    transfer.attach_handle(handle);
    Ok(TaskIdResult {
        task_id: transfer.id.to_string(),
    })
}

/// 同步执行的后台任务体（库 future 的 Send 推断受 rustc #102472 影响，
/// 传输链路统一放入阻塞线程 + `block_on` 执行以绕过）。
async fn sync_task(state: Arc<AppState>, transfer: Arc<Transfer>, plan: LibSyncPlan) {
    transfer.set_status(TransferStatus::Running, None);
    state.emit_transfer(&transfer, true);
    let result = {
        let state = Arc::clone(&state);
        let transfer = Arc::clone(&transfer);
        match tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(execute_plan(state, transfer, plan))
        })
        .await
        {
            Ok(inner) => inner,
            Err(e) => Err(ApiError::internal(format!("任务线程异常：{e}"))),
        }
    };
    transfer.complete(result.map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
}

async fn execute_plan(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    plan: LibSyncPlan,
) -> Result<(), ApiError> {
    // 先触发一次凭据续期（副作用：持久化新凭据、重建共享客户端）；
    // 计划内绑定的凭据快照无法替换，但提前 7 天的续期阈值通常保证了
    // 旧 token 在执行时依然有效。
    let _ = state.fresh_config().await?;
    let make = {
        let st = Arc::clone(&state);
        move |rel_path: &str, size: u64| st.make_progress(&transfer, rel_path, size)
    };
    let outcome = plan
        .execute_with_progress(Some(&make))
        .await
        .map_err(ApiError::from)?;
    // 同步可能增删改任意目录，整体清空列表缓存（含部分失败的情形）。
    state.list_cache.clear();
    let failed = outcome.failed();
    if failed > 0 {
        return Err(ApiError::partial(format!("同步完成，但有 {failed} 项失败")));
    }
    Ok(())
}

fn to_endpoint(dto: &EndpointRequest) -> Result<SyncEndpoint, ApiError> {
    let path = dto.path.trim();
    if path.is_empty() {
        return Err(ApiError::bad_request("端点 path 不能为空"));
    }
    match dto.kind {
        EndpointKindRequest::Local => Ok(SyncEndpoint::Local(path.into())),
        EndpointKindRequest::Cloud => Ok(SyncEndpoint::Cloud(path.to_string())),
    }
}

#[cfg(test)]
#[path = "../../test/service/sync.rs"]
mod tests;
