//! 路由单一来源：一处 [`routes!`] 声明同时生成三样东西，三者永远一致——
//!
//! 1. axum `Router` 的 `/api` 路由注册（[`build`]）；
//! 2. [`crate::guard::required_access`] 的访问级别查表（[`lookup`]）；
//! 3. 接口契约的路由 → 类型登记（`collect_contract`，仅测试编译）。
//!
//! 以前这三处各写一份，新增 / 改动路由时容易漏改其中一处（router 注册了、
//! 权限表忘了加、契约漏登记）。现在只改下面的 [`routes!`] 调用。
//!
//! 声明形态：每条路由 = 一个路径组，组里逐条方法：
//!
//! ```ignore
//! routes! {
//!     "/api/files/list" {
//!         GET => files::list, access: Read, res: crate::schema::files::FileListResult;
//!     }
//!     "/api/system/settings" {
//!         GET => system::settings, access: Owner, res: crate::schema::system::SystemSettings;
//!         POST => system::update_settings, access: Owner,
//!             req: crate::schema::system::SystemSettingsRequest,
//!             res: crate::schema::system::SystemSettings;
//!     }
//! }
//! ```
//!
//! - `req:` / `res:` 可省：省略即「该方向不登记契约」（如二进制流、multipart）。
//! - 同路径多方法写进同一个组（生成单个 `MethodRouter`，不能再拆成两条 `.route`，
//!   否则 axum 会在运行时 panic「Overlapping method route」）。
//! - 动态段用 axum 语法 `{id}`；`lookup` 用 [`path_matches`] 做逐段模板匹配。

use std::sync::Arc;

use axum::Router;
use axum::http::Method;

use crate::api::{
    accounts, auth, dialog, downloads, events, files, gallery, media, recycle, remote, sync,
    sync_tasks, system, transfers, upload, webdav,
};
use crate::guard::Access;
use crate::state::AppState;

/// 把「一个方法 + 处理器」展开成 `MethodRouter` 上的链式调用。
macro_rules! method_apply {
    ($mr:expr, GET, $handler:expr) => {
        $mr.get($handler)
    };
    ($mr:expr, POST, $handler:expr) => {
        $mr.post($handler)
    };
    ($mr:expr, PUT, $handler:expr) => {
        $mr.put($handler)
    };
    ($mr:expr, DELETE, $handler:expr) => {
        $mr.delete($handler)
    };
}

/// 路由声明宏（展开见模块文档）。
macro_rules! routes {
    (
        $(
            $path:literal {
                $(
                    $method:ident => $handler:path,
                    access: $access:ident
                    $(, req: $req:ty)?
                    $(, res: $res:ty)?
                ;)*
            }
        )*
    ) => {
        /// 把全部 `/api` 路由挂到给定 `Router` 上。
        pub(crate) fn build(mut router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
            $(
                {
                    let mr = axum::routing::MethodRouter::new();
                    $(
                        let mr = method_apply!(mr, $method, $handler);
                    )*
                    router = router.route($path, mr);
                }
            )*
            router
        }

        /// 按 (方法, 路径模板) 顺序匹配访问级别；未命中 fail closed → [`Access::Owner`]。
        ///
        /// 调用方（[`crate::guard::required_access`]）已先行拦下非 `/api/` 路径。
        pub(crate) fn lookup(method: &Method, path: &str) -> Access {
            $(
                $(
                    if method_matches(stringify!($method), method) && path_matches($path, path) {
                        return Access::$access;
                    }
                )*
            )*
            Access::Owner
        }

        /// 契约登记（仅测试编译）：请求 / 响应类型连同它服务的路由。
        #[cfg(test)]
        pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
            $(
                $(
                    $(
                        c.request::<$req>(concat!(stringify!($method), " ", $path));
                    )?
                    $(
                        c.response::<$res>(concat!(stringify!($method), " ", $path));
                    )?
                )*
            )*
        }
    };
}

/// 声明式方法匹配：`GET` 同时认 `HEAD`（axum 的 `get` 路由自动处理 HEAD）。
fn method_matches(declared: &str, actual: &Method) -> bool {
    match declared {
        "GET" => *actual == Method::GET || *actual == Method::HEAD,
        "POST" => *actual == Method::POST,
        "PUT" => *actual == Method::PUT,
        "DELETE" => *actual == Method::DELETE,
        "PATCH" => *actual == Method::PATCH,
        "HEAD" => *actual == Method::HEAD,
        "OPTIONS" => *actual == Method::OPTIONS,
        _ => false,
    }
}

