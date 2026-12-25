use super::*;

fn event(owner: Option<&str>) -> TransferEvent {
    TransferEvent {
        json: "{}".into(),
        owner: owner.map(str::to_string),
    }
}

/// 账号只收自己发起的任务事件；本机 / 主人全量可见。
#[test]
fn visibility_follows_owner() {
    let alice = Some("alice");
    assert!(event_visible(&event(Some("alice")), alice));
    assert!(!event_visible(&event(Some("bob")), alice));
    assert!(
        !event_visible(&event(None), alice),
        "无发起者的任务对账号不可见"
    );
    // 本机 / 主人（account 为 `None`）：全量。
    let owner = None;
    assert!(event_visible(&event(Some("alice")), owner));
    assert!(event_visible(&event(None), owner));
}
