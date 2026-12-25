//! 一次同步运行的执行链路：安全护栏 → 生成 / 复用计划 → 后台执行 → 结果落盘。
//!
//! 护栏（判定逻辑 [`precheck`] 为纯函数并配脱网单测）：
//! 1. 自动触发（schedule / watch）永不删除；
//! 2. delete 时来源端为空 → 整次运行记 skipped，不生成也不执行任何删除；
//!    来源查询失败同样不出手（宁可不删）；
//! 3. upload 方向本地目录不存在 → failed，不调用任何云端接口；
//! 5. 自动触发未登录 → skipped，调度器照常推进 next_run，无重试风暴。

use std::path::Path;
use std::sync::Arc;

use cloud139::sync::{SyncAction, SyncEndpoint, SyncOptions, SyncOutcome, SyncPlan, SyncRequest};
use uuid::Uuid;

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::core::transfer::{Transfer, TransferKind, TransferStatus};
use crate::schema::sync::SyncPlanAction;
use crate::service::sync::StoredSyncPlan;
use crate::utils;

use super::model::{self, RunStatus, RunTrigger, SyncDirection, SyncRunSummary, SyncTaskDef};
use super::store;

/// 触发运行的失败原因：任务不存在（可能已删除）或已在运行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerError {
    Missing,
    Conflict,
}

/// 运行前置检查的决策。
#[derive(Debug, Clone, PartialEq, Eq)]
enum PreCheck {
    /// 继续执行；`delete` 为本次生效的删除开关（护栏 1：仅手动运行可为 true）。
    Proceed { delete: bool },
    /// 整次运行记 skipped（原因），不做任何云端写操作。
    Skip(String),
    /// 整次运行记 failed（原因）。
    Fail(String),
}

/// 执行该任务此前预览生成的计划（execute 接口路径）。
struct PremadePlan {
    plan: SyncPlan,
    /// 生成计划时使用的 delete 选项：true 表示计划里可能含删除动作。
    delete: bool,
}

/// 启动一次运行：注册传输任务、原子标记运行态并 spawn 运行体。
/// 同一任务同时只允许一次运行；自动触发方把 `Conflict` 当跳过处理。
pub async fn trigger_run(
    state: Arc<AppState>,
    task_id: Uuid,
    trigger: RunTrigger,
) -> Result<Arc<Transfer>, TriggerError> {
    let rt = store::runtime().ok_or(TriggerError::Missing)?;
    let task = rt.get_task(task_id).ok_or(TriggerError::Missing)?;
    start_run_inner(state, task_id, task.def, trigger, None).await
}

/// `POST /{id}/execute`：执行该任务此前预览的计划，结果记入 last_run。
pub async fn execute_preview(
    state: Arc<AppState>,
    task_id: Uuid,
    plan_id: Uuid,
) -> ApiResult<Arc<Transfer>> {
    let rt = store::runtime().ok_or_else(|| ApiError::not_found("任务不存在"))?;
    let task = rt
        .get_task(task_id)
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    if rt.is_running(task_id) {
        return Err(ApiError::conflict("任务正在运行"));
    }
    let preview = rt
        .take_preview(plan_id, task_id)
        .ok_or_else(|| ApiError::bad_request("计划不存在、已执行或不属于该任务"))?;
    let stored = state
        .sync_plans
        .lock()
        .unwrap()
        .remove(&plan_id)
        .ok_or_else(|| ApiError::not_found("计划不存在或已执行"))?;
    start_run_inner(
        state,
        task_id,
        task.def,
        RunTrigger::Manual,
        Some(PremadePlan {
            plan: stored.plan,
            delete: preview.delete,
        }),
    )
    .await
    .map_err(|e| match e {
        TriggerError::Missing => ApiError::not_found("任务不存在"),
        TriggerError::Conflict => ApiError::conflict("任务正在运行"),
    })
}

