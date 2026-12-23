//! 云端文件浏览与目录操作。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Query, State};
use cloud139::{ConflictOptions, EntryKind, RemoveOptions};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ListQuery {
    pub path: Option<String>,
    pub page: Option<i32>,
    pub page_size: Option<i32>,
}

/// `GET /api/files/list?path=/&page=1&page_size=100`。
/// 后端按目录全量缓存（TTL 5 分钟 + 写操作失效），分页只是缓存切片：
/// 重复进入目录零网络等待。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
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
    let (normalized, items) = state.dir_items(&path).await?;
    let start = ((page - 1) as usize) * (size as usize);
    let items_json: Vec<Value> = items
        .iter()
        .skip(start)
        .take(size as usize)
        .map(|item| {
            json!({
                "name": item.name,
                "kind": match item.kind {
                    EntryKind::File => "file",
                    // 与前端 FileItem 类型联合（'file' | 'dir'）保持一致。
                    EntryKind::Folder => "dir",
                    // EntryKind 标了 non_exhaustive，跨 crate 匹配要留兜底。
                    _ => "file",
                },
                "size": item.size.unwrap_or(0),
                "modified": crate::util::format_cloud_time(item.modified),
                "content_hash": item.content_hash,
                "content_hash_algorithm": item.content_hash_algorithm,
                // 官方 CDN 缩略图直链（预签名有时效，每次列目录刷新）
                "thumb_url": item.thumbnails.preferred(),
            })
        })
        .collect();
    Ok(Json(json!({
        "path": normalized,
        "total": items.len(),
        "items": items_json,
    })))
}

#[derive(Deserialize)]
pub struct PathDto {
    pub path: String,
}

#[derive(Deserialize)]
pub struct DownloadQuery {
    pub path: Option<String>,
}

/// `GET /api/files/download?path=`：取单个文件的下载直链 → `{url}`（对象存储的
/// 预签名地址，约 15 分钟有效）。浏览器直接连对象存储取字节，不经过本进程：
/// 远程访问时不再受服务器带宽与磁盘中转的限制，也不占服务器的临时盘。
/// 直链不绑定 IP（2026-12-20 真机验证，见 vendor 补丁清单），所以可以交给
/// 任何一端的浏览器去用。
pub async fn download(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<DownloadQuery>,
) -> ApiResult<Json<Value>> {
    let path = q.path.unwrap_or_default().trim().to_string();
    if path.is_empty() || path == "/" {
        return Err(ApiError::bad_request("path 不能为空或根目录"));
    }
    session.check_path(&path)?;
    // 列父目录找条目：走目录缓存（写操作已失效它）；有 ID 就按 ID 取直链，省掉路径解析。
    let name = crate::util::basename_of(&path);
    let parent = crate::util::parent_of(&path).unwrap_or_else(|| "/".to_string());
    let (_, items) = state.dir_items(&parent).await?;
    let Some(item) = items.iter().find(|item| item.name == name) else {
        return Err(ApiError::not_found("云端条目不存在"));
    };
    if matches!(item.kind, EntryKind::Folder) {
        return Err(ApiError::bad_request("目录请用 /api/downloads 打包下载"));
    }
    let client = state.client().await?;
    let url: String = match item.id.clone() {
        Some(id) => {
            state
                .blocking(move || {
                    tokio::runtime::Handle::current()
                        .block_on(client.personal().download_url_by_id(&id))
                })
                .await??
        }
        None => {
            state
                .blocking(move || {
                    tokio::runtime::Handle::current()
                        .block_on(client.personal().download_url(&path))
                })
                .await??
        }
    };
    Ok(Json(json!({ "url": url })))
}

/// `POST /api/files/mkdir`：递归创建云端目录（mkdir_all 语义）。
pub async fn mkdir(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<PathDto>,
) -> ApiResult<Json<Value>> {
    let path = dto.path.trim().to_string();
    if path.is_empty() {
        return Err(ApiError::bad_request("path 不能为空"));
    }
    session.check_path(&path)?;
    let parent = crate::util::parent_of(&path).unwrap_or_else(|| "/".to_string());
    // mkdir_all 只确定最后一段：解除该名的墓碑（删除后重建同名可见）。
    let name = crate::util::basename_of(&path);
    let client = state.client().await?;
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().mkdir_all(&path))
        })
        .await??;
    state.invalidate_dirs(&[&parent]);
    state.list_cache.unhide(&parent, &[&name]);
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct RenameDto {
    pub source: String,
    pub target_name: String,
    #[serde(default)]
    pub force: bool,
}

