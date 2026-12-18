//! 远程访问闸门：主服务的连接层白名单、连接重置与独立访问密码。
//!
//! 主服务默认只对本机开放。开启远程访问后（白名单 IP / 域名 + 独立的 Basic
//! 访问密码），不合格的来源要被**连接重置**——不发任何 HTTP 字节，让端口
//! 表现得像没有服务在监听，不给扫描者任何指纹。
//!
//! 结构分三层：
//! - [`GatedListener`] / [`GatedStream`] / [`ConnInfo`]：连接层。accept 时先按
//!   对端 IP 过闸，不合格的直接重置（一个字节都不读）；读入请求头后中间件
//!   仍可经 [`ConnInfo`] 的重置标志把连接判死；
//! - [`AuthGate`]：Basic 访问密码的校验（凭据缓存、失败限速、argon2 并发闸），
//!   与 WebDAV 的认证表完全独立；
//! - [`RemoteGate`]：当前生效的 [`RemoteSettings`] 快照，设置变更后立即刷新，
//!   供 accept 与每个请求读取。

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use argon2::password_hash::phc::PasswordHash;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ipnet::IpNet;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::spawn_blocking;

use crate::config::RemoteSettings;

// ---------- 连接层闸门 ----------

/// 每连接信息：经 `Connected` 注入请求扩展，中间件据此拿到对端地址与
/// 这条连接的重置开关。
#[derive(Clone)]
pub struct ConnInfo {
    /// 对端地址。
    pub peer: SocketAddr,
    /// 连接重置标志：置位后这条连接的任何读写都以 `ConnectionReset` 失败。
    reset: Arc<std::sync::atomic::AtomicBool>,
}

impl ConnInfo {
    /// 把这条连接判死：IO 层随即以 `ConnectionReset` 收场，对方看到的是
    /// 连接被重置而不是任何 HTTP 响应。
    pub fn reset_connection(&self) {
        self.reset.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, GatedListener>>
    for ConnInfo
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, GatedListener>) -> Self {
        Self {
            peer: *stream.remote_addr(),
            reset: Arc::clone(&stream.io().reset),
        }
    }
}

/// 主服务监听的包装：accept 时先按对端 IP 过闸，不合格的连接直接重置。
pub struct GatedListener {
    inner: TcpListener,
    gate: Arc<RemoteGate>,
}

impl GatedListener {
    pub fn new(inner: TcpListener, gate: Arc<RemoteGate>) -> Self {
        Self { inner, gate }
    }
}

impl axum::serve::Listener for GatedListener {
    type Io = GatedStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let Ok((socket, peer)) = self.inner.accept().await else {
                // 与 axum 自带的 TcpListener 实现一致：偶发的 accept 错误
                // 记录后稍候重试，不终止整个监听。
                tracing::warn!("accept 失败，稍后重试");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            };
            // 连接层的 IP 闸：不合格的对端一个字节都不读，直接重置。
            // （回环恒通过——它是否算本机请求要等读到请求头才能判定。）
            if !ip_gate_allows(&self.gate.snapshot(), peer.ip()) {
                force_reset(&socket);
                // debug 级别：默认日志不打，端口扫描不会把日志刷爆。
                tracing::debug!("已重置白名单之外的连接（{peer}）");
                continue;
            }
            let reset = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stream = GatedStream {
                inner: socket,
                reset: Arc::clone(&reset),
            };
            return (stream, peer);
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// 带每连接重置标志的 IO 包装：标志置位后一切读写都以 `ConnectionReset`
/// 失败，hyper 随即放弃这条连接，`Drop` 时以 RST 关闭。
pub struct GatedStream {
    inner: TcpStream,
    reset: Arc<std::sync::atomic::AtomicBool>,
}

/// 标志是否已置位（读写路径与 Drop 共用的判定）。
fn flag_set(reset: &std::sync::atomic::AtomicBool) -> bool {
    reset.load(std::sync::atomic::Ordering::Relaxed)
}

/// 标志置位后统一返回的 IO 错误。
fn reset_error() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionReset, "连接已被远程访问闸门重置")
}

