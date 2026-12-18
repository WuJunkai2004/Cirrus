//! WebDAV 设置与子用户的读写：校验、持久化、启停服务。
//!
//! - `GET / PUT /api/system/webdav`：服务设置（子用户列表原样保留）；
//! - `POST /api/system/webdav/users`、`PUT / DELETE /api/system/webdav/users/{id}`：
//!   子用户（名字 + 密码 + 根文件夹 + 只读）的增删改。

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

/// 子用户数量上限：控制启动时构建的处理器数量，也防手滑把列表撑爆。
const MAX_WEBDAV_USERS: usize = 64;

/// `PUT /api/system/webdav` 的请求体。
///
/// `password` 可省略：省略 / null / 空串 = 不改密码；非空 = 设置新密码。
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct WebdavSettingsDto {
    pub enabled: bool,
    pub public: bool,
    pub read_only: bool,
    /// 用宽类型接收，范围由 `build_settings` 校验：serde 层拒绝的话，错误是纯文本而不是统一的 JSON。
    pub port: i64,
    pub username: String,
    pub password: Option<String>,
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
    // 新密码先过 argon2（可能失败）；构建与校验保持纯函数，便于单测。
    let next = match dto.password.as_deref() {
        Some(password) if !password.is_empty() => {
            let hash = webdav::auth::hash_password(password)
                .map_err(|e| ApiError::internal(format!("密码哈希失败：{e}")))?;
            build_settings(&current, &dto, Some(&hash))?
        }
        _ => build_settings(&current, &dto, None)?,
    };

    // 先落盘（其他字段原样保留），失败时不做任何状态调整。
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

    // 按新设置调整监听。std 锁不能跨 await，先把实例 take 出来再决定停 / 起 / 保持。
    let running = state.webdav.lock().unwrap().take();
    if !next.enabled {
        if let Some(instance) = running {
            webdav::stop(instance).await;
            tracing::info!("WebDAV 服务已关闭");
        }
        *state.webdav_error.lock().unwrap() = None;
    } else if let Some(instance) = running {
        if need_restart(&current, &next) {
            webdav::stop(instance).await;
            start_and_store(&state, &next).await;
        } else {
            // 运行相关字段没变：放回实例，监听不中断。
            *state.webdav.lock().unwrap() = Some(instance);
            *state.webdav_error.lock().unwrap() = None;
        }
    } else {
        start_and_store(&state, &next).await;
    }

    Ok(Json(snapshot_json(&state)))
}

/// 启动时按配置自动开启 WebDAV（失败只记录，不影响主服务）。
pub async fn autostart(state: Arc<AppState>) {
    let settings = state.webdav_settings.read().unwrap().clone();
    if !settings.enabled {
        return;
    }
    tracing::info!("WebDAV 服务随主服务启动");
    start_and_store(&state, &settings).await;
}

/// 启动 WebDAV 监听并把结果写入共享状态；失败只记录原因，不返回错误。
///
/// 设置此时已经落盘，下次启动会按 `enabled` 再次尝试。
async fn start_and_store(state: &Arc<AppState>, settings: &WebdavSettings) {
    match webdav::start(Arc::clone(state), settings).await {
        Ok(instance) => {
            *state.webdav.lock().unwrap() = Some(instance);
            *state.webdav_error.lock().unwrap() = None;
            tracing::info!("WebDAV 服务已启动（端口 {}）", settings.port);
        }
        Err(reason) => {
            *state.webdav.lock().unwrap() = None;
            *state.webdav_error.lock().unwrap() = Some(reason.clone());
            tracing::warn!("WebDAV 服务启动失败：{reason}");
        }
    }
}

// ---------- 子用户（增删改） ----------

/// 子用户接口的请求体（POST 新建 / PUT 更新共用）。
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

/// `POST /api/system/webdav/users`：新建子用户，返回它的单项形态。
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
    tracing::info!("WebDAV 子用户已创建：{}（根目录 {}）", user.name, user.root);
    Ok(Json(user_json(&user)))
}

/// `PUT /api/system/webdav/users/{id}`：更新子用户，省略的字段保持不变。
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
    tracing::info!("WebDAV 子用户已更新：{}（{}）", user.name, user.id);
    Ok(Json(user_json(&user)))
}

