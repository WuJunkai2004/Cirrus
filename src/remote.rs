//! 远程访问闸门：主服务的连接层白名单、连接重置与远程会话认证。
//!
//! 主服务默认只对本机开放。开启远程访问后（白名单 IP / 域名 + 独立的 Basic
//! 访问密码），不合格的来源要被**连接重置**——不发任何 HTTP 字节，让端口
//! 表现得像没有服务在监听，不给扫描者任何指纹。
//!
//! 结构分三层：
//! - [`GatedListener`] / [`GatedStream`] / [`ConnInfo`]：连接层。accept 时先按
//!   对端 IP 过闸，不合格的直接重置（一个字节都不读）；读入请求头后中间件
//!   仍可经 [`ConnInfo`] 的重置标志把连接判死；
//! - [`AuthGate`]：远程会话的 Basic 认证（凭据缓存、失败限速、argon2 并发闸），
//!   与 WebDAV 的认证表完全独立。凭据有两种身份：**主人**（固定用户名
//!   [`OWNER_USERNAME`] + 访问密码，全权限）与**账号**（用户名 + 密码，要有
//!   `web` 权限，按权限受限、只看得到自己根文件夹内的东西），认证结果是一个
//!   [`Session`]；
//! - [`RemoteGate`]：当前生效的 [`RemoteSettings`] 与账号表的快照，设置变更后
//!   立即刷新，供 accept 与每个请求读取。
//!
//! [`Session`] 随请求传递（放进请求扩展），handler 据它判断权限与可见范围；
//! 路径是否落在根文件夹内由 [`path_in_root`] 判定。

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use argon2::password_hash::phc::PasswordHash;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ipnet::IpNet;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::spawn_blocking;

use crate::config::{Account, Permission, RemoteSettings};
use crate::error::ApiError;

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

// ---------- 远程会话认证（主人访问密码 / 账号） ----------

/// 主人身份的固定用户名（区分大小写）。
///
/// 主人不能只看密码：它一旦与某个子账号的密码相同，拿子账号的密码随便填个
/// 用户名就是主人权限。用户名固定成 `admin` 之后，还必须禁止账号表占用这个名字
/// （[`crate::api::accounts`] 的保留名校验）——认证先账号后主人，「同名账号 +
/// 相同密码」会把真正的主人挤成受限账号。保留名出现之前就在配置里的同名账号
/// 不迁移，照常按账号身份登录。
pub(crate) const OWNER_USERNAME: &str = "admin";

/// 访问密码 / 账号密码哈希成 argon2id 的 PHC 字符串（存进 `config.toml`，不存明文）。
pub fn hash_password(password: &str) -> Result<String, String> {
    if password.is_empty() {
        return Err("密码不能为空".into());
    }
    let hash = Argon2::default()
        .hash_password_with_salt(password.as_bytes(), &argon2::password_hash::generate_salt())
        .map_err(|e| format!("密码哈希失败：{e}"))?;
    Ok(hash.to_string())
}

// 与 WebDAV auth 相同量级的参数（独立副本，两边的表互不相通）；账号密码的哈希
// 由 `webdav::auth::hash_password` 生成，两边只共用 argon2 的校验器。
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

/// 远程会话认证表：凭据摘要缓存 + 失败限速 + argon2 并发闸。
///
/// 与 WebDAV 的 [`crate::webdav::auth::AuthState`] 完全独立：一边的失败
/// 不计入另一边的封禁，凭据缓存也互不相通。
struct AuthGate {
    /// 校验通过后凭据的 128 位带键摘要进缓存（不存密码明文），值是它换来的会话。
    tables: Mutex<AuthTables>,
    /// 摘要的哈希键（进程内随机）：攻击者无法离线预计算摘要碰撞。
    hasher: RandomState,
    argon_slots: tokio::sync::Semaphore,
}

#[derive(Default)]
struct AuthTables {
    cache: HashMap<[u64; 2], (Instant, Session)>,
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

