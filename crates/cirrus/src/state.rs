//! 应用共享状态：cloud139 客户端、凭据与自动续期、任务注册表、
//! 同步计划表与 SSE 广播通道。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use tokio::sync::{broadcast, Mutex as AsyncMutex};
use uuid::Uuid;

use cloud139::auth::{refresh_token_if_due, RefreshOptions};
use cloud139::progress::Progress;
use cloud139::{Cloud139, Config as CloudConfig};

use crate::config::{self, AppSettings};
use crate::error::{ApiError, ApiResult};
use crate::progress::FileProgress;
use crate::transfer::{Transfer, TransferKind};

/// SSE 事件通道容量（慢消费者由 broadcast 丢弃并提示 lagged）。
const EVENT_CHANNEL: usize = 256;

pub struct AppState {
    /// 实际绑定的端口。
    pub port: u16,
    pub settings: AppSettings,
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
    pub sync_plans: Mutex<HashMap<Uuid, crate::api::sync::StoredSyncPlan>>,
    /// SSE 广播。
    pub events_tx: broadcast::Sender<String>,
}

impl AppState {
    /// 构建状态：创建缓存目录并尝试加载已保存的凭据。
    pub fn build(
        port: u16,
        settings: AppSettings,
        config_dir: PathBuf,
        cache_dir: PathBuf,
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
        let credentials_path = config_dir.join("credentials.toml");
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL);
        let state = Arc::new(Self {
            port,
            settings,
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
            events_tx,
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
        // cloud139 的 future 无法通过 rustc 的 Send 泛化检查（#102472），
        // 续期请求同样经阻塞线程 + block_on 桥接执行。
        let current = (*config).clone();
        let for_refresh = current.clone();
        // 显式标注：1.92 对该闭包的推断不再收敛（1.88 可省略）。
        let refreshed: Option<CloudConfig> = self
            .blocking(move || {
                tokio::runtime::Handle::current()
                    .block_on(refresh_token_if_due(&for_refresh, RefreshOptions::default()))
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
            && !config.is_token_refresh_due() {
                return Ok(client);
            }
        self.fresh_config().await?;
        self.shared_client().ok_or_else(ApiError::not_logged_in)
    }

    /// 把 cloud139 相关调用移交阻塞线程执行。
    ///
    /// 库的 async 接口 future 含内部闭包，无法通过 rustc 对 `Send` 的
    /// 泛化推断（长期问题 rust-lang/rust#102472），因此所有调用统一走
    /// `spawn_blocking` + `Handle::block_on`：闭包只捕获 owned 值
    /// （Send 检查直接通过），而 `block_on` 对 future 不做 Send 要求。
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
        Ok(client.with_progress(move |rel_path, size| {
            state.make_progress(&transfer, rel_path, size)
        }))
    }

    /// 进度工厂：把一个新文件的进度对象挂到任务上（累计总量）。
    pub fn make_progress(
        self: &Arc<Self>,
        transfer: &Arc<Transfer>,
        _rel_path: &str,
        size: u64,
    ) -> Option<Progress> {
        if transfer.cancel.is_cancelled() {
            return None;
        }
        transfer.add_total(size as i64);
        Some(Arc::new(FileProgress::new(
            Arc::clone(self),
            Arc::clone(transfer),
        )))
    }

    /// 广播一次任务快照（内部 250ms 节流，`force` 立即发送）。
    pub fn emit_transfer(&self, transfer: &Transfer, force: bool) {
        if !transfer.throttle_emit(force) {
            return;
        }
        let _ = self.events_tx.send(transfer.snapshot_json());
    }

    /// 注册新任务并立即广播。
    pub fn register_transfer(
        &self,
        kind: TransferKind,
        name: impl Into<String>,
        target: impl Into<String>,
    ) -> Arc<Transfer> {
        let transfer = Transfer::new(kind, name, target);
        self.transfers
            .lock()
            .unwrap()
            .insert(transfer.id, Arc::clone(&transfer));
        self.emit_transfer(&transfer, true);
        transfer
    }
}
