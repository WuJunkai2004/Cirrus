use super::*;

fn settings(ips: &[&str], hosts: &[&str], enabled: bool) -> RemoteSettings {
    RemoteSettings {
        enabled,
        allowed_ips: ips.iter().map(|s| s.to_string()).collect(),
        allowed_hosts: hosts.iter().map(|s| s.to_string()).collect(),
        ..RemoteSettings::default()
    }
}

// ---- IP 白名单 ----

#[test]
fn loopback_always_passes_ip_gate() {
    let remote = settings(&[], &[], false);
    assert!(ip_gate_allows(&remote, IpAddr::from([127, 0, 0, 1])));
    assert!(ip_gate_allows(&remote, IpAddr::from([127, 0, 0, 1])));
}

#[test]
fn exact_ip_entries_match() {
    let remote = settings(&["203.0.113.7", "2001:db8::5"], &[], true);
    assert!(ip_allowed(&remote, IpAddr::from([203, 0, 113, 7])));
    assert!(!ip_allowed(&remote, IpAddr::from([203, 0, 113, 8])));
    assert!(ip_allowed(&remote, "2001:db8::5".parse().unwrap()));
    assert!(!ip_allowed(&remote, "2001:db8::6".parse().unwrap()));
}

#[test]
fn cidr_entries_match_both_families() {
    let remote = settings(&["198.51.100.0/24", "2001:db8::/32"], &[], true);
    assert!(ip_allowed(&remote, IpAddr::from([198, 51, 100, 42])));
    assert!(ip_allowed(&remote, IpAddr::from([198, 51, 100, 0])));
    assert!(!ip_allowed(&remote, IpAddr::from([198, 51, 101, 1])));
    assert!(ip_allowed(&remote, "2001:db8:dead::1".parse().unwrap()));
    assert!(!ip_allowed(&remote, "2001:db9::1".parse().unwrap()));
}

#[test]
fn disabled_remote_rejects_all_external_ips() {
    let remote = settings(&["198.51.100.0/24"], &[], false);
    assert!(!ip_allowed(&remote, IpAddr::from([198, 51, 100, 42])));
    assert!(!ip_gate_allows(&remote, IpAddr::from([198, 51, 100, 42])));
}

#[test]
fn broken_entries_are_ignored_not_fatal() {
    let remote = settings(&["not-an-ip", "999.1.1.1", "203.0.113.9"], &[], true);
    assert!(ip_allowed(&remote, IpAddr::from([203, 0, 113, 9])));
    assert!(!ip_allowed(&remote, IpAddr::from([10, 0, 0, 1])));
}

// ---- 主机名条目校验 ----

#[test]
fn valid_hostname_rules() {
    assert!(valid_hostname("cirrus.example.com"));
    assert!(valid_hostname("a-b.example.com"));
    assert!(valid_hostname("127.0.0.1"));
    assert!(!valid_hostname(""));
    assert!(!valid_hostname("https://cirrus.example.com"));
    assert!(!valid_hostname("cirrus.example.com/"));
    assert!(!valid_hostname("cirrus.example.com:8443"));
    assert!(!valid_hostname("cirrus example.com"));
}

// ---- Basic 解析 ----

#[test]
fn parses_utf8_username() {
    let value =
        HeaderValue::from_str(&format!("Basic {}", STANDARD.encode("网关用户:secret"))).unwrap();
    assert_eq!(
        parse_basic(Some(&value)),
        Some(("网关用户".into(), "secret".into()))
    );
}

#[test]
fn rejects_malformed_authorization() {
    assert!(parse_basic(None).is_none());
    let bad = HeaderValue::from_static("Bearer xyz");
    assert!(parse_basic(Some(&bad)).is_none());
    let no_colon = HeaderValue::from_str(&format!("Basic {}", STANDARD.encode("secret"))).unwrap();
    assert!(parse_basic(Some(&no_colon)).is_none());
}

// ---- 认证全流程 ----

/// 全测试进程只跑一次 argon2（几十毫秒），各测试共享这份合法 PHC 串。
fn sample_hash() -> &'static str {
    static SAMPLE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SAMPLE.get_or_init(|| hash_password("secret").expect("hash_password"))
}

fn basic(user: &str, password: &str) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "Basic {}",
        STANDARD.encode(format!("{user}:{password}"))
    ))
    .expect("header")
}