/// `POST /api/files/rename`：重命名云端条目。
pub async fn rename(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<RenameDto>,
) -> ApiResult<Json<Value>> {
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
    let client = state.client().await?;
    let conflict = if dto.force {
        ConflictOptions::allow_file_conflict()
    } else {
        ConflictOptions::default()
    };
    let parent = crate::util::parent_of(&source).unwrap_or_else(|| "/".to_string());
    // 旧名与新名先算好（闭包会移走 source / target_name）。
    let old = crate::util::basename_of(&source);
    let new = target_name.clone();
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().rename_with_options(
                &source,
                &target_name,
                conflict,
            ))
        })
        .await??;
    state.invalidate_dirs(&[&parent]);
    // 旧名登记墓碑压制云端滞后的旧列表；新名解除墓碑。先 hide 后 unhide，
    // 新旧同名时以 unhide 为准。
    state.list_cache.hide(&parent, &[&old]);
    state.list_cache.unhide(&parent, &[&new]);
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct MoveDto {
    pub sources: Vec<String>,
    pub target_dir: String,
}

/// `POST /api/files/move`：批量移动到目标目录。
pub async fn move_entries(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<MoveDto>,
) -> ApiResult<Json<Value>> {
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
    let client = state.client().await?;
    // 失效清单先算好（sources 会被移进闭包）：目标目录 + 各来源的父目录 + 来源目录本身。
    let mut inv: Vec<String> = vec![target_dir.clone()];
    // 墓碑清单同理：（来源父目录， 来源名）。
    let mut moved: Vec<(String, String)> = Vec::new();
    for s in &dto.sources {
        if let Some(p) = crate::util::parent_of(s) {
            let name = crate::util::basename_of(s);
            moved.push((p.clone(), name));
            inv.push(p);
        }
        inv.push(s.trim_end_matches('/').to_string());
    }
    let target = target_dir.clone();
    let sources = dto.sources;
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().move_entries_with_options(
                &sources,
                &target_dir,
                ConflictOptions::default(),
            ))
        })
        .await??;
    let refs: Vec<&str> = inv.iter().map(String::as_str).collect();
    state.invalidate_dirs(&refs);
    // 原名已离开来源目录：登记墓碑；目标目录按落地名解除墓碑
    // （同目录移动时 hide 后紧跟 unhide，等于不滤）。
    for (parent, name) in &moved {
        state.list_cache.hide(parent, &[name]);
        state.list_cache.unhide(&target, &[name]);
    }
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct CopyDto {
    pub sources: Vec<String>,
    pub target_dir: String,
    #[serde(default)]
    pub allow_file_conflict: bool,
}

/// `POST /api/files/copy`：批量复制到目标目录。
pub async fn copy(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<CopyDto>,
) -> ApiResult<Json<Value>> {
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
    let client = state.client().await?;
    // 目标目录的墓碑解除清单先算好（sources 会被移进闭包）：复制的落地名即来源名。
    let created: Vec<String> = dto
        .sources
        .iter()
        .map(|s| crate::util::basename_of(s))
        .collect();
    let sources = dto.sources;
    let conflict = if dto.allow_file_conflict {
        ConflictOptions::allow_file_conflict()
    } else {
        ConflictOptions::default()
    };
    let affected = target_dir.clone();
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().copy_with_options(
                &sources,
                &target_dir,
                conflict,
            ))
        })
        .await??;
    state.invalidate_dirs(&[&affected]);
    let created_refs: Vec<&str> = created.iter().map(String::as_str).collect();
    state.list_cache.unhide(&affected, &created_refs);
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct DeleteDto {
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
}

/// `POST /api/files/delete`：移入回收站。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<DeleteDto>,
) -> ApiResult<Json<Value>> {
    let path = dto.path.trim().to_string();
    if path.is_empty() || path == "/" {
        return Err(ApiError::bad_request("不能删除根目录"));
    }
    session.check_path(&path)?;
    let client = state.client().await?;
    let options = if dto.recursive {
        RemoveOptions::recursive()
    } else {
        RemoveOptions::default()
    };
    let parent = crate::util::parent_of(&path).unwrap_or_else(|| "/".to_string());
    let own = path.clone();
    let name = crate::util::basename_of(&own);
    state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.personal().remove_with_options(&path, options))
        })
        .await??;
    state.invalidate_dirs(&[&parent, &own]);
    // 删除走「移入回收站」：登记墓碑压制父目录云端滞后的旧列表。
    state.list_cache.hide(&parent, &[&name]);
    Ok(Json(json!({"ok": true})))
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(_c: &mut crate::api::contract::Contract) {}
