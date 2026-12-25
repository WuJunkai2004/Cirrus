//! `recycle` 域的数据访问：回收站列表、还原、彻底删除。
//!
//! 只做云端调用（经 [`AppState::blocking`]）；分页上限 / id 校验 / 缓存清理在
//! [`crate::service::recycle`]。

use std::sync::Arc;

use cloud139::trash::{TrashListOptions, TrashPage};

use crate::core::error::ApiResult;
use crate::core::state::AppState;

/// 拉回收站的一页（`cursor` 为空 = 第一页）。
pub async fn trash_page(
    state: &Arc<AppState>,
    limit: i32,
    cursor: Option<String>,
) -> ApiResult<TrashPage> {
    let client = state.client().await?;
    let mut options = TrashListOptions::default().with_page_size(limit);
    if let Some(cursor) = cursor {
        options = options.with_cursor(cursor);
    }
    let page = state
        .blocking(move || {
            tokio::runtime::Handle::current()
                .block_on(client.personal().list_trash_with_options(options))
        })
        .await??;
    Ok(page)
}

/// 批量还原到删除前的原位置。
pub async fn restore(state: &Arc<AppState>, ids: &[String]) -> ApiResult<()> {
    let client = state.client().await?;
    let ids = ids.to_vec();
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().restore_from_trash(&ids))
        })
        .await??;
    Ok(())
}

/// 批量彻底删除（不可恢复）。
pub async fn purge(state: &Arc<AppState>, ids: &[String]) -> ApiResult<()> {
    let client = state.client().await?;
    let ids = ids.to_vec();
    state
        .blocking(move || {
            tokio::runtime::Handle::current().block_on(client.personal().purge_from_trash(&ids))
        })
        .await??;
    Ok(())
}
