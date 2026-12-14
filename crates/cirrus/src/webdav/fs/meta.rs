//! WebDAV 元数据：云端条目 → [`DavMetaData`]，以及时间 / 位置 / 路径换算的纯函数。

use std::io::SeekFrom;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone};
use cloud139::{EntryKind, FileItem};
use dav_server::davpath::DavPath;
use dav_server::fs::{DavDirEntry, DavMetaData, FsFuture};

/// 139 云端时间由库的 `parse_personal_time` 统一格式化为东八区墙钟
/// （RFC3339 只截断到秒、不换算时区），因此固定按 +08:00 解释。
const CST_OFFSET_SECONDS: i32 = 8 * 3600;

/// 解析云端时间字符串为 `SystemTime`；无法识别返回 `None`（调用方退回 Unix 纪元）。
fn parse_cloud_time(s: &str) -> Option<SystemTime> {
    let cst = FixedOffset::east_opt(CST_OFFSET_SECONDS)?;
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        let local: DateTime<FixedOffset> = cst.from_local_datetime(&dt).single()?;
        return Some(local.into());
    }
    // 正常不会到这里（库已把带时区的输入格式化成墙钟字符串）；兜底按自带时区解析。
    let dt = DateTime::parse_from_rfc3339(s).ok()?;
    Some(dt.into())
}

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

    pub(super) fn of(item: &FileItem) -> Self {
        Self {
            name: item.name.clone(),
            is_dir: matches!(item.kind, EntryKind::Folder),
            size: item.size.max(0) as u64,
            modified: parse_cloud_time(&item.modified).unwrap_or(UNIX_EPOCH),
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
        self.modified
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| {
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
    pub(super) fn of(item: &FileItem) -> Self {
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
mod tests {
    use super::*;
    use chrono::Utc;

    fn cst_time(s: &str) -> Option<SystemTime> {
        parse_cloud_time(s)
    }

    #[test]
    fn parse_cloud_time_treats_wall_clock_as_cst() {
        // 2026-12-14 23:15:22 东八区 == 15:15:22 UTC。
        let expected: SystemTime = Utc
            .with_ymd_and_hms(2026, 12, 14, 15, 15, 22)
            .unwrap()
            .into();
        assert_eq!(cst_time("2026-12-14 23:15:22"), Some(expected));
    }

    #[test]
    fn parse_cloud_time_rfc3339_falls_back_to_own_zone() {
        let cst = cst_time("2026-12-14 23:15:22").unwrap();
        let rfc = cst_time("2026-12-14T23:15:22+08:00").unwrap();
        assert_eq!(cst, rfc);
        // 非东八区的 RFC3339 按自带偏移换算。
        let utc = cst_time("2026-12-14 15:15:22+00:00").unwrap();
        assert_eq!(cst, utc);
    }

    #[test]
    fn parse_cloud_time_rejects_garbage() {
        assert_eq!(cst_time(""), None);
        assert_eq!(cst_time("not a time"), None);
        assert_eq!(cst_time("2026-12-14"), None);
    }

    #[test]
    fn resolve_seek_clamps_into_file() {
        let start = SeekFrom::Start(3);
        assert_eq!(resolve_seek(0, 10, start), 3);
        assert_eq!(resolve_seek(0, 10, SeekFrom::Start(99)), 10);
        assert_eq!(resolve_seek(5, 10, SeekFrom::End(-2)), 8);
        assert_eq!(resolve_seek(5, 10, SeekFrom::End(-99)), 0);
        assert_eq!(resolve_seek(5, 10, SeekFrom::Current(4)), 9);
        assert_eq!(resolve_seek(5, 10, SeekFrom::Current(-1)), 4);
        assert_eq!(resolve_seek(5, 0, SeekFrom::Start(1)), 0);
    }

    #[test]
    fn remote_path_of_strips_trailing_slash() {
        let p = DavPath::new("/foo/bar").unwrap();
        assert_eq!(remote_path_of(&p), "/foo/bar");
        let p = DavPath::new("/foo/bar/").unwrap();
        assert_eq!(remote_path_of(&p), "/foo/bar");
        let p = DavPath::new("/").unwrap();
        assert_eq!(remote_path_of(&p), "/");
        // URL 编码与点段由 DavPath 归一化。
        let p = DavPath::new("/a%20b/c/./d").unwrap();
        assert_eq!(remote_path_of(&p), "/a b/c/d");
    }

    #[test]
    fn item_meta_uses_content_hash_as_etag() {
        let item = FileItem {
            name: "a.txt".into(),
            kind: EntryKind::File,
            size: 5,
            modified: "2026-12-14 23:15:22".into(),
            content_hash: Some("abc123".into()),
            content_hash_algorithm: Some("SHA256".into()),
            thumbnail_url: None,
        };
        let meta = ItemMeta::of(&item);
        assert_eq!(meta.len(), 5);
        assert!(!meta.is_dir());
        assert_eq!(meta.etag().as_deref(), Some("abc123"));
    }

    #[test]
    fn item_meta_falls_back_to_default_etag_format() {
        let item = FileItem {
            name: "d".into(),
            kind: EntryKind::Folder,
            size: 0,
            modified: "2026-12-14 23:15:22".into(),
            content_hash: None,
            content_hash_algorithm: None,
            thumbnail_url: None,
        };
        let meta = ItemMeta::of(&item);
        assert!(meta.is_dir());
        let etag = meta.etag().unwrap();
        assert_ne!(etag, "");
        // 目录与空文件只有时间部分；有尺寸的文件是 "<len>-<t>"。
        let mut file = item.clone();
        file.kind = EntryKind::File;
        file.size = 1024;
        file.content_hash = None;
        let etag = ItemMeta::of(&file).etag().unwrap();
        assert!(etag.starts_with("400-"), "etag = {etag}");
    }

    #[test]
    fn item_meta_clamps_negative_size() {
        let mut item = FileItem {
            name: "x".into(),
            kind: EntryKind::File,
            size: -5,
            modified: String::new(),
            content_hash: None,
            content_hash_algorithm: None,
            thumbnail_url: None,
        };
        assert_eq!(ItemMeta::of(&item).len(), 0);
        item.size = 7;
        assert_eq!(ItemMeta::of(&item).len(), 7);
    }
}
