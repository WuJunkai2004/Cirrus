//! 应用共享状态：cloud139 客户端、凭据与自动续期、任务注册表、
//! 同步计划表与 SSE 广播通道。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::{Mutex as AsyncMutex, broadcast};
use uuid::Uuid;

use axum::http::StatusCode;
use cloud139::auth::{RefreshOptions, refresh_token_if_due};
use cloud139::progress::Progress;
use cloud139::{
    Cloud139, Config as CloudConfig, Entry,
    list::{ListOptions, ThumbnailMode},
};

use crate::core::config::{self, AppSettings, WebdavSettings};
use crate::core::error::{ApiError, ApiResult};
use crate::core::transfer::{Transfer, TransferKind};
use crate::utils::progress::FileProgress;

/// SSE 事件通道容量（慢消费者由 broadcast 丢弃并提示 lagged）。
const EVENT_CHANNEL: usize = 256;

/// SSE `transfer` 事件的载荷：任务快照 JSON + 发起账号名。
///
/// 广播小结构而不是裸 JSON 文本，订阅方（SSE / 托盘）按发起者过滤：
/// 账号会话只收自己发起的任务事件。
#[derive(Debug, Clone)]
pub struct TransferEvent {
    /// 任务快照的 JSON 文本（与 REST 的任务列表同形）。
    pub json: String,
    /// 发起这次传输的账号名；`None` = 本机 / 主人 / 同步任务发起（全员可见）。
    pub owner: Option<String>,
}

/// 缩略图缓存目录体积上限。
const THUMBS_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// 预览原图缓存目录体积上限（原图一张可达数 MB，放任不管会无限累积）。
const PREVIEW_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// 两次缓存清理之间的最小间隔（节流：10 分钟内最多触发一次）。
const CACHE_TRIM_INTERVAL: Duration = Duration::from_secs(10 * 60);

pub struct AppState {
    /// 实际绑定的端口。
    pub port: u16,
    /// 应用设置（`config.toml`）：整体替换，经 [`AppState::replace_settings`] 先落盘再更新。
    pub settings: RwLock<AppSettings>,
    pub config_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub uploads_dir: PathBuf,
    pub thumbs_dir: PathBuf,
    pub preview_dir: PathBuf,
    pub credentials_path: PathBuf,
    /// 当前凭据（续期后整体替换）。
    credentials: RwLock<Option<Arc<CloudConfig>>>,
    /// 共享客户端（无进度工厂，用于轻量 REST 操作）。
    client: RwLock<Option<Arc<Cloud139>>>,
    /// 凭据续期单飞锁，防止并发重复刷新。
    refresh_lock: AsyncMutex<()>,
    /// 传输任务注册表。
    pub transfers: Mutex<HashMap<Uuid, Arc<Transfer>>>,
    /// 已生成的同步计划（`SyncPlan` 不可 Clone，执行时 `remove` 取走）。
    pub sync_plans: Mutex<HashMap<Uuid, crate::service::sync::StoredSyncPlan>>,
    /// 浏览器上传登记时定下的计划（`POST /api/upload/begin`），数据请求认领任务时取走。
    pub upload_plans: Mutex<HashMap<Uuid, crate::service::upload::UploadPlan>>,
    /// 云端目录列表 TTL 缓存（进目录零等待的关键）。
    pub list_cache: crate::utils::list_cache::ListCache,
    /// SSE 广播。
    pub events_tx: broadcast::Sender<TransferEvent>,
    /// 上次触发缓存清理的时刻（节流用）。
    last_cache_trim: Mutex<Option<Instant>>,
    /// 当前生效的 WebDAV 设置（与 `config.toml` 同步）。
    pub webdav_settings: RwLock<WebdavSettings>,
    /// 当前生效的 WebDAV 服务快照；`None` = 服务关闭（`/dav` 一律 404 空体）。
    /// 每个请求都要读，用读写锁；`Arc` 让已经拿到快照的请求用旧快照处理完。
    pub webdav: RwLock<Option<Arc<crate::webdav::DavService>>>,
    /// 远程访问闸门：当前生效设置快照 + 独立认证表（设置落盘成功后刷新）。
    /// `Arc` 便于克隆进监听与中间件。
    pub remote: Arc<crate::security::remote::RemoteGate>,
    /// 主服务监听重绑请求的发送端（接收端在 `serve_loop`）。
    pub rebind_tx: tokio::sync::mpsc::UnboundedSender<crate::RebindRequest>,
}

