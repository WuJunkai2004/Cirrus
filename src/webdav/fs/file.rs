//! [`DavFile`] 实现：GET 走按位置打开的云端下载流；PUT 先落临时盘、
//! `flush()` 时整文件上传（云端不支持增量写，dav-server 的写会话以
//! 一次 `flush()` 收尾）。同文件另含跨目录 COPY 的中转工具
//! （[`Staging`] / [`upload_staged`] / [`download_to_staging`]）：
//! 云端的复制任务不能改名，名字不同的 COPY 经本机暂存走「下载 → 上传」。

use std::fmt;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use bytes::{Buf, Bytes};
use cloud139::{
    ClientError,
    download::{OpenFileOptions, OpenedFile},
    remove::RemoveOptions,
    upload::UploadOptions,
};
use dav_server::davpath::DavPath;
use dav_server::fs::{DavFile, DavMetaData, FsError, FsFuture, OpenOptions};
use futures::{Stream, StreamExt};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::core::state::AppState;
use crate::utils;

use super::meta::{ItemMeta, resolve_seek};
use super::{CloudFs, cloud_call, fs_err_of, local_io_err};

/// 云端忽略 Range 返回整文件时可接受的最大读取偏移：超过直接报错，不白拉流量。
const SKIP_LIMIT: u64 = 16 * 1024 * 1024;

/// 已打开的云端文件：读模式（GET）或写模式（PUT）二选一。
pub(super) struct CloudFile {
    fs: CloudFs,
    /// 云端完整路径（无尾部斜杠）。
    remote: String,
    /// 云端父目录。
    parent: String,
    /// 列表缓存里的条目元数据（写模式下大小随写入更新）。
    meta: ItemMeta,
    /// 写模式暂存；`None` 为读模式。`flush()` 后取走（写会话终态）。
    write: Option<WriteState>,
    /// 写模式下已落盘的字节数。
    written: u64,
    /// 读状态。互斥只为本类型的 `Send + Sync` 约束（下载流不是 `Sync`）。
    read: tokio::sync::Mutex<ReadState>,
}

/// PUT 的暂存区：本请求独占一个 uuid 子目录，文件名即云端目标名（经清理）。
struct WriteState {
    staging: Staging,
    file: tokio::fs::File,
}

/// 暂存目录与其中的文件路径（PUT 与跨目录 COPY 中转共用）。
pub(super) struct Staging {
    pub(super) dir: PathBuf,
    pub(super) temp: PathBuf,
}

impl Staging {
    /// 建一个本请求独占的暂存目录；暂存文件名用目标名（经清理）——
    /// cloud139 以本地文件名作为云端文件名。
    pub(super) async fn create(uploads_dir: &Path, target_name: &str) -> std::io::Result<Self> {
        let dir = uploads_dir.join(Uuid::new_v4().to_string());
        tokio::fs::create_dir_all(&dir).await?;
        let base = utils::sanitize_filename(target_name);
        let temp = dir.join(if base.is_empty() {
            format!("{}.bin", Uuid::new_v4())
        } else {
            base
        });
        Ok(Self { dir, temp })
    }

    /// 清掉暂存目录（重复调用无害：目录已不存在时错误被忽略）。
    pub(super) async fn cleanup(&self) {
        if let Err(e) = tokio::fs::remove_dir_all(&self.dir).await {
            tracing::warn!("清理 WebDAV 暂存目录失败 {}：{e}", self.dir.display());
        }
    }
}

type DownloadStream = Pin<Box<dyn Stream<Item = Result<Bytes, ClientError>> + Send>>;

struct ReadState {
    pos: u64,
    stream: Option<DownloadStream>,
    /// 当前块的剩余部分。
    buf: Bytes,
}

impl fmt::Debug for CloudFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudFile")
            .field("remote", &self.remote)
            .field("writing", &self.write.is_some())
            .field("written", &self.written)
            .finish_non_exhaustive()
    }
}

impl CloudFs {
    /// 打开文件。写选项齐备时进入暂存写模式，否则进入只读模式。
    pub(super) async fn open_path(
        &self,
        path: &DavPath,
        options: OpenOptions,
    ) -> Result<CloudFile, FsError> {
        let remote = self.remote_of(path);
        let parent = utils::parent_of(&remote).unwrap_or_else(|| "/".to_string());
        let existing = match self.lookup_str(&remote).await {
            Ok(meta) => Some(meta),
            Err(FsError::NotFound) => None,
            Err(e) => return Err(e),
        };
        if options.write {
            self.open_write(&remote, &parent, existing, &options).await
        } else {
            self.open_read(&remote, &parent, existing)
        }
    }

