//! `files` 域的业务逻辑：分页、路径权限、目录缓存失效、列表墓碑、DTO 映射。
//!
//! 不依赖 axum；[`crate::api::files`] 只做提取参数 + 调这里 + 包 `Json`。
//! 所有写操作成功后照仓规失效受影响目录的缓存并登记 / 解除墓碑。

use std::sync::Arc;

use cloud139::EntryKind;

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::repository::files as repo;
use crate::schema::files::{
    CopyRequest, DeleteRequest, DownloadLink, DownloadQuery, FileItem, FileListResult, ItemKind,
    ListQuery, MoveRequest, PathRequest, RenameRequest,
};
use crate::security::remote::Session;
use crate::utils;

/// `GET /api/files/list`：校验分页参数、读目录缓存、切片成页、映射成条目。
pub async fn list(
    state: &Arc<AppState>,
    session: &Session,
    q: ListQuery,
) -> ApiResult<FileListResult> {
    let page = q.page.unwrap_or(1);
    if page < 1 {
        return Err(ApiError::bad_request("page 必须从 1 开始"));
    }
    let size = q.page_size.unwrap_or(500);
    if !(1..=500).contains(&size) {
        return Err(ApiError::bad_request("page_size 必须在 1~500 之间"));
    }
    let path = q.path.unwrap_or_else(|| "/".to_string());
    session.check_path(&path)?;
    let (normalized, all) = repo::list_dir(state, &path).await?;
    let start = ((page - 1) as usize) * (size as usize);
    let total = all.len();
    let items: Vec<FileItem> = all
        .iter()
        .skip(start)
        .take(size as usize)
        .map(|item| FileItem {
            name: item.name.clone(),
            kind: ItemKind::from(&item.kind),
            size: item.size.unwrap_or(0),
            modified: utils::format_cloud_time(item.modified),
            content_hash: item.content_hash.clone(),
            content_hash_algorithm: item.content_hash_algorithm.clone(),
            // 官方 CDN 缩略图直链（预签名有时效，每次列目录刷新）
            thumb_url: item.thumbnails.preferred().map(str::to_string),
        })
        .collect();
    Ok(FileListResult {
        path: normalized,
        total,
        items,
    })
}

/// `GET /api/files/download`：列父目录找条目并取该文件的下载直链。
pub async fn download(
    state: &Arc<AppState>,
    session: &Session,
    q: DownloadQuery,
) -> ApiResult<DownloadLink> {
    let path = q.path.unwrap_or_default().trim().to_string();
    if path.is_empty() || path == "/" {
        return Err(ApiError::bad_request("path 不能为空或根目录"));
    }
    session.check_path(&path)?;
    // 列父目录找条目：走目录缓存（写操作已失效它）；有 ID 就按 ID 取直链，省掉路径解析。
    let name = utils::basename_of(&path);
    let parent = utils::parent_of(&path).unwrap_or_else(|| "/".to_string());
    let (_, items) = repo::list_dir(state, &parent).await?;
    let Some(item) = items.iter().find(|item| item.name == name) else {
        return Err(ApiError::not_found("云端条目不存在"));
    };
    if matches!(item.kind, EntryKind::Folder) {
        return Err(ApiError::bad_request("目录请用 /api/downloads 打包下载"));
    }
    let url = repo::download_url(state, item.id.clone()).await?;
    Ok(DownloadLink { url })
}

/// `POST /api/files/mkdir`：递归创建目录，解除该名墓碑（删除后重建同名可见）。
pub async fn mkdir(state: &Arc<AppState>, session: &Session, dto: PathRequest) -> ApiResult<()> {
    let path = dto.path.trim().to_string();
    if path.is_empty() {
        return Err(ApiError::bad_request("path 不能为空"));
    }
    session.check_path(&path)?;
    let parent = utils::parent_of(&path).unwrap_or_else(|| "/".to_string());
    let name = utils::basename_of(&path);
    repo::mkdir_all(state, &path).await?;
    state.invalidate_dirs(&[&parent]);
    state.list_cache.unhide(&parent, &[&name]);
    Ok(())
}

/// `POST /api/files/rename`：重命名，旧名登记墓碑、新名解除墓碑。
pub async fn rename(state: &Arc<AppState>, session: &Session, dto: RenameRequest) -> ApiResult<()> {
    let source = dto.source.trim().to_string();
    if source.is_empty() {
        return Err(ApiError::bad_request("source 不能为空"));
    }
    let target_name = dto.target_name.trim().to_string();
    if target_name.is_empty() {
        return Err(ApiError::bad_request("target_name 不能为空"));
    }
    // 只检查来源路径：新名落在同一父目录下，出不了来源的根。
    session.check_path(&source)?;
    let parent = utils::parent_of(&source).unwrap_or_else(|| "/".to_string());
    // 旧名与新名先算好（下面要登记墓碑）。
    let old = utils::basename_of(&source);
    let new = target_name.clone();
    repo::rename(state, &source, &target_name, dto.force).await?;
    state.invalidate_dirs(&[&parent]);
    // 旧名登记墓碑压制云端滞后的旧列表；新名解除墓碑。先 hide 后 unhide，
    // 新旧同名时以 unhide 为准。
    state.list_cache.hide(&parent, &[&old]);
    state.list_cache.unhide(&parent, &[&new]);
    Ok(())
}

