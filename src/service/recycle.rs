//! `recycle` 域的业务逻辑：分页上限校验、批量 id 校验、还原后清列表缓存。
//!
//! 不依赖 axum；[`crate::api::recycle`] 只做提取参数 + 调这里 + 包 `Json`。

use std::sync::Arc;

use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::repository::recycle as repo;
use crate::schema::recycle::{
    RecycleIdsRequest, RecycleItem, RecycleList, RecycleMutationResult, RecycleQuery,
};

/// 列表每页的默认条数与上限。云端限制每页 1~100 条（真机实测，超出直接报错）。
const DEFAULT_LIMIT: i32 = 100;
const MAX_LIMIT: i32 = 100;
/// 单次批量操作的最大条目数（官方前端按 200 一组，这里取更稳的 100）。
const MAX_IDS: usize = 100;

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
pub async fn list(state: &Arc<AppState>, q: RecycleQuery) -> ApiResult<RecycleList> {
    let limit = normalize_limit(q.limit).map_err(ApiError::bad_request)?;
    // 空游标视同第一页（官方前端在游标为空时也置 null）。
    let cursor = q.cursor.filter(|cursor| !cursor.is_empty());
    let page = repo::trash_page(state, limit, cursor).await?;
    let items: Vec<RecycleItem> = page.items.iter().map(RecycleItem::from).collect();
    Ok(RecycleList {
        items,
        next_cursor: page.next_cursor,
    })
}

/// `POST /api/recycle/restore`：批量还原到删除前的原位置。
pub async fn restore(
    state: &Arc<AppState>,
    dto: RecycleIdsRequest,
) -> ApiResult<RecycleMutationResult> {
    validate_ids(&dto.ids).map_err(ApiError::bad_request)?;
    repo::restore(state, &dto.ids).await?;
    // 还原的条目会回到各自的原目录：整体清掉列表缓存，并解除相关墓碑。
    state.list_cache.clear();
    Ok(RecycleMutationResult {
        ok: true,
        task_id: None,
    })
}

/// `POST /api/recycle/delete`：批量彻底删除（库会先翻回收站核对整批 id）。
pub async fn delete(
    state: &Arc<AppState>,
    dto: RecycleIdsRequest,
) -> ApiResult<RecycleMutationResult> {
    validate_ids(&dto.ids).map_err(ApiError::bad_request)?;
    repo::purge(state, &dto.ids).await?;
    Ok(RecycleMutationResult {
        ok: true,
        task_id: None,
    })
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
