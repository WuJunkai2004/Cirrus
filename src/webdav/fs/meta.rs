//! WebDAV 元数据：云端条目 → [`DavMetaData`]，以及时间 / 位置 / 路径换算的纯函数。

use std::io::SeekFrom;
use std::time::{SystemTime, UNIX_EPOCH};

use cloud139::{Entry, EntryKind};
use dav_server::davpath::DavPath;
use dav_server::fs::{DavDirEntry, DavMetaData, FsFuture};

/// 计算 seek 后的绝对位置：夹在 `[0, size]` 内（与 `std::fs::File` 一致，
/// 越界不报错，后续 read 自然遇到 EOF）。
pub(super) fn resolve_seek(cur: u64, size: u64, pos: SeekFrom) -> u64 {
    match pos {
        SeekFrom::Start(n) => n.min(size),
        SeekFrom::End(n) => (size as i64 + n).clamp(0, size as i64) as u64,
        SeekFrom::Current(n) => (cur as i64 + n).clamp(0, size as i64) as u64,
    }
}

/// WebDAV 路径 → 云端路径：`DavPath` 已解码、已合并斜杠；去尾部斜杠，根目录为 `/`。
pub(super) fn remote_path_of(path: &DavPath) -> String {
    let raw = String::from_utf8_lossy(path.as_bytes());
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 云端条目（或合成的根目录）的元数据快照。
#[derive(Debug, Clone)]
pub(super) struct ItemMeta {
    pub(super) name: String,
    pub(super) is_dir: bool,
    pub(super) size: u64,
    modified: SystemTime,
    hash: Option<String>,
}

impl ItemMeta {
    /// 根目录：云盘没有根目录条目，合成一个（时间退回 Unix 纪元）。
    pub(super) fn root() -> Self {
        Self {
            name: String::new(),
            is_dir: true,
            size: 0,
            modified: UNIX_EPOCH,
            hash: None,
        }
    }

    /// PUT 途中的暂存文件占位元数据（尚未上传，大小随写入更新）。
    pub(super) fn staging(name: &str) -> Self {
        Self {
            name: name.to_string(),
            is_dir: false,
            size: 0,
            modified: UNIX_EPOCH,
            hash: None,
        }
    }

    pub(super) fn of(item: &Entry) -> Self {
        Self {
            name: item.name.clone(),
            is_dir: matches!(item.kind, EntryKind::Folder),
            size: item.size.unwrap_or(0),
            // 5.0 库已把无时区墙钟按东八区解析成 UTC 时刻（vendored 补丁），
            // 直接换 SystemTime 即可；缺省退回 Unix 纪元。
            modified: item.modified.map(SystemTime::from).unwrap_or(UNIX_EPOCH),
            hash: item.content_hash.clone().filter(|h| !h.is_empty()),
        }
    }
}

impl DavMetaData for ItemMeta {
    fn len(&self) -> u64 {
        self.size
    }

    fn modified(&self) -> dav_server::fs::FsResult<SystemTime> {
        Ok(self.modified)
    }

    fn is_dir(&self) -> bool {
        self.is_dir
    }

    fn is_symlink(&self) -> bool {
        false
    }

    /// 有 `content_hash` 就直接用；否则回退 dav-server 的默认 etag
    /// （`<长度十六进制>-<微秒十六进制>`，目录只有时间部分）。
    fn etag(&self) -> Option<String> {
        if !self.is_dir
            && let Some(hash) = &self.hash
        {
            return Some(hash.clone());
        }
        self.modified.duration_since(UNIX_EPOCH).ok().map(|d| {
            let t = d.as_secs() * 1_000_000 + d.subsec_nanos() as u64 / 1_000;
            if !self.is_dir && self.size > 0 {
                format!("{:x}-{:x}", self.size, t)
            } else {
                format!("{t:x}")
            }
        })
    }
}

/// read_dir 流的单个条目：元数据在目录列表缓存里已齐备，随取随用。
pub(super) struct CloudDirEntry {
    meta: ItemMeta,
}

impl CloudDirEntry {
    pub(super) fn of(item: &Entry) -> Self {
        Self {
            meta: ItemMeta::of(item),
        }
    }
}

impl DavDirEntry for CloudDirEntry {
    fn name(&self) -> Vec<u8> {
        self.meta.name.as_bytes().to_vec()
    }

    fn metadata(&'_ self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        Box::pin(std::future::ready(Ok(
            Box::new(self.meta.clone()) as Box<dyn DavMetaData>
        )))
    }
}

#[cfg(test)]
#[path = "../../../test/webdav/fs/meta.rs"]
mod tests;
