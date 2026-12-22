//! 上传：浏览器上传（multipart）与本地路径直传。
//!
//! 浏览器上传分两步（新前端）：
//! 1. [`begin`] 交清单（每个文件的相对路径与大小）。后端对着目标目录的实时列表预检：
//!    同名同大小的是上次传上去的，跳过（上传中断后重新拖入同一文件夹就续上了）；
//!    同名不同大小的是冲突，没带 `force` 就 409。然后登记任务、按清单预登记总量。
//! 2. `POST /api/upload?task=<id>`（[`stream`]）**边收边传**：一个文件字段落完盘就交给
//!    后台上传，传完即删；暂存额度（[`STAGING_BUDGET`]）用完就暂停读请求体，TCP 背压
//!    让浏览器等着。服务器磁盘上任何时刻只有额度以内的文件，不必把整个文件夹收完
//!    才开始传——40 GB 的文件夹只需要几十 MB 的空余空间。
//!
//! 不带 `task` 的 `POST /api/upload` 是旧前端（PWA 还没更新）的形态：整个请求落完
//! 临时盘再整批上传（[`legacy_multipart`]）。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Extension;
use axum::Json;
use axum::extract::multipart::{Field, MultipartError};
use axum::extract::{Multipart, RawQuery, State};
use axum::http::StatusCode;
use cloud139::{EntryKind, FileItem, UploadOptions};
use futures::stream::{self, StreamExt, TryStreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;
use uuid::Uuid;

use crate::config::Permission;
use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;
use crate::transfer::{Transfer, TransferKind, TransferStatus};
use crate::util;

/// 登记后浏览器一直没来传数据：到点作废，不留永远的 pending（与浏览器保存的待取任务同口径）。
const PENDING_TTL: Duration = Duration::from_secs(60);
/// 暂存额度：已落盘等待上传 + 正在接收的文件总大小上限，用完就暂停读请求体。
/// 单个文件比额度大时照收（否则永远等不到额度空出来），但此时不再预收下一个。
const STAGING_BUDGET: u64 = 64 * 1024 * 1024;
/// 连续这么多个文件上传失败就停：多半是云端故障 / 凭据失效，继续只是白等重试退避。
/// 单个文件失败不停整批（坏一个文件不该拖累其余几千个），所以看的是「连续」。
const MAX_CONSECUTIVE_FAILURES: usize = 10;
/// 预检时并发列目录的上限。
const PREFLIGHT_CONCURRENCY: usize = 8;

/// 单个待上传文件：临时落盘路径 + 携带的相对子路径。
struct UploadItem {
    temp: PathBuf,
    sub_path: String,
}

/// 清单里的一个文件：相对路径（即 multipart 的 `filename`）与浏览器给出的大小。
#[derive(Deserialize, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    pub name: String,
    pub size: u64,
}

#[derive(Deserialize)]
pub struct BeginUploadDto {
    pub path: String,
    #[serde(default)]
    pub force: bool,
    pub files: Vec<PlannedFile>,
}

/// [`begin`] 定下的上传计划：数据请求照它核对文件名与大小，任务只认这一份。
pub struct UploadPlan {
    pub remote_dir: String,
    pub force: bool,
    /// 要上传的条目（已去掉跳过的），保持清单顺序。
    pub files: Vec<PlannedFile>,
}

#[derive(Deserialize)]
pub struct LocalUploadDto {
    pub local_path: String,
    pub remote_dir: String,
    #[serde(default)]
    pub force: bool,
}

/// `POST /api/upload`：浏览器上传的 multipart 数据。
///
/// 带 `?task=<id>`（新前端先经 [`begin`] 登记）：边收边传，见 [`stream`]。
/// 不带：旧前端的形态——表单字段 `path`（远程目录）、`force`（可选）；其余携带
/// `filename` 的字段视为文件。`filename` 可能包含相对子路径（如 `sub/dir/a.txt`，
/// 目录拖拽上传），后端会先对父目录 `mkdir_all`，再把文件传进该父目录。
pub async fn multipart(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    RawQuery(query): RawQuery,
    multipart: Multipart,
) -> ApiResult<Json<Value>> {
    match task_of_query(query.as_deref()) {
        Some(id) => stream(state, session, util::parse_uuid(id)?, multipart).await,
        None => legacy_multipart(state, session, multipart).await,
    }
}

/// `POST /api/upload?task=<id>` 的任务 id（纯函数）：没有 `task` 参数或值为空都是 `None`。
fn task_of_query(query: Option<&str>) -> Option<&str> {
    let query = query?;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("task="))
        .filter(|value| !value.is_empty())
}

/// `POST /api/upload/begin`：浏览器上传的第一步——交清单，预检云端，登记任务。
///
/// 清单的每一项是「相对路径 + 大小」。对着目标目录的实时列表逐个判（[`classify`]）：
/// - 云端已有**同名同大小**的文件：视为上次传上去的，跳过，不让浏览器再发一遍；
/// - 同名不同大小（或云端没给大小）：冲突。没带 `force` 时 409，由前端走「覆盖」交互；
/// - 同名目录：冲突，`force` 也传不了（库直接报错），一律 409。
///
/// 没有 `web-delete` 的账号撞上任何同名条目都是 403（覆盖闸，`force` 不豁免——这条
/// 链路的 `force` 只是让云端给新文件另分配名字）；跳过的条目不碰云端，不算撞。
///
/// 有要传的条目才登记任务（按清单预登记总量，第一帧快照的总量就是整批的量）；
/// 全部跳过时 `task_id` 为 `null`。
pub async fn begin(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<BeginUploadDto>,
) -> ApiResult<Json<Value>> {
    let remote_dir = normalized_dir(&dto.path);
    session.check_path(&remote_dir)?;
    validate_manifest(&dto.files, &session)?;
    let pre = preflight(&state, &dto.files, &remote_dir, dto.force).await?;
    if let Some(path) = pre.conflict_path(true) {
        return Err(ApiError::conflict(format!("云端已有同名目录：{path}")));
    }
    if let Some(path) = pre.conflict_path(false) {
        if needs_no_overwrite_gate(&session) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                format!("云端已有同名条目：{path}，该账号不能覆盖"),
            ));
        }
        if !dto.force {
            return Err(ApiError::conflict(format!("云端已有同名文件：{path}")));
        }
    }
    let name = task_name(&pre.upload);
    let skip: Vec<&str> = pre.skip.iter().map(String::as_str).collect();
    if pre.upload.is_empty() {
        return Ok(Json(json!({"task_id": null, "name": null, "skip": skip})));
    }
    let planned = pre
        .upload
        .iter()
        .fold(0u64, |sum, file| sum.saturating_add(file.size))
        .min(i64::MAX as u64) as i64;
    let transfer = state.register_transfer_planned(
        TransferKind::Upload,
        name.clone(),
        remote_dir.clone(),
        planned,
    );
    // 登记发起的账号（本机 / 主人是 None）：任务列表与事件按发起者隔离。
    transfer.set_owner(session.account_name().map(str::to_string));
    if !pre.skip.is_empty() {
        transfer.set_note(format!("{} 项已存在，已跳过", pre.skip.len()));
    }
    // 暂存目录用任务 id 命名（排查时对得上）；登记后一直没人来传数据就作废并清掉。
    let upload_dir = state.uploads_dir.join(transfer.id.to_string());
    if let Err(e) = tokio::fs::create_dir_all(&upload_dir).await {
        let error = ApiError::from(e);
        transfer.complete(Err(format!("无法创建暂存目录：{}", error.message)));
        state.emit_transfer(&transfer, true);
        return Err(error);
    }
    transfer.register_cleanup(upload_dir.clone());
    state.upload_plans.lock().unwrap().insert(
        transfer.id,
        UploadPlan {
            remote_dir: remote_dir.clone(),
            force: dto.force,
            files: pre.upload,
        },
    );
    {
        let state = Arc::clone(&state);
        let watch = Arc::clone(&transfer);
        tokio::spawn(async move {
            tokio::time::sleep(PENDING_TTL).await;
            // 被取消的任务同样该摘掉计划：不论是否作废都清。
            state.upload_plans.lock().unwrap().remove(&watch.id);
            if watch.expire_pending() {
                discard_cleanup(&watch).await;
                state.emit_transfer(&watch, true);
            }
        });
    }
    Ok(Json(
        json!({"task_id": transfer.id.to_string(), "name": name, "skip": skip}),
    ))
}

