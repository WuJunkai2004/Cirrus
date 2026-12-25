//! `transfers` 域的接口形态：传输任务列表与取消结果。

use serde::Serialize;

use crate::core::transfer::TransferView;

/// `GET /api/transfers` 的响应：任务快照数组（按创建时间升序）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct TransferList(pub Vec<TransferView>);

/// `DELETE /api/transfers/{id}` 对任务做了什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CancelStatus {
    /// 运行中的任务被取消。
    Cancelled,
    /// 已结束的任务从列表移除。
    Removed,
}

/// `DELETE /api/transfers/{id}` 的响应。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CancelResult {
    pub ok: bool,
    pub status: CancelStatus,
}
