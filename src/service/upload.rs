//! 上传：浏览器上传（multipart）与本地路径直传。
//!
//! 浏览器上传分两步（新前端）：
//! 1. [`begin`] 交清单（每个文件的相对路径与大小，可带内容 SHA-256）。后端对着目标
//!    目录的实时列表预检：同名同大小的是上次传上去的，跳过（上传中断后重新拖入同一
//!    文件夹就续上了）；同名不同大小的是冲突，没带 `force` 就 409。然后登记任务、按
//!    清单预登记总量。
//! 2. `POST /api/upload?task=<id>`（[`stream`]）**边收边传**：没带哈希的文件，一个
//!    文件字段落完盘就交给后台上传，传完即删；暂存额度（[`STAGING_BUDGET`]）用完就
//!    暂停读请求体，TCP 背压让浏览器等着。服务器磁盘上任何时刻只有额度以内的文件，
//!    不必把整个文件夹收完才开始传——40 GB 的文件夹只需要几十 MB 的空余空间。
//!    带哈希的文件（[`stream_field`]）更进一步：字节经内存管道直接喂给库的
//!    `upload_stream`，全程不落盘、不占暂存额度；云端按哈希秒传时库不读输入，
//!    字节的剩余部分就地排空。上传失败的文件：剩余不超过暂存额度就排空后继续
//!    整批，超过（或字段超出清单声明的大小）就中断接收，不再白读浏览器还在发的
//!    几十 GB。
//!
//! 不带 `task` 的 `POST /api/upload` 是旧前端（PWA 还没更新）的形态：整个请求落完
//! 临时盘再整批上传（[`legacy_multipart`]）。

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::extract::Multipart;
use axum::extract::multipart::{Field, MultipartError};
use axum::http::StatusCode;
use cloud139::{ConflictPolicy, Entry, EntryKind, upload::UploadOptions};
use futures::stream::{self, StreamExt, TryStreamExt};
use tokio::io::DuplexStream;
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::core::config::Permission;
use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::core::transfer::{Transfer, TransferKind, TransferStatus};
use crate::schema::base as dto;
use crate::schema::upload::*;
use crate::security::remote::Session;
use crate::utils;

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
/// 流式直传的管道缓冲：库自己按分片（默认 8 MiB）缓冲后再发，管道只负责让接收与
/// 上传错开一两拍，不必装下整个文件——常驻内存始终在单个分片的量级。
const STREAM_PIPE_BUFFER: usize = 1024 * 1024;

/// 单个待上传文件：临时落盘路径 + 携带的相对子路径。
struct UploadItem {
    temp: PathBuf,
    sub_path: String,
}

/// [`begin`] 定下的上传计划：数据请求照它核对文件名与大小，任务只认这一份。
pub struct UploadPlan {
    pub remote_dir: String,
    pub force: bool,
    /// 要上传的条目（已去掉跳过的），保持清单顺序。
    pub files: Vec<PlannedFile>,
    /// begin 时判成「同名同大小、跳过」的条数：任务收尾的备注要用（[`run_streamed`]）。
    pub skipped: usize,
}

