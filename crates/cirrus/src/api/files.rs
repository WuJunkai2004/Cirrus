//! 云端文件浏览与目录操作。

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Query, State};
use cloud139::{ConflictOptions, EntryKind, RemoveOptions};
use serde::{Deserialize, Serialize};

use super::dto;
use crate::error::{ApiError, ApiResult};
use crate::remote::Session;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ListQuery {
    pub path: Option<String>,
    pub page: Option<i32>,
    pub page_size: Option<i32>,
}

/// 目录条目的种类（`GET /api/files/list` 的 `kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// 普通文件。
    File,
    /// 目录。
    Dir,
}

impl From<&EntryKind> for ItemKind {
    fn from(kind: &EntryKind) -> Self {
        match kind {
            EntryKind::File => Self::File,
            EntryKind::Folder => Self::Dir,
            // EntryKind 标了 non_exhaustive，跨 crate 匹配要留兜底。
            _ => Self::File,
        }
    }
}

/// 目录列表的单个条目（`GET /api/files/list` 的 `items` 元素）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FileItem {
    /// 条目名称，不含父路径。
    pub name: String,
    /// 条目的种类：文件或目录。
    pub kind: ItemKind,
    /// 文件大小（字节）；云端没给时按 0。
    pub size: u64,
    /// 修改时间（东八区墙钟）。
    pub modified: String,
    /// 服务端提供的内容摘要；云端没给时为 null。
    pub content_hash: Option<String>,
    /// 内容摘要使用的算法；云端没给时为 null。
    pub content_hash_algorithm: Option<String>,
    /// 官方 CDN 缩略图直链（预签名有时效，每次列目录刷新）；没有时为 null。
    pub thumb_url: Option<String>,
}

/// `GET /api/files/list` 的响应：一页目录缓存切片。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FileListResult {
    /// 归一化后的目录路径。
    pub path: String,
    /// 目录条目总数（分页只切 `items`）。
    pub total: usize,
    /// 本页条目。
    pub items: Vec<FileItem>,
}

/// `GET /api/files/download` 的响应。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DownloadLink {
    /// 对象存储的预签名直链（约 15 分钟有效，不绑定 IP / UA）。
    pub url: String,
}

/// `GET /api/files/list?path=/&page=1&page_size=100`。
/// 后端按目录全量缓存（TTL 5 分钟 + 写操作失效），分页只是缓存切片：
/// 重复进入目录零网络等待。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<FileListResult>> {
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
    let (normalized, all) = state.dir_items(&path).await?;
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
            modified: crate::util::format_cloud_time(item.modified),
            content_hash: item.content_hash.clone(),
            content_hash_algorithm: item.content_hash_algorithm.clone(),
            // 官方 CDN 缩略图直链（预签名有时效，每次列目录刷新）
            thumb_url: item.thumbnails.preferred().map(str::to_string),
        })
        .collect();
    Ok(Json(FileListResult {
        path: normalized,
        total,
        items,
    }))
}

#[derive(Deserialize, schemars::JsonSchema)]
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
) -> ApiResult<Json<DownloadLink>> {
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
    Ok(Json(DownloadLink { url }))
}

