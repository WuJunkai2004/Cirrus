use super::*;

fn def(direction: SyncDirection) -> SyncTaskDef {
    SyncTaskDef {
        name: "t".into(),
        direction,
        local_dir: "C:/data".into(),
        cloud_dir: "/backup".into(),
        recursive: true,
        delete: true,
        exclude: Vec::new(),
        schedule: model::SyncScheduleRequest {
            kind: "manual".into(),
            minutes: None,
            time: None,
        },
        watch: false,
    }
}

/// 护栏 1：定时 / 监控触发一律不带删除；手动触发才生效。
#[test]
fn auto_trigger_never_deletes() {
    let d = def(SyncDirection::Upload);
    for trigger in [RunTrigger::Schedule, RunTrigger::Watch] {
        assert_eq!(
            precheck(
                d.direction,
                &d.local_dir,
                trigger,
                d.delete,
                true,
                true,
                Some(Ok(1))
            ),
            PreCheck::Proceed { delete: false }
        );
    }
    assert_eq!(
        precheck(
            d.direction,
            &d.local_dir,
            RunTrigger::Manual,
            d.delete,
            true,
            true,
            Some(Ok(1))
        ),
        PreCheck::Proceed { delete: true }
    );
}

/// 护栏 2：delete 时来源为空 → skipped；来源查询失败 → failed（宁可不删）。
#[test]
fn delete_with_empty_or_unknown_source_never_deletes() {
    let upload = def(SyncDirection::Upload);
    let download = def(SyncDirection::Download);
    assert_eq!(
        precheck(
            upload.direction,
            &upload.local_dir,
            RunTrigger::Manual,
            true,
            true,
            true,
            Some(Ok(0))
        ),
        PreCheck::Skip("来源目录为空，已跳过删除".into())
    );
    assert_eq!(
        precheck(
            download.direction,
            &download.local_dir,
            RunTrigger::Manual,
            true,
            true,
            true,
            Some(Ok(0))
        ),
        PreCheck::Skip("来源目录为空，已跳过删除".into())
    );
    assert!(matches!(
        precheck(
            upload.direction,
            &upload.local_dir,
            RunTrigger::Manual,
            true,
            true,
            true,
            Some(Err("读取失败".into()))
        ),
        PreCheck::Fail(_)
    ));
    // 来源非空 → 正常执行（含删除）。
    assert_eq!(
        precheck(
            upload.direction,
            &upload.local_dir,
            RunTrigger::Manual,
            true,
            true,
            true,
            Some(Ok(2))
        ),
        PreCheck::Proceed { delete: true }
    );
}

/// 护栏 3：upload 本地目录不存在 → failed，即使计划里带删除。
#[test]
fn missing_local_dir_fails_before_cloud_calls() {
    let upload = def(SyncDirection::Upload);
    assert!(matches!(
        precheck(
            upload.direction,
            &upload.local_dir,
            RunTrigger::Manual,
            true,
            true,
            false,
            None
        ),
        PreCheck::Fail(_)
    ));
    // download 方向本地目标目录不存在不是拦截条件（由库按需创建）。
    assert_eq!(
        precheck(
            SyncDirection::Download,
            "D:/backup",
            RunTrigger::Manual,
            false,
            true,
            false,
            None
        ),
        PreCheck::Proceed { delete: false }
    );
}

/// 护栏 5：自动触发未登录 → skipped；手动运行不受此拦截（走登录错误）。
#[test]
fn auto_trigger_without_login_is_skipped() {
    assert_eq!(
        precheck(
            SyncDirection::Upload,
            "C:/data",
            RunTrigger::Schedule,
            false,
            false,
            true,
            None
        ),
        PreCheck::Skip("未登录".into())
    );
    assert_eq!(
        precheck(
            SyncDirection::Upload,
            "C:/data",
            RunTrigger::Watch,
            false,
            false,
            true,
            None
        ),
        PreCheck::Skip("未登录".into())
    );
    assert!(matches!(
        precheck(
            SyncDirection::Upload,
            "C:/data",
            RunTrigger::Manual,
            false,
            false,
            true,
            None
        ),
        PreCheck::Proceed { delete: false }
    ));
}
