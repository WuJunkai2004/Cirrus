use super::*;
use base64::engine::general_purpose::STANDARD as BASE64;

/// 全测试进程只跑一次 argon2（几十毫秒），各测试共享这份合法 PHC 串。
fn sample_hash() -> &'static str {
    static SAMPLE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SAMPLE.get_or_init(|| hash_password("secret").expect("hash_password"))
}

/// 构造一个测试账号（根 `/`、读写 WebDAV）。
fn test_user(id: &str, name: &str, password_hash: &str) -> Account {
    Account {
        id: id.into(),
        name: name.into(),
        password_hash: password_hash.into(),
        root: "/".into(),
        permissions: vec![
            crate::core::config::Permission::Read,
            crate::core::config::Permission::Write,
        ],
    }
}

/// 单账号（`user` / `secret`，id `u1234567`）的测试状态。
fn test_state() -> AuthState {
    AuthState::new(&[test_user("u1234567", "user", sample_hash())]).expect("AuthState")
}

fn header_value(value: &str) -> HeaderValue {
    HeaderValue::from_str(value).expect("header")
}

fn basic(user: &str, password: &str) -> HeaderValue {
    header_value(&format!(
        "Basic {}",
        BASE64.encode(format!("{user}:{password}"))
    ))
}

// ---- parse_basic ----

#[test]
fn parses_basic_header() {
    assert_eq!(
        parse_basic(Some(&basic("user", "pass"))),
        Some(("user".into(), "pass".into()))
    );
}

/// scheme 不区分大小写。
#[test]
fn parses_scheme_case_insensitive() {
    let value = header_value(&format!("bAsIc {}", BASE64.encode("user:pass")));
    assert_eq!(
        parse_basic(Some(&value)),
        Some(("user".into(), "pass".into()))
    );
}

/// 密码里带冒号：按第一个冒号分隔。
#[test]
fn splits_on_first_colon() {
    assert_eq!(
        parse_basic(Some(&basic("user", "pa:ss"))),
        Some(("user".into(), "pa:ss".into()))
    );
}

/// 部分客户端省略 base64 padding。
#[test]
fn accepts_unpadded_base64() {
    let trimmed = BASE64.encode("user:pass");
    let trimmed = trimmed.trim_end_matches('=');
    let header = header_value(&format!("Basic {trimmed}"));
    assert_eq!(
        parse_basic(Some(&header)),
        Some(("user".into(), "pass".into()))
    );
}

#[test]
fn rejects_missing_header() {
    assert_eq!(parse_basic(None), None);
}

#[test]
fn rejects_non_basic_scheme() {
    assert_eq!(parse_basic(Some(&header_value("Bearer abc"))), None);
}

#[test]
fn rejects_bad_base64() {
    assert_eq!(
        parse_basic(Some(&header_value("Basic !!!not-base64!!!"))),
        None
    );
}

#[test]
fn rejects_non_utf8_payload() {
    let payload = BASE64.decode("//4=").expect("0xFF 0xFE");
    let header = header_value(&format!("Basic {}", BASE64.encode(payload)));
    assert_eq!(parse_basic(Some(&header)), None);
}

/// RFC 7617 要求 user-pass 内必须含冒号分隔符。
#[test]
fn rejects_missing_colon() {
    let header = header_value(&format!("Basic {}", BASE64.encode("no-colon")));
    assert_eq!(parse_basic(Some(&header)), None);
}

// ---- 恒定时间比较 ----

#[test]
fn const_eq_basics() {
    assert!(const_eq(b"abc", b"abc"));
    assert!(!const_eq(b"abc", b"abd"));
    assert!(!const_eq(b"abc", b"abcd"));
    assert!(!const_eq(b"", b"a"));
    assert!(const_eq(b"", b""));
}

// ---- 凭据摘要与缓存 ----

#[test]
fn digest_is_stable_and_separates_inputs() {
    let state = test_state();
    let digest = state.digest("user", "pass");
    assert_eq!(digest, state.digest("user", "pass"));
    assert_ne!(digest, state.digest("user", "pass2"));
    assert_ne!(digest, state.digest("user2", "pass"));
}

#[test]
fn cache_hits_within_ttl() {
    let state = test_state();
    let digest = state.digest("user", "pass");
    let now = Instant::now();
    state.cache_insert(digest, "u1234567".into(), now);
    assert_eq!(
        state.cache_lookup(digest, now + CACHE_TTL - Duration::from_secs(1)),
        Some("u1234567".to_string())
    );
}

#[test]
fn cache_misses_after_ttl() {
    let state = test_state();
    let digest = state.digest("user", "pass");
    let now = Instant::now();
    state.cache_insert(digest, "u1234567".into(), now);
    assert_eq!(state.cache_lookup(digest, now + CACHE_TTL), None);
}

