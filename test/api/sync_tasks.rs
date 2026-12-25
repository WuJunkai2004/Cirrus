use serde_json::json;

use super::*;
use crate::schema::sync_tasks::{SyncDirection, SyncScheduleView, SyncTaskView};

/// 一个字段值互不相同的任务视图样本。
fn sample_view() -> SyncTaskView {
    SyncTaskView {
        id: "00000000-0000-0000-0000-000000000002".into(),
        name: "下载照片".into(),
        direction: SyncDirection::Download,
        local_dir: "D:/照片".into(),
        cloud_dir: "/手机图片".into(),
        recursive: false,
        delete: true,
        exclude: vec!["*.tmp".into()],
        schedule: SyncScheduleView::Daily {
            time: "07:15".into(),
        },
        watch: false,
        created_at: "2026-02-03T04:05:06+08:00".into(),
        running: false,
        run_task_id: None,
        last_run: None,
        next_run: None,
        last_error: None,
    }
}

/// 列表响应的包裹形态（旧 `json!({ "tasks": ... })`）。
#[test]
fn sync_task_list_shape_is_locked() {
    let list = SyncTaskList {
        tasks: vec![sample_view()],
    };
    assert_eq!(
        serde_json::to_value(&list).unwrap(),
        json!({
            "tasks": [{
                "id": "00000000-0000-0000-0000-000000000002",
                "name": "下载照片",
                "direction": "download",
                "local_dir": "D:/照片",
                "cloud_dir": "/手机图片",
                "recursive": false,
                "delete": true,
                "exclude": ["*.tmp"],
                "schedule": {"type": "daily", "time": "07:15"},
                "watch": false,
                "created_at": "2026-02-03T04:05:06+08:00",
                "running": false,
                "run_task_id": null,
                "last_run": null,
                "next_run": null,
                "last_error": null,
            }],
        })
    );
}

/// 新建 / 更新响应的包裹形态（旧 `json!({ "task": ... })`）。
#[test]
fn sync_task_view_result_shape_is_locked() {
    let result = SyncTaskViewResult {
        task: sample_view(),
    };
    let value = serde_json::to_value(&result).unwrap();
    let task = value.get("task").expect("响应应含 task 键");
    assert_eq!(task["name"], json!("下载照片"));
    assert_eq!(task["direction"], json!("download"));
}
