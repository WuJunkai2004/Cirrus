//! WebDAV 的 Basic 认证：解析、密码校验（argon2id）与失败限速。
//!
//! 这个端口可能直接暴露在公网，按不可信输入对待：
//! - 凭据校验必须在读取请求体之前完成；
//! - 日志里绝不出现 `Authorization` 头和密码明文；
//! - 同一来源连续失败要限速，防止在线爆破。
//!
//! 校验顺序刻意设计为：封禁表（429）→ 解析头（401）→ 内存缓存 →
//! argon2 校验。argon2 单次要几十毫秒，只有缓存未命中才算；校验成功
//! 后把凭据的 128 位摘要记入带 TTL 的缓存，缓存里不存密码明文。

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use argon2::password_hash::phc::PasswordHash;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};

use crate::config::WebdavSettings;

/// 凭据缓存的存活时间；命中即顺延（滑动过期）。
const CACHE_TTL: Duration = Duration::from_secs(5 * 60);
/// 凭据缓存条数上限：超出时按写入顺序淘汰最旧的。
const CACHE_CAPACITY: usize = 64;
/// 失败限速窗口：窗口内失败达到上限后，该 IP 被拒绝一个窗口时长。
const FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);
/// 一个窗口内允许的失败次数。
pub(crate) const FAILURE_LIMIT: usize = 10;
/// 失败表最多记录的 IP 数，防止内存被撑爆；超出时淘汰最早的 IP。
const FAILURE_TABLE_CAPACITY: usize = 4096;
/// 单个 IP 最多记录的失败时刻数（封禁后并发在途的失败不再累计）。
const FAILURE_RECORDS_PER_IP: usize = FAILURE_LIMIT * 2;

/// 401 响应携带的 `WWW-Authenticate` 头（RFC 7617：charset 声明凭据按 UTF-8 解码）。
pub(crate) const WWW_AUTHENTICATE: &str = r#"Basic realm="Cirrus WebDAV", charset="UTF-8""#;
/// 主账号的稳定用户标识（设置里的用户名 / 密码）：分发层据此选处理器。
/// 子用户 id 是 8 位随机小写字母数字，不可能与它撞名。
pub const OWNER_USER_ID: &str = "owner";
/// 全局同时进行的 argon2 校验上限：每个约占 19 MiB、几十毫秒 CPU，
/// 不设上限的话未认证的请求就能把 CPU 吃光。
const ARGON_CONCURRENCY: usize = 8;

/// 认证通过后放进请求扩展的用户标识；分发层据此选择对应的 dav 处理器。
#[derive(Debug, Clone)]
pub struct AuthedUser {
    pub id: String,
}

/// 一个可登录账号（主账号或子用户）的凭据。
struct Account {
    /// 用户标识：主账号为 [`OWNER_USER_ID`]，子用户为其稳定 id。
    id: String,
    username: String,
    password_hash: Arc<str>,
}

/// WebDAV 认证状态：每次启动监听时新建一份。
///
/// 凭据变更（改名 / 改密码 / 用户增删）必然伴随重启监听，旧缓存随旧实例
/// 一起丢弃，不需要额外的失效逻辑。
pub struct AuthState {
    /// 主账号 + 全部子用户；用户名精确匹配（区分大小写）。
    accounts: Vec<Account>,
    /// 凭据摘要缓存与失败限速表（合用一把锁：都是无 await 的短临界区）。
    inner: Mutex<AuthTables>,
    /// 凭据摘要的哈希键（进程内随机）：攻击者无法离线预计算摘要碰撞。
    hasher: RandomState,
    /// 全局 argon2 并发闸（见 [`ARGON_CONCURRENCY`]）。
    argon_slots: tokio::sync::Semaphore,
}

/// 认证用的两张内存表。条数都有上限，防止被恶意请求撑爆内存。
#[derive(Default)]
struct AuthTables {
    /// 通过过校验的凭据摘要 → （缓存过期时刻，用户 id）。不存密码明文。
    cache: HashMap<[u64; 2], (Instant, String)>,
    /// 缓存的写入顺序（FIFO 淘汰用）。
    cache_order: VecDeque<[u64; 2]>,
    /// 各来源 IP 窗口内的失败时刻（滑动窗口计数）。
    failures: HashMap<IpAddr, Vec<Instant>>,
    /// 失败表的写入顺序（FIFO 淘汰用；可能残留已清除的 IP，淘汰时自然跳过）。
    failure_order: VecDeque<IpAddr>,
}

