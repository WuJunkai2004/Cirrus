//! 传输任务：一次上传/下载/同步在注册表中的记录与状态机。
//!
//! 任务的字节数采用「工厂按每文件聚合」的增量模型：
//! cloud139 会为每个传输文件请求一个独立的进度对象，这里把所有
//! 文件的增量汇总到任务级计数器上（支持重试时的扣减回退）。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// 进度广播的最小间隔（DESIGN 契约要求 ≥250ms 节流）。
pub const EMIT_INTERVAL: Duration = Duration::from_millis(250);

/// 任务类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferKind {
    Upload,
    Download,
    Sync,
}

impl TransferKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
            Self::Sync => "sync",
        }
    }
}

/// 任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferStatus {
    Pending,
    Running,
    Finished,
    Failed,
    Cancelled,
}

impl TransferStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

struct StatusInfo {
    status: TransferStatus,
    error: Option<String>,
    /// 收尾备注：任务整体成功，但有需要告知用户的细节（如同名跳过了几项）。
    note: Option<String>,
}

/// 一次传输任务；REST 与 SSE 共用同一 JSON 形状（[`TransferDto`]）。
pub struct Transfer {
    pub id: Uuid,
    pub kind: TransferKind,
    pub name: String,
    pub target: String,
    pub created_at: i64,
    total: AtomicI64,
    processed: AtomicI64,
    confirmed: AtomicI64,
    info: Mutex<StatusInfo>,
    /// 取消标记（与 `JoinHandle::abort` 配合：先 cancel 再 abort）。
    pub cancel: CancellationToken,
    handle: Mutex<Option<JoinHandle<()>>>,
    /// 取消/清理时需要删除的本地路径。
    cleanup: Mutex<Vec<PathBuf>>,
    /// 发起这次传输的账号名（账号会话才有；本机 / 主人 / 同步任务为 `None`）。
    /// 只用于任务按发起者隔离，不进 [`TransferDto`]（不发给前端）。
    owner: Mutex<Option<String>>,
    last_emit: Mutex<Option<Instant>>,
}

/// 任务的 JSON 快照。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferDto {
    pub id: String,
    pub kind: &'static str,
    pub name: String,
    pub target: String,
    pub total: i64,
    pub processed: i64,
    pub confirmed: i64,
    pub status: &'static str,
    pub error: Option<String>,
    /// 成功收尾时的备注（见 `Transfer::set_note`）；失败原因走 `error`。
    pub note: Option<String>,
    pub created_at: i64,
}

