//! 仅测试用的共享辅助函数。
//!
//! 经 `src/main.rs` 的 `#[cfg(test)] #[path = "../test/support.rs"] mod test_support;`
//! 引入；测试代码都在根目录 `test/` 下，`src/` 里不出现测试实现。

use std::net::IpAddr;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::core::config::{Account, Permission, RemoteSettings};
use crate::security::remote::{RemoteGate, Session, hash_password};

/// 经认证表换取账号会话（`Session::account` 是私有的，测试统一走公开的认证入口）。
///
/// argon2 哈希按明文缓存，整个测试进程每个明文只算一次。
pub(crate) async fn account_session_for_test(root: &str, permissions: &[Permission]) -> Session {
    fn test_hash() -> String {
        static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        HASH.get_or_init(|| hash_password("测试密码").expect("hash_password"))
            .clone()
    }

    let gate = RemoteGate::new(
        &RemoteSettings::default(),
        &[Account {
            id: "t1".into(),
            name: "alice".into(),
            password_hash: test_hash(),
            root: root.into(),
            permissions: permissions.to_vec(),
        }],
    );
    let header =
        axum::http::HeaderValue::from_str(&format!("Basic {}", STANDARD.encode("alice:测试密码")))
            .expect("Basic 头");
    gate.authorize(Some(&header), IpAddr::from([203, 0, 113, 50]))
        .await
        .expect("账号凭据应放行")
}

/// 把 `YYYY-MM-DD HH:MM:SS` 的东八区墙钟解析为 UTC 时刻
/// （`Entry::modified` 字段是 `DateTime<Utc>`）。
pub(crate) fn parse_cloud_time_for_test(wall_clock: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let naive = chrono::NaiveDateTime::parse_from_str(wall_clock, "%Y-%m-%d %H:%M:%S").ok()?;
    let cst = chrono::FixedOffset::east_opt(8 * 3600)?;
    use chrono::TimeZone as _;
    cst.from_local_datetime(&naive)
        .single()
        .map(|dt| dt.with_timezone(&chrono::Utc))
}