/// 把密码哈希成 argon2id 的 PHC 字符串（存进 `config.toml`，不存明文）。
pub fn hash_password(password: &str) -> Result<String, String> {
    if password.is_empty() {
        return Err("密码不能为空".into());
    }
    let hash = Argon2::default()
        .hash_password_with_salt(password.as_bytes(), &argon2::password_hash::generate_salt())
        .map_err(|e| format!("密码哈希失败：{e}"))?;
    Ok(hash.to_string())
}

impl AuthState {
    /// 由设置构建认证状态；凭据缺失、密码哈希不合法或用户名冲突时返回 `Err`。
    pub fn new(settings: &WebdavSettings) -> Result<Self, String> {
        if !settings.has_credentials() {
            return Err("未设置 WebDAV 用户名或密码，拒绝开启无认证的服务".into());
        }
        // 提前校验 PHC 串：配置被改坏时在启动期就暴露，而不是每个请求都 401。
        if PasswordHash::new(&settings.password_hash).is_err() {
            return Err("WebDAV 密码哈希不是合法的 PHC 字符串".into());
        }
        let mut accounts = vec![Account {
            id: OWNER_USER_ID.to_string(),
            username: settings.username.clone(),
            password_hash: settings.password_hash.as_str().into(),
        }];
        for user in &settings.users {
            if PasswordHash::new(&user.password_hash).is_err() {
                return Err(format!(
                    "子用户「{}」的密码哈希不是合法的 PHC 字符串",
                    user.name
                ));
            }
            accounts.push(Account {
                id: user.id.clone(),
                username: user.name.clone(),
                password_hash: user.password_hash.as_str().into(),
            });
        }
        // 用户名大小写不敏感地唯一（接口创建时已保证，这里兜底手改的配置文件）。
        let mut seen = std::collections::HashSet::new();
        for account in &accounts {
            if !seen.insert(account.username.to_lowercase()) {
                return Err(format!("WebDAV 用户名重复：{}", account.username));
            }
        }
        // 用户 id 同样要唯一且非空（主账号的保留 id 排在最前）：分发层按 id 选处理器，
        // 子用户若顶着主账号的 id 就会被分到整个云盘。
        let mut ids = std::collections::HashSet::new();
        for account in &accounts {
            if account.id.is_empty() || !ids.insert(account.id.as_str()) {
                return Err(format!("WebDAV 子用户 id 重复或为空：{}", account.username));
            }
        }
        Ok(Self {
            accounts,
            inner: Mutex::default(),
            hasher: RandomState::new(),
            argon_slots: tokio::sync::Semaphore::new(ARGON_CONCURRENCY),
        })
    }

    /// 校验一次 Basic 凭据：`Ok(用户 id)` 放行；`Err(响应)` 拒绝（401 / 429 / 500）。
    pub async fn verify_basic(
        &self,
        authorization: Option<&HeaderValue>,
        peer: IpAddr,
    ) -> Result<String, Response> {
        let now = Instant::now();
        if self.is_blocked(peer, now) {
            tracing::warn!("WebDAV 认证失败（{peer}）：失败次数过多，暂时封禁");
            return Err(too_many_requests());
        }
        let Some((user, password)) = parse_basic(authorization) else {
            tracing::warn!("WebDAV 认证失败（{peer}）：Basic 凭据缺失或格式非法");
            self.note_failure(peer, now);
            return Err(unauthorized());
        };
        let digest = self.digest(&user, &password);
        if let Some(id) = self.cache_lookup(digest, now) {
            self.clear_failures(peer);
            return Ok(id);
        }
        let Some(account) = self
            .accounts
            .iter()
            .find(|account| const_eq(account.username.as_bytes(), user.as_bytes()))
        else {
            // 用户名不存在直接判负：不为错误请求消耗 argon2 的 CPU。
            tracing::warn!("WebDAV 认证失败（{peer}）：用户名或密码不匹配");
            self.note_failure(peer, Instant::now());
            return Err(unauthorized());
        };
        // argon2 一次几十毫秒，放阻塞线程跑，不占异步运行时。
        let Ok(permit) = self.argon_slots.acquire().await else {
            return Err(internal_error());
        };
        // 限速只统计已完成的失败：并发打来的一批错误密码起初都能走到这里。
        // 拿到名额后复查一次，已被封禁的来源不再消耗 CPU。
        if self.is_blocked(peer, Instant::now()) {
            drop(permit);
            return Err(too_many_requests());
        }
        let password_hash = Arc::clone(&account.password_hash);
        let password = password.clone();
        let password_ok = match tokio::task::spawn_blocking(move || {
            Argon2::default()
                .verify_password(password.as_bytes(), &*password_hash)
                .is_ok()
        })
        .await
        {
            Ok(ok) => ok,
            Err(e) => {
                tracing::warn!("WebDAV 密码校验任务异常：{e}");
                return Err(internal_error());
            }
        };
        if !password_ok {
            tracing::warn!("WebDAV 认证失败（{peer}）：用户名或密码不匹配");
            self.note_failure(peer, Instant::now());
            return Err(unauthorized());
        }
        let id = account.id.clone();
        self.cache_insert(digest, id.clone(), Instant::now());
        self.clear_failures(peer);
        Ok(id)
    }