async fn verify_with(hash: &'static str, header: Option<HeaderValue>) -> Result<Session, Response> {
    let gate = RemoteGate::new(
        &RemoteSettings {
            password_hash: hash.to_string(),
            ..RemoteSettings::default()
        },
        &[],
    );
    gate.authorize(header.as_ref(), IpAddr::from([203, 0, 113, 7]))
        .await
}

/// 主人登录 = 固定用户名 admin + 正确访问密码；其它用户名（大小写不同、带
/// 空白、非 ASCII、空用户名）即使密码正确也认证失败。
#[tokio::test]
async fn owner_login_requires_admin_username() {
    let session = verify_with(sample_hash(), Some(basic(OWNER_USERNAME, "secret")))
        .await
        .expect("admin + 正确访问密码应放行为主人");
    assert!(!session.is_account());
    assert!(session.is_remote());
    assert!(!session.scoped());
    assert!(session.has(Permission::Delete));
    assert_eq!(session.info().kind, SessionKind::Owner);
    for user in ["Admin", "ADMIN", "admin ", "网关用户", ""] {
        verify_with(sample_hash(), Some(basic(user, "secret")))
            .await
            .expect_err("非 admin 用户名 + 正确访问密码应拒绝");
    }
}

#[tokio::test]
async fn rejects_wrong_password_with_401() {
    let response = verify_with(sample_hash(), Some(basic(OWNER_USERNAME, "bad")))
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers().get(header::WWW_AUTHENTICATE),
        Some(&HeaderValue::from_static(WWW_AUTHENTICATE))
    );
}

#[tokio::test]
async fn rejects_missing_or_empty_hash() {
    verify_with("", Some(basic(OWNER_USERNAME, "secret")))
        .await
        .unwrap_err();
    verify_with("not-a-phc", Some(basic(OWNER_USERNAME, "secret")))
        .await
        .unwrap_err();
}

/// 达到失败上限后即使凭据正确也返回 429。
#[tokio::test]
async fn blocks_after_limit_failures() {
    let gate = RemoteGate::new(
        &RemoteSettings {
            password_hash: sample_hash().to_string(),
            ..RemoteSettings::default()
        },
        &[],
    );
    let peer = IpAddr::from([203, 0, 113, 8]);
    for _ in 0..FAILURE_LIMIT {
        // 错密码走完整 argon2 路径也要计数；这里用缺失头（快路径）灌满失败表。
        gate.authorize(None, peer).await.unwrap_err();
    }
    let response = gate
        .authorize(Some(&basic(OWNER_USERNAME, "secret")), peer)
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}

/// 密码变更后凭据缓存被清空：旧密码不能靠缓存继续通过。
#[tokio::test]
async fn password_change_invalidates_cache() {
    let gate = RemoteGate::new(
        &RemoteSettings {
            password_hash: sample_hash().to_string(),
            ..RemoteSettings::default()
        },
        &[],
    );
    gate.authorize(
        Some(&basic(OWNER_USERNAME, "secret")),
        IpAddr::from([203, 0, 113, 9]),
    )
    .await
    .expect("首次校验通过");
    gate.replace(
        RemoteSettings {
            password_hash: hash_password("new-secret").expect("hash"),
            ..RemoteSettings::default()
        },
        Vec::new(),
    );
    gate.authorize(
        Some(&basic(OWNER_USERNAME, "secret")),
        IpAddr::from([203, 0, 113, 9]),
    )
    .await
    .expect_err("旧密码应失效");
    gate.authorize(
        Some(&basic(OWNER_USERNAME, "new-secret")),
        IpAddr::from([203, 0, 113, 9]),
    )
    .await
    .expect("新密码应通过");
}

// ---- 账号登录 ----

fn account(
    id: &str,
    name: &str,
    password_hash: String,
    root: &str,
    permissions: &[Permission],
) -> Account {
    Account {
        id: id.into(),
        name: name.into(),
        password_hash,
        root: root.into(),
        permissions: permissions.to_vec(),
    }
}

