//! `accounts` 域的接口形态（请求 / 响应）。

use serde::{Deserialize, Serialize};

use crate::config::{self, Account, Permission};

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