    /// 凭据摘要（128 位）：进程内随机键的 SipHash 跑两路（不同域分隔）。
    ///
    /// 存摘要而不是凭据明文：即便进程内存被读走也拿不回密码；两路合计
    /// 128 位，随机碰撞在现实中不可发生。
    fn digest(&self, username: &str, password: &str) -> [u64; 2] {
        [
            self.hasher.hash_one((0u8, username, password)),
            self.hasher.hash_one((1u8, username, password)),
        ]
    }

    /// 查缓存：命中时顺延过期时刻并返回用户 id（活跃客户端不会被中途登出）。
    fn cache_lookup(&self, digest: [u64; 2], now: Instant) -> Option<String> {
        let mut tables = self.inner.lock().unwrap();
        let &(expires, ref id) = tables.cache.get(&digest)?;
        if now < expires {
            let id = id.clone();
            tables.cache.insert(digest, (now + CACHE_TTL, id.clone()));
            Some(id)
        } else {
            tables.cache.remove(&digest);
            None
        }
    }

    /// 写缓存；条数超上限时按写入顺序淘汰最旧的（被淘汰的合法客户端
    /// 下次请求重新走一次 argon2，仅慢一点，不影响正确性）。
    fn cache_insert(&self, digest: [u64; 2], id: String, now: Instant) {
        let mut tables = self.inner.lock().unwrap();
        if tables.cache.insert(digest, (now + CACHE_TTL, id)).is_none() {
            tables.cache_order.push_back(digest);
        }
        while tables.cache_order.len() > CACHE_CAPACITY
            && let Some(oldest) = tables.cache_order.pop_front()
        {
            tables.cache.remove(&oldest);
        }
    }

    /// 该 IP 是否已因失败过多被封禁（窗口滑过即自动解封）。
    fn is_blocked(&self, peer: IpAddr, now: Instant) -> bool {
        let tables = self.inner.lock().unwrap();
        tables.failures.get(&peer).is_some_and(|times| {
            times
                .iter()
                .filter(|&&t| now.duration_since(t) < FAILURE_WINDOW)
                .count()
                >= FAILURE_LIMIT
        })
    }

    /// 记录一次认证失败。表满时淘汰最早写入的 IP；单个 IP 只保留窗口内
    /// 的记录，且封禁后不再累计（在途的并发失败不会把表撑大）。
    fn note_failure(&self, peer: IpAddr, now: Instant) {
        let mut tables = self.inner.lock().unwrap();
        if !tables.failures.contains_key(&peer) {
            while tables.failure_order.len() >= FAILURE_TABLE_CAPACITY {
                match tables.failure_order.pop_front() {
                    Some(oldest) => {
                        tables.failures.remove(&oldest);
                    }
                    None => break,
                }
            }
            tables.failure_order.push_back(peer);
        }
        let times = tables.failures.entry(peer).or_default();
        times.retain(|&t| now.duration_since(t) < FAILURE_WINDOW);
        if times.len() < FAILURE_RECORDS_PER_IP {
            times.push(now);
        }
    }

    /// 认证成功后清除该 IP 的失败记录：正常用户偶发输错不会被逐步累积封禁。
    fn clear_failures(&self, peer: IpAddr) {
        let mut tables = self.inner.lock().unwrap();
        tables.failures.remove(&peer);
    }
}

/// 认证中间件：除 `OPTIONS`（WebDAV 客户端用它探测服务器能力）外一律
/// 要求 Basic 凭据。校验在调用下游之前完成——此时请求体一个字节都没
/// 被读过，未认证的 PUT 不会往磁盘写任何临时文件。
pub async fn require_auth(
    State(auth): State<Arc<AuthState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut req: Request,
    next: Next,
) -> Response {
    if req.method() == Method::OPTIONS {
        return next.run(req).await;
    }
    match auth
        .verify_basic(req.headers().get(header::AUTHORIZATION), peer.ip())
        .await
    {
        // 用户标识放进请求扩展，分发层据此选择该用户的 dav 处理器。
        Ok(id) => {
            req.extensions_mut().insert(AuthedUser { id });
            next.run(req).await
        }
        Err(response) => response,
    }
}

