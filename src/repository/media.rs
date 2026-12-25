//! `media` 域数据访问：云端元数据定位、原图下载落盘、缩略图直链下载。
//!
//! 只做 I/O（经 [`AppState::blocking`] 桥接 cloud139 / HTTP）；缓存键、缩略图
//! 生成决策、响应构建在 [`crate::service::media`]。

use std::path::Path;
use std::sync::Arc;

use cloud139::{Cloud139, Entry, EntryKind, download::DownloadOptions};

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::utils;

/// 查询云端文件元数据（经目录列表缓存定位），目录返回 400。
pub async fn stat_remote(state: &Arc<AppState>, path: &str) -> ApiResult<Entry> {
    let parent = utils::parent_of(path).ok_or_else(|| ApiError::bad_request("无效的云端路径"))?;
    let name = utils::basename_of(path);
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

/// 文件已缓存则跳过；否则经阻塞线程桥接下载到目标位置。
pub async fn ensure_cached(
    state: &Arc<AppState>,
    client: &Arc<Cloud139>,
    remote: &str,
    target: &Path,
) -> ApiResult<()> {
    if crate::utils::exists(target).await {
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

/// 下载缩略图直链到磁盘（临时名写入 + 改名，避免并发/中断产生半截文件）。
pub async fn download_to_file(url: &str, dst: &Path) -> Result<(), String> {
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