async fn start_run_inner(
    state: Arc<AppState>,
    task_id: Uuid,
    def: SyncTaskDef,
    trigger: RunTrigger,
    premade: Option<PremadePlan>,
) -> Result<Arc<Transfer>, TriggerError> {
    let rt = store::runtime().ok_or(TriggerError::Missing)?;
    let transfer = state.register_transfer(TransferKind::Sync, def.name.clone(), target_text(&def));
    if !rt.try_mark_running(task_id, Arc::clone(&transfer)) {
        // 已在运行 / 任务刚被删除：撤回刚登记的传输任务。
        state.transfers.lock().unwrap().remove(&transfer.id);
        return Err(TriggerError::Conflict);
    }
    let handle = tokio::spawn(run_body(
        Arc::clone(&state),
        task_id,
        def,
        trigger,
        Arc::clone(&transfer),
        premade,
    ));
    // 运行体若异常退出（panic / bug），解除运行标记，避免任务永久卡在「运行中」。
    let guard_transfer = Arc::clone(&transfer);
    tokio::spawn(async move {
        if handle.await.is_err() {
            tracing::error!("同步任务「{}」的运行体异常退出", guard_transfer.name);
            guard_transfer.complete(Err("任务线程异常退出".into()));
            state.emit_transfer(&guard_transfer, true);
            if let Some(rt) = store::runtime() {
                rt.clear_running(task_id);
            }
        }
    });
    Ok(transfer)
}

/// 运行前置检查（纯逻辑，脱网单测锁定护栏 1 / 2 / 3 / 5 的组合行为）。
///
/// `delete_requested` 是本次想用的 delete（fresh 路径 = 任务定义；
/// premade 计划路径 = 生成计划时的标记）。`source_count` 只在需要删除时
/// 由调用方查询传入（upload 数本地文件；download 查云端首层）。
fn precheck(
    direction: SyncDirection,
    local_dir: &str,
    trigger: RunTrigger,
    delete_requested: bool,
    logged_in: bool,
    local_dir_exists: bool,
    source_count: Option<Result<usize, String>>,
) -> PreCheck {
    let manual = trigger == RunTrigger::Manual;
    // 护栏 3：upload 本地目录不存在 → failed，不调用任何云端接口。
    if direction == SyncDirection::Upload && !local_dir_exists {
        return PreCheck::Fail(format!("本地目录不存在：{local_dir}"));
    }
    // 护栏 5：自动触发未登录 → skipped（不重试风暴）。
    if !manual && !logged_in {
        return PreCheck::Skip("未登录".into());
    }
    // 护栏 1：delete 仅手动运行生效。
    let delete = manual && delete_requested;
    if delete {
        // 护栏 2：来源为空 / 无法确认来源非空时绝不出手删除。
        match source_count {
            Some(Ok(0)) => return PreCheck::Skip("来源目录为空，已跳过删除".into()),
            Some(Err(e)) => return PreCheck::Fail(format!("无法确认来源目录内容：{e}")),
            _ => {}
        }
    }
    PreCheck::Proceed { delete }
}

