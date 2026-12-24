//! 数据访问层（repository）。
//!
//! 各域一个子模块，封装「真正把请求打到云端 / 读写本地」的底层调用——对
//! cloud139 的调用、`state.blocking` 的阻塞桥接、目录缓存与墓碑这类基础设施
//! 在这里落地；**不含**分页、权限判定、DTO 映射等业务规则（那些在 `service`）。
//!
//! 依赖方向：`api`（HTTP 入口）→ `service` → `repository` → `state` / cloud139。

pub mod files;
pub mod gallery;
pub mod media;
pub mod recycle;
