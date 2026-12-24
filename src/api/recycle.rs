//! 回收站：列出、还原、彻底删除。

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use cloud139::{
    EntryKind,
    trash::{TrashEntry, TrashListOptions, TrashPage},
};
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util::format_cloud_time;

/// 列表每页的默认条数与上限。云端限制每页 1~100 条（真机实测，超出直接报错）。
const DEFAULT_LIMIT: i32 = 100;
const MAX_LIMIT: i32 = 100;
/// 单次批量操作的最大条目数（官方前端按 200 一组，这里取更稳的 100）。
const MAX_IDS: usize = 100;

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

/// 校验 `limit`：缺省取默认值，超出范围时给出提示。
fn normalize_limit(limit: Option<i32>) -> Result<i32, String> {
    match limit {
        None => Ok(DEFAULT_LIMIT),
        Some(size) if (1..=MAX_LIMIT).contains(&size) => Ok(size),
        Some(_) => Err(format!("limit 必须在 1~{MAX_LIMIT} 之间")),
    }
}

/// 校验批量操作的 `ids`：非空、没有空字符串、数量不超过上限。
fn validate_ids(ids: &[String]) -> Result<(), String> {
    if ids.is_empty() {
        return Err("ids 不能为空".into());
    }
    if ids.len() > MAX_IDS {
        return Err(format!("ids 一次最多 {MAX_IDS} 个"));
    }
    if ids.iter().any(|id| id.trim().is_empty()) {
        return Err("ids 不能包含空字符串".into());
    }
    Ok(())
}

/// `GET /api/recycle?cursor=&limit=`：回收站的一页（游标翻页）。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<RecycleQuery>,
) -> ApiResult<Json<RecycleList>> {
    let limit = normalize_limit(q.limit).map_err(ApiError::bad_request)?;
    let client = state.client().await?;
    // 空游标视同第一页（官方前端在游标为空时也置 null）。
    let options = TrashListOptions::default().with_page_size(limit);
    let options = match q.cursor.filter(|cursor| !cursor.is_empty()) {
        Some(cursor) => options.with_cursor(cursor),
        None => options,
    };
    let page: TrashPage = state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.personal().list_trash_with_options(options))
        })
        .await??;
    let items: Vec<RecycleItem> = page.items.iter().map(RecycleItem::from).collect();
    Ok(Json(RecycleList {
        items,
        next_cursor: page.next_cursor,
    }))
}

/// `POST /api/recycle/restore`：批量还原到删除前的原位置。
pub async fn restore(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RecycleIdsRequest>,
) -> ApiResult<Json<RecycleMutationResult>> {
    validate_ids(&dto.ids).map_err(ApiError::bad_request)?;
    let client = state.client().await?;
    let ids = dto.ids;
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().restore_from_trash(&ids))
        })
        .await??;
    // 还原的条目会回到各自的原目录：整体清掉列表缓存，并解除相关墓碑。
    state.list_cache.clear();
    Ok(Json(RecycleMutationResult {
        ok: true,
        task_id: None,
    }))
}

