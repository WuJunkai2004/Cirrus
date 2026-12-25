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
#[path = "../../test/api/dialog.rs"]
mod tests;