impl AsyncRead for GatedStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        if flag_set(&self.reset) {
            return std::task::Poll::Ready(Err(reset_error()));
        }
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for GatedStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        if flag_set(&self.reset) {
            return std::task::Poll::Ready(Err(reset_error()));
        }
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        if flag_set(&self.reset) {
            return std::task::Poll::Ready(Err(reset_error()));
        }
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

impl Drop for GatedStream {
    fn drop(&mut self) {
        if flag_set(&self.reset) {
            // SO_LINGER {1, 0}：关闭时立刻发 RST，而不是正常的 FIN 握手——
            // 对方看到「连接被重置」，并且套接字不进 TIME_WAIT。
            let _ = self.inner.set_zero_linger();
        }
    }
}

/// 让一条尚未进入 IO 层的连接以 RST 收场（accept 后立即拒绝的路径）。
fn force_reset(socket: &TcpStream) {
    let _ = socket.set_zero_linger();
}

// ---------- IP / 主机名白名单（纯函数） ----------

/// 连接层 IP 闸：回环恒通过（是否算本机请求由请求分类决定）；其余对端
/// 只有在远程访问开启且命中 `allowed_ips` 时才放行，否则在 accept 后
/// 立即重置。
pub fn ip_gate_allows(remote: &RemoteSettings, peer: IpAddr) -> bool {
    peer.is_loopback() || ip_allowed(remote, peer)
}

/// IP 是否命中 `allowed_ips`（精确地址或 CIDR，IPv4 / IPv6 皆可）。
///
/// 解析失败的条目按不匹配处理：配置写坏只损失那一条白名单，
/// 不影响其他条目，更不影响服务本身。
pub fn ip_allowed(remote: &RemoteSettings, ip: IpAddr) -> bool {
    remote.enabled
        && remote.allowed_ips.iter().any(|entry| {
            let entry = entry.trim();
            match entry.parse::<IpAddr>() {
                Ok(exact) => exact == ip,
                Err(_) => entry.parse::<IpNet>().is_ok_and(|net| net.contains(&ip)),
            }
        })
}

/// 主机名白名单条目是否合法：不含 scheme、路径与端口，
/// 只允许字母、数字、连字符与点。
pub fn valid_hostname(entry: &str) -> bool {
    !entry.is_empty()
        && !entry
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'.'))
}

// ---------- 访问密码认证 ----------

/// 访问密码哈希成 argon2id 的 PHC 字符串（存进 `config.toml`，不存明文）。
pub fn hash_password(password: &str) -> Result<String, String> {
    if password.is_empty() {
        return Err("密码不能为空".into());
    }
    let hash = Argon2::default()
        .hash_password_with_salt(password.as_bytes(), &argon2::password_hash::generate_salt())
        .map_err(|e| format!("密码哈希失败：{e}"))?;
    Ok(hash.to_string())
}

// 与 WebDAV auth 相同量级的参数（独立副本，两边的表互不相通）。
/// 凭据缓存的存活时间；命中即顺延（滑动过期）。
const CACHE_TTL: Duration = Duration::from_secs(5 * 60);
/// 凭据缓存条数上限：超出时按写入顺序淘汰最旧的。
const CACHE_CAPACITY: usize = 64;
/// 失败限速窗口：窗口内失败达到上限后，该 IP 被拒绝一个窗口时长。
const FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);
/// 一个窗口内允许的失败次数。
const FAILURE_LIMIT: usize = 10;
/// 失败表最多记录的 IP 数，防止内存被撑爆；超出时淘汰最早的 IP。
const FAILURE_TABLE_CAPACITY: usize = 4096;
/// 单个 IP 最多记录的失败时刻数（封禁后并发在途的失败不再累计）。
const FAILURE_RECORDS_PER_IP: usize = FAILURE_LIMIT * 2;
/// 401 响应携带的 `WWW-Authenticate` 头（RFC 7617：凭据按 UTF-8 解码）。
const WWW_AUTHENTICATE: &str = r#"Basic realm="Cirrus", charset="UTF-8""#;
/// 全局同时进行的 argon2 校验上限：不设上限的话未认证的请求能把 CPU 吃光。
const ARGON_CONCURRENCY: usize = 8;

