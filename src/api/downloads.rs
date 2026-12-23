//! 云端下载。
//!
//! 浏览器保存（任何会话）：
//! - 单个文件不经过本进程：[`crate::api::files::download`] 把对象存储的预签名
//!   直链交给前端，浏览器直接连对象存储取字节（直链不绑定 IP，见 vendor 补丁清单）。
//! - `POST /api/downloads` 登记一个待下发任务，`GET /api/downloads/{id}` 流式下发：
//!   浏览器一连上就开始收字节——文件原样透传；目录边从云端拉边打包成 zip
//!   （[`crate::zip_stream`]，不压缩，响应长度可以预先算出）。任务的进度 =
//!   已推给浏览器的文件字节。
//! - 中途出错（云端读失败、浏览器断开、用户取消）就掐断连接：带 `Content-Length`
//!   的响应少发了字节，浏览器才会把下载标成失败，不会把半个文件当完整的存下来。
//!
//! 下载到运行 Cirrus 的那台电脑的文件夹（仅本机直连）：`POST /api/downloads/local`。

use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::{Extension, Json};
use bytes::Bytes;
use cloud139::{
    ClientError, Cloud139, DownloadOptions, EntryKind, FileId, FileItem, OpenFileOptions,
    OpenedFile,
};
use futures::StreamExt;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;

use super::dto;
use crate::transfer::{Transfer, TransferKind, TransferStatus};
use crate::util;
use crate::zip_stream::{ZipEntry, ZipStream};

/// 生产者与响应体之间的管道容量。
const PIPE_BYTES: usize = 256 * 1024;
/// 登记后浏览器一直没来取：到点作废，不留永远的 pending。
const PENDING_TTL: Duration = Duration::from_secs(60);

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CreateDownloadDto {
    /// 要下发的云端路径（文件或目录）。
    pub remote_path: String,
}

/// `POST /api/downloads`：登记一个待下发任务（`pending`）。真正的列目录与下发在
/// `GET /api/downloads/{id}` 里做——浏览器一连上就开始收字节。
pub async fn create(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<CreateDownloadDto>,
) -> ApiResult<Json<dto::TaskIdResult>> {
    let path = dto.remote_path.trim().to_string();
    if path.is_empty() || path == "/" {
        return Err(ApiError::bad_request("remote_path 不能为空或根目录"));
    }
    session.check_path(&path)?;
    let name = util::basename_of(&path);
    let transfer = state.register_transfer(TransferKind::Download, name, path);
    // 登记发起的账号（本机 / 主人是 None）：任务列表与事件按发起者隔离。
    transfer.set_owner(session.account_name().map(str::to_string));
    {
        let state = Arc::clone(&state);
        let watch = Arc::clone(&transfer);
        tokio::spawn(async move {
            tokio::time::sleep(PENDING_TTL).await;
            if watch.expire_pending() {
                state.emit_transfer(&watch, true);
            }
        });
    }
    Ok(Json(dto::TaskIdResult {
        task_id: transfer.id.to_string(),
    }))
}

// ---------- 下发计划 ----------

/// 一个待下发的云端条目。
struct PlanEntry {
    /// 列表给的文件 ID；没有就按路径打开。
    id: Option<FileId>,
    /// 云端完整路径。
    path: String,
    /// zip 里的相对路径（目录以 `/` 结尾）。
    rel: String,
    size: u64,
    modified: Option<chrono::DateTime<chrono::Utc>>,
    dir: bool,
}

/// `GET /api/downloads/{id}` 的下发计划。
struct Plan {
    /// 目录：打包下载的文件名；文件：`None`（原样透传）。
    zip_name: Option<String>,
    entries: Vec<PlanEntry>,
    /// 列不出来的子目录。
    problems: Vec<String>,
}

fn zip_entries_of(plan: &Plan) -> Vec<ZipEntry> {
    plan.entries
        .iter()
        .map(|entry| ZipEntry {
            name: entry.rel.clone(),
            size: entry.size,
            modified: entry.modified,
            dir: entry.dir,
        })
        .collect()
}

/// 顶层条目：列父目录找它（走目录缓存，写操作会失效它）。找不到 → 404。
async fn collect_plan(state: &Arc<AppState>, path: &str) -> ApiResult<Plan> {
    let name = util::basename_of(path);
    let parent = util::parent_of(path).unwrap_or_else(|| "/".to_string());
    let (_, items) = state.dir_items(&parent).await?;
    let Some(top) = items.iter().find(|item| item.name == name) else {
        return Err(ApiError::not_found("云端条目不存在"));
    };
    if !matches!(top.kind, EntryKind::Folder) {
        return Ok(Plan {
            zip_name: None,
            entries: vec![PlanEntry {
                id: top.id.clone(),
                path: path.to_string(),
                rel: name.clone(),
                size: top.size.unwrap_or(0),
                modified: top.modified,
                dir: false,
            }],
            problems: Vec::new(),
        });
    }
    let mut plan = Plan {
        zip_name: Some(format!("{name}.zip")),
        entries: Vec::new(),
        problems: Vec::new(),
    };
    walk(state, path.to_string(), String::new(), &mut plan).await;
    Ok(plan)
}

/// 递归列出目录树（目录缓存与墓碑照常生效），深度优先、同级按名字排序。
/// 某个子目录列不出来不影响其它分支：记下来，下发前按失败收场。
fn walk<'a>(
    state: &'a Arc<AppState>,
    dir: String,
    rel_prefix: String,
    plan: &'a mut Plan,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let items = match state.dir_items(&dir).await {
            Ok((_, items)) => items,
            Err(e) => {
                plan.problems.push(format!("{dir}（{}）", e.message));
                return;
            }
        };
        append_children(&items, &dir, &rel_prefix, &mut plan.entries);
        for item in items
            .iter()
            .filter(|item| matches!(item.kind, EntryKind::Folder))
        {
            let child = format!("{}/{}", dir.trim_end_matches('/'), item.name);
            let rel = format!("{rel_prefix}{}/", item.name);
            walk(state, child, rel, plan).await;
        }
    })
}

