use super::*;
use crate::core::transfer::{Transfer, TransferKind, TransferStatus};
use serde_json::json;

/// 取消响应的两种形态锁死（status 是 `cancelled` / `removed` 二选一）。
#[test]
fn cancel_result_shape_is_locked() {
    let cancelled = CancelResult {
        ok: true,
        status: crate::schema::transfers::CancelStatus::Cancelled,
    };
    assert_eq!(
        serde_json::to_value(&cancelled).unwrap(),
        json!({"ok": true, "status": "cancelled"})
    );
    let removed = CancelResult {
        ok: false,
        status: crate::schema::transfers::CancelStatus::Removed,
    };
    assert_eq!(
        serde_json::to_value(&removed).unwrap(),
        json!({"ok": false, "status": "removed"})
    );
}

/// 列表序列化仍是 JSON 数组（newtype 不改变线上形态）。
#[test]
fn transfer_list_serializes_as_array() {
    let running = Transfer::new(TransferKind::Upload, "任务", "/目标");
    running.set_status(TransferStatus::Running, None);
    let list = TransferList(vec![running.snapshot()]);
    let value = serde_json::to_value(&list).unwrap();
    let items = value.as_array().expect("列表应序列化为数组");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], json!("upload"));
    assert_eq!(items[0]["status"], json!("running"));
    assert!(items[0].get("createdAt").is_some(), "实际：{}", items[0]);
}