/// `DELETE /api/system/webdav/users/{id}`：删除子用户。
pub async fn delete_user(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let current = state.webdav_settings.read().unwrap().clone();
    let removed = current.users.iter().find(|u| u.id == id);
    let Some(removed) = removed else {
        return Err(ApiError::not_found("子用户不存在"));
    };
    let users = current
        .users
        .iter()
        .filter(|u| u.id != id)
        .cloned()
        .collect();
    persist_users(&state, &current, users).await?;
    tracing::info!("WebDAV 子用户已删除：{}（{}）", removed.name, id);
    Ok(Json(json!({ "ok": true })))
}

/// 子用户增删改共用的落盘与生效：只替换 `webdav.users`，其余字段原样保留；
/// 列表确实变化且监听正在运行时重启它，没在运行就只保存（下次启动生效）。
async fn persist_users(
    state: &Arc<AppState>,
    current: &WebdavSettings,
    users: Vec<WebdavUser>,
) -> Result<(), ApiError> {
    let next = WebdavSettings {
        users,
        ..current.clone()
    };
    let changed = next.users != current.users;
    if changed {
        // 先落盘（其余顶层字段原样保留），失败时不做任何状态调整。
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
    }
    // 正在运行才重启：没在运行的服务不该被一次用户编辑拉起。
    // std 锁不能跨 await：先把实例 take 出来（守卫随之释放），再决定停 / 起。
    if changed {
        let running = state.webdav.lock().unwrap().take();
        if let Some(instance) = running {
            webdav::stop(instance).await;
            start_and_store(state, &next).await;
        }
    }
    Ok(())
}

/// 校验登录名（纯函数）：trim 后非空、不含冒号、与主账号及所有子用户
/// 大小写不敏感地唯一（`exclude` 是更新时排除的用户自身）。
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
    let clash = current.username.to_lowercase() == lower
        || current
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

/// 生成一个与现有子用户不冲突的稳定 id（8 位小写字母数字）。
fn fresh_user_id(current: &WebdavSettings) -> String {
    loop {
        let candidate = Uuid::new_v4().simple().to_string()[..8].to_string();
        if current.users.iter().all(|u| u.id != candidate) {
            return candidate;
        }
    }
}