/// 把一个目录的直属条目追加进计划：按名字排序；名字不能安全地当路径段的跳过。
fn append_children(items: &[FileItem], dir: &str, rel_prefix: &str, entries: &mut Vec<PlanEntry>) {
    let mut sorted: Vec<&FileItem> = items.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    for item in sorted {
        let name = &item.name;
        if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\\']) {
            tracing::warn!("跳过名字不安全的云端条目：{dir}/{name:?}");
            continue;
        }
        let dir_entry = matches!(item.kind, EntryKind::Folder);
        entries.push(PlanEntry {
            id: item.id.clone(),
            path: format!("{}/{}", dir.trim_end_matches('/'), name),
            rel: if dir_entry {
                format!("{rel_prefix}{name}/")
            } else {
                format!("{rel_prefix}{name}")
            },
            size: if dir_entry { 0 } else { item.size.unwrap_or(0) },
            modified: item.modified,
            dir: dir_entry,
        });
    }
}

// ---------- 流式下发 ----------

/// `GET /api/downloads/{id}`：流式下发任务对应的云端条目。
///
/// 一个任务只能被取一次（浏览器一连上就认领 `pending` → `running`）；再次 `GET`
/// 得 409。文件原样透传，目录边拉边打包成 zip。
pub async fn serve(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Response> {
    let id = util::parse_uuid(&id)?;
    let transfer = state
        .transfers
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    if !transfer.claim_pending() {
        let reason = match transfer.status() {
            TransferStatus::Running => "任务正在下发",
            TransferStatus::Finished => "任务已结束",
            TransferStatus::Failed => "任务已失败",
            _ => "任务已取消",
        };
        return Err(ApiError::conflict(reason));
    }
    let plan = match collect_plan(&state, &transfer.target).await {
        Ok(plan) => plan,
        Err(e) => return Err(fail(&state, &transfer, e)),
    };
    let client = match state.client().await {
        Ok(client) => client,
        Err(e) => return Err(fail(&state, &transfer, e)),
    };
    transfer.add_total(
        plan.entries
            .iter()
            .filter(|entry| !entry.dir)
            .map(|entry| entry.size)
            .sum::<u64>() as i64,
    );

    let (disposition, mime, length) = match &plan.zip_name {
        Some(zip_name) => (
            util::attachment_disposition(zip_name),
            "application/zip".to_string(),
            crate::zip_stream::archive_len(&zip_entries_of(&plan)),
        ),
        None => {
            let entry = &plan.entries[0];
            (
                util::attachment_disposition(&entry.rel),
                util::mime_of(&entry.rel),
                entry.size,
            )
        }
    };

    // 字节经管道从阻塞线程里的生产者流向响应体：读端随响应体走，浏览器一断开
    // 读端就被丢弃，生产者下一次写就失败。
    let (reader, writer) = tokio::io::duplex(PIPE_BYTES);
    let outcome: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    {
        let outcome = Arc::clone(&outcome);
        let (state, client, transfer) = (
            Arc::clone(&state),
            Arc::clone(&client),
            Arc::clone(&transfer),
        );
        tokio::task::spawn_blocking(move || {
            let handle = Handle::current();
            let result = {
                let mut out = BlockingWriter {
                    inner: writer,
                    handle: handle.clone(),
                };
                let result = match &plan.zip_name {
                    // 有子目录列不出来：包里缺分支、长度也对不上，一个字节都不发。
                    Some(_) if !plan.problems.is_empty() => Err(Stop::Failed(format!(
                        "有 {} 个子目录没能列出：{}",
                        plan.problems.len(),
                        plan.problems.join("；")
                    ))),
                    Some(_) => write_zip(&handle, &state, &client, &transfer, &plan, &mut out),
                    None => copy_raw(
                        &handle,
                        &state,
                        &client,
                        &transfer,
                        &plan.entries[0],
                        &mut out,
                    ),
                };
                // 结果要在管道写端丢弃之前记下：读端看到 EOF 时据此决定正常结束还是掐断。
                if let Err(Stop::Failed(message)) = &result {
                    *outcome.lock().unwrap() = Some(message.clone());
                }
                result
            };
            match result {
                Ok(()) => transfer.complete(Ok(())),
                Err(Stop::Failed(message)) => transfer.complete(Err(message)),
                Err(Stop::Cancelled) => transfer.mark_cancelled(),
            }
            state.emit_transfer(&transfer, true);
        });
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CONTENT_LENGTH, length.to_string())
        .header(header::CACHE_CONTROL, "no-store")
        .body(body_stream(reader, outcome))
        .map_err(|e| ApiError::internal(format!("构造响应失败：{e}")))
}

/// 任务没能开始下发（列目录失败、未登录……）：任务按失败收场，并把错误回给请求方。
fn fail(state: &AppState, transfer: &Transfer, e: ApiError) -> ApiError {
    transfer.complete(Err(e.message.clone()));
    state.emit_transfer(transfer, true);
    e
}

/// 生产者的两种异常收场（`Ok(())` 是正常写完）。
enum Stop {
    /// 用户取消，或浏览器断开了连接（写管道失败）。
    Cancelled,
    Failed(String),
}

fn io_stop(e: io::Error) -> Stop {
    if e.kind() == io::ErrorKind::BrokenPipe {
        Stop::Cancelled
    } else {
        Stop::Failed(e.to_string())
    }
}

/// 响应体那头：读管道。EOF 时看生产者的结果——失败就回一个错误，连接才会被掐断，
/// 浏览器才会把下载标成失败。
fn body_stream(reader: DuplexStream, outcome: Arc<Mutex<Option<String>>>) -> Body {
    let stream = futures::stream::unfold(
        (reader, vec![0u8; 64 * 1024], outcome),
        |(mut reader, mut buf, outcome)| async move {
            let item = match reader.read(&mut buf).await {
                Ok(0) => match outcome.lock().unwrap().clone() {
                    Some(message) => Err(io::Error::other(message)),
                    None => return None,
                },
                Ok(n) => Ok(Bytes::copy_from_slice(&buf[..n])),
                Err(e) => Err(e),
            };
            Some((item, (reader, buf, outcome)))
        },
    );
    Body::from_stream(stream)
}

/// 阻塞线程里的写端：每次写都经 `block_on` 进管道，管道满了就等响应体那头读走
/// （背压）；读端被丢弃后写失败。
struct BlockingWriter {
    inner: DuplexStream,
    handle: Handle,
}

impl Write for BlockingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.handle
            .block_on(self.inner.write_all(buf))
            .map(|_| buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.handle.block_on(self.inner.flush())
    }
}

