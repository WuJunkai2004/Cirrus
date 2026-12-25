use super::*;

fn account(
    id: &str,
    name: &str,
    password_hash: &str,
    root: &str,
    permissions: &[Permission],
) -> Account {
    Account {
        id: id.into(),
        name: name.into(),
        password_hash: password_hash.into(),
        root: root.into(),
        permissions: permissions.to_vec(),
    }
}

/// 账号按顶层 `[[accounts]]` 序列化（权限是 kebab-case 字符串），且能原样读回。
#[test]
fn accounts_roundtrip_toml() {
    let settings = AppSettings {
        webdav: WebdavSettings { enabled: true },
        accounts: vec![account(
            "ab12cd34",
            "alice",
            "$argon2id$hash",
            "/相册/旅行",
            &[Permission::Read, Permission::Write],
        )],
        ..AppSettings::default()
    };
    let text = toml::to_string_pretty(&settings).expect("序列化");
    assert!(text.contains("[[accounts]]"), "应序列化为数组表：{text}");
    assert!(text.contains("\"read\""), "权限应是 kebab-case：{text}");
    assert!(text.contains("\"write\""), "权限应是 kebab-case：{text}");
    assert!(
        !text.contains("webdav.users"),
        "账号不再挂在 [webdav] 下：{text}"
    );
    let back: AppSettings = toml::from_str(&text).expect("反序列化");
    assert_eq!(back.accounts, settings.accounts);
    assert_eq!(back.webdav, settings.webdav);
}

/// 权限字符串不认识：解析不能悄悄放行成别的权限——整个文件解析失败，
/// 走「备份后重置」而不是给账号一个错的权限表。
#[test]
fn unknown_permission_fails_to_parse() {
    let text = "[[accounts]]\nid = \"ab12cd34\"\nname = \"alice\"\npassword_hash = \"x\"\npermissions = [\"root\"]\n";
    assert!(toml::from_str::<AppSettings>(text).is_err());
}

/// 完整旧配置：顶层主账号折成一条根为 `/` 的账号，只读沿用（= 读 WebDAV），
/// id 是 8 位小写字母数字；独立监听时代的 `port` 读入即丢弃。
#[test]
fn legacy_owner_migrates_to_full_disk_account() {
    let text = r#"
port = 13900

[webdav]
enabled = true
port = 13980
read_only = true
username = "owner"
password_hash = "$argon2id$hash"
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    assert_eq!(settings.accounts.len(), 1);
    let user = &settings.accounts[0];
    assert_eq!(user.name, "owner");
    assert_eq!(user.password_hash, "$argon2id$hash");
    assert_eq!(user.root, "/");
    assert_eq!(user.permissions, [Permission::Read]);
    assert_eq!(user.id.len(), 8);
    assert!(
        user.id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    );
    assert!(settings.webdav.enabled);
}

/// 旧主账号不是只读：折算成完整四级（旧 WebDAV 读写含删除）。
#[test]
fn legacy_writable_owner_gets_all_levels() {
    let text = r#"
[webdav]
username = "owner"
password_hash = "$argon2id$hash"
read_only = false
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    assert_eq!(settings.accounts[0].permissions, ALL_PERMISSIONS.to_vec());
}

/// 旧版账号表 `[[webdav.users]]`：id / 名字 / 密码哈希 / 根目录原样，权限按
/// `read_only` 折算；`[webdav]` 段只剩 `enabled`。
#[test]
fn legacy_users_migrate_into_accounts() {
    let text = r#"
[webdav]
enabled = true

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = true

[[webdav.users]]
id = "ef56gh78"
name = "bob"
password_hash = "$argon2id$bob"
root = "/音乐"
read_only = false
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    assert!(settings.webdav.enabled);
    assert_eq!(settings.accounts.len(), 2);
    assert_eq!(
        settings.accounts[0],
        account(
            "ab12cd34",
            "alice",
            "$argon2id$alice",
            "/相册",
            &[Permission::Read]
        )
    );
    assert_eq!(
        settings.accounts[1],
        account(
            "ef56gh78",
            "bob",
            "$argon2id$bob",
            "/音乐",
            &ALL_PERMISSIONS
        )
    );
}

