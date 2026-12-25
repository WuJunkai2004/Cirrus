use super::*;
use serde_json::json;

fn dto(
    enabled: bool,
    ips: &[&str],
    hosts: &[&str],
    password: Option<&str>,
) -> RemoteSettingsRequest {
    RemoteSettingsRequest {
        enabled,
        allowed_ips: ips.iter().map(|s| s.to_string()).collect(),
        allowed_hosts: hosts.iter().map(|s| s.to_string()).collect(),
        password: password.map(str::to_string),
    }
}

fn current() -> RemoteSettings {
    RemoteSettings {
        password_hash: "$argon2id$old".to_string(),
        ..RemoteSettings::default()
    }
}

// ---- build_settings 的每条校验规则 ----

#[test]
fn builds_valid_settings_and_normalizes_entries() {
    let next = build_settings(
        &current(),
        &dto(
            true,
            &[" 203.0.113.7 ", "", "198.51.100.0/24"],
            &[" Cirrus.Example.COM "],
            None,
        ),
        None,
    )
    .unwrap();
    assert!(next.enabled);
    assert_eq!(next.allowed_ips, ["203.0.113.7", "198.51.100.0/24"]);
    assert_eq!(next.allowed_hosts, ["cirrus.example.com"]);
    assert_eq!(next.password_hash, "$argon2id$old");
}

/// 请求体里多出来的旧字段 `listen`（两道开关时代的遗留）由 serde 忽略，
/// 解析照常成功。
#[test]
fn dto_ignores_extra_listen_field() {
    let dto: RemoteSettingsRequest = serde_json::from_str(
            r#"{"enabled": true, "listen": "public", "allowed_ips": ["10.0.0.1"], "allowed_hosts": [], "password": null}"#,
        )
        .expect("解析");
    assert!(dto.enabled);
    assert_eq!(dto.allowed_ips, ["10.0.0.1"]);
}

#[test]
fn password_rules() {
    // 省略 / null / 空串 = 不改。
    let next = build_settings(&current(), &dto(true, &["10.0.0.1"], &[], Some("")), None).unwrap();
    assert_eq!(next.password_hash, "$argon2id$old");
    // 非空 = 新密码（哈希由调用方传入）。
    let next = build_settings(
        &current(),
        &dto(true, &["10.0.0.1"], &[], None),
        Some("$argon2id$new"),
    )
    .unwrap();
    assert_eq!(next.password_hash, "$argon2id$new");
}

#[test]
fn rejects_invalid_ip_entries() {
    for bad in ["999.1.1.1", "10.0.0.0/33", "abc", "10.0.0.1/x"] {
        let err = build_settings(&current(), &dto(true, &[bad], &[], None), None).unwrap_err();
        assert!(
            err.message.contains("IP"),
            "条目 {bad} 应被拒绝，实际消息：{}",
            err.message
        );
    }
}

#[test]
fn rejects_invalid_host_entries() {
    for bad in [
        "https://x.example",
        "x.example:8443",
        "a b.example",
        "x.example/",
    ] {
        let err = build_settings(&current(), &dto(true, &[], &[bad], None), None).unwrap_err();
        assert!(
            err.message.contains("主机名"),
            "条目 {bad} 应被拒绝，实际消息：{}",
            err.message
        );
    }
}

#[test]
fn rejects_lists_beyond_capacity() {
    let ips: Vec<String> = (0..=MAX_LIST_ENTRIES)
        .map(|i| format!("10.0.0.{i}"))
        .collect();
    let dto = RemoteSettingsRequest {
        enabled: true,
        allowed_ips: ips,
        allowed_hosts: vec![],
        password: None,
    };
    let err = build_settings(&current(), &dto, None).unwrap_err();
    assert!(err.message.contains("IP"), "实际消息：{}", err.message);

    let hosts: Vec<String> = (0..=MAX_LIST_ENTRIES)
        .map(|i| format!("h{i}.example.com"))
        .collect();
    let dto = RemoteSettingsRequest {
        enabled: true,
        allowed_ips: vec![],
        allowed_hosts: hosts,
        password: None,
    };
    let err = build_settings(&current(), &dto, None).unwrap_err();
    assert!(err.message.contains("主机名"), "实际消息：{}", err.message);
}

/// 开启时的两条校验先密码后白名单：从未设置过密码（白名单也是空的），
/// 报的是密码这条。
#[test]
fn rejects_enable_without_password() {
    let fresh = RemoteSettings::default();
    let err = build_settings(&fresh, &dto(true, &[], &[], None), None).unwrap_err();
    assert!(err.message.contains("密码"), "实际消息：{}", err.message);
}

/// 「白名单全空被拒」开启即校验：有密码但白名单全空，开启被拒；
/// 有一项 IP 或域名即可。
#[test]
fn rejects_enable_without_whitelist() {
    let err = build_settings(&current(), &dto(true, &[], &[], None), None).unwrap_err();
    assert!(err.message.contains("白名单"), "实际消息：{}", err.message);
    build_settings(&current(), &dto(true, &["10.0.0.1"], &[], None), None).unwrap();
    build_settings(&current(), &dto(true, &[], &["a.example.com"], None), None).unwrap();
}

/// 关闭时不做这两条校验：什么都没填也能保存关闭状态。
#[test]
fn allows_disable_without_credentials() {
    let fresh = RemoteSettings::default();
    let next = build_settings(&fresh, &dto(false, &[], &[], None), None).unwrap();
    assert!(!next.enabled);
}

// ---- 响应体 ----

/// 响应体的键名锁死（旧 `json!` 形态，各字段样本值互不相同）。
#[test]
fn remote_status_shape_is_locked() {
    let status = RemoteStatus {
        enabled: true,
        allowed_ips: vec!["203.0.113.7".to_string()],
        allowed_hosts: vec!["cirrus.example.com".to_string()],
        password_set: false,
    };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        json!({
            "enabled": true,
            "allowed_ips": ["203.0.113.7"],
            "allowed_hosts": ["cirrus.example.com"],
            "password_set": false,
        })
    );
}

#[test]
fn json_exposes_password_set_only() {
    let value = serde_json::to_value(RemoteStatus::from(&current())).unwrap();
    assert_eq!(value["password_set"], json!(true));
    assert!(value.get("password_hash").is_none());
    let value = serde_json::to_value(RemoteStatus::from(&RemoteSettings::default())).unwrap();
    assert_eq!(value["password_set"], json!(false));
    // 两道开关合成一道后，响应体不再有 listen。
    assert!(value.get("listen").is_none());
}
