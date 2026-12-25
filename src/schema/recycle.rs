//! `recycle` 域的接口形态（请求 / 响应）。

use cloud139::EntryKind;
use cloud139::trash::TrashEntry;
use serde::{Deserialize, Serialize};

use crate::utils::format_cloud_time;

/// `GET /api/recycle` 的查询参数（query 参数，不进 JSON 契约）。
#[derive(Deserialize)]
pub struct RecycleQuery {
    pub cursor: Option<String>,
    pub limit: Option<i32>,
}

/// `POST /api/recycle/restore`、`POST /api/recycle/delete` 的请求体。
#[derive(Deserialize, schemars::JsonSchema)]
pub struct RecycleIdsRequest {
    /// 要操作的回收站条目 id（非空，一次最多 100 个）。
    pub ids: Vec<String>,
}

/// 回收站条目（`GET /api/recycle` 的 `items` 元素）。云端可能保留多个同名条目。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RecycleItem {
    /// 同一账号下用于还原或彻底删除的条目标识。
    pub id: String,
    /// 条目名称，不含原路径。
    pub name: String,
    /// 是否目录。
    pub is_dir: bool,
    /// 文件大小（字节）；云端没给时按 0。
    pub size: u64,
    /// 移入回收站的时间（东八区墙钟，与目录列表的 `modified` 同一格式）。
    pub trashed_at: String,
    /// 剩余保留天数；云端没给时为 null。
    pub remaining_days: Option<u64>,
}

impl From<&TrashEntry> for RecycleItem {
    fn from(item: &TrashEntry) -> Self {
        Self {
            id: item.id.clone(),
            name: item.name.clone(),
            is_dir: item.kind == EntryKind::Folder,
            size: item.size.unwrap_or(0),
            trashed_at: format_cloud_time(item.trashed_at),
            remaining_days: item.remaining_days,
        }
    }
}

/// `GET /api/recycle` 的响应：回收站的一页（游标翻页）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RecycleList {
    /// 本页条目。
    pub items: Vec<RecycleItem>,
    /// 原样传给下一次查询的游标；已到末页时为 null。
    pub next_cursor: Option<String>,
}

/// `POST /api/recycle/restore`、`POST /api/recycle/delete` 的响应：
/// 操作同步完成，`task_id` 恒为 null（形态与传输类响应保持一致）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RecycleMutationResult {
    pub ok: bool,
    pub task_id: Option<String>,
}
