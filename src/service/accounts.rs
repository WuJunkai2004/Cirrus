//! `accounts` 域业务逻辑：账号的校验、持久化与即时生效（含 WebDAV 快照重建）。
//!
//! 账号是全局的（`AppSettings::accounts`）：既能登 WebDAV（挂在主服务 `/dav`），
//! 也能在远程会话里登网页（要有 `web` 权限）。名字 `admin` 保留给远程主人的固定
//! 用户名，新建 / 改名都拒绝。四个操作共用 [`apply`]，顺序固定「先构建、再落盘、
//! 后替换」，任何一步失败都不留半成品。
//!
//! 不依赖 axum；密码哈希经 [`crate::webdav::auth::hash_password`]（argon2）。

use std::sync::Arc;

use uuid::Uuid;

use crate::core::config::{self, Account, AppSettings, Permission};
use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::schema::accounts::{AccountList, AccountRequest, AccountView};
use crate::security::remote::OWNER_USERNAME;
use crate::webdav;

/// 账号条数上限。
const MAX_ACCOUNTS: usize = 64;

/// `GET /api/system/accounts`：全部账号。
pub async fn list(state: &Arc<AppState>) -> AccountList {
    let accounts = state.settings.read().unwrap().accounts.clone();
    AccountList {
        accounts: accounts.iter().map(AccountView::from).collect(),
    }
}

/// `POST /api/system/accounts`：新建账号。
pub async fn create(state: &Arc<AppState>, dto: AccountRequest) -> ApiResult<AccountView> {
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
    apply(state, next).await?;
    tracing::info!("已创建账号「{}」（根目录 {}）", account.name, account.root);
    Ok(AccountView::from(&account))
}

/// `PUT /api/system/accounts/{id}`：更新账号（省略的字段不改）。
pub async fn update(
    state: &Arc<AppState>,
    id: &str,
    dto: AccountRequest,
) -> ApiResult<AccountView> {
    let accounts = state.settings.read().unwrap().accounts.clone();
    let current = find_account(&accounts, id)?.clone();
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
    ensure_dav_survivor(dav_enabled(state), &next)?;
    apply(state, next).await?;
    tracing::info!("已更新账号「{}」（{}）", updated.name, updated.id);
    Ok(AccountView::from(&updated))
}

/// `DELETE /api/system/accounts/{id}`：删除账号。
pub async fn delete(state: &Arc<AppState>, id: &str) -> ApiResult<()> {
    let accounts = state.settings.read().unwrap().accounts.clone();
    let removed = find_account(&accounts, id)?.clone();
    let next: Vec<Account> = accounts.iter().filter(|a| a.id != id).cloned().collect();
    ensure_dav_survivor(dav_enabled(state), &next)?;
    apply(state, next).await?;
    tracing::info!("已删除账号「{}」", removed.name);
    Ok(())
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
/// 顺序排列。新名是四级 `read` / `write` / `overwrite` / `delete`；兼容旧名
/// （`dav-read` / `dav-write` / `web` / `web-upload` / `web-delete` / `web-manage`），
/// 折算规则与配置读入一致。
fn parse_permissions(raw: &[String]) -> Result<Vec<Permission>, ApiError> {
    if raw.is_empty() {
        return Err(ApiError::bad_request("至少选择一项权限"));
    }
    let mut parsed = Vec::with_capacity(raw.len());
    for name in raw {
        let permission = match name.as_str() {
            "read" | "dav-read" | "web" => Permission::Read,
            "write" | "web-upload" => Permission::Write,
            "overwrite" => Permission::Overwrite,
            "delete" | "dav-write" | "web-delete" | "web-manage" => Permission::Delete,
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
            // 缺省：只读。
            None => vec![Permission::Read],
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

#[cfg(test)]
#[path = "../../test/service/accounts.rs"]
mod tests;
