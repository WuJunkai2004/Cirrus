//! 传输任务：一次上传/下载/同步在注册表中的记录与状态机。
//!
//! 任务的字节数采用「工厂按每文件聚合」的增量模型：
//! cloud139 会为每个传输文件请求一个独立的进度对象，这里把所有
//! 文件的增量汇总到任务级计数器上（支持重试时的扣减回退）。
//! 整批的大小已知时先 [`Transfer::plan_bytes`] 预登记，逐个文件的进度对象
//! 只从预登记额度里核销——否则总量每开始一个文件才长一截，进度条会反复跳到 100%。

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TransferKind {
    Upload,
    Download,
    Sync,
}

/// 任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TransferStatus {
    Pending,
    Running,
    Finished,
    Failed,
    Cancelled,
}

struct StatusInfo {
    status: TransferStatus,
    error: Option<String>,
    /// 收尾备注：任务整体成功，但有需要告知用户的细节（如同名跳过了几项）。
    note: Option<String>,
}

/// 一次传输任务；REST 与 SSE 共用同一 JSON 形状（[`TransferView`]）。
pub struct Transfer {
    pub id: Uuid,
    pub kind: TransferKind,
    pub name: String,
    pub target: String,
    pub created_at: i64,
    total: AtomicI64,
    processed: AtomicI64,
    confirmed: AtomicI64,
    /// 已计入 `total`、但进度工厂还没来领的字节数：整份计划预登记（[`Self::plan_bytes`]）
    /// 后的剩余额度。库逐个文件来要进度对象时从这里核销，总量就不会再长一截。
    planned: AtomicI64,
    info: Mutex<StatusInfo>,
    /// 取消标记（与 `JoinHandle::abort` 配合：先 cancel 再 abort）。
    pub cancel: CancellationToken,
    handle: Mutex<Option<JoinHandle<()>>>,
    /// 取消/清理时需要删除的本地路径。
    cleanup: Mutex<Vec<PathBuf>>,
    /// 发起这次传输的账号名（账号会话才有；本机 / 主人 / 同步任务为 `None`）。
    /// 只用于任务按发起者隔离，不进 [`TransferView`]（不发给前端）。
    owner: Mutex<Option<String>>,
    last_emit: Mutex<Option<Instant>>,
}

/// 传输任务的 JSON 快照：`GET /api/transfers` 的元素，也是 `GET /api/events`
/// 每条 `transfer` 事件的数据（REST 与 SSE 共用同一形状）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransferView {
    pub id: String,
    pub kind: TransferKind,
    /// 任务名（如「上传 3 个文件」）。
    pub name: String,
    /// 位置说明：上传是云端目录，下载是云端路径（浏览器保存）或本机目录（落盘），
    /// 同步是「源 → 目标」。
    pub target: String,
    /// 总量（字节）；还没算出来时为 0。
    pub total: i64,
    /// 已传字节。
    pub processed: i64,
    /// 已确认的字节数（不是布尔；不经确认链路的任务恒为 0）。
    pub confirmed: i64,
    pub status: TransferStatus,
    /// 失败原因；非失败状态为 null。
    pub error: Option<String>,
    /// 成功收尾时的备注（见 `Transfer::set_note`）；失败原因走 `error`。
    pub note: Option<String>,
    /// 创建时刻（Unix 毫秒）。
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
            planned: AtomicI64::new(0),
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
    #[allow(deprecated)] // fetch_update 在新 rustc 已改名 try_update，但后者要求 MSRV 1.95；这里保持 1.88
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

    /// 预登记一批尚未开始的字节数：立即计入总量，进度条从一开始就是整批的量。
    ///
    /// 库是「每开始一个文件才向进度工厂要一个进度对象」，若总量只在那时累计，
    /// 每传完一个文件「已传」都恰好追平「总量」，进度条会反复跳到 100% 再回落。
    /// 开工前把整份计划的大小一次登记，之后 [`Self::claim_planned`] 逐个核销。
    pub fn plan_bytes(&self, bytes: i64) {
        if bytes <= 0 {
            return;
        }
        self.planned.fetch_add(bytes, Ordering::Relaxed);
        Self::bump(&self.total, bytes);
    }

    /// 进度工厂为一个 `size` 字节的文件建对象：先从预登记额度里核销，返回仍要计入
    /// 总量的字节数（额度不够或没有预登记时就是 `size` 的一部分或全部）。
    #[allow(deprecated)] // fetch_update 在新 rustc 已改名 try_update，但后者要求 MSRV 1.95；这里保持 1.88
    pub fn claim_planned(&self, size: i64) -> i64 {
        let size = size.max(0);
        let covered = self
            .planned
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(size).max(0))
            })
            .map(|before| before.min(size))
            .unwrap_or(0);
        size - covered
    }

    /// 预登记额度还剩多少（尚未被进度工厂领走的字节数）。
    pub fn planned_left(&self) -> i64 {
        self.planned.load(Ordering::Relaxed)
    }

    /// 退回至多 `bytes` 的预登记额度（连同总量）：预登记了却不会被传的部分
    /// （条目被跳过、计划后内容变少），立即从总量里扣掉，进度条不用等到收尾才追上现实。
    /// 返回实际退掉的字节数。
    #[allow(deprecated)] // fetch_update 在新 rustc 已改名 try_update，但后者要求 MSRV 1.95；这里保持 1.88
    pub fn release_planned(&self, bytes: i64) -> i64 {
        let bytes = bytes.max(0);
        let dropped = self
            .planned
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(bytes).max(0))
            })
            .map(|before| before.min(bytes))
            .unwrap_or(0);
        if dropped > 0 {
            Self::bump(&self.total, -dropped);
        }
        dropped
    }

    /// 结算：把剩余的预登记额度全部从总量里扣掉（任务收尾前调用）。返回扣掉的字节数。
    pub fn settle_planned(&self) -> i64 {
        let rest = self.planned.swap(0, Ordering::Relaxed);
        if rest > 0 {
            Self::bump(&self.total, -rest);
        }
        rest.max(0)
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

    pub fn snapshot(&self) -> TransferView {
        let info = self.info.lock().unwrap();
        TransferView {
            id: self.id.to_string(),
            kind: self.kind,
            name: self.name.clone(),
            target: self.target.clone(),
            total: self.total.load(Ordering::Relaxed).max(0),
            processed: self.processed.load(Ordering::Relaxed).max(0),
            confirmed: self.confirmed.load(Ordering::Relaxed).max(0),
            status: info.status,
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
#[path = "../../test/core/transfer.rs"]
mod tests;
