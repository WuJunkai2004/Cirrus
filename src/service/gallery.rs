//! `gallery` 域的业务逻辑：广度优先遍历目录树、挑出媒体、按修改时间倒序。
//!
//! 不依赖 axum；`walk` 的目录来源是注入的闭包（生产实现走
//! [`crate::repository::gallery::fetch_dir`]，吃列表缓存），便于脱网单测。

use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;

use cloud139::{Entry as CloudItem, EntryKind};
use futures::StreamExt;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::repository::gallery::{self as repo, FetchResult};
use crate::schema::gallery::{GalleryItem, GalleryQuery, GalleryResult, Media};
use crate::security::remote::Session;

/// 递归遍历的目录数上限。冷缓存下每个目录都是一次云端列表请求，
/// 上限保证单次请求的耗时与云端请求数都有界（实测全盘 13 个目录冷扫描约 7 秒）。
const MAX_DIRS: usize = 1000;
/// 单层目录列表的并发拉取数。
const CONCURRENCY: usize = 4;

/// 按扩展名分类媒体文件（纯函数）；非媒体返回 `None`。
fn media_of(name: &str) -> Option<Media> {
    match crate::utils::ext_of(name).as_str() {
        ".jpg" | ".jpeg" | ".png" | ".gif" | ".webp" | ".heic" | ".bmp" | ".avif" => {
            Some(Media::Image)
        }
        ".mp4" | ".mov" | ".mkv" | ".webm" | ".avi" | ".m4v" | ".3gp" => Some(Media::Video),
        _ => None,
    }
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
                path: crate::utils::join_remote(dir, &item.name),
                parent: dir.to_string(),
                name: item.name.clone(),
                size: item.size.unwrap_or(0),
                modified: crate::utils::format_cloud_time(item.modified),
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
/// 目录内容由 `fetch` 提供（生产实现是 [`crate::repository::gallery::fetch_dir`]，
/// 吃列表缓存），传入闭包是为了脱网单测。单层目录并发拉取；单个目录拉取失败
/// 只记 warn 并跳过，不让整个请求失败。已拉取的目录数达到 [`MAX_DIRS`] 后停止
/// 遍历，`truncated` 置真。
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
                    .map(|item| crate::utils::join_remote(&normalized, &item.name)),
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
    state: &Arc<AppState>,
    session: &Session,
    q: GalleryQuery,
) -> ApiResult<GalleryResult> {
    // 未登录在这里统一 401，并顺带完成临期续期；遍历复用同一客户端。
    state.client().await?;
    let root = gallery_root(session, q.path.as_deref())?;
    let state = Arc::clone(state);
    let mut walked = walk(&root, move |dir: String| {
        let state = Arc::clone(&state);
        async move { repo::fetch_dir(&state, &dir).await }
    })
    .await;
    sort_by_newest(&mut walked.items);
    Ok(GalleryResult {
        items: walked.items,
        dirs: walked.dirs,
        truncated: walked.truncated,
    })
}

#[cfg(test)]
#[path = "../../test/service/gallery.rs"]
mod tests;