/// 解析 `Authorization: Basic <base64(用户名:密码)>`（RFC 7617）。
///
/// 用户名与密码按 UTF-8 解码、依第一个冒号分隔（密码本身允许含冒号）；
/// 缺头、scheme 不符、base64 非法、非 UTF-8、没有冒号都返回 `None`。
fn parse_basic(value: Option<&HeaderValue>) -> Option<(String, String)> {
    let text = value?.to_str().ok()?;
    let mut parts = text.split_whitespace();
    if !parts.next()?.eq_ignore_ascii_case("Basic") {
        return None;
    }
    let encoded = parts.next()?;
    let decoded = STANDARD
        .decode(encoded)
        .or_else(|_| STANDARD_NO_PAD.decode(encoded)) // 部分客户端省略 padding
        .ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (user, password) = text.split_once(':')?;
    Some((user.to_string(), password.to_string()))
}

/// 恒定时间字节比较：所有字节参与异或折叠，长度差异也计入结果。
///
/// 循环次数与较短一侧的长度相关（完整恒定时间需要 subtle 这类库，
/// 权衡后不为此加依赖）；比较的对象是用户名，不是机密本身，泄露的
/// 最多只是「用户名长度前缀」这类弱信息。
fn const_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u64;
    for (x, y) in a.iter().zip(b) {
        diff |= u64::from(x ^ y);
    }
    diff == 0
}

fn unauthorized() -> Response {
    let mut response = StatusCode::UNAUTHORIZED.into_response();
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static(WWW_AUTHENTICATE),
    );
    response
}

fn too_many_requests() -> Response {
    StatusCode::TOO_MANY_REQUESTS.into_response()
}

