//! 业务逻辑层（service）。
//!
//! 各域一个子模块：把 `api`（HTTP 入口）与 `repository`（数据访问）之间的
//! 业务规则集中在这里——入参校验、路径权限（`Session::check_path`）、目录
//! 缓存失效、列表墓碑、领域 / DTO 映射。**不依赖 axum**：入参是 `AppState` +
//! `Session` + `schema` 里的请求类型，返回 `schema` 里的响应类型（文件 / SSE
//! 这类端点的产品本身就是响应，例外地返回响应描述或流）。
//!
//! 依赖方向：`api` → `service` → `repository` → `core::state` / cloud139。

pub mod accounts;
pub mod auth;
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
