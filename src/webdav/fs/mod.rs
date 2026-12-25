//! 云盘 → WebDAV 文件系统适配（实现 dav-server 的 `DavFileSystem` / `DavFile`）。
//!
//! WebDAV 根路径 `/` 对应文件系统的可见根目录（整个云盘，或某个子用户的
//! 根文件夹，见 [`join_root`]）。所有 cloud139 调用都经 `AppState::blocking`，
//! 写操作成功后必须 `state.invalidate_dirs(...)`，否则网页端会看到旧列表。
//!
//! - 本文件：[`CloudFs`]（目录级操作与路径解析）；
//! - [`meta`]：条目元数据、时间 / 位置换算的纯函数；
//! - [`file`]：单文件的读（按位置打开的下载流）与写（暂存 + 整文件上传）。

mod file;
mod meta;

use std::sync::Arc;

use cloud139::{ClientError, Cloud139, ConflictPolicy, remove::RemoveOptions};
use dav_server::davpath::DavPath;
use dav_server::fs::{
    DavDirEntry, DavFile, DavFileSystem, DavMetaData, FsError, FsFuture, FsStream,
    GuardedFileSystem, OpenOptions, ReadDirMeta,
};
use uuid::Uuid;

use crate::core::config::Permission;
use crate::core::error::ApiError;
use crate::core::state::AppState;
use crate::utils;

use file::{Staging, download_to_staging, upload_staged};
use meta::{ItemMeta, remote_path_of};

/// 构造挂在 WebDAV 处理器上的云盘文件系统。
///
/// `root` 是这个文件系统的可见根目录（云端路径，`/` 表示整个云盘）：
/// 子用户看到的 `/` 就是它，拼出的任何云端路径都到不了它之上。
/// `perms` 是账号的四级权限：方法集已按「读 / 写」二分（只读账号拿不到写方法），
/// 这里再按「覆盖改 / 删除」细分——改名 / 移动 / 复制要「覆盖改」，删除要「删除」。
pub fn filesystem(
    state: Arc<AppState>,
    root: &str,
    perms: &[Permission],
) -> Box<dyn GuardedFileSystem<()>> {
    Box::new(CloudFs {
        state,
        root: root.to_string(),
        levels: Levels::of(perms),
    })
}

/// 写操作细分所需的级别（读 / 写已经由方法集二分，这里只管覆盖改与删除）。
#[derive(Clone, Copy)]
pub(super) struct Levels {
    overwrite: bool,
    delete: bool,
}

impl Levels {
    fn of(perms: &[Permission]) -> Self {
        let has = |need: Permission| perms.iter().any(|p| p.implies(need));
        Self {
            overwrite: has(Permission::Overwrite),
            delete: has(Permission::Delete),
        }
    }
}

/// 把根目录前缀与 WebDAV 相对路径拼成云端路径（纯函数）。
///
/// `relative` 是 [`remote_path_of`] 的输出（dav-server 已解码并合并 `.` / `..`，
/// 以 `/` 开头、无尾部斜杠），`root` 是设置里归一化过的根目录。`root == "/"`
/// 时原样返回；否则保证结果恰好在根目录之内，不产生 `//` 也爬不出根目录。
pub(super) fn join_root(root: &str, relative: &str) -> String {
    let base = root.trim_end_matches('/');
    let rel = relative.trim_matches('/');
    if base.is_empty() {
        // 整个云盘（根目录本身就是 `/`）。
        if rel.is_empty() {
            return "/".to_string();
        }
        return format!("/{rel}");
    }
    if rel.is_empty() {
        return base.to_string();
    }
    format!("{base}/{rel}")
}

/// 云盘文件系统：无内部状态，靠 `AppState` 的共享客户端与目录列表缓存干活。
#[derive(Clone)]
pub struct CloudFs {
    pub(super) state: Arc<AppState>,
    /// 可见根目录（云端路径，`/` 表示整个云盘）。
    pub(super) root: String,
    /// 覆盖改 / 删除的层级（读 / 写已由方法集二分）。
    pub(super) levels: Levels,
}

impl CloudFs {
    /// DavPath → 云端路径：先按 dav-server 的规则归一化，再拼上根目录前缀。
    pub(super) fn remote_of(&self, path: &DavPath) -> String {
        join_root(&self.root, &remote_path_of(path))
    }