    /// 校验一次 Basic 凭据：`Ok(会话)` 放行；`Err(响应)` 拒绝（401 / 429 / 500）。
    /// 必须发生在读取请求体之前。
    ///
    /// 身份有两种，见 [`AuthGate::check_credentials`]：账号（用户名 + 密码，要有
    /// `web` 权限）或主人（固定用户名 [`OWNER_USERNAME`] + 访问密码）。缓存只认
    /// 「用户名 + 密码」的摘要，命中即放行——账号表或密码一变，
    /// [`RemoteGate::replace`] 会清空缓存。
    async fn verify(
        &self,
        snapshot: &RemoteSettings,
        accounts: &[Account],
        authorization: Option<&HeaderValue>,
        peer: IpAddr,
    ) -> Result<Session, Response> {
        let now = Instant::now();
        if self.is_blocked(peer, now) {
            tracing::warn!("远程访问认证失败（{peer}）：失败次数过多，暂时封禁");
            return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        let Some((user, password)) = parse_basic(authorization) else {
            tracing::debug!("远程访问认证失败（{peer}）：Basic 凭据缺失或格式非法");
            self.note_failure(peer, now);
            return Err(unauthorized());
        };
        let digest = self.digest(&user, &password);
        if let Some(session) = self.cache_hit(digest, now) {
            self.clear_failures(peer);
            return Ok(session);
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
        // 设置里的密码哈希为空或损坏一律判负（见 check_credentials）。
        let session = self
            .check_credentials(snapshot, accounts, &user, &password)
            .await;
        drop(permit);
        match session {
            Ok(Some(session)) => {
                self.cache_insert(digest, session.clone(), Instant::now());
                self.clear_failures(peer);
                Ok(session)
            }
            Ok(None) => {
                tracing::warn!("远程访问认证失败（{peer}）：用户名或密码不匹配");
                self.note_failure(peer, Instant::now());
                Err(unauthorized())
            }
            Err(response) => Err(response),
        }
    }

    /// 依次校验：先账号（用户名精确匹配、能登网页、密码对得上），再主人（用户名
    /// 必须精确等于 [`OWNER_USERNAME`] + 访问密码）。都不对返回 `Ok(None)`；
    /// `Err` 只用于校验任务本身异常。
    async fn check_credentials(
        &self,
        snapshot: &RemoteSettings,
        accounts: &[Account],
        user: &str,
        password: &str,
    ) -> Result<Option<Session>, Response> {
        // 用户名精确匹配（区分大小写，与 WebDAV 认证一致）；唯一性是大小写不敏感的，
        // 所以最多命中一个。没有 `web` 权限的账号不能登网页，当它不存在。
        if let Some(account) = accounts.iter().find(|a| a.web() && a.name == user)
            && verify_hash(password, &account.password_hash).await?
        {
            return Ok(Some(Session::account(account)));
        }
        // 主人只认固定用户名：其它用户名即使密码正确也判负（走调用方的失败路径，
        // 日志只报「用户名或密码不匹配」，不多花一次 argon2 校验）。
        if user == OWNER_USERNAME && verify_hash(password, &snapshot.password_hash).await? {
            return Ok(Some(Session::owner_remote()));
        }
        Ok(None)
    }

    /// 账号表或密码变化后清空凭据缓存：被删掉 / 改过权限的账号、换掉的旧密码，
    /// 缓存里的旧凭据绝不能继续放行。
    fn clear_cache(&self) {
        self.tables.lock().unwrap().cache.clear();
    }

    /// 凭据摘要（128 位）：进程内随机键的 SipHash 跑两路（不同域分隔）。
    /// 摘要覆盖用户名与密码：身份由两者共同决定，任一不同都要重新校验。
    fn digest(&self, user: &str, password: &str) -> [u64; 2] {
        [
            self.hasher.hash_one((0u8, user, password)),
            self.hasher.hash_one((1u8, user, password)),
        ]
    }

    fn cache_hit(&self, digest: [u64; 2], now: Instant) -> Option<Session> {
        let mut tables = self.tables.lock().unwrap();
        let (expires, session) = tables.cache.get(&digest)?;
        if now < *expires {
            let session = session.clone();
            tables
                .cache
                .insert(digest, (now + CACHE_TTL, session.clone()));
            Some(session)
        } else {
            tables.cache.remove(&digest);
            None
        }
    }

    fn cache_insert(&self, digest: [u64; 2], session: Session, now: Instant) {
        let mut tables = self.tables.lock().unwrap();
        if tables
            .cache
            .insert(digest, (now + CACHE_TTL, session))
            .is_none()
        {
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

/// 在阻塞线程里用 argon2 校验一个明文密码是否匹配 PHC 哈希串。
/// 哈希为空或不是合法的 PHC 串一律判负（`Ok(false)`）；`Err` 只用于任务异常。
async fn verify_hash(password: &str, password_hash: &str) -> Result<bool, Response> {
    let password = password.to_string();
    let password_hash = password_hash.to_string();
    match spawn_blocking(move || {
        PasswordHash::new(&password_hash).is_ok_and(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
    })
    .await
    {
        Ok(ok) => Ok(ok),
        Err(e) => {
            tracing::warn!("远程访问密码校验任务异常：{e}");
            Err(StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
    }
}

// ---------- 会话（认证结果）与根文件夹限定 ----------

/// 账号会话的可见范围与权限；本机 / 主人会话没有这一层。
#[derive(Debug, Clone, PartialEq, Eq)]
struct AccountScope {
    name: String,
    /// 根文件夹（云端路径，`/` = 整个云盘）。
    root: Arc<str>,
    permissions: Vec<Permission>,
}

/// 这条请求是以谁的身份进来的：认证后放进请求扩展，handler 据此判断
/// 「能不能做」（[`Session::has`]）与「看不看得到」（[`Session::check_path`]）。
///
/// - 本机直连 / 远程主人（访问密码）：全权限、不限定范围；两者只差
///   [`Session::is_remote`]——依赖本机桌面的接口对远程一律不可用，主人也一样；
/// - 远程账号：按权限受限，且只看得到自己根文件夹内的东西。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    remote: bool,
    account: Option<AccountScope>,
}

impl Session {
    /// 本机直连。
    pub fn local() -> Self {
        Self {
            remote: false,
            account: None,
        }
    }

    /// 远程会话 + 访问密码（主人；登录用户名必须是 [`OWNER_USERNAME`]）。
    pub fn owner_remote() -> Self {
        Self {
            remote: true,
            account: None,
        }
    }

    /// 远程会话 + 账号（权限表原样保存，判断时认隐含项）。
    fn account(account: &Account) -> Self {
        Self {
            remote: true,
            account: Some(AccountScope {
                name: account.name.clone(),
                root: account.root.as_str().into(),
                permissions: account.permissions.clone(),
            }),
        }
    }

    /// 是否远程会话（本机桌面相关接口对远程一律不可用）。
    pub fn is_remote(&self) -> bool {
        self.remote
    }

    /// 是否账号会话（按权限受限、限定在根文件夹内）。
    pub fn is_account(&self) -> bool {
        self.account.is_some()
    }

    /// 账号名（只有账号会话有）。
    pub fn account_name(&self) -> Option<&str> {
        self.account.as_ref().map(|a| a.name.as_str())
    }

    /// 可见范围的顶：本机 / 主人是 `/`，账号是它的根文件夹。
    pub fn root(&self) -> &str {
        self.account.as_ref().map_or("/", |a| &a.root)
    }

    /// 可见范围是否比整个云盘小（账号的根文件夹不是 `/`）。
    pub fn scoped(&self) -> bool {
        self.root() != "/"
    }

    /// 是否有某项权限：本机 / 主人恒有；账号按权限表沿隐含链认整条
    /// （没补齐隐含项也认：只有 `web-manage` 也算能上传）。
    pub fn has(&self, permission: Permission) -> bool {
        self.account
            .as_ref()
            .is_none_or(|a| a.permissions.iter().any(|p| p.implies(permission)))
    }

    /// 路径必须落在可见范围内：账号会话限定在自己的根文件夹内（见 [`path_in_root`]），
    /// 本机 / 主人不检查。越界返回 403 `out_of_scope`。
    pub fn check_path(&self, path: &str) -> Result<(), ApiError> {
        if self.account.is_some() && !path_in_root(self.root(), path) {
            tracing::warn!(
                "已拒绝账号会话访问根文件夹之外的路径（账号 {}）",
                self.account_name().unwrap_or("?")
            );
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "out_of_scope",
                "超出账号的根文件夹",
            ));
        }
        Ok(())
    }

    /// `/api/auth/status` 里 `session` 字段的形态：不外泄密码哈希；权限给补齐
    /// 隐含项之后的集合（本机 / 主人 = 全部）。
    pub fn info(&self) -> SessionInfo {
        match &self.account {
            None => SessionInfo {
                kind: if self.remote {
                    SessionKind::Owner
                } else {
                    SessionKind::Local
                },
                name: None,
                root: "/".to_string(),
                permissions: crate::config::ALL_PERMISSIONS.to_vec(),
            },
            Some(a) => SessionInfo {
                kind: SessionKind::Account,
                name: Some(a.name.clone()),
                root: a.root.to_string(),
                permissions: crate::config::normalize_permissions(&a.permissions),
            },
        }
    }
}

/// 会话种类（`SessionInfo` 的 `kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    /// 本机直连。
    Local,
    /// 远程会话 + 访问密码（主人，全权限）。
    Owner,
    /// 远程会话 + 账号（按权限受限、限定在根文件夹内）。
    Account,
}

/// `/api/auth/status` 里 `session` 字段的形态：会话的种类 / 名字 / 根文件夹 / 权限。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SessionInfo {
    /// 会话的种类：本机 / 主人 / 账号。
    pub kind: SessionKind,
    /// 账号会话的账号名；本机 / 主人会话为 null。
    pub name: Option<String>,
    /// 可见范围的顶：本机 / 主人是 `/`，账号是它的根文件夹。
    pub root: String,
    /// 补齐隐含项之后的权限集合（本机 / 主人 = 全部）。
    pub permissions: Vec<Permission>,
}

/// 路径是否落在根文件夹内（纯函数）：两边都按 `/` 切段比较，根为 `/` 恒真。
///
/// 路径必须以 `/` 开头，匹配完根文件夹的各段之后不能再有 `.` / `..` 段——账号
/// 会话里不替云端做路径规范化，含点段的路径一律当作出界（`/相册/../手机图片`
/// 到了云端可能被解析到根外）。根文件夹自己带点段（手改坏的配置）时什么都
/// 匹配不上：只会更严，不会更松。尾斜杠与连续斜杠不影响。
pub fn path_in_root(root: &str, path: &str) -> bool {
    if root == "/" {
        return true;
    }
    if !path.starts_with('/') || root.split('/').any(|s| s == "." || s == "..") {
        return false;
    }
    let mut segments = path.split('/').filter(|s| !s.is_empty());
    for expected in root.split('/').filter(|s| !s.is_empty()) {
        match segments.next() {
            Some(actual) if actual == expected => {}
            _ => return false,
        }
    }
    segments.all(|s| s != "." && s != "..")
}

/// 解析 `Authorization: Basic <base64(用户名:密码)>`（RFC 7617）。
///
/// 用户名决定身份（账号按它查找；主人只认 [`OWNER_USERNAME`]）；按 UTF-8 解码、
/// 依第一个冒号分隔（密码本身允许含冒号）。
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

/// 远程访问闸门：当前生效的设置与账号表快照 + 独立的认证表。
///
/// 分类与认证每次读取快照（`Arc`，读多写少），设置经 `AppState::replace_settings`
/// 落盘成功后由 [`RemoteGate::replace`] 刷新——IP / 域名白名单、密码与账号表的
/// 变更立即生效，连接里不会持有过期的设置克隆。
pub struct RemoteGate {
    snapshot: RwLock<Arc<RemoteSettings>>,
    accounts: RwLock<Arc<Vec<Account>>>,
    auth: AuthGate,
}

impl RemoteGate {
    pub fn new(settings: &RemoteSettings, accounts: &[Account]) -> Self {
        Self {
            snapshot: RwLock::new(Arc::new(settings.clone())),
            accounts: RwLock::new(Arc::new(accounts.to_vec())),
            auth: AuthGate::new(),
        }
    }

    /// 当前生效的远程设置快照。
    pub fn snapshot(&self) -> Arc<RemoteSettings> {
        self.snapshot.read().unwrap().clone()
    }

    /// 当前生效的账号表快照。
    pub fn accounts(&self) -> Arc<Vec<Account>> {
        self.accounts.read().unwrap().clone()
    }

    /// 替换快照（只在设置落盘成功后调用）；密码或账号表有变化时清空凭据缓存——
    /// 被删掉 / 改过权限的账号、换掉的旧密码，缓存里的旧凭据绝不能继续放行。
    pub fn replace(&self, next: RemoteSettings, accounts: Vec<Account>) {
        let password_changed = {
            let mut guard = self.snapshot.write().unwrap();
            let changed = guard.password_hash != next.password_hash;
            *guard = Arc::new(next);
            changed
        };
        let accounts_changed = {
            let mut guard = self.accounts.write().unwrap();
            let changed = guard.as_slice() != accounts.as_slice();
            *guard = Arc::new(accounts);
            changed
        };
        if password_changed || accounts_changed {
            self.auth.clear_cache();
        }
    }

    /// 校验远程请求的 Basic 凭据（对齐当前快照）：`Ok(会话)` 放行，
    /// `Err(响应)` 拒绝（401 / 429 / 500）。
    pub async fn authorize(
        &self,
        authorization: Option<&HeaderValue>,
        peer: IpAddr,
    ) -> Result<Session, Response> {
        let snapshot = self.snapshot();
        let accounts = self.accounts();
        self.auth
            .verify(&snapshot, &accounts, authorization, peer)
            .await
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

    // ---- Basic 解析 ----

    #[test]
    fn parses_utf8_username() {
        let value = HeaderValue::from_str(&format!("Basic {}", STANDARD.encode("网关用户:secret")))
            .unwrap();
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

    async fn verify_with(
        hash: &'static str,
        header: Option<HeaderValue>,
    ) -> Result<Session, Response> {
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
        assert!(session.has(Permission::WebManage));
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
                &[Permission::Web, Permission::WebUpload],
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
        assert!(session.has(Permission::Web));
        assert!(session.has(Permission::WebUpload));
        assert!(!session.has(Permission::WebManage));
        assert!(!session.has(Permission::DavRead));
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

    /// 没有 `web` 权限的账号登不了网页：密码对也 401。
    #[tokio::test]
    async fn account_without_web_cannot_log_in() {
        let gate = RemoteGate::new(
            &RemoteSettings::default(),
            &[account(
                "id001",
                "davonly",
                hash_password("dav-secret").expect("hash"),
                "/",
                &[Permission::DavRead, Permission::DavWrite],
            )],
        );
        let response = gate
            .authorize(
                Some(&basic("davonly", "dav-secret")),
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
                &[Permission::Web],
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
                &[Permission::Web],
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
                &[Permission::Web],
            )],
        );
        let peer = IpAddr::from([203, 0, 113, 13]);
        let header = basic("alice", "alice-secret");
        let first = gate.authorize(Some(&header), peer).await.unwrap();
        assert!(first.has(Permission::Web));
        assert!(!first.has(Permission::WebManage));
        // 同一账号、同一密码，加了权限：缓存里的旧会话不能再放行。
        gate.replace(
            RemoteSettings::default(),
            vec![account(
                "id001",
                "alice",
                alice_hash,
                "/相册",
                &[Permission::Web, Permission::WebManage],
            )],
        );
        let second = gate.authorize(Some(&header), peer).await.unwrap();
        assert!(second.has(Permission::WebManage));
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
                permissions: vec![Permission::Web],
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
                    "dav-read",
                    "dav-write",
                    "web",
                    "web-upload",
                    "web-delete",
                    "web-manage",
                ],
            })
        );
        assert_eq!(Session::owner_remote().info().kind, SessionKind::Owner);
        assert_eq!(Session::owner_remote().info().name, None);
        assert_eq!(Session::owner_remote().info().root, "/");

        let account_session = Session::account(&Account {
            name: "alice".into(),
            root: "/相册".into(),
            permissions: vec![Permission::WebUpload],
            ..Account::default()
        })
        .info();
        assert_eq!(
            serde_json::to_value(&account_session).unwrap(),
            serde_json::json!({
                "kind": "account",
                "name": "alice",
                "root": "/相册",
                "permissions": ["web", "web-upload"],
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
}
