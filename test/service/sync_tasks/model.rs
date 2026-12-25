use super::*;
use chrono::NaiveDate;

fn def(direction: SyncDirection) -> SyncTaskDef {
    SyncTaskDef {
        name: String::new(),
        direction,
        local_dir: "C:/data/照片".into(),
        cloud_dir: "/备份/照片".into(),
        recursive: true,
        delete: false,
        exclude: Vec::new(),
        schedule: SyncScheduleRequest::default(),
        watch: false,
    }
}

#[test]
fn validate_rejects_empty_dirs() {
    let mut d = def(SyncDirection::Upload);
    d.local_dir = "  ".into();
    assert!(validate_def(d.clone()).is_err());
    d.local_dir = "C:/x".into();
    d.cloud_dir = "".into();
    assert!(validate_def(d).is_err());
}

/// 护栏 4：upload + delete 不允许镜像到云盘根目录。
#[test]
fn validate_rejects_delete_on_cloud_root() {
    let mut d = def(SyncDirection::Upload);
    d.delete = true;
    d.cloud_dir = "/".into();
    assert!(validate_def(d.clone()).is_err());
    d.cloud_dir = "/备份".into();
    assert!(validate_def(d).is_ok());
}

/// 护栏 4：download + delete 不允许以盘符根 / 文件系统根为目标。
#[test]
fn validate_rejects_delete_on_local_root() {
    let mut d = def(SyncDirection::Download);
    d.delete = true;
    d.local_dir = "C:\\".into();
    assert!(validate_def(d.clone()).is_err());
    d.local_dir = "/".into();
    assert!(validate_def(d.clone()).is_err());
    d.local_dir = "D:/backup".into();
    assert!(validate_def(d).is_ok());
}

/// 护栏 4：根路径判定。
#[test]
fn local_root_detection() {
    assert!(is_local_root("/"));
    assert!(is_local_root("C:\\"));
    assert!(is_local_root("C:/"));
    assert!(!is_local_root("C:\\Users\\x"));
    assert!(!is_local_root("/home/x"));
    assert!(!is_local_root(""));
}

/// watch 仅 upload 方向。
#[test]
fn validate_rejects_watch_on_download() {
    let mut d = def(SyncDirection::Download);
    d.watch = true;
    assert!(validate_def(d).is_err());
}

/// 名称缺省按来源文件夹生成。
#[test]
fn name_defaults_to_source_folder() {
    let mut d = def(SyncDirection::Upload);
    d.name = " ".into();
    assert_eq!(validate_def(d).unwrap().name, "照片");
    let mut d = def(SyncDirection::Download);
    d.cloud_dir = "/备份/照片".into();
    assert_eq!(validate_def(d).unwrap().name, "照片");
}

/// 计划配置校验：interval 下限、daily 时间格式、未知类型、缺省 manual。
#[test]
fn schedule_validation() {
    let mut d = def(SyncDirection::Upload);
    d.schedule = SyncScheduleRequest {
        kind: "interval".into(),
        minutes: Some(4),
        time: None,
    };
    assert!(validate_def(d.clone()).is_err());
    d.schedule.minutes = Some(5);
    assert!(matches!(
        parse_schedule(&validate_def(d.clone()).unwrap().schedule),
        Ok(SyncSchedule::Interval { minutes: 5 })
    ));
    d.schedule = SyncScheduleRequest {
        kind: "daily".into(),
        minutes: None,
        time: Some("24:00".into()),
    };
    assert!(validate_def(d.clone()).is_err());
    d.schedule.time = Some("8:30".into());
    assert!(validate_def(d.clone()).is_err());
    d.schedule.time = Some("08:30".into());
    assert!(validate_def(d).is_ok());
    // schedule 字段缺失时默认 manual。
    let json = serde_json::json!({"direction": "upload", "local_dir": "C:/x", "cloud_dir": "/x"});
    let parsed: SyncTaskDef = serde_json::from_value(json).unwrap();
    assert_eq!(parsed.schedule.kind, "manual");
}

/// next_run 计算：interval / daily / manual。
#[test]
fn next_run_computation() {
    let day = |h: u32, m: u32| {
        NaiveDate::from_ymd_opt(2026, 1, 10)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    };
    let eight = NaiveTime::from_hms_opt(8, 0, 0).unwrap();
    let daily = SyncSchedule::Daily { time: eight };
    // 时刻未到 → 当天。
    assert_eq!(next_run_after(&daily, day(7, 0)), Some(day(8, 0)));
    // 已过 / 恰好到点 → 明天（严格晚于 now，daily 不补跑错过的时刻）。
    assert_eq!(
        next_run_after(&daily, day(9, 0)),
        Some(day(8, 0) + ChronoDuration::days(1))
    );
    assert_eq!(
        next_run_after(&daily, day(8, 0)),
        Some(day(8, 0) + ChronoDuration::days(1))
    );
    let interval = SyncSchedule::Interval { minutes: 10 };
    assert_eq!(next_run_after(&interval, day(7, 0)), Some(day(7, 10)));
    assert_eq!(next_run_after(&SyncSchedule::Manual, day(7, 0)), None);
}