/// 打开一个云端文件。
fn open(
    handle: &Handle,
    client: &Cloud139,
    entry: &PlanEntry,
) -> Result<Pin<Box<OpenedFile>>, Stop> {
    let personal = client.personal();
    let opened: OpenedFile = match &entry.id {
        Some(id) => handle.block_on(personal.open_file_by_id(id, OpenFileOptions::default())),
        None => {
            let path = entry.path.clone();
            handle.block_on(personal.open_file_with_options(&path, OpenFileOptions::default()))
        }
    }
    .map_err(cloud_stop(entry))?;
    Ok(Box::pin(opened))
}

fn cloud_stop(entry: &PlanEntry) -> impl Fn(ClientError) -> Stop + '_ {
    move |e: ClientError| Stop::Failed(format!("{}：{}", entry.rel, ApiError::from(e).message))
}

/// 从打开的云端文件逐块读、喂给 `write`；返回读到的总字节数。
fn pump(
    handle: &Handle,
    state: &AppState,
    client: &Cloud139,
    transfer: &Transfer,
    entry: &PlanEntry,
    mut write: impl FnMut(&[u8]) -> Result<(), Stop>,
) -> Result<u64, Stop> {
    let mut body = open(handle, client, entry)?;
    let mut written = 0u64;
    while let Some(chunk) = handle.block_on(body.next()) {
        if transfer.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        let bytes = chunk.map_err(cloud_stop(entry))?;
        write(&bytes)?;
        written += bytes.len() as u64;
        transfer.add_processed(bytes.len() as i64);
        state.emit_transfer(transfer, false);
    }
    Ok(written)
}

/// 目录：边拉边打包。条目长度按列表大小写进了 zip，实际字节数不符时
/// [`ZipStream::write`] 会拒绝，整体失败。
fn write_zip(
    handle: &Handle,
    state: &AppState,
    client: &Cloud139,
    transfer: &Transfer,
    plan: &Plan,
    out: &mut BlockingWriter,
) -> Result<(), Stop> {
    let mut zip = ZipStream::new(out, zip_entries_of(plan));
    for entry in &plan.entries {
        if transfer.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        if entry.dir {
            zip.add_directory().map_err(io_stop)?;
            continue;
        }
        zip.start_file().map_err(io_stop)?;
        pump(handle, state, client, transfer, entry, |bytes| {
            zip.write_all(bytes).map_err(io_stop)
        })?;
        zip.finish_file().map_err(io_stop)?;
    }
    zip.finish().map_err(io_stop)?;
    Ok(())
}

/// 文件：原样透传。响应声明了 `Content-Length`，字节数与列表不符只能整体失败。
fn copy_raw(
    handle: &Handle,
    state: &AppState,
    client: &Cloud139,
    transfer: &Transfer,
    entry: &PlanEntry,
    out: &mut BlockingWriter,
) -> Result<(), Stop> {
    let written = pump(handle, state, client, transfer, entry, |bytes| {
        out.write_all(bytes).map_err(io_stop)
    })?;
    if written != entry.size {
        return Err(Stop::Failed(format!(
            "{}：实际 {written} 字节与列表的 {} 字节不符",
            entry.rel, entry.size
        )));
    }
    Ok(())
}

/// `DELETE /api/downloads/{id}`：取消任务并从列表移除。
pub async fn remove(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<dto::OkResult>> {
    let id = util::parse_uuid(&id)?;
    let transfer = state
        .transfers
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    if transfer.is_active() {
        transfer.abort();
        state.emit_transfer(&transfer, true);
    }
    state.transfers.lock().unwrap().remove(&id);
    Ok(Json(dto::OkResult { ok: true }))
}

// ---------- 下载到本机文件夹 ----------

#[derive(Deserialize, schemars::JsonSchema)]
pub struct LocalDownloadDto {
    /// 云端路径（文件或目录）。
    pub paths: Vec<String>,
    /// 已存在的本机目标目录。
    pub local_dir: String,
    /// 覆盖同名目标；缺省跳过。
    #[serde(default)]
    pub overwrite: bool,
}

/// 校验并规范化云端路径列表：去首尾空白，拒绝空串与根目录。
fn validate_remote_paths(raw: &[String]) -> ApiResult<Vec<String>> {
    if raw.is_empty() {
        return Err(ApiError::bad_request("paths 不能为空"));
    }
    let mut paths = Vec::with_capacity(raw.len());
    for item in raw {
        let path = item.trim().to_string();
        if util::basename_of(&path).is_empty() {
            return Err(ApiError::bad_request("paths 不能包含根目录或空路径"));
        }
        paths.push(path);
    }
    Ok(paths)
}

/// `POST /api/downloads/local`：下载到本机文件夹（后台任务，进度走 SSE）。
/// `{paths: [...], local_dir, overwrite?}` → `{task_id}`。
pub async fn local(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<LocalDownloadDto>,
) -> ApiResult<Json<dto::TaskIdResult>> {
    let paths = validate_remote_paths(&dto.paths)?;
    let trimmed_dir = dto.local_dir.trim();
    let local_dir = PathBuf::from(trimmed_dir);
    let is_dir = tokio::fs::metadata(&local_dir)
        .await
        .map(|meta| meta.is_dir())
        .unwrap_or(false);
    if !is_dir {
        return Err(ApiError::bad_request("本地目录不存在"));
    }
    let name = if paths.len() == 1 {
        util::basename_of(&paths[0])
    } else {
        format!("下载 {} 项", paths.len())
    };
    let transfer = state.register_transfer(TransferKind::Download, name, trimmed_dir);

    let task_transfer = Arc::clone(&transfer);
    let task = local_download_task(
        Arc::clone(&state),
        task_transfer,
        paths,
        local_dir,
        dto.overwrite,
    );
    let handle = tokio::spawn(task);
    transfer.attach_handle(handle);
    Ok(Json(dto::TaskIdResult {
        task_id: transfer.id.to_string(),
    }))
}

/// 本机下载的后台任务体（库 future 的 Send 推断受 rustc #102472 影响，
/// 传输链路统一放入阻塞线程 + `block_on` 执行以绕过）。
async fn local_download_task(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    paths: Vec<String>,
    local_dir: PathBuf,
    overwrite: bool,
) {
    transfer.set_status(TransferStatus::Running, None);
    state.emit_transfer(&transfer, true);
    let result = {
        let state = Arc::clone(&state);
        let transfer = Arc::clone(&transfer);
        match tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(run_local_download(
                state, transfer, paths, local_dir, overwrite,
            ))
        })
        .await
        {
            Ok(inner) => inner,
            Err(e) => Err(ApiError::internal(format!("任务线程异常：{e}"))),
        }
    };
    // 收尾前结算：取消 / 出错中断后还没轮到的条目，预登记的字节从总量里扣掉。
    transfer.settle_planned();
    transfer.complete(result.map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
}