/// 校验并构建一个新子用户（纯函数）。`password_hash` 是已哈希的密码。
fn build_new_user(
    current: &WebdavSettings,
    dto: &WebdavUserDto,
    password_hash: &str,
) -> Result<WebdavUser, ApiError> {
    if current.users.len() >= MAX_WEBDAV_USERS {
        return Err(ApiError::bad_request(format!(
            "子用户最多 {MAX_WEBDAV_USERS} 个"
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

/// 校验并把更新应用到已有子用户（纯函数）；省略的字段保持不变，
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
        .ok_or_else(|| ApiError::not_found("子用户不存在"))?;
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
/// `new_password_hash` 是本次显式提供的新密码的哈希；未提供时沿用当前哈希。
/// 校验失败返回 400，调用方保证此时不改动任何状态。
fn build_settings(
    current: &WebdavSettings,
    dto: &WebdavSettingsDto,
    new_password_hash: Option<&str>,
) -> Result<WebdavSettings, ApiError> {
    if !(1..=65535).contains(&dto.port) {
        return Err(ApiError::bad_request("端口必须在 1~65535 之间"));
    }
    let username = dto.username.trim();
    if username.contains(':') {
        return Err(ApiError::bad_request("用户名不能包含冒号"));
    }
    let password_hash = match new_password_hash {
        Some(hash) => hash.to_string(),
        None => current.password_hash.clone(),
    };
    let next = WebdavSettings {
        enabled: dto.enabled,
        public: dto.public,
        read_only: dto.read_only,
        port: dto.port as u16,
        username: username.to_string(),
        password_hash,
        // 子用户不归这个接口管：原样保留。
        users: current.users.clone(),
    };
    if dto.enabled && !next.has_credentials() {
        let missing = if next.username.is_empty() && next.password_hash.is_empty() {
            "用户名和密码"
        } else if next.username.is_empty() {
            "用户名"
        } else {
            "密码"
        };
        return Err(ApiError::bad_request(format!(
            "开启服务需要先设置{missing}"
        )));
    }
    Ok(next)
}

/// 运行中的监听是否需要重启才能应用新设置（纯函数）。
///
/// 只比较影响监听与认证的字段；`enabled` 的启停由调用方单独处理。
fn need_restart(old: &WebdavSettings, new: &WebdavSettings) -> bool {
    old.port != new.port
        || old.public != new.public
        || old.read_only != new.read_only
        || old.username != new.username
        || old.password_hash != new.password_hash
        // 任何用户变化（增 / 删 / 改名 / 改密码 / 改根目录 / 改只读）都要
        // 重启：处理器表与凭据表都随监听构建。
        || old.users != new.users
}

/// 当前设置与运行状态的响应体（GET / PUT 共用）。
fn snapshot_json(state: &AppState) -> Value {
    let settings = state.webdav_settings.read().unwrap().clone();
    let (running, urls) = match &*state.webdav.lock().unwrap() {
        Some(instance) => (true, webdav::urls(instance)),
        None => (false, Vec::new()),
    };
    let error = state.webdav_error.lock().unwrap().clone();
    json!({
        "enabled": settings.enabled,
        "public": settings.public,
        "read_only": settings.read_only,
        "port": settings.port,
        "username": settings.username,
        "password_set": !settings.password_hash.is_empty(),
        "users": settings.users.iter().map(user_json).collect::<Vec<_>>(),
        "running": running,
        "error": error,
        "urls": urls,
    })
}

/// 单个子用户的响应体（不外泄密码哈希，只给 `password_set`）。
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
    use crate::config;

    fn dto(username: &str, password: Option<&str>) -> WebdavSettingsDto {
        WebdavSettingsDto {
            enabled: true,
            public: false,
            read_only: false,
            port: i64::from(config::DEFAULT_WEBDAV_PORT),
            username: username.to_string(),
            password: password.map(str::to_string),
        }
    }

    fn current() -> WebdavSettings {
        WebdavSettings {
            enabled: false,
            public: false,
            read_only: false,
            port: config::DEFAULT_WEBDAV_PORT,
            username: String::new(),
            password_hash: String::new(),
            users: Vec::new(),
        }
    }

    /// 带一个子用户的当前设置（校验规则的测试基座）。
    fn current_with_user() -> WebdavSettings {
        WebdavSettings {
            username: "owner".into(),
            password_hash: "$argon2id$old".into(),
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

    #[test]
    fn builds_valid_settings_and_trims_username() {
        let mut cur = current();
        cur.password_hash = "$argon2id$old".to_string();
        let next = build_settings(&cur, &dto("  me  ", None), None).unwrap();
        assert_eq!(next.username, "me");
        assert_eq!(next.port, config::DEFAULT_WEBDAV_PORT);
        assert!(next.enabled);
        assert!(!next.public);
        assert!(!next.read_only);
        assert_eq!(next.password_hash, "$argon2id$old");
    }

    #[test]
    fn keeps_existing_hash_without_new_password() {
        let mut cur = current();
        cur.password_hash = "$argon2id$old".to_string();
        let next = build_settings(&cur, &dto("me", None), None).unwrap();
        assert_eq!(next.password_hash, "$argon2id$old");
        // 显式空串同样表示不改密码。
        let next = build_settings(&cur, &dto("me", Some("")), None).unwrap();
        assert_eq!(next.password_hash, "$argon2id$old");
    }

    #[test]
    fn accepts_new_password_hash() {
        // 新密码的真实哈希走 argon2（webdav::auth::hash_password），单测里直接传哈希值。
        let next = build_settings(&current(), &dto("me", None), Some("$argon2id$new")).unwrap();
        assert_eq!(next.password_hash, "$argon2id$new");
    }

    #[test]
    fn rejects_zero_port() {
        let mut d = dto("me", None);
        d.port = 0;
        let err = build_settings(&current(), &d, None).unwrap_err();
        assert!(err.message.contains("端口"), "实际消息：{}", err.message);
    }

    #[test]
    fn rejects_out_of_range_port() {
        for port in [-1, 70000] {
            let mut d = dto("me", None);
            d.port = port;
            let err = build_settings(&current(), &d, None).unwrap_err();
            assert!(err.message.contains("端口"), "实际消息：{}", err.message);
        }
    }

    #[test]
    fn rejects_username_with_colon() {
        let err = build_settings(&current(), &dto("a:b", None), None).unwrap_err();
        assert!(err.message.contains("冒号"), "实际消息：{}", err.message);
    }

    #[test]
    fn rejects_enable_without_credentials() {
        // 两者都缺。
        let err = build_settings(&current(), &dto("", None), None).unwrap_err();
        assert!(
            err.message.contains("用户名和密码"),
            "实际消息：{}",
            err.message
        );
        // 只缺用户名（密码已设置过）。
        let mut cur = current();
        cur.password_hash = "$argon2id$old".to_string();
        let err = build_settings(&cur, &dto("  ", None), None).unwrap_err();
        assert!(
            err.message.contains("用户名") && !err.message.contains("密码"),
            "实际消息：{}",
            err.message
        );
        // 只缺密码（本次也没提供新密码）。
        let err = build_settings(&current(), &dto("me", None), None).unwrap_err();
        assert!(
            err.message.contains("密码") && !err.message.contains("用户名"),
            "实际消息：{}",
            err.message
        );
    }

    #[test]
    fn allows_disable_without_credentials() {
        let mut d = dto("", None);
        d.enabled = false;
        let next = build_settings(&current(), &d, None).unwrap();
        assert!(!next.enabled);
        assert!(next.username.is_empty());
    }

    #[test]
    fn restarts_only_when_runtime_fields_change() {
        let old = WebdavSettings {
            enabled: true,
            public: false,
            read_only: false,
            port: 13980,
            username: "me".to_string(),
            password_hash: "h".to_string(),
            users: Vec::new(),
        };
        // 仅 enabled 变化：由调用方直接启停，不走重启判定。
        let mut new = old.clone();
        new.enabled = false;
        assert!(!need_restart(&old, &new));
        // 运行相关字段逐一变化：都需要重启。
        let mut new = old.clone();
        new.port = 13981;
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.public = true;
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.read_only = true;
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.username = "you".to_string();
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.password_hash = "h2".to_string();
        assert!(need_restart(&old, &new));
        // 完全相同：不重启。
        assert!(!need_restart(&old, &old));
    }

    /// users 的任何变化（增 / 删 / 改）都要重启；不变则不重启。
    #[test]
    fn restarts_on_any_user_change() {
        let old = current_with_user();
        // 无变化。
        assert!(!need_restart(&old, &old));
        // 新增一个子用户。
        let mut new = old.clone();
        new.users.push(WebdavUser {
            id: "subid002".into(),
            name: "bob".into(),
            password_hash: "$argon2id$bob".into(),
            root: "/".into(),
            read_only: true,
        });
        assert!(need_restart(&old, &new));
        // 删除。
        let mut new = old.clone();
        new.users.clear();
        assert!(need_restart(&old, &new));
        // 改根目录 / 改只读 / 改密码哈希。
        let mut new = old.clone();
        new.users[0].root = "/文档".into();
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.users[0].read_only = true;
        assert!(need_restart(&old, &new));
        let mut new = old.clone();
        new.users[0].password_hash = "$argon2id$new".into();
        assert!(need_restart(&old, &new));
        // 只改 id 也算 users 变化（处理器表按 id 建）。
        let mut new = old.clone();
        new.users[0].id = "otherid1".into();
        assert!(need_restart(&old, &new));
    }

    /// 现有 PUT 不感知 users：build_settings 原样保留子用户列表。
    #[test]
    fn settings_build_keeps_users() {
        let cur = current_with_user();
        let next = build_settings(&cur, &dto("me", None), None).unwrap();
        assert_eq!(next.users, cur.users);
    }

    // ---------- 子用户校验（纯函数） ----------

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
        // 与子用户撞名（大小写不同也算）。
        for name in ["alice", "Alice", "ALICE"] {
            let err = build_new_user(&cur, &user_dto(Some(name), Some("pw"), None, None), "h")
                .unwrap_err();
            assert!(err.message.contains("已存在"), "实际消息：{}", err.message);
        }
        // 与主账号撞名。
        let err = build_new_user(&cur, &user_dto(Some("Owner"), Some("pw"), None, None), "h")
            .unwrap_err();
        assert!(err.message.contains("已存在"), "实际消息：{}", err.message);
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
