//! 本地 ↔ 云端单向同步：先生成计划，再后台执行。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
// 库的 `SyncPlan` 是扫描产物；本模块的响应类型 `SyncPlan` 与它同名，导入时改名区分。
use cloud139::sync::{SyncEndpoint, SyncOptions, SyncPlan as LibSyncPlan, SyncRequest};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::schema::base::TaskIdResult;
use crate::schema::sync::*;
use crate::state::AppState;
use crate::transfer::{Transfer, TransferKind, TransferStatus};

/// 存入 AppState 的同步计划及展示信息（库的 `SyncPlan` 不可 Clone，执行时取走）。
pub struct StoredSyncPlan {
    pub plan: LibSyncPlan,
    pub name: String,
    pub target: String,
}

/// `POST /api/sync/plan`：扫描差异并生成计划，返回 plan_id 与动作列表。
pub async fn plan(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SyncPlanRequest>,
) -> ApiResult<Json<SyncPlan>> {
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
    Ok(Json(SyncPlan {
        plan_id: id.to_string(),
        actions,
    }))
}

/// `POST /api/sync/execute`：后台执行已生成的计划，SSE 推送进度。
pub async fn execute(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<SyncExecuteRequest>,
) -> ApiResult<Json<TaskIdResult>> {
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
    Ok(Json(TaskIdResult {
        task_id: transfer.id.to_string(),
    }))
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

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // POST /api/sync/plan：扫描差异并生成计划
    c.request::<SyncPlanRequest>("POST /api/sync/plan");
    c.response::<SyncPlan>("POST /api/sync/plan");
    // POST /api/sync/execute：后台执行已生成的计划
    c.request::<SyncExecuteRequest>("POST /api/sync/execute");
    c.response::<TaskIdResult>("POST /api/sync/execute");
}

#[cfg(test)]
mod tests {
    use cloud139::sync::ChangeKind;
    use serde_json::json;

    use super::*;

    /// `SyncChange` 的取值（旧 `change_str` 的字面量）。
    #[test]
    fn sync_change_values_are_locked() {
        assert_eq!(serde_json::to_value(SyncChange::New).unwrap(), json!("new"));
        assert_eq!(
            serde_json::to_value(SyncChange::Changed).unwrap(),
            json!("changed")
        );
        assert_eq!(
            serde_json::to_value(SyncChange::Verify).unwrap(),
            json!("verify")
        );
    }

    /// 库的 `ChangeKind` → `SyncChange` 的映射与旧 `change_str` 一致
    /// （ChangeKind 的变体可在外部构造；non_exhaustive 的兜底分支无法构出样本）。
    #[test]
    fn change_kind_mapping_matches_old_change_str() {
        assert_eq!(SyncChange::from(ChangeKind::New), SyncChange::New);
        assert_eq!(
            SyncChange::from(ChangeKind::SizeOrTime),
            SyncChange::Changed
        );
        assert_eq!(SyncChange::from(ChangeKind::Verify), SyncChange::Verify);
    }

    /// `SyncTarget` 的取值与库的映射（旧 `target_str` 的字面量）。
    #[test]
    fn sync_target_values_are_locked() {
        assert_eq!(
            serde_json::to_value(SyncTarget::Local).unwrap(),
            json!("local")
        );
        assert_eq!(
            serde_json::to_value(SyncTarget::Cloud).unwrap(),
            json!("cloud")
        );
        assert_eq!(
            SyncTarget::from(cloud139::sync::SyncTarget::Local),
            SyncTarget::Local
        );
        assert_eq!(
            SyncTarget::from(cloud139::sync::SyncTarget::Cloud),
            SyncTarget::Cloud
        );
    }

    /// 每种动作的序列化形态与旧 `action_to_json` 的 `json!` 字面量完全一致。
    /// 库的 `SyncAction` 变体标了 `#[non_exhaustive]` 且没有公开的构造入口，
    /// 外部 crate 造不出样本，因此这里直接构造本端枚举；库动作 → 枚举的
    /// 字段映射由 `From` 的编译期解构保证（`SyncChange` / `SyncTarget` 的
    /// 映射另有上面对照测试）。
    #[test]
    fn sync_plan_action_shapes_are_locked() {
        let cases = [
            (
                SyncPlanAction::Upload {
                    path: "照片/IMG_0001.jpg".into(),
                    size: 2048,
                    change: SyncChange::New,
                },
                json!({
                    "action": "upload",
                    "path": "照片/IMG_0001.jpg",
                    "size": 2048,
                    "change": "new",
                }),
            ),
            (
                SyncPlanAction::Download {
                    path: "文档/report.pdf".into(),
                    size: 9,
                    change: SyncChange::Changed,
                },
                json!({
                    "action": "download",
                    "path": "文档/report.pdf",
                    "size": 9,
                    "change": "changed",
                }),
            ),
            (
                SyncPlanAction::CreateDir {
                    path: "备份".into(),
                    target: SyncTarget::Local,
                },
                json!({"action": "create_dir", "path": "备份", "target": "local"}),
            ),
            (
                SyncPlanAction::Delete {
                    path: "过期/旧文件.log".into(),
                    target: SyncTarget::Cloud,
                },
                json!({"action": "delete", "path": "过期/旧文件.log", "target": "cloud"}),
            ),
            (
                SyncPlanAction::Skip {
                    path: "一致.txt".into(),
                },
                json!({"action": "skip", "path": "一致.txt"}),
            ),
            (
                SyncPlanAction::Conflict {
                    path: "冲突.bin".into(),
                    reason: "两侧都是目录".into(),
                },
                json!({"action": "conflict", "path": "冲突.bin", "reason": "两侧都是目录"}),
            ),
            (SyncPlanAction::Unknown, json!({"action": "unknown"})),
        ];
        for (action, expected) in cases {
            assert_eq!(
                serde_json::to_value(&action).unwrap(),
                expected,
                "动作形态不一致：{action:?}"
            );
        }
    }

    /// verify 形态补充锁死（change 的第三个值只在上面的枚举级测试出现过）。
    #[test]
    fn sync_plan_action_verify_change_shape_is_locked() {
        let action = SyncPlanAction::Download {
            path: "校验/iso.img".into(),
            size: 1,
            change: SyncChange::Verify,
        };
        assert_eq!(
            serde_json::to_value(&action).unwrap(),
            json!({
                "action": "download",
                "path": "校验/iso.img",
                "size": 1,
                "change": "verify",
            })
        );
    }

    /// `SyncPlan` 响应的顶层形态（旧 plan 接口的 `json!` 字面量）。
    #[test]
    fn sync_plan_response_shape_is_locked() {
        let plan = SyncPlan {
            plan_id: "019876ea-9".into(),
            actions: vec![SyncPlanAction::Skip {
                path: "一致.txt".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&plan).unwrap(),
            json!({
                "plan_id": "019876ea-9",
                "actions": [{"action": "skip", "path": "一致.txt"}],
            })
        );
    }
}
