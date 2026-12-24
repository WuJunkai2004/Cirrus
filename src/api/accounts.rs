//! 账号管理接口（`/api/system/accounts`）：校验、持久化与即时生效。
//!
//! 账号是全局的（`AppSettings::accounts`，见 [`crate::config::Account`]）：既能登
//! WebDAV（挂在主服务 `/dav`），也能在远程会话里登网页（要有 `web` 权限）。
//! 名字 `admin` 保留给远程主人的固定用户名，新建 / 改名都拒绝；配置里保留名
//! 出现之前就有的同名账号不迁移，照常按账号身份登录。
//!
//! - `GET  /api/system/accounts`：全部账号（不外泄密码哈希）；
//! - `POST /api/system/accounts`：新建（`root` 缺省 `/`，`permissions` 缺省
//!   `["dav-read"]`）；
//! - `PUT    /api/system/accounts/{id}`：更新（省略的字段不改）；
//! - `DELETE /api/system/accounts/{id}`：删除。
//!
//! 四个接口共用 [`apply`]，顺序固定「先构建、再落盘、后替换」，任何一步失败
//! 都不留半成品。这些接口由请求闸门保证只有本机 / 主人会话能到，handler 不再
//! 判身份。

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::dto;
use crate::config::{self, Account, AppSettings, Permission};
use crate::error::{ApiError, ApiResult};
use crate::remote::OWNER_USERNAME;
use crate::state::AppState;
use crate::webdav;

/// 账号条数上限。
const MAX_ACCOUNTS: usize = 64;

/// 账号的创建 / 更新请求体：省略的字段在更新时表示「不改」。
///
/// `permissions` 接成字符串数组自己解析：让 serde 的枚举反序列化直接拒绝会回
/// 422 纯文本，而不是统一的 `{code, message}`。
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AccountRequest {
    pub name: Option<String>,
    pub password: Option<String>,
    pub root: Option<String>,
    pub permissions: Option<Vec<String>>,
}

/// 单个账号的响应体：不外泄密码哈希，只回是否已设置；权限给补齐隐含项、
/// 按固定顺序排列之后的集合（兼容手改配置里没补齐的表）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AccountView {
    pub id: String,
    pub name: String,
    pub root: String,
    pub permissions: Vec<Permission>,
    pub password_set: bool,
}

impl From<&Account> for AccountView {
    fn from(account: &Account) -> Self {
        Self {
            id: account.id.clone(),
            name: account.name.clone(),
            root: account.root.clone(),
            permissions: config::normalize_permissions(&account.permissions),
            password_set: !account.password_hash.is_empty(),
        }
    }
}

/// `GET /api/system/accounts` 的响应：全部账号。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AccountList {
    pub accounts: Vec<AccountView>,
}

/// `GET /api/system/accounts`：全部账号。
pub async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<AccountList>> {
    let accounts = state.settings.read().unwrap().accounts.clone();
    Ok(Json(AccountList {
        accounts: accounts.iter().map(AccountView::from).collect(),
    }))
}

/// `POST /api/system/accounts`：新建账号。
pub async fn create(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<AccountRequest>,
) -> ApiResult<Json<AccountView>> {
    let accounts = state.settings.read().unwrap().accounts.clone();
    // 新建时密码必填；哈希失败是服务器侧问题（argon2 内部错误），不是请求的错。
    let password = dto.password.as_deref().unwrap_or("");
    if password.is_empty() {
        return Err(ApiError::bad_request("密码不能为空"));
    }
    let password_hash = webdav::auth::hash_password(password)
        .map_err(|e| ApiError::internal(format!("密码哈希失败：{e}")))?;
    // 构建与校验保持纯函数，便于单测；失败时状态不变。
    let account = build_new_account(&dto, &accounts, &password_hash)?;
    let mut next = accounts;
    next.push(account.clone());
    apply(&state, next).await?;
    tracing::info!("已创建账号「{}」（根目录 {}）", account.name, account.root);
    Ok(Json(AccountView::from(&account)))
}

