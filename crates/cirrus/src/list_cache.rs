//! 云端目录列表的进程内 TTL 缓存。
//!
//! 目的：重复进入目录零网络等待（官方列表接口单页一次往返，翻目录明显不跟手）。
//! 失效策略：本进程内的写操作（mkdir/rename/move/copy/delete/upload）精准失效
//! 受影响目录及其后代；TTL 兜底外部改动（手机端上传等）；同步任务完成后整体清空。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloud139::FileItem;

/// 单目录缓存寿命。
const TTL: Duration = Duration::from_secs(5 * 60);
/// 最大缓存目录数，超出时先清过期再按时间淘汰最旧。
const MAX_ENTRIES: usize = 2048;

#[derive(Clone)]
struct CachedDir {
    items: Arc<Vec<FileItem>>,
    stored_at: Instant,
}

#[derive(Default)]
pub struct ListCache {
    map: Mutex<HashMap<String, CachedDir>>,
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

    /// 失效目录及其全部后代条目。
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
    }
}