/// 每个条目的完整大小（目录含整棵树，走目录缓存与墓碑），用来在开工前预登记整批的
/// 字节。同名会被跳过的条目不必统计（省掉一次列目录）；列不出来 / 不存在的按 0 计——
/// 轮到它时库会如实报错，进度额度由结算兜底。
async fn planned_sizes(
    state: &Arc<AppState>,
    paths: &[String],
    local_dir: &Path,
    overwrite: bool,
) -> Vec<u64> {
    let mut sizes = Vec::with_capacity(paths.len());
    for remote in paths {
        let skipped = !overwrite
            && tokio::fs::symlink_metadata(local_dir.join(util::basename_of(remote)))
                .await
                .is_ok();
        let size = if skipped {
            0
        } else {
            match collect_plan(state, remote).await {
                Ok(plan) => plan_bytes_of(&plan),
                Err(e) => {
                    tracing::warn!(
                        "「{}」没能预先统计大小：{}",
                        util::basename_of(remote),
                        e.message
                    );
                    0
                }
            }
        };
        sizes.push(size);
    }
    sizes
}

/// 一份下发计划里的文件字节总数（目录条目不计）。
fn plan_bytes_of(plan: &Plan) -> u64 {
    plan.entries
        .iter()
        .filter(|entry| !entry.dir)
        .map(|entry| entry.size)
        .fold(0u64, u64::saturating_add)
}

/// 一个条目结算时应退回的预登记额度（纯函数）：预登记了 `planned`、进度工厂实际
/// 领走 `consumed`，多登记的退回；领走更多的（统计后云端内容变多）不退。
fn unused_plan(planned: u64, consumed: u64) -> i64 {
    planned.saturating_sub(consumed) as i64
}

async fn run_local_download(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    paths: Vec<String>,
    local_dir: PathBuf,
    overwrite: bool,
) -> Result<(), ApiError> {
    let config = state.fresh_config().await?;
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    // 整批的大小开工前就登记（见 `Transfer::plan_bytes`）：逐个条目开工时才累计总量的话，
    // 每下完一个条目「已传」都恰好追平「总量」，进度条在条目之间反复跳到 100% 再回落。
    let plans = planned_sizes(&state, &paths, &local_dir, overwrite).await;
    transfer.plan_bytes(plans.iter().sum::<u64>().min(i64::MAX as u64) as i64);
    let total = paths.len();
    let (mut downloaded, mut skipped, mut failed) = (0usize, 0usize, 0usize);
    let mut first_error: Option<String> = None;
    for (remote, planned) in paths.iter().zip(&plans) {
        // 取消后不再开始新条目；正在下载的单个文件由库原子落盘或失败。
        if transfer.cancel.is_cancelled() {
            break;
        }
        let left = transfer.planned_left();
        match download_one(&client, &transfer, remote, &local_dir, overwrite).await {
            Ok(true) => downloaded += 1,
            Ok(false) => skipped += 1,
            Err(e) => {
                tracing::warn!("「{}」下载失败：{}", util::basename_of(remote), e.message);
                failed += 1;
                if first_error.is_none() {
                    first_error = Some(e.message);
                }
            }
        }
        // 这一项预登记了 `planned`、处理期间被进度工厂实际领走 `left - 剩余`：多登记的
        // 部分（同名跳过、内容变少）立即退回，总量跟着现实走，不必等到收尾才结算。
        let consumed = (left - transfer.planned_left()).max(0) as u64;
        transfer.release_planned(unused_plan(*planned, consumed));
    }
    // 三种收尾：全成功；有跳过无失败（成功 + 备注）；有失败（失败 + 全部统计）。
    match finish_of(total, downloaded, skipped, failed, first_error.as_deref()) {
        Finish::Succeeded => Ok(()),
        Finish::SucceededWithNote(note) => {
            transfer.set_note(note);
            Ok(())
        }
        Finish::Failed(message) => Err(ApiError::partial(message)),
    }
}