/// 清单自检（纯函数）：非空、文件名非空、不重复；账号会话的子路径还必须是安全的
/// 相对路径——后端会按它 `mkdir_all` 出云端父目录，绝不能让它爬出目标目录。
fn validate_manifest(files: &[PlannedFile], session: &Session) -> ApiResult<()> {
    if files.is_empty() {
        return Err(ApiError::bad_request("清单里没有文件"));
    }
    let mut seen = HashSet::with_capacity(files.len());
    for file in files {
        if file.name.trim().is_empty() {
            return Err(ApiError::bad_request("清单里有空的文件名"));
        }
        if session.is_account() && !sub_path_in_scope(&file.name) {
            return Err(out_of_scope());
        }
        if !seen.insert(file.name.as_str()) {
            return Err(ApiError::bad_request(format!(
                "清单里有重复的文件：{}",
                file.name
            )));
        }
    }
    Ok(())
}

/// 目标目录：去首尾空白，空串按根目录。
fn normalized_dir(path: &str) -> String {
    let d = path.trim();
    if d.is_empty() {
        "/".to_string()
    } else {
        d.to_string()
    }
}

fn out_of_scope() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "out_of_scope", "超出账号的根文件夹")
}

/// 预检结果。
struct PreFlight {
    /// 要发出的条目（保持清单顺序）：没有同名的，加上 `force` 放行的同名文件。
    upload: Vec<PlannedFile>,
    /// 跳过的条目：云端已有同名同大小的文件。
    skip: Vec<String>,
    /// 冲突的完整云端路径与「撞上的是不是目录」。
    conflicts: Vec<(String, bool)>,
}

impl PreFlight {
    /// 第一个撞上目录（`folder = true`）或文件（`folder = false`）的云端路径。
    fn conflict_path(&self, folder: bool) -> Option<&str> {
        self.conflicts
            .iter()
            .find(|(_, is_dir)| *is_dir == folder)
            .map(|(path, _)| path.as_str())
    }
}

/// 预检（纯函数）：`existing` 是「落地目录 → 该目录的实时条目」。
/// 没有同名的照传；同名文件大小一致才算「上次传上去的」——云端没给大小的判不了，
/// 按冲突处理；同名不同大小、同名目录都是冲突。冲突要不要放行由调用方按 `conflicts`
/// 判定；同名文件在 `force` 下会照传（库让云端给新文件另分配名字），所以要进 `upload`，
/// 同名目录 `force` 也传不了，不进。
fn classify(
    files: &[PlannedFile],
    remote_dir: &str,
    existing: &HashMap<String, Vec<FileItem>>,
    force: bool,
) -> PreFlight {
    let mut pre = PreFlight {
        upload: Vec::with_capacity(files.len()),
        skip: Vec::new(),
        conflicts: Vec::new(),
    };
    for file in files {
        let dir = target_dir_of(remote_dir, &file.name);
        let name = util::basename_of(&file.name);
        let hit = existing
            .get(&dir)
            .and_then(|items| items.iter().find(|item| item.name == name));
        match hit {
            None => pre.upload.push(file.clone()),
            Some(item) if matches!(item.kind, EntryKind::Folder) => {
                pre.conflicts.push((util::join_remote(&dir, &name), true));
            }
            Some(item) if item.size == Some(file.size) => pre.skip.push(file.name.clone()),
            Some(_) => {
                pre.conflicts.push((util::join_remote(&dir, &name), false));
                if force {
                    pre.upload.push(file.clone());
                }
            }
        }
    }
    pre
}

/// 预检的取数：每个条目的落地目录实时列一遍（绕过缓存、照常过墓碑——缓存可能落后
/// 5 分钟，刚传上去的文件还在里面没有，用它判会把传过的再传一遍），交给 [`classify`]。
/// 目录在云端还不存在按空集；其余失败（未登录、网络）原样上抛，判不了就不放行。
async fn preflight(
    state: &Arc<AppState>,
    files: &[PlannedFile],
    remote_dir: &str,
    force: bool,
) -> ApiResult<PreFlight> {
    let mut parents: Vec<String> = files
        .iter()
        .map(|file| target_dir_of(remote_dir, &file.name))
        .collect();
    parents.sort_unstable();
    parents.dedup();
    let existing: HashMap<String, Vec<FileItem>> = stream::iter(parents)
        .map(|dir| {
            let state = Arc::clone(state);
            async move { state.fresh_dir_items(&dir).await.map(|items| (dir, items)) }
        })
        .buffer_unordered(PREFLIGHT_CONCURRENCY)
        .try_collect()
        .await?;
    Ok(classify(files, remote_dir, &existing, force))
}

/// 任务行的名字：单个文件用它的文件名，多个是「上传 N 个文件」。
fn task_name(files: &[PlannedFile]) -> String {
    if files.len() == 1 {
        util::basename_of(&files[0].name)
    } else {
        format!("上传 {} 个文件", files.len())
    }
}

/// 任务登记的清理路径：删掉（尽力而为，失败只记日志）。
async fn discard_cleanup(transfer: &Transfer) {
    let paths = transfer.take_cleanup();
    if paths.is_empty() {
        return;
    }
    let _ = tokio::task::spawn_blocking(move || {
        for path in paths {
            if let Err(e) = std::fs::remove_dir_all(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("清理任务目录 {} 失败：{e}", path.display());
            }
        }
    })
    .await;
}

// ---------- 流式接收：边收边传 ----------

/// 落完盘、等待上传的一个文件。
struct Staged {
    item: UploadItem,
    /// 清单声明的大小（也是它占着的暂存额度）。
    size: u64,
}

/// 「边收边传」的中转站：请求 handler（生产者）把落完盘的文件排进队列，后台上传
/// （消费者）逐个取走；两边靠额度与通知协同。谁在等谁：
/// - 生产者只在「额度用完」时等（[`Staging::reserve`]），等的是消费者传完一个文件
///   让出额度。此时队列里一定有东西、或消费者正在传——它不会闲着，不会互相死等。
/// - 消费者只在「队列空且生产者还没收尾」时等（[`Staging::next`]）。
/// - 任何一方停下（取消 / 出错 / 断开）都置位状态并唤醒对方，对方看状态收场。
#[derive(Default)]
struct Staging {
    inner: Mutex<StagingInner>,
    changed: Notify,
}

#[derive(Default)]
struct StagingInner {
    /// 已落盘、等待上传的文件（先到先传）。
    queue: VecDeque<Staged>,
    /// 已占用的暂存额度：排队的 + 正在接收的（按清单声明的大小）。
    staged: u64,
    /// 生产者已停止写入（请求体收完，或中断）。
    closed: bool,
    /// 生产者中断的原因；正常收完是 `None`。
    producer_error: Option<ApiError>,
    /// 后台上传已停止的原因（致命错误 / 连续失败 / 取消）；置位后生产者停读。
    worker_error: Option<ApiError>,
}

/// 任务被取消时给生产者的停止原因（与库的 `OperationCancelled` 同状态码与业务码）。
fn cancelled_error() -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "cancelled", "任务已取消")
}

impl Staging {
    /// 为一个 `size` 字节的文件占额度：额度不够就等消费者让出额度来。单个文件比额度
    /// 大时只在「什么都没占」时放行——它自己就是上限，再等下去只会死等。
    /// 任务取消或后台上传已停时返回原因，不再占。
    async fn reserve(&self, size: u64, transfer: &Arc<Transfer>) -> Result<(), ApiError> {
        loop {
            if let Some(e) = self.stop_reason(transfer) {
                return Err(e);
            }
            let notified = self.changed.notified();
            {
                let mut inner = self.inner.lock().unwrap();
                if inner.staged == 0 || inner.staged.saturating_add(size) <= STAGING_BUDGET {
                    inner.staged = inner.staged.saturating_add(size);
                    return Ok(());
                }
            }
            notified.await;
        }
    }

