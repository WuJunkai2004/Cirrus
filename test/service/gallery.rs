use std::collections::HashMap;

use serde_json::json;

use super::*;

/// 测试用最小条目：`CloudItem` 是 non_exhaustive，走库的 `Entry::new` 构造。
fn item(name: &str, kind: EntryKind, modified: &str) -> CloudItem {
    let mut item = CloudItem::new("t", name, kind);
    item.size = Some(123);
    item.modified = crate::test_support::parse_cloud_time_for_test(modified);
    item
}

/// 测试用汇总条目：排序只看路径与修改时间。
fn entry(path: &str, modified: &str) -> GalleryItem {
    GalleryItem {
        path: path.to_string(),
        parent: "/".to_string(),
        name: "x.jpg".to_string(),
        size: 1,
        modified: modified.to_string(),
        media: Media::Image,
    }
}

/// 扩展名分类：图片 / 视频 / 其他。
#[test]
fn classifies_media_extensions() {
    for name in [
        "a.jpg", "b.jpeg", "c.PNG", "d.gif", "e.webp", "f.heic", "g.bmp", "h.avif",
    ] {
        assert_eq!(media_of(name), Some(Media::Image), "{name} 应为图片");
    }
    for name in [
        "a.mp4", "b.MOV", "c.mkv", "d.webm", "e.avi", "f.m4v", "g.3gp",
    ] {
        assert_eq!(media_of(name), Some(Media::Video), "{name} 应为视频");
    }
    for name in ["说明.txt", "无扩展名", "假图.jpg.txt", ".hidden", ""] {
        assert_eq!(media_of(name), None, "{name} 不应识别为媒体");
    }
}

/// 响应的键名与枚举字符串锁死（旧 `json!` 形态，各字段样本值互不相同）。
#[test]
fn gallery_result_shape_is_locked() {
    let image = GalleryItem {
        path: "/相册/a.jpg".to_string(),
        parent: "/相册".to_string(),
        name: "a.jpg".to_string(),
        size: 123,
        modified: "2024-05-01 10:00:00".to_string(),
        media: Media::Image,
    };
    let video = GalleryItem {
        path: "/随手拍/b.mp4".to_string(),
        parent: "/随手拍".to_string(),
        name: "b.mp4".to_string(),
        size: 4567,
        modified: "2024-05-02 10:00:00".to_string(),
        media: Media::Video,
    };
    let result = GalleryResult {
        items: vec![image, video],
        dirs: 3,
        truncated: false,
    };
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({
            "items": [
                {
                    "path": "/相册/a.jpg",
                    "parent": "/相册",
                    "name": "a.jpg",
                    "size": 123,
                    "modified": "2024-05-01 10:00:00",
                    "media": "image",
                },
                {
                    "path": "/随手拍/b.mp4",
                    "parent": "/随手拍",
                    "name": "b.mp4",
                    "size": 4567,
                    "modified": "2024-05-02 10:00:00",
                    "media": "video",
                },
            ],
            "dirs": 3,
            "truncated": false,
        })
    );
}

/// 只收文件类媒体条目；目录名带媒体扩展名也不收；路径无双斜杠。
#[test]
fn collects_only_media_files() {
    let items = vec![
        item("IMG_1.jpg", EntryKind::File, "2024-01-02 03:04:05"),
        item("随手拍", EntryKind::Folder, ""),
        item("笔记.txt", EntryKind::File, ""),
        item("伪装.jpg", EntryKind::Folder, ""),
    ];
    let got = collect_media("/", &items);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].path, "/IMG_1.jpg");
    assert_eq!(got[0].parent, "/");
    assert_eq!(got[0].name, "IMG_1.jpg");
    assert_eq!(got[0].media, Media::Image);

    let got = collect_media("/手机图片", &items);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].path, "/手机图片/IMG_1.jpg");
    assert_eq!(got[0].parent, "/手机图片");
}

/// 按修改时间倒序；同一时刻按路径升序。
#[test]
fn sorts_newest_first_with_path_tiebreak() {
    let mut items = vec![
        entry("/b.jpg", "2024-06-01 08:00:00"),
        entry("/z.jpg", "2024-06-02 08:00:00"),
        entry("/a.jpg", "2024-06-01 08:00:00"),
        entry("/m.jpg", "2023-12-31 23:59:59"),
    ];
    sort_by_newest(&mut items);
    let paths: Vec<&str> = items.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["/z.jpg", "/a.jpg", "/b.jpg", "/m.jpg"]);
}

/// 内存目录树：目录路径 → 条目；未登记的目录按拉取失败处理。
type FakeTree = HashMap<String, Vec<CloudItem>>;

/// 测试桩：给定目录立即返回其列表（不触网）。
fn fake_fetch(tree: Arc<FakeTree>) -> impl Fn(String) -> std::future::Ready<FetchResult> {
    move |dir: String| match tree.get(&dir) {
        Some(items) => std::future::ready(Ok((dir.clone(), Arc::new(items.clone())))),
        None => std::future::ready(Err(format!("无此目录：{dir}"))),
    }
}

/// 广度优先遍历多层目录，路径按归一化父目录拼接。
#[tokio::test]
async fn walks_breadth_first_across_levels() {
    let tree = FakeTree::from([
        (
            "/".to_string(),
            vec![
                item("根目录图.jpg", EntryKind::File, "2024-05-01 10:00:00"),
                item("随手拍", EntryKind::Folder, ""),
            ],
        ),
        (
            "/随手拍".to_string(),
            vec![
                item("春节烟火", EntryKind::Folder, ""),
                item("b.mp4", EntryKind::File, "2024-05-02 10:00:00"),
            ],
        ),
        (
            "/随手拍/春节烟火".to_string(),
            vec![item("c.png", EntryKind::File, "2024-05-03 10:00:00")],
        ),
    ]);
    let walked = walk("/", fake_fetch(Arc::new(tree))).await;
    assert_eq!(walked.dirs, 3);
    assert!(!walked.truncated);
    let mut paths: Vec<&str> = walked.items.iter().map(|e| e.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        ["/根目录图.jpg", "/随手拍/b.mp4", "/随手拍/春节烟火/c.png"]
    );
}

