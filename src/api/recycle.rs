//! 回收站的 HTTP 入口（列表 / 还原 / 彻底删除）。
//!
//! 只做「提取参数 → 调 [`crate::service::recycle`] → 包 `Json`」；分页上限 / id
//! 校验 / 缓存清理等业务规则都在 service 层。

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::recycle::{RecycleIdsRequest, RecycleList, RecycleMutationResult, RecycleQuery};
use crate::service::recycle as recycle_service;

/// `GET /api/recycle?cursor=&limit=`：回收站的一页（游标翻页）。
pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<RecycleQuery>,
) -> ApiResult<Json<RecycleList>> {
    Ok(Json(recycle_service::list(&state, q).await?))
}

/// `POST /api/recycle/restore`：批量还原到删除前的原位置。
pub async fn restore(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RecycleIdsRequest>,
) -> ApiResult<Json<RecycleMutationResult>> {
    Ok(Json(recycle_service::restore(&state, dto).await?))
}

/// `POST /api/recycle/delete`：批量彻底删除（不可恢复）。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RecycleIdsRequest>,
) -> ApiResult<Json<RecycleMutationResult>> {
    Ok(Json(recycle_service::delete(&state, dto).await?))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::schema::recycle::{
        RecycleIdsRequest, RecycleItem, RecycleList, RecycleMutationResult,
    };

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
