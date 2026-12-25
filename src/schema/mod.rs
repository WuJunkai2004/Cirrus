//! 接口形态（请求 / 响应 DTO）。
//!
//! 单一来源就是这里：契约（`contract.schema.json` / 前端 `contract.generated.ts`）
//! 由 schemars 从这些类型生成。**逻辑在 `crate::api`（HTTP 入口）与 `crate::service`（业务规则），类型定义在这里**。
//!
//! 少数「领域类型恰好被序列化进接口」的（`core::config::Permission`、`security::remote::SessionInfo`
//! / `SessionKind`、`core::transfer::TransferView` / `TransferKind` / `TransferStatus`）
//! 留在各自领域模块，契约直接引用它们——避免领域反向依赖 schema。`sync_tasks` 的类型
//! 定义在 `schema/sync_tasks.rs`，业务逻辑在 `service/sync_tasks/`。

pub mod accounts;
pub mod auth;
pub mod base;
pub mod dialog;
pub mod downloads;
pub mod files;
pub mod gallery;
pub mod media;
pub mod recycle;
pub mod remote;
pub mod sync;
pub mod sync_tasks;
pub mod system;
pub mod transfers;
pub mod upload;
pub mod webdav;