/// 有 `web` 权限的账号：用户名 + 密码换回账号会话（范围 = 根文件夹、按权限
/// 受限）；同一凭据第二次走缓存，结果相同；用户名区分大小写。
#[tokio::test]
async fn account_with_web_logs_in_as_account() {
    let gate = RemoteGate::new(
        &RemoteSettings {
            password_hash: hash_password("owner-secret").expect("hash"),
            ..RemoteSettings::default()
        },
        &[account(
            "id001",
            "alice",
            hash_password("alice-secret").expect("hash"),
            "/相册",
            &[Permission::Read, Permission::Write],
        )],
    );
    let peer = IpAddr::from([203, 0, 113, 10]);
    let session = gate
        .authorize(Some(&basic("alice", "alice-secret")), peer)
        .await
        .expect("账号应放行");
    assert!(session.is_account());
    assert!(session.is_remote());
    assert_eq!(session.account_name(), Some("alice"));
    assert_eq!(session.root(), "/相册");
    assert!(session.scoped());
    assert!(session.has(Permission::Read));
    assert!(session.has(Permission::Write));
    assert!(!session.has(Permission::Delete));
    assert!(!session.has(Permission::Overwrite));
    assert_eq!(
        gate.authorize(Some(&basic("alice", "alice-secret")), peer)
            .await
            .unwrap(),
        session,
        "缓存命中应给同一个会话"
    );
    assert!(
        gate.authorize(Some(&basic("Alice", "alice-secret")), peer)
            .await
            .is_err(),
        "用户名区分大小写"
    );
    assert!(
        gate.authorize(Some(&basic("alice", "typo")), peer)
            .await
            .is_err(),
        "账号名 + 错密码不能过"
    );
}

