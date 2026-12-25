//! `files` 域的数据访问：云端目录读写与下载直链。
//!
//! 只做「把请求打给云端」，不判断分页 / 权限 / 缓存失效 / 墓碑（在
//! [`crate::service::files`]）。所有 cloud139 调用照仓规经 [`AppState::blocking`]。

use std::sync::Arc;

use cloud139::{ConflictPolicy, Entry, EntryRef, remove::RemoveOptions};

use crate::core::error::ApiResult;
use crate::core::state::AppState;

/// 列一个目录的全量条目。走目录 TTL 缓存 + 墓碑，返回库归一化路径。
pub async fn list_dir(state: &Arc<AppState>, dir: &str) -> ApiResult<(String, Arc<Vec<Entry>>)> {
    state.dir_items(dir).await
}

/// 取单个文件的下载直链（按条目 ID）。
pub async fn download_url(state: &Arc<AppState>, id: String) -> ApiResult<String> {
    let client = state.client().await?;
    let url = state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.personal().download_url(EntryRef::Id(&id)))
        })
        .await??;
    Ok(url)
}

/// 递归创建云端目录（`mkdir_all` 语义）。
pub async fn mkdir_all(state: &Arc<AppState>, path: &str) -> ApiResult<()> {
    let client = state.client().await?;
    let path = path.to_string();
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().mkdir_all(&path))
        })
        .await??;
    Ok(())
}

/// 重命名一个云端条目（`force` = 允许顶掉同名文件）。
pub async fn rename(
    state: &Arc<AppState>,
    source: &str,
    target_name: &str,
    force: bool,
) -> ApiResult<()> {
    let client = state.client().await?;
    let conflict = if force {
        ConflictPolicy::AllowFileConflict
    } else {
        ConflictPolicy::Reject
    };
    let source = source.to_string();
    let target = target_name.to_string();
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(
                client
                    .personal()
                    .rename_with_options(&source, &target, conflict),
            )
        })
        .await??;
    Ok(())
}

/// 批量移动条目到目标目录（同名冲突拒绝）。
pub async fn mv(state: &Arc<AppState>, sources: &[String], target_dir: &str) -> ApiResult<()> {
    let client = state.client().await?;
    let sources: Vec<String> = sources.to_vec();
    let target = target_dir.to_string();
    state
        .blocking(move || {
            let refs: Vec<EntryRef> = sources.iter().map(|s| EntryRef::from(s.as_str())).collect();
            tokio::runtime::Handle::current().block_on(client.personal().mv_with_options(
                &refs,
                &target,
                ConflictPolicy::Reject,
            ))
        })
        .await??;
    Ok(())
}

/// 批量复制条目到目标目录（`allow_file_conflict` = 允许顶掉同名文件）。
pub async fn cp(
    state: &Arc<AppState>,
    sources: &[String],
    target_dir: &str,
    allow_file_conflict: bool,
) -> ApiResult<()> {
    let client = state.client().await?;
    let sources: Vec<String> = sources.to_vec();
    let target = target_dir.to_string();
    let conflict = if allow_file_conflict {
        ConflictPolicy::AllowFileConflict
    } else {
        ConflictPolicy::Reject
    };
    state
        .blocking(move || {
            let refs: Vec<EntryRef> = sources.iter().map(|s| EntryRef::from(s.as_str())).collect();
            tokio::runtime::Handle::current()
                .block_on(client.personal().cp_with_options(&refs, &target, conflict))
        })
        .await??;
    Ok(())
}

/// 删除一个云端条目（移入回收站；`recursive` = 连目录内容一并）。
pub async fn remove(state: &Arc<AppState>, path: &str, recursive: bool) -> ApiResult<()> {
    let client = state.client().await?;
    let options = if recursive {
        RemoveOptions::recursive()
    } else {
        RemoveOptions::default()
    };
    let path = path.to_string();
    state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.personal().remove_with_options(&path, options))
        })
        .await??;
    Ok(())
}
