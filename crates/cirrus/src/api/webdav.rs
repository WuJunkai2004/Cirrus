//! WebDAV 服务设置与登录账号的读写：校验、持久化、快照热替换。
//!
//! - `GET / PUT /api/system/webdav`：服务设置（账号列表原样保留）；
//! - `POST /api/system/webdav/users`、`PUT / DELETE /api/system/webdav/users/{id}`：
//!   登录账号（名字 + 密码 + 根文件夹 + 只读）的增删改。
//!
//! 服务挂在主服务的 `/dav` 路径下（没有独立监听）：生效 = 把一份
//! [`webdav::DavService`] 快照放进共享状态。顺序固定为「先构建新快照
//! （失败即拒绝，什么都不落盘）→ 落盘 → 替换快照」，保证失败时不留半成品。

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::config::{AppSettings, WebdavSettings, WebdavUser};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::webdav;

/// 账号数量上限：控制启动时构建的处理器数量，也防手滑把列表撑爆。
const MAX_WEBDAV_USERS: usize = 64;

/// `PUT /api/system/webdav` 的请求体。
///
/// 请求里多出来的旧字段（public / port / username / password / read_only）
/// 由 serde 忽略；账号一律走 `/api/system/webdav/users` 接口管理。
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct WebdavSettingsDto {
    pub enabled: bool,
}

/// `GET /api/system/webdav`：当前设置与运行状态。
pub async fn get(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    Ok(Json(snapshot_json(&state)))
}

/// `PUT /api/system/webdav`：更新设置并立即生效。
pub async fn put(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<WebdavSettingsDto>,
) -> ApiResult<Json<Value>> {
    let current = state.webdav_settings.read().unwrap().clone();
    // 构建与校验保持纯函数，便于单测。
    let next = build_settings(&current, &dto)?;

    // 先构建新快照：失败 → 400，此时什么都不落盘、状态不变。
    let next_service = if next.enabled {
        Some(Arc::new(
            webdav::DavService::new(&state, &next).map_err(ApiError::bad_request)?,
        ))
    } else {
        None
    };

    // 落盘（其他字段原样保留），失败时不做任何状态调整。
    // 读锁的克隆必须先绑定成局部变量：写进 replace_settings 的实参里，守卫会活到语句结束，
    // 和它内部的写锁自锁，之后所有读设置的请求全部挂起。
    let base = state.settings.read().unwrap().clone();
    state
        .replace_settings(AppSettings {
            webdav: next.clone(),
            ..base
        })
        .map_err(|e| ApiError::internal(format!("保存设置失败：{e}")))?;
    *state.webdav_settings.write().unwrap() = next.clone();

    // 替换服务快照：开启 = 新快照，关闭 = None。进行中的请求拿着旧快照继续处理完。
    *state.webdav.write().unwrap() = next_service;

    Ok(Json(snapshot_json(&state)))
}

/// 启动时按配置自动开启 WebDAV（挂在 `/dav`；构建失败只记录并保持关闭，
/// 不改配置，下次启动按 `enabled` 再试）。
pub fn autostart(state: Arc<AppState>) {
    let settings = state.webdav_settings.read().unwrap().clone();
    if !settings.enabled {
        return;
    }
    match webdav::DavService::new(&state, &settings) {
        Ok(service) => {
            *state.webdav.write().unwrap() = Some(Arc::new(service));
            tracing::info!("WebDAV 服务已随主服务开启（/dav）");
        }
        Err(reason) => {
            tracing::error!("WebDAV 服务开启失败：{reason}");
        }
    }
}

// ---------- 账号（增删改） ----------

/// 账号接口的请求体（POST 新建 / PUT 更新共用）。
///
/// 更新时省略 = 不改；`password` 省略 / null / 空串 = 不改密码，非空 = 换新密码。
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct WebdavUserDto {
    pub name: Option<String>,
    pub password: Option<String>,
    pub root: Option<String>,
    pub read_only: Option<bool>,
}

/// `POST /api/system/webdav/users`：新建账号，返回它的单项形态。
pub async fn create_user(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<WebdavUserDto>,
) -> ApiResult<Json<Value>> {
    let current = state.webdav_settings.read().unwrap().clone();
    let password = dto.password.as_deref().unwrap_or("");
    if password.is_empty() {
        return Err(ApiError::bad_request("密码不能为空"));
    }
    // 新密码先过 argon2；构建与校验保持纯函数，便于单测。
    let hash = webdav::auth::hash_password(password)
        .map_err(|e| ApiError::internal(format!("密码哈希失败：{e}")))?;
    let user = build_new_user(&current, &dto, &hash)?;
    let mut users = current.users.clone();
    users.push(user.clone());
    persist_users(&state, &current, users).await?;
    tracing::info!("WebDAV 账号已创建：{}（根目录 {}）", user.name, user.root);
    Ok(Json(user_json(&user)))
}

