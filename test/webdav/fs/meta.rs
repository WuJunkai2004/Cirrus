use super::*;
use crate::test_support::parse_cloud_time_for_test as parse_wall;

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
    let mut item = Entry::new("t", "a.txt", EntryKind::File);
    item.size = Some(5);
    item.modified = parse_wall("2026-12-14 23:15:22");
    item.content_hash = Some("abc123".into());
    let meta = ItemMeta::of(&item);
    assert_eq!(meta.len(), 5);
    assert!(!meta.is_dir());
    assert_eq!(meta.etag().as_deref(), Some("abc123"));
}

#[test]
fn item_meta_falls_back_to_default_etag_format() {
    let mut item = Entry::new("t", "d", EntryKind::Folder);
    item.size = Some(0);
    item.modified = parse_wall("2026-12-14 23:15:22");
    let meta = ItemMeta::of(&item);
    assert!(meta.is_dir());
    let etag = meta.etag().unwrap();
    assert_ne!(etag, "");
    // 目录与空文件只有时间部分；有尺寸的文件是 "<len>-<t>"。
    // （点号赋值对 non_exhaustive 结构体仍可用。）
    let mut file = item.clone();
    file.kind = EntryKind::File;
    file.size = Some(1024);
    file.content_hash = None;
    let etag = ItemMeta::of(&file).etag().unwrap();
    assert!(etag.starts_with("400-"), "etag = {etag}");
}

#[test]
fn item_meta_defaults_missing_size_and_time() {
    // 云端缺 size / 时间时按 0 / Unix 纪元兜底（5.0 的 Option 字段）。
    let item = Entry::new("t", "x", EntryKind::File);
    let meta = ItemMeta::of(&item);
    assert_eq!(meta.len(), 0);
    assert_eq!(meta.modified().unwrap(), SystemTime::UNIX_EPOCH);
    let mut sized = Entry::new("t", "x", EntryKind::File);
    sized.size = Some(7);
    assert_eq!(ItemMeta::of(&sized).len(), 7);
}
