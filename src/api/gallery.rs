//! 图片时间线：跨目录汇总全盘（或指定目录下）的图片与视频，按修改时间倒序。
//! 路由在 `api/mod.rs` 里注册。

use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Query, State};
use cloud139::{EntryKind, FileItem as CloudItem};
use futures::StreamExt;
use serde::{Deserialize, Serialize};

use crate::error::ApiResult;
use crate::remote::Session;
use crate::state::AppState;

/// 递归遍历的目录数上限。冷缓存下每个目录都是一次云端列表请求，
/// 上限保证单次请求的耗时与云端请求数都有界（实测全盘 13 个目录冷扫描约 7 秒）。
const MAX_DIRS: usize = 1000;
/// 单层目录列表的并发拉取数。
const CONCURRENCY: usize = 4;

/// 单个目录的列表结果：`(库归一化路径, 全量条目)`；`Err` 为可读原因。
type FetchResult = Result<(String, Arc<Vec<CloudItem>>), String>;

#[derive(Deserialize)]
pub struct GalleryQuery {
    /// 起点目录，缺省为根目录。
    #[serde(default)]
    pub path: Option<String>,
}

/// 媒体类型（`GET /api/gallery` 的 `media`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Media {
    /// 图片。
    Image,
    /// 视频。
    Video,
}

/// 按扩展名分类媒体文件（纯函数）；非媒体返回 `None`。
fn media_of(name: &str) -> Option<Media> {
    match crate::util::ext_of(name).as_str() {
        ".jpg" | ".jpeg" | ".png" | ".gif" | ".webp" | ".heic" | ".bmp" | ".avif" => {
            Some(Media::Image)
        }
        ".mp4" | ".mov" | ".mkv" | ".webm" | ".avi" | ".m4v" | ".3gp" => Some(Media::Video),
        _ => None,
    }
}

/// 汇总结果里的单个媒体条目（`GET /api/gallery` 的 `items` 元素）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct GalleryItem {
    /// 条目的完整路径。
    pub path: String,
    /// 所在目录。
    pub parent: String,
    /// 文件名，不含父路径。
    pub name: String,
    /// 文件大小（字节）。
    pub size: u64,
    /// 修改时间（东八区墙钟）。
    pub modified: String,
    /// 媒体类型：图片或视频。
    pub media: Media,
}

/// `GET /api/gallery` 的响应：按修改时间倒序的媒体时间线。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct GalleryResult {
    /// 媒体条目（已按修改时间倒序）。
    pub items: Vec<GalleryItem>,
    /// 成功取得列表的目录数（拉取失败的不计）。
    pub dirs: usize,
    /// 目录数超过上限，遍历提前停止，结果不完整。
    pub truncated: bool,
}

/// 从一个目录的列表里挑出媒体文件（纯函数）。
/// 路径按传入的归一化目录拼接，根目录不会出现双斜杠（`join_remote` 处理）。
fn collect_media(dir: &str, items: &[CloudItem]) -> Vec<GalleryItem> {
    items
        .iter()
        .filter(|item| item.kind == EntryKind::File)
        .filter_map(|item| {
            let media = media_of(&item.name)?;
            Some(GalleryItem {
                path: crate::util::join_remote(dir, &item.name),
                parent: dir.to_string(),
                name: item.name.clone(),
                size: item.size.unwrap_or(0),
                modified: crate::util::format_cloud_time(item.modified),
                media,
            })
        })
        .collect()
}

/// 按修改时间倒序排序（纯函数）；同一时刻按路径升序。
/// `modified` 是 `format_cloud_time` 产出的 `YYYY-MM-DD HH:MM:SS` 定宽
/// 东八区墙钟串，字符串比较即时序。
fn sort_by_newest(items: &mut [GalleryItem]) {
    items.sort_unstable_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
}

/// [`walk`] 的汇总结果。
struct Walked {
    items: Vec<GalleryItem>,
    /// 成功取得列表的目录数（拉取失败的不计）。
    dirs: usize,
    /// 目录数超过上限，遍历提前停止，结果不完整。
    truncated: bool,
}

