//! 托盘提示文字：从 SSE 的传输快照聚合出「上传中 45%」一类的进度描述。
//!
//! 纯逻辑，不碰 Win32；`apply` + `tooltip` 均可脱网单测。

use std::collections::HashMap;

use serde_json::Value;

/// 没有传输任务时的托盘提示。
pub(super) const TOOLTIP_IDLE: &str = "Cirrus";

/// 一条活动任务的进度摘要。
#[derive(Debug, Clone, Copy)]
struct Active {
    /// 已本地化到固定文案的动作标签（上传中 / 下载中 / 同步中 / 传输中）。
    label: &'static str,
    processed: i64,
    total: i64,
}

/// 聚合传输快照：按任务 id 维护活动任务，终态即移除。
#[derive(Debug, Default)]
pub(super) struct TrayProgress {
    active: HashMap<String, Active>,
}

impl TrayProgress {
    /// 应用一条 `Transfer::snapshot_json()` 事件；解析失败静默忽略。
    pub fn apply(&mut self, raw: &str) {
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        let Some(id) = value.get("id").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        let status = value.get("status").and_then(Value::as_str).unwrap_or("");
        if status != "pending" && status != "running" {
            // 终态（finished / failed / cancelled）：移除，无活动时提示回归默认。
            self.active.remove(&id);
            return;
        }
        self.active.insert(
            id,
            Active {
                label: kind_label(value.get("kind").and_then(Value::as_str).unwrap_or("")),
                processed: value.get("processed").and_then(Value::as_i64).unwrap_or(0),
                total: value.get("total").and_then(Value::as_i64).unwrap_or(0),
            },
        );
    }

    /// 当前应显示的托盘提示。
    pub fn tooltip(&self) -> String {
        if self.active.is_empty() {
            return TOOLTIP_IDLE.to_string();
        }
        let (mut processed, mut total) = (0i64, 0i64);
        let mut first_label = None;
        let mut mixed = false;
        for task in self.active.values() {
            processed += task.processed.max(0);
            total += task.total.max(0);
            match first_label {
                Some(label) if label != task.label => mixed = true,
                Some(_) => {}
                None => first_label = Some(task.label),
            }
        }
        let label = if mixed {
            "传输中"
        } else {
            first_label.unwrap_or("传输中")
        };
        if total > 0 {
            let percent = (processed * 100 / total).clamp(0, 100);
            format!("{TOOLTIP_IDLE} · {label} {percent}%")
        } else {
            format!("{TOOLTIP_IDLE} · {label}")
        }
    }
}

/// 任务类型 → 固定文案。
fn kind_label(kind: &str) -> &'static str {
    match kind {
        "upload" => "上传中",
        "download" => "下载中",
        "sync" => "同步中",
        _ => "传输中",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_upload_progress_percent() {
        let mut p = TrayProgress::default();
        p.apply(r#"{"id":"a","kind":"upload","status":"running","processed":45,"total":100}"#);
        assert_eq!(p.tooltip(), "Cirrus · 上传中 45%");
    }

    #[test]
    fn shows_label_without_total() {
        let mut p = TrayProgress::default();
        p.apply(r#"{"id":"a","kind":"sync","status":"pending","processed":0,"total":0}"#);
        assert_eq!(p.tooltip(), "Cirrus · 同步中");
    }

    #[test]
    fn returns_to_idle_after_terminal_status() {
        let mut p = TrayProgress::default();
        p.apply(r#"{"id":"a","kind":"download","status":"running","processed":10,"total":0}"#);
        assert_eq!(p.tooltip(), "Cirrus · 下载中");
        p.apply(r#"{"id":"a","kind":"download","status":"cancelled","processed":10,"total":0}"#);
        assert_eq!(p.tooltip(), "Cirrus");
    }

    #[test]
    fn aggregates_mixed_kinds() {
        let mut p = TrayProgress::default();
        p.apply(r#"{"id":"a","kind":"upload","status":"running","processed":10,"total":100}"#);
        p.apply(r#"{"id":"b","kind":"download","status":"running","processed":25,"total":50}"#);
        // (10 + 25) / (100 + 50) = 23.3% → 23%
        assert_eq!(p.tooltip(), "Cirrus · 传输中 23%");
    }

    #[test]
    fn aggregates_same_kind_and_clamps_percent() {
        let mut p = TrayProgress::default();
        p.apply(r#"{"id":"a","kind":"upload","status":"running","processed":90,"total":100}"#);
        p.apply(r#"{"id":"b","kind":"upload","status":"running","processed":30,"total":20}"#);
        // 同类任务共用标签；processed 超过 total 时按 100% 封顶。
        assert_eq!(p.tooltip(), "Cirrus · 上传中 100%");
    }

    #[test]
    fn ignores_malformed_snapshots() {
        let mut p = TrayProgress::default();
        p.apply("not json");
        p.apply(r#"{"kind":"upload","status":"running"}"#);
        assert_eq!(p.tooltip(), "Cirrus");
    }
}