/// `PUT /api/system/webdav/users/{id}`：更新账号，省略的字段保持不变。
pub async fn update_user(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(dto): Json<WebdavUserDto>,
) -> ApiResult<Json<Value>> {
    let current = state.webdav_settings.read().unwrap().clone();
    let new_hash = match dto.password.as_deref() {
        Some(password) if !password.is_empty() => Some(
            webdav::auth::hash_password(password)
                .map_err(|e| ApiError::internal(format!("密码哈希失败：{e}")))?,
        ),
        _ => None,
    };
    let user = apply_user_update(&current, &id, &dto, new_hash.as_deref())?;
    let users = current
        .users
        .iter()
        .map(|old| {
            if old.id == id {
                user.clone()
            } else {
                old.clone()
            }
        })
        .collect();
    persist_users(&state, &current, users).await?;
    tracing::info!("WebDAV 账号已更新：{}（{}）", user.name, user.id);
    Ok(Json(user_json(&user)))
}

/// `DELETE /api/system/webdav/users/{id}`：删除账号。
pub async fn delete_user(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let current = state.webdav_settings.read().unwrap().clone();
    let removed = validate_delete(&current, &id)?;
    let users = current
        .users
        .iter()
        .filter(|u| u.id != id)
        .cloned()
        .collect();
    persist_users(&state, &current, users).await?;
    tracing::info!("WebDAV 账号已删除：{}（{}）", removed.name, id);
    Ok(Json(json!({ "ok": true })))
}

/// 删除账号的校验（纯函数）：找不到 id 返回 404；服务开启时不允许删掉
/// 最后一个账号（400），服务没开时可以删到 0 个。
fn validate_delete<'a>(current: &'a WebdavSettings, id: &str) -> Result<&'a WebdavUser, ApiError> {
    let removed = current
        .users
        .iter()
        .find(|u| u.id == id)
        .ok_or_else(|| ApiError::not_found("账号不存在"))?;
    if current.enabled && current.users.len() <= 1 {
        return Err(ApiError::bad_request("WebDAV 开启时至少保留一个账号"));
    }
    Ok(removed)
}

/// 账号增删改共用的落盘与生效：只替换 `webdav.users`，其余字段原样保留。
/// 服务当前开着（`state.webdav` 是 `Some`）才构建新快照并替换——同样先构建
/// （失败 → 500，不落盘，不留半成品）再落盘；没开着只保存，下次启动生效。
async fn persist_users(
    state: &Arc<AppState>,
    current: &WebdavSettings,
    users: Vec<WebdavUser>,
) -> Result<(), ApiError> {
    let next = WebdavSettings {
        users,
        ..current.clone()
    };
    if next.users == current.users {
        return Ok(());
    }
    // 先构建新快照（只有服务开着才需要）：失败 → 500，此时什么都不落盘。
    let next_service = if state.webdav.read().unwrap().is_some() {
        Some(Arc::new(
            webdav::DavService::new(state, &next).map_err(ApiError::internal)?,
        ))
    } else {
        None
    };
    // 落盘（其余顶层字段原样保留），失败时不做任何状态调整。
    // 读锁的克隆必须先绑定成局部变量：写进 replace_settings 的实参里，
    // 守卫会活到语句结束，和它内部的写锁自锁，之后所有读设置的请求全部挂起。
    let base = state.settings.read().unwrap().clone();
    state
        .replace_settings(AppSettings {
            webdav: next.clone(),
            ..base
        })
        .map_err(|e| ApiError::internal(format!("保存设置失败：{e}")))?;
    *state.webdav_settings.write().unwrap() = next.clone();
    // 只有服务当前开着才替换快照；没开着的服务不该被一次用户编辑拉起。
    if let Some(service) = next_service {
        *state.webdav.write().unwrap() = Some(service);
    }
    Ok(())
}

/// 校验登录名（纯函数）：trim 后非空、不含冒号、与所有账号
/// 大小写不敏感地唯一（`exclude` 是更新时排除的账号自身）。
fn validate_name(
    current: &WebdavSettings,
    raw: &str,
    exclude: Option<&str>,
) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("用户名不能为空"));
    }
    if name.contains(':') {
        return Err(ApiError::bad_request("用户名不能包含冒号"));
    }
    let lower = name.to_lowercase();
    let clash = current
        .users
        .iter()
        .any(|u| Some(u.id.as_str()) != exclude && u.name.to_lowercase() == lower);
    if clash {
        return Err(ApiError::bad_request("用户名已存在"));
    }
    Ok(name.to_string())
}

