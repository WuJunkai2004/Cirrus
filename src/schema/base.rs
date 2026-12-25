//! 跨域共用的接口形态（请求 / 响应体）。
//!
//! 这里的类型都进接口契约：汇总与生成见 `api::contract`（仅测试编译）。

use serde::{Deserialize, Serialize};

/// 以条目 id 定位的写操作（取消传输 / 取消下载 / 删除账号 / 运行同步任务等）的
/// 统一请求体：全站 RPC 把 id 放进 body，不再走路径参数。
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct IdRequest {
    /// 目标条目的 id（传输任务 id、账号 id、同步任务 id 等）。
    pub id: String,
}

/// 所有错误响应的统一形态（`{code, message}`，见 `crate::core::error::ApiError`）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ErrorBody {
    /// 业务错误码（如 `bad_request` / `forbidden` / `not_logged_in`）。
    pub code: &'static str,
    /// 面向用户的原因说明（全中文）。
    pub message: String,
}

/// `POST /api/system/quit`、`POST /api/system/clear-cache` 的响应。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct OkResult {
    pub ok: bool,
}

/// `POST /api/downloads`（登记浏览器保存的目录下发任务）的响应。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct TaskIdResult {
    /// 新建传输任务的 id，可凭它取流（`GET /api/downloads/{id}`）或取消。
    pub task_id: String,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// 两个共用响应体的形态锁死（各字段样本值互不相同）。
    #[test]
    fn ok_result_shape_is_locked() {
        assert_eq!(
            serde_json::to_value(OkResult { ok: true }).unwrap(),
            json!({"ok": true})
        );
    }

    #[test]
    fn task_id_result_shape_is_locked() {
        let result = TaskIdResult {
            task_id: "019876ea-1".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({"task_id": "019876ea-1"})
        );
    }
}
