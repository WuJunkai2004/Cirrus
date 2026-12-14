//! 云端下载任务与产物下发（文件直下；目录递归下载后打包 zip）。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap};
use axum::response::Response;
use axum::Json;
use cloud139::{ClientError, DownloadOptions};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{ApiError, ApiResult};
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
    Json(dto): Json<CreateDownloadDto>,
) -> ApiResult<Json<Value>> {
    let path = dto.remote_path.trim().to_string();
    if path.is_empty() || path == "/" {
        return Err(ApiError::bad_request("remote_path 不能为空或根目录"));
    }
    let name = util::basename_of(&path);
    let transfer = state.register_transfer(TransferKind::Download, name.clone(), path.clone());
    let dir = state.downloads_dir.join(transfer.id.to_string());
    transfer.register_cleanup(dir.clone());

    let task_transfer = Arc::clone(&transfer);
    let task = download_task(
        Arc::clone(&state),
        task_transfer,
        path.clone(),
        dir.clone(),
    );
    let handle = tokio::spawn(task);
    transfer.attach_handle(handle);
    Ok(Json(json!({"task_id": transfer.id.to_string()})))
}

/// 下载的后台任务体（库 future 的 Send 推断受 rustc #102472 影响，
/// 传输链路统一放入阻塞线程 + `block_on` 执行以绕过）。
async fn download_task(state: Arc<AppState>, transfer: Arc<Transfer>, remote: String, dir: PathBuf) {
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
        .download_with_options(&remote, DownloadOptions::to_path(&file_target))
        .await
    {
        Ok(()) => Ok(file_target),
        Err(ClientError::UnsupportedDownloadDirectory) => {
            let content_dir = dir.join("_content");
            tokio::fs::create_dir_all(&content_dir).await?;
            client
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