/// 运行体：前置检查 → 取得计划（fresh 生成 / execute 复用预览）→ 执行 → 记录结果。
/// 所有路径都把传输任务置为终态；任务被删除后结果不再记录。
async fn run_body(
    state: Arc<AppState>,
    task_id: Uuid,
    def: SyncTaskDef,
    trigger: RunTrigger,
    transfer: Arc<Transfer>,
    premade: Option<PremadePlan>,
) {
    transfer.set_status(TransferStatus::Running, None);
    state.emit_transfer(&transfer, true);

    let manual = trigger == RunTrigger::Manual;
    let delete_requested = match &premade {
        Some(p) => p.delete,
        None => def.delete,
    };
    // 来源计数只在需要删除时查询（护栏 2）：upload 数本地文件；download 查云端首层。
    // upload 目录不存在时计数走本地 fs（Err），不涉及云端调用（护栏 3）。
    let source_count = if manual && delete_requested {
        Some(source_file_count(&state, &def).await)
    } else {
        None
    };
    let decision = precheck(
        def.direction,
        &def.local_dir,
        trigger,
        delete_requested,
        state.logged_in(),
        Path::new(&def.local_dir).is_dir(),
        source_count,
    );
    let delete = match decision {
        PreCheck::Skip(message) => {
            finish(
                &state,
                task_id,
                &transfer,
                trigger,
                RunResult::skipped(&message),
            );
            return;
        }
        PreCheck::Fail(message) => {
            finish(
                &state,
                task_id,
                &transfer,
                trigger,
                RunResult::failed(message),
            );
            return;
        }
        PreCheck::Proceed { delete } => delete,
    };

    // 取得计划：execute 路径复用预览计划；run 路径现扫描生成。
    let plan = match premade.map(|p| p.plan) {
        Some(plan) => plan,
        None => match generate_plan(&state, &def, delete).await {
            Ok(plan) => plan,
            Err(e) => {
                finish(
                    &state,
                    task_id,
                    &transfer,
                    trigger,
                    RunResult::failed(e.message),
                );
                return;
            }
        },
    };
    // 前端展示计数按计划动作条数统计（普通同步返回的 Summary 只有 transferred
    // 总数、无方向区分；Report 路径没有 Summary 可用，故统一取自计划动作，
    // 目录创建与冲突不计）。failed 计数执行后从 SyncOutcome 另取。
    let counts = ActionCounts::of(plan.actions());

    // 库 future 的 Send 推断受 rustc #102472 影响：与其他传输一样
    // 放入阻塞线程 + block_on 执行（与 api/sync.rs 的套路一致）。
    let outcome = {
        let state = Arc::clone(&state);
        let transfer = Arc::clone(&transfer);
        match tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(execute_core(state, transfer, plan))
        })
        .await
        {
            Ok(inner) => inner,
            Err(e) => Err(ApiError::internal(format!("任务线程异常：{e}"))),
        }
    };
    // 同步可能增删改任意目录：无论成败整体清空列表缓存。
    state.list_cache.clear();

    let result = match outcome {
        Err(e) => RunResult::failed(e.message),
        Ok(outcome) => {
            // failed 计数从 SyncOutcome 取（Summary.failed 或 Report.failures.len()）。
            let failed = u64::try_from(outcome.failed()).unwrap_or(u64::MAX);
            if failed > 0 {
                RunResult {
                    status: RunStatus::Partial,
                    message: Some(format!("同步完成，但有 {failed} 项失败")),
                    counts,
                    failed,
                }
            } else {
                RunResult {
                    status: RunStatus::Ok,
                    message: None,
                    counts,
                    failed: 0,
                }
            }
        }
    };
    finish(&state, task_id, &transfer, trigger, result);
}

/// 一次运行收尾所需的结果描述。
struct RunResult {
    status: RunStatus,
    message: Option<String>,
    counts: ActionCounts,
    failed: u64,
}

impl RunResult {
    fn skipped(message: &str) -> Self {
        Self {
            status: RunStatus::Skipped,
            message: Some(message.into()),
            counts: ActionCounts::default(),
            failed: 0,
        }
    }

    fn failed(message: String) -> Self {
        Self {
            status: RunStatus::Failed,
            message: Some(message),
            counts: ActionCounts::default(),
            failed: 0,
        }
    }
}

/// 前端展示计数（按计划动作条数统计；目录创建与冲突不计）。
#[derive(Default)]
struct ActionCounts {
    uploaded: u64,
    downloaded: u64,
    deleted: u64,
    skipped: u64,
}

impl ActionCounts {
    fn of(actions: &[SyncAction]) -> Self {
        let mut counts = Self::default();
        for action in actions {
            match action {
                SyncAction::Upload { .. } => counts.uploaded += 1,
                SyncAction::Download { .. } => counts.downloaded += 1,
                SyncAction::Delete { .. } => counts.deleted += 1,
                SyncAction::Skip { .. } => counts.skipped += 1,
                SyncAction::CreateDir { .. } | SyncAction::Conflict { .. } => {}
                // 变体标了 non_exhaustive，跨 crate 匹配要留兜底。
                _ => {}
            }
        }
        counts
    }
}

