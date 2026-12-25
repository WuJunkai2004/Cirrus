use serde_json::{Value, json};

use crate::schema::auth::{AuthStatus, LoginRequest, LoginResult};
use crate::security::remote::Session;

/// 响应的键名与可空性锁死（旧 `json!` 形态，各字段样本值互不相同；
/// `session` 字段的形态在 `remote.rs` 里另有测试）。
#[test]
fn auth_status_shape_is_locked() {
    let status = AuthStatus {
        logged_in: true,
        account: Some("139****0001".to_string()),
        token_expire_time: Some(1_790_000_000_000),
        refresh_due: true,
        session: Session::local().info(),
    };
    let value = serde_json::to_value(&status).unwrap();
    assert_eq!(value.get("logged_in"), Some(&json!(true)));
    assert_eq!(value.get("account"), Some(&json!("139****0001")));
    assert_eq!(
        value.get("token_expire_time"),
        Some(&json!(1_790_000_000_000i64))
    );
    assert_eq!(value.get("refresh_due"), Some(&json!(true)));
    // session 键恒在、是对象（本机 = kind local / 名字 null / 根 /）。
    let session = value.get("session").expect("session 键恒在");
    assert_eq!(session.get("kind"), Some(&json!("local")));
    assert_eq!(session.get("name"), Some(&Value::Null));
    assert_eq!(session.get("root"), Some(&json!("/")));

    // 未登录：account / token_expire_time 发 null，但键恒在。
    let bare = AuthStatus {
        logged_in: false,
        account: None,
        token_expire_time: None,
        refresh_due: false,
        session: Session::owner_remote().info(),
    };
    let value = serde_json::to_value(&bare).unwrap();
    assert_eq!(value.get("account"), Some(&Value::Null));
    assert_eq!(value.get("token_expire_time"), Some(&Value::Null));
    assert_eq!(
        value.get("session").unwrap().get("kind"),
        Some(&json!("owner"))
    );
}

/// `POST /api/auth/login` 的响应形态锁死。
#[test]
fn login_result_shape_is_locked() {
    let result = LoginResult {
        ok: true,
        account: "139****0002".to_string(),
    };
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({"ok": true, "account": "139****0002"})
    );
}

/// 请求体形态锁死（后端能接受这个形态）。
#[test]
fn login_dto_shape_is_locked() {
    let parsed: LoginRequest =
        serde_json::from_value(json!({"token": "Basic Zm9vOmJhcg=="})).expect("应可解析");
    assert_eq!(parsed.token, "Basic Zm9vOmJhcg==");
}
