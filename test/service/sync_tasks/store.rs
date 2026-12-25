use super::*;
use crate::service::sync_tasks::model::{RunStatus, RunTrigger, SyncDirection, SyncRunSummary};

/// `[[tasks]]` 记录落盘再读回，定义与运行结果保持一致（含 watch / delete 等）。
#[test]
fn task_record_roundtrip() {
    let task = model::SyncTask {
        id: Uuid::new_v4(),
        created_at: Local::now(),
        def: model::SyncTaskDef {
            name: "备份照片".into(),
            direction: SyncDirection::Upload,
            local_dir: "C:/data/照片".into(),
            cloud_dir: "/备份/照片".into(),
            recursive: true,
            delete: true,
            exclude: vec!["*.tmp".into(), "  ".into()],
            schedule: model::SyncScheduleRequest {
                kind: "interval".into(),
                minutes: Some(30),
                time: None,
            },
            watch: true,
        },
        last_run: Some(SyncRunSummary {
            at: model::now_iso(),
            trigger: RunTrigger::Schedule,
            status: RunStatus::Partial,
            message: Some("同步完成，但有 1 项失败".into()),
            uploaded: 3,
            downloaded: 0,
            deleted: 1,
            failed: 1,
            skipped: 0,
        }),
        next_run: None,
        last_error: Some("同步完成，但有 1 项失败".into()),
    };
    let file = TaskFile {
        tasks: vec![TaskRecord::from_task(&task)],
    };
    let text = toml::to_string_pretty(&file).unwrap();
    let parsed: TaskFile = toml::from_str(&text).unwrap();
    let back = parsed.tasks.into_iter().next().unwrap().into_task();
    assert_eq!(back.id, task.id);
    assert_eq!(back.def, task.def);
    assert_eq!(back.last_run, task.last_run);
    assert_eq!(back.last_error, task.last_error);
}
