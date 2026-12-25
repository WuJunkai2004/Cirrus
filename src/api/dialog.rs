//! 系统文件 / 文件夹选择器的 HTTP 入口（对话框逻辑在 [`crate::service::dialog`]）。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use crate::core::error::ApiResult;
use crate::core::state::AppState;
use crate::schema::dialog::{PickRequest, PickResult};
use crate::service::dialog as dialog_service;

/// `POST /api/dialog/pick`：`{kind: "files"|"folder", multiple?, dir?, title?}`
/// → `{paths: [...]}`；取消返回空数组。
pub async fn pick(
    State(_state): State<Arc<AppState>>,
    Json(dto): Json<PickRequest>,
) -> ApiResult<Json<PickResult>> {
    Ok(Json(dialog_service::pick(dto).await?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::schema::dialog::{PickRequest, PickResult};

    /// 响应形态锁死：`paths` 恒发（取消时空数组）。旧 `json!` 形态。
    #[test]
    fn pick_result_shape_is_locked() {
        let picked = PickResult {
            paths: vec!["C:\\照片\\a.jpg".to_string(), "C:\\照片\\b.jpg".to_string()],
        };
        assert_eq!(
            serde_json::to_value(&picked).unwrap(),
            json!({"paths": ["C:\\照片\\a.jpg", "C:\\照片\\b.jpg"]})
        );
        let cancelled = PickResult { paths: Vec::new() };
        assert_eq!(
            serde_json::to_value(&cancelled).unwrap(),
            json!({"paths": []})
        );
    }

    /// 请求体形态锁死：`kind` 是字符串（files / folder），其余字段可省略。
    #[test]
    fn pick_dto_parses() {
        let dto: PickRequest = serde_json::from_value(json!({
            "kind": "files",
            "multiple": true,
            "dir": "C:\\照片",
            "title": "选择照片",
        }))
        .expect("请求体应可解析");
        assert_eq!(dto.kind, "files");
        assert!(dto.multiple);
        assert_eq!(dto.dir.as_deref(), Some("C:\\照片"));
        assert_eq!(dto.title.as_deref(), Some("选择照片"));

        let bare: PickRequest =
            serde_json::from_value(json!({"kind": "folder"})).expect("最小请求体应可解析");
        assert_eq!(bare.kind, "folder");
        assert!(!bare.multiple, "multiple 缺省为 false");
        assert_eq!(bare.dir, None);
        assert_eq!(bare.title, None);
    }
}