#[test]
fn cache_evicts_oldest_beyond_capacity() {
    let state = test_state();
    let now = Instant::now();
    for i in 0..CACHE_CAPACITY {
        state.cache_insert(state.digest(&format!("u{i}"), "p"), "u1234567".into(), now);
    }
    for i in 0..CACHE_CAPACITY {
        assert!(
            state
                .cache_lookup(state.digest(&format!("u{i}"), "p"), now)
                .is_some()
        );
    }
    // 再插一条：最早写入的被淘汰，新条目命中。
    state.cache_insert(state.digest("new", "p"), "u1234567".into(), now);
    assert!(state.cache_lookup(state.digest("u0", "p"), now).is_none());
    assert!(state.cache_lookup(state.digest("new", "p"), now).is_some());
}

// ---- 失败限速 ----

#[test]
fn blocks_after_limit_failures() {
    let state = test_state();
    let peer = IpAddr::from([192, 168, 1, 9]);
    let now = Instant::now();
    for _ in 0..FAILURE_LIMIT {
        assert!(!state.is_blocked(peer, now));
        state.note_failure(peer, now);
    }
    assert!(state.is_blocked(peer, now));
}

/// 窗口滑过自动解封，计数随之重置。
#[test]
fn unblocks_and_resets_after_window() {
    let state = test_state();
    let peer = IpAddr::from([192, 168, 1, 9]);
    let now = Instant::now();
    for _ in 0..FAILURE_LIMIT {
        state.note_failure(peer, now);
    }
    assert!(state.is_blocked(peer, now));
    let later = now + FAILURE_WINDOW + Duration::from_secs(1);
    state.note_failure(peer, later);
    assert!(!state.is_blocked(peer, later));
    for i in 1..FAILURE_LIMIT as u64 {
        state.note_failure(peer, later + Duration::from_secs(i));
    }
    assert!(state.is_blocked(peer, later + Duration::from_secs(FAILURE_LIMIT as u64)));
}

#[test]
fn failures_are_per_ip() {
    let state = test_state();
    let a = IpAddr::from([10, 0, 0, 1]);
    let b = IpAddr::from([10, 0, 0, 2]);
    let now = Instant::now();
    for _ in 0..FAILURE_LIMIT {
        state.note_failure(a, now);
    }
    assert!(state.is_blocked(a, now));
    assert!(!state.is_blocked(b, now));
}

/// 认证成功清除失败记录：失败 - 成功 - 失败 不应叠加封禁。
#[test]
fn success_clears_failures() {
    let state = test_state();
    let peer = IpAddr::from([10, 0, 0, 3]);
    let now = Instant::now();
    for _ in 0..FAILURE_LIMIT - 1 {
        state.note_failure(peer, now);
    }
    assert!(!state.is_blocked(peer, now));
    state.clear_failures(peer);
    for _ in 0..FAILURE_LIMIT - 1 {
        state.note_failure(peer, now);
    }
    assert!(!state.is_blocked(peer, now));
    state.note_failure(peer, now);
    state.note_failure(peer, now);
    assert!(state.is_blocked(peer, now));
}

/// 失败表容量：超出后淘汰最早写入的 IP，总条数不超上限。
#[test]
fn failure_table_evicts_oldest_ip() {
    let state = test_state();
    let now = Instant::now();
    let oldest = IpAddr::from([10, 0, 0, 0]);
    state.note_failure(oldest, now);
    for i in 0..FAILURE_TABLE_CAPACITY {
        let peer = IpAddr::from([10, (i >> 8) as u8, (i & 0xff) as u8, 7]);
        state.note_failure(peer, now);
    }
    let newest = IpAddr::from([
        10,
        ((FAILURE_TABLE_CAPACITY - 1) >> 8) as u8,
        ((FAILURE_TABLE_CAPACITY - 1) & 0xff) as u8,
        7,
    ]);
    let tables = state.inner.lock().unwrap();
    assert!(!tables.failures.contains_key(&oldest));
    assert!(tables.failures.contains_key(&newest));
    assert_eq!(tables.failures.len(), FAILURE_TABLE_CAPACITY);
}

// ---- verify_basic 全流程 ----

#[tokio::test]
async fn verify_accepts_correct_credentials() {
    let state = test_state();
    let peer = IpAddr::from([127, 0, 0, 1]);
    let id = state
        .verify_basic(Some(&basic("user", "secret")), peer)
        .await
        .expect("凭据正确应放行");
    assert_eq!(id, "u1234567", "应解析出该账号的稳定 id");
}

#[tokio::test]
async fn verify_rejects_wrong_password() {
    let state = test_state();
    let response = state
        .verify_basic(Some(&basic("user", "bad")), IpAddr::from([127, 0, 0, 1]))
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers().get(header::WWW_AUTHENTICATE),
        Some(&HeaderValue::from_static(WWW_AUTHENTICATE))
    );
}