/// 单个目录拉取失败不影响整体：跳过并继续。
#[tokio::test]
async fn skips_failed_directory() {
    let tree = FakeTree::from([
        (
            "/".to_string(),
            vec![
                item("好的", EntryKind::Folder, ""),
                item("坏的", EntryKind::Folder, ""),
            ],
        ),
        (
            "/好的".to_string(),
            vec![item("a.jpg", EntryKind::File, "2024-05-01 10:00:00")],
        ),
        // 「/坏的」故意不登记 → 拉取失败。
    ]);
    let walked = walk("/", fake_fetch(Arc::new(tree))).await;
    assert_eq!(walked.dirs, 2); // 根目录 + 好的
    assert_eq!(walked.items.len(), 1);
    assert_eq!(walked.items[0].path, "/好的/a.jpg");
    assert!(!walked.truncated);
}

/// 目录数超上限：按广度优先顺序只扫前 1000 个，truncated 置真。
#[tokio::test]
async fn truncates_beyond_dir_limit() {
    let mut tree = FakeTree::new();
    let mut root = vec![item("根目录图.jpg", EntryKind::File, "2024-05-01 10:00:00")];
    for i in 0..1001 {
        let name = format!("目录{i:04}");
        root.push(item(&name, EntryKind::Folder, ""));
        tree.insert(
            format!("/{name}"),
            vec![item(
                &format!("{i}.jpg"),
                EntryKind::File,
                "2024-05-02 10:00:00",
            )],
        );
    }
    tree.insert("/".to_string(), root);
    let walked = walk("/", fake_fetch(Arc::new(tree))).await;
    // 预算 1000 = 根目录 + 前 999 个子目录，剩下 2 个不扫。
    assert!(walked.truncated);
    assert_eq!(walked.dirs, 1000);
    assert_eq!(walked.items.len(), 1000);
}

/// 恰好用满上限但遍历完整：不置 truncated。
#[tokio::test]
async fn exact_dir_limit_is_not_truncated() {
    let mut tree = FakeTree::new();
    let mut root = Vec::new();
    for i in 0..999 {
        let name = format!("目录{i:04}");
        root.push(item(&name, EntryKind::Folder, ""));
        tree.insert(
            format!("/{name}"),
            vec![item(
                &format!("{i}.jpg"),
                EntryKind::File,
                "2024-05-02 10:00:00",
            )],
        );
    }
    tree.insert("/".to_string(), root);
    let walked = walk("/", fake_fetch(Arc::new(tree))).await;
    // 根目录 + 999 个子目录 = 1000，恰好用满预算且无剩余。
    assert_eq!(walked.dirs, 1000);
    assert!(!walked.truncated);
    assert_eq!(walked.items.len(), 999);
}

/// 起点目录拉取失败：返回空结果而非报错。
#[tokio::test]
async fn root_failure_yields_empty_result() {
    let tree = FakeTree::new(); // 「/」未登记
    let walked = walk("/", fake_fetch(Arc::new(tree))).await;
    assert_eq!(walked.dirs, 0);
    assert!(walked.items.is_empty());
    assert!(!walked.truncated);
}

/// 遍历起点按会话收敛：本机 / 主人用请求的起点（缺省 `/`）。
#[test]
fn gallery_root_follows_request_for_local_and_owner() {
    assert_eq!(gallery_root(&Session::local(), None).unwrap(), "/");
    assert_eq!(
        gallery_root(&Session::local(), Some("/相册")).unwrap(),
        "/相册"
    );
    assert_eq!(
        gallery_root(&Session::owner_remote(), Some("/手机图片")).unwrap(),
        "/手机图片"
    );
}

/// 账号会话：起点强制收敛到自己的根文件夹；显式携带的越界起点 403
/// `out_of_scope`；根内起点放行（往下遍历仍在根内）。
#[tokio::test]
async fn gallery_root_is_pinned_to_account_scope() {
    use crate::core::config::Permission;
    let scoped = crate::test_support::account_session_for_test("/相册", &[Permission::Read]).await;
    // 没带起点：从账号的根开始，而不是整盘 `/`。
    assert_eq!(gallery_root(&scoped, None).unwrap(), "/相册");
    // 根内的起点放行（不报错），但起点仍强制收敛到账号的根。
    assert_eq!(gallery_root(&scoped, Some("/相册/2024")).unwrap(), "/相册");
    // 越界起点拒绝（含同前缀的兄弟目录与点段形态）。
    for path in ["/", "/手机图片", "/相册2/x", "/相册/../手机图片"] {
        let err = gallery_root(&scoped, Some(path)).unwrap_err();
        assert_eq!(err.code, "out_of_scope", "{path}");
    }
    // 根为 `/` 的账号同样按会话收敛（简报口径：账号会话一律忽略请求
    // 起点，从 `session.root()` 开始遍历）。
    let full = crate::test_support::account_session_for_test("/", &[Permission::Read]).await;
    assert_eq!(gallery_root(&full, None).unwrap(), "/");
    assert_eq!(gallery_root(&full, Some("/手机图片")).unwrap(), "/");
}