    /// 解析云端路径的条目元数据；根目录返回合成的目录元数据。
    /// 库没有单条目 stat 接口，实现走「列父目录按名查找」。
    async fn lookup_str(&self, remote: &str) -> Result<ItemMeta, FsError> {
        if remote == "/" {
            return Ok(ItemMeta::root());
        }
        let parent = utils::parent_of(remote).unwrap_or_else(|| "/".to_string());
        let name = utils::basename_of(remote);
        let (_, items) = self.state.dir_items(&parent).await.map_err(fs_err_of_api)?;
        items
            .iter()
            .find(|item| item.name == name)
            .map(ItemMeta::of)
            .ok_or(FsError::NotFound)
    }

    /// 删除（移入回收站）：文件与目录共用（dav-server 删目录时会先递归
    /// 删空子项，这里每次只面对单个条目；递归选项保底兜住残余子项）。
    async fn remove_entry(&self, path: &DavPath) -> Result<(), FsError> {
        let remote = self.remote_of(path);
        if remote == "/" {
            return Err(FsError::Forbidden);
        }
        // 删除要「删除」级（四级里最高一级）。
        if !self.levels.delete {
            return Err(FsError::Forbidden);
        }
        let parent = utils::parent_of(&remote).unwrap_or_else(|| "/".to_string());
        let own = remote.clone();
        let path_arg = remote;
        // 删除留痕：出了事能从日志查出 WebDAV 什么时候删了什么。
        tracing::info!("WebDAV 删除：{path_arg}");
        cloud_call(&self.state, move |client| {
            tokio::runtime::Handle::current().block_on(
                client
                    .personal()
                    .remove_with_options(&path_arg, RemoveOptions::recursive()),
            )
        })
        .await?;
        // 照 api/files.rs::delete：父目录与条目自身都要失效。
        self.state.invalidate_dirs(&[&parent, &own]);
        // 删除走「移入回收站」：登记墓碑压制父目录云端滞后的旧列表。
        let name = utils::basename_of(&own);
        self.state.list_cache.hide(&parent, &[&name]);
        Ok(())
    }

