use serde_json::json;

use super::*;

/// 两个共用响应体的形态锁死（各字段样本值互不相同）。
#[test]
fn ok_result_shape_is_locked() {
    assert_eq!(
        serde_json::to_value(OkResult { ok: true }).unwrap(),
        json!({"ok": true})
    );
}

#[test]
fn task_id_result_shape_is_locked() {
    let result = TaskIdResult {
        task_id: "019876ea-1".to_string(),
    };
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({"task_id": "019876ea-1"})
    );
}