/// `PUT /api/system/accounts/{id}`：更新账号（省略的字段不改）。
pub async fn update(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(dto): Json<AccountRequest>,
) -> ApiResult<Json<AccountView>> {
    let accounts = state.settings.read().unwrap().accounts.clone();
    let current = find_account(&accounts, &id)?.clone();
    // 新密码先过 argon2（可能失败）；省略 / null / 空串 = 不改。
    let password_hash = match dto.password.as_deref() {
        Some(password) if !password.is_empty() => Some(
            webdav::auth::hash_password(password)
                .map_err(|e| ApiError::internal(format!("密码哈希失败：{e}")))?,
        ),
        _ => None,
    };
    // 构建与校验保持纯函数，便于单测；失败时状态不变。
    let updated = build_updated_account(&dto, &current, &accounts, password_hash.as_deref())?;
    let next: Vec<Account> = accounts
        .iter()
        .map(|a| {
            if a.id == id {
                updated.clone()
            } else {
                a.clone()
            }
        })
        .collect();
    ensure_dav_survivor(dav_enabled(&state), &next)?;
    apply(&state, next).await?;
    tracing::info!("已更新账号「{}」（{}）", updated.name, updated.id);
    Ok(Json(AccountView::from(&updated)))
}

/// `DELETE /api/system/accounts/{id}`：删除账号。
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<dto::OkResult>> {
    let accounts = state.settings.read().unwrap().accounts.clone();
    let removed = find_account(&accounts, &id)?.clone();
    let next: Vec<Account> = accounts.iter().filter(|a| a.id != id).cloned().collect();
    ensure_dav_survivor(dav_enabled(&state), &next)?;
    apply(&state, next).await?;
    tracing::info!("已删除账号「{}」", removed.name);
    Ok(Json(dto::OkResult { ok: true }))
}

// ---------- 生效（四个接口共用） ----------

/// 落盘与生效：任何一步失败都不留半成品。
///
/// 1. WebDAV 服务开着（运行快照存在）时先构建新的服务快照；失败 → 500、
///    什么都不落盘。服务没开着只落盘，下次启动按 `enabled` 再试——
///    一次账号编辑不该把没开的服务拉起来。
/// 2. [`AppState::replace_settings`] 先落盘再更新内存，顺带刷新远程闸门里的
///    账号表并清空凭据缓存（改密码 / 改权限 / 删账号立即生效）。
/// 3. 把新快照放进 `state.webdav`：进行中的请求拿着旧快照处理完。
async fn apply(state: &Arc<AppState>, next_accounts: Vec<Account>) -> ApiResult<()> {
    let running = state.webdav.read().unwrap().is_some();
    let next_service = if running {
        Some(Arc::new(
            webdav::DavService::new(state, &next_accounts)
                .map_err(|e| ApiError::internal(format!("构建 WebDAV 服务快照失败：{e}")))?,
        ))
    } else {
        None
    };
    // 读锁的克隆必须先绑定成局部变量：写进 replace_settings 的实参里，守卫会
    // 活到语句结束，和它内部的写锁自锁，之后所有读设置的请求全部挂起。
    let base = state.settings.read().unwrap().clone();
    state
        .replace_settings(AppSettings {
            accounts: next_accounts,
            ..base
        })
        .map_err(|e| ApiError::internal(format!("保存设置失败：{e}")))?;
    if let Some(service) = next_service {
        *state.webdav.write().unwrap() = Some(service);
    }
    Ok(())
}

/// WebDAV 服务是否开启（看当前生效的设置开关）。
fn dav_enabled(state: &AppState) -> bool {
    state.webdav_settings.read().unwrap().enabled
}

// ---------- 校验与构建（纯函数，便于单测） ----------

/// 按 id 找账号，找不到 404「账号不存在」。
fn find_account<'a>(accounts: &'a [Account], id: &str) -> ApiResult<&'a Account> {
    accounts
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| ApiError::not_found("账号不存在"))
}