impl AppState {
    /// 构建状态：创建缓存目录并尝试加载已保存的凭据。
    pub fn build(
        port: u16,
        settings: AppSettings,
        config_dir: PathBuf,
        cache_dir: PathBuf,
        rebind_tx: tokio::sync::mpsc::UnboundedSender<crate::RebindRequest>,
    ) -> Arc<Self> {
        let downloads_dir = cache_dir.join("downloads");
        let uploads_dir = cache_dir.join("uploads");
        let thumbs_dir = cache_dir.join("thumbs");
        let preview_dir = cache_dir.join("preview");
        for dir in [&downloads_dir, &uploads_dir, &thumbs_dir, &preview_dir] {
            if let Err(e) = std::fs::create_dir_all(dir) {
                tracing::warn!("无法创建缓存目录 {}：{e}", dir.display());
            }
        }
        // 上传暂存目录里只剩得上次进程被杀 / 崩溃时留下的半截文件（正常收尾都会删）：
        // 启动时没有在途请求，整个清空，别让它们一直占着磁盘。
        clear_dir_contents(&uploads_dir);
        let credentials_path = config_dir.join("credentials.toml");
        let webdav_settings = RwLock::new(settings.webdav.clone());
        let remote = Arc::new(crate::security::remote::RemoteGate::new(
            &settings.remote,
            &settings.accounts,
        ));
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL);
        let state = Arc::new(Self {
            port,
            settings: RwLock::new(settings),
            config_dir,
            cache_dir,
            downloads_dir,
            uploads_dir,
            thumbs_dir,
            preview_dir,
            credentials_path: credentials_path.clone(),
            credentials: RwLock::new(None),
            client: RwLock::new(None),
            refresh_lock: AsyncMutex::new(()),
            transfers: Mutex::new(HashMap::new()),
            sync_plans: Mutex::new(HashMap::new()),
            upload_plans: Mutex::new(HashMap::new()),
            list_cache: crate::utils::list_cache::ListCache::new(),
            events_tx,
            last_cache_trim: Mutex::new(None),
            webdav_settings,
            webdav: RwLock::new(None),
            remote,
            rebind_tx,
        });
        // 恢复已保存的凭据。
        if let Some(config) = config::load_credentials(&credentials_path) {
            match Cloud139::new(config.clone()) {
                Ok(client) => {
                    *state.credentials.write().unwrap() = Some(Arc::new(config));
                    *state.client.write().unwrap() = Some(Arc::new(client));
                    tracing::info!("已加载保存的 139 凭据");
                }
                Err(e) => tracing::warn!("已保存的凭据无效，忽略：{e}"),
            }
        }
        state
    }

    pub fn credentials(&self) -> Option<Arc<CloudConfig>> {
        self.credentials.read().unwrap().clone()
    }

    pub fn logged_in(&self) -> bool {
        self.credentials.read().unwrap().is_some()
    }

    /// 替换应用设置：先落盘，成功后才更新内存；失败时内存保持不变。
    ///
    /// 派生的几份副本在这里一起刷新，调用方不用（也不要）自己同步：
    /// `webdav_settings`（WebDAV 开关）与远程访问闸门的快照（白名单、密码、
    /// 账号表——账号有变化时闸门会清空凭据缓存）。WebDAV 服务快照（`webdav`）
    /// 不在这里重建，由改账号 / 开关的接口自己按「先构建、再落盘、后替换」处理。
    ///
    /// `next` 里要保留的字段请先 `let base = self.settings.read().unwrap().clone();`——
    /// 把 `settings.read()` 直接写进本函数的实参，读锁会活到语句结束并与内部写锁自锁。
    pub fn replace_settings(&self, next: AppSettings) -> std::io::Result<()> {
        config::save_settings(&self.config_dir, &next)?;
        *self.webdav_settings.write().unwrap() = next.webdav.clone();
        self.remote
            .replace(next.remote.clone(), next.accounts.clone());
        *self.settings.write().unwrap() = next;
        Ok(())
    }

    fn shared_client(&self) -> Option<Arc<Cloud139>> {
        self.client.read().unwrap().clone()
    }

    /// 安装新凭据（登录或续期）：原子写盘并重建客户端。
    pub async fn install_credentials(&self, config: CloudConfig) -> Result<(), ApiError> {
        let path = self.credentials_path.clone();
        config::save_credentials(path, config.clone())
            .await
            .map_err(|e| ApiError::internal(format!("保存凭据失败：{e}")))?;
        let client = Cloud139::new(config.clone())?;
        *self.credentials.write().unwrap() = Some(Arc::new(config));
        *self.client.write().unwrap() = Some(Arc::new(client));
        Ok(())
    }

    /// 清除凭据（内存 + 磁盘）。
    pub async fn clear_credentials(&self) {
        *self.credentials.write().unwrap() = None;
        *self.client.write().unwrap() = None;
        let _ = tokio::fs::remove_file(&self.credentials_path).await;
    }

    /// 返回最新的凭据：临近过期时单飞续期并持久化。
    pub async fn fresh_config(&self) -> Result<CloudConfig, ApiError> {
        let _guard = self.refresh_lock.lock().await;
        let config = self.credentials().ok_or_else(ApiError::not_logged_in)?;
        if !config.is_token_refresh_due() {
            return Ok((*config).clone());
        }
        // cloud139 的 future 在 5.0 已满足 Send（上游有测试锁定），但桥接
        // 运行模型保持不变：续期请求与其他库调用一样经阻塞线程 + block_on。
        let current = (*config).clone();
        let for_refresh = current.clone();
        // 显式标注：1.92 对该闭包的推断不再收敛（1.88 可省略）。
        let refreshed: Option<CloudConfig> = self
            .blocking(move || {
                tokio::runtime::Handle::current().block_on(refresh_token_if_due(
                    &for_refresh,
                    RefreshOptions::default(),
                ))
            })
            .await??;
        match refreshed {
            Some(new) => {
                tracing::info!("cloud139 Token 已自动续期");
                self.install_credentials(new.clone()).await?;
                Ok(new)
            }
            None => Ok(current),
        }
    }

    /// 返回共享客户端：临近过期时先续期。
    pub async fn client(&self) -> Result<Arc<Cloud139>, ApiError> {
        if let (Some(config), Some(client)) = (self.credentials(), self.shared_client())
            && !config.is_token_refresh_due()
        {
            return Ok(client);
        }
        self.fresh_config().await?;
        self.shared_client().ok_or_else(ApiError::not_logged_in)
    }

    /// 目录全量条目：优先 TTL 缓存；未命中时自动翻页拉全后写入缓存。
    /// 返回 (库归一化路径, 全量条目)。
    pub async fn dir_items(self: &Arc<Self>, dir: &str) -> ApiResult<(String, Arc<Vec<Entry>>)> {
        if let Some(items) = self.list_cache.get(dir) {
            // 命中路径同样要过墓碑：刚删除 / 移走的条目可能还在缓存列表里。
            let items = self.list_cache.filter_tombstones(dir, items);
            return Ok((crate::utils::list_cache::cache_key(dir), items));
        }
        let (normalized, items) = self.fetch_dir_items(dir).await?;
        self.list_cache.insert(dir, items.clone());
        // 新拉取的列表也可能带着云端滞后的旧条目，返回前同样过墓碑
        // （缓存里保留原始列表，墓碑过期后无需重拉即可恢复显示）。
        let items = self.list_cache.filter_tombstones(dir, Arc::new(items));
        Ok((normalized, items))
    }

    /// 目标目录的实时条目名集合（上传的覆盖判定用）：绕过 TTL 缓存直接向云端
    /// 翻页拉全，再按墓碑过滤。两个方向都要想清楚——
    /// - 缓存可能落后 TTL 5 分钟（手机端刚建的条目缓存里没有），用它判
    ///   「不存在」会放走真正的覆盖，所以判定必须实时拉取；
    /// - 墓碑要照常生效：刚删掉的名字视为不存在（云端列表最终一致滞后期间
    ///   仍会返回它），「删了马上重传同名」不该被挡。
    ///
    /// 目标目录在云端还不存在时按空集处理：目录拖拽上传的中间目录由上传任务
    /// 自己逐级建出来，新文件夹里不可能有东西，不能因此拒掉整批上传。
    /// 其余错误（未登录、网络故障）原样上抛——判不了「不存在」就不放行。
    pub async fn fresh_dir_names(self: &Arc<Self>, dir: &str) -> ApiResult<HashSet<String>> {
        Ok(self
            .fresh_dir_items(dir)
            .await?
            .into_iter()
            .map(|item| item.name)
            .collect())
    }

    /// [`Self::fresh_dir_names`] 的完整条目版（带大小与类型，上传登记时判
    /// 「同名条目是不是上次传上去的」要用）。
    pub async fn fresh_dir_items(self: &Arc<Self>, dir: &str) -> ApiResult<Vec<Entry>> {
        let items = match self.fetch_dir_items(dir).await {
            Ok((_, items)) => items,
            // 库解析不到这个路径时抛 FileNotFound（→ 404 not_found）。
            Err(e) if e.status == StatusCode::NOT_FOUND && e.code == "not_found" => Vec::new(),
            Err(e) => return Err(e),
        };
        let filtered = self.list_cache.filter_tombstones(dir, Arc::new(items));
        Ok(Arc::try_unwrap(filtered).unwrap_or_else(|items| (*items).clone()))
    }

    /// 向云端翻页拉全一个目录的条目（不经缓存）。返回 (库归一化路径, 全量条目)。
    async fn fetch_dir_items(self: &Arc<Self>, dir: &str) -> ApiResult<(String, Vec<Entry>)> {
        let client = Arc::clone(&self.client().await?);
        let dir_owned = dir.to_string();
        Ok(self
            .blocking(move || {
                tokio::runtime::Handle::current().block_on(async move {
                    let mut page = 1i32;
                    let mut items: Vec<Entry> = Vec::new();
                    loop {
                        // 缩略图直链只有列表响应能提供：4.x 的列表请求总是带
                        // Small/Large，5.0 改为按需（默认 None），这里显式
                        // 维持原有行为。
                        let options = ListOptions::default()
                            .with_page(page)
                            .with_page_size(500)
                            .with_thumbnails(ThumbnailMode::Standard);
                        let result = client
                            .personal()
                            .list_with_options(&dir_owned, options)
                            .await?;
                        let path = result.path;
                        let total = result.total;
                        let fetched = result.items.len();
                        items.extend(result.items);
                        // total 异常偏大或空页时以实际取到的为准，防死循环。
                        if items.len() >= total.unsigned_abs() as usize
                            || fetched == 0
                            || page >= 200
                        {
                            break Ok::<_, cloud139::ClientError>((
                                path.unwrap_or_else(|| {
                                    crate::utils::list_cache::cache_key(&dir_owned)
                                }),
                                items,
                            ));
                        }
                        page += 1;
                    }
                })
            })
            .await??)
    }

    /// 失效受影响目录的列表缓存（自动覆盖其后代目录）。
    pub fn invalidate_dirs(&self, dirs: &[&str]) {
        self.list_cache.invalidate(dirs);
    }

    /// 把 cloud139 相关调用移交阻塞线程执行。
    ///
    /// 4.x 时库的 async 接口 future 含内部闭包，无法通过 rustc 对 `Send`
    /// 的泛化推断（rust-lang/rust#102472），当时统一走 `spawn_blocking` +
    /// `Handle::block_on` 桥接；cloud139 5.0 的 future 已满足 Send，但桥接
    /// 运行模型保持不变（迁移最小化）：闭包只捕获 owned 值，`block_on`
    /// 对 future 不做 Send 要求。
    pub async fn blocking<T, F>(&self, job: F) -> ApiResult<T>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        tokio::task::spawn_blocking(job)
            .await
            .map_err(|e| ApiError::internal(format!("任务线程异常：{e}")))
    }

    /// 为传输任务构建绑定进度桥接的专属客户端。
    pub fn progress_client(
        self: &Arc<Self>,
        config: CloudConfig,
        transfer: Arc<Transfer>,
    ) -> Result<Cloud139, ApiError> {
        let state = Arc::clone(self);
        let client = Cloud139::new(config)?;
        Ok(client
            .with_progress(move |rel_path, size| state.make_progress(&transfer, rel_path, size)))
    }

    /// 进度工厂：把一个新文件的进度对象挂到任务上。
    ///
    /// 这个文件的大小若已在整份计划里预登记过（[`Transfer::plan_bytes`]），
    /// 只从额度里核销、不再累计总量——否则总量翻倍、进度条停在 50%；
    /// 额度不够的部分（计划后内容变多）照常累计。
    pub fn make_progress(
        self: &Arc<Self>,
        transfer: &Arc<Transfer>,
        _rel_path: &str,
        size: u64,
    ) -> Option<Progress> {
        if transfer.cancel.is_cancelled() {
            return None;
        }
        let uncovered = transfer.claim_planned(size as i64);
        if uncovered > 0 {
            transfer.add_total(uncovered);
        }
        Some(Arc::new(FileProgress::new(
            Arc::clone(self),
            Arc::clone(transfer),
            size,
        )))
    }

    /// 广播一次任务快照（内部 250ms 节流，`force` 立即发送）。
    pub fn emit_transfer(&self, transfer: &Transfer, force: bool) {
        if !transfer.throttle_emit(force) {
            return;
        }
        let _ = self.events_tx.send(TransferEvent {
            json: transfer.snapshot_json(),
            owner: transfer.owner(),
        });
    }

    /// 注册新任务并立即广播。
    pub fn register_transfer(
        &self,
        kind: TransferKind,
        name: impl Into<String>,
        target: impl Into<String>,
    ) -> Arc<Transfer> {
        self.register_transfer_planned(kind, name, target, 0)
    }

    /// 注册新任务、预登记整批的字节数（见 [`Transfer::plan_bytes`]）并立即广播——
    /// 第一帧快照的总量就是整批的量。开工前大小未知的任务传 0，之后在任务体里预登记。
    pub fn register_transfer_planned(
        &self,
        kind: TransferKind,
        name: impl Into<String>,
        target: impl Into<String>,
        planned: i64,
    ) -> Arc<Transfer> {
        let transfer = Transfer::new(kind, name, target);
        transfer.plan_bytes(planned);
        self.transfers
            .lock()
            .unwrap()
            .insert(transfer.id, Arc::clone(&transfer));
        self.emit_transfer(&transfer, true);
        transfer
    }

    /// 后台触发一次缓存目录清理（节流：10 分钟内最多一次）。
    ///
    /// 进程启动时调用一次；media 侧每有新的缩略图 / 预览原图落盘后调用。
    pub fn schedule_cache_trim(&self) {
        {
            let mut last = self.last_cache_trim.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < CACHE_TRIM_INTERVAL) {
                return;
            }
            *last = Some(Instant::now());
        }
        let dirs = [
            (self.thumbs_dir.clone(), THUMBS_MAX_BYTES),
            (self.preview_dir.clone(), PREVIEW_MAX_BYTES),
        ];
        // 磁盘 IO 交给独立阻塞线程，不占用异步运行时，结束时自然回收。
        std::thread::spawn(move || {
            for (dir, max_bytes) in dirs {
                trim_dir(&dir, max_bytes);
            }
        });
    }
}

