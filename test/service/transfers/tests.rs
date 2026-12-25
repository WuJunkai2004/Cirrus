use super::*;
use crate::core::transfer::TransferKind;

/// 可见性：本机 / 主人（account 为 `None`）全量可见；
/// 账号只看得到自己发起的（发起者为空的任务对账号不可见）。
#[test]
fn visibility_follows_owner() {
    let owned = Transfer::new(TransferKind::Upload, "账号的任务", "/相册");
    owned.set_owner(Some("alice".into()));
    let orphan = Transfer::new(TransferKind::Sync, "同步任务", "/");
    assert!(visible_to(&owned, Some("alice")));
    assert!(!visible_to(&owned, Some("bob")));
    assert!(
        !visible_to(&orphan, Some("alice")),
        "无发起者的任务对账号不可见"
    );
    assert!(visible_to(&owned, None), "本机 / 主人全量可见");
    assert!(visible_to(&orphan, None));
}