#[tokio::test]
async fn verify_rejects_missing_header() {
    let state = test_state();
    let response = state
        .verify_basic(None, IpAddr::from([127, 0, 0, 1]))
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// 用户名不存在 → 401，且不走 argon2（快路径）。
#[tokio::test]
async fn verify_rejects_unknown_username() {
    let state = test_state();
    let response = state
        .verify_basic(
            Some(&basic("nobody", "secret")),
            IpAddr::from([127, 0, 0, 1]),
        )
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// 两个账号各自的凭据 → 放行并解析出各自的 id；密码错误同样 401。
#[tokio::test]
async fn verify_resolves_each_account() {
    let accounts = vec![
        test_user("u1234567", "user", sample_hash()),
        test_user("u7654321", "alice", sample_hash()),
    ];
    let state = AuthState::new(&accounts).expect("AuthState");
    let peer = IpAddr::from([127, 0, 0, 1]);
    let id = state
        .verify_basic(Some(&basic("alice", "secret")), peer)
        .await
        .expect("账号凭据正确应放行");
    assert_eq!(id, "u7654321");
    // 缓存里存的也是该账号的 id。
    assert_eq!(
        state.cache_lookup(state.digest("alice", "secret"), Instant::now()),
        Some("u7654321".to_string())
    );
    // 另一个账号照常解析。
    let id = state
        .verify_basic(Some(&basic("user", "secret")), peer)
        .await
        .expect("账号凭据正确应放行");
    assert_eq!(id, "u1234567");
    // 密码错误 → 401。
    let response = state
        .verify_basic(Some(&basic("alice", "wrong")), peer)
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// 用户名精确匹配（区分大小写）：Alice ≠ alice。
#[tokio::test]
async fn verify_username_is_case_sensitive() {
    let accounts = vec![
        test_user("u1234567", "user", sample_hash()),
        test_user("u7654321", "alice", sample_hash()),
    ];
    let state = AuthState::new(&accounts).expect("AuthState");
    for name in ["Alice", "ALICE", "User"] {
        let response = state
            .verify_basic(Some(&basic(name, "secret")), IpAddr::from([127, 0, 0, 1]))
            .await
            .unwrap_err();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{name} 不应登录"
        );
    }
}

/// 用户名大小写不敏感地重复 → 拒绝构建。
#[test]
fn new_rejects_duplicate_names() {
    let accounts = vec![
        test_user("u1234567", "alice", sample_hash()),
        test_user("u7654321", "Alice", sample_hash()),
    ];
    assert!(AuthState::new(&accounts).is_err());
}

/// 账号 id 重复或为空 → 拒绝构建（分发层按 id 选处理器，撞车会被分到
/// 别的账号的根目录）。
#[test]
fn new_rejects_duplicate_or_empty_ids() {
    // 两个账号同一个 id。
    let users = vec![
        test_user("u1234567", "alice", sample_hash()),
        test_user("u1234567", "bob", sample_hash()),
    ];
    assert!(AuthState::new(&users).is_err());
    // id 为空。
    let users = vec![test_user("", "alice", sample_hash())];
    assert!(AuthState::new(&users).is_err());
}

/// 达到失败上限后即使凭据正确也返回 429。
#[tokio::test]
async fn verify_blocks_after_limit() {
    let state = test_state();
    let peer = IpAddr::from([127, 0, 0, 1]);
    for _ in 0..FAILURE_LIMIT {
        // 错用户名走快路径，不重复消耗 argon2。
        state
            .verify_basic(Some(&basic("who", "secret")), peer)
            .await
            .unwrap_err();
    }
    let response = state
        .verify_basic(Some(&basic("user", "secret")), peer)
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}

/// 首次校验成功后凭据进入缓存。
#[tokio::test]
async fn verify_caches_credentials() {
    let state = test_state();
    let peer = IpAddr::from([127, 0, 0, 1]);
    state
        .verify_basic(Some(&basic("user", "secret")), peer)
        .await
        .expect("首次校验");
    assert_eq!(
        state.cache_lookup(state.digest("user", "secret"), Instant::now()),
        Some("u1234567".to_string())
    );
}

// ---- hash_password 与 AuthState::new ----

#[test]
fn hash_password_rejects_empty() {
    assert!(hash_password("").is_err());
}

#[test]
fn hash_password_produces_argon2id_phc() {
    let phc = hash_password("secret").expect("hash");
    assert!(phc.starts_with("$argon2id$"), "意外的前缀：{phc}");
}

/// 一个账号都没有、或只有一个没有任何权限的账号 → 拒绝构建（Basic 认证是唯一的防线）。
#[test]
fn new_rejects_no_dav_accounts() {
    assert!(AuthState::new(&[]).is_err());
    let no_perm = Account {
        permissions: vec![],
        ..test_user("u1234567", "nobody", sample_hash())
    };
    assert!(AuthState::new(&[no_perm]).is_err());
}

/// 没有任何权限的账号登不了 `/dav`：凭据对也 401（当它不存在）。
#[tokio::test]
async fn no_permission_account_cannot_authenticate_on_dav() {
    let no_perm = Account {
        permissions: vec![],
        ..test_user("u0000001", "nobody", sample_hash())
    };
    let state = AuthState::new(&[test_user("u1234567", "user", sample_hash()), no_perm])
        .expect("AuthState");
    let response = state
        .verify_basic(
            Some(&basic("nobody", "secret")),
            IpAddr::from([127, 0, 0, 1]),
        )
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// 账号的密码哈希损坏 → 拒绝构建（配置损坏要在启动期暴露）。
#[test]
fn new_rejects_broken_phc() {
    let accounts = vec![test_user("u1234567", "alice", "not-a-phc")];
    assert!(AuthState::new(&accounts).is_err());
}
