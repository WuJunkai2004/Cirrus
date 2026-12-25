use super::*;
use crate::schema::sync_tasks::{
    RunStatus, RunTrigger, SyncDirection, SyncRunFailure, SyncRunRecord,
};

fn record(task_id: &str, status: RunStatus, at: &str) -> SyncRunRecord {
    SyncRunRecord {
        id: 0,
        task_id: task_id.into(),
        task_name: "同步图片".into(),
        direction: SyncDirection::Upload,
        local_dir: "C:/photos".into(),
        cloud_dir: "/相册".into(),
        trigger: RunTrigger::Schedule,
        status,
        at: at.into(),
        duration_ms: 1234,
        message: (status != RunStatus::Ok).then(|| "HTTP 错误".into()),
        uploaded: 2,
        downloaded: 0,
        deleted: 0,
        failed: 1,
        skipped: 3,
        failures: vec![SyncRunFailure {
            path: "a.jpg".into(),
            error: "网络断开".into(),
            retries: 2,
        }],
    }
}

#[test]
fn inserts_and_lists_runs_newest_first() {
    let db = Db::open_in_memory().unwrap();
    let first = db
        .insert_sync_run(&record(
            "task-1",
            RunStatus::Ok,
            "2026-12-26T08:00:00+08:00",
        ))
        .unwrap();
    let second = db
        .insert_sync_run(&record(
            "task-1",
            RunStatus::Failed,
            "2026-12-26T09:00:00+08:00",
        ))
        .unwrap();

    let runs = db.list_sync_runs("task-1", 10).unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].id, second);
    assert_eq!(runs[1].id, first);
    assert_eq!(runs[0].status, RunStatus::Failed);
    assert_eq!(runs[0].failures.len(), 1);
    assert_eq!(runs[0].failures[0].retries, 2);
    assert_eq!(runs[0].duration_ms, 1234);

    let latest = db.latest_sync_run("task-1").unwrap().expect("latest");
    assert_eq!(latest.id, second);
}

#[test]
fn history_is_isolated_by_task() {
    let db = Db::open_in_memory().unwrap();
    db.insert_sync_run(&record(
        "task-1",
        RunStatus::Ok,
        "2026-12-26T08:00:00+08:00",
    ))
    .unwrap();
    db.insert_sync_run(&record(
        "task-2",
        RunStatus::Skipped,
        "2026-12-26T08:01:00+08:00",
    ))
    .unwrap();
    assert_eq!(db.list_sync_runs("task-1", 10).unwrap().len(), 1);
    assert_eq!(
        db.list_sync_runs("task-2", 10).unwrap()[0].status,
        RunStatus::Skipped
    );
}