impl Transfer {
    pub fn new(
        kind: TransferKind,
        name: impl Into<String>,
        target: impl Into<String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id: Uuid::new_v4(),
            kind,
            name: name.into(),
            target: target.into(),
            created_at: chrono::Utc::now().timestamp_millis(),
            total: AtomicI64::new(0),
            processed: AtomicI64::new(0),
            confirmed: AtomicI64::new(0),
            info: Mutex::new(StatusInfo {
                status: TransferStatus::Pending,
                error: None,
                note: None,
            }),
            cancel: CancellationToken::new(),
            handle: Mutex::new(None),
            cleanup: Mutex::new(Vec::new()),
            owner: Mutex::new(None),
            last_emit: Mutex::new(None),
        })
    }

    /// 登记发起的账号名（只设一次：已有值的槽位忽略后续调用，先到先得）。
    pub fn set_owner(&self, owner: Option<String>) {
        let mut slot = self.owner.lock().unwrap();
        if slot.is_none() {
            *slot = owner;
        }
    }

    /// 发起这次传输的账号名；`None` = 本机 / 主人 / 同步任务发起。
    pub fn owner(&self) -> Option<String> {
        self.owner.lock().unwrap().clone()
    }

    /// 饱和累加计数（重试回退时 delta 可为负）。
    fn bump(counter: &AtomicI64, delta: i64) {
        counter
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_add(delta))
            })
            .ok();
    }

    pub fn add_total(&self, delta: i64) {
        Self::bump(&self.total, delta);
    }

    pub fn add_processed(&self, delta: i64) {
        Self::bump(&self.processed, delta);
    }

    pub fn add_confirmed(&self, delta: i64) {
        Self::bump(&self.confirmed, delta);
    }

    pub fn set_status(&self, status: TransferStatus, error: Option<String>) {
        let mut info = self.info.lock().unwrap();
        // 已取消的任务不允许被任务体的收尾状态覆盖。
        if info.status == TransferStatus::Cancelled && status != TransferStatus::Cancelled {
            return;
        }
        info.status = status;
        if let Some(err) = error {
            info.error = Some(err);
        } else if status == TransferStatus::Finished {
            info.error = None;
        }
    }

    /// 待处理 → 运行中，只有第一个调用成功；其余状态（已在跑 / 已结束）返回 false。
    /// 与 [`Self::expire_pending`] 共用一把锁，两者同时到也不会一个开跑一个作废。
    pub fn claim_pending(&self) -> bool {
        let mut info = self.info.lock().unwrap();
        if info.status != TransferStatus::Pending {
            return false;
        }
        info.status = TransferStatus::Running;
        true
    }

    /// 仍是待处理时作废（登记后一直没人来取）；返回是否真的作了废。
    pub fn expire_pending(&self) -> bool {
        let mut info = self.info.lock().unwrap();
        if info.status != TransferStatus::Pending {
            return false;
        }
        info.status = TransferStatus::Cancelled;
        true
    }

    /// 给这次收尾附一句备注，随快照（SSE / 列表）下发；在 `complete` 之前调用。
    pub fn set_note(&self, note: impl Into<String>) {
        self.info.lock().unwrap().note = Some(note.into());
    }

    /// 任务体正常收尾：成功置 finished；失败记错误并置 failed。
    /// 任务已被取消时保持 cancelled 不变。
    pub fn complete(&self, result: Result<(), String>) {
        if self.cancel.is_cancelled() {
            return;
        }
        match result {
            Ok(()) => self.set_status(TransferStatus::Finished, None),
            Err(error) => {
                self.info.lock().unwrap().note = None;
                self.set_status(TransferStatus::Failed, Some(error));
            }
        }
    }

    /// 浏览器中途断开（不是用户点取消）：按取消收场，不弹失败。
    pub fn mark_cancelled(&self) {
        self.set_status(TransferStatus::Cancelled, None);
    }

    pub fn status(&self) -> TransferStatus {
        self.info.lock().unwrap().status
    }

    pub fn attach_handle(&self, handle: JoinHandle<()>) {
        *self.handle.lock().unwrap() = Some(handle);
    }

    /// 取消任务：置位取消标记、abort 后台任务并标记状态。
    pub fn abort(&self) {
        self.cancel.cancel();
        if let Some(handle) = self.handle.lock().unwrap().take() {
            handle.abort();
        }
        self.set_status(TransferStatus::Cancelled, None);
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.status(),
            TransferStatus::Pending | TransferStatus::Running
        )
    }

    pub fn register_cleanup(&self, path: PathBuf) {
        self.cleanup.lock().unwrap().push(path);
    }

    pub fn take_cleanup(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.cleanup.lock().unwrap())
    }

    /// 节流判定：非强制模式下距离上次广播不足 250ms 则跳过。
    pub fn throttle_emit(&self, force: bool) -> bool {
        let mut last = self.last_emit.lock().unwrap();
        if !force
            && let Some(at) = *last
            && at.elapsed() < EMIT_INTERVAL
        {
            return false;
        }
        *last = Some(Instant::now());
        true
    }

    pub fn snapshot(&self) -> TransferDto {
        let info = self.info.lock().unwrap();
        TransferDto {
            id: self.id.to_string(),
            kind: self.kind.as_str(),
            name: self.name.clone(),
            target: self.target.clone(),
            total: self.total.load(Ordering::Relaxed).max(0),
            processed: self.processed.load(Ordering::Relaxed).max(0),
            confirmed: self.confirmed.load(Ordering::Relaxed).max(0),
            status: info.status.as_str(),
            error: info.error.clone(),
            note: info.note.clone(),
            created_at: self.created_at,
        }
    }

    pub fn snapshot_json(&self) -> String {
        serde_json::to_string(&self.snapshot()).unwrap_or_else(|_| "{}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 发起者默认为空；`set_owner` 只设一次，后续调用（含传 `None`）不再改写。
    #[test]
    fn owner_is_set_once_and_defaults_to_none() {
        let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
        assert_eq!(transfer.owner(), None);
        transfer.set_owner(Some("alice".into()));
        assert_eq!(transfer.owner(), Some("alice".into()));
        // 已有值：任何后续调用都不改写（先到先得）。
        transfer.set_owner(Some("bob".into()));
        transfer.set_owner(None);
        assert_eq!(transfer.owner(), Some("alice".into()));
        // 槽位为空时传 `None` 是无害的空操作。
        let other = Transfer::new(TransferKind::Sync, "同步", "/");
        other.set_owner(None);
        assert_eq!(other.owner(), None);
    }

    /// DTO（前端契约）不含发起者：快照 JSON 里看不到账号名。
    #[test]
    fn dto_json_does_not_leak_owner() {
        let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
        transfer.set_owner(Some("alice".into()));
        let json = transfer.snapshot_json();
        assert!(!json.contains("alice"), "快照不应包含发起者账号名：{json}");
        assert!(!json.contains("owner"), "快照不应包含 owner 字段：{json}");
    }
}