    /// 让出 `size` 字节的额度（文件传完、接收失败）。
    fn release(&self, size: u64) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.staged = inner.staged.max(size) - size;
        }
        self.changed.notify_waiters();
    }

    /// 落完盘的文件入队。
    fn push(&self, staged: Staged) {
        self.inner.lock().unwrap().queue.push_back(staged);
        self.changed.notify_waiters();
    }

    /// 生产者收尾：`error` 是中断原因（正常收完传 `None`）。之后的 [`Self::next`]
    /// 排空队列就返回 `None`。
    fn close(&self, error: Option<ApiError>) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.closed = true;
            inner.producer_error = error;
        }
        self.changed.notify_waiters();
    }

    /// 消费者取下一个落完盘的文件：队列空且生产者已收尾、或任务已取消 → `None`。
    async fn next(&self, transfer: &Arc<Transfer>) -> Option<Staged> {
        loop {
            if transfer.cancel.is_cancelled() {
                return None;
            }
            let notified = self.changed.notified();
            {
                let mut inner = self.inner.lock().unwrap();
                if let Some(staged) = inner.queue.pop_front() {
                    return Some(staged);
                }
                if inner.closed {
                    return None;
                }
            }
            notified.await;
        }
    }

    /// 消费者停止（任务收尾时调用，无论成败）：之后生产者不再读请求体。
    fn stop_worker(&self, error: ApiError) {
        self.inner.lock().unwrap().worker_error = Some(error);
        self.changed.notify_waiters();
    }

    /// 消费者是否已经停了。
    fn worker_stopped(&self) -> bool {
        self.inner.lock().unwrap().worker_error.is_some()
    }

    /// 生产者该不该停：任务被取消，或后台上传已停。返回停止原因。
    fn stop_reason(&self, transfer: &Arc<Transfer>) -> Option<ApiError> {
        if transfer.cancel.is_cancelled() {
            return Some(cancelled_error());
        }
        self.inner.lock().unwrap().worker_error.clone()
    }

    /// 取走生产者的中断原因（只取一次）。
    fn take_producer_error(&self) -> Option<ApiError> {
        self.inner.lock().unwrap().producer_error.take()
    }
}

/// 流式接收 `POST /api/upload?task=<id>`。数据请求只能被认领一次（重放、过期、取消
/// 之后都不行），且必须来自登记它的会话（账号之间互相看不见对方的任务）。
async fn stream(
    state: Arc<AppState>,
    session: Session,
    id: Uuid,
    mut multipart: Multipart,
) -> ApiResult<Json<Value>> {
    let transfer = state
        .transfers
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .filter(|t| {
            t.kind == TransferKind::Upload && t.owner().as_deref() == session.account_name()
        })
        .ok_or_else(|| ApiError::not_found("上传任务不存在"))?;
    if !transfer.claim_pending() {
        state.upload_plans.lock().unwrap().remove(&id);
        return Err(ApiError::conflict("上传任务已失效，请重新上传"));
    }
    let Some(plan) = state.upload_plans.lock().unwrap().remove(&id) else {
        let error = ApiError::internal("上传计划缺失");
        transfer.complete(Err(error.message.clone()));
        state.emit_transfer(&transfer, true);
        return Err(error);
    };
    let plan = Arc::new(plan);
    let upload_dir = state.uploads_dir.join(id.to_string());
    let staging = Arc::new(Staging::default());
    // 后台上传从暂存队列里取文件传 139；任务的收尾（结算、清理、终态）也由它负责。
    tokio::spawn(upload_worker(
        Arc::clone(&state),
        Arc::clone(&transfer),
        Arc::clone(&plan),
        Arc::clone(&staging),
        upload_dir.clone(),
    ));
    let received = receive(&transfer, &plan, &staging, &upload_dir, &mut multipart).await;
    staging.close(received.as_ref().err().cloned());
    if received.is_err() && staging.worker_stopped() {
        // 后台上传已经停了、清理也做过了：生产者手里可能还攥着一个没写完的文件，
        // 它一松手这里再清一次，别留半截文件占磁盘。
        let _ = tokio::fs::remove_dir_all(&upload_dir).await;
    }
    received.map(|_| Json(json!({"task_id": id.to_string()})))
}

/// 生产者：按清单逐个接收文件字段。清单外的名字、重复的名字、大小对不上的都拒；
/// 取消或后台上传已停时立刻停手。`Err` 的原因会交给后台任务写进任务的收尾。
async fn receive(
    transfer: &Arc<Transfer>,
    plan: &UploadPlan,
    staging: &Arc<Staging>,
    upload_dir: &Path,
    multipart: &mut Multipart,
) -> Result<(), ApiError> {
    let mut received = HashSet::with_capacity(plan.files.len());
    // 清单按名字建表：字段逐个查，别每个都线性扫一遍（大文件夹是几万个文件）。
    let declared: HashMap<&str, u64> = plan
        .files
        .iter()
        .map(|file| (file.name.as_str(), file.size))
        .collect();
    loop {
        if let Some(e) = staging.stop_reason(transfer) {
            return Err(e);
        }
        let field = match multipart.next_field().await {
            Ok(field) => field,
            // 浏览器断开（关页面、断网、关机）或请求体损坏：已落盘的照传，任务按中断收尾。
            Err(e) => {
                tracing::warn!("上传数据读取中断：{e}");
                return Err(ApiError::partial("上传数据读取中断"));
            }
        };
        let Some(field) = field else { break };
        // 没有文件名的字段忽略（`path` / `force` 等文本字段照旧带着也无妨）。
        let filename = match field.file_name() {
            Some(f) if !f.is_empty() => f.to_string(),
            _ => continue,
        };
        let Some(&declared_size) = declared.get(filename.as_str()) else {
            return Err(ApiError::bad_request(format!("清单外的文件：{filename}")));
        };
        if !received.insert(filename.clone()) {
            return Err(ApiError::bad_request(format!("重复的文件：{filename}")));
        }
        staging.reserve(declared_size, transfer).await?;
        let stored = store_field(
            upload_dir,
            &filename,
            field,
            FieldCheck::Sized {
                size: declared_size,
                stop: (staging, transfer),
            },
        )
        .await;
        match stored {
            Ok(item) => staging.push(Staged {
                item,
                size: declared_size,
            }),
            Err(e) => {
                staging.release(declared_size);
                return Err(e);
            }
        }
    }
    if received.len() != plan.files.len() {
        return Err(ApiError::bad_request(format!(
            "上传数据不完整：缺 {} 项",
            plan.files.len() - received.len()
        )));
    }
    Ok(())
}

/// 接收一个文件字段时的附加约束。
enum FieldCheck<'a> {
    /// 旧形态：不看大小、不看停止条件（整个请求落完盘才开始传，没有谁会中途停）。
    Loose,
    /// 流式：写进来的字节数必须等于清单声明的；每写一块之前看一眼该不该停手。
    Sized {
        size: u64,
        stop: (&'a Staging, &'a Arc<Transfer>),
    },
}

/// 后台上传：从暂存队列逐个取文件传 139；队列排空且生产者已收尾后给任务收尾。
///
/// 句柄不挂到任务上——取消靠协作（生产者停读、这里传完当前文件就停、最后自己
/// 清理）：`abort` 掉它只会让阻塞线程里的库调用变成没人等的孤儿，临时文件也没人删。
async fn upload_worker(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    plan: Arc<UploadPlan>,
    staging: Arc<Staging>,
    upload_dir: PathBuf,
) {
    transfer.set_status(TransferStatus::Running, None);
    state.emit_transfer(&transfer, true);
    let result = {
        let state = Arc::clone(&state);
        let transfer = Arc::clone(&transfer);
        let staging = Arc::clone(&staging);
        match tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(run_streamed(state, transfer, &plan, staging))
        })
        .await
        {
            Ok(inner) => inner,
            Err(e) => Err(ApiError::internal(format!("任务线程异常：{e}"))),
        }
    };
    // 先告诉生产者「别再收了」，再清理、收尾：它可能还卡在等额度或读请求体。
    staging.stop_worker(
        result
            .as_ref()
            .err()
            .cloned()
            .unwrap_or_else(cancelled_error),
    );
    let _ = tokio::fs::remove_dir_all(&upload_dir).await;
    // 预登记了却没传到的字节（跳过 / 失败 / 中断）从总量里扣掉。
    transfer.settle_planned();
    transfer.complete(result.map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
}

