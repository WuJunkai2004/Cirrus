use super::*;
use crate::core::config::Permission;
use serde_json::json;

fn dto(enabled: bool) -> WebdavSettingsRequest {
    WebdavSettingsRequest { enabled }
}

fn account(permissions: &[Permission]) -> Account {
    Account {
        id: "subid001".into(),
        name: "alice".into(),
        password_hash: "$argon2id$alice".into(),
        permissions: permissions.to_vec(),
        ..Account::default()
    }
}

// ---------- 服务设置（PUT 的纯函数部分） ----------

#[test]
fn builds_valid_settings() {
    let next = build_settings(&dto(true), &[account(&[Permission::Read])]).unwrap();
    assert!(next.enabled);
}

/// 不变量：开启服务 ⇒ 至少一个带任何权限的账号（四级统一后凡有任一权限都可登
/// WebDAV；空权限账号不算）。
#[test]
fn rejects_enable_without_dav_accounts() {
    let err = build_settings(&dto(true), &[]).unwrap_err();
    assert!(
        err.message.contains("开启服务需要先添加 WebDAV 账号"),
        "实际消息：{}",
        err.message
    );
    let no_perm = account(&[]);
    assert!(build_settings(&dto(true), std::slice::from_ref(&no_perm)).is_err());
}

/// 账号的权限表没补齐隐含项（手改的配置）也算带 WebDAV 权限。
#[test]
fn allows_enable_with_unclosed_dav_permission() {
    let next = build_settings(&dto(true), &[account(&[Permission::Write])]).unwrap();
    assert!(next.enabled);
}

/// 服务没开时不要求有账号。
#[test]
fn allows_disable_without_accounts() {
    let next = build_settings(&dto(false), &[]).unwrap();
    assert!(!next.enabled);
}

// ---------- 响应体 ----------

/// 响应体的键名锁死（旧 `json!` 形态）。
#[test]
fn webdav_status_shape_is_locked() {
    let status = WebdavStatus { enabled: true };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        json!({ "enabled": true })
    );
    let off = WebdavStatus { enabled: false };
    assert_eq!(
        serde_json::to_value(&off).unwrap(),
        json!({ "enabled": false })
    );
}