/// `POST /api/files/move`：批量移动，失效来源 / 目标目录并搬墓碑。
pub async fn move_entries(
    state: &Arc<AppState>,
    session: &Session,
    dto: MoveRequest,
) -> ApiResult<()> {
    if dto.sources.is_empty() {
        return Err(ApiError::bad_request("sources 不能为空"));
    }
    let target_dir = dto.target_dir.trim().to_string();
    if target_dir.is_empty() {
        return Err(ApiError::bad_request("target_dir 不能为空"));
    }
    for source in &dto.sources {
        session.check_path(source)?;
    }
    session.check_path(&target_dir)?;
    // 失效清单先算好：目标目录 + 各来源的父目录 + 来源目录本身。
    let mut inv: Vec<String> = vec![target_dir.clone()];
    // 墓碑清单同理：（来源父目录， 来源名）。
    let mut moved: Vec<(String, String)> = Vec::new();
    for s in &dto.sources {
        if let Some(p) = utils::parent_of(s) {
            let name = utils::basename_of(s);
            moved.push((p.clone(), name));
            inv.push(p);
        }
        inv.push(s.trim_end_matches('/').to_string());
    }
    repo::mv(state, &dto.sources, &target_dir).await?;
    let refs: Vec<&str> = inv.iter().map(String::as_str).collect();
    state.invalidate_dirs(&refs);
    // 原名已离开来源目录：登记墓碑；目标目录按落地名解除墓碑
    // （同目录移动时 hide 后紧跟 unhide，等于不滤）。
    for (parent, name) in &moved {
        state.list_cache.hide(parent, &[name]);
        state.list_cache.unhide(&target_dir, &[name]);
    }
    Ok(())
}

/// `POST /api/files/copy`：批量复制，解除目标目录里落地名的墓碑。
pub async fn copy(state: &Arc<AppState>, session: &Session, dto: CopyRequest) -> ApiResult<()> {
    if dto.sources.is_empty() {
        return Err(ApiError::bad_request("sources 不能为空"));
    }
    let target_dir = dto.target_dir.trim().to_string();
    if target_dir.is_empty() {
        return Err(ApiError::bad_request("target_dir 不能为空"));
    }
    for source in &dto.sources {
        session.check_path(source)?;
    }
    session.check_path(&target_dir)?;
    // 目标目录的墓碑解除清单先算好：复制的落地名即来源名。
    let created: Vec<String> = dto.sources.iter().map(|s| utils::basename_of(s)).collect();
    repo::cp(state, &dto.sources, &target_dir, dto.allow_file_conflict).await?;
    state.invalidate_dirs(&[&target_dir]);
    let created_refs: Vec<&str> = created.iter().map(String::as_str).collect();
    state.list_cache.unhide(&target_dir, &created_refs);
    Ok(())
}

/// `POST /api/files/delete`：移入回收站，失效父目录并登记墓碑。
pub async fn delete(state: &Arc<AppState>, session: &Session, dto: DeleteRequest) -> ApiResult<()> {
    let path = dto.path.trim().to_string();
    if path.is_empty() || path == "/" {
        return Err(ApiError::bad_request("不能删除根目录"));
    }
    session.check_path(&path)?;
    let parent = utils::parent_of(&path).unwrap_or_else(|| "/".to_string());
    let own = path.clone();
    let name = utils::basename_of(&own);
    let removed = repo::remove(state, &path, dto.recursive).await;
    // 「移入回收站」是异步批量任务（提交 → 轮询任务状态 → 逐个核对失败条目）。轮询阶段遇到
    // 瞬时网络错误会让整次调用报错（映射成 502），但云端任务往往仍在继续、最终把条目移入
    // 回收站。因此：① 无论成败都失效缓存，避免把已删除的条目当缓存继续返回最多 5 分钟
    // （幽灵条目）；② 报错时实时查一次父目录，条目已不在 = 实际已删除，按成功收场，别把
    // 成功报成 502；判不了（列目录也失败）才原样上抛。
    state.invalidate_dirs(&[&parent, &own]);
    if let Err(err) = removed {
        match state.fresh_dir_names(&parent).await {
            Ok(names) if !names.contains(&name) => {}
            _ => return Err(err),
        }
    }
    // 删除走「移入回收站」：登记墓碑压制父目录云端滞后的旧列表。
    state.list_cache.hide(&parent, &[&name]);
    Ok(())
}