/// 下载单个云端条目到 `local_dir/<名字>`；返回 `Ok(false)` 表示同名冲突被跳过。
async fn download_one(
    client: &cloud139::Cloud139,
    transfer: &Transfer,
    remote: &str,
    local_dir: &Path,
    overwrite: bool,
) -> Result<bool, ApiError> {
    let name = util::basename_of(remote);
    let target = local_dir.join(&name);
    // 未开覆盖且目标已存在 → 跳过该项。
    let target_exists = tokio::fs::symlink_metadata(&target).await.is_ok();
    if target_exists && !overwrite {
        return Ok(false);
    }
    // 覆盖模式：先把旧目标原子改名挪开（文件 / 目录通用，同卷改名瞬间完成），
    // 下载失败或取消时改回原名，中途失败不弄丢旧文件。
    let mut replace = Replacement {
        target: target.clone(),
        aside: None,
    };
    if target_exists {
        replace.move_old_aside(transfer).await?;
    }
    // 先按单文件下载：库内先落临时文件再原子改名，失败不留半个文件；
    // 目录会得到 UnsupportedDownloadDirectory（尚无任何本地写入），再走暂存目录。
    let options = DownloadOptions::to_path(&target);
    match client
        .personal()
        .download_with_options(remote, options)
        .await
    {
        Ok(()) => {
            replace.commit().await;
            Ok(true)
        }
        Err(ClientError::UnsupportedDownloadDirectory) => {
            download_directory(client, transfer, remote, &replace, &name, local_dir).await
        }
        Err(e) => {
            replace.restore().await;
            Err(e.into())
        }
    }
}

/// 递归下载目录（保持云端结构，不打包 zip）：先下到同级暂存目录，
/// 成功后改名就位；失败或取消都不把半个目录当成品留给用户。
async fn download_directory(
    client: &cloud139::Cloud139,
    transfer: &Transfer,
    remote: &str,
    replace: &Replacement,
    name: &str,
    local_dir: &Path,
) -> Result<bool, ApiError> {
    // 暂存目录与目标同卷，改名近乎瞬时；登记进任务清理列表，
    // 中途取消时由 `DELETE /api/transfers/{id}` 兜底删除。
    let staging = local_dir.join(format!(
        ".cirrus-dl-{}-{}",
        Uuid::new_v4().simple(),
        util::sanitize_filename(name)
    ));
    transfer.register_cleanup(staging.clone());
    let options = DownloadOptions::to_path(&staging).with_recursive();
    match client
        .personal()
        .download_with_options(remote, options)
        .await
    {
        Ok(()) => {
            // 目标位已被旧目标挪开（或本就空闲）；改名失败按该项失败处理。
            if let Err(e) = tokio::fs::rename(&staging, &replace.target).await {
                let _ = tokio::fs::remove_dir_all(&staging).await;
                replace.restore().await;
                return Err(ApiError::internal(format!("下载目录无法就位：{e}")));
            }
            replace.commit().await;
            Ok(true)
        }
        Err(e) => {
            // 失败 / 取消：清掉暂存目录，并把旧目标改回原名。
            let _ = tokio::fs::remove_dir_all(&staging).await;
            replace.restore().await;
            Err(e.into())
        }
    }
}

/// 整批任务的收尾方式。
#[derive(Debug, PartialEq, Eq)]
enum Finish {
    /// 全部下载成功，无备注。
    Succeeded,
    /// 成功收尾但带备注（有跳过项；跳过不算失败）。
    SucceededWithNote(String),
    /// 失败收尾，消息带全部统计与首个错误详情。
    Failed(String),
}

/// 判定整批任务的收尾方式（`(失败数, 跳过数) → 收尾`，纯函数供单测对照）：
/// 有失败项一律失败收尾；无失败但有跳过 → 成功 + 备注（全部跳过时 N 即总数）；
/// 其余为纯粹成功。
fn finish_of(
    total: usize,
    downloaded: usize,
    skipped: usize,
    failed: usize,
    first_error: Option<&str>,
) -> Finish {
    if failed > 0 {
        return Finish::Failed(failure_message(
            total,
            downloaded,
            skipped,
            failed,
            first_error,
        ));
    }
    if skipped > 0 {
        return Finish::SucceededWithNote(format!("{skipped} 项已存在，已跳过"));
    }
    Finish::Succeeded
}

/// 失败收尾的完整统计消息（仅在有失败项时使用）。
fn failure_message(
    total: usize,
    downloaded: usize,
    skipped: usize,
    failed: usize,
    first_error: Option<&str>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if downloaded > 0 {
        parts.push(format!("已下载 {downloaded} 项"));
    }
    if skipped > 0 {
        parts.push(format!("同名跳过 {skipped} 项"));
    }
    let mut part = format!("失败 {failed} 项");
    if let Some(err) = first_error {
        part.push_str(&format!("（首个错误：{err}）"));
    }
    parts.push(part);
    format!("共 {total} 项：{}", parts.join("，"))
}

/// 单项目标的「安全替换」（覆盖模式）：旧目标先原子改名挪开，新内容完整就位后
/// 再删旧副本；下载失败或取消时把旧目标改回原名，中途失败不弄丢旧文件。
///
/// 步骤顺序（供单测对照）：
/// 1. [`Replacement::move_old_aside`]：`target → aside`（同级 `.cirrus-old-<uuid>-<名字>`，
///    同卷改名原子完成）。挪开失败（被占用等）即该项失败、不下载。
/// 2. 新内容就位（文件直接下到 target；目录下到暂存目录后改名就位）。
/// 3. 成功 → [`Replacement::commit`]：删除挪开的旧副本（删除失败只警告，
///    新内容已完整就位，仍算成功）。
///    失败/取消 → [`Replacement::restore`]：旧副本改回原名。
///
/// aside 会登记进任务清理列表兜底：任务被 abort、没走到恢复逻辑时，残留的
/// 旧副本由 `DELETE /api/transfers/{id}` 清理掉——**兜底路径下旧文件仍会丢失**
/// （清理即删除），正常失败路径必须走 `restore` 改回原名。
struct Replacement {
    /// 下载就位的目标路径。
    target: PathBuf,
    /// 旧目标挪开后的路径；`None` 表示目标本就空闲（全新落位）。
    aside: Option<PathBuf>,
}

