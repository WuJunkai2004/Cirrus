//! 本地 ↔ 云端单向同步：先生成计划，再后台执行。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
// 库的 `SyncPlan` 是扫描产物；本模块的响应类型 `SyncPlan` 与它同名，导入时改名区分。
use cloud139::sync::{ChangeKind, SyncEndpoint, SyncOptions, SyncPlan as LibSyncPlan, SyncRequest};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::dto::TaskIdResult;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::transfer::{Transfer, TransferKind, TransferStatus};

/// 存入 AppState 的同步计划及展示信息（库的 `SyncPlan` 不可 Clone，执行时取走）。
pub struct StoredSyncPlan {
    pub plan: LibSyncPlan,
    pub name: String,
    pub target: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EndpointKindRequest {
    Local,
    Cloud,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct EndpointRequest {
    #[serde(rename = "type")]
    pub kind: EndpointKindRequest,
    /// 本机目录或云端目录的路径（按 `type`）。
    pub path: String,
}

/// 同步选项（`SyncPlanRequest.options`），全部可省略。
#[derive(Deserialize, Default, schemars::JsonSchema)]
#[serde(default)]
pub struct SyncOptionsRequest {
    /// 连子目录一起同步；缺省 false。
    pub recursive: bool,
    /// 不同步的相对路径模式（如 `*.tmp`）。
    pub exclude: Vec<String>,
    /// 执行这份计划时只列出动作、不实际传输；缺省 false。
    pub dry_run: bool,
    /// 同时传输的文件数（1 ~ 32）；省略按 32，启用 `verify` 时固定为 1。
    pub jobs: Option<usize>,
    /// 删除目标端里来源端没有的条目；缺省 false。
    pub delete: bool,
    /// 比对并修复目标端的文件内容，仅支持本地 → 云端；缺省 false。
    pub verify: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SyncPlanRequest {
    pub source: EndpointRequest,
    pub dest: EndpointRequest,
    #[serde(default)]
    pub options: SyncOptionsRequest,
}

/// 同步动作计划传输的原因（`new` / `changed` / `verify`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SyncChange {
    /// 目标端缺少该文件。
    New,
    /// 文件大小或修改时间有差异。
    Changed,
    /// 需要校验内容。
    Verify,
}

impl From<ChangeKind> for SyncChange {
    fn from(change: ChangeKind) -> Self {
        match change {
            ChangeKind::New => Self::New,
            ChangeKind::Verify => Self::Verify,
            // ChangeKind 标了 non_exhaustive，跨 crate 匹配要留兜底：其余一律按 changed 处理。
            _ => Self::Changed,
        }
    }
}

/// 同步动作作用的一端（`local` / `cloud`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SyncTarget {
    /// 本地文件系统。
    Local,
    /// 云端个人空间。
    Cloud,
}

impl From<cloud139::sync::SyncTarget> for SyncTarget {
    fn from(target: cloud139::sync::SyncTarget) -> Self {
        match target {
            cloud139::sync::SyncTarget::Local => Self::Local,
            cloud139::sync::SyncTarget::Cloud => Self::Cloud,
        }
    }
}

/// 同步计划里的一条动作（`POST /api/sync/plan`、`POST /api/sync/tasks/{id}/preview`
/// 响应 `actions` 的元素，`action` 字段判别类型）。
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SyncPlanAction {
    /// 上传本地文件到云端。
    Upload {
        /// 相对同步根目录的路径。
        path: String,
        /// 源文件字节数。
        size: u64,
        /// 计划传输的原因。
        change: SyncChange,
    },
    /// 从云端下载文件到本地。
    Download {
        /// 相对同步根目录的路径。
        path: String,
        /// 源文件字节数。
        size: u64,
        /// 计划传输的原因。
        change: SyncChange,
    },
    /// 创建目录。
    CreateDir {
        /// 相对同步根目录的路径。
        path: String,
        /// 在哪一端创建。
        target: SyncTarget,
    },
    /// 删除目标端的多余条目。
    Delete {
        /// 相对同步根目录的路径。
        path: String,
        /// 删除哪一端的条目。
        target: SyncTarget,
    },
    /// 无需更改。
    Skip {
        /// 相对同步根目录的路径。
        path: String,
    },
    /// 两侧条目冲突，无法自动处理。
    Conflict {
        /// 相对同步根目录的路径。
        path: String,
        /// 冲突说明。
        reason: String,
    },
    /// 未知动作（库新增本端不认识的变体时的兜底）。
    Unknown,
}

impl From<&cloud139::sync::SyncAction> for SyncPlanAction {
    fn from(action: &cloud139::sync::SyncAction) -> Self {
        use cloud139::sync::SyncAction as A;
        match action {
            A::Upload {
                rel_path,
                size,
                change,
                ..
            } => Self::Upload {
                path: rel_path.clone(),
                size: *size,
                change: SyncChange::from(*change),
            },
            A::Download {
                rel_path,
                size,
                change,
                ..
            } => Self::Download {
                path: rel_path.clone(),
                size: *size,
                change: SyncChange::from(*change),
            },
            A::CreateDir {
                rel_path, target, ..
            } => Self::CreateDir {
                path: rel_path.clone(),
                target: SyncTarget::from(*target),
            },
            A::Delete {
                rel_path, target, ..
            } => Self::Delete {
                path: rel_path.clone(),
                target: SyncTarget::from(*target),
            },
            // SyncAction 的变体标了 non_exhaustive，解构一律带 `..` 留出扩展字段。
            A::Skip { rel_path, .. } => Self::Skip {
                path: rel_path.clone(),
            },
            A::Conflict {
                rel_path, reason, ..
            } => Self::Conflict {
                path: rel_path.clone(),
                reason: reason.to_string(),
            },
            // 变体标了 non_exhaustive，跨 crate 匹配要留兜底。
            _ => Self::Unknown,
        }
    }
}

/// `POST /api/sync/plan`、`POST /api/sync/tasks/{id}/preview` 的响应：同步计划。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SyncPlan {
    /// 交给 `POST /api/sync/execute`（或 `POST /api/sync/tasks/{id}/execute`）执行的计划 id。
    pub plan_id: String,
    /// 计划包含的动作。
    pub actions: Vec<SyncPlanAction>,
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

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SyncExecuteRequest {
    pub plan_id: String,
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