/// 远程访问认证表：凭据摘要缓存 + 失败限速 + argon2 并发闸。
///
/// 与 WebDAV 的 [`crate::webdav::auth::AuthState`] 完全独立：一边的失败
/// 不计入另一边的封禁，凭据缓存也互不相通。
struct AuthGate {
    /// 校验通过后凭据的 128 位带键摘要进缓存（不存密码明文）。
    tables: Mutex<AuthTables>,
    /// 摘要的哈希键（进程内随机）：攻击者无法离线预计算摘要碰撞。
    hasher: RandomState,
    argon_slots: tokio::sync::Semaphore,
}

#[derive(Default)]
struct AuthTables {
    cache: HashMap<[u64; 2], Instant>,
    cache_order: VecDeque<[u64; 2]>,
    failures: HashMap<IpAddr, Vec<Instant>>,
    failure_order: VecDeque<IpAddr>,
}

impl AuthGate {
    fn new() -> Self {
        Self {
            tables: Mutex::default(),
            hasher: RandomState::new(),
            argon_slots: tokio::sync::Semaphore::new(ARGON_CONCURRENCY),
        }
    }

    /// 校验一次 Basic 凭据（只看密码，用户名随意）：`Ok(())` 放行；
    /// `Err(响应)` 拒绝（401 / 429）。必须发生在读取请求体之前。
    async fn verify(
        &self,
        snapshot: &RemoteSettings,
        authorization: Option<&HeaderValue>,
        peer: IpAddr,
    ) -> Result<(), Response> {
        let now = Instant::now();
        if self.is_blocked(peer, now) {
            tracing::warn!("远程访问认证失败（{peer}）：失败次数过多，暂时封禁");
            return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        let Some((_, password)) = parse_basic(authorization) else {
            tracing::debug!("远程访问认证失败（{peer}）：Basic 凭据缺失或格式非法");
            self.note_failure(peer, now);
            return Err(unauthorized());
        };
        let digest = self.digest(&password);
        if self.cache_hit(digest, now) {
            self.clear_failures(peer);
            return Ok(());
        }
        // argon2 一次几十毫秒，放阻塞线程跑，不占异步运行时。
        let Ok(permit) = self.argon_slots.acquire().await else {
            return Err(StatusCode::INTERNAL_SERVER_ERROR.into_response());
        };
        // 限速只统计已完成的失败：拿到名额后复查一次，已被封禁的来源不再消耗 CPU。
        if self.is_blocked(peer, Instant::now()) {
            drop(permit);
            return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        // 设置里只有密码（没有用户名）；哈希为空或损坏一律判负。
        let password_hash = snapshot.password_hash.clone();
        let password = password.clone();
        let password_ok = match spawn_blocking(move || {
            !password_hash.is_empty()
                && PasswordHash::new(&password_hash).is_ok_and(|parsed| {
                    Argon2::default()
                        .verify_password(password.as_bytes(), &parsed)
                        .is_ok()
                })
        })
        .await
        {
            Ok(ok) => ok,
            Err(e) => {
                tracing::warn!("远程访问密码校验任务异常：{e}");
                return Err(StatusCode::INTERNAL_SERVER_ERROR.into_response());
            }
        };
        drop(permit);
        if !password_ok {
            tracing::warn!("远程访问认证失败（{peer}）：密码不匹配");
            self.note_failure(peer, Instant::now());
            return Err(unauthorized());
        }
        self.cache_insert(digest, Instant::now());
        self.clear_failures(peer);
        Ok(())
    }

    /// 密码变化后清空凭据缓存：旧密码的缓存命中绝不能放行新密码的请求。
    fn clear_cache(&self) {
        self.tables.lock().unwrap().cache.clear();
    }

    /// 密码摘要（128 位）：进程内随机键的 SipHash 跑两路（不同域分隔）。
    /// 用户名参与摘要之外的校验语义（本服务只认密码），摘要只覆盖密码。
    fn digest(&self, password: &str) -> [u64; 2] {
        [
            self.hasher.hash_one((0u8, password)),
            self.hasher.hash_one((1u8, password)),
        ]
    }

    fn cache_hit(&self, digest: [u64; 2], now: Instant) -> bool {
        let mut tables = self.tables.lock().unwrap();
        match tables.cache.get(&digest) {
            Some(&expires) if now < expires => {
                tables.cache.insert(digest, now + CACHE_TTL);
                true
            }
            Some(_) => {
                tables.cache.remove(&digest);
                false
            }
            None => false,
        }
    }

    fn cache_insert(&self, digest: [u64; 2], now: Instant) {
        let mut tables = self.tables.lock().unwrap();
        if tables.cache.insert(digest, now + CACHE_TTL).is_none() {
            tables.cache_order.push_back(digest);
        }
        while tables.cache_order.len() > CACHE_CAPACITY
            && let Some(oldest) = tables.cache_order.pop_front()
        {
            tables.cache.remove(&oldest);
        }
    }

    fn is_blocked(&self, peer: IpAddr, now: Instant) -> bool {
        let tables = self.tables.lock().unwrap();
        tables.failures.get(&peer).is_some_and(|times| {
            times
                .iter()
                .filter(|&&t| now.duration_since(t) < FAILURE_WINDOW)
                .count()
                >= FAILURE_LIMIT
        })
    }

    fn note_failure(&self, peer: IpAddr, now: Instant) {
        let mut tables = self.tables.lock().unwrap();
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

    fn clear_failures(&self, peer: IpAddr) {
        self.tables.lock().unwrap().failures.remove(&peer);
    }
}

/// 解析 `Authorization: Basic <base64(用户名:密码)>`（RFC 7617）。
///
/// 用户名随意（本服务只校验密码）；密码按 UTF-8 解码、依第一个冒号分隔。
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

fn unauthorized() -> Response {
    let mut response = StatusCode::UNAUTHORIZED.into_response();
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static(WWW_AUTHENTICATE),
    );
    response
}

// ---------- 当前生效设置的快照 ----------

/// 远程访问闸门：当前生效设置的快照 + 独立的认证表。
///
/// 分类与认证每次读取快照（`Arc<RemoteSettings>`，读多写少），设置经
/// `replace_settings` 落盘成功后由 [`RemoteGate::replace`] 刷新——IP /
/// 域名白名单与密码的变更立即生效，连接里不会持有过期的设置克隆。
pub struct RemoteGate {
    snapshot: std::sync::RwLock<Arc<RemoteSettings>>,
    auth: AuthGate,
}

impl RemoteGate {
    pub fn new(settings: &RemoteSettings) -> Self {
        Self {
            snapshot: std::sync::RwLock::new(Arc::new(settings.clone())),
            auth: AuthGate::new(),
        }
    }

    /// 当前生效的远程设置快照。
    pub fn snapshot(&self) -> Arc<RemoteSettings> {
        self.snapshot.read().unwrap().clone()
    }

    /// 替换快照（只在设置落盘成功后调用）；密码变化时清空凭据缓存。
    pub fn replace(&self, next: RemoteSettings) {
        let hash_changed = {
            let mut guard = self.snapshot.write().unwrap();
            let changed = guard.password_hash != next.password_hash;
            *guard = Arc::new(next);
            changed
        };
        if hash_changed {
            self.auth.clear_cache();
        }
    }

    /// 校验远程请求的 Basic 凭据（对齐当前快照里的密码哈希）。
    pub async fn authorize(
        &self,
        authorization: Option<&HeaderValue>,
        peer: IpAddr,
    ) -> Result<(), Response> {
        let snapshot = self.snapshot();
        self.auth.verify(&snapshot, authorization, peer).await
    }
}

#[cfg(test)]
mod tests {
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

    // ---- Basic 解析（只认密码） ----

    #[test]
    fn parses_any_username() {
        let value = HeaderValue::from_str(&format!("Basic {}", STANDARD.encode("whatever:secret")))
            .unwrap();
        assert_eq!(
            parse_basic(Some(&value)),
            Some(("whatever".into(), "secret".into()))
        );
    }

    #[test]
    fn rejects_malformed_authorization() {
        assert!(parse_basic(None).is_none());
        let bad = HeaderValue::from_static("Bearer xyz");
        assert!(parse_basic(Some(&bad)).is_none());
        let no_colon =
            HeaderValue::from_str(&format!("Basic {}", STANDARD.encode("secret"))).unwrap();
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

    async fn verify_with(hash: &'static str, header: Option<HeaderValue>) -> Result<(), Response> {
        let gate = RemoteGate::new(&RemoteSettings {
            password_hash: hash.to_string(),
            ..RemoteSettings::default()
        });
        gate.authorize(header.as_ref(), IpAddr::from([203, 0, 113, 7]))
            .await
    }

    #[tokio::test]
    async fn accepts_correct_password_with_any_username() {
        verify_with(sample_hash(), Some(basic("alice", "secret")))
            .await
            .expect("任意用户名 + 正确密码应放行");
        verify_with(sample_hash(), Some(basic("", "secret")))
            .await
            .expect("空用户名同样只看密码");
    }

    #[tokio::test]
    async fn rejects_wrong_password_with_401() {
        let response = verify_with(sample_hash(), Some(basic("alice", "bad")))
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
        verify_with("", Some(basic("alice", "secret")))
            .await
            .unwrap_err();
        verify_with("not-a-phc", Some(basic("alice", "secret")))
            .await
            .unwrap_err();
    }

    /// 达到失败上限后即使凭据正确也返回 429。
    #[tokio::test]
    async fn blocks_after_limit_failures() {
        let gate = RemoteGate::new(&RemoteSettings {
            password_hash: sample_hash().to_string(),
            ..RemoteSettings::default()
        });
        let peer = IpAddr::from([203, 0, 113, 8]);
        for _ in 0..FAILURE_LIMIT {
            // 错密码走完整 argon2 路径也要计数；这里用缺失头（快路径）灌满失败表。
            gate.authorize(None, peer).await.unwrap_err();
        }
        let response = gate
            .authorize(Some(&basic("alice", "secret")), peer)
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    /// 密码变更后凭据缓存被清空：旧密码不能靠缓存继续通过。
    #[tokio::test]
    async fn password_change_invalidates_cache() {
        let gate = RemoteGate::new(&RemoteSettings {
            password_hash: sample_hash().to_string(),
            ..RemoteSettings::default()
        });
        gate.authorize(
            Some(&basic("alice", "secret")),
            IpAddr::from([203, 0, 113, 9]),
        )
        .await
        .expect("首次校验通过");
        gate.replace(RemoteSettings {
            password_hash: hash_password("new-secret").expect("hash"),
            ..RemoteSettings::default()
        });
        gate.authorize(
            Some(&basic("alice", "secret")),
            IpAddr::from([203, 0, 113, 9]),
        )
        .await
        .expect_err("旧密码应失效");
        gate.authorize(
            Some(&basic("bob", "new-secret")),
            IpAddr::from([203, 0, 113, 9]),
        )
        .await
        .expect("新密码应通过");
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
}