/// 新旧账号并存：旧表按顺序接在已有账号后面；主账号排在最后。
#[test]
fn legacy_users_append_after_existing_accounts() {
    let text = r#"
[webdav]
username = "owner"
password_hash = "$argon2id$owner"

[[accounts]]
id = "newacc01"
name = "carol"
password_hash = "$argon2id$carol"
root = "/"
permissions = ["web"]

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = false
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    let names: Vec<&str> = settings.accounts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["carol", "alice", "owner"]);
    assert_eq!(settings.accounts[0].permissions, [Permission::Read]);
    assert_eq!(settings.accounts[2].root, "/");
}

/// 旧字段为空：不添加账号。
#[test]
fn legacy_fields_empty_add_nothing() {
    let text = r#"
[webdav]
enabled = true
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    assert!(settings.accounts.is_empty());
    assert!(!has_legacy_keys(text));
}

/// 只填一半（缺 password_hash / 缺 username）：不迁移。
#[test]
fn legacy_half_filled_is_discarded() {
    let text = |username: &str, password_hash: &str| {
        format!(
            r#"
[webdav]
enabled = true
username = "{username}"
password_hash = "{password_hash}"
"#
        )
    };
    for (username, password_hash) in [("owner", ""), ("", "$argon2id$hash")] {
        let settings: AppSettings =
            toml::from_str(&text(username, password_hash)).expect("反序列化");
        assert!(
            settings.accounts.is_empty(),
            "{username:?} / {password_hash:?} 不应迁移出账号"
        );
    }
}

/// 旧用户名与已有账号大小写不敏感重名：不重复添加。
#[test]
fn legacy_owner_name_clash_is_skipped() {
    let text = r#"
[webdav]
username = "Alice"
password_hash = "$argon2id$hash"

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = false
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    assert_eq!(settings.accounts.len(), 1);
    assert_eq!(settings.accounts[0].password_hash, "$argon2id$alice");
}

/// 迁移结果序列化再读回完全一致（id 稳定、迁移幂等），
/// 且 `[webdav]` 表里不再有任何旧键、账号落在顶层 `[[accounts]]`。
#[test]
fn migrated_config_roundtrips_without_legacy_keys() {
    let text = r#"
[webdav]
enabled = true
read_only = true
username = "owner"
password_hash = "$argon2id$hash"
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    let rewritten = toml::to_string_pretty(&settings).expect("序列化");
    let back: AppSettings = toml::from_str(&rewritten).expect("再读回");
    assert_eq!(back, settings);
    // `[webdav]` 表只剩新字段（enabled），没有任何旧键。
    let value: toml::Value = toml::from_str(&rewritten).expect("解析");
    let table = value["webdav"].as_table().expect("表");
    let keys: Vec<&str> = table.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["enabled"]);
    assert!(
        rewritten.contains("[[accounts]]"),
        "账号应在顶层：{rewritten}"
    );
    // 旧键检测对新格式不再报警，对旧文本仍能识别。
    assert!(!has_legacy_keys(&rewritten));
    assert!(has_legacy_keys(text));
}

/// 折算出的 id 与已有账号不冲突。
#[test]
fn migrated_id_avoids_clash_with_existing_ids() {
    let text = r#"
[webdav]
username = "owner"
password_hash = "$argon2id$hash"

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = false
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    assert_eq!(settings.accounts.len(), 2);
    let ids: Vec<&str> = settings.accounts.iter().map(|a| a.id.as_str()).collect();
    assert!(ids.contains(&"ab12cd34"));
    assert_ne!(ids[0], ids[1]);
}

