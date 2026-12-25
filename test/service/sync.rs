use cloud139::sync::ChangeKind;
use serde_json::json;

use super::*;

/// `SyncChange` 的取值（旧 `change_str` 的字面量）。
#[test]
fn sync_change_values_are_locked() {
    assert_eq!(serde_json::to_value(SyncChange::New).unwrap(), json!("new"));
    assert_eq!(
        serde_json::to_value(SyncChange::Changed).unwrap(),
        json!("changed")
    );
    assert_eq!(
        serde_json::to_value(SyncChange::Verify).unwrap(),
        json!("verify")
    );
}

/// 库的 `ChangeKind` → `SyncChange` 的映射与旧 `change_str` 一致
/// （ChangeKind 的变体可在外部构造；non_exhaustive 的兜底分支无法构出样本）。
#[test]
fn change_kind_mapping_matches_old_change_str() {
    assert_eq!(SyncChange::from(ChangeKind::New), SyncChange::New);
    assert_eq!(
        SyncChange::from(ChangeKind::SizeOrTime),
        SyncChange::Changed
    );
    assert_eq!(SyncChange::from(ChangeKind::Verify), SyncChange::Verify);
}

/// `SyncTarget` 的取值与库的映射（旧 `target_str` 的字面量）。
#[test]
fn sync_target_values_are_locked() {
    assert_eq!(
        serde_json::to_value(SyncTarget::Local).unwrap(),
        json!("local")
    );
    assert_eq!(
        serde_json::to_value(SyncTarget::Cloud).unwrap(),
        json!("cloud")
    );
    assert_eq!(
        SyncTarget::from(cloud139::sync::SyncTarget::Local),
        SyncTarget::Local
    );
    assert_eq!(
        SyncTarget::from(cloud139::sync::SyncTarget::Cloud),
        SyncTarget::Cloud
    );
}

/// 每种动作的序列化形态与旧 `action_to_json` 的 `json!` 字面量完全一致。
/// 库的 `SyncAction` 变体标了 `#[non_exhaustive]` 且没有公开的构造入口，
/// 外部 crate 造不出样本，因此这里直接构造本端枚举；库动作 → 枚举的
/// 字段映射由 `From` 的编译期解构保证（`SyncChange` / `SyncTarget` 的
/// 映射另有上面对照测试）。
#[test]
fn sync_plan_action_shapes_are_locked() {
    let cases = [
        (
            SyncPlanAction::Upload {
                path: "照片/IMG_0001.jpg".into(),
                size: 2048,
                change: SyncChange::New,
            },
            json!({
                "action": "upload",
                "path": "照片/IMG_0001.jpg",
                "size": 2048,
                "change": "new",
            }),
        ),
        (
            SyncPlanAction::Download {
                path: "文档/report.pdf".into(),
                size: 9,
                change: SyncChange::Changed,
            },
            json!({
                "action": "download",
                "path": "文档/report.pdf",
                "size": 9,
                "change": "changed",
            }),
        ),
        (
            SyncPlanAction::CreateDir {
                path: "备份".into(),
                target: SyncTarget::Local,
            },
            json!({"action": "create_dir", "path": "备份", "target": "local"}),
        ),
        (
            SyncPlanAction::Delete {
                path: "过期/旧文件.log".into(),
                target: SyncTarget::Cloud,
            },
            json!({"action": "delete", "path": "过期/旧文件.log", "target": "cloud"}),
        ),
        (
            SyncPlanAction::Skip {
                path: "一致.txt".into(),
            },
            json!({"action": "skip", "path": "一致.txt"}),
        ),
        (
            SyncPlanAction::Conflict {
                path: "冲突.bin".into(),
                reason: "两侧都是目录".into(),
            },
            json!({"action": "conflict", "path": "冲突.bin", "reason": "两侧都是目录"}),
        ),
        (SyncPlanAction::Unknown, json!({"action": "unknown"})),
    ];
    for (action, expected) in cases {
        assert_eq!(
            serde_json::to_value(&action).unwrap(),
            expected,
            "动作形态不一致：{action:?}"
        );
    }
}

/// verify 形态补充锁死（change 的第三个值只在上面的枚举级测试出现过）。
#[test]
fn sync_plan_action_verify_change_shape_is_locked() {
    let action = SyncPlanAction::Download {
        path: "校验/iso.img".into(),
        size: 1,
        change: SyncChange::Verify,
    };
    assert_eq!(
        serde_json::to_value(&action).unwrap(),
        json!({
            "action": "download",
            "path": "校验/iso.img",
            "size": 1,
            "change": "verify",
        })
    );
}

/// `SyncPlan` 响应的顶层形态（旧 plan 接口的 `json!` 字面量）。
#[test]
fn sync_plan_response_shape_is_locked() {
    let plan = SyncPlan {
        plan_id: "019876ea-9".into(),
        actions: vec![SyncPlanAction::Skip {
            path: "一致.txt".into(),
        }],
    };
    assert_eq!(
        serde_json::to_value(&plan).unwrap(),
        json!({
            "plan_id": "019876ea-9",
            "actions": [{"action": "skip", "path": "一致.txt"}],
        })
    );
}
