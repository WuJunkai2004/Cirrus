//! 上传：multipart 流式落盘后转发 139，以及本地路径直传。

use std::collections::{HashMap, HashSet};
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

use crate::config::Permission;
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
/// 目录拖拽上传），后端会先对父目录 `mkdir_all`，再把文件传进该父目录。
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
    // 覆盖闸：没有 web-delete 的账号不能碰云端已有条目——任何一个文件的目标
    // 位置已有同名条目，整个请求就在这里 403，一个都不传。必须在启动后台任务
    // 之前判定（HTTP 应答要在任何上传开始前给出）。force 标志不豁免：这条
    // 上传链路的 force 只是「同名时让云端给新文件另分配名字」（vendor
    // cloud139 的 `check_upload_conflicts`：force=false 同名直接报错），照样
    // 会在用户的目录里塞进重复条目。本机 / 主人会话、带 web-delete 的账号
    // 不受限制。
    if needs_no_overwrite_gate(&session) {
        match overwrite_conflict(&state, &remote_dir, &items).await {
            Ok(Some(path)) => {
                let _ = tokio::fs::remove_dir_all(&upload_dir).await;
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    format!("云端已有同名条目：{path}，该账号不能覆盖"),
                ));
            }
            Ok(None) => {}
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&upload_dir).await;
                return Err(e);
            }
        }
    }
    let name = if items.len() == 1 {
        util::basename_of(&items[0].sub_path)
    } else {
        format!("上传 {} 个文件", items.len())
    };
    // 整批的大小开工前就登记（见 `Transfer::plan_bytes`）：库是每开始一个文件才向
    // 进度工厂要对象，总量那时才累计的话，每传完一个文件「已传」都恰好追平「总量」，
    // 进度条会反复跳到 100% 再回落。
    let planned = planned_bytes(&items).await;
    let transfer =
        state.register_transfer_planned(TransferKind::Upload, name, remote_dir.clone(), planned);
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
    // 预登记了却没传到的字节（中途出错）从总量里扣掉。
    transfer.settle_planned();
    transfer.complete(result.map_err(|e: ApiError| e.message));
    state.emit_transfer(&transfer, true);
}

/// 整批待上传文件的总字节数：临时文件已全部落盘，落盘大小就是上传大小。
/// 读不到大小的按 0 计——轮到它时库会如实报错。
async fn planned_bytes(items: &[UploadItem]) -> i64 {
    let mut total: u64 = 0;
    for item in items {
        if let Ok(meta) = tokio::fs::metadata(&item.temp).await {
            total = total.saturating_add(meta.len());
        }
    }
    total.min(i64::MAX as u64) as i64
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
    // 预登记了却没传到的字节（中途出错 / 取消）从总量里扣掉。
    transfer.settle_planned();
    transfer.complete(result.map_err(|e: ApiError| e.message));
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

/// 是否要做「不许覆盖」的检查（纯函数）：只有没有 `web-delete` 的账号会话
/// 受限；本机 / 主人会话、带 `web-delete` 的账号都不受限。
fn needs_no_overwrite_gate(session: &Session) -> bool {
    session.is_account() && !session.has(Permission::WebDelete)
}

/// 一个上传目标的云端落点：(父目录, 落地文件名)。
type UploadTarget = (String, String);

/// 一个待上传文件的云端落点目录（纯函数）：带相对子路径的归到它的父目录
/// （目录拖拽上传保持目录结构），其余就是目标目录。
///
/// 覆盖闸（[`upload_targets`]）、建父目录、真正的上传三处共用它——判的位置、
/// 建的目录、传的位置必须是同一个，否则闸门查的是子目录、文件却落在别处。
/// 库上传单个文件时只认「传进某目录 + 以本地文件名作云端名」，落点目录由这里决定。
fn target_dir_of(remote_dir: &str, sub_path: &str) -> String {
    match sub_path.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() => util::join_remote(remote_dir, parent),
        _ => remote_dir.to_string(),
    }
}