/// 旧账号表里的 id 撞上已有账号：给旧账号换一个 id，其余字段不动。
#[test]
fn legacy_user_with_clashing_id_gets_fresh_id() {
    let text = r#"
[[accounts]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/"

[[webdav.users]]
id = "ab12cd34"
name = "bob"
password_hash = "$argon2id$bob"
root = "/相册"
read_only = true
"#;
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    assert_eq!(settings.accounts.len(), 2);
    assert_eq!(settings.accounts[0].id, "ab12cd34");
    assert_eq!(settings.accounts[1].name, "bob");
    assert_ne!(settings.accounts[1].id, "ab12cd34");
}

/// `load_or_create_settings`：旧配置读入即迁移并立刻写回——文件里的旧键
/// 消失、折算出的 id 固定，再读一次结果不变。
#[test]
fn load_migrates_legacy_config_and_writes_it_back() {
    let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let text = r#"
[webdav]
enabled = true
read_only = true
username = "owner"
password_hash = "$argon2id$hash"
"#;
    std::fs::write(dir.join("config.toml"), text).expect("写旧配置");
    let settings = load_or_create_settings(&dir);
    assert_eq!(settings.accounts.len(), 1);
    assert_eq!(settings.accounts[0].name, "owner");
    // 写回后：旧键消失，再读一次结果不变（id 稳定）。
    let rewritten = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
    assert!(!has_legacy_keys(&rewritten));
    let again = load_or_create_settings(&dir);
    assert_eq!(again.accounts, settings.accounts);
    assert_eq!(again.webdav, settings.webdav);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `load_or_create_settings`：带 `port` / `public` 的旧配置读入——两个值
/// 被丢弃、`enabled` 与账号原样保留（只是挪到了顶层），写回后的文本不再有
/// 这两个键，再读一次结果不变（幂等）。
#[test]
fn load_drops_legacy_listen_keys_and_writes_back() {
    let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let text = r#"
[webdav]
enabled = true
port = 13980
public = true

[[webdav.users]]
id = "ab12cd34"
name = "alice"
password_hash = "$argon2id$alice"
root = "/相册"
read_only = true
"#;
    std::fs::write(dir.join("config.toml"), text).expect("写旧配置");
    let settings = load_or_create_settings(&dir);
    // 值被丢弃，`enabled` 与账号原样。
    assert!(settings.webdav.enabled);
    assert_eq!(
        settings.accounts,
        [account(
            "ab12cd34",
            "alice",
            "$argon2id$alice",
            "/相册",
            &[Permission::Read]
        )]
    );
    // 写回后：旧键消失，再读一次结果不变。
    let rewritten = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
    assert!(
        !has_legacy_keys(&rewritten),
        "写回后不应再有旧键：{rewritten}"
    );
    assert!(!rewritten.contains("13980"), "端口不应写回：{rewritten}");
    let again = load_or_create_settings(&dir);
    assert_eq!(again.accounts, settings.accounts);
    assert_eq!(again.webdav, settings.webdav);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `load_or_create_settings`：新格式配置（无旧键）读入时不触发写回。
/// 可观察的证据：手写的注释原样保留（写回会重排并抹掉注释）。
#[test]
fn load_keeps_new_format_config_untouched() {
    let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let text = "# 手写的注释不应被抹掉\n\n[webdav]\nenabled = true\n\n[[accounts]]\nid = \"ab12cd34\"\nname = \"alice\"\npassword_hash = \"$argon2id$alice\"\nroot = \"/相册\"\npermissions = [\"dav-read\"]\n";
    std::fs::write(dir.join("config.toml"), text).expect("写新配置");
    let settings = load_or_create_settings(&dir);
    assert!(settings.webdav.enabled);
    assert_eq!(settings.accounts.len(), 1);
    assert_eq!(settings.accounts[0].permissions, [Permission::Read]);
    let after = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
    assert_eq!(after, text, "新格式配置不应被写回");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 补齐隐含项：删除 ⇒ 覆盖改 ⇒ 写 ⇒ 读；去重；按固定顺序输出。
#[test]
fn normalize_permissions_closes_implications_in_order() {
    assert_eq!(normalize_permissions(&[]), Vec::<Permission>::new());
    assert_eq!(
        normalize_permissions(&[Permission::Write]),
        [Permission::Read, Permission::Write]
    );
    assert_eq!(
        normalize_permissions(&[Permission::Overwrite]),
        [Permission::Read, Permission::Write, Permission::Overwrite]
    );
    assert_eq!(
        normalize_permissions(&[Permission::Delete]),
        ALL_PERMISSIONS.to_vec()
    );
    assert_eq!(
        normalize_permissions(&[Permission::Delete, Permission::Write]),
        ALL_PERMISSIONS.to_vec()
    );
    // 顺序只由 ALL_PERMISSIONS 决定，与输入顺序无关。
    let reversed: Vec<Permission> = ALL_PERMISSIONS.iter().rev().copied().collect();
    assert_eq!(normalize_permissions(&reversed), ALL_PERMISSIONS.to_vec());
}

/// 手改配置里没补齐的账号读入即补齐：只有「删除」（或旧名 web-manage）的权限表，
/// 进内存就是整条链——账号接口与会话判定直接受益；kebab-case 往返不丢。
#[test]
fn unclosed_permissions_close_on_deserialize() {
    let text = "[[accounts]]
id = \"ab12cd34\"
name = \"old\"
password_hash = \"$argon2id$h\"
root = \"/\"
permissions = [\"delete\"]
";
    let settings: AppSettings = toml::from_str(text).expect("反序列化");
    assert_eq!(settings.accounts[0].permissions, ALL_PERMISSIONS.to_vec());
    let written = toml::to_string_pretty(&settings).expect("序列化");
    assert!(written.contains("\"delete\""), "应含 delete：{written}");
    let back: AppSettings = toml::from_str(&written).expect("再读回");
    assert_eq!(back.accounts, settings.accounts);
    // 旧名 web-manage 读入折成同一套四级。
    let legacy = "[[accounts]]
id = \"ab12cd34\"
name = \"old\"
password_hash = \"$argon2id$h\"
root = \"/\"
permissions = [\"web-manage\"]
";
    let s2: AppSettings = toml::from_str(legacy).expect("反序列化");
    assert_eq!(s2.accounts[0].permissions, ALL_PERMISSIONS.to_vec());
}

/// 读取侧不依赖权限表是否补齐：`has` 沿隐含链认整条。
#[test]
fn account_accessors_tolerate_unclosed_permissions() {
    // 只有「写」：能读、能写，不能覆盖改 / 删除。
    let a = account("id", "n", "h", "/", &[Permission::Write]);
    assert!(a.dav_readable());
    assert!(a.dav_writable());
    assert!(a.web());
    assert!(!a.has(Permission::Overwrite));
    assert!(!a.has(Permission::Delete));
    // 只有「删除」：整条链都具备。
    let legacy = account("id", "n", "h", "/", &[Permission::Delete]);
    assert!(legacy.has(Permission::Read));
    assert!(legacy.has(Permission::Write));
    assert!(legacy.has(Permission::Overwrite));
    assert!(legacy.has(Permission::Delete));
    assert!(legacy.web());
    // 只有「读」：能浏览，不能写。
    let b = account("id", "n", "h", "/", &[Permission::Read]);
    assert!(b.web());
    assert!(b.dav_readable());
    assert!(!b.dav_writable());
}

/// `load_or_create_settings`：旧版 `[remote]` 的 `listen` 键读入即折算并
/// 写回——两道开关合成一道，只有「启用 + 公网」折算成开启；白名单与
/// 密码哈希逐字保留（哪怕折算成关闭也不丢）；写回后的文本不再有
/// `listen`，再读一次结果不变（幂等）。不认识的 `listen` 值按 loopback
/// 处理、解析不能失败——否则会走到「默认设置覆盖写回」，抹掉白名单
/// 与密码哈希。
#[test]
fn load_migrates_legacy_remote_listen_and_writes_back() {
    let legacy = |enabled: bool, listen: &str| {
        format!(
            "[remote]\nenabled = {enabled}\nlisten = \"{listen}\"\nallowed_ips = [\"203.0.113.7\"]\nallowed_hosts = [\"proxy.example.com\"]\npassword_hash = \"$argon2id$hash\"\n"
        )
    };
    let cases = [
        (legacy(true, "public"), true),
        (legacy(true, "loopback"), false),
        (legacy(false, "public"), false),
        // 手改坏掉的值：按 loopback 折算，解析不能失败。
        (legacy(true, "all"), false),
    ];
    for (text, expect_enabled) in cases {
        let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        std::fs::write(dir.join("config.toml"), &text).expect("写旧配置");
        let settings = load_or_create_settings(&dir);
        assert_eq!(settings.remote.enabled, expect_enabled, "配置：{text}");
        // 白名单与密码哈希逐字保留。
        assert_eq!(settings.remote.allowed_ips, ["203.0.113.7"]);
        assert_eq!(settings.remote.allowed_hosts, ["proxy.example.com"]);
        assert_eq!(settings.remote.password_hash, "$argon2id$hash");
        // 写回后文本里不应再有 listen。
        let rewritten = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
        assert!(
            !rewritten.contains("listen"),
            "写回后不应再有 listen：{rewritten}"
        );
        // 再读一次结果不变（幂等）。
        let again = load_or_create_settings(&dir);
        assert_eq!(again.remote, settings.remote);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 旧 `listen` 键的值连类型都不对（被手改成了数组 / 整数 / 布尔）：
/// 仍然解析成功、按关闭折算，白名单与密码哈希逐字保留——绝不能走到
/// 「解析失败 → 默认设置覆盖」那一步。
#[test]
fn load_tolerates_legacy_listen_of_wrong_type() {
    for bad in ["[]", "1", "true", "1.5"] {
        let text = format!(
            "[remote]\nenabled = true\nlisten = {bad}\nallowed_ips = [\"203.0.113.7\"]\nallowed_hosts = [\"proxy.example.com\"]\npassword_hash = \"$argon2id$hash\"\n"
        );
        let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        std::fs::write(dir.join("config.toml"), &text).expect("写旧配置");
        let settings = load_or_create_settings(&dir);
        assert!(!settings.remote.enabled, "listen = {bad} 应折算为关闭");
        assert_eq!(settings.remote.allowed_ips, ["203.0.113.7"]);
        assert_eq!(settings.remote.allowed_hosts, ["proxy.example.com"]);
        assert_eq!(settings.remote.password_hash, "$argon2id$hash");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 配置文件解析失败（类型不对）：原文件被改名备份、内容一字不差，
/// 随后写入的是默认设置；再读一次不再产生新的备份。
#[test]
fn broken_config_is_backed_up_before_defaults_are_written() {
    let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let text = "port = \"not-a-number\"\n[webdav]\nenabled = true\n";
    std::fs::write(dir.join("config.toml"), text).expect("写坏配置");
    let settings = load_or_create_settings(&dir);
    assert_eq!(settings.port, DEFAULT_PORT, "应回退到默认设置");
    // 原文件被挪到 config.toml.broken，内容一字不差。
    let backup = dir.join("config.toml.broken");
    assert_eq!(std::fs::read_to_string(&backup).expect("备份"), text);
    // 现在的 config.toml 是默认设置。
    let now = load_or_create_settings(&dir);
    assert_eq!(now.port, DEFAULT_PORT);
    assert!(
        !dir.join("config.toml.broken-1").exists(),
        "第二次不应再备份"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 新格式配置（`[remote]` 没有 `listen` 键）读入时不触发写回，
/// `enabled` 原样生效。
#[test]
fn load_keeps_new_format_remote_without_listen_untouched() {
    let dir = std::env::temp_dir().join(format!("cirrus-test-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let text = "# 手写的注释不应被抹掉\n\n[remote]\nenabled = true\nallowed_ips = [\"203.0.113.7\"]\nallowed_hosts = []\npassword_hash = \"$argon2id$hash\"\n";
    std::fs::write(dir.join("config.toml"), text).expect("写新配置");
    let settings = load_or_create_settings(&dir);
    assert!(settings.remote.enabled);
    assert_eq!(settings.remote.allowed_ips, ["203.0.113.7"]);
    let after = std::fs::read_to_string(dir.join("config.toml")).expect("读回");
    assert_eq!(after, text, "新格式配置不应被写回");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 有效监听地址：开启远程访问 = `0.0.0.0`（对外监听），关闭 = `127.0.0.1`。
#[test]
fn listen_host_follows_enabled_switch() {
    assert_eq!(
        RemoteSettings::default().listen_host().to_string(),
        "127.0.0.1"
    );
    let enabled = RemoteSettings {
        enabled: true,
        ..RemoteSettings::default()
    };
    assert_eq!(enabled.listen_host().to_string(), "0.0.0.0");
}