/// 流式上传的任务体（库 future 的 Send 推断受 rustc #102472 影响，传输链路统一放入
/// 阻塞线程 + `block_on` 执行以绕过）。
async fn run_streamed(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    plan: &UploadPlan,
    staging: Arc<Staging>,
) -> Result<(), ApiError> {
    // 共享客户端：为带子路径的文件创建云端父目录。
    let base = state.client().await?;
    // 目标目录本身也要在：库上传单个文件时要求它已存在（界面里的目标永远是正在浏览的
    // 目录，但接口不能假设这一点）；建不出来就整批失败，不必让每个文件各撞一次。
    util::ensure_remote_dir(Arc::clone(&base), plan.remote_dir.clone()).await?;
    let config = state.fresh_config().await?;
    // 专属客户端：绑定进度桥接。
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    let mut options = UploadOptions::default();
    options.force = plan.force;
    let mut ensured: HashSet<String> = HashSet::new();
    let mut uploaded: Vec<String> = Vec::new();
    let (mut failed, mut streak, mut first_error) = (0usize, 0usize, None);
    while let Some(staged) = staging.next(&transfer).await {
        let Staged { item, size } = staged;
        // 每个文件传进它自己的落点目录。库上传单个文件只会「传进给定目录」，
        // 全传进 remote_dir 会让目录拖拽上传的文件平铺、子目录建出来是空的。
        let dir = target_dir_of(&plan.remote_dir, &item.sub_path);
        let outcome: ApiResult<()> = async {
            if dir != plan.remote_dir && !ensured.contains(&dir) {
                ensured.insert(dir.clone());
                // 瞬时失败时摘掉记号，同一个目录的下一个文件还会重试建。
                if let Err(e) = util::ensure_remote_dir(Arc::clone(&base), dir.clone()).await {
                    ensured.remove(&dir);
                    return Err(e.into());
                }
            }
            client
                .personal()
                .upload_with_options(&item.temp, &dir, options)
                .await
                .map_err(ApiError::from)
        }
        .await;
        drop_staged(&item.temp).await;
        staging.release(size);
        match outcome {
            Ok(()) => {
                uploaded.push(item.sub_path);
                streak = 0;
            }
            Err(e) => {
                tracing::warn!("「{}」上传失败：{}", item.sub_path, e.message);
                failed += 1;
                streak += 1;
                if first_error.is_none() {
                    first_error = Some(e.message);
                }
                if streak >= MAX_CONSECUTIVE_FAILURES {
                    break;
                }
            }
        }
    }
    // 解除目标目录的墓碑：带子路径（目录拖拽）不知道会创建哪些名字，解除整棵树
    //（取舍见 ListCache::unhide_tree）；其余按文件名精准解除。
    if !uploaded.is_empty() {
        if uploaded.iter().any(|path| path.contains('/')) {
            state.list_cache.unhide_tree(&plan.remote_dir);
        } else {
            let refs: Vec<&str> = uploaded.iter().map(String::as_str).collect();
            state.list_cache.unhide(&plan.remote_dir, &refs);
        }
    }
    // 建出来的中间目录也算改动：不论传成几个都失效目标目录。
    state.invalidate_dirs(&[&plan.remote_dir]);
    // 生产者中断（连接断开、磁盘写不进、数据不完整）：落完盘的都已传完，如实报告。
    if let Some(e) = staging.take_producer_error() {
        return Err(ApiError::partial(format!(
            "{}：已传 {}/{} 项，重新拖入同一文件夹可续传",
            e.message,
            uploaded.len(),
            plan.files.len()
        )));
    }
    match first_error {
        None => Ok(()),
        Some(message) if streak >= MAX_CONSECUTIVE_FAILURES => Err(ApiError::partial(format!(
            "连续 {streak} 个文件上传失败，已停止：{message}"
        ))),
        Some(message) => Err(ApiError::partial(format!(
            "{failed} 个文件上传失败：{message}"
        ))),
    }
}

/// 删掉一个传完的暂存文件（连同它独占的槽位目录）；失败由收尾的整体清理兜底。
async fn drop_staged(temp: &Path) {
    let _ = tokio::fs::remove_file(temp).await;
    if let Some(slot) = temp.parent() {
        let _ = tokio::fs::remove_dir(slot).await;
    }
}

// ---------- 旧形态：整个请求落完盘再整批上传 ----------

async fn legacy_multipart(
    state: Arc<AppState>,
    session: Session,
    mut multipart: Multipart,
) -> ApiResult<Json<Value>> {
    let upload_dir = state.uploads_dir.join(Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&upload_dir).await?;

    let mut remote_dir = String::new();
    let mut force = false;
    let mut items: Vec<UploadItem> = Vec::new();

    loop {
        let field = match multipart.next_field().await {
            Ok(field) => field,
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&upload_dir).await;
                return Err(multipart_error(e));
            }
        };
        let Some(field) = field else { break };
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "path" => {
                remote_dir = field.text().await.unwrap_or_default();
                // 账号会话：目标目录必须落在根文件夹内。读到即检查，
                // 出错清掉已落的临时目录再返回（与其它错误路径一致）。
                let probe = if remote_dir.trim().is_empty() {
                    "/"
                } else {
                    remote_dir.trim()
                };
                if let Err(e) = session.check_path(probe) {
                    let _ = tokio::fs::remove_dir_all(&upload_dir).await;
                    return Err(e);
                }
            }
            "force" => {
                force = matches!(
                    field.text().await.unwrap_or_default().trim(),
                    "true" | "1" | "on"
                )
            }
            _ => {
                // 没有文件名的字段忽略（容忍前端附加的文本字段）。
                let filename = match field.file_name() {
                    Some(f) if !f.is_empty() => f.to_string(),
                    _ => continue,
                };
                // 账号会话：携带的相对子路径必须是安全的相对路径——后端会按它
                // mkdir_all 出云端父目录，绝不能让它爬出目标目录。
                if session.is_account() && !sub_path_in_scope(&filename) {
                    let _ = tokio::fs::remove_dir_all(&upload_dir).await;
                    return Err(out_of_scope());
                }
                match store_field(&upload_dir, &filename, field, FieldCheck::Loose).await {
                    Ok(item) => items.push(item),
                    Err(e) => {
                        let _ = tokio::fs::remove_dir_all(&upload_dir).await;
                        return Err(e);
                    }
                }
            }
        }
    }

    if items.is_empty() {
        let _ = tokio::fs::remove_dir_all(&upload_dir).await;
        return Err(ApiError::bad_request("请求中未包含文件字段"));
    }

    let remote_dir = normalized_dir(&remote_dir);
    // 兜底：请求没带 `path` 字段时目标默认是 `/`——账号会话同样要过根限定
    // （上面的字段级检查只在带 `path` 字段时发生）。出错同样清掉临时目录。
    if let Err(e) = session.check_path(&remote_dir) {
        let _ = tokio::fs::remove_dir_all(&upload_dir).await;
        return Err(e);
    }
    // 覆盖闸：没有 web-delete 的账号不能碰云端已有条目——任何一个文件的目标
    // 位置已有同名条目，整个请求就在这里 403，一个都不传。必须在启动后台任务
    // 之前判定（HTTP 应答要在任何上传开始前给出）。force 标志不豁免：这条
    // 上传链路的 force 只是「同名时让云端给新文件另分配名字」（vendor
    // cloud139 的 `check_upload_conflicts`：force=false 同名直接报错），照样
    // 会在用户的目录里塞进重复条目。本机 / 主人会话、带 web-delete 的账号
    // 不受限制。
    if needs_no_overwrite_gate(&session) {
        match overwrite_conflict(&state, &remote_dir, &items).await {
            Ok(Some(path)) => {
                let _ = tokio::fs::remove_dir_all(&upload_dir).await;
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    format!("云端已有同名条目：{path}，该账号不能覆盖"),
                ));
            }
            Ok(None) => {}
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&upload_dir).await;
                return Err(e);
            }
        }
    }
    let name = if items.len() == 1 {
        util::basename_of(&items[0].sub_path)
    } else {
        format!("上传 {} 个文件", items.len())
    };
    // 整批的大小开工前就登记（见 `Transfer::plan_bytes`）：库是每开始一个文件才向
    // 进度工厂要对象，总量那时才累计的话，每传完一个文件「已传」都恰好追平「总量」，
    // 进度条会反复跳到 100% 再回落。
    let planned = planned_bytes(&items).await;
    let transfer =
        state.register_transfer_planned(TransferKind::Upload, name, remote_dir.clone(), planned);
    // 登记发起的账号（本机 / 主人是 None）：任务列表与事件按发起者隔离。
    transfer.set_owner(session.account_name().map(str::to_string));
    transfer.register_cleanup(upload_dir.clone());

    let items = Arc::new(items);
    let task_transfer = Arc::clone(&transfer);
    let task = multipart_upload_task(
        Arc::clone(&state),
        task_transfer,
        remote_dir.clone(),
        force,
        Arc::clone(&items),
        upload_dir,
    );
    let handle = tokio::spawn(task);
    transfer.attach_handle(handle);
    Ok(Json(json!({"task_id": transfer.id.to_string()})))
}