    /// 只读打开：条目必须存在且不是目录。
    fn open_read(
        &self,
        remote: &str,
        parent: &str,
        existing: Option<ItemMeta>,
    ) -> Result<CloudFile, FsError> {
        let meta = existing.ok_or(FsError::NotFound)?;
        if meta.is_dir() {
            return Err(FsError::Forbidden);
        }
        Ok(CloudFile {
            fs: self.clone(),
            remote: remote.to_string(),
            parent: parent.to_string(),
            meta,
            write: None,
            written: 0,
            read: tokio::sync::Mutex::new(ReadState {
                pos: 0,
                stream: None,
                buf: Bytes::new(),
            }),
        })
    }

    /// 写模式（PUT）：整文件重传，只接受覆盖写；暂存目录每个请求独占。
    async fn open_write(
        &self,
        remote: &str,
        parent: &str,
        existing: Option<ItemMeta>,
        options: &OpenOptions,
    ) -> Result<CloudFile, FsError> {
        if !options.truncate {
            // 追加 / 区间写（SabreDAV PATCH、Content-Range）不支持。
            return Err(FsError::NotImplemented);
        }
        if let Some(meta) = &existing {
            if meta.is_dir() {
                return Err(FsError::Forbidden);
            }
            // If-None-Match: *（create_new）要求目标尚不存在。
            if options.create_new {
                return Err(FsError::Exists);
            }
        } else if !options.create && !options.create_new {
            // If-Match: * 要求目标已存在。
            return Err(FsError::NotFound);
        }
        // PUT 不经过 dav-server 的 has_parent 检查，这里自己确保父目录在云端。
        if parent != "/" {
            let parent_meta = self.lookup_str(parent).await?;
            if !parent_meta.is_dir() {
                return Err(FsError::NotFound);
            }
        }
        // cloud139 以本地文件名作为云端文件名，暂存文件名用目标名（经清理）。
        let staging = Staging::create(&self.state.uploads_dir, &utils::basename_of(remote))
            .await
            .map_err(local_io_err)?;
        let file = tokio::fs::File::create(&staging.temp)
            .await
            .map_err(local_io_err)?;
        Ok(CloudFile {
            fs: self.clone(),
            remote: remote.to_string(),
            parent: parent.to_string(),
            meta: existing.unwrap_or_else(|| ItemMeta::staging(&utils::basename_of(remote))),
            write: Some(WriteState { staging, file }),
            written: 0,
            read: tokio::sync::Mutex::new(ReadState {
                pos: 0,
                stream: None,
                buf: Bytes::new(),
            }),
        })
    }
}

impl CloudFile {
    /// 保证读缓冲有数据：需要时按当前位置打开下载流并拉取下一块。
    ///
    /// 出错一律返回 `Err`——dav-server 把空缓冲当「文件被截断」用零字节
    /// 填补发给客户端，绝不能用空 `Bytes` 表示错误。
    async fn fill(
        st: &mut ReadState,
        fs: &CloudFs,
        remote: &str,
        size: u64,
    ) -> Result<(), FsError> {
        while st.buf.is_empty() {
            if st.stream.is_none() {
                let pos = st.pos;
                let end = size - 1; // 调用方保证 pos < size
                let path = remote.to_string();
                // 显式标注：1.92 对该闭包的推断不再收敛（1.88 可省略）。
                let opened: OpenedFile = cloud_call(&fs.state, move |client| {
                    tokio::runtime::Handle::current().block_on(
                        client
                            .personal()
                            .open_file_with_options(&path, OpenFileOptions::range(pos..=end)),
                    )
                })
                .await?;
                // 云端忽略 Range 返回了整文件（content_range 为 None）：偏移不大就
                // 顺序丢弃，否则放弃。先取判断再 pin，避免和 move 冲突。
                let whole_file = opened.content_range().is_none();
                let mut body: DownloadStream = Box::pin(opened);
                if whole_file && pos > 0 {
                    if pos > SKIP_LIMIT {
                        tracing::warn!("云端忽略 Range，放弃 {remote} 偏移 {pos} 处的读取");
                        return Err(FsError::GeneralFailure);
                    }
                    let (rest, head) = skip_prefix(body, pos, remote).await?;
                    body = rest;
                    if let Some(bytes) = head {
                        st.buf = bytes;
                        st.stream = Some(body);
                        break;
                    }
                }
                st.stream = Some(body);
            }
            let stream = st.stream.as_mut().expect("上一分支已就绪");
            match stream.next().await {
                Some(Ok(chunk)) if !chunk.is_empty() => st.buf = chunk,
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(fs_err_of(e)),
                None => {
                    tracing::warn!("WebDAV 下载流提前结束：{remote} 位置 {} / {size}", st.pos);
                    return Err(FsError::GeneralFailure);
                }
            }
        }
        Ok(())
    }