/// 把待上传清单折算成云端落点清单（纯函数）：带子路径的文件按它的父目录
/// 归位（目录拖拽上传的中间目录是逐级 `mkdir_all` 出来的）；落地文件名 =
/// 临时文件名（上传即以本地文件名作云端名，见 [`store_field`]）。
fn upload_targets(remote_dir: &str, items: &[UploadItem]) -> Vec<UploadTarget> {
    items
        .iter()
        .map(|item| {
            let name = item
                .temp
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            (target_dir_of(remote_dir, &item.sub_path), name)
        })
        .collect()
}

/// 在已有条目名里找第一个撞上的目标（纯函数）：返回撞名的完整云端路径。
///
/// `existing` 是「父目录 → 该目录现有条目名集合」。只比对落地目录的名字：
/// 顶层文件夹已存在不影响它里面新名字的文件（目录上传按每个文件的完整
/// 目标路径逐个判）。
fn first_conflict(
    targets: &[UploadTarget],
    existing: &HashMap<String, HashSet<String>>,
) -> Option<String> {
    targets.iter().find_map(|(dir, name)| {
        existing
            .get(dir)
            .is_some_and(|names| names.contains(name))
            .then(|| util::join_remote(dir, name))
    })
}

/// 覆盖闸的检查体：逐个目标父目录实时拉取云端条目名（每个目录一次往返），
/// 返回第一个撞名的完整云端路径（无撞名 = `None`）。拉取失败原样上抛，
/// 由调用方清掉临时目录后转成响应。
async fn overwrite_conflict(
    state: &Arc<AppState>,
    remote_dir: &str,
    items: &[UploadItem],
) -> ApiResult<Option<String>> {
    let targets = upload_targets(remote_dir, items);
    let mut parents: Vec<&str> = targets.iter().map(|(dir, _)| dir.as_str()).collect();
    parents.sort_unstable();
    parents.dedup();
    let mut existing: HashMap<String, HashSet<String>> = HashMap::with_capacity(parents.len());
    for parent in parents {
        existing.insert(parent.to_string(), state.fresh_dir_names(parent).await?);
    }
    Ok(first_conflict(&targets, &existing))
}

/// 一个文件字段在临时目录里的落盘路径（纯函数）：每个字段独占一个 `slot` 子目录，
/// 文件名保留原始 basename——cloud139 以本地文件名作云端名，落盘名就是云端名。
///
/// 不能把所有字段平铺在请求目录里：目录拖拽上传的 `filename` 带相对子路径，
/// `a/图.jpg` 与 `b/图.jpg` 的 basename 相同，后写的字段会覆盖先写的临时文件，
/// 两个云端文件都拿到后一份的内容（出过）。
fn temp_path_for(dir: &Path, slot: &str, filename: &str) -> PathBuf {
    let base = util::sanitize_filename(&util::basename_of(filename));
    let name = if base.is_empty() {
        format!("{}.bin", Uuid::new_v4())
    } else {
        base
    };
    dir.join(slot).join(name)
}