/// multipart 上传的后台任务体（库 future 的 Send 推断受 rustc #102472 影响，
/// 传输链路统一放入阻塞线程 + `block_on` 执行以绕过）。
async fn multipart_upload_task(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    remote_dir: String,
    force: bool,
    items: Arc<Vec<UploadItem>>,
    upload_dir: PathBuf,
) {
    transfer.set_status(TransferStatus::Running, None);
    state.emit_transfer(&transfer, true);
    let result = {
        let state = Arc::clone(&state);
        let transfer = Arc::clone(&transfer);
        match tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(run_upload(state, transfer, remote_dir, force, items))
        })
        .await
        {
            Ok(inner) => inner,
            Err(e) => Err(ApiError::internal(format!("任务线程异常：{e}"))),
        }
    };
    // 无论成败都清理本请求的临时目录。
    let _ = tokio::fs::remove_dir_all(&upload_dir).await;
    // 预登记了却没传到的字节（中途出错）从总量里扣掉。
    transfer.settle_planned();
    transfer.complete(result.map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
}

/// 整批待上传文件的总字节数：临时文件已全部落盘，落盘大小就是上传大小。
/// 读不到大小的按 0 计——轮到它时库会如实报错。
async fn planned_bytes(items: &[UploadItem]) -> i64 {
    let mut total: u64 = 0;
    for item in items {
        if let Ok(meta) = tokio::fs::metadata(&item.temp).await {
            total = total.saturating_add(meta.len());
        }
    }
    total.min(i64::MAX as u64) as i64
}

/// `POST /api/upload/local`：后端直接读本机文件上传（单用户可信模型，
/// 前端需显式确认）。支持文件或目录。
pub async fn local(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<LocalUploadDto>,
) -> ApiResult<Json<Value>> {
    let local = PathBuf::from(dto.local_path.trim());
    if local.as_os_str().is_empty() {
        return Err(ApiError::bad_request("local_path 不能为空"));
    }
    let remote_dir = normalized_dir(&dto.remote_dir);
    tokio::fs::metadata(&local)
        .await
        .map_err(|_| ApiError::not_found("本地路径不存在"))?;
    let name = local
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "upload".to_string());
    let transfer = state.register_transfer(TransferKind::Upload, name, remote_dir.clone());

    let force = dto.force;
    let task_transfer = Arc::clone(&transfer);
    let task = local_upload_task(Arc::clone(&state), task_transfer, local, remote_dir, force);
    let handle = tokio::spawn(task);
    transfer.attach_handle(handle);
    Ok(Json(json!({"task_id": transfer.id.to_string()})))
}

/// 本地路径上传的后台任务体（同 multipart，走阻塞线程 + `block_on`）。
async fn local_upload_task(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    local: PathBuf,
    remote_dir: String,
    force: bool,
) {
    transfer.set_status(TransferStatus::Running, None);
    state.emit_transfer(&transfer, true);
    let result = {
        let state = Arc::clone(&state);
        let transfer = Arc::clone(&transfer);
        match tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(run_local_upload(state, transfer, local, remote_dir, force))
        })
        .await
        {
            Ok(inner) => inner,
            Err(e) => Err(ApiError::internal(format!("任务线程异常：{e}"))),
        }
    };
    // 预登记了却没传到的字节（中途出错 / 取消）从总量里扣掉。
    transfer.settle_planned();
    transfer.complete(result.map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
}

/// 账号会话下的上传子路径校验（纯函数）：必须是相对路径且不含 `.` / `..` 段。
///
/// 后端会拿子路径的父目录部分 `mkdir_all`（见 [`run_upload`]），反斜杠按
/// 路径分隔符同样拒绝——绝不能让目录拖拽上传的文件爬出目标目录。
/// 本机 / 主人会话不做此检查（沿用原有行为）。
fn sub_path_in_scope(sub_path: &str) -> bool {
    !sub_path.is_empty()
        && !sub_path.starts_with('/')
        && !sub_path.contains('\\')
        && sub_path.split('/').all(|seg| seg != "." && seg != "..")
}

/// 是否要做「不许覆盖」的检查（纯函数）：只有没有 `web-delete` 的账号会话
/// 受限；本机 / 主人会话、带 `web-delete` 的账号都不受限。
fn needs_no_overwrite_gate(session: &Session) -> bool {
    session.is_account() && !session.has(Permission::WebDelete)
}

/// 一个上传目标的云端落点：(父目录, 落地文件名)。
type UploadTarget = (String, String);

/// 一个待上传文件的云端落点目录（纯函数）：带相对子路径的归到它的父目录
/// （目录拖拽上传保持目录结构），其余就是目标目录。
///
/// 覆盖闸（[`upload_targets`]）、预检（[`classify`]）、建父目录、真正的上传
/// 都共用它——判的位置、建的目录、传的位置必须是同一个，否则闸门查的是子目录、
/// 文件却落在别处。库上传单个文件时只认「传进某目录 + 以本地文件名作云端名」，
/// 落点目录由这里决定。
fn target_dir_of(remote_dir: &str, sub_path: &str) -> String {
    match sub_path.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() => util::join_remote(remote_dir, parent),
        _ => remote_dir.to_string(),
    }
}

/// 把待上传清单折算成云端落点清单（纯函数）：带子路径的文件按它的父目录
/// 归位（目录拖拽上传的中间目录是逐级 `mkdir_all` 出来的）；落地文件名 =
/// 临时文件名（上传即以本地文件名作云端名，见 [`store_field`]）。
fn upload_targets(remote_dir: &str, items: &[UploadItem]) -> Vec<UploadTarget> {
    items
        .iter()
        .map(|item| {
            let name = item
                .temp
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            (target_dir_of(remote_dir, &item.sub_path), name)
        })
        .collect()
}

/// 在已有条目名里找第一个撞上的目标（纯函数）：返回撞名的完整云端路径。
///
/// `existing` 是「父目录 → 该目录现有条目名集合」。只比对落地目录的名字：
/// 顶层文件夹已存在不影响它里面新名字的文件（目录上传按每个文件的完整
/// 目标路径逐个判）。
fn first_conflict(
    targets: &[UploadTarget],
    existing: &HashMap<String, HashSet<String>>,
) -> Option<String> {
    targets.iter().find_map(|(dir, name)| {
        existing
            .get(dir)
            .is_some_and(|names| names.contains(name))
            .then(|| util::join_remote(dir, name))
    })
}

/// 覆盖闸的检查体：逐个目标父目录实时拉取云端条目名（每个目录一次往返），
/// 返回第一个撞名的完整云端路径（无撞名 = `None`）。拉取失败原样上抛，
/// 由调用方清掉临时目录后转成响应。
async fn overwrite_conflict(
    state: &Arc<AppState>,
    remote_dir: &str,
    items: &[UploadItem],
) -> ApiResult<Option<String>> {
    let targets = upload_targets(remote_dir, items);
    let mut parents: Vec<&str> = targets.iter().map(|(dir, _)| dir.as_str()).collect();
    parents.sort_unstable();
    parents.dedup();
    let mut existing: HashMap<String, HashSet<String>> = HashMap::with_capacity(parents.len());
    for parent in parents {
        existing.insert(parent.to_string(), state.fresh_dir_names(parent).await?);
    }
    Ok(first_conflict(&targets, &existing))
}

