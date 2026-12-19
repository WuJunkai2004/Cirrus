//! 云端下载任务与产物下发（文件直下；目录递归下载后打包 zip）。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::Json;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, header};
use axum::response::Response;
use cloud139::{ClientError, DownloadOptions};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;
use crate::transfer::{Transfer, TransferKind, TransferStatus};
use crate::util;

/// 产物下发完成后保留任务目录的时间，之后延迟清理。
const ARTIFACT_TTL: Duration = Duration::from_secs(600);

#[derive(Deserialize)]
pub struct CreateDownloadDto {
    pub remote_path: String,
}

/// `POST /api/downloads`：创建下载任务。
pub async fn create(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<CreateDownloadDto>,
) -> ApiResult<Json<Value>> {
    let path = dto.remote_path.trim().to_string();
    if path.is_empty() || path == "/" {
        return Err(ApiError::bad_request("remote_path 不能为空或根目录"));
    }
    session.check_path(&path)?;
    let name = util::basename_of(&path);
    let transfer = state.register_transfer(TransferKind::Download, name.clone(), path.clone());
    // 登记发起的账号（本机 / 主人是 None）：任务列表与事件按发起者隔离。
    transfer.set_owner(session.account_name().map(str::to_string));
    let dir = state.downloads_dir.join(transfer.id.to_string());
    transfer.register_cleanup(dir.clone());

    let task_transfer = Arc::clone(&transfer);
    let task = download_task(Arc::clone(&state), task_transfer, path.clone(), dir.clone());
    let handle = tokio::spawn(task);
    transfer.attach_handle(handle);
    Ok(Json(json!({"task_id": transfer.id.to_string()})))
}

/// 下载的后台任务体（库 future 的 Send 推断受 rustc #102472 影响，
/// 传输链路统一放入阻塞线程 + `block_on` 执行以绕过）。
async fn download_task(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    remote: String,
    dir: PathBuf,
) {
    transfer.set_status(TransferStatus::Running, None);
    state.emit_transfer(&transfer, true);
    let result = {
        let state = Arc::clone(&state);
        let transfer = Arc::clone(&transfer);
        match tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(run_download(state, transfer, remote, dir))
        })
        .await
        {
            Ok(inner) => inner,
            Err(e) => Err(ApiError::internal(format!("任务线程异常：{e}"))),
        }
    };
    transfer.complete(result.map(Some).map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
}

async fn run_download(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    remote: String,
    dir: PathBuf,
) -> Result<PathBuf, ApiError> {
    tokio::fs::create_dir_all(&dir).await?;
    let name = util::basename_of(&remote);
    let config = state.fresh_config().await?;
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    let file_target = dir.join(&name);
    // 先按单文件下载；目录会得到 UnsupportedDownloadDirectory，再走递归 + 打包。
    match client
        .personal()
        .download_with_options(&remote, DownloadOptions::to_path(&file_target))
        .await
    {
        Ok(()) => Ok(file_target),
        Err(ClientError::UnsupportedDownloadDirectory) => {
            let content_dir = dir.join("_content");
            tokio::fs::create_dir_all(&content_dir).await?;
            client
                .personal()
                .download_with_options(
                    &remote,
                    DownloadOptions::to_path(&content_dir).with_recursive(),
                )
                .await?;
            let zip_path = dir.join(format!("{name}.zip"));
            let cdir = content_dir.clone();
            let zpath = zip_path.clone();
            tokio::task::spawn_blocking(move || util::zip_directory(&cdir, &zpath))
                .await
                .map_err(|e| ApiError::internal(format!("打包任务失败：{e}")))?
                .map_err(|e| ApiError::internal(format!("打包 zip 失败：{e}")))?;
            let _ = tokio::fs::remove_dir_all(&content_dir).await;
            Ok(zip_path)
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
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
) -> ApiResult<Json<Value>> {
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
    Ok(Json(json!({"task_id": transfer.id.to_string()})))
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
    transfer.complete(result.map(|_| None).map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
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
    let total = paths.len();
    let (mut downloaded, mut skipped, mut failed) = (0usize, 0usize, 0usize);
    let mut first_error: Option<String> = None;
    for remote in &paths {
        // 取消后不再开始新条目；正在下载的单个文件由库原子落盘或失败。
        if transfer.cancel.is_cancelled() {
            break;
        }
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

/// `GET /api/downloads/{id}`：流式下发任务产物（attachment，带 Range）。
pub async fn serve(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let id = util::parse_uuid(&id)?;
    let transfer = state
        .transfers
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("任务不存在"))?;
    match transfer.status() {
        TransferStatus::Finished => {}
        status @ (TransferStatus::Pending | TransferStatus::Running) => {
            return Err(ApiError::conflict(format!(
                "任务尚未完成（{}）",
                status.as_str()
            )));
        }
        _ => return Err(ApiError::conflict("任务已取消或失败，产物不可用")),
    }
    let artifact = transfer
        .artifact()
        .ok_or_else(|| ApiError::not_found("任务产物缺失"))?;
    let name = artifact
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let response = util::file_response(
        &artifact,
        util::attachment_disposition(&name),
        util::mime_of(&name),
        "no-store",
        range,
    )
    .await?;
    // 发送完成后延迟清理任务目录与记录。
    let dir = state.downloads_dir.join(id.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(ARTIFACT_TTL).await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        state.transfers.lock().unwrap().remove(&id);
    });
    Ok(response)
}

/// `DELETE /api/downloads/{id}`：取消任务并清理目录。
pub async fn remove(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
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
    let dir = state.downloads_dir.join(id.to_string());
    state.transfers.lock().unwrap().remove(&id);
    tokio::spawn(async move {
        let _ = tokio::fs::remove_dir_all(dir).await;
    });
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