/// 广度优先遍历 `root` 下的目录树，汇总其中的媒体文件。
///
/// 目录内容由 `fetch` 提供（生产实现是 [`AppState::dir_items`]，吃列表缓存），
/// 传入闭包是为了脱网单测。单层目录并发拉取；单个目录拉取失败只记 warn
/// 并跳过，不让整个请求失败。已拉取的目录数达到 [`MAX_DIRS`] 后停止遍历，
/// `truncated` 置真。
async fn walk<F, Fut>(root: &str, fetch: F) -> Walked
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = FetchResult> + Send,
{
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(root.to_string());
    let mut entries = Vec::new();
    // queued：已发起列表请求的目录数（预算约束）；listed：成功取得列表的目录数。
    let (mut queued, mut listed) = (0usize, 0usize);
    let mut truncated = false;
    while !queue.is_empty() {
        let budget = MAX_DIRS.saturating_sub(queued);
        if budget == 0 {
            truncated = true;
            break;
        }
        if queue.len() > budget {
            truncated = true;
        }
        // 本层按入队顺序取满剩余额度，多余的目录留在队列里不扫。
        let take = budget.min(queue.len());
        let batch: Vec<String> = queue.drain(..take).collect();
        queued += take;
        let mut level = futures::stream::iter(batch)
            .map(|dir| {
                let fut = fetch(dir.clone());
                async move { (dir, fut.await) }
            })
            .buffer_unordered(CONCURRENCY);
        let mut children = Vec::new();
        while let Some((dir, result)) = level.next().await {
            let (normalized, items) = match result {
                Ok(ok) => ok,
                Err(reason) => {
                    // 临时网络问题等单目录失败：跳过、记日志、继续。
                    tracing::warn!("图片时间线跳过目录 {dir}：{reason}");
                    continue;
                }
            };
            listed += 1;
            entries.extend(collect_media(&normalized, &items));
            children.extend(
                items
                    .iter()
                    .filter(|item| item.kind == EntryKind::Folder)
                    .map(|item| crate::util::join_remote(&normalized, &item.name)),
            );
        }
        queue.extend(children);
    }
    Walked {
        items: entries,
        dirs: listed,
        truncated,
    }
}

/// 遍历起点按会话收敛（纯函数）：账号会话强制从自己的根文件夹开始
/// （显式携带越界起点在这里拒绝）；本机 / 主人用请求的起点（缺省 `/`）。
fn gallery_root(session: &Session, requested: Option<&str>) -> ApiResult<String> {
    if session.is_account() {
        if let Some(path) = requested {
            session.check_path(path)?;
        }
        Ok(session.root().to_string())
    } else {
        Ok(requested.unwrap_or("/").to_string())
    }
}

/// `GET /api/gallery?path=/`：`{items, dirs, truncated}`。
pub async fn gallery(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<Session>,
    Query(q): Query<GalleryQuery>,
) -> ApiResult<Json<GalleryResult>> {
    // 未登录在这里统一 401，并顺带完成临期续期；遍历复用同一客户端。
    state.client().await?;
    let root = gallery_root(&session, q.path.as_deref())?;
    let state = Arc::clone(&state);
    let mut walked = walk(&root, move |dir: String| {
        let state = Arc::clone(&state);
        async move { state.dir_items(&dir).await.map_err(|e| e.message) }
    })
    .await;
    sort_by_newest(&mut walked.items);
    Ok(Json(GalleryResult {
        items: walked.items,
        dirs: walked.dirs,
        truncated: walked.truncated,
    }))
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // GET /api/gallery：媒体时间线（GalleryItem / Media 随它嵌套进 $defs，方向沿用根）
    c.response::<GalleryResult>("GET /api/gallery");
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;

    /// 测试用最小条目：`CloudItem` 是 non_exhaustive，走库的 `for_test` 构造。
    fn item(name: &str, kind: EntryKind, modified: &str) -> CloudItem {
        CloudItem::for_test(
            name,
            kind,
            Some(123),
            crate::util::parse_cloud_time_for_test(modified),
            None,
        )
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
        use crate::config::Permission;
        let scoped = crate::guard::account_session_for_test("/相册", &[Permission::Web]).await;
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
        let full = crate::guard::account_session_for_test("/", &[Permission::Web]).await;
        assert_eq!(gallery_root(&full, None).unwrap(), "/");
        assert_eq!(gallery_root(&full, Some("/手机图片")).unwrap(), "/");
    }
}