/// 清空一个目录里的全部内容（目录本身保留）；单项失败只跳过。
fn clear_dir_contents(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(e) = result
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("清理暂存目录项 {} 失败：{e}", path.display());
        }
    }
}

/// 把单个缓存目录裁剪到上限的约 80%：按文件修改时间从旧到新删除。
///
/// 纯同步磁盘 IO，只应在阻塞线程里调用；单个文件删除失败
/// （比如正被读取）就跳过，不影响主流程。
fn trim_dir(dir: &Path, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        total = total.saturating_add(meta.len());
        files.push((
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
            entry.path(),
        ));
    }
    if total <= max_bytes {
        return;
    }
    let target = max_bytes * 4 / 5; // 降到约 80%
    files.sort_unstable_by_key(|(mtime, _, _)| *mtime);
    let (mut freed, mut count) = (0u64, 0usize);
    for (_, size, path) in &files {
        if total <= target {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total = total.saturating_sub(*size);
            freed = freed.saturating_add(*size);
            count += 1;
        }
    }
    tracing::info!(
        "缓存目录 {} 超限（>{} MiB），已删除 {count} 个文件，释放 {} MiB",
        dir.display(),
        max_bytes / (1024 * 1024),
        freed / (1024 * 1024)
    );
    if total > target {
        tracing::warn!(
            "缓存目录 {} 删除后仍超限（可能有文件正被占用无法删除）",
            dir.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 启动时清空上传暂存目录：上次进程被杀留下的半截文件不占磁盘；
    /// 目录本身保留，别的缓存目录不动。
    #[test]
    fn build_clears_leftover_upload_staging() {
        let root = std::env::temp_dir().join(format!("cirrus-state-{}", Uuid::new_v4().simple()));
        let cache = root.join("cache");
        std::fs::create_dir_all(cache.join("uploads/旧任务/槽位")).unwrap();
        std::fs::write(cache.join("uploads/旧任务/槽位/半截.bin"), [0u8; 16]).unwrap();
        std::fs::write(cache.join("uploads/散落的文件"), [0u8; 4]).unwrap();
        std::fs::create_dir_all(cache.join("thumbs")).unwrap();
        std::fs::write(cache.join("thumbs/保留.png"), [0u8; 3]).unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let state = AppState::build(
            0,
            config::AppSettings::default(),
            root.join("config"),
            cache.clone(),
            tx,
        );
        assert!(state.uploads_dir.is_dir(), "暂存目录本身保留");
        assert!(
            std::fs::read_dir(&state.uploads_dir)
                .unwrap()
                .next()
                .is_none(),
            "暂存目录里的残留全部清掉"
        );
        assert!(cache.join("thumbs/保留.png").is_file(), "别的缓存目录不动");
        let _ = std::fs::remove_dir_all(&root);
    }
}