/// 一个文件字段在临时目录里的落盘路径（纯函数）：每个字段独占一个 `slot` 子目录，
/// 文件名保留原始 basename——cloud139 以本地文件名作云端名，落盘名就是云端名。
///
/// 不能把所有字段平铺在请求目录里：目录拖拽上传的 `filename` 带相对子路径，
/// `a/图.jpg` 与 `b/图.jpg` 的 basename 相同，后写的字段会覆盖先写的临时文件，
/// 两个云端文件都拿到后一份的内容（出过）。
fn temp_path_for(dir: &Path, slot: &str, filename: &str) -> PathBuf {
    let base = util::sanitize_filename(&util::basename_of(filename));
    let name = if base.is_empty() {
        format!("{}.bin", Uuid::new_v4())
    } else {
        base
    };
    dir.join(slot).join(name)
}

/// 把 multipart 文件字段流式写入临时目录。
///
/// 临时文件名保留原始 basename（cloud139 以本地文件名作为云端文件名），
/// 每个字段独占一个 uuid 子目录（见 [`temp_path_for`]）。
async fn store_field(
    dir: &Path,
    filename: &str,
    mut field: Field<'_>,
    check: FieldCheck<'_>,
) -> ApiResult<UploadItem> {
    let temp = temp_path_for(dir, &Uuid::new_v4().to_string(), filename);
    let slot = temp.parent().unwrap_or(dir).to_path_buf();
    tokio::fs::create_dir_all(&slot).await?;
    let mut file = tokio::fs::File::create(&temp).await?;
    let mut written = 0u64;
    while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
        // 流式：取消或后台上传已停，就不再把请求体往磁盘上写（单个大文件要写很久）。
        if let FieldCheck::Sized {
            stop: (staging, transfer),
            ..
        } = &check
            && let Some(e) = staging.stop_reason(transfer)
        {
            return Err(e);
        }
        file.write_all(&chunk).await.map_err(stage_error)?;
        written += chunk.len() as u64;
    }
    file.flush().await.map_err(stage_error)?;
    if let FieldCheck::Sized { size, .. } = &check
        && *size != written
    {
        return Err(ApiError::bad_request(format!(
            "「{}」的大小与清单不符：声明 {size} 字节，收到 {written} 字节",
            util::basename_of(filename)
        )));
    }
    Ok(UploadItem {
        temp,
        sub_path: filename.to_string(),
    })
}

fn multipart_error(e: MultipartError) -> ApiError {
    ApiError::bad_request(format!("上传请求解析失败：{e}"))
}

/// 暂存写盘失败的响应：磁盘满要说人话（服务器空间不够是这条链路最常见的硬伤）。
fn stage_error(e: std::io::Error) -> ApiError {
    if e.kind() == std::io::ErrorKind::StorageFull {
        ApiError::internal("服务器磁盘空间不足")
    } else {
        ApiError::from(e)
    }
}

async fn run_upload(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    remote_dir: String,
    force: bool,
    items: Arc<Vec<UploadItem>>,
) -> Result<(), ApiError> {
    // 共享客户端：为带子路径的文件创建云端父目录。
    let base = state.client().await?;
    for item in items.iter() {
        let dir = target_dir_of(&remote_dir, &item.sub_path);
        if dir != remote_dir {
            util::ensure_remote_dir(Arc::clone(&base), dir).await?;
        }
    }
    // 专属客户端：绑定进度桥接。
    let config = state.fresh_config().await?;
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    let mut options = UploadOptions::default();
    options.force = force;
    for item in items.iter() {
        // 每个文件传进它自己的落点目录。库上传单个文件只会「传进给定目录」，
        // 全传进 remote_dir 会让目录拖拽上传的文件平铺、子目录建出来是空的。
        let dir = target_dir_of(&remote_dir, &item.sub_path);
        client
            .personal()
            .upload_with_options(&item.temp, &dir, options)
            .await?;
    }
    // 解除目标目录的墓碑：带子路径（目录拖拽）不知道会创建哪些名字，解除
    // 整棵树（取舍见 ListCache::unhide_tree）；其余按文件名精准解除。
    if items.iter().any(|item| item.sub_path.contains('/')) {
        state.list_cache.unhide_tree(&remote_dir);
    } else {
        let names: Vec<String> = items
            .iter()
            .map(|item| util::basename_of(&item.sub_path))
            .collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        state.list_cache.unhide(&remote_dir, &refs);
    }
    state.invalidate_dirs(&[&remote_dir]);
    Ok(())
}