/// 收尾：置传输任务终态、写回 last_run / last_error 并落盘。
fn finish(
    state: &Arc<AppState>,
    task_id: Uuid,
    transfer: &Arc<Transfer>,
    trigger: RunTrigger,
    result: RunResult,
) {
    let rt = store::runtime();
    // last_error：成功清空；partial / failed 记原因；skipped 不算失败，保持原状。
    let last_error = match result.status {
        RunStatus::Ok => None,
        RunStatus::Partial | RunStatus::Failed => result.message.clone(),
        RunStatus::Skipped => rt
            .and_then(|rt| rt.get_task(task_id))
            .and_then(|t| t.last_error),
    };
    let summary = SyncRunSummary {
        at: model::now_iso(),
        trigger,
        status: result.status,
        message: result.message,
        uploaded: result.counts.uploaded,
        downloaded: result.counts.downloaded,
        deleted: result.counts.deleted,
        failed: result.failed,
        skipped: result.counts.skipped,
    };
    // skipped / partial / failed 在传输任务上统一表现为 failed + 原因（与一次性同步一致）。
    let transfer_result = match result.status {
        RunStatus::Ok => Ok(()),
        _ => Err(summary
            .message
            .clone()
            .unwrap_or_else(|| "同步未完成".into())),
    };
    transfer.complete(transfer_result);
    // 任务已被删除时 finish_running 返回 false，结果按约定不再记录。
    if let Some(rt) = rt {
        rt.finish_running(task_id, summary, last_error);
    }
    state.emit_transfer(transfer, true);
}

/// 任务定义 → 库的同步请求。方向映射：upload = 本地→云端，download = 云端→本地。
fn build_request(def: &SyncTaskDef, delete: bool) -> Result<SyncRequest, ApiError> {
    let (source, dest) = match def.direction {
        SyncDirection::Upload => (
            SyncEndpoint::Local(def.local_dir.clone().into()),
            SyncEndpoint::Cloud(def.cloud_dir.clone()),
        ),
        SyncDirection::Download => (
            SyncEndpoint::Cloud(def.cloud_dir.clone()),
            SyncEndpoint::Local(def.local_dir.clone().into()),
        ),
    };
    let mut options = SyncOptions::default();
    options.recursive = def.recursive;
    options.exclude = def.exclude.clone();
    options.delete = delete;
    // 任务运行不做内容校验（verify 仅支持本地→云端且必须串行）。
    options.jobs = cloud139::sync::MAX_JOBS;
    SyncRequest::new(source, dest, options).map_err(ApiError::from)
}

/// 为任务生成同步计划（run 路径）。
async fn generate_plan(
    state: &Arc<AppState>,
    def: &SyncTaskDef,
    delete: bool,
) -> Result<SyncPlan, ApiError> {
    ensure_cloud_target(state, def).await?;
    let client = state.client().await?;
    let request = build_request(def, delete)?;
    // 库 future 的 Send 推断受 rustc #102472 影响，经阻塞线程桥接（与 api/sync.rs 一致）。
    let client = Arc::clone(&client);
    let cloud_dir = def.cloud_dir.clone();
    let plan: SyncPlan = state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().plan_sync(request))
        })
        .await?
        .map_err(ApiError::from)
        // 下载方向的来源目录不存在时，库只报「文件不存在」；换成指明目录的说法。
        .map_err(|e| missing_cloud_dir(e, &cloud_dir))?;
    Ok(plan)
}

/// 上传方向的云端目标目录不存在时，库在扫描阶段直接报「文件不存在」。
/// 生成计划前先确保它存在（与手动上传的 `ensure_remote_dir` 一致）：
/// 「备份到 /备份/照片」这样的任务，第一次运行时目标目录通常还没有。
/// 云端的写操作，照例经阻塞线程 + `block_on`。
async fn ensure_cloud_target(state: &Arc<AppState>, def: &SyncTaskDef) -> ApiResult<()> {
    if def.direction != SyncDirection::Upload {
        return Ok(());
    }
    let client = state.client().await?;
    let dir = def.cloud_dir.clone();
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(utils::ensure_remote_dir(client, dir))
        })
        .await?
        .map_err(ApiError::from)
}

