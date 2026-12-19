//! 上传：multipart 流式落盘后转发 139，以及本地路径直传。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::multipart::{Field, MultipartError};
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use cloud139::UploadOptions;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;
use crate::transfer::{Transfer, TransferKind, TransferStatus};
use crate::util;

/// 单个待上传文件：临时落盘路径 + 携带的相对子路径。
struct UploadItem {
    temp: PathBuf,
    sub_path: String,
}

#[derive(Deserialize)]
pub struct LocalUploadDto {
    pub local_path: String,
    pub remote_dir: String,
    #[serde(default)]
    pub force: bool,
}

/// `POST /api/upload`：multipart 上传。
///
/// 表单字段：`path`（远程目录）、`force`（可选）；其余携带 `filename`
/// 的字段视为文件。`filename` 可能包含相对子路径（如 `sub/dir/a.txt`，
/// 目录拖拽上传），后端会先对父目录 `mkdir_all` 再上传。
pub async fn multipart(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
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
                    return Err(ApiError::new(
                        StatusCode::FORBIDDEN,
                        "out_of_scope",
                        "超出账号的根文件夹",
                    ));
                }
                match store_field(&upload_dir, &filename, field).await {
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

    let remote_dir = {
        let d = remote_dir.trim();
        if d.is_empty() {
            "/".to_string()
        } else {
            d.to_string()
        }
    };
    // 兜底：请求没带 `path` 字段时目标默认是 `/`——账号会话同样要过根限定
    // （上面的字段级检查只在带 `path` 字段时发生）。出错同样清掉临时目录。
    if let Err(e) = session.check_path(&remote_dir) {
        let _ = tokio::fs::remove_dir_all(&upload_dir).await;
        return Err(e);
    }
    let name = if items.len() == 1 {
        util::basename_of(&items[0].sub_path)
    } else {
        format!("上传 {} 个文件", items.len())
    };
    let transfer = state.register_transfer(TransferKind::Upload, name, remote_dir.clone());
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
    transfer.complete(result.map(|_| None).map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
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
    let remote_dir = {
        let d = dto.remote_dir.trim();
        if d.is_empty() {
            "/".to_string()
        } else {
            d.to_string()
        }
    };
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
    transfer.complete(result.map(|_| None).map_err(|e: ApiError| e.message));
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

/// 把 multipart 文件字段流式写入临时目录。
///
/// 临时文件名保留原始 basename（cloud139 以本地文件名作为云端文件名），
/// 每个请求独占一个 uuid 子目录避免并发冲突。
async fn store_field(dir: &Path, filename: &str, mut field: Field<'_>) -> ApiResult<UploadItem> {
    let base = util::sanitize_filename(&util::basename_of(filename));
    let temp = dir.join(if base.is_empty() {
        format!("{}.bin", Uuid::new_v4())
    } else {
        base
    });
    let mut file = tokio::fs::File::create(&temp).await?;
    while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(UploadItem {
        temp,
        sub_path: filename.to_string(),
    })
}

fn multipart_error(e: MultipartError) -> ApiError {
    ApiError::bad_request(format!("上传请求解析失败：{e}"))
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
        if let Some((parent, _)) = item.sub_path.rsplit_once('/')
            && !parent.is_empty()
        {
            let dir = util::join_remote(&remote_dir, parent);
            util::ensure_remote_dir(Arc::clone(&base), dir).await?;
        }
    }
    // 专属客户端：绑定进度桥接。
    let config = state.fresh_config().await?;
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    let mut options = UploadOptions::default();
    options.force = force;
    for item in items.iter() {
        client
            .personal()
            .upload_with_options(&item.temp, &remote_dir, options)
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

async fn run_local_upload(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    local: PathBuf,
    remote_dir: String,
    force: bool,
) -> Result<(), ApiError> {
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
}