/// `POST /api/files/mkdir`：递归创建云端目录（mkdir_all 语义）。
pub async fn mkdir(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<PathDto>,
) -> ApiResult<Json<dto::OkResult>> {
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
    Ok(Json(dto::OkResult { ok: true }))
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct RenameDto {
    pub source: String,
    pub target_name: String,
    /// 新名字已被别的文件占用时放行；涉及目录的冲突照旧报错。缺省 false。
    #[serde(default)]
    pub force: bool,
}

/// `POST /api/files/rename`：重命名云端条目。
pub async fn rename(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<RenameDto>,
) -> ApiResult<Json<dto::OkResult>> {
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
    Ok(Json(dto::OkResult { ok: true }))
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct MoveDto {
    pub sources: Vec<String>,
    pub target_dir: String,
}

/// `POST /api/files/move`：批量移动到目标目录。
pub async fn move_entries(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<MoveDto>,
) -> ApiResult<Json<dto::OkResult>> {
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
    Ok(Json(dto::OkResult { ok: true }))
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CopyDto {
    pub sources: Vec<String>,
    pub target_dir: String,
    /// 目标目录里已有同名文件时放行；涉及目录的冲突照旧报错。缺省 false。
    #[serde(default)]
    pub allow_file_conflict: bool,
}

/// `POST /api/files/copy`：批量复制到目标目录。
pub async fn copy(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<CopyDto>,
) -> ApiResult<Json<dto::OkResult>> {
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
    Ok(Json(dto::OkResult { ok: true }))
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct DeleteDto {
    pub path: String,
    /// 目录连同内容一并移入回收站；缺省 false。
    #[serde(default)]
    pub recursive: bool,
}

/// `POST /api/files/delete`：移入回收站。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Json(dto): Json<DeleteDto>,
) -> ApiResult<Json<dto::OkResult>> {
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
    Ok(Json(dto::OkResult { ok: true }))
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // GET /api/files/list：目录列表（FileItem / ItemKind 随它嵌套进 $defs，方向沿用根）
    c.response::<FileListResult>("GET /api/files/list");
    // GET /api/files/download：下载直链
    c.response::<DownloadLink>("GET /api/files/download");
    // POST /api/files/mkdir
    c.request::<PathDto>("POST /api/files/mkdir");
    c.response::<dto::OkResult>("POST /api/files/mkdir");
    // POST /api/files/rename
    c.request::<RenameDto>("POST /api/files/rename");
    c.response::<dto::OkResult>("POST /api/files/rename");
    // POST /api/files/move
    c.request::<MoveDto>("POST /api/files/move");
    c.response::<dto::OkResult>("POST /api/files/move");
    // POST /api/files/copy
    c.request::<CopyDto>("POST /api/files/copy");
    c.response::<dto::OkResult>("POST /api/files/copy");
    // POST /api/files/delete
    c.request::<DeleteDto>("POST /api/files/delete");
    c.response::<dto::OkResult>("POST /api/files/delete");
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// 条目的键名与可空性锁死（旧 `json!` 形态，各字段样本值互不相同）。
    #[test]
    fn file_item_shape_is_locked() {
        let item = FileItem {
            name: "照片.jpg".to_string(),
            kind: ItemKind::File,
            size: 2048,
            modified: "2026-01-02 03:04:05".to_string(),
            content_hash: Some("md5-abc123".to_string()),
            content_hash_algorithm: Some("MD5".to_string()),
            thumb_url: Some("https://thumb.example/large".to_string()),
        };
        assert_eq!(
            serde_json::to_value(&item).unwrap(),
            json!({
                "name": "照片.jpg",
                "kind": "file",
                "size": 2048,
                "modified": "2026-01-02 03:04:05",
                "content_hash": "md5-abc123",
                "content_hash_algorithm": "MD5",
                "thumb_url": "https://thumb.example/large",
            })
        );
        // 云端没给摘要 / 缩略图时发 null，但键恒在。
        let bare = FileItem {
            name: "备份".to_string(),
            kind: ItemKind::Dir,
            size: 7,
            modified: "2026-03-04 05:06:07".to_string(),
            content_hash: None,
            content_hash_algorithm: None,
            thumb_url: None,
        };
        let value = serde_json::to_value(&bare).unwrap();
        assert_eq!(value.get("content_hash"), Some(&Value::Null));
        assert_eq!(value.get("content_hash_algorithm"), Some(&Value::Null));
        assert_eq!(value.get("thumb_url"), Some(&Value::Null));
        assert_eq!(value.get("kind"), Some(&json!("dir")));
    }

    /// `GET /api/files/list` 的响应形态锁死。
    #[test]
    fn file_list_result_shape_is_locked() {
        let page = FileListResult {
            path: "/手机图片".to_string(),
            total: 2,
            items: vec![
                FileItem {
                    name: "IMG_1.jpg".to_string(),
                    kind: ItemKind::File,
                    size: 123,
                    modified: "2024-05-01 10:00:00".to_string(),
                    content_hash: None,
                    content_hash_algorithm: None,
                    thumb_url: None,
                },
                FileItem {
                    name: "随手拍".to_string(),
                    kind: ItemKind::Dir,
                    size: 0,
                    modified: "2024-05-02 10:00:00".to_string(),
                    content_hash: None,
                    content_hash_algorithm: None,
                    thumb_url: None,
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&page).unwrap(),
            json!({
                "path": "/手机图片",
                "total": 2,
                "items": [
                    {
                        "name": "IMG_1.jpg",
                        "kind": "file",
                        "size": 123,
                        "modified": "2024-05-01 10:00:00",
                        "content_hash": null,
                        "content_hash_algorithm": null,
                        "thumb_url": null,
                    },
                    {
                        "name": "随手拍",
                        "kind": "dir",
                        "size": 0,
                        "modified": "2024-05-02 10:00:00",
                        "content_hash": null,
                        "content_hash_algorithm": null,
                        "thumb_url": null,
                    },
                ],
            })
        );
    }

    /// `GET /api/files/download` 的响应形态锁死。
    #[test]
    fn download_link_shape_is_locked() {
        let link = DownloadLink {
            url: "https://dl.example/file?sig=x".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&link).unwrap(),
            json!({"url": "https://dl.example/file?sig=x"})
        );
    }

    /// cloud139 条目 → 接口种类：文件与目录的映射。
    #[test]
    fn item_kind_maps_cloud_entries() {
        assert_eq!(ItemKind::from(&EntryKind::File), ItemKind::File);
        assert_eq!(ItemKind::from(&EntryKind::Folder), ItemKind::Dir);
        assert_eq!(serde_json::to_value(ItemKind::File).unwrap(), json!("file"));
        assert_eq!(serde_json::to_value(ItemKind::Dir).unwrap(), json!("dir"));
    }

    /// 五个目录操作的请求体形态锁死（后端能接受这些形态）。
    #[test]
    fn write_dtos_accept_expected_shape() {
        let mkdir: PathDto =
            serde_json::from_value(json!({"path": "/新建文件夹"})).expect("mkdir 请求体应可解析");
        assert_eq!(mkdir.path, "/新建文件夹");

        let rename: RenameDto = serde_json::from_value(
            json!({"source": "/a/旧名.txt", "target_name": "新名.txt", "force": true}),
        )
        .expect("rename 请求体应可解析");
        assert_eq!(rename.source, "/a/旧名.txt");
        assert_eq!(rename.target_name, "新名.txt");
        assert!(rename.force);
        // force 可省略（按 false）。
        let no_force: RenameDto =
            serde_json::from_value(json!({"source": "/a", "target_name": "b"}))
                .expect("不带 force 的 rename 请求体应可解析");
        assert!(!no_force.force);

        let mv: MoveDto = serde_json::from_value(
            json!({"sources": ["/a/1.txt", "/a/2.txt"], "target_dir": "/b"}),
        )
        .expect("move 请求体应可解析");
        assert_eq!(mv.sources, ["/a/1.txt", "/a/2.txt"]);
        assert_eq!(mv.target_dir, "/b");

        let copy: CopyDto = serde_json::from_value(
            json!({"sources": ["/a/1.txt"], "target_dir": "/b", "allow_file_conflict": true}),
        )
        .expect("copy 请求体应可解析");
        assert_eq!(copy.sources, ["/a/1.txt"]);
        assert_eq!(copy.target_dir, "/b");
        assert!(copy.allow_file_conflict);

        let delete: DeleteDto =
            serde_json::from_value(json!({"path": "/a/1.txt", "recursive": true}))
                .expect("delete 请求体应可解析");
        assert_eq!(delete.path, "/a/1.txt");
        assert!(delete.recursive);
    }
}