impl Replacement {
    /// 目标已存在时把它挪开，返回是否发生了挪动。
    async fn move_old_aside(&mut self, transfer: &Transfer) -> Result<bool, ApiError> {
        if tokio::fs::symlink_metadata(&self.target).await.is_err() {
            return Ok(false);
        }
        let name = self
            .target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "item".to_string());
        let parent = self
            .target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let aside = parent.join(format!(
            ".cirrus-old-{}-{}",
            Uuid::new_v4().simple(),
            util::sanitize_filename(&name)
        ));
        match tokio::fs::rename(&self.target, &aside).await {
            Ok(()) => {}
            // 判定与挪开之间目标被外部删掉：当无旧目标处理。
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => {
                return Err(ApiError::internal(format!(
                    "无法挪开旧目标 {}：{e}",
                    self.target.display()
                )));
            }
        }
        transfer.register_cleanup(aside.clone());
        self.aside = Some(aside);
        Ok(true)
    }

    /// 新内容已完整就位：删除挪开的旧副本。删除失败不影响该项成功，
    /// 只留一个 `.cirrus-old-*` 残留并记警告，可手动清理。
    async fn commit(&self) {
        if let Some(aside) = &self.aside
            && let Err(e) = remove_any(aside).await
        {
            tracing::warn!("删除旧副本 {} 失败，可手动清理：{e}", aside.display());
        }
    }

    /// 下载 / 就位失败或取消：把旧副本改回原名（尽力而为；改回失败时旧副本
    /// 仍留在 aside 路径，靠清理兜底或手动恢复）。
    async fn restore(&self) {
        if let Some(aside) = &self.aside
            && let Err(e) = tokio::fs::rename(aside, &self.target).await
        {
            tracing::warn!("恢复旧目标 {} 失败：{e}", aside.display());
        }
    }
}

