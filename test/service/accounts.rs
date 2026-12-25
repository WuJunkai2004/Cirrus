use super::*;
use crate::core::config::ALL_PERMISSIONS;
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

/// 新建的缺省值：`root` = `/`、权限 = `["read"]`、id 是 8 位小写字母数字；
/// 显式给权限与根文件夹时归一化、补齐隐含项并按固定顺序排列。
#[test]
fn create_applies_defaults() {
    let created =
        build_new_account(&dto(Some("alice"), Some("secret")), &[], "$argon2id$h").unwrap();
    assert_eq!(created.name, "alice");
    assert_eq!(created.root, "/");
    assert_eq!(created.permissions, [Permission::Read]);
    assert_eq!(created.password_hash, "$argon2id$h");
    assert_eq!(created.id.len(), 8);
    assert!(
        created
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    );
    // 旧名 web-manage + dav-write 都折算成「删除」，补齐成整条四级。
    let explicit = AccountRequest {
        name: Some("bob".into()),
        password: Some("secret".into()),
        root: Some("/相册//旅行/".into()),
        permissions: Some(vec!["web-manage".into(), "dav-write".into()]),
    };
    let created = build_new_account(&explicit, &[], "$argon2id$h").unwrap();
    assert_eq!(created.root, "/相册/旅行");
    assert_eq!(created.permissions, ALL_PERMISSIONS.to_vec());
}

/// 用户名：空、只含空白、含冒号、与现有账号大小写不敏感重名都拒绝。
#[test]
fn create_rejects_invalid_names() {
    let accounts = [account("id000001", "alice", &[Permission::Read])];
    for bad in [None, Some(""), Some("   ")] {
        let err = build_new_account(&dto(bad, Some("secret")), &accounts, "h").unwrap_err();
        assert!(
            err.message.contains("用户名不能为空"),
            "{bad:?} 应被拒绝，实际消息：{}",
            err.message
        );
    }
    let err = build_new_account(&dto(Some("a:lice"), Some("secret")), &accounts, "h").unwrap_err();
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
    let current = account("id000001", "alice", &[Permission::Read]);
    let accounts = vec![current.clone()];
    let err =
        build_updated_account(&dto(Some("ADMIN"), None), &current, &accounts, None).unwrap_err();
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
    let legacy = account("id000002", "admin", &[Permission::Read]);
    let other = account("id000003", "bob", &[Permission::Read]);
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
                &[Permission::Read],
            )
        })
        .collect();
    let err = build_new_account(&dto(Some("extra"), Some("secret")), &accounts, "h").unwrap_err();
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
        permissions: vec![Permission::Read],
    };
    let accounts = vec![current.clone()];
    let updated = build_updated_account(&dto(None, None), &current, &accounts, None).unwrap();
    assert_eq!(updated, current);
}

/// 更新时与自己的名字大小写不同允许（排除自己）；与别人重名被拒。
#[test]
fn update_name_rules() {
    let current = account("id000001", "alice", &[Permission::Read]);
    let accounts = vec![
        current.clone(),
        account("id000002", "bob", &[Permission::Read]),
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
    let current = account("id000001", "alice", &[Permission::Read]);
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
    let accounts = [account("id000001", "alice", &[Permission::Read])];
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
        ALL_PERMISSIONS.to_vec()
    );
    // 新四级名同样认。
    assert_eq!(
        parse_permissions(&["write".to_string()]).unwrap(),
        [Permission::Read, Permission::Write]
    );
    assert_eq!(
        parse_permissions(&["overwrite".to_string()]).unwrap(),
        [Permission::Read, Permission::Write, Permission::Overwrite]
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
    let accounts = [account("id000001", "davonly", &[Permission::Read])];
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

/// 服务开启时把最后一个带 WebDAV 权限的账号改到没有任何权限（不再是 WebDAV
/// 账号）被拒；还有别的 WebDAV 账号时允许。
#[test]
fn demoting_last_dav_account_follows_enabled_switch() {
    let accounts = [account("id000001", "alice", &[Permission::Read])];
    let demoted = Account {
        permissions: vec![],
        ..accounts[0].clone()
    };
    assert!(ensure_dav_survivor(true, std::slice::from_ref(&demoted)).is_err());
    let other = account("id000002", "bob", &[Permission::Read]);
    assert!(ensure_dav_survivor(true, &[demoted, other]).is_ok());
}

/// 服务开启时删掉一个账号（还留着 WebDAV 账号）允许。
#[test]
fn delete_web_only_account_is_allowed_while_enabled() {
    let dav = account("id000001", "davonly", &[Permission::Read]);
    let accounts = [
        dav.clone(),
        account("id000003", "webonly", &[Permission::Read]),
    ];
    assert!(ensure_dav_survivor(true, &without(&accounts, "id000003")).is_ok());
    assert!(ensure_dav_survivor(true, std::slice::from_ref(&dav)).is_ok());
}

// ---------- 响应体 ----------

/// `AccountView`：权限是补齐后的集合，`password_set` 只报有无，
/// 绝不出现 `password_hash`（键名锁死旧 `json!` 形态）。
#[test]
fn account_view_hides_password_hash() {
    let view = AccountView::from(&account("id000001", "alice", &[Permission::Write]));
    assert_eq!(
        serde_json::to_value(&view).unwrap(),
        json!({
            "id": "id000001",
            "name": "alice",
            "root": "/",
            "permissions": ["read", "write"],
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
            &[Permission::Read],
        ))],
    };
    assert_eq!(
        serde_json::to_value(&list).unwrap(),
        json!({
            "accounts": [{
                "id": "id000002",
                "name": "bob",
                "root": "/",
                "permissions": ["read"],
                "password_set": true,
            }]
        })
    );
}