    /// 跨目录移动且改名：云端移动任务按条目 ID 搬进目标目录、名字保持不变，
    /// 因此先在原目录把来源改名（原目录已有同名条目时用唯一的临时名），
    /// 再移动——落地名即目标名；用过临时名就在落地后再改成正式名。
    /// 移动失败时把第一步的改名回滚（尽力而为，失败只记日志）。
    /// 失败路径同样失效两个目录：中间步骤可能已部分生效。
    async fn move_with_rename(
        &self,
        source: &str,
        from_parent: &str,
        to_parent: &str,
        final_name: &str,
    ) -> Result<(), FsError> {
        // 原目录的现有名字：决定第一步改名是否需要临时名。
        let (_, items) = self
            .state
            .dir_items(from_parent)
            .await
            .map_err(fs_err_of_api)?;
        let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
        let plan = plan_cross_dir_rename(&names, final_name);

        // 第一步：原目录内改名（正式名或临时名）。
        let src = source.to_string();
        let new_name = plan.first_name.clone();
        cloud_call(&self.state, move |client| {
            tokio::runtime::Handle::current().block_on(client.personal().rename_with_options(
                &src,
                &new_name,
                ConflictPolicy::AllowFileConflict,
            ))
        })
        .await?;

        // 第二步：移动（来源此时已叫 first_name）。失败则回滚第一步的改名。
        let moved_src = utils::join_remote(from_parent, &plan.first_name);
        let dest = to_parent.to_string();
        if let Err(e) = cloud_call(&self.state, move |client| {
            tokio::runtime::Handle::current().block_on(client.personal().mv_with_options(
                &[(&moved_src).into()],
                &dest,
                ConflictPolicy::AllowFileConflict,
            ))
        })
        .await
        {
            self.state.invalidate_dirs(&[from_parent, to_parent]);
            let original_name = utils::basename_of(source);
            if plan.first_name != original_name {
                let back = utils::join_remote(from_parent, &plan.first_name);
                tracing::warn!("WebDAV 移动失败，回滚改名：{back} → {original_name}");
                let rollback_name = original_name.clone();
                if let Err(re) = cloud_call(&self.state, move |client| {
                    tokio::runtime::Handle::current().block_on(
                        client.personal().rename_with_options(
                            &back,
                            &original_name,
                            ConflictPolicy::AllowFileConflict,
                        ),
                    )
                })
                .await
                {
                    tracing::warn!(
                        "WebDAV 移动失败的改名回滚也未成功，来源可能停留在临时名：{re:?}"
                    );
                    // 回滚失败：来源停在临时名，原名确已消失，压制滞后的旧列表。
                    self.state.list_cache.hide(from_parent, &[&rollback_name]);
                } else {
                    // 回滚成功：来源回到原名，临时名已消失。
                    self.state.list_cache.hide(from_parent, &[&plan.first_name]);
                }
            }
            return Err(e);
        }

        // 第三步：临时名 → 正式名。移动是云端异步任务，条目可能晚一两拍才落到目标目录，
        // 失败就稍等重试。移动已经成功，这里最终仍失败只记日志，不谎报整体失败。
        if plan.needs_final_rename {
            let in_target = utils::join_remote(to_parent, &plan.first_name);
            let final_owned = final_name.to_string();
            let mut last_err: Option<FsError> = None;
            for attempt in 0..3 {
                if attempt > 0 {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    self.state.invalidate_dirs(&[to_parent]);
                }
                let path = in_target.clone();
                let name = final_owned.clone();
                match cloud_call(&self.state, move |client| {
                    tokio::runtime::Handle::current().block_on(
                        client.personal().rename_with_options(
                            &path,
                            &name,
                            ConflictPolicy::AllowFileConflict,
                        ),
                    )
                })
                .await
                {
                    Ok(_) => {
                        last_err = None;
                        break;
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            if let Some(e) = last_err {
                tracing::warn!(
                    "WebDAV 移动后的改名失败，条目在 {to_parent} 下保留临时名 {}：{e:?}",
                    plan.first_name
                );
            } else {
                // 改名成功：临时名已从目标目录消失，压制滞后的旧列表。
                self.state.list_cache.hide(to_parent, &[&plan.first_name]);
            }
        }
        // 终点墓碑：原名与中间名都已离开来源目录；目标目录按落地名解除墓碑
        // （dav-server 覆盖前删过的目标，同名墓碑要撤销）。
        let original = utils::basename_of(source);
        self.state
            .list_cache
            .hide(from_parent, &[&original, &plan.first_name]);
        if plan.needs_final_rename {
            self.state.list_cache.unhide(to_parent, &[final_name]);
        } else {
            self.state.list_cache.unhide(to_parent, &[&plan.first_name]);
        }
        Ok(())
    }

    /// 名字不同的复制走本机中转：`open_file` 整文件流落暂存，再按 PUT 的
    /// 方式上传（目标已有同名文件先移入回收站）。成败都清暂存。
    async fn copy_via_staging(
        &self,
        source: &str,
        target: &str,
        to_parent: &str,
    ) -> Result<(), FsError> {
        let staging = Staging::create(&self.state.uploads_dir, &utils::basename_of(target))
            .await
            .map_err(local_io_err)?;
        if let Err(e) = download_to_staging(&self.state, source, &staging).await {
            staging.cleanup().await;
            return Err(e);
        }
        // upload_staged 消费 staging：成败都清，成功后失效目标父目录。
        upload_staged(self, staging, target, to_parent).await
    }
}

/// 执行一次云端调用：`state.client()` 取客户端（未登录 → `Forbidden`，
/// 临期自动续期），移交阻塞线程执行。
///
/// cloud139 5.0 的 future 已满足 Send（上游有测试锁定），但桥接运行模型
/// 保持不变（迁移最小化）：闭包体内联库调用 + `block_on`，闭包本身只捕获
/// owned 值。闭包返回值类型即 `T`，推断不收敛时在调用点用 turbofish 标注
/// （参考 `api/auth.rs::login`）。
async fn cloud_call<T>(
    state: &Arc<AppState>,
    op: impl FnOnce(Arc<Cloud139>) -> Result<T, ClientError> + Send + 'static,
) -> Result<T, FsError>
where
    T: Send + 'static,
{
    let client = state.client().await.map_err(fs_err_of_api)?;
    let result: Result<T, ClientError> = state
        .blocking(move || op(client))
        .await
        .map_err(fs_err_of_api)?;
    result.map_err(fs_err_of)
}

/// `ClientError` → `FsError`：先转 `ApiError` 拿 HTTP 语义，再按状态码映射。
fn fs_err_of(err: ClientError) -> FsError {
    fs_err_of_api(err.into())
}

/// `FsError` 只有枚举值不带错误信息，映射前先记下真实错误。
fn fs_err_of_api(err: ApiError) -> FsError {
    tracing::warn!(
        "WebDAV 云端操作失败：{} {}",
        err.status.as_u16(),
        err.message
    );
    match err.status.as_u16() {
        404 => FsError::NotFound,
        409 => FsError::Exists,
        401 | 403 => FsError::Forbidden,
        _ => FsError::GeneralFailure,
    }
}

/// 本地临时文件 IO 失败 → `FsError`（错误细节进日志）。
pub(super) fn local_io_err(err: std::io::Error) -> FsError {
    tracing::warn!("WebDAV 本地暂存 IO 失败：{err}");
    FsError::GeneralFailure
}

impl DavFileSystem for CloudFs {
    fn open<'a>(
        &'a self,
        path: &'a DavPath,
        options: OpenOptions,
    ) -> FsFuture<'a, Box<dyn DavFile>> {
        Box::pin(async move {
            let file = self.open_path(path, options).await?;
            Ok(Box::new(file) as Box<dyn DavFile>)
        })
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a DavPath,
        _meta: ReadDirMeta,
    ) -> FsFuture<'a, FsStream<Box<dyn DavDirEntry>>> {
        Box::pin(async move {
            let remote = self.remote_of(path);
            // 无符号链接，Data 与 DataSymlink 语义相同，元数据直接随条目给出。
            let (_, items) = self.state.dir_items(&remote).await.map_err(fs_err_of_api)?;
            let entries: Vec<meta::CloudDirEntry> =
                items.iter().map(meta::CloudDirEntry::of).collect();
            let stream = futures::stream::iter(
                entries
                    .into_iter()
                    .map(|entry| Ok(Box::new(entry) as Box<dyn DavDirEntry>)),
            );
            Ok(Box::pin(stream) as FsStream<Box<dyn DavDirEntry>>)
        })
    }