    /// flush 的写模式主体：落盘句柄后交给通用的暂存上传。
    async fn staged_upload(&self, ws: WriteState) -> Result<(), FsError> {
        let mut ws = ws;
        ws.file.flush().await.map_err(local_io_err)?;
        drop(ws.file);
        upload_staged(&self.fs, ws.staging, &self.remote, &self.parent).await
    }
}

/// 把暂存文件上传到云端 `remote`（父目录 `parent`）：云端已有同名文件先移入
/// 回收站（upload 默认拒绝同名），目标被目录占用直接报错；成败都清暂存目录
/// 并失效目标父目录（失败可能发生在旧文件已进回收站之后，缓存必须作废）。
pub(super) async fn upload_staged(
    fs: &CloudFs,
    staging: Staging,
    remote: &str,
    parent: &str,
) -> Result<(), FsError> {
    let result = upload_staged_inner(fs, &staging, remote, parent).await;
    let affected = parent.to_string();
    if result.is_ok() {
        // 上传成功：目标名已真实存在，解除墓碑（覆盖前删过的同名旧文件）。
        let name = utils::basename_of(remote);
        fs.state.list_cache.unhide(&affected, &[&name]);
    }
    fs.state.invalidate_dirs(&[&affected]);
    staging.cleanup().await;
    result
}

async fn upload_staged_inner(
    fs: &CloudFs,
    staging: &Staging,
    remote: &str,
    parent: &str,
) -> Result<(), FsError> {
    match fs.lookup_str(remote).await {
        Ok(meta) if meta.is_dir() => {
            tracing::warn!("WebDAV 上传目标被目录占用：{remote}");
            return Err(FsError::Forbidden);
        }
        Ok(_) => {
            let path = remote.to_string();
            cloud_call(&fs.state, move |client| {
                tokio::runtime::Handle::current().block_on(
                    client
                        .personal()
                        .remove_with_options(&path, RemoveOptions::recursive()),
                )
            })
            .await?;
        }
        Err(FsError::NotFound) => {}
        Err(e) => return Err(e),
    }
    let temp = staging.temp.clone();
    let target = parent.to_string();
    cloud_call(&fs.state, move |client| {
        tokio::runtime::Handle::current().block_on(client.personal().upload_with_options(
            &temp,
            &target,
            UploadOptions::default(),
        ))
    })
    .await?;
    Ok(())
}

/// 把云端文件的整文件下载流写到暂存文件（名字已按目标名清理）。
/// 库能给出响应长度时校验落盘字节数与之相符：宁可失败，不上传残缺文件；
/// 长度未知时由库的流内置校验兜底（不足 / 超过预期长度会中途报错）。
pub(super) async fn download_to_staging(
    state: &Arc<AppState>,
    remote: &str,
    staging: &Staging,
) -> Result<(), FsError> {
    let path = remote.to_string();
    let opened: OpenedFile = cloud_call(state, move |client| {
        tokio::runtime::Handle::current().block_on(client.personal().open_file(&path))
    })
    .await?;
    let expected = opened.content_length();
    let mut file = tokio::fs::File::create(&staging.temp)
        .await
        .map_err(local_io_err)?;
    let mut body: DownloadStream = Box::pin(opened);
    let mut written = 0u64;
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(fs_err_of)?;
        file.write_all(&chunk).await.map_err(local_io_err)?;
        written += chunk.len() as u64;
    }
    file.flush().await.map_err(local_io_err)?;
    drop(file);
    if let Some(expected) = expected
        && written != expected
    {
        tracing::warn!("WebDAV 中转下载不完整：{remote} 预期 {expected} 字节，实得 {written}");
        return Err(FsError::GeneralFailure);
    }
    Ok(())
}