/// 把「文件不存在」换成带目录名的说明，其余原样返回。
fn missing_cloud_dir(e: ApiError, cloud_dir: &str) -> ApiError {
    if e.code == "not_found" {
        ApiError::not_found(format!("云端目录不存在：{cloud_dir}"))
    } else {
        e
    }
}

/// 执行计划本体（在阻塞线程 + block_on 里调用）。
async fn execute_core(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    plan: SyncPlan,
) -> Result<SyncOutcome, ApiError> {
    // 先触发一次凭据续期（副作用：持久化新凭据、重建共享客户端），
    // 与 api/sync.rs 一致：计划内绑定的凭据快照无法替换，但提前 7 天的
    // 续期阈值通常保证旧 token 在执行时依然有效。
    let _ = state.fresh_config().await?;
    let make = {
        let st = Arc::clone(&state);
        move |rel_path: &str, size: u64| st.make_progress(&transfer, rel_path, size)
    };
    let outcome = plan
        .execute_with_progress(Some(&make))
        .await
        .map_err(ApiError::from)?;
    state.list_cache.clear();
    Ok(outcome)
}

/// 护栏 2 的来源端文件计数：upload 数本地文件（递归）；download 看云端目录首层。
async fn source_file_count(state: &Arc<AppState>, def: &SyncTaskDef) -> Result<usize, String> {
    match def.direction {
        SyncDirection::Upload => {
            model::count_local_files(&def.local_dir).map_err(|e| e.to_string())
        }
        // 云端目录为空 = 首层没有任何条目；dir_items 失败时向上返回错误，宁可不删。
        SyncDirection::Download => {
            let (_, items) = state
                .dir_items(&def.cloud_dir)
                .await
                .map_err(|e| e.message)?;
            Ok(items.len())
        }
    }
}

/// `POST /{id}/preview`：只读扫描生成计划，登记归属后返回 plan_id 与动作列表。
pub async fn build_preview(
    state: Arc<AppState>,
    task: &model::SyncTask,
) -> ApiResult<(Uuid, Vec<SyncPlanAction>)> {
    // 预览按任务定义展示 delete 动作（手动语义）；执行前会复查来源非空（护栏 2）。
    let request = build_request(&task.def, task.def.delete)?;
    ensure_cloud_target(&state, &task.def).await?;
    let client = state.client().await?;
    let client = Arc::clone(&client);
    let cloud_dir = task.def.cloud_dir.clone();
    let plan: SyncPlan = state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().plan_sync(request))
        })
        .await?
        .map_err(ApiError::from)
        .map_err(|e| missing_cloud_dir(e, &cloud_dir))?;
    let actions: Vec<SyncPlanAction> = plan.actions().iter().map(SyncPlanAction::from).collect();
    let plan_id = Uuid::new_v4();
    state.sync_plans.lock().unwrap().insert(
        plan_id,
        StoredSyncPlan {
            plan,
            name: task.def.name.clone(),
            target: target_text(&task.def),
        },
    );
    if let Some(rt) = store::runtime() {
        rt.insert_preview(plan_id, task.id, task.def.delete);
    }
    Ok((plan_id, actions))
}