/// 没有任何权限的账号登不了网页：密码对也 401（四级统一后凡有任一权限都能
/// 访问网页，只有空权限表才登不进来）。
#[tokio::test]
async fn account_without_any_permission_cannot_log_in() {
    let gate = RemoteGate::new(
        &RemoteSettings::default(),
        &[account(
            "id001",
            "nobody",
            hash_password("dav-secret").expect("hash"),
            "/",
            &[],
        )],
    );
    let response = gate
        .authorize(
            Some(&basic("nobody", "dav-secret")),
            IpAddr::from([203, 0, 113, 11]),
        )
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// 配置里已存在名叫 admin 的账号（保留名校验之前建的，不迁移）：admin +
/// 账号密码 → 账号会话（先账号）；admin + 访问密码 → 主人会话。两条凭据
/// 各有会话，互不挤占。
#[tokio::test]
async fn existing_admin_account_logs_in_as_account() {
    let gate = RemoteGate::new(
        &RemoteSettings {
            password_hash: hash_password("owner-secret").expect("hash"),
            ..RemoteSettings::default()
        },
        &[account(
            "id001",
            "admin",
            hash_password("acc-secret").expect("hash"),
            "/相册",
            &[Permission::Read],
        )],
    );
    let peer = IpAddr::from([203, 0, 113, 12]);
    let as_account = gate
        .authorize(Some(&basic("admin", "acc-secret")), peer)
        .await
        .expect("已有 admin 账号 + 账号密码应按账号身份放行");
    assert!(as_account.is_account());
    assert_eq!(as_account.account_name(), Some("admin"));
    assert_eq!(as_account.root(), "/相册");
    let as_owner = gate
        .authorize(Some(&basic("admin", "owner-secret")), peer)
        .await
        .expect("admin + 访问密码应按主人身份放行");
    assert!(!as_owner.is_account());
    assert!(as_owner.is_remote());
    assert_eq!(as_owner.root(), "/");
}

/// 访问密码必须配固定用户名 admin：拿别的用户名（哪怕正是一个账号的名字）
/// + 访问密码不再能当主人，一律 401。
#[tokio::test]
async fn owner_password_rejected_for_other_usernames() {
    let gate = RemoteGate::new(
        &RemoteSettings {
            password_hash: hash_password("owner-secret").expect("hash"),
            ..RemoteSettings::default()
        },
        &[account(
            "id001",
            "alice",
            hash_password("alice-secret").expect("hash"),
            "/相册",
            &[Permission::Read],
        )],
    );
    let peer = IpAddr::from([203, 0, 113, 12]);
    let response = gate
        .authorize(Some(&basic("alice", "owner-secret")), peer)
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// 账号表一变凭据缓存就清空：改了权限立即生效；被删掉的账号不能靠缓存继续通过。
#[tokio::test]
async fn account_change_invalidates_cache() {
    let alice_hash = hash_password("alice-secret").expect("hash");
    let gate = RemoteGate::new(
        &RemoteSettings::default(),
        &[account(
            "id001",
            "alice",
            alice_hash.clone(),
            "/相册",
            &[Permission::Read],
        )],
    );
    let peer = IpAddr::from([203, 0, 113, 13]);
    let header = basic("alice", "alice-secret");
    let first = gate.authorize(Some(&header), peer).await.unwrap();
    assert!(first.has(Permission::Read));
    assert!(!first.has(Permission::Delete));
    // 同一账号、同一密码，加了权限：缓存里的旧会话不能再放行。
    gate.replace(
        RemoteSettings::default(),
        vec![account(
            "id001",
            "alice",
            alice_hash,
            "/相册",
            &[Permission::Read, Permission::Delete],
        )],
    );
    let second = gate.authorize(Some(&header), peer).await.unwrap();
    assert!(second.has(Permission::Delete));
    // 删掉账号：凭据随即失效（没有主人密码时 401）。
    gate.replace(RemoteSettings::default(), Vec::new());
    assert_eq!(
        gate.authorize(Some(&header), peer)
            .await
            .unwrap_err()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

// ---- 根文件夹限定 ----

/// 根为 `/` 恒真；子目录根按段比较：子路径、自身（含尾斜杠、连续斜杠）算在内，
/// 根外、同前缀的兄弟目录、相对路径、含点段的路径都算出界。
#[test]
fn path_in_root_table() {
    assert!(path_in_root("/", "/"));
    assert!(path_in_root("/", "/手机图片/../相册"));
    let root = "/共享目录/demoUser";
    assert!(path_in_root(root, "/共享目录/demoUser"));
    assert!(path_in_root(root, "/共享目录/demoUser/"));
    assert!(path_in_root(root, "/共享目录/demoUser//子 目录/a.jpg"));
    assert!(!path_in_root(root, "/"));
    assert!(!path_in_root(root, "/共享目录"));
    assert!(!path_in_root(root, "/共享目录/demoUser2/x"));
    assert!(!path_in_root(root, "/共享目录/demoUser/../秘密"));
    assert!(!path_in_root(root, "/共享目录/demoUser/./x"));
    assert!(!path_in_root(root, "/共享目录/./demoUser/x"));
    assert!(!path_in_root(root, "共享目录/demoUser"));
    assert!(!path_in_root(root, ""));
    // 根文件夹自己带点段（手改坏的配置）：什么都匹配不上，只会更严。
    assert!(!path_in_root("/共享目录/../秘密", "/秘密/x"));
    assert!(!path_in_root("/共享目录/../秘密", "/共享目录/../秘密/x"));
}

/// `check_path`：本机 / 主人不检查；账号会话越界 403 `out_of_scope`、界内放行；
/// 根为 `/` 的账号不限定范围。
#[test]
fn check_path_enforces_scope_for_accounts_only() {
    Session::local().check_path("/随便/哪里").unwrap();
    Session::owner_remote().check_path("../..").unwrap();
    let scoped = |root: &str| {
        Session::account(&Account {
            root: root.into(),
            permissions: vec![Permission::Read],
            ..Account::default()
        })
    };
    scoped("/").check_path("/随便/哪里").unwrap();
    scoped("/相册").check_path("/相册/2024/a.jpg").unwrap();
    let err = scoped("/相册").check_path("/手机图片/a.jpg").unwrap_err();
    assert_eq!(err.status, StatusCode::FORBIDDEN);
    assert_eq!(err.code, "out_of_scope");
}

/// `session` 字段的线上形态锁死：本机 / 主人 = 全部权限、根 `/`、名字 null；
/// 账号给补齐隐含项之后的权限。
#[test]
fn session_info_shape_is_locked() {
    let local = Session::local().info();
    assert_eq!(
        serde_json::to_value(&local).unwrap(),
        serde_json::json!({
            "kind": "local",
            "name": null,
            "root": "/",
            "permissions": [
                "read",
                "write",
                "overwrite",
                "delete",
            ],
        })
    );
    assert_eq!(Session::owner_remote().info().kind, SessionKind::Owner);
    assert_eq!(Session::owner_remote().info().name, None);
    assert_eq!(Session::owner_remote().info().root, "/");

    let account_session = Session::account(&Account {
        name: "alice".into(),
        root: "/相册".into(),
        permissions: vec![Permission::Write],
        ..Account::default()
    })
    .info();
    assert_eq!(
        serde_json::to_value(&account_session).unwrap(),
        serde_json::json!({
            "kind": "account",
            "name": "alice",
            "root": "/相册",
            "permissions": ["read", "write"],
        })
    );
}

// ---- hash_password ----

#[test]
fn hash_password_rejects_empty() {
    assert!(hash_password("").is_err());
}

#[test]
fn hash_password_produces_argon2id_phc() {
    let phc = hash_password("secret").expect("hash");
    assert!(phc.starts_with("$argon2id$"), "意外的前缀：{phc}");
}