/// 删除文件或目录树（旧副本可能是任意形态）。
async fn remove_any(path: &Path) -> std::io::Result<()> {
    let meta = tokio::fs::symlink_metadata(path).await?;
    if meta.is_dir() {
        tokio::fs::remove_dir_all(path).await
    } else {
        tokio::fs::remove_file(path).await
    }
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // POST /api/downloads：登记待下发的任务（GET /api/downloads/{id} 是文件流，不登记）
    c.request::<CreateDownloadDto>("POST /api/downloads");
    c.response::<dto::TaskIdResult>("POST /api/downloads");
    // DELETE /api/downloads/{id}：取消并移除
    c.response::<dto::OkResult>("DELETE /api/downloads/{id}");
    // POST /api/downloads/local：下载到本机文件夹
    c.request::<LocalDownloadDto>("POST /api/downloads/local");
    c.response::<dto::TaskIdResult>("POST /api/downloads/local");
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    /// 请求体形态锁死：`overwrite` 缺省为 false，`paths` 必须给。
    #[test]
    fn download_request_dtos_parse() {
        let create: CreateDownloadDto =
            serde_json::from_value(json!({"remote_path": "/相册/2024"})).expect("请求体应可解析");
        assert_eq!(create.remote_path, "/相册/2024");

        let local: LocalDownloadDto = serde_json::from_value(json!({
            "paths": ["/相册/a.jpg", "/相册/夹"],
            "local_dir": "C:\\下载",
            "overwrite": true,
        }))
        .expect("请求体应可解析");
        assert_eq!(local.paths, ["/相册/a.jpg", "/相册/夹"]);
        assert_eq!(local.local_dir, "C:\\下载");
        assert!(local.overwrite);

        // 最小形态：只给 paths 与 local_dir 也能解析。
        let bare: LocalDownloadDto = serde_json::from_value(json!({
            "paths": ["/相册/b.jpg"],
            "local_dir": "C:\\下载",
        }))
        .expect("缺省 overwrite 应可解析");
        assert_eq!(bare.paths, ["/相册/b.jpg"]);
        assert_eq!(bare.local_dir, "C:\\下载");
        assert!(!bare.overwrite, "overwrite 缺省为 false");
    }

    #[test]
    fn validates_and_normalizes_remote_paths() {
        let raw = vec![" /a/b.txt ".to_string(), "/a/测 试/".to_string()];
        let paths = validate_remote_paths(&raw).unwrap();
        // 只去首尾空白；路径本身原样保留（云端路径由库负责归一化）。
        assert_eq!(paths, vec!["/a/b.txt", "/a/测 试/"]);
    }

    #[test]
    fn rejects_empty_paths_and_root() {
        assert!(validate_remote_paths(&[]).is_err());
        assert!(validate_remote_paths(&["/".to_string()]).is_err());
        assert!(validate_remote_paths(&["///".to_string()]).is_err());
        assert!(validate_remote_paths(&["  ".to_string()]).is_err());
        assert!(validate_remote_paths(&["/a".to_string(), "/".to_string()]).is_err());
    }

    #[test]
    fn all_succeeded_finishes_without_note() {
        assert_eq!(finish_of(3, 3, 0, 0, None), Finish::Succeeded);
    }

    #[test]
    fn skips_without_failures_finish_with_note_not_failure() {
        // 部分跳过：仍算成功，备注带跳过数。
        assert_eq!(
            finish_of(5, 3, 2, 0, None),
            Finish::SucceededWithNote("2 项已存在，已跳过".to_string())
        );
        // 全部跳过：N 即总数。
        assert_eq!(
            finish_of(2, 0, 2, 0, None),
            Finish::SucceededWithNote("2 项已存在，已跳过".to_string())
        );
    }

    #[test]
    fn any_failure_finishes_with_full_stats() {
        let msg = match finish_of(3, 1, 1, 1, Some("云端不存在")) {
            Finish::Failed(msg) => msg,
            other => panic!("应为失败收尾，实际 {other:?}"),
        };
        assert!(msg.contains("已下载 1 项"), "{msg}");
        assert!(msg.contains("同名跳过 1 项"), "{msg}");
        assert!(msg.contains("失败 1 项"), "{msg}");
        assert!(msg.contains("云端不存在"), "{msg}");
    }

    fn item(name: &str, folder: bool, size: u64) -> FileItem {
        let at = chrono::Utc.with_ymd_and_hms(2024, 5, 6, 7, 8, 9).unwrap();
        FileItem::for_test(
            name,
            if folder {
                EntryKind::Folder
            } else {
                EntryKind::File
            },
            Some(size),
            Some(at),
            None,
        )
    }

    /// 计划按名字排序；目录条目以 `/` 结尾、大小为 0；相对路径逐级拼接；
    /// 不能当路径段的名字跳过；云端路径与相对路径分开算。
    #[test]
    fn children_are_sorted_and_unsafe_names_skipped() {
        let items = vec![
            item("b.txt", false, 3),
            item("甲", true, 9),
            item("..", false, 1),
            item("a/c", false, 1),
            item("", false, 1),
            item("a.txt", false, 2),
        ];
        let mut entries = Vec::new();
        append_children(&items, "/相册/", "甲/", &mut entries);
        let seen: Vec<(&str, &str, u64, bool, Option<FileId>)> = entries
            .iter()
            .map(|e| (e.rel.as_str(), e.path.as_str(), e.size, e.dir, e.id.clone()))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("甲/a.txt", "/相册/a.txt", 2, false, None),
                ("甲/b.txt", "/相册/b.txt", 3, false, None),
                ("甲/甲/", "/相册/甲", 0, true, None),
            ]
        );
        // zip 条目与计划一一对应，名字就是相对路径。
        let plan = Plan {
            zip_name: Some("x.zip".into()),
            entries,
            problems: Vec::new(),
        };
        let zips = zip_entries_of(&plan);
        let zips: Vec<(&str, bool, u64)> = zips
            .iter()
            .map(|z| (z.name.as_str(), z.dir, z.size))
            .collect();
        assert_eq!(
            zips,
            vec![
                ("甲/a.txt", false, 2),
                ("甲/b.txt", false, 3),
                ("甲/甲/", true, 0)
            ]
        );
    }

    /// 读端被丢弃（浏览器断开）后，写端失败且是 `BrokenPipe`——生产者据此
    /// 按「取消」而不是「失败」收场。
    #[tokio::test]
    async fn pipe_write_after_reader_drops_is_broken_pipe() {
        let (reader, mut writer) = tokio::io::duplex(8);
        drop(reader);
        let err = writer.write_all(&[0u8; 8]).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe, "{err}");
        assert!(matches!(io_stop(err), Stop::Cancelled));
        // 其它 io 错误按失败收场。
        assert!(matches!(io_stop(io::Error::other("x")), Stop::Failed(_)));
    }

    /// 生产者失败：响应体在 EOF 处回一个错误（连接被掐断），而不是干净地结束；
    /// 成功时正常结束、没有任何条目。
    #[tokio::test]
    async fn body_stream_reports_producer_failure_at_eof() {
        let (reader, writer) = tokio::io::duplex(8);
        let outcome = Arc::new(Mutex::new(Some("云端读失败".to_string())));
        drop(writer);
        let mut stream = body_stream(reader, outcome).into_data_stream();
        let err = match stream.next().await {
            Some(Err(e)) => e,
            other => panic!("应为错误，实际 {other:?}"),
        };
        assert!(err.to_string().contains("云端读失败"), "{err}");

        let (reader, writer) = tokio::io::duplex(8);
        drop(writer);
        let mut stream = body_stream(reader, Arc::new(Mutex::new(None))).into_data_stream();
        assert!(stream.next().await.is_none(), "成功时应该是干净的 EOF");
    }

    /// 唯一的临时子目录，测试结束自动清理。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("cirrus-dl-test-{}-{tag}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn transfer_for_test() -> Arc<Transfer> {
        Transfer::new(TransferKind::Download, "测试任务", "测试目标")
    }

    fn replacement_for(dir: &TempDir, name: &str) -> Replacement {
        Replacement {
            target: dir.0.join(name),
            aside: None,
        }
    }

    #[tokio::test]
    async fn replacement_ignores_absent_target() {
        let dir = TempDir::new("absent");
        let mut replace = replacement_for(&dir, "a.txt");
        let moved = replace.move_old_aside(&transfer_for_test()).await.unwrap();
        assert!(!moved);
        assert!(replace.aside.is_none());
    }

    #[tokio::test]
    async fn failed_download_restores_old_file() {
        let dir = TempDir::new("restore-file");
        let target = dir.0.join("a.txt");
        std::fs::write(&target, "旧内容").unwrap();
        let mut replace = replacement_for(&dir, "a.txt");
        let aside = {
            assert!(replace.move_old_aside(&transfer_for_test()).await.unwrap());
            assert!(!target.exists());
            replace.aside.clone().unwrap()
        };
        assert!(aside.exists());
        // 模拟下载失败：旧文件改回原名，内容原样。
        replace.restore().await;
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "旧内容");
        assert!(!aside.exists());
    }

    #[tokio::test]
    async fn committed_download_keeps_new_and_drops_old_copy() {
        let dir = TempDir::new("commit-file");
        let target = dir.0.join("a.txt");
        std::fs::write(&target, "旧内容").unwrap();
        let mut replace = replacement_for(&dir, "a.txt");
        assert!(replace.move_old_aside(&transfer_for_test()).await.unwrap());
        let aside = replace.aside.clone().unwrap();
        // 模拟新文件已完整落位。
        std::fs::write(&target, "新内容").unwrap();
        replace.commit().await;
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "新内容");
        assert!(!aside.exists());
    }

    #[tokio::test]
    async fn failed_download_restores_old_directory_tree() {
        let dir = TempDir::new("restore-dir");
        let target = dir.0.join("文件夹");
        std::fs::create_dir_all(target.join("子目录")).unwrap();
        std::fs::write(target.join("子目录/old.txt"), "旧").unwrap();
        let mut replace = replacement_for(&dir, "文件夹");
        let aside = {
            assert!(replace.move_old_aside(&transfer_for_test()).await.unwrap());
            assert!(!target.exists());
            replace.aside.clone().unwrap()
        };
        // 模拟目录下载失败：整棵旧目录树改回原名。
        replace.restore().await;
        assert_eq!(
            std::fs::read_to_string(target.join("子目录/old.txt")).unwrap(),
            "旧"
        );
        assert!(!aside.exists());
    }

    #[tokio::test]
    async fn committed_directory_swap_replaces_old_tree() {
        let dir = TempDir::new("commit-dir");
        let target = dir.0.join("文件夹");
        std::fs::create_dir_all(target.join("子目录")).unwrap();
        std::fs::write(target.join("子目录/old.txt"), "旧").unwrap();
        let mut replace = replacement_for(&dir, "文件夹");
        assert!(replace.move_old_aside(&transfer_for_test()).await.unwrap());
        // 模拟暂存目录下载完成、改名就位。
        let staging = dir.0.join("文件夹.cirrus-staging");
        std::fs::create_dir_all(staging.join("子目录")).unwrap();
        std::fs::write(staging.join("子目录/new.txt"), "新").unwrap();
        assert!(tokio::fs::rename(&staging, &target).await.is_ok());
        replace.commit().await;
        assert_eq!(
            std::fs::read_to_string(target.join("子目录/new.txt")).unwrap(),
            "新"
        );
        assert!(!replace.aside.as_ref().unwrap().exists());
    }

    /// 待处理只能被认领一次；已结束的任务不会被作废；认领与作废互斥。
    #[test]
    fn pending_is_claimed_or_expired_exactly_once() {
        let transfer = transfer_for_test();
        assert!(transfer.claim_pending());
        assert_eq!(transfer.status(), TransferStatus::Running);
        assert!(!transfer.claim_pending(), "第二次 GET 不能再认领");
        assert!(!transfer.expire_pending(), "运行中的不能被作废");

        let expired = transfer_for_test();
        assert!(expired.expire_pending());
        assert_eq!(expired.status(), TransferStatus::Cancelled);
        assert!(!expired.claim_pending(), "作废后不能被认领");
        assert!(!expired.expire_pending());
    }

    /// 计划字节：只累计文件，目录条目不计。
    #[test]
    fn plan_bytes_counts_files_only() {
        let items = vec![
            item("b.txt", false, 3),
            item("甲", true, 9),
            item("a.txt", false, 1),
        ];
        let mut entries = Vec::new();
        append_children(&items, "/目录", "", &mut entries);
        let plan = Plan {
            zip_name: None,
            entries,
            problems: Vec::new(),
        };
        assert_eq!(plan_bytes_of(&plan), 4);
    }

    /// 多选落盘的记账（与 `run_local_download` 的循环同样的步骤）：整批预登记后，
    /// 逐个条目开工不再改总量；被跳过的条目立即退回它那份额度；结束时总量 = 已传。
    #[test]
    fn batch_plan_is_settled_per_entry() {
        let transfer = transfer_for_test();
        // 三个条目：文件 10、会被跳过的目录 20、目录（两个文件 5 + 25）。
        let plans = [10u64, 20, 30];
        transfer.plan_bytes(plans.iter().sum::<u64>() as i64);
        assert_eq!(transfer.snapshot().total, 60, "总量从开工起就是整批的量");

        // 条目一：库为它建进度对象时从额度里领走 10，传完。
        let left = transfer.planned_left();
        assert_eq!(transfer.claim_planned(10), 0, "预登记过的文件不再计入总量");
        transfer.add_processed(10);
        transfer.release_planned(unused_plan(
            plans[0],
            (left - transfer.planned_left()) as u64,
        ));
        let snapshot = transfer.snapshot();
        assert_eq!((snapshot.total, snapshot.processed), (60, 10));

        // 条目二：同名跳过，一个文件都没开工 → 它的 20 立即退回。
        let left = transfer.planned_left();
        transfer.release_planned(unused_plan(
            plans[1],
            (left - transfer.planned_left()) as u64,
        ));
        let snapshot = transfer.snapshot();
        assert_eq!(
            (snapshot.total, snapshot.processed),
            (40, 10),
            "跳过的条目从总量里退回"
        );

        // 条目三：两个文件 5 + 25，库建进度对象时从额度里领走。
        let left = transfer.planned_left();
        for size in [5i64, 25] {
            assert_eq!(transfer.claim_planned(size), 0);
            transfer.add_processed(size);
        }
        transfer.release_planned(unused_plan(
            plans[2],
            (left - transfer.planned_left()) as u64,
        ));
        let snapshot = transfer.snapshot();
        assert_eq!(
            (snapshot.total, snapshot.processed),
            (40, 40),
            "结束时总量 = 已传"
        );
        assert_eq!(transfer.settle_planned(), 0);
    }

    /// 统计后云端内容变了：条目比预登记的大，超出的部分由进度工厂照常计入总量，
    /// 结算时不退任何额度。
    #[test]
    fn entry_larger_than_planned_keeps_the_excess() {
        let transfer = transfer_for_test();
        transfer.plan_bytes(10);
        let left = transfer.planned_left();
        // 库为一个 13 字节的文件建进度对象：额度里核销 10，超出的 3 计入总量。
        assert_eq!(transfer.claim_planned(13), 3);
        transfer.add_total(3);
        transfer.add_processed(13);
        let consumed = (left - transfer.planned_left()) as u64;
        assert_eq!(unused_plan(10, consumed), 0, "领走的不比预登记的多时才退");
        assert_eq!(transfer.release_planned(unused_plan(10, consumed)), 0);
        let snapshot = transfer.snapshot();
        assert_eq!((snapshot.total, snapshot.processed), (13, 13));
    }
}