    fn metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        Box::pin(async move {
            let remote = self.remote_of(path);
            let meta = self.lookup_str(&remote).await?;
            Ok(Box::new(meta) as Box<dyn DavMetaData>)
        })
    }

    fn symlink_metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        // 无符号链接：与 metadata 相同。dav-server 对 CloudFs 同时有
        // DavFileSystem 与 GuardedFileSystem 两个 trait 的 metadata，需显式选择。
        Box::pin(DavFileSystem::metadata(self, path))
    }

    fn create_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            let remote = self.remote_of(path);
            if remote == "/" {
                return Err(FsError::Forbidden);
            }
            // MKCOL 语义：已存在报 Exists（库的 mkdir_all 对已存在视为成功，先查一次）。
            match self.lookup_str(&remote).await {
                Err(FsError::NotFound) => {}
                Err(e) => return Err(e),
                Ok(_) => return Err(FsError::Exists),
            }
            let parent = utils::parent_of(&remote).unwrap_or_else(|| "/".to_string());
            // mkdir_all 只确定最后一段：解除该名的墓碑（删除后重建同名可见）。
            let name = utils::basename_of(&remote);
            let path = remote;
            cloud_call(&self.state, move |client| {
                tokio::runtime::Handle::current().block_on(client.personal().mkdir_all(&path))
            })
            .await?;
            self.state.invalidate_dirs(&[&parent]);
            self.state.list_cache.unhide(&parent, &[&name]);
            Ok(())
        })
    }

    fn remove_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move { self.remove_entry(path).await })
    }

    fn remove_file<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move { self.remove_entry(path).await })
    }

    fn rename<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            let source = self.remote_of(from);
            let target = self.remote_of(to);
            if source == "/" || target == "/" {
                return Err(FsError::Forbidden);
            }
            // 改名 / 移动要「覆盖改」级。
            if !self.levels.overwrite {
                return Err(FsError::Forbidden);
            }
            let from_parent = utils::parent_of(&source).unwrap_or_else(|| "/".to_string());
            let to_parent = utils::parent_of(&target).unwrap_or_else(|| "/".to_string());
            // dav-server 在 Overwrite: T 时已先删目标，这里不会遇到同名目录冲突；
            // 同名文件冲突交给云端裁决（允许文件同名提交）。
            if from_parent == to_parent {
                // 同目录：库的重命名只接受单个目标名称。
                let name = utils::basename_of(&target);
                let src = source.clone();
                cloud_call(&self.state, move |client| {
                    tokio::runtime::Handle::current().block_on(
                        client.personal().rename_with_options(
                            &src,
                            &name,
                            ConflictPolicy::AllowFileConflict,
                        ),
                    )
                })
                .await?;
                self.state.invalidate_dirs(&[&from_parent]);
                // 同目录改名：旧名登记墓碑，新名解除墓碑。先 hide 后 unhide，
                // 新旧同名时以 unhide 为准。
                let old = utils::basename_of(&source);
                let new = utils::basename_of(&target);
                self.state.list_cache.hide(&from_parent, &[&old]);
                self.state.list_cache.unhide(&from_parent, &[&new]);
            } else {
                let final_name = utils::basename_of(&target);
                if final_name == utils::basename_of(&source) {
                    // 跨目录同名：一次移动即可（落地名就是目标名）。失效集合照
                    // api/files.rs::move_entries：目标目录 + 来源父目录 + 来源自身。
                    let dest = to_parent.clone();
                    let src = source.clone();
                    cloud_call(&self.state, move |client| {
                        tokio::runtime::Handle::current().block_on(
                            client.personal().mv_with_options(
                                &[(&src).into()],
                                &dest,
                                ConflictPolicy::AllowFileConflict,
                            ),
                        )
                    })
                    .await?;
                } else {
                    // 跨目录且改名：云端移动任务不改名（按条目 ID 搬进目标目录），
                    // 先改名再移动（见 move_with_rename）。
                    self.move_with_rename(&source, &from_parent, &to_parent, &final_name)
                        .await?;
                }
                self.state
                    .invalidate_dirs(&[&to_parent, &from_parent, &source]);
                // 同名移动：原名已离开来源目录，登记墓碑；目标目录解除同名墓碑
                // （dav-server 覆盖前删过的目标）。
                let name = utils::basename_of(&source);
                self.state.list_cache.hide(&from_parent, &[&name]);
                self.state.list_cache.unhide(&to_parent, &[&name]);
            }
            Ok(())
        })
    }

    fn copy<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            let source = self.remote_of(from);
            let target = self.remote_of(to);
            if source == "/" || target == "/" {
                return Err(FsError::Forbidden);
            }
            // 复制 = 覆盖改（往目标目录写新条目）级。
            if !self.levels.overwrite {
                return Err(FsError::Forbidden);
            }
            // dav-server 对目录 COPY 自己递归（create_dir + 逐个文件 copy），
            // 到达这里的 source 恒为文件；目标已存在时 dav-server 已先行删除。
            let to_parent = utils::parent_of(&target).unwrap_or_else(|| "/".to_string());
            if needs_staged_copy(&utils::basename_of(&source), &utils::basename_of(&target)) {
                // 改名复制：云端任务按条目 ID 搬进目标目录、名字不变，经本机中转。
                self.copy_via_staging(&source, &target, &to_parent).await?;
            } else {
                // 同名：云端复制任务（快、免中转流量）。
                let dest = to_parent.clone();
                let src = source.clone();
                cloud_call(&self.state, move |client| {
                    tokio::runtime::Handle::current().block_on(client.personal().cp_with_options(
                        &[(&src).into()],
                        &dest,
                        ConflictPolicy::AllowFileConflict,
                    ))
                })
                .await?;
            }
            self.state.invalidate_dirs(&[&to_parent]);
            // 目标目录按落地名解除墓碑（改名复制经中转时 upload_staged 已处理，
            // 重复解除无害）。
            let name = utils::basename_of(&target);
            self.state.list_cache.unhide(&to_parent, &[&name]);
            Ok(())
        })
    }
}