/// 归一化根目录（纯函数）：合并多余的 `/`、去掉末尾的 `/`，根本身保留 `/`。
/// 必须以 `/` 开头，段不能是 `.` / `..`——根目录必须是明确的文件夹路径，
/// 这也保证它拼进任何子路径都不会越出根目录。不校验它在云端是否存在
/// （用户从「选择云端文件夹」对话框里选）。
fn normalize_root(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('/') {
        return Err(ApiError::bad_request("根目录必须以 / 开头"));
    }
    let mut segments = Vec::new();
    for segment in trimmed.split('/') {
        match segment {
            "" => {}
            "." | ".." => return Err(ApiError::bad_request("根目录不能包含 . 或 .. 段")),
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return Ok("/".to_string());
    }
    Ok(format!("/{}", segments.join("/")))
}

/// 生成一个与现有账号不冲突的稳定 id（8 位小写字母数字）。
fn fresh_user_id(current: &WebdavSettings) -> String {
    loop {
        let candidate = Uuid::new_v4().simple().to_string()[..8].to_string();
        if current.users.iter().all(|u| u.id != candidate) {
            return candidate;
        }
    }
}

/// 校验并构建一个新账号（纯函数）。`password_hash` 是已哈希的密码。
fn build_new_user(
    current: &WebdavSettings,
    dto: &WebdavUserDto,
    password_hash: &str,
) -> Result<WebdavUser, ApiError> {
    if current.users.len() >= MAX_WEBDAV_USERS {
        return Err(ApiError::bad_request(format!(
            "账号最多 {MAX_WEBDAV_USERS} 个"
        )));
    }
    let name = validate_name(current, dto.name.as_deref().unwrap_or(""), None)?;
    let root = normalize_root(dto.root.as_deref().unwrap_or("/"))?;
    Ok(WebdavUser {
        id: fresh_user_id(current),
        name,
        password_hash: password_hash.to_string(),
        root,
        read_only: dto.read_only.unwrap_or(false),
    })
}

/// 校验并把更新应用到已有账号（纯函数）；省略的字段保持不变，
/// `new_password_hash` 为 `Some` 时换新密码。找不到 id 返回 404。
fn apply_user_update(
    current: &WebdavSettings,
    id: &str,
    dto: &WebdavUserDto,
    new_password_hash: Option<&str>,
) -> Result<WebdavUser, ApiError> {
    let old = current
        .users
        .iter()
        .find(|u| u.id == id)
        .ok_or_else(|| ApiError::not_found("账号不存在"))?;
    let name = match dto.name.as_deref() {
        Some(raw) => validate_name(current, raw, Some(id))?,
        None => old.name.clone(),
    };
    let root = match dto.root.as_deref() {
        Some(raw) => normalize_root(raw)?,
        None => old.root.clone(),
    };
    Ok(WebdavUser {
        id: old.id.clone(),
        name,
        password_hash: new_password_hash
            .map(str::to_string)
            .unwrap_or_else(|| old.password_hash.clone()),
        root,
        read_only: dto.read_only.unwrap_or(old.read_only),
    })
}

/// 根据请求体构建新设置（纯函数）。
///
/// 账号不归这个接口管：原样保留当前列表。请求里多出来的旧字段
/// （public / port）由 serde 忽略——WebDAV 已并入主服务 `/dav` 路径，
/// 没有独立监听了。校验失败返回 400，调用方保证此时不改动任何状态。
fn build_settings(
    current: &WebdavSettings,
    dto: &WebdavSettingsDto,
) -> Result<WebdavSettings, ApiError> {
    let next = WebdavSettings {
        enabled: dto.enabled,
        users: current.users.clone(),
    };
    // 不变量：开启服务 ⇒ 至少一个账号。
    if dto.enabled && !next.has_users() {
        return Err(ApiError::bad_request("开启服务需要先添加账号"));
    }
    Ok(next)
}

/// 当前设置与运行状态的响应体（GET / PUT 共用）。
///
/// `urls` = 服务开着时主服务端口上的 `/dav` 地址（远程访问开启时含各网卡
/// 的局域网地址）；关闭时空数组。
fn snapshot_json(state: &AppState) -> Value {
    let settings = state.webdav_settings.read().unwrap().clone();
    let urls = match &*state.webdav.read().unwrap() {
        Some(_) => webdav::urls(state.port, state.remote.snapshot().enabled),
        None => Vec::new(),
    };
    json!({
        "enabled": settings.enabled,
        "users": settings.users.iter().map(user_json).collect::<Vec<_>>(),
        "urls": urls,
    })
}

/// 单个账号的响应体（不外泄密码哈希，只给 `password_set`）。
fn user_json(user: &WebdavUser) -> Value {
    json!({
        "id": user.id,
        "name": user.name,
        "root": user.root,
        "read_only": user.read_only,
        "password_set": !user.password_hash.is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dto() -> WebdavSettingsDto {
        WebdavSettingsDto { enabled: true }
    }

    fn current() -> WebdavSettings {
        WebdavSettings {
            enabled: false,
            users: Vec::new(),
        }
    }

    /// 带一个账号（`alice`，id `subid001`，根 `/相册`）的当前设置（校验规则的测试基座）。
    fn current_with_user() -> WebdavSettings {
        WebdavSettings {
            users: vec![WebdavUser {
                id: "subid001".into(),
                name: "alice".into(),
                password_hash: "$argon2id$alice".into(),
                root: "/相册".into(),
                read_only: false,
            }],
            ..current()
        }
    }

    fn user_dto(
        name: Option<&str>,
        password: Option<&str>,
        root: Option<&str>,
        read_only: Option<bool>,
    ) -> WebdavUserDto {
        WebdavUserDto {
            name: name.map(str::to_string),
            password: password.map(str::to_string),
            root: root.map(str::to_string),
            read_only,
        }
    }

    // ---------- 服务设置（PUT 的纯函数部分） ----------

    #[test]
    fn builds_valid_settings() {
        let cur = current_with_user();
        let next = build_settings(&cur, &dto()).unwrap();
        assert!(next.enabled);
        // 账号不归这个接口管，原样保留。
        assert_eq!(next.users, cur.users);
    }

    /// 不变量：开启服务 ⇒ 至少一个账号。
    #[test]
    fn rejects_enable_without_users() {
        let err = build_settings(&current(), &dto()).unwrap_err();
        assert!(
            err.message.contains("开启服务需要先添加账号"),
            "实际消息：{}",
            err.message
        );
    }

    #[test]
    fn allows_enable_with_users() {
        let next = build_settings(&current_with_user(), &dto()).unwrap();
        assert!(next.enabled);
        assert_eq!(next.users.len(), 1);
    }

    /// 服务没开时不要求有账号。
    #[test]
    fn allows_disable_without_users() {
        let mut d = dto();
        d.enabled = false;
        let next = build_settings(&current(), &d).unwrap();
        assert!(!next.enabled);
        assert!(next.users.is_empty());
    }

    // ---------- 删除账号的不变量 ----------

    #[test]
    fn delete_rejects_unknown_id() {
        let err = validate_delete(&current_with_user(), "nonexist").unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
    }

    /// 服务开启时不允许删掉最后一个账号；还有别的账号时照常允许。
    #[test]
    fn delete_rejects_last_account_when_enabled() {
        let mut cur = current_with_user();
        cur.enabled = true;
        let err = validate_delete(&cur, "subid001").unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(
            err.message.contains("WebDAV 开启时至少保留一个账号"),
            "实际消息：{}",
            err.message
        );
        cur.users.push(WebdavUser {
            id: "subid002".into(),
            name: "bob".into(),
            password_hash: "h".into(),
            root: "/".into(),
            read_only: false,
        });
        assert!(validate_delete(&cur, "subid001").is_ok());
    }

    /// 服务没开时允许删到 0 个；id 不存在仍是 404。
    #[test]
    fn delete_allows_last_account_when_disabled() {
        let cur = current_with_user();
        assert!(validate_delete(&cur, "subid001").is_ok());
        let empty = current();
        assert!(validate_delete(&empty, "nonexist").is_err());
    }

    // ---------- 账号校验（纯函数） ----------

    #[test]
    fn creates_user_with_defaults() {
        // root / read_only 缺省：根为 `/`、可写。
        let cur = current_with_user();
        let user = build_new_user(
            &cur,
            &user_dto(Some(" bob "), Some("pw"), None, None),
            "$argon2id$pw",
        )
        .expect("新建");
        assert_eq!(user.name, "bob");
        assert_eq!(user.root, "/");
        assert!(!user.read_only);
        assert_eq!(user.password_hash, "$argon2id$pw");
        // id 是 8 位小写字母数字，且与现有 id 不同。
        assert_eq!(user.id.len(), 8);
        assert!(
            user.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
        assert_ne!(user.id, "subid001");
    }

    #[test]
    fn rejects_empty_or_colon_name() {
        let cur = current_with_user();
        for name in ["", "   "] {
            let err = build_new_user(&cur, &user_dto(Some(name), Some("pw"), None, None), "h")
                .unwrap_err();
            assert!(err.message.contains("用户名"), "实际消息：{}", err.message);
        }
        let err =
            build_new_user(&cur, &user_dto(Some("a:b"), Some("pw"), None, None), "h").unwrap_err();
        assert!(err.message.contains("冒号"), "实际消息：{}", err.message);
    }

    #[test]
    fn rejects_duplicate_name_case_insensitive() {
        let cur = current_with_user();
        for name in ["alice", "Alice", "ALICE"] {
            let err = build_new_user(&cur, &user_dto(Some(name), Some("pw"), None, None), "h")
                .unwrap_err();
            assert!(err.message.contains("已存在"), "实际消息：{}", err.message);
        }
    }

    #[test]
    fn update_allows_keeping_own_name() {
        let cur = current_with_user();
        let user = apply_user_update(
            &cur,
            "subid001",
            &user_dto(Some("Alice"), None, None, None),
            None,
        )
        .expect("改名只与自己比较");
        assert_eq!(user.name, "Alice");
    }

    #[test]
    fn update_rejects_name_clash_with_others() {
        let mut cur = current_with_user();
        cur.users.push(WebdavUser {
            id: "subid002".into(),
            name: "bob".into(),
            password_hash: "h".into(),
            root: "/".into(),
            read_only: false,
        });
        // alice 想改名为 Bob → 撞名。
        let err = apply_user_update(
            &cur,
            "subid001",
            &user_dto(Some("Bob"), None, None, None),
            None,
        )
        .unwrap_err();
        assert!(err.message.contains("已存在"), "实际消息：{}", err.message);
    }

    #[test]
    fn update_partial_fields_keep_rest() {
        let cur = current_with_user();
        // 只改只读：名字 / 根目录 / 密码哈希原样保留。
        let user = apply_user_update(
            &cur,
            "subid001",
            &user_dto(None, None, None, Some(true)),
            None,
        )
        .expect("更新");
        assert_eq!(user.name, "alice");
        assert_eq!(user.root, "/相册");
        assert_eq!(user.password_hash, "$argon2id$alice");
        assert!(user.read_only);
        // 换新密码：只动哈希。
        let user = apply_user_update(
            &cur,
            "subid001",
            &user_dto(None, Some("new-pass"), None, None),
            Some("$argon2id$new"),
        )
        .expect("更新");
        assert_eq!(user.password_hash, "$argon2id$new");
        assert_eq!(user.root, "/相册");
        // 空串密码 = 不改。
        let user = apply_user_update(
            &cur,
            "subid001",
            &user_dto(None, Some(""), None, None),
            None,
        )
        .expect("更新");
        assert_eq!(user.password_hash, "$argon2id$alice");
    }

    #[test]
    fn update_rejects_unknown_id() {
        let cur = current_with_user();
        let err = apply_user_update(
            &cur,
            "nonexist",
            &user_dto(Some("x"), None, None, None),
            None,
        )
        .unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn normalizes_root() {
        assert_eq!(normalize_root("/").unwrap(), "/");
        assert_eq!(normalize_root(" /相册 ").unwrap(), "/相册");
        assert_eq!(normalize_root("/相册/旅行/").unwrap(), "/相册/旅行");
        assert_eq!(normalize_root("//相册//旅行///").unwrap(), "/相册/旅行");
        // 非法输入。
        assert!(normalize_root("相册").is_err());
        assert!(normalize_root("").is_err());
        assert!(normalize_root("/a/../b").is_err());
        assert!(normalize_root("/a/./b").is_err());
    }

    #[test]
    fn rejects_user_over_limit() {
        let mut cur = current_with_user();
        while cur.users.len() < MAX_WEBDAV_USERS {
            let id = format!("id{:05}", cur.users.len());
            cur.users.push(WebdavUser {
                id,
                name: format!("u{}", cur.users.len()),
                password_hash: "h".into(),
                root: "/".into(),
                read_only: false,
            });
        }
        let err = build_new_user(&cur, &user_dto(Some("extra"), Some("pw"), None, None), "h")
            .unwrap_err();
        assert!(err.message.contains("64"), "实际消息：{}", err.message);
    }

    #[test]
    fn user_json_hides_hash() {
        let cur = current_with_user();
        let value = user_json(&cur.users[0]);
        let text = value.to_string();
        assert!(!text.contains("password_hash"), "不能外泄哈希：{text}");
        assert_eq!(value["id"], "subid001");
        assert_eq!(value["password_set"], true);
    }
}