/// 顺序丢弃流的前 `skip` 字节；流中途给出剩余片段时一并交回（避免再拉一块）。
async fn skip_prefix(
    mut body: DownloadStream,
    skip: u64,
    remote: &str,
) -> Result<(DownloadStream, Option<Bytes>), FsError> {
    let mut skipped = 0u64;
    while skipped < skip {
        let Some(chunk) = body.next().await else {
            tracing::warn!("云端返回整文件，不足 {remote} 偏移 {skip} 处的丢弃量");
            return Err(FsError::GeneralFailure);
        };
        let chunk = chunk.map_err(fs_err_of)?;
        let take = (skip - skipped).min(chunk.len() as u64) as usize;
        skipped += take as u64;
        let rest = chunk.slice(take..);
        if !rest.is_empty() {
            return Ok((body, Some(rest)));
        }
    }
    Ok((body, None))
}

impl DavFile for CloudFile {
    fn metadata(&'_ mut self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        Box::pin(async move {
            let mut meta = self.meta.clone();
            if self.write.is_some() {
                meta.size = self.written;
            }
            Ok(Box::new(meta) as Box<dyn DavMetaData>)
        })
    }

    fn write_bytes(&'_ mut self, buf: Bytes) -> FsFuture<'_, ()> {
        Box::pin(async move {
            let n = buf.len() as u64;
            let ws = self.write.as_mut().ok_or(FsError::Forbidden)?;
            ws.file.write_all(&buf).await.map_err(local_io_err)?;
            self.written += n;
            Ok(())
        })
    }

    fn write_buf(&'_ mut self, mut buf: Box<dyn Buf + Send>) -> FsFuture<'_, ()> {
        Box::pin(async move {
            let mut total = 0usize;
            let ws = self.write.as_mut().ok_or(FsError::Forbidden)?;
            while buf.remaining() > 0 {
                let chunk = buf.chunk();
                ws.file.write_all(chunk).await.map_err(local_io_err)?;
                total += chunk.len();
                buf.advance(chunk.len());
            }
            self.written += total as u64;
            Ok(())
        })
    }

    fn read_bytes(&'_ mut self, count: usize) -> FsFuture<'_, Bytes> {
        Box::pin(async move {
            if self.write.is_some() {
                // 写模式（PUT 暂存）没有可读内容，读是调用方的语义错误。
                return Err(FsError::Forbidden);
            }
            let mut st = self.read.lock().await;
            let size = self.meta.size;
            if st.pos >= size {
                // 正常 EOF。dav-server 的 GET 循环此时 count 已耗尽，不会走到。
                return Ok(Bytes::new());
            }
            CloudFile::fill(&mut st, &self.fs, &self.remote, size).await?;
            let take = count.min(st.buf.len());
            let out = st.buf.slice(..take);
            st.buf = st.buf.slice(take..);
            st.pos += out.len() as u64;
            Ok(out)
        })
    }

    fn seek(&'_ mut self, pos: SeekFrom) -> FsFuture<'_, u64> {
        Box::pin(async move {
            let mut st = self.read.lock().await;
            let next = resolve_seek(st.pos, self.meta.size, pos);
            if next != st.pos {
                // 位置变化后旧流作废，下次 read 按新位置重新打开。
                st.pos = next;
                st.stream = None;
                st.buf = Bytes::new();
            }
            Ok(next)
        })
    }

    fn flush(&'_ mut self) -> FsFuture<'_, ()> {
        Box::pin(async move {
            let Some(ws) = self.write.take() else {
                return Ok(()); // 读模式没有待落数据。
            };
            self.staged_upload(ws).await
        })
    }
}

impl Drop for CloudFile {
    /// PUT 中途断开时 dav-server 不会调 `flush()`，暂存目录得在这里清。
    /// `flush()` 是唯一的提交点：它先取走 `write`，所以正常提交后这里什么都不做。
    fn drop(&mut self) {
        let Some(ws) = self.write.take() else {
            return;
        };
        // Windows 上文件句柄不关就删不掉所在目录，先显式释放。
        drop(ws.file);
        if let Err(e) = std::fs::remove_dir_all(&ws.staging.dir) {
            tracing::warn!(
                "清理 WebDAV 上传暂存目录失败 {}：{e}",
                ws.staging.dir.display()
            );
        }
    }
}
