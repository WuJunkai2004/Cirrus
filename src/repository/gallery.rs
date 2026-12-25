//! `gallery` 域的数据访问：按目录取列表（吃目录 TTL 缓存 + 墓碑）。
//!
//! 只做目录读取；遍历、媒体分类、排序、会话收敛在 [`crate::service::gallery`]。

use std::sync::Arc;

use cloud139::Entry as CloudItem;

use crate::core::state::AppState;

/// 单个目录的列表结果：`(库归一化路径, 全量条目)`；`Err` 为可读原因。
pub type FetchResult = Result<(String, Arc<Vec<CloudItem>>), String>;

/// 取一个目录的全量条目（走目录 TTL 缓存 + 墓碑），失败映射成可读原因。
pub async fn fetch_dir(state: &Arc<AppState>, dir: &str) -> FetchResult {
    state.dir_items(dir).await.map_err(|e| e.message)
}