/// 校验用户名（纯函数）：trim 后非空、不含冒号、不占用远程主人的保留名
/// `admin`（大小写不敏感）、与其他账号大小写不敏感地唯一（`exclude_id` 排除
/// 自己，更新时用）。返回 trim 后的名字。
fn validate_name(
    raw: &str,
    accounts: &[Account],
    exclude_id: Option<&str>,
) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("用户名不能为空"));
    }
    if name.contains(':') {
        return Err(ApiError::bad_request("用户名不能包含冒号"));
    }
    // `admin` 是远程主人登录的固定用户名：账号占用它的话，「同名账号 + 相同
    // 密码」会在先账号后主人的认证顺序下把真正的主人挤成受限账号。保留名出现
    // 之前就在配置里的同名账号不迁移——它原样保存（名字没变）仍然放行，只是
    // 新建别的账号、或把别的账号改名成它、或把它改成大小写不同的变体都不行。
    let keeps_own_name = exclude_id.is_some_and(|id| {
        accounts
            .iter()
            .find(|a| a.id == id)
            .is_some_and(|a| a.name == name)
    });
    if !keeps_own_name && name.eq_ignore_ascii_case(OWNER_USERNAME) {
        return Err(ApiError::bad_request(
            "admin 是远程主人的保留用户名，不能用作账号名",
        ));
    }
    let taken = accounts.iter().any(|a| {
        exclude_id.is_none_or(|id| a.id != id) && a.name.to_lowercase() == name.to_lowercase()
    });
    if taken {
        return Err(ApiError::bad_request("用户名已存在"));
    }
    Ok(name.to_string())
}

/// 解析权限字符串数组（纯函数）：逐个匹配 kebab-case 名，空数组或含未知项都
/// 拒绝；通过后经 [`config::normalize_permissions`] 去重、补齐隐含项、按固定
/// 顺序排列。
fn parse_permissions(raw: &[String]) -> Result<Vec<Permission>, ApiError> {
    if raw.is_empty() {
        return Err(ApiError::bad_request("至少选择一项权限"));
    }
    let mut parsed = Vec::with_capacity(raw.len());
    for name in raw {
        let permission = match name.as_str() {
            "dav-read" => Permission::DavRead,
            "dav-write" => Permission::DavWrite,
            "web" => Permission::Web,
            "web-upload" => Permission::WebUpload,
            "web-delete" => Permission::WebDelete,
            "web-manage" => Permission::WebManage,
            _ => return Err(ApiError::bad_request("包含未知权限")),
        };
        parsed.push(permission);
    }
    Ok(config::normalize_permissions(&parsed))
}

/// 根据请求体构建新账号（纯函数）：`password_hash` 由调用方先哈希好传入
/// （纯函数不做 argon2）。校验失败返回 400，调用方保证此时不改动任何状态。
fn build_new_account(
    dto: &AccountRequest,
    accounts: &[Account],
    password_hash: &str,
) -> Result<Account, ApiError> {
    if accounts.len() >= MAX_ACCOUNTS {
        return Err(ApiError::bad_request(format!("账号最多 {MAX_ACCOUNTS} 个")));
    }
    Ok(Account {
        id: fresh_account_id(accounts),
        name: validate_name(dto.name.as_deref().unwrap_or(""), accounts, None)?,
        password_hash: password_hash.to_string(),
        root: normalize_root(dto.root.as_deref().unwrap_or("/"))?,
        permissions: match &dto.permissions {
            Some(raw) => parse_permissions(raw)?,
            // 缺省：只读 WebDAV。
            None => vec![Permission::DavRead],
        },
    })
}