/// SSE / 任务列表里的传输方向描述：「本地 → 云端」或反过来。
fn target_text(def: &SyncTaskDef) -> String {
    match def.direction {
        SyncDirection::Upload => format!("{} → {}", def.local_dir, def.cloud_dir),
        SyncDirection::Download => format!("{} → {}", def.cloud_dir, def.local_dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(direction: SyncDirection) -> SyncTaskDef {
        SyncTaskDef {
            name: "t".into(),
            direction,
            local_dir: "C:/data".into(),
            cloud_dir: "/backup".into(),
            recursive: true,
            delete: true,
            exclude: Vec::new(),
            schedule: model::SyncScheduleRequest {
                kind: "manual".into(),
                minutes: None,
                time: None,
            },
            watch: false,
        }
    }

    /// 护栏 1：定时 / 监控触发一律不带删除；手动触发才生效。
    #[test]
    fn auto_trigger_never_deletes() {
        let d = def(SyncDirection::Upload);
        for trigger in [RunTrigger::Schedule, RunTrigger::Watch] {
            assert_eq!(
                precheck(
                    d.direction,
                    &d.local_dir,
                    trigger,
                    d.delete,
                    true,
                    true,
                    Some(Ok(1))
                ),
                PreCheck::Proceed { delete: false }
            );
        }
        assert_eq!(
            precheck(
                d.direction,
                &d.local_dir,
                RunTrigger::Manual,
                d.delete,
                true,
                true,
                Some(Ok(1))
            ),
            PreCheck::Proceed { delete: true }
        );
    }

    /// 护栏 2：delete 时来源为空 → skipped；来源查询失败 → failed（宁可不删）。
    #[test]
    fn delete_with_empty_or_unknown_source_never_deletes() {
        let upload = def(SyncDirection::Upload);
        let download = def(SyncDirection::Download);
        assert_eq!(
            precheck(
                upload.direction,
                &upload.local_dir,
                RunTrigger::Manual,
                true,
                true,
                true,
                Some(Ok(0))
            ),
            PreCheck::Skip("来源目录为空，已跳过删除".into())
        );
        assert_eq!(
            precheck(
                download.direction,
                &download.local_dir,
                RunTrigger::Manual,
                true,
                true,
                true,
                Some(Ok(0))
            ),
            PreCheck::Skip("来源目录为空，已跳过删除".into())
        );
        assert!(matches!(
            precheck(
                upload.direction,
                &upload.local_dir,
                RunTrigger::Manual,
                true,
                true,
                true,
                Some(Err("读取失败".into()))
            ),
            PreCheck::Fail(_)
        ));
        // 来源非空 → 正常执行（含删除）。
        assert_eq!(
            precheck(
                upload.direction,
                &upload.local_dir,
                RunTrigger::Manual,
                true,
                true,
                true,
                Some(Ok(2))
            ),
            PreCheck::Proceed { delete: true }
        );
    }

    /// 护栏 3：upload 本地目录不存在 → failed，即使计划里带删除。
    #[test]
    fn missing_local_dir_fails_before_cloud_calls() {
        let upload = def(SyncDirection::Upload);
        assert!(matches!(
            precheck(
                upload.direction,
                &upload.local_dir,
                RunTrigger::Manual,
                true,
                true,
                false,
                None
            ),
            PreCheck::Fail(_)
        ));
        // download 方向本地目标目录不存在不是拦截条件（由库按需创建）。
        assert_eq!(
            precheck(
                SyncDirection::Download,
                "D:/backup",
                RunTrigger::Manual,
                false,
                true,
                false,
                None
            ),
            PreCheck::Proceed { delete: false }
        );
    }

    /// 护栏 5：自动触发未登录 → skipped；手动运行不受此拦截（走登录错误）。
    #[test]
    fn auto_trigger_without_login_is_skipped() {
        assert_eq!(
            precheck(
                SyncDirection::Upload,
                "C:/data",
                RunTrigger::Schedule,
                false,
                false,
                true,
                None
            ),
            PreCheck::Skip("未登录".into())
        );
        assert_eq!(
            precheck(
                SyncDirection::Upload,
                "C:/data",
                RunTrigger::Watch,
                false,
                false,
                true,
                None
            ),
            PreCheck::Skip("未登录".into())
        );
        assert!(matches!(
            precheck(
                SyncDirection::Upload,
                "C:/data",
                RunTrigger::Manual,
                false,
                false,
                true,
                None
            ),
            PreCheck::Proceed { delete: false }
        ));
    }
}
