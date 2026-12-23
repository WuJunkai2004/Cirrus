//! 本地 ↔ 云端单向同步：先生成计划，再后台执行。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use cloud139::sync::{ChangeKind, SyncEndpoint, SyncOptions, SyncPlan, SyncRequest, SyncTarget};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::transfer::{Transfer, TransferKind, TransferStatus};

/// 存入 AppState 的同步计划及展示信息（`SyncPlan` 不可 Clone，执行时取走）。
pub struct StoredSyncPlan {
    pub plan: SyncPlan,
    pub name: String,
    pub target: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EndpointKindDto {
    Local,
    Cloud,
}

#[derive(Deserialize)]
pub struct EndpointDto {
    #[serde(rename = "type")]
    pub kind: EndpointKindDto,
    pub path: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SyncOptionsDto {
    pub recursive: bool,
    pub exclude: Vec<String>,
    pub dry_run: bool,
    pub jobs: Option<usize>,
    pub delete: bool,
    pub verify: bool,
}

#[derive(Deserialize)]
pub struct SyncPlanDto {
    pub source: EndpointDto,
    pub dest: EndpointDto,
    #[serde(default)]
    pub options: SyncOptionsDto,
}

/// `POST /api/sync/plan`：扫描差异并生成计划，返回 plan_id 与动作列表。
pub async fn plan(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SyncPlanDto>,
) -> ApiResult<Json<Value>> {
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
    let actions: Vec<Value> = plan.actions().iter().map(action_to_json).collect();
    let id = Uuid::new_v4();
    state.sync_plans.lock().unwrap().insert(
        id,
        StoredSyncPlan {
            plan,
            name,
            target: format!("{} → {}", dto.source.path.trim(), dto.dest.path.trim()),
        },
    );
    Ok(Json(json!({"plan_id": id.to_string(), "actions": actions})))
}

#[derive(Deserialize)]
pub struct SyncExecuteDto {
    pub plan_id: String,
}

/// `POST /api/sync/execute`：后台执行已生成的计划，SSE 推送进度。
pub async fn execute(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SyncExecuteDto>,
) -> ApiResult<Json<Value>> {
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
    let task = sync_task(Arc::clone(&state), task_transfer, stored.plan);
    let handle = tokio::spawn(task);
    transfer.attach_handle(handle);
    Ok(Json(json!({"task_id": transfer.id.to_string()})))
}

/// 同步执行的后台任务体（库 future 的 Send 推断受 rustc #102472 影响，
/// 传输链路统一放入阻塞线程 + `block_on` 执行以绕过）。
async fn sync_task(state: Arc<AppState>, transfer: Arc<Transfer>, plan: SyncPlan) {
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
    plan: SyncPlan,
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

fn to_endpoint(dto: &EndpointDto) -> Result<SyncEndpoint, ApiError> {
    let path = dto.path.trim();
    if path.is_empty() {
        return Err(ApiError::bad_request("端点 path 不能为空"));
    }
    match dto.kind {
        EndpointKindDto::Local => Ok(SyncEndpoint::Local(path.into())),
        EndpointKindDto::Cloud => Ok(SyncEndpoint::Cloud(path.to_string())),
    }
}

/// 把库的 `SyncAction` 转成稳定的 JSON 描述（同步任务的预览复用同一形状）。
pub(crate) fn action_to_json(action: &cloud139::sync::SyncAction) -> Value {
    use cloud139::sync::SyncAction as A;
    match action {
        A::Upload {
            rel_path,
            size,
            change,
            ..
        } => json!({
            "action": "upload",
            "path": rel_path,
            "size": size,
            "change": change_str(*change),
        }),
        A::Download {
            rel_path,
            size,
            change,
            ..
        } => json!({
            "action": "download",
            "path": rel_path,
            "size": size,
            "change": change_str(*change),
        }),
        A::CreateDir {
            rel_path, target, ..
        } => json!({
            "action": "create_dir",
            "path": rel_path,
            "target": target_str(*target),
        }),
        A::Delete {
            rel_path, target, ..
        } => json!({
            "action": "delete",
            "path": rel_path,
            "target": target_str(*target),
        }),
        // SyncAction 的变体标了 non_exhaustive，解构一律带 `..` 留出扩展字段。
        A::Skip { rel_path, .. } => json!({"action": "skip", "path": rel_path}),
        A::Conflict {
            rel_path, reason, ..
        } => json!({
            "action": "conflict",
            "path": rel_path,
            "reason": reason,
        }),
        // 变体标了 non_exhaustive，跨 crate 匹配要留兜底。
        _ => json!({"action": "unknown"}),
    }
}

fn change_str(change: ChangeKind) -> &'static str {
    match change {
        ChangeKind::New => "new",
        ChangeKind::SizeOrTime => "changed",
        ChangeKind::Verify => "verify",
        // ChangeKind 标了 non_exhaustive，跨 crate 匹配要留兜底。
        _ => "changed",
    }
}

fn target_str(target: SyncTarget) -> &'static str {
    match target {
        SyncTarget::Local => "local",
        SyncTarget::Cloud => "cloud",
    }
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(_c: &mut crate::api::contract::Contract) {}