/// 本地路径的上传计划字节数（纯同步磁盘 IO，只在阻塞线程里调用）：文件取自身大小，
/// 目录递归求和。口径与库的本地扫描一致——只认 `symlink_metadata` 判定的普通文件与
/// 目录，其余（符号链接等，库遇到会直接报错）不计。
fn local_upload_plan(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            // `DirEntry::metadata` 不跟随符号链接，与库的判定同源。
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

async fn run_local_upload(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    local: PathBuf,
    remote_dir: String,
    force: bool,
) -> Result<(), ApiError> {
    // 整棵目录（或单个文件）的大小先登记（见 `Transfer::plan_bytes`）：库每开始一个
    // 文件才向进度工厂要对象，总量那时才累计的话进度条会逐个文件反复跳到 100% 再回落。
    transfer.plan_bytes(local_upload_plan(&local).min(i64::MAX as u64) as i64);
    let base = state.client().await?;
    util::ensure_remote_dir(Arc::clone(&base), remote_dir.clone()).await?;
    let config = state.fresh_config().await?;
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    let mut options = UploadOptions::default();
    options.force = force;
    client
        .personal()
        .upload_with_options(&local, &remote_dir, options)
        .await?;
    // 解除目标目录的墓碑：目录上传不知道会创建哪些名字，解除整棵树
    // （取舍见 ListCache::unhide_tree）；文件按本地文件名（即云端名）解除。
    let is_dir = std::fs::metadata(&local)
        .map(|meta| meta.is_dir())
        .unwrap_or(false);
    if is_dir {
        state.list_cache.unhide_tree(&remote_dir);
    } else if let Some(name) = local.file_name() {
        let name = name.to_string_lossy().into_owned();
        state.list_cache.unhide(&remote_dir, &[&name]);
    }
    state.invalidate_dirs(&[&remote_dir]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 账号会话下的相对子路径校验：普通相对路径放行；绝对路径、点段、
    /// 反斜杠分隔、空串都拒绝。
    #[test]
    fn sub_path_scope_rules() {
        assert!(sub_path_in_scope("a.txt"));
        assert!(sub_path_in_scope("sub/a.txt"));
        assert!(sub_path_in_scope("sub/dir/a.txt"));
        assert!(sub_path_in_scope("子 目录/图 片.jpg"));
        assert!(!sub_path_in_scope(""), "空子路径");
        assert!(!sub_path_in_scope("/a.txt"), "绝对路径");
        assert!(!sub_path_in_scope("/abs/a.txt"), "绝对路径");
        assert!(!sub_path_in_scope("../a.txt"), "点段爬出目标目录");
        assert!(!sub_path_in_scope("sub/../a.txt"), "中途点段");
        assert!(!sub_path_in_scope("./a.txt"), "当前目录段");
        assert!(!sub_path_in_scope("a/.."), "尾随点段");
        assert!(!sub_path_in_scope("sub\\a.txt"), "反斜杠分隔");
        assert!(!sub_path_in_scope("..\\a.txt"), "反斜杠 + 点段");
    }

    /// 临时落盘路径：文件名保留原始 basename（即云端名）；不同字段即使同名也各占一个槽位。
    #[test]
    fn temp_path_keeps_cloud_name_and_never_collides() {
        let dir = Path::new("C:/tmp/req");
        let a = temp_path_for(dir, "slot-1", "甲/图.jpg");
        let b = temp_path_for(dir, "slot-2", "乙/图.jpg");
        assert_ne!(a, b, "不同子目录的同名文件不能落到同一个临时路径");
        assert_eq!(a.file_name().and_then(|n| n.to_str()), Some("图.jpg"));
        assert_eq!(b.file_name().and_then(|n| n.to_str()), Some("图.jpg"));
        assert!(a.starts_with(dir.join("slot-1")));
        // 没有 basename 的字段（如 `/`）：给一个 .bin 名字，仍在自己的槽位里。
        let odd = temp_path_for(dir, "slot-3", "/");
        assert!(odd.starts_with(dir.join("slot-3")));
        assert!(odd.file_name().unwrap().to_string_lossy().ends_with(".bin"));
    }

    /// 本地上传计划：单个文件取自身大小；目录递归求和（子目录、更深层都要算到，
    /// 空目录不影响）；不存在的路径按 0 计。
    #[test]
    fn local_upload_plan_sums_files_recursively() {
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Temp(
            std::env::temp_dir().join(format!("cirrus-upload-plan-{}", Uuid::new_v4().simple())),
        );
        std::fs::create_dir_all(dir.0.join("子/更深")).unwrap();
        std::fs::write(dir.0.join("a.txt"), [0u8; 11]).unwrap();
        std::fs::write(dir.0.join("子/b.txt"), [0u8; 7]).unwrap();
        std::fs::write(dir.0.join("子/更深/c.txt"), [0u8; 2]).unwrap();
        std::fs::create_dir_all(dir.0.join("空目录")).unwrap();

        assert_eq!(local_upload_plan(&dir.0), 20, "目录 = 所有文件之和");
        assert_eq!(
            local_upload_plan(&dir.0.join("子/b.txt")),
            7,
            "单文件取自身大小"
        );
        assert_eq!(local_upload_plan(&dir.0.join("不存在")), 0);
    }

    fn item(temp_name: &str, sub_path: &str) -> UploadItem {
        UploadItem {
            temp: PathBuf::from(temp_name),
            sub_path: sub_path.to_string(),
        }
    }

    /// 目标落点：子路径的父目录部分决定云端父目录，临时文件名就是落地名。
    #[test]
    fn upload_targets_split_by_sub_path() {
        let targets = upload_targets(
            "/目标",
            &[
                item("a.txt", "a.txt"),
                item("b.txt", "sub/b.txt"),
                item("c.txt", "sub/dir/c.txt"),
            ],
        );
        assert_eq!(
            targets,
            vec![
                ("/目标".to_string(), "a.txt".to_string()),
                ("/目标/sub".to_string(), "b.txt".to_string()),
                ("/目标/sub/dir".to_string(), "c.txt".to_string()),
            ]
        );
    }

    /// 落点目录：没有子路径的文件就在目标目录；带子路径的归到父目录；
    /// 子路径以 `/` 开头（父目录为空）时也按目标目录处理。
    #[test]
    fn target_dir_follows_sub_path() {
        assert_eq!(target_dir_of("/目标", "a.txt"), "/目标");
        assert_eq!(target_dir_of("/目标", "sub/b.txt"), "/目标/sub");
        assert_eq!(target_dir_of("/目标", "sub/dir/c.txt"), "/目标/sub/dir");
        assert_eq!(target_dir_of("/目标", "/a.txt"), "/目标");
        assert_eq!(target_dir_of("/目标", ""), "/目标");
    }

    /// 撞名判定只看落地目录的条目名：同名拒、不同名放；顶层文件夹已存在
    /// 不影响它里面新名字的文件；子路径同名照拒。
    #[test]
    fn first_conflict_checks_exact_name_in_target_dir() {
        let mut existing: HashMap<String, HashSet<String>> = HashMap::new();
        existing.insert(
            "/目标".to_string(),
            ["旧.txt".to_string(), "目录".to_string()].into(),
        );
        existing.insert("/目标/目录".to_string(), HashSet::new());
        // 普通文件同名 → 拒。
        let targets = vec![("/目标".to_string(), "旧.txt".to_string())];
        assert_eq!(
            first_conflict(&targets, &existing).as_deref(),
            Some("/目标/旧.txt")
        );
        // 不同名 → 放。
        let targets = vec![("/目标".to_string(), "新.txt".to_string())];
        assert_eq!(first_conflict(&targets, &existing), None);
        // 顶层「目录」已存在，但里面的文件是新名字 → 放。
        let targets = vec![("/目标/目录".to_string(), "新.txt".to_string())];
        assert_eq!(first_conflict(&targets, &existing), None);
        // 子路径同名 → 拒。
        existing
            .get_mut("/目标/目录")
            .expect("子目录条目")
            .insert("旧.txt".to_string());
        let targets = vec![("/目标/目录".to_string(), "旧.txt".to_string())];
        assert_eq!(
            first_conflict(&targets, &existing).as_deref(),
            Some("/目标/目录/旧.txt")
        );
        // 多个文件里有一个撞名就拒（整个请求拒绝，返回第一个撞上的）。
        let targets = vec![
            ("/目标".to_string(), "新.txt".to_string()),
            ("/目标".to_string(), "旧.txt".to_string()),
        ];
        assert!(first_conflict(&targets, &existing).is_some());
        // 表里没有的目录不误报。生产路径上走不到这里：overwrite_conflict 先把每个
        // 目标目录都查一遍（目录不存在 = 空集；拉取失败则整个请求被拒，不放行）。
        let targets = vec![("/没查过的目录".to_string(), "旧.txt".to_string())];
        assert_eq!(first_conflict(&targets, &existing), None);
    }

    /// 覆盖闸只对没有 web-delete 的账号会话生效：本机、主人、带 web-delete
    /// 的账号都不受限。
    #[tokio::test]
    async fn no_overwrite_gate_applies_to_upload_only_accounts() {
        assert!(!needs_no_overwrite_gate(&Session::local()));
        assert!(!needs_no_overwrite_gate(&Session::owner_remote()));
        let deleter = crate::guard::account_session_for_test(
            "/",
            &[
                Permission::Web,
                Permission::WebUpload,
                Permission::WebDelete,
            ],
        )
        .await;
        assert!(!needs_no_overwrite_gate(&deleter));
        let uploader =
            crate::guard::account_session_for_test("/", &[Permission::Web, Permission::WebUpload])
                .await;
        assert!(needs_no_overwrite_gate(&uploader));
    }

    // ---- begin：数据请求的任务 id ----

    /// `?task=` 的解析：没有参数、空值、名字相近的参数都不算；取第一个 `task=`。
    #[test]
    fn task_id_comes_from_the_query_string() {
        assert_eq!(task_of_query(None), None);
        assert_eq!(task_of_query(Some("")), None);
        assert_eq!(task_of_query(Some("task=")), None, "空值不算");
        assert_eq!(task_of_query(Some("xtask=abc")), None, "只是前缀相同不算");
        assert_eq!(task_of_query(Some("task=abc")), Some("abc"));
        assert_eq!(task_of_query(Some("a=1&task=abc&b=2")), Some("abc"));
    }

    // ---- begin：清单自检 ----

    fn planned(name: &str, size: u64) -> PlannedFile {
        PlannedFile {
            name: name.to_string(),
            size,
        }
    }

    /// 清单非空、文件名非空、不重复；账号会话的子路径必须落在根文件夹内
    /// （点段爬不出去），本机 / 主人不查子路径。
    #[tokio::test]
    async fn manifest_must_be_non_empty_unique_and_scoped() {
        assert!(validate_manifest(&[], &Session::local()).is_err(), "空清单");
        assert!(
            validate_manifest(&[planned("  ", 1)], &Session::local()).is_err(),
            "空文件名"
        );
        assert!(
            validate_manifest(
                &[planned("a.txt", 1), planned("a.txt", 2)],
                &Session::local()
            )
            .is_err(),
            "重复的文件"
        );
        assert!(
            validate_manifest(
                &[planned("a.txt", 1), planned("b/a.txt", 2)],
                &Session::local()
            )
            .is_ok()
        );
        // 本机 / 主人：带 `..` 的子路径沿用旧行为，不在这里拒。
        assert!(validate_manifest(&[planned("../a.txt", 1)], &Session::local()).is_ok());
        assert!(validate_manifest(&[planned("../a.txt", 1)], &Session::owner_remote()).is_ok());
        // 账号会话：点段、绝对路径都是越界。
        let account = crate::guard::account_session_for_test(
            "/相册",
            &[Permission::Web, Permission::WebUpload],
        )
        .await;
        let error = validate_manifest(&[planned("../a.txt", 1)], &account).unwrap_err();
        assert_eq!(
            (error.status, error.code),
            (StatusCode::FORBIDDEN, "out_of_scope")
        );
        let error = validate_manifest(&[planned("/abs/a.txt", 1)], &account).unwrap_err();
        assert_eq!(error.code, "out_of_scope");
        assert!(validate_manifest(&[planned("子/a.txt", 1)], &account).is_ok());
    }

    /// 任务名：单个文件用文件名，多个是「上传 N 个文件」。
    #[test]
    fn task_name_follows_the_manifest() {
        assert_eq!(task_name(&[planned("相册/甲.jpg", 1)]), "甲.jpg");
        assert_eq!(
            task_name(&[planned("a.jpg", 1), planned("b.jpg", 2)]),
            "上传 2 个文件"
        );
    }

    // ---- begin：预检 ----

    fn cloud(name: &str, size: Option<u64>) -> FileItem {
        FileItem::for_test(name, EntryKind::File, size, None, None)
    }

    fn cloud_dir(name: &str) -> FileItem {
        FileItem::for_test(name, EntryKind::Folder, None, None, None)
    }

    /// 预检的三种判定：没有同名 → 传；同名同大小 → 跳过（上次传上去的）；
    /// 同名不同大小 → 冲突。子路径按它的落地目录判，顺序保持清单顺序。
    #[test]
    fn classify_skips_identical_and_flags_different() {
        let mut existing = HashMap::new();
        existing.insert(
            "/目标".to_string(),
            vec![cloud("传过的.jpg", Some(10)), cloud("旧的.jpg", Some(9))],
        );
        existing.insert("/目标/子".to_string(), vec![cloud("传过的.jpg", Some(10))]);
        let files = [
            planned("新的.jpg", 5),
            planned("传过的.jpg", 10),
            planned("旧的.jpg", 10),
            planned("子/传过的.jpg", 10),
            planned("子/新的.jpg", 7),
            planned("没查过的目录/新的.jpg", 7),
        ];
        let pre = classify(&files, "/目标", &existing, false);
        let names: Vec<&str> = pre.upload.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["新的.jpg", "子/新的.jpg", "没查过的目录/新的.jpg"]);
        assert_eq!(pre.skip, ["传过的.jpg", "子/传过的.jpg"]);
        assert_eq!(pre.conflicts, [("/目标/旧的.jpg".to_string(), false)]);
        assert_eq!(pre.conflict_path(false), Some("/目标/旧的.jpg"));
        assert_eq!(pre.conflict_path(true), None, "没有撞上目录");
    }

    /// 同名目录是冲突，`force` 也救不了；云端没给大小的同名文件判不了是否同一个，按冲突。
    #[test]
    fn classify_treats_folders_and_unknown_sizes_as_conflicts() {
        let mut existing = HashMap::new();
        existing.insert(
            "/目标".to_string(),
            vec![cloud_dir("照片"), cloud("大小未知.bin", None)],
        );
        let files = [planned("照片", 3), planned("大小未知.bin", 3)];
        let pre = classify(&files, "/目标", &existing, false);
        assert!(pre.upload.is_empty());
        assert!(pre.skip.is_empty());
        assert_eq!(pre.conflict_path(true), Some("/目标/照片"));
        assert_eq!(pre.conflict_path(false), Some("/目标/大小未知.bin"));
        // force：同名文件放行（进上传清单，仍按清单顺序）；同名目录照样不传。
        let pre = classify(&files, "/目标", &existing, true);
        let names: Vec<&str> = pre.upload.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["大小未知.bin"], "只有撞上文件的那个进了上传清单");
        assert_eq!(
            pre.conflict_path(true),
            Some("/目标/照片"),
            "冲突记录照旧，供调用方拒绝"
        );
    }

    /// force 下同名同大小的仍然是跳过（上次传的没变，没有理由再传一遍），
    /// 新名字与放行的冲突条目一起按清单顺序进上传清单。
    #[test]
    fn classify_with_force_keeps_skips_and_orders_uploads() {
        let mut existing = HashMap::new();
        existing.insert(
            "/目标".to_string(),
            vec![cloud("传过的.jpg", Some(10)), cloud("旧的.jpg", Some(9))],
        );
        let files = [
            planned("传过的.jpg", 10),
            planned("旧的.jpg", 10),
            planned("新的.jpg", 4),
        ];
        let pre = classify(&files, "/目标", &existing, true);
        let names: Vec<&str> = pre.upload.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["旧的.jpg", "新的.jpg"]);
        assert_eq!(pre.skip, ["传过的.jpg"]);
    }

    // ---- 流式接收的暂存中转站 ----

    /// 额度：排队的 + 接收中的不超过预算，传完一个让出额度后等待者才拿得到；
    /// 单个比预算还大的文件在什么都没占时放行，之后其它文件得等它传完。
    #[tokio::test]
    async fn staging_budget_blocks_until_released() {
        let staging = Arc::new(Staging::default());
        let transfer = Arc::new(Transfer::new(TransferKind::Upload, "任务", "/目标"));
        let half = STAGING_BUDGET / 2;
        staging.reserve(half, &transfer).await.unwrap();
        staging.reserve(half, &transfer).await.unwrap();
        // 预算用完：第三个文件卡在等额度。
        let waiter = {
            let staging = Arc::clone(&staging);
            let transfer = Arc::clone(&transfer);
            tokio::spawn(async move { staging.reserve(1, &transfer).await })
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiter.is_finished(), "额度没让出来之前不该放行");
        staging.release(half);
        waiter.await.unwrap().unwrap();
        assert_eq!(staging.inner.lock().unwrap().staged, half + 1);
        // 单个超大文件：还有东西占着额度时照样等。
        let huge = STAGING_BUDGET * 4;
        let waiter = {
            let staging = Arc::clone(&staging);
            let transfer = Arc::clone(&transfer);
            tokio::spawn(async move { staging.reserve(huge, &transfer).await })
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiter.is_finished());
        staging.release(half);
        staging.release(1);
        waiter.await.unwrap().unwrap();
        assert_eq!(
            staging.inner.lock().unwrap().staged,
            huge,
            "什么都没占时超大文件放行"
        );
    }

    /// 消费者：队列空时等生产者；生产者收尾（带中断原因）后排空队列即返回 `None`。
    #[tokio::test]
    async fn staging_queue_drains_after_close() {
        let staging = Arc::new(Staging::default());
        let transfer = Arc::new(Transfer::new(TransferKind::Upload, "任务", "/目标"));
        let consumer = {
            let staging = Arc::clone(&staging);
            let transfer = Arc::clone(&transfer);
            tokio::spawn(async move {
                let mut got = Vec::new();
                while let Some(staged) = staging.next(&transfer).await {
                    got.push(staged.item.sub_path);
                }
                got
            })
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!consumer.is_finished(), "生产者没收尾，队列空也该等");
        for (name, size) in [("a", 3u64), ("b", 5)] {
            staging.push(Staged {
                item: item("t", name),
                size,
            });
        }
        staging.close(Some(ApiError::partial("连接断开")));
        assert_eq!(consumer.await.unwrap(), ["a", "b"]);
        assert_eq!(
            staging.take_producer_error().map(|e| e.message),
            Some("连接断开".to_string())
        );
        assert!(staging.take_producer_error().is_none(), "只取一次");
    }

    /// 停止条件：任务取消、后台上传已停都会让等额度的生产者立刻返回原因，
    /// 消费者的 `next` 在任务取消后返回 `None`。
    #[tokio::test]
    async fn staging_stops_on_cancel_and_worker_failure() {
        let staging = Arc::new(Staging::default());
        let transfer = Arc::new(Transfer::new(TransferKind::Upload, "任务", "/目标"));
        let full = STAGING_BUDGET;
        staging.reserve(full, &transfer).await.unwrap();

        // 后台上传失败：等额度的生产者带着原因返回。
        let waiter = {
            let staging = Arc::clone(&staging);
            let transfer = Arc::clone(&transfer);
            tokio::spawn(async move { staging.reserve(1, &transfer).await })
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        staging.stop_worker(ApiError::partial("云端拒绝写入"));
        let error = waiter.await.unwrap().unwrap_err();
        assert_eq!(error.message, "云端拒绝写入");
        assert!(staging.worker_stopped());

        // 任务取消：即使额度空着也不再接收。
        let staging = Arc::new(Staging::default());
        transfer.cancel.cancel();
        let error = staging.reserve(1, &transfer).await.unwrap_err();
        assert_eq!(
            (error.status, error.code),
            (StatusCode::BAD_REQUEST, "cancelled")
        );
        assert!(staging.next(&transfer).await.is_none());
    }
}
