//! 回收站：列出、还原、彻底删除。

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use cloud139::{EntryKind, TrashItem, TrashListOptions, TrashPage};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util::format_cloud_time;

/// 列表每页的默认条数与上限。云端限制每页 1~100 条（真机实测，超出直接报错）。
const DEFAULT_LIMIT: i32 = 100;
const MAX_LIMIT: i32 = 100;
/// 单次批量操作的最大条目数（官方前端按 200 一组，这里取更稳的 100）。
const MAX_IDS: usize = 100;

#[derive(Deserialize)]
pub struct RecycleQuery {
    pub cursor: Option<String>,
    pub limit: Option<i32>,
}

#[derive(Deserialize)]
pub struct RecycleIdsDto {
    pub ids: Vec<String>,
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
) -> ApiResult<Json<Value>> {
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
    let items: Vec<Value> = page.items.iter().map(recycle_item_json).collect();
    Ok(Json(json!({
        "items": items,
        "next_cursor": page.next_cursor,
    })))
}

/// 回收站条目的接口形态。时间与目录列表条目的 `modified` 同一格式（东八区墙钟），
/// 云端没给大小时按 0（与目录一致）。
fn recycle_item_json(item: &TrashItem) -> Value {
    json!({
        "id": item.id,
        "name": item.name,
        "is_dir": item.kind == EntryKind::Folder,
        "size": item.size.unwrap_or(0),
        "trashed_at": format_cloud_time(item.trashed_at),
        "remaining_days": item.remaining_days,
    })
}

/// `POST /api/recycle/restore`：批量还原到删除前的原位置。
pub async fn restore(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RecycleIdsDto>,
) -> ApiResult<Json<Value>> {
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
    Ok(Json(json!({ "ok": true, "task_id": null })))
}

/// `POST /api/recycle/delete`：批量彻底删除（不可恢复）。库会先翻回收站核对整批 id，
/// 有一个不在回收站（已还原 / 已删除）就整批不提交。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RecycleIdsDto>,
) -> ApiResult<Json<Value>> {
    validate_ids(&dto.ids).map_err(ApiError::bad_request)?;
    let client = state.client().await?;
    let ids = dto.ids;
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().purge_from_trash(&ids))
        })
        .await??;
    Ok(Json(json!({ "ok": true, "task_id": null })))
}

#[cfg(test)]
mod tests {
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
}
