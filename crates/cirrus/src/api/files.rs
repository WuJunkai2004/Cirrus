//! 云端文件浏览与目录操作。

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::Json;
use cloud139::{ConflictOptions, EntryKind, RemoveOptions};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ListQuery {
    pub path: Option<String>,
    pub page: Option<i32>,
    pub page_size: Option<i32>,
}

/// `GET /api/files/list?path=/&page=1&page_size=100`。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let client = state.client().await?;
    let mut options = cloud139::ListOptions::default();
    if let Some(page) = q.page {
        if page < 1 {
            return Err(ApiError::bad_request("page 必须从 1 开始"));
        }
        options.page = page;
    }
    if let Some(size) = q.page_size {
        if !(1..=500).contains(&size) {
            return Err(ApiError::bad_request("page_size 必须在 1~500 之间"));
        }
        options.page_size = size;
    }
    let path = q.path.unwrap_or_else(|| "/".to_string());
    let result = state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.list_with_options(&path, options))
        })
        .await??;
    let items: Vec<Value> = result
        .items
        .iter()
        .map(|item| {
            json!({
                "name": item.name,
                "kind": match item.kind {
                    EntryKind::File => "file",
                    // 与前端 FileItem 类型联合（'file' | 'dir'）保持一致。
                    EntryKind::Folder => "dir",
                },
                "size": item.size,
                "modified": item.modified,
                "content_hash": item.content_hash,
                "content_hash_algorithm": item.content_hash_algorithm,
            })
        })
        .collect();
    Ok(Json(json!({
        "path": result.path,
        "total": result.total,
        "items": items,
    })))
}

#[derive(Deserialize)]
pub struct PathDto {
    pub path: String,
}

/// `POST /api/files/mkdir`：递归创建云端目录（mkdir_all 语义）。
pub async fn mkdir(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<PathDto>,
) -> ApiResult<Json<Value>> {
    let path = dto.path.trim().to_string();
    if path.is_empty() {
        return Err(ApiError::bad_request("path 不能为空"));
    }
    let client = state.client().await?;
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.mkdir_all(&path))
        })
        .await??;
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
    let client = state.client().await?;
    let conflict = if dto.force {
        ConflictOptions::allow_file_conflict()
    } else {
        ConflictOptions::default()
    };
    state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.rename_with_options(&source, &target_name, conflict))
        })
        .await??;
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
    Json(dto): Json<MoveDto>,
) -> ApiResult<Json<Value>> {
    if dto.sources.is_empty() {
        return Err(ApiError::bad_request("sources 不能为空"));
    }
    let target_dir = dto.target_dir.trim().to_string();
    if target_dir.is_empty() {
        return Err(ApiError::bad_request("target_dir 不能为空"));
    }
    let client = state.client().await?;
    let sources = dto.sources;
    state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.move_entries_with_options(&sources, &target_dir, ConflictOptions::default()))
        })
        .await??;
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
    Json(dto): Json<CopyDto>,
) -> ApiResult<Json<Value>> {
    if dto.sources.is_empty() {
        return Err(ApiError::bad_request("sources 不能为空"));
    }
    let target_dir = dto.target_dir.trim().to_string();
    if target_dir.is_empty() {
        return Err(ApiError::bad_request("target_dir 不能为空"));
    }
    let client = state.client().await?;
    let sources = dto.sources;
    let conflict = if dto.allow_file_conflict {
        ConflictOptions::allow_file_conflict()
    } else {
        ConflictOptions::default()
    };
    state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.copy_with_options(&sources, &target_dir, conflict))
        })
        .await??;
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
    Json(dto): Json<DeleteDto>,
) -> ApiResult<Json<Value>> {
    let path = dto.path.trim().to_string();
    if path.is_empty() || path == "/" {
        return Err(ApiError::bad_request("不能删除根目录"));
    }
    let client = state.client().await?;
    let options = if dto.recursive {
        RemoveOptions::recursive()
    } else {
        RemoveOptions::default()
    };
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.remove_with_options(&path, options))
        })
        .await??;
    Ok(Json(json!({"ok": true})))
}