/// 把 multipart 文件字段流式写入临时目录。
///
/// 临时文件名保留原始 basename（cloud139 以本地文件名作为云端文件名），
/// 每个字段独占一个 uuid 子目录（见 [`temp_path_for`]）。
async fn store_field(dir: &Path, filename: &str, mut field: Field<'_>) -> ApiResult<UploadItem> {
    let temp = temp_path_for(dir, &Uuid::new_v4().to_string(), filename);
    let slot = temp.parent().unwrap_or(dir).to_path_buf();
    tokio::fs::create_dir_all(&slot).await?;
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
        let dir = target_dir_of(&remote_dir, &item.sub_path);
        if dir != remote_dir {
            util::ensure_remote_dir(Arc::clone(&base), dir).await?;
        }
    }
    // 专属客户端：绑定进度桥接。
    let config = state.fresh_config().await?;
    let client = state.progress_client(config, Arc::clone(&transfer))?;
    let mut options = UploadOptions::default();
    options.force = force;
    for item in items.iter() {
        // 每个文件传进它自己的落点目录。库上传单个文件只会「传进给定目录」，
        // 全传进 remote_dir 会让目录拖拽上传的文件平铺、子目录建出来是空的。
        let dir = target_dir_of(&remote_dir, &item.sub_path);
        client
            .personal()
            .upload_with_options(&item.temp, &dir, options)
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

/// 本地路径的上传计划字节数（纯同步磁盘 IO，只在阻塞线程里调用）：文件取自身大小，
/// 目录递归求和。口径与库的本地扫描一致——只认 `symlink_metadata` 判定的普通文件与
/// 目录，其余（符号链接等，库遇到会直接报错）不计。
fn local_upload_plan(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            // `DirEntry::metadata` 不跟随符号链接，与库的判定同源。
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

async fn run_local_upload(
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    local: PathBuf,
    remote_dir: String,
    force: bool,
) -> Result<(), ApiError> {
    // 整棵目录（或单个文件）的大小先登记（见 `Transfer::plan_bytes`）：库每开始一个
    // 文件才向进度工厂要对象，总量那时才累计的话进度条会逐个文件反复跳到 100% 再回落。
    transfer.plan_bytes(local_upload_plan(&local).min(i64::MAX as u64) as i64);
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

    /// 临时落盘路径：文件名保留原始 basename（即云端名）；不同字段即使同名也各占一个槽位。
    #[test]
    fn temp_path_keeps_cloud_name_and_never_collides() {
        let dir = Path::new("C:/tmp/req");
        let a = temp_path_for(dir, "slot-1", "甲/图.jpg");
        let b = temp_path_for(dir, "slot-2", "乙/图.jpg");
        assert_ne!(a, b, "不同子目录的同名文件不能落到同一个临时路径");
        assert_eq!(a.file_name().and_then(|n| n.to_str()), Some("图.jpg"));
        assert_eq!(b.file_name().and_then(|n| n.to_str()), Some("图.jpg"));
        assert!(a.starts_with(dir.join("slot-1")));
        // 没有 basename 的字段（如 `/`）：给一个 .bin 名字，仍在自己的槽位里。
        let odd = temp_path_for(dir, "slot-3", "/");
        assert!(odd.starts_with(dir.join("slot-3")));
        assert!(odd.file_name().unwrap().to_string_lossy().ends_with(".bin"));
    }

    /// 本地上传计划：单个文件取自身大小；目录递归求和（子目录、更深层都要算到，
    /// 空目录不影响）；不存在的路径按 0 计。
    #[test]
    fn local_upload_plan_sums_files_recursively() {
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Temp(
            std::env::temp_dir().join(format!("cirrus-upload-plan-{}", Uuid::new_v4().simple())),
        );
        std::fs::create_dir_all(dir.0.join("子/更深")).unwrap();
        std::fs::write(dir.0.join("a.txt"), [0u8; 11]).unwrap();
        std::fs::write(dir.0.join("子/b.txt"), [0u8; 7]).unwrap();
        std::fs::write(dir.0.join("子/更深/c.txt"), [0u8; 2]).unwrap();
        std::fs::create_dir_all(dir.0.join("空目录")).unwrap();

        assert_eq!(local_upload_plan(&dir.0), 20, "目录 = 所有文件之和");
        assert_eq!(
            local_upload_plan(&dir.0.join("子/b.txt")),
            7,
            "单文件取自身大小"
        );
        assert_eq!(local_upload_plan(&dir.0.join("不存在")), 0);
    }

    fn item(temp_name: &str, sub_path: &str) -> UploadItem {
        UploadItem {
            temp: PathBuf::from(temp_name),
            sub_path: sub_path.to_string(),
        }
    }

    /// 目标落点：子路径的父目录部分决定云端父目录，临时文件名就是落地名。
    #[test]
    fn upload_targets_split_by_sub_path() {
        let targets = upload_targets(
            "/目标",
            &[
                item("a.txt", "a.txt"),
                item("b.txt", "sub/b.txt"),
                item("c.txt", "sub/dir/c.txt"),
            ],
        );
        assert_eq!(
            targets,
            vec![
                ("/目标".to_string(), "a.txt".to_string()),
                ("/目标/sub".to_string(), "b.txt".to_string()),
                ("/目标/sub/dir".to_string(), "c.txt".to_string()),
            ]
        );
    }

    /// 落点目录：没有子路径的文件就在目标目录；带子路径的归到父目录；
    /// 子路径以 `/` 开头（父目录为空）时也按目标目录处理。
    #[test]
    fn target_dir_follows_sub_path() {
        assert_eq!(target_dir_of("/目标", "a.txt"), "/目标");
        assert_eq!(target_dir_of("/目标", "sub/b.txt"), "/目标/sub");
        assert_eq!(target_dir_of("/目标", "sub/dir/c.txt"), "/目标/sub/dir");
        assert_eq!(target_dir_of("/目标", "/a.txt"), "/目标");
        assert_eq!(target_dir_of("/目标", ""), "/目标");
    }

    /// 撞名判定只看落地目录的条目名：同名拒、不同名放；顶层文件夹已存在
    /// 不影响它里面新名字的文件；子路径同名照拒。
    #[test]
    fn first_conflict_checks_exact_name_in_target_dir() {
        let mut existing: HashMap<String, HashSet<String>> = HashMap::new();
        existing.insert(
            "/目标".to_string(),
            ["旧.txt".to_string(), "目录".to_string()].into(),
        );
        existing.insert("/目标/目录".to_string(), HashSet::new());
        // 普通文件同名 → 拒。
        let targets = vec![("/目标".to_string(), "旧.txt".to_string())];
        assert_eq!(
            first_conflict(&targets, &existing).as_deref(),
            Some("/目标/旧.txt")
        );
        // 不同名 → 放。
        let targets = vec![("/目标".to_string(), "新.txt".to_string())];
        assert_eq!(first_conflict(&targets, &existing), None);
        // 顶层「目录」已存在，但里面的文件是新名字 → 放。
        let targets = vec![("/目标/目录".to_string(), "新.txt".to_string())];
        assert_eq!(first_conflict(&targets, &existing), None);
        // 子路径同名 → 拒。
        existing
            .get_mut("/目标/目录")
            .expect("子目录条目")
            .insert("旧.txt".to_string());
        let targets = vec![("/目标/目录".to_string(), "旧.txt".to_string())];
        assert_eq!(
            first_conflict(&targets, &existing).as_deref(),
            Some("/目标/目录/旧.txt")
        );
        // 多个文件里有一个撞名就拒（整个请求拒绝，返回第一个撞上的）。
        let targets = vec![
            ("/目标".to_string(), "新.txt".to_string()),
            ("/目标".to_string(), "旧.txt".to_string()),
        ];
        assert!(first_conflict(&targets, &existing).is_some());
        // 表里没有的目录不误报。生产路径上走不到这里：overwrite_conflict 先把每个
        // 目标目录都查一遍（目录不存在 = 空集；拉取失败则整个请求被拒，不放行）。
        let targets = vec![("/没查过的目录".to_string(), "旧.txt".to_string())];
        assert_eq!(first_conflict(&targets, &existing), None);
    }

    /// 覆盖闸只对没有 web-delete 的账号会话生效：本机、主人、带 web-delete
    /// 的账号都不受限。
    #[tokio::test]
    async fn no_overwrite_gate_applies_to_upload_only_accounts() {
        assert!(!needs_no_overwrite_gate(&Session::local()));
        assert!(!needs_no_overwrite_gate(&Session::owner_remote()));
        let deleter = crate::guard::account_session_for_test(
            "/",
            &[
                Permission::Web,
                Permission::WebUpload,
                Permission::WebDelete,
            ],
        )
        .await;
        assert!(!needs_no_overwrite_gate(&deleter));
        let uploader =
            crate::guard::account_session_for_test("/", &[Permission::Web, Permission::WebUpload])
                .await;
        assert!(needs_no_overwrite_gate(&uploader));
    }
}