fn internal_error() -> Response {
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as BASE64;

    /// 全测试进程只跑一次 argon2（几十毫秒），各测试共享这份合法 PHC 串。
    fn sample_hash() -> &'static str {
        static SAMPLE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        SAMPLE.get_or_init(|| hash_password("secret").expect("hash_password"))
    }

    fn test_state() -> AuthState {
        let settings = WebdavSettings {
            username: "user".into(),
            password_hash: sample_hash().into(),
            ..WebdavSettings::default()
        };
        AuthState::new(&settings).expect("AuthState")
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
        state.cache_insert(digest, OWNER_USER_ID.into(), now);
        assert_eq!(
            state.cache_lookup(digest, now + CACHE_TTL - Duration::from_secs(1)),
            Some(OWNER_USER_ID.to_string())
        );
    }

    #[test]
    fn cache_misses_after_ttl() {
        let state = test_state();
        let digest = state.digest("user", "pass");
        let now = Instant::now();
        state.cache_insert(digest, OWNER_USER_ID.into(), now);
        assert_eq!(state.cache_lookup(digest, now + CACHE_TTL), None);
    }

    #[test]
    fn cache_evicts_oldest_beyond_capacity() {
        let state = test_state();
        let now = Instant::now();
        for i in 0..CACHE_CAPACITY {
            state.cache_insert(
                state.digest(&format!("u{i}"), "p"),
                OWNER_USER_ID.into(),
                now,
            );
        }
        for i in 0..CACHE_CAPACITY {
            assert!(
                state
                    .cache_lookup(state.digest(&format!("u{i}"), "p"), now)
                    .is_some()
            );
        }
        // 再插一条：最早写入的被淘汰，新条目命中。
        state.cache_insert(state.digest("new", "p"), OWNER_USER_ID.into(), now);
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
        assert_eq!(id, OWNER_USER_ID, "主账号应解析为固定标识");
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

    /// 子用户凭据 → 放行并解析出该子用户的 id；密码错误同样 401。
    #[tokio::test]
    async fn verify_resolves_sub_user() {
        let settings = WebdavSettings {
            username: "user".into(),
            password_hash: sample_hash().into(),
            users: vec![crate::config::WebdavUser {
                id: "u1234567".into(),
                name: "alice".into(),
                password_hash: sample_hash().into(),
                root: "/相册".into(),
                read_only: false,
            }],
            ..WebdavSettings::default()
        };
        let state = AuthState::new(&settings).expect("AuthState");
        let peer = IpAddr::from([127, 0, 0, 1]);
        let id = state
            .verify_basic(Some(&basic("alice", "secret")), peer)
            .await
            .expect("子用户凭据正确应放行");
        assert_eq!(id, "u1234567");
        // 缓存里存的也是子用户 id。
        assert_eq!(
            state.cache_lookup(state.digest("alice", "secret"), Instant::now()),
            Some("u1234567".to_string())
        );
        // 主账号照常解析。
        let id = state
            .verify_basic(Some(&basic("user", "secret")), peer)
            .await
            .expect("主账号凭据正确应放行");
        assert_eq!(id, OWNER_USER_ID);
        // 子用户的密码错误 → 401。
        let response = state
            .verify_basic(Some(&basic("alice", "wrong")), peer)
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    /// 用户名精确匹配（区分大小写）：Alice ≠ alice。
    #[tokio::test]
    async fn verify_username_is_case_sensitive() {
        let settings = WebdavSettings {
            username: "user".into(),
            password_hash: sample_hash().into(),
            users: vec![crate::config::WebdavUser {
                id: "u1234567".into(),
                name: "alice".into(),
                password_hash: sample_hash().into(),
                root: "/".into(),
                read_only: false,
            }],
            ..WebdavSettings::default()
        };
        let state = AuthState::new(&settings).expect("AuthState");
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

    /// 用户名大小写不敏感地重复（含与主账号撞名）→ 拒绝构建。
    #[test]
    fn new_rejects_duplicate_names() {
        let base = |users: Vec<crate::config::WebdavUser>| WebdavSettings {
            username: "user".into(),
            password_hash: sample_hash().into(),
            users,
            ..WebdavSettings::default()
        };
        let sub = crate::config::WebdavUser {
            id: "u1234567".into(),
            name: "alice".into(),
            password_hash: sample_hash().into(),
            root: "/".into(),
            read_only: false,
        };
        // 子用户之间撞名（大小写不同也算）。
        let mut other = sub.clone();
        other.id = "u7654321".into();
        other.name = "Alice".into();
        assert!(AuthState::new(&base(vec![sub.clone(), other])).is_err());
        // 与主账号撞名。
        let mut owner_like = sub.clone();
        owner_like.name = "USER".into();
        assert!(AuthState::new(&base(vec![owner_like])).is_err());
    }

    /// 子用户 id 重复、为空、或顶着主账号的保留 id → 拒绝构建（分发层按 id
    /// 选处理器，撞车会被分到别的用户的根目录）。
    #[test]
    fn new_rejects_duplicate_or_reserved_ids() {
        let base = |users: Vec<crate::config::WebdavUser>| WebdavSettings {
            username: "user".into(),
            password_hash: sample_hash().into(),
            users,
            ..WebdavSettings::default()
        };
        let sub = crate::config::WebdavUser {
            id: "u1234567".into(),
            name: "alice".into(),
            password_hash: sample_hash().into(),
            root: "/".into(),
            read_only: false,
        };
        // 两个子用户同一个 id。
        let mut other = sub.clone();
        other.name = "bob".into();
        assert!(AuthState::new(&base(vec![sub.clone(), other])).is_err());
        // id 为空。
        let mut empty = sub.clone();
        empty.id = String::new();
        assert!(AuthState::new(&base(vec![empty])).is_err());
        // 顶着主账号的保留 id。
        let mut reserved = sub;
        reserved.id = OWNER_USER_ID.into();
        assert!(AuthState::new(&base(vec![reserved])).is_err());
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
            Some(OWNER_USER_ID.to_string())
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

    #[test]
    fn new_rejects_missing_credentials() {
        assert!(AuthState::new(&WebdavSettings::default()).is_err());
        let settings = WebdavSettings {
            username: "u".into(),
            ..WebdavSettings::default()
        };
        assert!(AuthState::new(&settings).is_err());
    }

    #[test]
    fn new_rejects_broken_phc() {
        let settings = WebdavSettings {
            username: "u".into(),
            password_hash: "not-a-phc".into(),
            ..WebdavSettings::default()
        };
        assert!(AuthState::new(&settings).is_err());
        // 子用户的哈希损坏同样拒绝启动（配置损坏要在启动期暴露）。
        let settings = WebdavSettings {
            username: "u".into(),
            password_hash: sample_hash().into(),
            users: vec![crate::config::WebdavUser {
                id: "u1234567".into(),
                name: "alice".into(),
                password_hash: "not-a-phc".into(),
                root: "/".into(),
                read_only: false,
            }],
            ..WebdavSettings::default()
        };
        assert!(AuthState::new(&settings).is_err());
    }
}