/// 路径模板匹配：按 `/` 分段，`{...}` 段匹配任意一个非空段（`{*...}` 匹配剩余）。
/// 段数必须相等（`{*...}` 除外，吞掉余下所有段）。
fn path_matches(template: &str, path: &str) -> bool {
    let mut tmpl = template.split('/');
    let mut real = path.split('/');
    loop {
        match (tmpl.next(), real.next()) {
            (None, None) => return true,
            (Some(t), Some(p)) => {
                if let Some(name) = t.strip_prefix("{*").and_then(|s| s.strip_suffix('}')) {
                    let _ = name;
                    return true;
                }
                if t.starts_with('{') && t.ends_with('}') {
                    if p.is_empty() {
                        return false;
                    }
                } else if t != p {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

routes! {
    // ---- 认证 ----
    "/api/auth/status" {
        GET => auth::status, access: Read, res: crate::schema::auth::AuthStatus;
    }
    "/api/auth/login" {
        POST => auth::login, access: Owner,
            req: crate::schema::auth::LoginRequest, res: crate::schema::auth::LoginResult;
    }
    "/api/auth/logout" {
        POST => auth::logout, access: Owner, res: crate::schema::base::OkResult;
    }
    // ---- 文件浏览与目录操作 ----
    "/api/files/list" {
        GET => files::list, access: Read, res: crate::schema::files::FileListResult;
    }
    "/api/files/download" {
        GET => files::download, access: Read, res: crate::schema::files::DownloadLink;
    }
    "/api/files/mkdir" {
        POST => files::mkdir, access: Write,
            req: crate::schema::files::PathRequest, res: crate::schema::base::OkResult;
    }
    "/api/files/rename" {
        POST => files::rename, access: Overwrite,
            req: crate::schema::files::RenameRequest, res: crate::schema::base::OkResult;
    }
    "/api/files/move" {
        POST => files::move_entries, access: Overwrite,
            req: crate::schema::files::MoveRequest, res: crate::schema::base::OkResult;
    }
    "/api/files/copy" {
        POST => files::copy, access: Overwrite,
            req: crate::schema::files::CopyRequest, res: crate::schema::base::OkResult;
    }
    "/api/files/delete" {
        POST => files::delete, access: Delete,
            req: crate::schema::files::DeleteRequest, res: crate::schema::base::OkResult;
    }
    // ---- 回收站 ----
    "/api/recycle" {
        GET => recycle::list, access: Delete, res: crate::schema::recycle::RecycleList;
    }
    "/api/recycle/restore" {
        POST => recycle::restore, access: Delete,
            req: crate::schema::recycle::RecycleIdsRequest, res: crate::schema::recycle::RecycleMutationResult;
    }
    "/api/recycle/delete" {
        POST => recycle::delete, access: Delete,
            req: crate::schema::recycle::RecycleIdsRequest, res: crate::schema::recycle::RecycleMutationResult;
    }
    // ---- 下载（浏览器保存）----
    "/api/downloads" {
        POST => downloads::create, access: Read,
            req: crate::schema::downloads::CreateDownloadRequest, res: crate::schema::base::TaskIdResult;
    }
    "/api/downloads/local" {
        POST => downloads::local, access: LocalOnly,
            req: crate::schema::downloads::LocalDownloadRequest, res: crate::schema::base::TaskIdResult;
    }
    "/api/downloads/{id}" {
        GET => downloads::serve, access: Read;
    }
    "/api/downloads/cancel" {
        POST => downloads::remove, access: Read,
            req: crate::schema::base::IdRequest, res: crate::schema::base::OkResult;
    }
    // ---- 上传 ----
    "/api/upload" {
        POST => upload::multipart, access: Write, res: crate::schema::base::TaskIdResult;
    }
    "/api/upload/begin" {
        POST => upload::begin, access: Write,
            req: crate::schema::upload::BeginUploadRequest, res: crate::schema::upload::BeginUploadResult;
    }
    "/api/upload/local" {
        POST => upload::local, access: LocalOnly,
            req: crate::schema::upload::LocalUploadRequest, res: crate::schema::base::TaskIdResult;
    }
    // ---- 传输任务与事件流 ----
    "/api/transfers" {
        GET => transfers::list, access: Read, res: crate::schema::transfers::TransferList;
    }
    "/api/transfers/cancel" {
        POST => transfers::cancel, access: Read,
            req: crate::schema::base::IdRequest, res: crate::schema::transfers::CancelResult;
    }
    "/api/events" {
        GET => events::sse, access: Read, res: crate::transfer::TransferView;
    }
    // ---- 同步（一次性预览 → 执行）----
    "/api/sync/plan" {
        POST => sync::plan, access: Owner,
            req: crate::schema::sync::SyncPlanRequest, res: crate::schema::sync::SyncPlan;
    }
    "/api/sync/execute" {
        POST => sync::execute, access: Owner,
            req: crate::schema::sync::SyncExecuteRequest, res: crate::schema::base::TaskIdResult;
    }
    // ---- 媒体 ----
    "/api/preview" {
        GET => media::preview, access: Read;
    }
    "/api/thumb" {
        GET => media::thumb, access: Read;
    }
    "/api/gallery" {
        GET => gallery::gallery, access: Read, res: crate::schema::gallery::GalleryResult;
    }
    // ---- 系统 ----
    "/api/system/info" {
        GET => system::info, access: Owner, res: crate::schema::system::SystemInfo;
    }
    "/api/system/settings" {
        GET => system::settings, access: Owner, res: crate::schema::system::SystemSettings;
        POST => system::update_settings, access: Owner,
            req: crate::schema::system::SystemSettingsRequest, res: crate::schema::system::SystemSettings;
    }
    "/api/system/open" {
        POST => system::open, access: LocalOnly, res: crate::schema::system::OpenResult;
    }
    "/api/system/quit" {
        POST => system::quit, access: Owner, res: crate::schema::base::OkResult;
    }
    "/api/system/clear-cache" {
        POST => system::clear_cache, access: Owner, res: crate::schema::base::OkResult;
    }
    "/api/system/remote" {
        GET => remote::get, access: Owner, res: crate::schema::remote::RemoteStatus;
        POST => remote::put, access: Owner,
            req: crate::schema::remote::RemoteSettingsRequest, res: crate::schema::remote::RemoteStatus;
    }
    "/api/system/webdav" {
        GET => webdav::get, access: Owner, res: crate::schema::webdav::WebdavStatus;
        POST => webdav::put, access: Owner,
            req: crate::schema::webdav::WebdavSettingsRequest, res: crate::schema::webdav::WebdavStatus;
    }
    "/api/system/accounts" {
        GET => accounts::list, access: Owner, res: crate::schema::accounts::AccountList;
        POST => accounts::create, access: Owner,
            req: crate::schema::accounts::AccountRequest, res: crate::schema::accounts::AccountView;
    }
    "/api/system/accounts/update" {
        POST => accounts::update, access: Owner,
            req: crate::schema::accounts::AccountUpdateRequest, res: crate::schema::accounts::AccountView;
    }
    "/api/system/accounts/delete" {
        POST => accounts::delete, access: Owner,
            req: crate::schema::base::IdRequest, res: crate::schema::base::OkResult;
    }
    // ---- 系统选择器（本机桌面）----
    "/api/dialog/pick" {
        POST => dialog::pick, access: LocalOnly,
            req: crate::schema::dialog::PickRequest, res: crate::schema::dialog::PickResult;
    }
    // ---- 同步任务（持久化 / 定时 / 监控）----
    "/api/sync/tasks" {
        GET => sync_tasks::handlers::list, access: Owner,
            res: crate::api::sync_tasks::handlers::SyncTaskList;
        POST => sync_tasks::handlers::create, access: Owner,
            req: crate::api::sync_tasks::model::SyncTaskDef,
            res: crate::api::sync_tasks::handlers::SyncTaskViewResult;
    }
    "/api/sync/tasks/update" {
        POST => sync_tasks::handlers::update, access: Owner,
            req: crate::api::sync_tasks::handlers::SyncTaskUpdateRequest,
            res: crate::api::sync_tasks::handlers::SyncTaskViewResult;
    }
    "/api/sync/tasks/delete" {
        POST => sync_tasks::handlers::remove, access: Owner,
            req: crate::schema::base::IdRequest, res: crate::schema::base::OkResult;
    }
    "/api/sync/tasks/run" {
        POST => sync_tasks::handlers::run_now, access: Owner,
            req: crate::schema::base::IdRequest, res: crate::schema::base::TaskIdResult;
    }
    "/api/sync/tasks/preview" {
        POST => sync_tasks::handlers::preview, access: Owner,
            req: crate::schema::base::IdRequest, res: crate::schema::sync::SyncPlan;
    }
    "/api/sync/tasks/execute" {
        POST => sync_tasks::handlers::execute, access: Owner,
            req: crate::api::sync_tasks::handlers::ExecuteRequest, res: crate::schema::base::TaskIdResult;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 模板匹配：字面段精确、`{id}` 吃掉一个非空段、段数必须一致。
    #[test]
    fn path_template_matching() {
        assert!(path_matches("/api/files/list", "/api/files/list"));
        assert!(!path_matches("/api/files/list", "/api/files/download"));
        assert!(path_matches("/api/downloads/{id}", "/api/downloads/abc"));
        assert!(!path_matches("/api/downloads/{id}", "/api/downloads"));
        assert!(!path_matches("/api/downloads/{id}", "/api/downloads/a/b"));
        assert!(path_matches(
            "/api/sync/tasks/{id}/run",
            "/api/sync/tasks/abc/run"
        ));
        assert!(!path_matches(
            "/api/sync/tasks/{id}/run",
            "/api/sync/tasks/abc/execute"
        ));
    }

    /// 方法匹配：GET 认 HEAD。
    #[test]
    fn method_matching() {
        assert!(method_matches("GET", &Method::GET));
        assert!(method_matches("GET", &Method::HEAD));
        assert!(!method_matches("POST", &Method::GET));
        assert!(method_matches("PUT", &Method::PUT));
        assert!(method_matches("DELETE", &Method::DELETE));
    }
}