/// 根据请求体构建更新后的账号（纯函数）：省略的字段沿用当前值；
/// `new_password_hash` 是本次显式提供的新密码的哈希，未提供时沿用当前哈希。
fn build_updated_account(
    dto: &AccountRequest,
    current: &Account,
    accounts: &[Account],
    new_password_hash: Option<&str>,
) -> Result<Account, ApiError> {
    Ok(Account {
        id: current.id.clone(),
        name: match dto.name.as_deref() {
            Some(raw) => validate_name(raw, accounts, Some(&current.id))?,
            None => current.name.clone(),
        },
        password_hash: new_password_hash
            .map(str::to_string)
            .unwrap_or_else(|| current.password_hash.clone()),
        root: match dto.root.as_deref() {
            Some(raw) => normalize_root(raw)?,
            None => current.root.clone(),
        },
        permissions: match &dto.permissions {
            Some(raw) => parse_permissions(raw)?,
            None => current.permissions.clone(),
        },
    })
}

/// WebDAV 服务开启时的不变量（纯函数）：账号表里必须至少有一个带 WebDAV
/// 权限的账号（[`Account::dav_readable`] 或 [`Account::dav_writable`]）——
/// Basic 认证是 `/dav` 唯一的防线。删账号 / 改权限后调用；服务没开着时不设限，
/// 可以删到 0 个、权限随便改。
fn ensure_dav_survivor(dav_enabled: bool, accounts: &[Account]) -> Result<(), ApiError> {
    if dav_enabled
        && !accounts
            .iter()
            .any(|a| a.dav_readable() || a.dav_writable())
    {
        return Err(ApiError::bad_request(
            "WebDAV 开启时至少保留一个 WebDAV 账号",
        ));
    }
    Ok(())
}

