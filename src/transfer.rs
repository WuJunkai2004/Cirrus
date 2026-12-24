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

impl TransferKind {
    /// 变体的线上字符串（单测锁定序列化与它一致；序列化本身由 `Serialize` 完成）。
    #[cfg(test)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
            Self::Sync => "sync",
        }
    }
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

impl TransferStatus {
    /// 变体的线上字符串（单测锁定序列化与它一致；序列化本身由 `Serialize` 完成）。
    #[cfg(test)]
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
mod tests {
    use super::*;
    use serde_json::{Value, json};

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

    /// 每个枚举变体序列化出的字符串都与 `as_str()` 一致（线上形态锁死）。
    #[test]
    fn kind_and_status_serialize_to_as_str() {
        for kind in [
            TransferKind::Upload,
            TransferKind::Download,
            TransferKind::Sync,
        ] {
            assert_eq!(
                serde_json::to_value(kind).unwrap(),
                json!(kind.as_str()),
                "kind 变体 {kind:?} 的序列化应与 as_str() 一致"
            );
        }
        for status in [
            TransferStatus::Pending,
            TransferStatus::Running,
            TransferStatus::Finished,
            TransferStatus::Failed,
            TransferStatus::Cancelled,
        ] {
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                json!(status.as_str()),
                "status 变体 {status:?} 的序列化应与 as_str() 一致"
            );
        }
    }

    /// 快照的键名与可空性锁死（camelCase、11 个键一个不缺；`confirmed` 是字节数
    /// 不是布尔；`error` / `note` 恒发、可为 null）。旧 `json!` 形态。
    #[test]
    fn transfer_dto_shape_is_locked() {
        let dto = TransferView {
            id: "019876ea-1".to_string(),
            kind: TransferKind::Upload,
            name: "上传 3 个文件".to_string(),
            target: "/相册".to_string(),
            total: 4096,
            processed: 1024,
            confirmed: 512,
            status: TransferStatus::Running,
            error: None,
            note: Some("3 项已存在，已跳过".to_string()),
            created_at: 1_760_000_000_000,
        };
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            json!({
                "id": "019876ea-1",
                "kind": "upload",
                "name": "上传 3 个文件",
                "target": "/相册",
                "total": 4096,
                "processed": 1024,
                "confirmed": 512,
                "status": "running",
                "error": null,
                "note": "3 项已存在，已跳过",
                "createdAt": 1_760_000_000_000i64,
            })
        );
        // 失败收尾：error 有值、note 为 null，两个键都不缺。
        let failed = TransferView {
            kind: TransferKind::Download,
            status: TransferStatus::Failed,
            error: Some("有 1 个子目录没能列出".to_string()),
            note: None,
            ..dto
        };
        let value = serde_json::to_value(&failed).unwrap();
        assert_eq!(value.get("error"), Some(&json!("有 1 个子目录没能列出")));
        assert_eq!(value.get("note"), Some(&Value::Null));
        assert_eq!(value.get("kind"), Some(&json!("download")));
    }

    /// 模拟进度工厂为一个大小的文件建对象（与 `AppState::make_progress` 同样的记账）。
    fn start_file(transfer: &Transfer, size: i64) {
        let uncovered = transfer.claim_planned(size);
        if uncovered > 0 {
            transfer.add_total(uncovered);
        }
    }

    /// 整份计划预登记后：总量从登记起就是整批的量，逐个文件开工不再改总量，
    /// 进度在最后一个文件完成之前到不了 100%（逐个登记时每传完一个文件都恰好 100%）。
    #[test]
    fn planned_bytes_keep_total_stable_across_files() {
        let sizes = [30i64, 20, 10, 40];
        let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
        transfer.plan_bytes(sizes.iter().sum());
        assert_eq!(transfer.snapshot().total, 100, "总量从登记起就是整批的量");
        for (done, size) in sizes.iter().enumerate() {
            start_file(&transfer, *size);
            transfer.add_processed(*size);
            let snapshot = transfer.snapshot();
            assert_eq!(snapshot.total, 100, "第 {} 个文件开工后总量不变", done + 1);
            let percent = snapshot.processed * 100 / snapshot.total;
            if done + 1 < sizes.len() {
                assert!(percent < 100, "还剩文件时不能到 100%：{percent}%");
            }
        }
        assert_eq!(transfer.snapshot().processed, 100);
        assert_eq!(transfer.planned_left(), 0, "额度恰好领完");
        assert_eq!(transfer.settle_planned(), 0);
    }

    /// 没有预登记：核销不到任何额度，全部要计入总量（行为与预登记之前一致）。
    #[test]
    fn unplanned_file_is_fully_counted() {
        let transfer = Transfer::new(TransferKind::Download, "任务", "/目标");
        start_file(&transfer, 7);
        assert_eq!(transfer.snapshot().total, 7);
        assert_eq!(transfer.planned_left(), 0);
    }

    /// 计划后内容变多：超出资额的部分照常计入总量（总量只按差额长，不翻倍）。
    #[test]
    fn file_larger_than_planned_only_adds_the_excess() {
        let transfer = Transfer::new(TransferKind::Download, "任务", "/目标");
        transfer.plan_bytes(10);
        start_file(&transfer, 13);
        assert_eq!(transfer.snapshot().total, 13, "预登记 10 + 超出的 3");
        assert_eq!(transfer.planned_left(), 0, "额度已被领光");
        start_file(&transfer, 5);
        assert_eq!(transfer.snapshot().total, 18, "额度用尽后整份计入");
    }

    /// 预登记了却不会被传的部分：按条目退回（跳过的条目）与收尾结算（剩下的整批）
    /// 都从总量里扣掉，只扣实际存在的额度、不会把总量扣成负数。
    #[test]
    fn unused_plan_is_released_or_settled() {
        let transfer = Transfer::new(TransferKind::Download, "任务", "/目标");
        transfer.plan_bytes(100);
        start_file(&transfer, 30);
        // 第二个条目被跳过（预登记 30、一个文件都没开工）：立即退回。
        assert_eq!(transfer.release_planned(30), 30);
        assert_eq!(transfer.snapshot().total, 70);
        // 退回的比剩余额度多：只扣掉剩余的 40。
        assert_eq!(transfer.release_planned(50), 40);
        assert_eq!(transfer.snapshot().total, 30);
        assert_eq!(transfer.planned_left(), 0);
        assert_eq!(transfer.settle_planned(), 0, "没有剩余可结算");
        // 收尾结算：没退回过的剩余额度一次性扣掉。
        let other = Transfer::new(TransferKind::Upload, "任务", "/目标");
        other.plan_bytes(50);
        assert_eq!(other.settle_planned(), 50);
        assert_eq!(other.snapshot().total, 0);
        // 非正数的预登记是空操作。
        other.plan_bytes(0);
        other.plan_bytes(-5);
        assert_eq!(other.snapshot().total, 0);
    }
}