/// 复制是否需要经本机中转：云端的复制任务按条目 ID 搬进目标目录、
/// 名字保持不变，目标名不同时只能「下载再上传」。
fn needs_staged_copy(source_name: &str, target_name: &str) -> bool {
    source_name != target_name
}

/// 跨目录移动改名时的步骤规划。
#[derive(Debug, PartialEq, Eq)]
struct RenamePlan {
    /// 第一步在原目录把来源改成的名字：正式目标名，或同名冲突时的唯一临时名。
    first_name: String,
    /// 第一步用了临时名：移动落地后还要补一次改名。
    needs_final_rename: bool,
}

/// 规划跨目录改名移动：`existing` 是来源所在目录现有的全部条目名。
/// 原目录还没有叫 `final_name` 的条目就直接一步改到位；否则先改成唯一
/// 临时名，移动落地后再改回 `final_name`。
fn plan_cross_dir_rename(existing: &[&str], final_name: &str) -> RenamePlan {
    if existing.contains(&final_name) {
        RenamePlan {
            needs_final_rename: true,
            first_name: unique_name(existing, final_name),
        }
    } else {
        RenamePlan {
            needs_final_rename: false,
            first_name: final_name.to_string(),
        }
    }
}

/// 在 `existing` 之外生成一个唯一临时名：保留原名作前缀（便于辨认），
/// 追加短随机后缀，并复查不与现有条目撞名。
fn unique_name(existing: &[&str], for_name: &str) -> String {
    loop {
        let candidate = format!(
            "{for_name}.webdav-{}",
            &Uuid::new_v4().simple().to_string()[..8]
        );
        if !existing.contains(&candidate.as_str()) {
            return candidate;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_api_errors_to_fs_errors_by_status() {
        assert_eq!(fs_err_of_api(ApiError::not_found("x")), FsError::NotFound);
        assert_eq!(fs_err_of_api(ApiError::conflict("x")), FsError::Exists);
        assert_eq!(fs_err_of_api(ApiError::forbidden("x")), FsError::Forbidden);
        assert_eq!(
            fs_err_of_api(ApiError::unauthorized("x")),
            FsError::Forbidden
        );
        assert_eq!(
            fs_err_of_api(ApiError::internal("x")),
            FsError::GeneralFailure
        );
        assert_eq!(
            fs_err_of_api(ApiError::bad_request("x")),
            FsError::GeneralFailure
        );
    }

    #[test]
    fn fs_is_cloneable_and_send_sync() {
        // dav-server 的 blanket impl（DavFileSystem + Clone + Send + Sync
        // → GuardedFileSystem<()>）依赖这三个自动 trait，编译期守住。
        fn assert_ok<T: Clone + Send + Sync>() {}
        assert_ok::<CloudFs>();
    }

    // ---------- join_root：子用户根目录前缀的拼接 ----------

    #[test]
    fn join_root_maps_whole_cloud() {
        // 根目录是 `/`：相对路径原样返回，不能拼出 `//a`。
        assert_eq!(join_root("/", "/"), "/");
        assert_eq!(join_root("/", "/a/b"), "/a/b");
        assert_eq!(join_root("/", "a/b"), "/a/b");
        // 输入带首尾斜杠也归一化。
        assert_eq!(join_root("///", "/a/"), "/a");
        assert_eq!(join_root("/", ""), "/");
    }

    #[test]
    fn join_root_prefixes_sub_user_root() {
        assert_eq!(join_root("/相册", "/"), "/相册");
        assert_eq!(join_root("/相册", "/旅行/2026"), "/相册/旅行/2026");
        // root 带尾部斜杠、relative 带首尾斜杠都不产生 `//`。
        assert_eq!(join_root("/相册/", "/旅行/"), "/相册/旅行");
        assert_eq!(join_root("/相册", ""), "/相册");
    }

    #[test]
    fn join_root_never_climbs_above_root() {
        // 锁住拼接的不变量：对 realistic 的相对路径（`remote_path_of` 的输出形态），
        // 结果要么是根目录本身、要么在根目录之下。含 `..` 的输入到不了这里
        // （dav-server 已归一化，见下一条测试）。
        for root in ["/", "/相册", "/相册/旅行"] {
            let prefix = format!("{}/", root.trim_end_matches('/'));
            for relative in ["/", "/a", "/a/b", "/中文/文件.txt"] {
                let joined = join_root(root, relative);
                assert!(
                    joined == root || joined.starts_with(&prefix),
                    "root={root:?} relative={relative:?} 越出了根目录：{joined:?}"
                );
            }
        }
    }

    #[test]
    fn join_root_via_davpath_stays_inside_root() {
        // 走真实解析链：dav-server 归一化点段之后经 remote_path_of，再拼根目录。
        // 爬回根目录的 `..`（`/../..`、`/a/../..`）在 `DavPath::new` 就被拒绝
        // （ForbiddenPath → 400），到不了文件系统。注意 dav-server 的原始输入
        // 只接受可打印 ASCII，真实请求里的中文是百分号编码。
        assert!(DavPath::new("/../..").is_err());
        assert!(DavPath::new("/a/../..").is_err());
        // 解码后再判定：`/%2e%2e` 与 `..` 同罪，爬回根直接拒绝。
        assert!(DavPath::new("/%2e%2e").is_err());
        for raw in [
            "/",
            "/a/..",
            "/%E6%97%85%E8%A1%8C/../%E6%97%85%E8%A1%8C/a.txt",
        ] {
            let dav = DavPath::new(raw).expect("DavPath");
            let joined = join_root("/相册", &remote_path_of(&dav));
            assert!(
                joined == "/相册" || joined.starts_with("/相册/"),
                "raw={raw:?} 越出了根目录：{joined:?}"
            );
        }
        // 点段被合并，结果可达子目录（`/a/..` 归一化成根）。
        let dav = DavPath::new("/a/..").expect("DavPath");
        assert_eq!(remote_path_of(&dav), "/");
        assert_eq!(join_root("/相册", &remote_path_of(&dav)), "/相册");
        let dav = DavPath::new("/%E6%97%85%E8%A1%8C/a.txt").expect("DavPath");
        assert_eq!(remote_path_of(&dav), "/旅行/a.txt");
        assert_eq!(
            join_root("/相册", &remote_path_of(&dav)),
            "/相册/旅行/a.txt"
        );
    }

    #[test]
    fn copy_needs_staging_only_when_names_differ() {
        assert!(!needs_staged_copy("hello.txt", "hello.txt"));
        assert!(needs_staged_copy("hello.txt", "copy.txt"));
        // 大小写不同也算不同名（云端名区分大小写）。
        assert!(needs_staged_copy("a", "A"));
    }

    #[test]
    fn rename_plan_goes_direct_when_name_is_free() {
        let plan = plan_cross_dir_rename(&["x.txt", "z"], "y.txt");
        assert_eq!(plan.first_name, "y.txt");
        assert!(!plan.needs_final_rename);
    }

    #[test]
    fn rename_plan_uses_temp_name_when_taken() {
        let existing = ["y.txt", "z"];
        let plan = plan_cross_dir_rename(&existing, "y.txt");
        assert_ne!(plan.first_name, "y.txt");
        assert!(plan.first_name.starts_with("y.txt.webdav-"));
        assert!(!existing.contains(&plan.first_name.as_str()));
        assert!(plan.needs_final_rename);
    }

    #[test]
    fn temp_names_are_unique_and_prefixed() {
        let first = unique_name(&["a.txt.webdav-00000000"], "a.txt");
        let second = unique_name(&[first.as_str()], "a.txt");
        assert!(first.starts_with("a.txt.webdav-"));
        assert!(second.starts_with("a.txt.webdav-"));
        assert_ne!(first, second);
    }

    #[test]
    fn rename_plan_paths_cover_rollback() {
        // 回滚只在「第一步改过名」时发生：直接方案 first_name == final_name，
        // 临时名方案 first_name != final_name —— move 失败时按此判断是否回滚。
        let direct = plan_cross_dir_rename(&[], "b.txt");
        assert_eq!(direct.first_name, "b.txt");
        let staged = plan_cross_dir_rename(&["b.txt"], "b.txt");
        assert_ne!(staged.first_name, "b.txt");
    }
}