/// 护栏 2 的来源计数：非空 / 空目录 / 不存在。
#[test]
fn count_local_files_scenarios() {
    let root = std::env::temp_dir().join(format!("cirrus-sync-count-{}", Uuid::new_v4()));
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("a.txt"), b"x").unwrap();
    std::fs::write(root.join("sub").join("b.txt"), b"x").unwrap();
    assert_eq!(count_local_files(root.to_str().unwrap()).unwrap(), 2);
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(count_local_files(empty.to_str().unwrap()).unwrap(), 0);
    assert!(count_local_files(root.join("missing").to_str().unwrap()).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}

/// 计划配置视图的三种形态锁死（与旧宽 DTO 序列化出的 JSON 完全一致）。
#[test]
fn schedule_view_shapes_are_locked() {
    use serde_json::json;
    assert_eq!(
        serde_json::to_value(SyncSchedule::Manual.to_view()).unwrap(),
        json!({"type": "manual"})
    );
    assert_eq!(
        serde_json::to_value(SyncSchedule::Interval { minutes: 30 }.to_view()).unwrap(),
        json!({"type": "interval", "minutes": 30})
    );
    let time = NaiveTime::from_hms_opt(8, 30, 0).unwrap();
    assert_eq!(
        serde_json::to_value(SyncSchedule::Daily { time }.to_view()).unwrap(),
        json!({"type": "daily", "time": "08:30"})
    );
}

/// 任务视图的键名、取值与可空性锁死（旧 `to_view` 的 `json!` 形态，样本值互不相同）。
/// `created_at` / `next_run` 带本地时区偏移，钟面值与格式单独断言。
#[test]
fn sync_task_view_shape_is_locked() {
    use serde_json::{Value, json};
    let created = to_local(
        NaiveDate::from_ymd_opt(2026, 1, 2)
            .unwrap()
            .and_hms_opt(8, 30, 0)
            .unwrap(),
    );
    let next = to_local(
        NaiveDate::from_ymd_opt(2026, 1, 3)
            .unwrap()
            .and_hms_opt(9, 40, 0)
            .unwrap(),
    );
    let task = SyncTask {
        id: Uuid::nil(),
        created_at: created,
        def: SyncTaskDef {
            name: "备份照片".into(),
            direction: SyncDirection::Upload,
            local_dir: "C:/data/照片".into(),
            cloud_dir: "/备份/照片".into(),
            recursive: true,
            delete: false,
            exclude: vec!["*.tmp".into()],
            schedule: SyncScheduleRequest {
                kind: "interval".into(),
                minutes: Some(30),
                time: None,
            },
            watch: true,
        },
        last_run: Some(SyncRunSummary {
            at: "2026-01-02T09:00:00+08:00".into(),
            trigger: RunTrigger::Schedule,
            status: RunStatus::Partial,
            message: Some("同步完成，但有 1 项失败".into()),
            uploaded: 3,
            downloaded: 2,
            deleted: 1,
            failed: 1,
            skipped: 4,
        }),
        next_run: Some(next),
        last_error: Some("同步完成，但有 1 项失败".into()),
    };
    let view = task.to_view(true, Some("tr-9".into()));
    assert_eq!(
        serde_json::to_value(&view).unwrap(),
        json!({
            "id": "00000000-0000-0000-0000-000000000000",
            "name": "备份照片",
            "direction": "upload",
            "local_dir": "C:/data/照片",
            "cloud_dir": "/备份/照片",
            "recursive": true,
            "delete": false,
            "exclude": ["*.tmp"],
            "schedule": {"type": "interval", "minutes": 30},
            "watch": true,
            "created_at": iso_of(created),
            "running": true,
            "run_task_id": "tr-9",
            "last_run": {
                "at": "2026-01-02T09:00:00+08:00",
                "trigger": "schedule",
                "status": "partial",
                "message": "同步完成，但有 1 项失败",
                "uploaded": 3,
                "downloaded": 2,
                "deleted": 1,
                "failed": 1,
                "skipped": 4,
            },
            "next_run": iso_of(next),
            "last_error": "同步完成，但有 1 项失败",
        })
    );
    // 钟面值与格式（ISO 8601、秒精度）。
    let value = serde_json::to_value(&view).unwrap();
    assert!(
        value["created_at"]
            .as_str()
            .unwrap()
            .starts_with("2026-01-02T08:30:00")
    );
    assert!(
        value["next_run"]
            .as_str()
            .unwrap()
            .starts_with("2026-01-03T09:40:00")
    );

    // 未运行 / 从未跑过：可空键恒在、值为 null（旧 json! 的行为）。
    let idle = SyncTask {
        last_run: None,
        next_run: None,
        last_error: None,
        ..task
    };
    let value = serde_json::to_value(idle.to_view(false, None)).unwrap();
    assert_eq!(value.get("running"), Some(&json!(false)));
    assert_eq!(value.get("run_task_id"), Some(&Value::Null));
    assert_eq!(value.get("last_run"), Some(&Value::Null));
    assert_eq!(value.get("next_run"), Some(&Value::Null));
    assert_eq!(value.get("last_error"), Some(&Value::Null));
}
