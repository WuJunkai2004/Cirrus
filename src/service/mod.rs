//! 业务逻辑层（service）。
//!
//! 各域一个子模块：把 `api`（HTTP 入口）与 `repository`（数据访问）之间的
//! 业务规则集中在这里——入参校验、路径权限（`Session::check_path`）、目录
//! 缓存失效、列表墓碑、领域 / DTO 映射。**不依赖 axum**：入参是 `AppState` +
//! `Session` + `schema` 里的请求类型，返回 `schema` 里的响应类型。
//!
//! 依赖方向：`api` → `service` → `repository` → `state` / cloud139。

pub mod auth;
pub mod files;
pub mod recycle;
pub mod transfers;
