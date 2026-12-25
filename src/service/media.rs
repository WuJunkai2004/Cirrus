//! `media` 域业务逻辑：缓存键计算、缩略图生成决策、原图 / 缩略图落盘。
//!
//! 不依赖 axum：返回 [`ServeFile`] 描述（缓存文件路径 + 响应元信息），由
//! [`crate::api::media`] 用 `utils::file_response` 构建实际响应。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

use cloud139::{Cloud139, Entry};

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::repository::media as repo;
use crate::schema::media::MediaQuery;
use crate::security::remote::Session;
use crate::utils;

/// 要服务的文件：controller 据此构建 HTTP 响应（`utils::file_response`）。
pub struct ServeFile {
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
    pub cache_control: &'static str,
    pub range: Option<String>,
}

/// `GET /api/preview?path=`：原文件缓存后以 Range 方式流式服务（视频 seek）。
pub async fn preview(
    state: &Arc<AppState>,
    session: &Session,
    q: MediaQuery,
    range: Option<String>,
) -> ApiResult<ServeFile> {
    let path = q.path.trim().to_string();
    session.check_path(&path)?;
    let client = state.client().await?;
    let item = repo::stat_remote(state, &path).await?;
    let key = cache_key(&path, &item);
    let target = state
        .preview_dir
        .join(format!("{}{}", key, utils::ext_of(&path)));
    repo::ensure_cached(state, &client, &path, &target).await?;
    Ok(ServeFile {
        path: target,
        name: utils::basename_of(&path),
        mime: utils::mime_of(&path),
        cache_control: "private, max-age=86400",
        range,
    })
}

/// `GET /api/thumb?path=`：缩略图代理。
///
/// 架构（稳定 URL + 两级缓存，前端 URL 由 path+版本构成，文件未变则恒定）：
/// 1. 磁盘缓存命中 → 直接服务（浏览器侧另有 7 天强缓存，二次进目录零请求）；
/// 2. 未命中 → 用列表缓存里的官方缩略图直链（Small/Large，几十 KB）下载落盘；
/// 3. 直链缺失/失败且为图片 → 下载原图本地缩放兜底；再失败回原图。
pub async fn thumb(
    state: &Arc<AppState>,
    session: &Session,
    q: MediaQuery,
    range: Option<String>,
) -> ApiResult<ServeFile> {
    let path = q.path.trim().to_string();
    session.check_path(&path)?;
    let client = state.client().await?;
    let item = repo::stat_remote(state, &path).await?;
    let key = cache_key(&path, &item);

    // 缩略图关闭时直接回原图。
    if !state.settings.read().unwrap().enable_thumbs {
        return serve_original(state, &client, &path, &key, range).await;
    }

    let thumb_path = state.thumbs_dir.join(format!("{key}.jpg"));
    if !utils::exists(&thumb_path).await {
        // 优先官方缩略图直链（体积小）；失败且是图片才走下载原图缩放。
        let mut ok = match item.thumbnails.preferred() {
            Some(url) if !url.is_empty() => repo::download_to_file(url, &thumb_path).await.is_ok(),
            _ => false,
        };
        if !ok && utils::is_image_ext(&path) {
            let original = state
                .preview_dir
                .join(format!("{}{}", key, utils::ext_of(&path)));
            repo::ensure_cached(state, &client, &path, &original).await?;
            let src = original.clone();
            let dst = thumb_path.clone();
            ok = tokio::task::spawn_blocking(move || utils::make_thumbnail(&src, &dst))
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
    Ok(ServeFile {
        path: thumb_path,
        name: utils::basename_of(&path),
        mime: "image/jpeg".to_string(),
        cache_control: "private, max-age=604800, immutable",
        range: None,
    })
}

/// 直接服务原图（缓存命中或生成失败时的回退路径）。
async fn serve_original(
    state: &Arc<AppState>,
    client: &Arc<Cloud139>,
    path: &str,
    key: &str,
    range: Option<String>,
) -> ApiResult<ServeFile> {
    let target = state
        .preview_dir
        .join(format!("{}{}", key, utils::ext_of(path)));
    repo::ensure_cached(state, client, path, &target).await?;
    Ok(ServeFile {
        path: target,
        name: utils::basename_of(path),
        mime: utils::mime_of(path),
        cache_control: "private, max-age=86400",
        range,
    })
}

/// 缓存失效键：路径 + 修改时间 + 大小的哈希。
///
/// modified 按对外契约格式化成 `YYYY-MM-DD HH:MM:SS` 墙钟、size 按 `u64`
/// 参与哈希——两者与 4.x 库字段的哈希输入一致，升级后已有磁盘缓存仍然命中。
fn cache_key(path: &str, item: &Entry) -> String {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    utils::format_cloud_time(item.modified).hash(&mut hasher);
    item.size.unwrap_or(0).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}
