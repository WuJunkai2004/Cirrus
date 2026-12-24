//! `media` 域的接口形态（请求 / 响应）。

use serde::Deserialize;

/// `/api/preview`、`/api/thumb` 的查询参数。
#[derive(Debug, Deserialize)]
pub struct MediaQuery {
    pub path: String,
}