/// 生成一个与现有账号不冲突的稳定 id（8 位小写字母数字）。
/// 与 `config.rs` 的同名函数同款（那边是私有的）。
fn fresh_account_id(accounts: &[Account]) -> String {
    loop {
        let candidate = Uuid::new_v4().simple().to_string()[..8].to_string();
        if accounts.iter().all(|a| a.id != candidate) {
            return candidate;
        }
    }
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

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // GET /api/system/accounts：全部账号（AccountView 随列表嵌套进 $defs，方向沿用根）
    c.response::<AccountList>("GET /api/system/accounts");
    // POST /api/system/accounts：新建
    c.request::<AccountRequest>("POST /api/system/accounts");
    c.response::<AccountView>("POST /api/system/accounts");
    // PUT /api/system/accounts/{id}：更新（省略的字段不改）
    c.request::<AccountRequest>("PUT /api/system/accounts/{id}");
    c.response::<AccountView>("PUT /api/system/accounts/{id}");
    // DELETE /api/system/accounts/{id}
    c.response::<dto::OkResult>("DELETE /api/system/accounts/{id}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ALL_PERMISSIONS;
    use axum::http::StatusCode;
    use serde_json::json;

    /// 构造一个现成账号（根 `/`、给定的权限）。
    fn account(id: &str, name: &str, permissions: &[Permission]) -> Account {
        Account {
            id: id.into(),
            name: name.into(),
            password_hash: "$argon2id$hash".into(),
            root: "/".into(),
            permissions: permissions.to_vec(),
        }
    }

    /// 只有 name / password 的请求体。
    fn dto(name: Option<&str>, password: Option<&str>) -> AccountRequest {
        AccountRequest {
            name: name.map(str::to_string),
            password: password.map(str::to_string),
            root: None,
            permissions: None,
        }
    }

    /// 删掉指定 id 后的账号表。
    fn without(accounts: &[Account], id: &str) -> Vec<Account> {
        accounts.iter().filter(|a| a.id != id).cloned().collect()
    }

    // ---------- 新建 ----------

    /// 新建的缺省值：`root` = `/`、权限 = `["dav-read"]`、id 是 8 位小写字母数字；
    /// 显式给权限与根文件夹时归一化、补齐隐含项并按固定顺序排列。
    #[test]
    fn create_applies_defaults() {
        let created =
            build_new_account(&dto(Some("alice"), Some("secret")), &[], "$argon2id$h").unwrap();
        assert_eq!(created.name, "alice");
        assert_eq!(created.root, "/");
        assert_eq!(created.permissions, [Permission::DavRead]);
        assert_eq!(created.password_hash, "$argon2id$h");
        assert_eq!(created.id.len(), 8);
        assert!(
            created
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
        let explicit = AccountRequest {
            name: Some("bob".into()),
            password: Some("secret".into()),
            root: Some("/相册//旅行/".into()),
            permissions: Some(vec!["web-manage".into(), "dav-write".into()]),
        };
        let created = build_new_account(&explicit, &[], "$argon2id$h").unwrap();
        assert_eq!(created.root, "/相册/旅行");
        assert_eq!(
            created.permissions,
            [
                Permission::DavRead,
                Permission::DavWrite,
                Permission::Web,
                Permission::WebUpload,
                Permission::WebDelete,
                Permission::WebManage
            ]
        );
    }

    /// 用户名：空、只含空白、含冒号、与现有账号大小写不敏感重名都拒绝。
    #[test]
    fn create_rejects_invalid_names() {
        let accounts = [account("id000001", "alice", &[Permission::DavRead])];
        for bad in [None, Some(""), Some("   ")] {
            let err = build_new_account(&dto(bad, Some("secret")), &accounts, "h").unwrap_err();
            assert!(
                err.message.contains("用户名不能为空"),
                "{bad:?} 应被拒绝，实际消息：{}",
                err.message
            );
        }
        let err =
            build_new_account(&dto(Some("a:lice"), Some("secret")), &accounts, "h").unwrap_err();
        assert!(err.message.contains("用户名不能包含冒号"));
        let err =
            build_new_account(&dto(Some("  ALICE "), Some("secret")), &accounts, "h").unwrap_err();
        assert!(err.message.contains("用户名已存在"));
    }

    /// `admin` 保留给远程主人：新建与改名都拒绝（大小写不敏感，空白 trim 后判等）。
    #[test]
    fn admin_name_is_reserved() {
        for name in ["admin", "ADMIN", "Admin", "  admin "] {
            let err = build_new_account(&dto(Some(name), Some("secret")), &[], "h").unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST);
            assert!(
                err.message.contains("保留"),
                "{name:?} 应报保留名，实际消息：{}",
                err.message
            );
        }
        // 改名到 admin 同样被拒。
        let current = account("id000001", "alice", &[Permission::DavRead]);
        let accounts = vec![current.clone()];
        let err = build_updated_account(&dto(Some("ADMIN"), None), &current, &accounts, None)
            .unwrap_err();
        assert!(
            err.message.contains("保留"),
            "改名应报保留名，实际消息：{}",
            err.message
        );
    }

    /// 保留名出现之前就在配置里的 `admin` 账号不迁移：原样保存（名字不变）
    /// 放行；改成大小写不同的变体、别的账号占用它，仍然拒绝。
    #[test]
    fn existing_admin_account_keeps_its_name() {
        let legacy = account("id000002", "admin", &[Permission::Web]);
        let other = account("id000003", "bob", &[Permission::Web]);
        let accounts = vec![legacy.clone(), other.clone()];
        let kept = build_updated_account(&dto(Some("admin"), None), &legacy, &accounts, None)
            .expect("已有 admin 账号原样保存应放行");
        assert_eq!(kept.name, "admin");
        let err =
            build_updated_account(&dto(Some("Admin"), None), &legacy, &accounts, None).unwrap_err();
        assert!(
            err.message.contains("保留"),
            "改成大小写不同的变体应报保留名，实际消息：{}",
            err.message
        );
        let err =
            build_updated_account(&dto(Some("admin"), None), &other, &accounts, None).unwrap_err();
        assert!(
            err.message.contains("保留"),
            "别的账号改名成 admin 应报保留名，实际消息：{}",
            err.message
        );
    }

    /// 上限 64：第 65 个被拒。
    #[test]
    fn rejects_accounts_beyond_capacity() {
        let accounts: Vec<Account> = (0..MAX_ACCOUNTS)
            .map(|i| {
                account(
                    &format!("id{i:06}"),
                    &format!("user{i}"),
                    &[Permission::DavRead],
                )
            })
            .collect();
        let err =
            build_new_account(&dto(Some("extra"), Some("secret")), &accounts, "h").unwrap_err();
        assert!(
            err.message.contains("账号最多 64 个"),
            "实际消息：{}",
            err.message
        );
    }

    /// 新建时密码不能为空（含省略）。哈希本身在 handler 里做，这里只锁文案来源：
    /// `webdav::auth::hash_password("")` 的错误正是这条文案。
    #[test]
    fn empty_password_is_rejected() {
        assert_eq!(webdav::auth::hash_password("").unwrap_err(), "密码不能为空");
    }

    // ---------- 更新 ----------

    /// 省略的字段全部保持原值（含密码哈希与 id）。
    #[test]
    fn update_omitted_fields_keep_current_values() {
        let current = Account {
            id: "id000001".into(),
            name: "alice".into(),
            password_hash: "$argon2id$old".into(),
            root: "/相册".into(),
            permissions: vec![Permission::DavRead],
        };
        let accounts = vec![current.clone()];
        let updated = build_updated_account(&dto(None, None), &current, &accounts, None).unwrap();
        assert_eq!(updated, current);
    }

    /// 更新时与自己的名字大小写不同允许（排除自己）；与别人重名被拒。
    #[test]
    fn update_name_rules() {
        let current = account("id000001", "alice", &[Permission::DavRead]);
        let accounts = vec![
            current.clone(),
            account("id000002", "bob", &[Permission::Web]),
        ];
        let updated =
            build_updated_account(&dto(Some("  Alice "), None), &current, &accounts, None).unwrap();
        assert_eq!(updated.name, "Alice");
        let err =
            build_updated_account(&dto(Some("BOB"), None), &current, &accounts, None).unwrap_err();
        assert!(err.message.contains("用户名已存在"));
    }

    /// 更新时显式给新密码哈希则替换，省略（None）沿用。
    #[test]
    fn update_password_hash_follows_argument() {
        let current = account("id000001", "alice", &[Permission::DavRead]);
        let updated = build_updated_account(
            &dto(None, None),
            &current,
            std::slice::from_ref(&current),
            None,
        )
        .unwrap();
        assert_eq!(updated.password_hash, "$argon2id$hash");
        let updated = build_updated_account(
            &dto(None, None),
            &current,
            std::slice::from_ref(&current),
            Some("$argon2id$new"),
        )
        .unwrap();
        assert_eq!(updated.password_hash, "$argon2id$new");
    }

    /// 按 id 找不到：404「账号不存在」。
    #[test]
    fn unknown_id_is_not_found() {
        let accounts = [account("id000001", "alice", &[Permission::DavRead])];
        let err = find_account(&accounts, "zzzzzzzz").unwrap_err();
        assert_eq!(err.status, StatusCode::NOT_FOUND);
        assert!(err.message.contains("账号不存在"));
    }

    // ---------- 权限解析 ----------

    /// 未知字符串 400、空数组 400；去重、补齐隐含项、按固定顺序输出。
    #[test]
    fn permission_parsing_rules() {
        let err = parse_permissions(&["root".to_string()]).unwrap_err();
        assert!(
            err.message.contains("包含未知权限"),
            "实际消息：{}",
            err.message
        );
        let err = parse_permissions(&[]).unwrap_err();
        assert!(
            err.message.contains("至少选择一项权限"),
            "实际消息：{}",
            err.message
        );
        assert_eq!(
            parse_permissions(&[
                "web-manage".to_string(),
                "dav-write".to_string(),
                "web-upload".to_string(),
            ])
            .unwrap(),
            ALL_PERMISSIONS.to_vec()
        );
        assert_eq!(
            parse_permissions(&["dav-write".to_string(), "dav-write".to_string()]).unwrap(),
            [Permission::DavRead, Permission::DavWrite]
        );
    }

    // ---------- 根目录归一化 ----------

    #[test]
    fn normalizes_root() {
        assert_eq!(normalize_root("/").unwrap(), "/");
        assert_eq!(normalize_root("//").unwrap(), "/");
        assert_eq!(normalize_root("/相册/旅行").unwrap(), "/相册/旅行");
        assert_eq!(normalize_root("/相册//旅行/").unwrap(), "/相册/旅行");
        assert_eq!(normalize_root("  /相册  ").unwrap(), "/相册");
        assert!(normalize_root("相册").is_err());
        assert!(normalize_root("/相册/../秘密").is_err());
        assert!(normalize_root("/.").is_err());
        assert!(normalize_root("").is_err());
    }

    // ---------- WebDAV 不变量 ----------

    /// 服务开启时删掉最后一个带 WebDAV 权限的账号被拒；服务关闭时允许删到 0。
    #[test]
    fn delete_last_dav_account_follows_enabled_switch() {
        let accounts = [account("id000001", "davonly", &[Permission::DavRead])];
        let next = without(&accounts, "id000001");
        let err = ensure_dav_survivor(true, &next).unwrap_err();
        assert!(
            err.message
                .contains("WebDAV 开启时至少保留一个 WebDAV 账号"),
            "实际消息：{}",
            err.message
        );
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        ensure_dav_survivor(false, &next).unwrap();
    }

    /// 服务开启时把最后一个带 WebDAV 权限的账号改到只剩网页权限被拒；
    /// 还有别的 WebDAV 账号时允许。
    #[test]
    fn demoting_last_dav_account_follows_enabled_switch() {
        let accounts = [account(
            "id000001",
            "alice",
            &[Permission::DavRead, Permission::Web],
        )];
        let demoted = Account {
            permissions: vec![Permission::Web],
            ..accounts[0].clone()
        };
        assert!(ensure_dav_survivor(true, std::slice::from_ref(&demoted)).is_err());
        let other = account("id000002", "bob", &[Permission::DavRead]);
        assert!(ensure_dav_survivor(true, &[demoted, other]).is_ok());
    }

    /// 服务开启时删掉「只有网页权限」的账号（还留着 WebDAV 账号）允许。
    #[test]
    fn delete_web_only_account_is_allowed_while_enabled() {
        let dav = account("id000001", "davonly", &[Permission::DavRead]);
        let accounts = [
            dav.clone(),
            account("id000003", "webonly", &[Permission::Web]),
        ];
        assert!(ensure_dav_survivor(true, &without(&accounts, "id000003")).is_ok());
        assert!(ensure_dav_survivor(true, std::slice::from_ref(&dav)).is_ok());
    }

    // ---------- 响应体 ----------

    /// `AccountView`：权限是补齐后的集合，`password_set` 只报有无，
    /// 绝不出现 `password_hash`（键名锁死旧 `json!` 形态）。
    #[test]
    fn account_view_hides_password_hash() {
        let view = AccountView::from(&account("id000001", "alice", &[Permission::DavWrite]));
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            json!({
                "id": "id000001",
                "name": "alice",
                "root": "/",
                "permissions": ["dav-read", "dav-write"],
                "password_set": true,
            })
        );
        let empty_hash = Account {
            password_hash: String::new(),
            ..account("id000001", "alice", &[])
        };
        let value = serde_json::to_value(AccountView::from(&empty_hash)).unwrap();
        assert_eq!(value["password_set"], json!(false));
        assert!(value.get("password_hash").is_none());
    }

    /// 列表响应体的键名锁死。
    #[test]
    fn account_list_shape_is_locked() {
        let list = AccountList {
            accounts: vec![AccountView::from(&account(
                "id000002",
                "bob",
                &[Permission::Web],
            ))],
        };
        assert_eq!(
            serde_json::to_value(&list).unwrap(),
            json!({
                "accounts": [{
                    "id": "id000002",
                    "name": "bob",
                    "root": "/",
                    "permissions": ["web"],
                    "password_set": true,
                }]
            })
        );
    }
}
