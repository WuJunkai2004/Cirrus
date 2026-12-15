//! 云端目录列表的进程内 TTL 缓存。
//!
//! 目的：重复进入目录零网络等待（官方列表接口单页一次往返，翻目录明显不跟手）。
//! 失效策略：本进程内的写操作（mkdir/rename/move/copy/delete/upload）精准失效
//! 受影响目录及其后代；TTL 兜底外部改动（手机端上传等）；同步任务完成后整体清空。
//! 墓碑：删除 / 移走条目后短期内按名过滤列表读取，压制云端最终一致滞后造成的
//! 「删了又出现」（详见 [`ListCache::hide`] 与 [`TOMBSTONE_TTL`]）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloud139::FileItem;

/// 单目录缓存寿命。
const TTL: Duration = Duration::from_secs(5 * 60);
/// 最大缓存目录数，超出时先清过期再按时间淘汰最旧。
const MAX_ENTRIES: usize = 2048;
/// 列表墓碑寿命。
///
/// 云端删除是「移入回收站」，接口返回成功后偶见父目录的列表接口在短时间内
/// 仍返回旧内容（间歇性的最终一致滞后）。此时按「失效 → 前端刷新 → 重拉」
/// 会把旧条目重新写进 5 分钟缓存，用户看到「删了又出现」且一停就是 5 分钟。
/// 墓碑在期限内把刚移走的名字从列表读取里滤掉：60 秒覆盖实测到的云端滞后，
/// 又不会长期隐藏真实存在的条目（过期后自然恢复显示）。
const TOMBSTONE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct CachedDir {
    items: Arc<Vec<FileItem>>,
    stored_at: Instant,
}

#[derive(Default)]
pub struct ListCache {
    map: Mutex<HashMap<String, CachedDir>>,
    /// 墓碑：目录键 →（条目名 → 过期时刻）。`invalidate` 不动它，`clear` 一并清空。
    tombstones: Mutex<HashMap<String, HashMap<String, Instant>>>,
}

/// 归一化缓存键：去尾部斜杠（根目录除外），统一大小写无关的路径比较起点。
pub fn cache_key(dir: &str) -> String {
    let d = dir.trim();
    let d = d.trim_end_matches('/');
    if d.is_empty() {
        "/".to_string()
    } else {
        d.to_string()
    }
}

