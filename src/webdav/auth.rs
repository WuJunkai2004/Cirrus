//! WebDAV 的 Basic 认证：解析、密码校验（argon2id）与失败限速。
//!
//! 服务挂在主服务的 `/dav` 路径下，可能经远程访问暴露到公网，按不可信
//! 输入对待：
//! - 凭据校验必须在读取请求体之前完成；
//! - 日志里绝不出现 `Authorization` 头和密码明文；
//! - 同一来源连续失败要限速，防止在线爆破。
//!
//! 与主服务远程访问的密码校验（`remote.rs` 的 `AuthGate`）完全独立：
//! 各有各的账号表、凭据缓存与失败限速。`/dav` 路径对浏览器规则让路后
//! （见 `guard.rs::is_dav`），这里的 Basic 认证就是 WebDAV 唯一的防线。
//!
//! 校验顺序刻意设计为：封禁表（429）→ 解析头（401）→ 内存缓存 →
//! argon2 校验。argon2 单次要几十毫秒，只有缓存未命中才算；校验成功
//! 后把凭据的 128 位摘要记入带 TTL 的缓存，缓存里不存密码明文。

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use argon2::password_hash::phc::PasswordHash;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};

use crate::core::config::Account;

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
/// 全局同时进行的 argon2 校验上限：每个约占 19 MiB、几十毫秒 CPU，
/// 不设上限的话未认证的请求就能把 CPU 吃光。
const ARGON_CONCURRENCY: usize = 8;

/// 认证通过后放进请求扩展的用户标识；分发层据此选择对应的 dav 处理器。
#[derive(Debug, Clone)]
pub struct AuthedUser {
    pub id: String,
}

/// 一个可登录账号的凭据（账号表里带 WebDAV 权限的那些）。
struct Credential {
    /// 账号的稳定 id（分发层据此选处理器）。
    id: String,
    username: String,
    password_hash: Arc<str>,
}

/// WebDAV 认证状态：一份 [`crate::webdav::DavService`] 快照里随账号表一起
/// 构建的认证表。凭据变更（改名 / 改密码 / 账号增删）必然伴随快照整体
/// 替换，旧缓存随旧快照一起丢弃，不需要额外的失效逻辑。
pub struct AuthState {
    /// 能登 WebDAV 的账号；用户名精确匹配（区分大小写）。
    accounts: Vec<Credential>,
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
    /// 由账号表构建认证状态：只有带 WebDAV 权限的账号能登 `/dav`（其余的当不存在，
    /// 401）；一个能登的都没有、密码哈希不合法或用户名 / id 冲突时返回 `Err`。
    pub fn new(all: &[Account]) -> Result<Self, String> {
        let accounts: Vec<&Account> = all
            .iter()
            .filter(|a| a.dav_readable() || a.dav_writable())
            .collect();
        // 一个能登 WebDAV 的账号都没有就拒绝开启：Basic 认证是 `/dav` 唯一的防线。
        if accounts.is_empty() {
            return Err("没有任何 WebDAV 账号，拒绝开启无认证的服务".into());
        }
        let accounts = accounts
            .into_iter()
            .map(|user| {
                // 提前校验 PHC 串：配置被改坏时在启动期就暴露，而不是每个请求都 401。
                if PasswordHash::new(&user.password_hash).is_err() {
                    return Err(format!(
                        "账号「{}」的密码哈希不是合法的 PHC 字符串",
                        user.name
                    ));
                }
                Ok(Credential {
                    id: user.id.clone(),
                    username: user.name.clone(),
                    password_hash: user.password_hash.as_str().into(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        // 用户名大小写不敏感地唯一（接口创建时已保证，这里兜底手改的配置文件）。
        let mut seen = std::collections::HashSet::new();
        for account in &accounts {
            if !seen.insert(account.username.to_lowercase()) {
                return Err(format!("WebDAV 用户名重复：{}", account.username));
            }
        }
        // 用户 id 同样要唯一且非空：分发层按 id 选处理器，撞车会被分到
        // 别的账号的根目录。
        let mut ids = std::collections::HashSet::new();
        for account in &accounts {
            if account.id.is_empty() || !ids.insert(account.id.as_str()) {
                return Err(format!("WebDAV 账号 id 重复或为空：{}", account.username));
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

    /// 认证一条 `/dav` 请求：除 `OPTIONS`（WebDAV 客户端用它探测服务器能力）外
    /// 一律要求 Basic 凭据。校验在把请求交给下游之前完成——此时请求体一个
    /// 字节都没被读过，未认证的 PUT 不会往磁盘写任何临时文件。
    ///
    /// 成功时把 [`AuthedUser`] 放进请求扩展（分发层据此选账号的处理器）；
    /// 失败时返回 `Err(响应)`（401 / 429 / 500），调用方直接把它发回去。
    pub async fn authenticate(&self, req: &mut Request, peer: IpAddr) -> Result<(), Response> {
        if req.method() == Method::OPTIONS {
            return Ok(());
        }
        match self
            .verify_basic(req.headers().get(header::AUTHORIZATION), peer)
            .await
        {
            // 用户标识放进请求扩展，分发层据此选择该账号的 dav 处理器。
            Ok(id) => {
                req.extensions_mut().insert(AuthedUser { id });
                Ok(())
            }
            Err(response) => Err(response),
        }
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
#[path = "../../test/webdav/auth.rs"]
mod tests;
