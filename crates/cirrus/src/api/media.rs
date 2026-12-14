//! 媒体预览与缩略图：按「云端路径 + mtime + 大小」缓存到本地后服务。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::Response;
use cloud139::{Cloud139, DownloadOptions, EntryKind, FileItem};
use serde::Deserialize;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util;

/// `/api/preview`、`/api/thumb` 的查询参数。
#[derive(Debug, Deserialize)]
pub struct MediaQuery {
    pub path: String,
}

/// `GET /api/preview?path=`：原文件缓存后以 Range 方式流式服务（视频 seek）。
pub async fn preview(
    State(state): State<Arc<AppState>>,
    Query(q): Query<MediaQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let path = q.path.trim().to_string();
    let client = state.client().await?;
    let item = stat_remote(&state, &client, &path).await?;
    let key = cache_key(&path, &item);
    let target = state
        .preview_dir
        .join(format!("{}{}", key, util::ext_of(&path)));
    ensure_cached(&state, &client, &path, &target).await?;
    let name = util::basename_of(&path);
    let range = range_header(&headers);
    util::file_response(
        &target,
        util::inline_disposition(&name),
        util::mime_of(&path),
        "private, max-age=86400",
        range,
    )
    .await
}

/// `GET /api/thumb?path=`：缩略图（≤512px JPEG）；生成失败回退原图。
pub async fn thumb(
    State(state): State<Arc<AppState>>,
    Query(q): Query<MediaQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let path = q.path.trim().to_string();
    let client = state.client().await?;
    let item = stat_remote(&state, &client, &path).await?;
    let key = cache_key(&path, &item);

    // 缩略图关闭时直接回原图。
    if !state.settings.enable_thumbs {
        return serve_original(&state, &client, &path, &key, &headers).await;
    }

    let original = state
        .preview_dir
        .join(format!("{}{}", key, util::ext_of(&path)));
    ensure_cached(&state, &client, &path, &original).await?;
    let thumb_path = state.thumbs_dir.join(format!("{key}.jpg"));
    if !exists(&thumb_path).await {
        let src = original.clone();
        let dst = thumb_path.clone();
        let built = tokio::task::spawn_blocking(move || util::make_thumbnail(&src, &dst))
            .await
            .map_err(|e| ApiError::internal(format!("缩略图任务失败：{e}")));
        // 生成失败：回退原图。
        let generated = built.and_then(|inner| inner.map_err(ApiError::from));
        if generated.is_err() {
            let _ = tokio::fs::remove_file(&thumb_path).await;
            return serve_original(&state, &client, &path, &key, &headers).await;
        }
    }
    let name = util::basename_of(&path);
    util::file_response(
        &thumb_path,
        util::inline_disposition(&name),
        "image/jpeg".to_string(),
        "private, max-age=86400",
        None,
    )
    .await
}

/// 直接服务原图（缓存命中或生成失败时的回退路径）。
async fn serve_original(
    state: &Arc<AppState>,
    client: &Arc<Cloud139>,
    path: &str,
    key: &str,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let target = state
        .preview_dir
        .join(format!("{}{}", key, util::ext_of(path)));
    ensure_cached(state, client, path, &target).await?;
    let name = util::basename_of(path);
    util::file_response(
        &target,
        util::inline_disposition(&name),
        util::mime_of(path),
        "private, max-age=86400",
        range_header(headers),
    )
    .await
}

/// 文件已缓存则跳过；否则经阻塞线程桥接下载到目标位置。
async fn ensure_cached(
    state: &Arc<AppState>,
    client: &Arc<Cloud139>,
    remote: &str,
    target: &Path,
) -> ApiResult<()> {
    if exists(target).await {
        return Ok(());
    }
    let client = Arc::clone(client);
    let remote = remote.to_string();
    let target = target.to_path_buf();
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(async move {
                let options = DownloadOptions::to_path(&target);
                client.download_with_options(&remote, options).await
            })
        })
        .await??;
    Ok(())
}

/// 查询云端文件元数据（通过父目录列表定位），目录返回 400。
async fn stat_remote(
    state: &Arc<AppState>,
    client: &Arc<Cloud139>,
    path: &str,
) -> ApiResult<FileItem> {
    let parent = util::parent_of(path).ok_or_else(|| ApiError::bad_request("无效的云端路径"))?;
    let name = util::basename_of(path);
    let client = Arc::clone(client);
    let result = state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.list(&parent))
        })
        .await??;
    let item = result
        .items
        .into_iter()
        .find(|item| item.name == name)
        .ok_or_else(|| ApiError::not_found(format!("云端文件不存在：{path}")))?;
    if item.kind == EntryKind::Folder {
        return Err(ApiError::bad_request("仅支持对文件进行预览/缩略图"));
    }
    Ok(item)
}

/// 缓存失效键：路径 + 修改时间 + 大小的哈希。
fn cache_key(path: &str, item: &FileItem) -> String {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    item.modified.hash(&mut hasher);
    item.size.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

async fn exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

fn range_header(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::RANGE).and_then(|v| v.to_str().ok())
}