/// `POST /api/recycle/delete`：批量彻底删除（不可恢复）。库会先翻回收站核对整批 id，
/// 有一个不在回收站（已还原 / 已删除）就整批不提交。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RecycleIdsRequest>,
) -> ApiResult<Json<RecycleMutationResult>> {
    validate_ids(&dto.ids).map_err(ApiError::bad_request)?;
    let client = state.client().await?;
    let ids = dto.ids;
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().purge_from_trash(&ids))
        })
        .await??;
    Ok(Json(RecycleMutationResult {
        ok: true,
        task_id: None,
    }))
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // GET /api/recycle：一页回收站条目（RecycleItem 随它嵌套进 $defs，方向沿用根）
    c.response::<RecycleList>("GET /api/recycle");
    // POST /api/recycle/restore、POST /api/recycle/delete：同步完成的批量操作
    c.response::<RecycleMutationResult>("POST /api/recycle/restore");
    c.response::<RecycleMutationResult>("POST /api/recycle/delete");
    // POST /api/recycle/restore、POST /api/recycle/delete 的请求体
    c.request::<RecycleIdsRequest>("POST /api/recycle/restore");
    c.request::<RecycleIdsRequest>("POST /api/recycle/delete");
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn limit_defaults_and_bounds() {
        assert_eq!(normalize_limit(None).unwrap(), DEFAULT_LIMIT);
        assert_eq!(normalize_limit(Some(1)).unwrap(), 1);
        assert_eq!(normalize_limit(Some(MAX_LIMIT)).unwrap(), MAX_LIMIT);
        for bad in [0, -1, MAX_LIMIT + 1] {
            let err = normalize_limit(Some(bad)).unwrap_err();
            assert!(err.contains("limit"), "实际消息：{err}");
        }
    }

    #[test]
    fn ids_must_be_non_empty_and_within_cap() {
        assert!(validate_ids(&["a".to_string()]).is_ok());
        // 数量正好达到上限。
        let cap: Vec<String> = (0..MAX_IDS).map(|i| format!("id-{i}")).collect();
        assert!(validate_ids(&cap).is_ok());
        // 超上限。
        let over: Vec<String> = (0..=MAX_IDS).map(|i| format!("id-{i}")).collect();
        let err = validate_ids(&over).unwrap_err();
        assert!(err.contains("100"), "实际消息：{err}");
        // 空列表。
        assert!(validate_ids(&[]).is_err());
        // 含空字符串（含纯空白）。
        assert!(validate_ids(&["a".to_string(), String::new()]).is_err());
        let err = validate_ids(&["  ".to_string()]).unwrap_err();
        assert!(err.contains("空字符串"), "实际消息：{err}");
    }

    #[test]
    fn recycle_ids_dto_shape_is_locked() {
        // 请求体：锁「后端能接受这个形态」（请求 DTO 只有 Deserialize）。
        let parsed: RecycleIdsRequest =
            serde_json::from_value(json!({"ids": ["a-1", "b-2"]})).expect("请求体应可解析");
        assert_eq!(parsed.ids, ["a-1", "b-2"]);
    }

    /// 条目的键名与可空性锁死（旧 `json!` 形态，各字段样本值互不相同）。
    #[test]
    fn recycle_item_shape_is_locked() {
        let item = RecycleItem {
            id: "id-1".to_string(),
            name: "照片.jpg".to_string(),
            is_dir: false,
            size: 2048,
            trashed_at: "2026-01-02 03:04:05".to_string(),
            remaining_days: Some(15),
        };
        assert_eq!(
            serde_json::to_value(&item).unwrap(),
            json!({
                "id": "id-1",
                "name": "照片.jpg",
                "is_dir": false,
                "size": 2048,
                "trashed_at": "2026-01-02 03:04:05",
                "remaining_days": 15,
            })
        );
        // 云端没给 remaining_days 时发 null，但键恒在。
        let bare = RecycleItem {
            remaining_days: None,
            ..item
        };
        let value = serde_json::to_value(&bare).unwrap();
        assert_eq!(value.get("remaining_days"), Some(&Value::Null));
    }

    #[test]
    fn recycle_list_shape_is_locked() {
        let page = RecycleList {
            items: vec![RecycleItem {
                id: "id-9".to_string(),
                name: "备份".to_string(),
                is_dir: true,
                size: 7,
                trashed_at: "2026-03-04 05:06:07".to_string(),
                remaining_days: Some(2),
            }],
            next_cursor: Some("cursor-8".to_string()),
        };
        assert_eq!(
            serde_json::to_value(&page).unwrap(),
            json!({
                "items": [{
                    "id": "id-9",
                    "name": "备份",
                    "is_dir": true,
                    "size": 7,
                    "trashed_at": "2026-03-04 05:06:07",
                    "remaining_days": 2,
                }],
                "next_cursor": "cursor-8",
            })
        );
        // 末页：next_cursor 发 null、items 恒发（可为空数组）。
        let last = RecycleList {
            items: Vec::new(),
            next_cursor: None,
        };
        let value = serde_json::to_value(&last).unwrap();
        assert_eq!(value.get("next_cursor"), Some(&Value::Null));
        assert_eq!(value.get("items"), Some(&json!([])));
    }

    #[test]
    fn recycle_mutation_result_shape_is_locked() {
        let result = RecycleMutationResult {
            ok: true,
            task_id: None,
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({ "ok": true, "task_id": null })
        );
    }
}