/// `POST /api/upload`：浏览器上传的 multipart 数据。
///
/// 带 `?task=<id>`（新前端先经 [`begin`] 登记）：边收边传，见 [`stream`]。
/// 不带：旧前端的形态——表单字段 `path`（远程目录）、`force`（可选）；其余携带
/// `filename` 的字段视为文件。`filename` 可能包含相对子路径（如 `sub/dir/a.txt`，
/// 目录拖拽上传），后端会先对父目录 `mkdir_all`，再把文件传进该父目录。
pub async fn multipart(
    state: Arc<AppState>,
    session: Session,
    query: Option<String>,
    multipart: Multipart,
) -> ApiResult<dto::TaskIdResult> {
    match task_of_query(query.as_deref()) {
        Some(id) => stream(state, session, utils::parse_uuid(id)?, multipart).await,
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
/// 清单的每一项是「相对路径 + 大小」，可带 64 位十六进制的内容 SHA-256（大小写
/// 都收，统一按小写存；形状不对整个请求 400、不建任务）——数据请求时带哈希的
/// 文件走流式直传、不落盘（[`stream_field`]）。对着目标目录的实时列表逐个判
/// （[`classify`]）：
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
    state: Arc<AppState>,
    session: Session,
    mut dto: BeginUploadRequest,
) -> ApiResult<BeginUploadResult> {
    let remote_dir = normalized_dir(&dto.path);
    session.check_path(&remote_dir)?;
    validate_manifest(&mut dto.files, &session)?;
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
    if pre.upload.is_empty() {
        return Ok(BeginUploadResult {
            task_id: None,
            name: None,
            skip: pre.skip,
        });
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
            skipped: pre.skip.len(),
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
    Ok(BeginUploadResult {
        task_id: Some(transfer.id.to_string()),
        name: Some(name),
        skip: pre.skip,
    })
}

/// 清单自检（纯函数，就地规范哈希）：非空、文件名非空、sha256 形状合法、不重复；
/// 账号会话的子路径还必须是安全的相对路径——后端会按它 `mkdir_all` 出云端父目录，
/// 绝不能让它爬出目标目录。哈希大小写都收，统一按小写存（库也按小写比对）。
fn validate_manifest(files: &mut [PlannedFile], session: &Session) -> ApiResult<()> {
    if files.is_empty() {
        return Err(ApiError::bad_request("清单里没有文件"));
    }
    let mut seen = HashSet::with_capacity(files.len());
    for file in files.iter_mut() {
        if file.name.trim().is_empty() {
            return Err(ApiError::bad_request("清单里有空的文件名"));
        }
        if let Some(hash) = &mut file.sha256 {
            if !is_sha256_hex(hash) {
                return Err(ApiError::bad_request(format!(
                    "「{}」的 sha256 不是合法的 64 位十六进制",
                    file.name
                )));
            }
            *hash = hash.to_ascii_lowercase();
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

/// 64 位十六进制 SHA-256（纯函数）：形状校验，大小写都算合法。
/// 与库 `utils::crypto::is_sha256_hex` 同口径（那是 `pub(crate)`，借不到）。
fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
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
    existing: &HashMap<String, Vec<Entry>>,
    force: bool,
) -> PreFlight {
    let mut pre = PreFlight {
        upload: Vec::with_capacity(files.len()),
        skip: Vec::new(),
        conflicts: Vec::new(),
    };
    for file in files {
        let dir = target_dir_of(remote_dir, &file.name);
        let name = utils::basename_of(&file.name);
        let hit = existing
            .get(&dir)
            .and_then(|items| items.iter().find(|item| item.name == name));
        match hit {
            None => pre.upload.push(file.clone()),
            Some(item) if matches!(item.kind, EntryKind::Folder) => {
                pre.conflicts.push((utils::join_remote(&dir, &name), true));
            }
            Some(item) if item.size == Some(file.size) => pre.skip.push(file.name.clone()),
            Some(_) => {
                pre.conflicts.push((utils::join_remote(&dir, &name), false));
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
    let existing: HashMap<String, Vec<Entry>> = stream::iter(parents)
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
        utils::basename_of(&files[0].name)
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

/// 后台待上传的一个文件：落盘暂存（[`Staged::Disk`]）或直传字节流的读端
/// （[`Staged::Stream`]）。
enum Staged {
    /// 已落盘、等待上传的文件。
    Disk {
        item: UploadItem,
        /// 清单声明的大小（也是它占着的暂存额度）。
        size: u64,
    },
    /// 带哈希的文件：读端先入队，字节由生产者边收边泵进来（[`stream_field`]）。
    /// `slot` 是这个文件的结论槽：后台处理结束写入，生产者的泵写失败后取走。
    Stream {
        sub_path: String,
        size: u64,
        sha256: String,
        reader: DuplexStream,
        slot: OutcomeSlot,
    },
}

impl Staged {
    /// multipart 的字段名（也是落点的相对子路径）。
    fn sub_path(&self) -> &str {
        match self {
            Self::Disk { item, .. } => &item.sub_path,
            Self::Stream { sub_path, .. } => sub_path,
        }
    }

    /// 它占着的暂存额度（流式直传不落盘，不占额度）。
    fn reserved(&self) -> u64 {
        match self {
            Self::Disk { size, .. } => *size,
            Self::Stream { .. } => 0,
        }
    }

    /// 落盘的临时文件（流式直传没有）。
    fn temp_path(&self) -> Option<PathBuf> {
        match self {
            Self::Disk { item, .. } => Some(item.temp.clone()),
            Self::Stream { .. } => None,
        }
    }
}

/// 「边收边传」的中转站：请求 handler（生产者）把落完盘的文件排进队列，后台上传
/// （消费者）逐个取走；两边靠额度与通知协同。谁在等谁：
/// - 生产者只在「额度用完」时等（[`Staging::reserve`]），等的是消费者传完一个文件
///   让出额度。此时队列里一定有东西、或消费者正在传——它不会闲着，不会互相死等。
/// - 消费者只在「队列空且生产者还没收尾」时等（[`Staging::next`]）。
/// - 流式条目的泵写失败（读端被松开）时等**结论**：结论写在条目自带的
///   [`OutcomeSlot`] 里，由处理路径落账、由 [`OutcomeGuard`] 兜底——任何原因松开
///   读端，泵都等得到一个结论（或下条的停止原因）。
/// - 任何一方停下（取消 / 出错 / 断开）都置位状态并唤醒对方，对方看状态收场；
///   消费者停手时顺带清空队列——没人认领的流式读端一并丢弃，卡在写管道上的泵
///   随即写失败、先看到停止原因收场，不会挂在没人读的管道上。
#[derive(Default)]
struct Staging {
    inner: Mutex<StagingInner>,
    changed: Notify,
}

#[derive(Default)]
struct StagingInner {
    /// 待上传的条目（先到先传）：落盘的整份文件，或流式直传的管道读端。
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

/// 一个流式文件的结论，由后台在处理结束、读端松开之前落账。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StreamOutcome {
    /// 库没读输入就成功：云端秒传，文件已在云端——字段剩余字节排空后继续。
    Instant,
    /// 库读完了整条流且上传成功：泵要么早已收完字段（正常路径），要么已被超长
    /// 检查拦下——排空是安全默认。
    Consumed,
    /// 上传失败：字段剩余 ≤ [`STAGING_BUDGET`] 排空后继续整批，超过则中断数据请求。
    Failed,
}

/// 一个流式文件的结论槽：[`stream_field`] 创建，生产者（泵）与排队的条目各持一份
/// `Arc`；后台处理结束时写入，泵取走即清空 `outcome`。结论不进任何按名字索引的
/// 表——没有「忘了写」之外的失联方式，也不会随批次攒下一本结论账（见
/// [`OutcomeGuard`]）。
type OutcomeSlot = Arc<Mutex<OutcomeSlotInner>>;

/// [`OutcomeSlot`] 的内部：结论本身 + 「这个条目是否曾经有过结论」的标记。
/// 泵取走结论只清 `outcome`、不动 `ever_settled`——守卫据此区分「落过又取走」
/// （什么都不做）与「从未落账」（补 Failed 兜底）。
#[derive(Default)]
struct OutcomeSlotInner {
    outcome: Option<StreamOutcome>,
    ever_settled: bool,
}

/// 流式条目的结论兜底守卫：出队时经 [`outcome_guard_for`] 建立、迭代体结束时丢弃。
/// 「任何原因松开流式读端，泵都等得到一个结论（或 worker 已停手）」由此成为结构
/// 保证，不依赖每条路径记得落账：
/// - 读端先于守卫松手也没关系（建父目录失败的早退分支、库内部丢弃读端都是这个
///   顺序）：泵写失败后会在结论槽上等，结论晚一点到也能等到；
/// - 守卫的丢弃发生在迭代体结束、worker 再次调用 `staging.next()` 之前——泵的
///   等待必有终点，不会与 worker 等生产者互相等死；
/// - 走到库调用的路径，真结论在守卫丢弃之前写入（`record_outcome` 紧跟库调用
///   返回），兜底抢不到先手；
/// - 条目只要**曾经**有过一个结论（被泵取走也好、还在槽里也好），守卫丢弃就
///   什么都不做；只有从未落账才补 `Failed` 并唤醒等待中的泵。
struct OutcomeGuard {
    slot: OutcomeSlot,
    staging: Arc<Staging>,
}

impl Drop for OutcomeGuard {
    fn drop(&mut self) {
        let mut slot = self.slot.lock().unwrap();
        if !slot.ever_settled {
            slot.outcome = Some(StreamOutcome::Failed);
            slot.ever_settled = true;
            drop(slot);
            self.staging.changed.notify_waiters();
        }
    }
}

/// 出队一个条目时为流式条目挂上结论兜底守卫（落盘条目没有结论可兜）。
/// `run_streamed` 与脱网测试共用这一个构造点。
fn outcome_guard_for(staged: &Staged, staging: &Arc<Staging>) -> Option<OutcomeGuard> {
    match staged {
        Staged::Stream { slot, .. } => Some(OutcomeGuard {
            slot: Arc::clone(slot),
            staging: Arc::clone(staging),
        }),
        Staged::Disk { .. } => None,
    }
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

    /// 流式条目入队：与「后台上传是否已停」在**同一把锁**里判定——worker 已停
    /// （或任务已取消）就不再入队、直接带原因返回。否则读端会留在队列里没人消费，
    /// 而队列唯一的清空时机是 worker 停手，泵会永远挂在写管道上。
    fn push_stream(&self, staged: Staged, transfer: &Arc<Transfer>) -> Result<(), ApiError> {
        if let Some(e) = self.stop_reason(transfer) {
            return Err(e);
        }
        {
            let mut inner = self.inner.lock().unwrap();
            // 与 stop_worker 的「置位 + 清队列」同一把锁：要么条目先入队、随后被
            // 它清掉（读端松手，泵写失败收场），要么这里看到已停、条目根本不进队。
            if let Some(e) = inner.worker_error.clone() {
                return Err(e);
            }
            inner.queue.push_back(staged);
        }
        self.changed.notify_waiters();
        Ok(())
    }

    /// 落账一个流式文件的结论：写进这个文件自己的结论槽（标记「曾落账」，此后
    /// 守卫不再兜底），并唤醒可能正在等结论的泵。
    fn record_outcome(&self, slot: &OutcomeSlot, outcome: StreamOutcome) {
        {
            let mut slot = slot.lock().unwrap();
            slot.outcome = Some(outcome);
            slot.ever_settled = true;
        }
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

    /// 消费者停止（任务收尾时调用，无论成败）：置位原因并**清空队列**——还没被取走
    /// 的流式读端一并丢弃，卡在写管道上的泵随即写失败、按停止原因收场。之后生产者
    /// 不再读请求体（[`Self::push_stream`] 与 [`Self::reserve`] 都会看到原因）。
    fn stop_worker(&self, error: ApiError) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.worker_error = Some(error);
            inner.queue.clear();
        }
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
) -> ApiResult<dto::TaskIdResult> {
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
    received.map(|_| dto::TaskIdResult {
        task_id: id.to_string(),
    })
}

/// 生产者：按清单逐个接收文件字段。清单外的名字、重复的名字、大小对不上的都拒；
/// 带哈希的字段走流式直传（[`stream_field`]）；取消或后台上传已停时立刻停手。
/// `Err` 的原因会交给后台任务写进任务的收尾。
async fn receive(
    transfer: &Arc<Transfer>,
    plan: &UploadPlan,
    staging: &Arc<Staging>,
    upload_dir: &Path,
    multipart: &mut Multipart,
) -> Result<(), ApiError> {
    let mut received = HashSet::with_capacity(plan.files.len());
    let declared = declared_map(&plan.files);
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
        let Some(decl) = declared.get(filename.as_str()) else {
            return Err(ApiError::bad_request(format!("清单外的文件：{filename}")));
        };
        if !received.insert(filename.clone()) {
            return Err(ApiError::bad_request(format!("重复的文件：{filename}")));
        }
        match &decl.sha256 {
            None => {
                staging.reserve(decl.size, transfer).await?;
                let stored = store_field(
                    upload_dir,
                    &filename,
                    field,
                    FieldCheck::Sized {
                        size: decl.size,
                        stop: (staging, transfer),
                    },
                )
                .await;
                match stored {
                    Ok(item) => staging.push(Staged::Disk {
                        item,
                        size: decl.size,
                    }),
                    Err(e) => {
                        staging.release(decl.size);
                        return Err(e);
                    }
                }
            }
            Some(sha256) => {
                stream_field(
                    Arc::clone(transfer),
                    Arc::clone(staging),
                    field,
                    &filename,
                    decl.size,
                    sha256,
                )
                .await?;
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

/// 数据请求按字段名查到的清单项：大小 + 可选哈希。
struct Declared {
    size: u64,
    sha256: Option<String>,
}

/// 清单按名字建表（纯函数）：字段逐个查，别每个都线性扫一遍（大文件夹是几万个文件）。
/// 哈希是路由开关：`Some` 的字段走流式直传（[`stream_field`]），`None` 的落盘暂存。
fn declared_map(files: &[PlannedFile]) -> HashMap<&str, Declared> {
    files
        .iter()
        .map(|file| {
            (
                file.name.as_str(),
                Declared {
                    size: file.size,
                    sha256: file.sha256.clone(),
                },
            )
        })
        .collect()
}

/// 逐块取数的来源：multipart 的一个文件字段，或脱网测试喂的字节队列。
/// 用 trait 对象而不是泛型闭包——泛型闭包跨 await 会踩 Send 推断不收敛的坑
/// （rust-lang/rust#102472）。
trait ChunkSource: Send {
    fn next_chunk(&mut self) -> ChunkFuture<'_>;
}

/// [`ChunkSource::next_chunk`] 的返回：一段字节，或 `None`（这个文件的字段已读完）。
type ChunkFuture<'a> = Pin<Box<dyn Future<Output = Result<Option<Vec<u8>>, ApiError>> + Send + 'a>>;

/// [`stream_field`] 的来源：multipart 的一个文件字段。
struct FieldSource<'a>(Field<'a>);

impl ChunkSource for FieldSource<'_> {
    fn next_chunk(&mut self) -> ChunkFuture<'_> {
        Box::pin(async move {
            match self.0.chunk().await {
                Ok(Some(chunk)) => Ok(Some(chunk.to_vec())),
                Ok(None) => Ok(None),
                Err(e) => {
                    // 浏览器断开（关页面、断网、关机）或请求体损坏：按中断收尾，
                    // 已交出去的字节照传，任务的收尾如实报告。
                    tracing::warn!("上传数据读取中断：{e}");
                    Err(ApiError::partial("上传数据读取中断"))
                }
            }
        })
    }
}

/// 带哈希的文件字段：字节经内存管道直接交给后台上传（库的 `upload_stream`），
/// 服务器磁盘上不落这个文件、不占暂存额度。
///
/// 管道读端先入队（后台按队列顺序取走它、开传），生产者再把字段字节泵进去；管道
/// 装不下就等，TCP 背压原样传导给浏览器。后台松开读端时（秒传没读输入 / 这个文件
/// 上传失败 / 后台整体停手）泵的写随即失败，按结论定夺排空还是中断（[`pump_stream`]）。
/// 管道用 `duplex`：它的 Drop 会关闭两个方向——写端被丢弃时读端按 EOF 收场，读端
/// 被丢弃时写端按 BrokenPipe 失败，两个方向的收尾都不靠人记得显式关闭。
async fn stream_field(
    transfer: Arc<Transfer>,
    staging: Arc<Staging>,
    field: Field<'_>,
    sub_path: &str,
    size: u64,
    sha256: &str,
) -> Result<(), ApiError> {
    let (reader, writer) = tokio::io::duplex(STREAM_PIPE_BUFFER);
    let slot: OutcomeSlot = Arc::default();
    staging.push_stream(
        Staged::Stream {
            sub_path: sub_path.to_string(),
            size,
            sha256: sha256.to_string(),
            reader,
            slot: Arc::clone(&slot),
        },
        &transfer,
    )?;
    let mut source = FieldSource(field);
    pump_stream(
        transfer,
        staging,
        writer,
        &mut source,
        sub_path,
        size,
        &slot,
    )
    .await
}

/// 泵一个文件的字节流：逐块读 `source`、写进管道。写不进（后台已松开这个文件的
/// 读端）时等结论再定夺——秒传 / 库已读完整条流：剩余字节排空后照常返回，让接收
/// 继续下一个字段；上传失败：剩余 ≤ [`STAGING_BUDGET`] 排空继续，超过则带原因中断。
/// 字段累计超过清单声明的大小：立即中断，不无限读下去。任务取消或后台上传已停时
/// 带原因返回，接收随即中断。
async fn pump_stream(
    transfer: Arc<Transfer>,
    staging: Arc<Staging>,
    mut writer: DuplexStream,
    source: &mut dyn ChunkSource,
    sub_path: &str,
    size: u64,
    slot: &OutcomeSlot,
) -> Result<(), ApiError> {
    let mut drained = false;
    let mut pumped = 0u64;
    loop {
        if let Some(e) = staging.stop_reason(&transfer) {
            return Err(e);
        }
        let Some(chunk) = source.next_chunk().await? else {
            break;
        };
        pumped += chunk.len() as u64;
        if pumped > size {
            // 字段比清单声明的还大：剩多少无从得知（秒传时库连读都没读，判不了），
            // 按超长中断，不无限排空；库对正常上传也会以「超过声明的大小」失败它。
            return Err(ApiError::bad_request(format!(
                "「{}」的大小与清单不符：超过声明的 {} 字节",
                utils::basename_of(sub_path),
                size
            )));
        }
        if drained {
            continue;
        }
        if writer.write_all(&chunk).await.is_err() {
            match pump_write_failed(&transfer, &staging, sub_path, slot, size, pumped).await {
                // 文件已在云端（秒传）或库已收完这条流：剩余字节排空后继续。
                Ok(()) => drained = true,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

/// 泵写管道失败后的定夺。写失败 = 后台已松开这个文件的读端，先看该不该整体停手
/// （后台已停 / 任务已取消——读端也可能是被停手时的清队列丢弃的），再等这个文件的
/// 结论：后台在处理结束时写进结论槽；兜底守卫保证这个条目若从未落账也会得到
/// Failed 兜底——泵的等待必有终点。写失败发生时结论可能还没写好，这里等它。
/// 取走的结论用完即弃，不沉淀在任何表里。
///
/// `Ok(())` = 转排空模式继续收完这个字段；`Err` = 带原因中断整个数据请求。
async fn pump_write_failed(
    transfer: &Arc<Transfer>,
    staging: &Staging,
    sub_path: &str,
    slot: &OutcomeSlot,
    size: u64,
    pumped: u64,
) -> Result<(), ApiError> {
    loop {
        if let Some(e) = staging.stop_reason(transfer) {
            return Err(e);
        }
        let notified = staging.changed.notified();
        let outcome = slot.lock().unwrap().outcome.take();
        if let Some(outcome) = outcome {
            return match outcome {
                StreamOutcome::Instant | StreamOutcome::Consumed => Ok(()),
                StreamOutcome::Failed => {
                    let remaining = size - pumped.min(size);
                    if remaining > STAGING_BUDGET {
                        Err(ApiError::partial(format!(
                            "「{}」上传失败，还有约 {} MB 没收到，已中止本次上传",
                            utils::basename_of(sub_path),
                            remaining / (1024 * 1024),
                        )))
                    } else {
                        Ok(())
                    }
                }
            };
        }
        notified.await;
    }
}

/// 包一层管道读端：统计库从这个文件流里实际读走的字节数。
///
/// 读代码得出的依据（vendor/cloud139）：`upload_stream` 从请求进度对象到
/// `create_upload` 之间不读输入；云端秒传时 `pending` 为 `None`、分片上传根本不会
/// 执行——所以「成功且一个字节都没读」就是秒传命中（[`instant_hit`]）。大小与内容
/// 哈希的核对由库自己完成：分片按清单大小 `read_exact`，最后一片提交前校验流结束与
/// SHA-256，任一不符该文件直接失败、不提交云端。
struct CountingReader {
    inner: DuplexStream,
    consumed: Arc<AtomicU64>,
}

impl AsyncRead for CountingReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        let result = Pin::new(&mut this.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &result {
            let read = (buf.filled().len() - before) as u64;
            if read > 0 {
                this.consumed.fetch_add(read, Ordering::Relaxed);
            }
        }
        result
    }
}

/// 秒传命中判定（纯函数）：上传成功但库没有从流里读过任何字节。
/// 0 字节的文件没有可读的东西，不算。
fn instant_hit(size: u64, consumed: u64) -> bool {
    size > 0 && consumed == 0
}

/// 任务收尾的备注（纯函数）：秒传命中与 begin 时的同名跳过合并成一句，
/// 为零的段不出现。
fn instant_note(skipped: usize, instant: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    if skipped > 0 {
        parts.push(format!("{} 项已存在，已跳过", skipped));
    }
    if instant > 0 {
        parts.push(format!("{} 项秒传", instant));
    }
    parts.join("，")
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
    utils::ensure_remote_dir(Arc::clone(&base), plan.remote_dir.clone()).await?;
    let config = state.fresh_config().await?;
    // 专属客户端：绑定进度桥接。
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    // 流式直传的同名口径与落盘路径一致：force 让云端给新文件另分配名字。
    let conflict = if plan.force {
        ConflictPolicy::AllowFileConflict
    } else {
        ConflictPolicy::Reject
    };
    let mut options = UploadOptions::default();
    options.conflict = conflict;
    let mut ensured: HashSet<String> = HashSet::new();
    let mut uploaded: Vec<String> = Vec::new();
    let (mut failed, mut streak, mut first_error) = (0usize, 0usize, None);
    let mut instant = 0usize;
    while let Some(staged) = staging.next(&transfer).await {
        // 先取出收尾要用的字段：下面的异步块会把 staged 移进去。
        let sub_path = staged.sub_path().to_string();
        let reserved = staged.reserved();
        let temp = staged.temp_path();
        // 每个文件传进它自己的落点目录。库上传单个文件只会「传进给定目录」，
        // 全传进 remote_dir 会让目录拖拽上传的文件平铺、子目录建出来是空的。
        let dir = target_dir_of(&plan.remote_dir, &sub_path);
        // 流式条目挂结论兜底守卫：读端可能先于守卫松手（建父目录失败的早退分支、
        // 库内部丢弃都是这个顺序），泵会在结论槽上等；守卫的丢弃发生在回到
        // staging.next() 之前——任何原因没落账（将来的早退、panic）都在这里补上
        // Failed，泵的等待必有终点，不会与 worker 互相等（见 OutcomeGuard）。
        let _outcome_guard = outcome_guard_for(&staged, &staging);
        let outcome: ApiResult<bool> = async {
            if dir != plan.remote_dir && !ensured.contains(&dir) {
                ensured.insert(dir.clone());
                // 瞬时失败时摘掉记号，同一个目录的下一个文件还会重试建。
                if let Err(e) = utils::ensure_remote_dir(Arc::clone(&base), dir.clone()).await {
                    ensured.remove(&dir);
                    return Err(e.into());
                }
            }
            match staged {
                Staged::Disk { item, .. } => client
                    .personal()
                    .upload_with_options(&item.temp, &dir, options)
                    .await
                    .map(|_| false)
                    .map_err(ApiError::from),
                Staged::Stream {
                    size,
                    sha256,
                    reader,
                    slot,
                    ..
                } => {
                    // 直传的云端路径带文件名：库按最后一段作云端名、按它的父目录查同名冲突。
                    let remote = utils::join_remote(&dir, &utils::basename_of(&sub_path));
                    let consumed = Arc::new(AtomicU64::new(0));
                    let reader = CountingReader {
                        inner: reader,
                        consumed: Arc::clone(&consumed),
                    };
                    let result = client
                        .personal()
                        .upload_stream(&remote, reader, size, &sha256, conflict)
                        .await;
                    // 库返回后立即落账真结论——读端此刻已随库内部丢弃，泵可能
                    // 已经写失败、正在结论槽上等，notify 即刻唤醒它；随后泵按
                    // 结论决定排空剩余字节还是中断数据请求。
                    let settled = match &result {
                        Err(_) => StreamOutcome::Failed,
                        Ok(()) if instant_hit(size, consumed.load(Ordering::Relaxed)) => {
                            StreamOutcome::Instant
                        }
                        Ok(()) => StreamOutcome::Consumed,
                    };
                    staging.record_outcome(&slot, settled);
                    result
                        .map(|_| instant_hit(size, consumed.load(Ordering::Relaxed)))
                        .map_err(ApiError::from)
                }
            }
        }
        .await;
        // 落盘的暂存文件无论成败都删；额度无论成败都让出（流式直传没占额度）。
        if let Some(temp) = temp {
            drop_staged(&temp).await;
        }
        staging.release(reserved);
        match outcome {
            Ok(hit) => {
                uploaded.push(sub_path);
                if hit {
                    instant += 1;
                }
                streak = 0;
            }
            Err(e) => {
                tracing::warn!("「{}」上传失败：{}", sub_path, e.message);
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
        None => {
            // 秒传命中是「成功但有细节」：备注写明几项走了秒传（连同 begin 时的同名跳过）。
            if instant > 0 {
                transfer.set_note(instant_note(plan.skipped, instant));
            }
            Ok(())
        }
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
) -> ApiResult<dto::TaskIdResult> {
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
        utils::basename_of(&items[0].sub_path)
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
    Ok(dto::TaskIdResult {
        task_id: transfer.id.to_string(),
    })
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
pub async fn local(state: Arc<AppState>, dto: LocalUploadRequest) -> ApiResult<dto::TaskIdResult> {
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
    Ok(dto::TaskIdResult {
        task_id: transfer.id.to_string(),
    })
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
    session.is_account() && !session.has(Permission::Overwrite)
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
        Some((parent, _)) if !parent.is_empty() => utils::join_remote(remote_dir, parent),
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
            .then(|| utils::join_remote(dir, name))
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
    let base = utils::sanitize_filename(&utils::basename_of(filename));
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
            utils::basename_of(filename)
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
            utils::ensure_remote_dir(Arc::clone(&base), dir).await?;
        }
    }
    // 专属客户端：绑定进度桥接。
    let config = state.fresh_config().await?;
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    let mut options = UploadOptions::default();
    options.conflict = if force {
        ConflictPolicy::AllowFileConflict
    } else {
        ConflictPolicy::Reject
    };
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
            .map(|item| utils::basename_of(&item.sub_path))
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
    utils::ensure_remote_dir(Arc::clone(&base), remote_dir.clone()).await?;
    let config = state.fresh_config().await?;
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    let mut options = UploadOptions::default();
    options.conflict = if force {
        ConflictPolicy::AllowFileConflict
    } else {
        ConflictPolicy::Reject
    };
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
#[path = "../../test/service/upload.rs"]
mod tests;