impl ListCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 命中且未过期才返回。
    pub fn get(&self, dir: &str) -> Option<Arc<Vec<FileItem>>> {
        let key = cache_key(dir);
        let map = self.map.lock().unwrap();
        match map.get(&key) {
            Some(c) if c.stored_at.elapsed() < TTL => Some(Arc::clone(&c.items)),
            _ => None,
        }
    }

    pub fn insert(&self, dir: &str, items: Vec<FileItem>) {
        let key = cache_key(dir);
        let mut map = self.map.lock().unwrap();
        if map.len() >= MAX_ENTRIES {
            // 先清过期；仍超限则按存入时间淘汰最旧。
            map.retain(|_, c| c.stored_at.elapsed() < TTL);
            if map.len() >= MAX_ENTRIES {
                let mut by_age: Vec<_> =
                    map.iter().map(|(k, c)| (k.clone(), c.stored_at)).collect();
                by_age.sort_by_key(|(_, at)| *at);
                let drop = map.len() - MAX_ENTRIES + 1;
                for (k, _) in by_age.into_iter().take(drop) {
                    map.remove(&k);
                }
            }
        }
        map.insert(key, CachedDir { items: Arc::new(items), stored_at: Instant::now() });
    }

    /// 失效目录及其全部后代条目。只丢缓存列表，不影响墓碑。
    pub fn invalidate(&self, dirs: &[&str]) {
        let mut map = self.map.lock().unwrap();
        for dir in dirs {
            let key = cache_key(dir);
            map.remove(&key);
            let prefix = format!("{key}/");
            map.retain(|k, _| !k.starts_with(&prefix));
        }
    }

    pub fn clear(&self) {
        self.map.lock().unwrap().clear();
        self.tombstones.lock().unwrap().clear();
    }

    /// 登记墓碑：期限内这些名字从该目录的列表读取里滤掉（同名续期）。
    /// 用于删除 / 移走条目成功之后，压制父目录云端滞后的旧列表。
    pub fn hide(&self, dir: &str, names: &[&str]) {
        let key = cache_key(dir);
        let mut tombs = self.tombstones.lock().unwrap();
        let entry = tombs.entry(key).or_default();
        let expire = Instant::now() + TOMBSTONE_TTL;
        for name in names {
            entry.insert(name.to_string(), expire);
        }
    }

    /// 解除名字的墓碑：用于「删掉后又重建同名」的写操作——新条目已顶替
    /// 该名，不能再滤。对未登记的名字调用无害。
    pub fn unhide(&self, dir: &str, names: &[&str]) {
        let key = cache_key(dir);
        let mut tombs = self.tombstones.lock().unwrap();
        if let Some(entry) = tombs.get_mut(&key) {
            for name in names {
                entry.remove(*name);
            }
            if entry.is_empty() {
                tombs.remove(&key);
            }
        }
    }

    /// 解除该目录及其后代的全部墓碑：用于整目录上传这类「不知道会创建哪些
    /// 名字」的写操作。取舍：可能让刚删掉的旧条目短暂重新出现，但比把
    /// 新上传的文件藏起来好。
    pub fn unhide_tree(&self, dir: &str) {
        let key = cache_key(dir);
        let mut tombs = self.tombstones.lock().unwrap();
        tombs.remove(&key);
        let prefix = format!("{key}/");
        tombs.retain(|k, _| !k.starts_with(&prefix));
    }

    /// 读取时应用墓碑过滤：滤掉该目录未过期墓碑覆盖的名字。
    /// 没有生效墓碑时原样返回（零克隆）；缓存命中与新拉取两条路径都要过这里。
    pub fn filter_tombstones(&self, dir: &str, items: Arc<Vec<FileItem>>) -> Arc<Vec<FileItem>> {
        self.filter_at(dir, items, Instant::now())
    }

    /// [`ListCache::filter_tombstones`] 的可注入时刻版本（测试过期行为用）。
    /// 顺带清掉该目录已过期的墓碑，避免只增不减。
    fn filter_at(&self, dir: &str, items: Arc<Vec<FileItem>>, now: Instant) -> Arc<Vec<FileItem>> {
        let key = cache_key(dir);
        let mut tombs = self.tombstones.lock().unwrap();
        let Some(entry) = tombs.get_mut(&key) else {
            return items;
        };
        entry.retain(|_, expire| *expire > now);
        if entry.is_empty() {
            tombs.remove(&key);
            return items;
        }
        let hidden: Vec<&str> = entry.keys().map(String::as_str).collect();
        Arc::new(
            items
                .iter()
                .filter(|item| !hidden.contains(&item.name.as_str()))
                .cloned()
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloud139::EntryKind;

    fn item(name: &str) -> FileItem {
        FileItem {
            name: name.to_string(),
            kind: EntryKind::File,
            size: 0,
            modified: String::new(),
            content_hash: None,
            content_hash_algorithm: None,
            thumbnail_url: None,
        }
    }

    fn names_of(items: &[FileItem]) -> Vec<&str> {
        items.iter().map(|item| item.name.as_str()).collect()
    }

    #[test]
    fn hide_filters_names_until_expiry() {
        let cache = ListCache::new();
        cache.hide("/a", &["gone.txt"]);
        let items = Arc::new(vec![item("gone.txt"), item("keep.txt")]);
        let now = Instant::now();

        // 期限内：登记的名字被滤掉，其余照常；未登记墓碑的目录不受影响。
        let filtered = cache.filter_at("/a", Arc::clone(&items), now);
        assert_eq!(names_of(&filtered), ["keep.txt"]);
        let untouched = cache.filter_at("/b", Arc::clone(&items), now);
        assert_eq!(names_of(&untouched), ["gone.txt", "keep.txt"]);

        // 过期后不再过滤（过期墓碑顺带清除）。
        let later = cache.filter_at("/a", Arc::clone(&items), now + TOMBSTONE_TTL);
        assert_eq!(names_of(&later), ["gone.txt", "keep.txt"]);
    }

    #[test]
    fn hide_renews_and_unhide_restores() {
        let cache = ListCache::new();
        cache.hide("/a", &["x"]);
        cache.hide("/a", &["x"]); // 同名续期：仍只滤这一个名字。
        let items = Arc::new(vec![item("x")]);
        assert!(cache.filter_tombstones("/a", Arc::clone(&items)).is_empty());

        cache.unhide("/a", &["x"]);
        assert_eq!(names_of(&cache.filter_tombstones("/a", items)), ["x"]);
        // 解除后墓碑目录一并回收，重复解除无害。
        cache.unhide("/a", &["x"]);
    }

    #[test]
    fn unhide_tree_covers_descendants_only() {
        let cache = ListCache::new();
        cache.hide("/a", &["x"]);
        cache.hide("/a/b", &["y"]);
        cache.hide("/ab", &["z"]);
        let items = Arc::new(vec![item("x"), item("y"), item("z")]);

        // 登记后各目录滤掉自己的名字。
        assert_eq!(
            names_of(&cache.filter_tombstones("/a", Arc::clone(&items))),
            ["y", "z"]
        );
        assert_eq!(
            names_of(&cache.filter_tombstones("/a/b", Arc::clone(&items))),
            ["x", "z"]
        );
        assert_eq!(
            names_of(&cache.filter_tombstones("/ab", Arc::clone(&items))),
            ["x", "y"]
        );

        // 解除 /a 及其后代；前缀按「键 + /」匹配，不误伤兄弟目录 /ab。
        cache.unhide_tree("/a");
        assert_eq!(
            names_of(&cache.filter_tombstones("/a", Arc::clone(&items))),
            ["x", "y", "z"]
        );
        assert_eq!(
            names_of(&cache.filter_tombstones("/a/b", Arc::clone(&items))),
            ["x", "y", "z"]
        );
        assert_eq!(
            names_of(&cache.filter_tombstones("/ab", Arc::clone(&items))),
            ["x", "y"]
        );
    }

    #[test]
    fn invalidate_keeps_tombstones_but_clear_drops_them() {
        let cache = ListCache::new();
        cache.hide("/a", &["x"]);
        let items = Arc::new(vec![item("x")]);

        // 失效只丢缓存列表，墓碑仍在生效。
        cache.invalidate(&["/a"]);
        assert!(cache.filter_tombstones("/a", Arc::clone(&items)).is_empty());

        // 整体清空连墓碑一起清（同步任务完成后的终点状态）。
        cache.clear();
        assert_eq!(names_of(&cache.filter_tombstones("/a", items)), ["x"]);
    }

    #[test]
    fn filter_applies_to_cache_hit_and_fresh_fetch_alike() {
        let cache = ListCache::new();
        cache.hide("/a", &["old.txt"]);

        // 缓存命中路径：条目来自 get() 返回的共享 Arc。
        cache.insert("/a", vec![item("old.txt"), item("new.txt")]);
        let hit = cache.get("/a").expect("应命中缓存");
        let hit = cache.filter_tombstones("/a", hit);
        assert_eq!(names_of(&hit), ["new.txt"]);

        // 新拉取路径：条目不经过缓存，直接过滤。
        let fresh = Arc::new(vec![item("old.txt"), item("new.txt")]);
        let fresh = cache.filter_tombstones("/a", fresh);
        assert_eq!(names_of(&fresh), ["new.txt"]);
    }
}
