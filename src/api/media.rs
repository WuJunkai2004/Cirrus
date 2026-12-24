//! 媒体预览与缩略图：按「云端路径 + mtime + 大小」缓存到本地后服务。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use axum::Extension;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use axum::response::Response;
use cloud139::{Cloud139, Entry, EntryKind, download::DownloadOptions};
use serde::Deserialize;

use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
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
    Extension(session): Extension<Session>,
    Query(q): Query<MediaQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let path = q.path.trim().to_string();
    session.check_path(&path)?;
    let client = state.client().await?;
    let item = stat_remote(&state, &path).await?;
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

/// `GET /api/thumb?path=`：缩略图代理。
///
/// 架构（稳定 URL + 两级缓存，前端 URL 由 path+版本构成，文件未变则恒定）：
/// 1. 磁盘缓存命中 → 直接服务（浏览器侧另有 7 天强缓存，二次进目录零请求）；
/// 2. 未命中 → 用列表缓存里的官方缩略图直链（Small/Large，几十 KB）下载落盘；
/// 3. 直链缺失/失败且为图片 → 下载原图本地缩放兜底；再失败回原图。
pub async fn thumb(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<MediaQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let path = q.path.trim().to_string();
    session.check_path(&path)?;
    let client = state.client().await?;
    let item = stat_remote(&state, &path).await?;
    let key = cache_key(&path, &item);

    // 缩略图关闭时直接回原图。
    if !state.settings.read().unwrap().enable_thumbs {
        return serve_original(&state, &client, &path, &key, &headers).await;
    }

    let thumb_path = state.thumbs_dir.join(format!("{key}.jpg"));
    if !exists(&thumb_path).await {
        // 优先官方缩略图直链（体积小）；失败且是图片才走下载原图缩放。
        let mut ok = match item.thumbnails.preferred() {
            Some(url) if !url.is_empty() => fetch_to_file(url, &thumb_path).await.is_ok(),
            _ => false,
        };
        if !ok && util::is_image_ext(&path) {
            let original = state
                .preview_dir
                .join(format!("{}{}", key, util::ext_of(&path)));
            ensure_cached(&state, &client, &path, &original).await?;
            let src = original.clone();
            let dst = thumb_path.clone();
            ok = tokio::task::spawn_blocking(move || util::make_thumbnail(&src, &dst))
                .await
                .map_err(|e| ApiError::internal(format!("缩略图任务失败：{e}")))
                .and_then(|inner| inner.map_err(ApiError::from))
                .is_ok();
        }
        if !ok {
            // 无直链且非图片（或全部失败）：无缩略图可服务。
            let _ = tokio::fs::remove_file(&thumb_path).await;
            return Err(ApiError::not_found("该文件没有可用缩略图"));
        }
        // 新缩略图落盘：顺带触发缓存目录清理（内部节流，10 分钟最多一次）。
        state.schedule_cache_trim();
    }
    util::file_response(
        &thumb_path,
        util::inline_disposition(&util::basename_of(&path)),
        "image/jpeg".to_string(),
        // 稳定 URL + 版本参数：文件未变期间浏览器/磁盘都无需再动
        "private, max-age=604800, immutable",
        None,
    )
    .await
}

/// 下载缩略图直链到磁盘（临时名写入 + 改名，避免并发/中断产生半截文件）。
async fn fetch_to_file(url: &str, dst: &Path) -> Result<(), String> {
    let resp = reqwest::get(url).await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() < 64 {
        return Err("缩略图响应过小".into());
    }
    let tmp = dst.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&tmp, &bytes)
        .await
        .map_err(|e| format!("写入临时文件失败：{e}"))?;
    if tokio::fs::rename(&tmp, dst).await.is_err() {
        // 目标已被并发写入者就位：用它的即可
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    Ok(())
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
                client
                    .personal()
                    .download_with_options(&remote, options)
                    .await
            })
        })
        .await??;
    // 新文件落盘：顺带触发缓存目录清理（内部节流，10 分钟最多一次）。
    state.schedule_cache_trim();
    Ok(())
}

/// 查询云端文件元数据（经目录列表缓存定位），目录返回 400。
async fn stat_remote(state: &Arc<AppState>, path: &str) -> ApiResult<Entry> {
    let parent = util::parent_of(path).ok_or_else(|| ApiError::bad_request("无效的云端路径"))?;
    let name = util::basename_of(path);
    let (_, items) = state.dir_items(&parent).await?;
    let item = items
        .iter()
        .find(|item| item.name == name)
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("云端文件不存在：{path}")))?;
    if item.kind == EntryKind::Folder {
        return Err(ApiError::bad_request("仅支持对文件进行预览/缩略图"));
    }
    Ok(item)
}

/// 缓存失效键：路径 + 修改时间 + 大小的哈希。
///
/// modified 按对外契约格式化成 `YYYY-MM-DD HH:MM:SS` 墙钟、size 按 `u64`
/// 参与哈希——两者与 4.x 库字段的哈希输入一致，升级后已有磁盘缓存仍然命中。
fn cache_key(path: &str, item: &Entry) -> String {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    crate::util::format_cloud_time(item.modified).hash(&mut hasher);
    item.size.unwrap_or(0).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

async fn exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

fn range_header(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::RANGE).and_then(|v| v.to_str().ok())
}
