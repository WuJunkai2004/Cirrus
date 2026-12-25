use super::*;
use serde_json::{Value, json};

/// 变体的线上字符串（单测锁定序列化与它一致；序列化本身由 `Serialize` 完成）。
impl TransferKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
            Self::Sync => "sync",
        }
    }
}

impl TransferStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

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
