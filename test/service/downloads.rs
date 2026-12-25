use super::*;
use chrono::TimeZone;
use serde_json::json;

/// 请求体形态锁死：`overwrite` 缺省为 false，`paths` 必须给。
#[test]
fn download_request_dtos_parse() {
    let create: CreateDownloadRequest =
        serde_json::from_value(json!({"remote_path": "/相册/2024"})).expect("请求体应可解析");
    assert_eq!(create.remote_path, "/相册/2024");

    let local: LocalDownloadRequest = serde_json::from_value(json!({
        "paths": ["/相册/a.jpg", "/相册/夹"],
        "local_dir": "C:\\下载",
        "overwrite": true,
    }))
    .expect("请求体应可解析");
    assert_eq!(local.paths, ["/相册/a.jpg", "/相册/夹"]);
    assert_eq!(local.local_dir, "C:\\下载");
    assert!(local.overwrite);

    // 最小形态：只给 paths 与 local_dir 也能解析。
    let bare: LocalDownloadRequest = serde_json::from_value(json!({
        "paths": ["/相册/b.jpg"],
        "local_dir": "C:\\下载",
    }))
    .expect("缺省 overwrite 应可解析");
    assert_eq!(bare.paths, ["/相册/b.jpg"]);
    assert_eq!(bare.local_dir, "C:\\下载");
    assert!(!bare.overwrite, "overwrite 缺省为 false");
}

#[test]
fn validates_and_normalizes_remote_paths() {
    let raw = vec![" /a/b.txt ".to_string(), "/a/测 试/".to_string()];
    let paths = validate_remote_paths(&raw).unwrap();
    // 只去首尾空白；路径本身原样保留（云端路径由库负责归一化）。
    assert_eq!(paths, vec!["/a/b.txt", "/a/测 试/"]);
}

#[test]
fn rejects_empty_paths_and_root() {
    assert!(validate_remote_paths(&[]).is_err());
    assert!(validate_remote_paths(&["/".to_string()]).is_err());
    assert!(validate_remote_paths(&["///".to_string()]).is_err());
    assert!(validate_remote_paths(&["  ".to_string()]).is_err());
    assert!(validate_remote_paths(&["/a".to_string(), "/".to_string()]).is_err());
}

#[test]
fn all_succeeded_finishes_without_note() {
    assert_eq!(finish_of(3, 3, 0, 0, None), Finish::Succeeded);
}

#[test]
fn skips_without_failures_finish_with_note_not_failure() {
    // 部分跳过：仍算成功，备注带跳过数。
    assert_eq!(
        finish_of(5, 3, 2, 0, None),
        Finish::SucceededWithNote("2 项已存在，已跳过".to_string())
    );
    // 全部跳过：N 即总数。
    assert_eq!(
        finish_of(2, 0, 2, 0, None),
        Finish::SucceededWithNote("2 项已存在，已跳过".to_string())
    );
}

#[test]
fn any_failure_finishes_with_full_stats() {
    let msg = match finish_of(3, 1, 1, 1, Some("云端不存在")) {
        Finish::Failed(msg) => msg,
        other => panic!("应为失败收尾，实际 {other:?}"),
    };
    assert!(msg.contains("已下载 1 项"), "{msg}");
    assert!(msg.contains("同名跳过 1 项"), "{msg}");
    assert!(msg.contains("失败 1 项"), "{msg}");
    assert!(msg.contains("云端不存在"), "{msg}");
}

fn item(name: &str, folder: bool, size: u64) -> Entry {
    let at = chrono::Utc.with_ymd_and_hms(2024, 5, 6, 7, 8, 9).unwrap();
    let mut item = Entry::new(
        "t",
        name,
        if folder {
            EntryKind::Folder
        } else {
            EntryKind::File
        },
    );
    item.size = Some(size);
    item.modified = Some(at);
    item
}

/// 计划按名字排序；目录条目以 `/` 结尾、大小为 0；相对路径逐级拼接；
/// 不能当路径段的名字跳过；云端路径与相对路径分开算。
#[test]
fn children_are_sorted_and_unsafe_names_skipped() {
    let items = vec![
        item("b.txt", false, 3),
        item("甲", true, 9),
        item("..", false, 1),
        item("a/c", false, 1),
        item("", false, 1),
        item("a.txt", false, 2),
    ];
    let mut entries = Vec::new();
    append_children(&items, "/相册/", "甲/", &mut entries);
    let seen: Vec<(&str, u64, bool, &str)> = entries
        .iter()
        .map(|e| (e.rel.as_str(), e.size, e.dir, e.id.as_str()))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("甲/a.txt", 2, false, "t"),
            ("甲/b.txt", 3, false, "t"),
            ("甲/甲/", 0, true, "t"),
        ]
    );
    // zip 条目与计划一一对应，名字就是相对路径。
    let plan = Plan {
        zip_name: Some("x.zip".into()),
        entries,
        problems: Vec::new(),
    };
    let zips = zip_entries_of(&plan);
    let zips: Vec<(&str, bool, u64)> = zips
        .iter()
        .map(|z| (z.name.as_str(), z.dir, z.size))
        .collect();
    assert_eq!(
        zips,
        vec![
            ("甲/a.txt", false, 2),
            ("甲/b.txt", false, 3),
            ("甲/甲/", true, 0)
        ]
    );
}

/// 读端被丢弃（浏览器断开）后，写端失败且是 `BrokenPipe`——生产者据此
/// 按「取消」而不是「失败」收场。
#[tokio::test]
async fn pipe_write_after_reader_drops_is_broken_pipe() {
    let (reader, mut writer) = tokio::io::duplex(8);
    drop(reader);
    let err = writer.write_all(&[0u8; 8]).await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe, "{err}");
    assert!(matches!(io_stop(err), Stop::Cancelled));
    // 其它 io 错误按失败收场。
    assert!(matches!(io_stop(io::Error::other("x")), Stop::Failed(_)));
}

/// 生产者失败：响应体在 EOF 处回一个错误（连接被掐断），而不是干净地结束；
/// 成功时正常结束、没有任何条目。
#[tokio::test]
async fn body_stream_reports_producer_failure_at_eof() {
    let (reader, writer) = tokio::io::duplex(8);
    let outcome = Arc::new(Mutex::new(Some("云端读失败".to_string())));
    drop(writer);
    let mut stream = body_stream(reader, outcome).into_data_stream();
    let err = match stream.next().await {
        Some(Err(e)) => e,
        other => panic!("应为错误，实际 {other:?}"),
    };
    assert!(err.to_string().contains("云端读失败"), "{err}");

    let (reader, writer) = tokio::io::duplex(8);
    drop(writer);
    let mut stream = body_stream(reader, Arc::new(Mutex::new(None))).into_data_stream();
    assert!(stream.next().await.is_none(), "成功时应该是干净的 EOF");
}

/// 唯一的临时子目录，测试结束自动清理。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("cirrus-dl-test-{}-{tag}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn transfer_for_test() -> Arc<Transfer> {
    Transfer::new(TransferKind::Download, "测试任务", "测试目标")
}

fn replacement_for(dir: &TempDir, name: &str) -> Replacement {
    Replacement {
        target: dir.0.join(name),
        aside: None,
    }
}

#[tokio::test]
async fn replacement_ignores_absent_target() {
    let dir = TempDir::new("absent");
    let mut replace = replacement_for(&dir, "a.txt");
    let moved = replace.move_old_aside(&transfer_for_test()).await.unwrap();
    assert!(!moved);
    assert!(replace.aside.is_none());
}

#[tokio::test]
async fn failed_download_restores_old_file() {
    let dir = TempDir::new("restore-file");
    let target = dir.0.join("a.txt");
    std::fs::write(&target, "旧内容").unwrap();
    let mut replace = replacement_for(&dir, "a.txt");
    let aside = {
        assert!(replace.move_old_aside(&transfer_for_test()).await.unwrap());
        assert!(!target.exists());
        replace.aside.clone().unwrap()
    };
    assert!(aside.exists());
    // 模拟下载失败：旧文件改回原名，内容原样。
    replace.restore().await;
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "旧内容");
    assert!(!aside.exists());
}

#[tokio::test]
async fn committed_download_keeps_new_and_drops_old_copy() {
    let dir = TempDir::new("commit-file");
    let target = dir.0.join("a.txt");
    std::fs::write(&target, "旧内容").unwrap();
    let mut replace = replacement_for(&dir, "a.txt");
    assert!(replace.move_old_aside(&transfer_for_test()).await.unwrap());
    let aside = replace.aside.clone().unwrap();
    // 模拟新文件已完整落位。
    std::fs::write(&target, "新内容").unwrap();
    replace.commit().await;
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "新内容");
    assert!(!aside.exists());
}

#[tokio::test]
async fn failed_download_restores_old_directory_tree() {
    let dir = TempDir::new("restore-dir");
    let target = dir.0.join("文件夹");
    std::fs::create_dir_all(target.join("子目录")).unwrap();
    std::fs::write(target.join("子目录/old.txt"), "旧").unwrap();
    let mut replace = replacement_for(&dir, "文件夹");
    let aside = {
        assert!(replace.move_old_aside(&transfer_for_test()).await.unwrap());
        assert!(!target.exists());
        replace.aside.clone().unwrap()
    };
    // 模拟目录下载失败：整棵旧目录树改回原名。
    replace.restore().await;
    assert_eq!(
        std::fs::read_to_string(target.join("子目录/old.txt")).unwrap(),
        "旧"
    );
    assert!(!aside.exists());
}

#[tokio::test]
async fn committed_directory_swap_replaces_old_tree() {
    let dir = TempDir::new("commit-dir");
    let target = dir.0.join("文件夹");
    std::fs::create_dir_all(target.join("子目录")).unwrap();
    std::fs::write(target.join("子目录/old.txt"), "旧").unwrap();
    let mut replace = replacement_for(&dir, "文件夹");
    assert!(replace.move_old_aside(&transfer_for_test()).await.unwrap());
    // 模拟暂存目录下载完成、改名就位。
    let staging = dir.0.join("文件夹.cirrus-staging");
    std::fs::create_dir_all(staging.join("子目录")).unwrap();
    std::fs::write(staging.join("子目录/new.txt"), "新").unwrap();
    assert!(tokio::fs::rename(&staging, &target).await.is_ok());
    replace.commit().await;
    assert_eq!(
        std::fs::read_to_string(target.join("子目录/new.txt")).unwrap(),
        "新"
    );
    assert!(!replace.aside.as_ref().unwrap().exists());
}

/// 待处理只能被认领一次；已结束的任务不会被作废；认领与作废互斥。
#[test]
fn pending_is_claimed_or_expired_exactly_once() {
    let transfer = transfer_for_test();
    assert!(transfer.claim_pending());
    assert_eq!(transfer.status(), TransferStatus::Running);
    assert!(!transfer.claim_pending(), "第二次 GET 不能再认领");
    assert!(!transfer.expire_pending(), "运行中的不能被作废");

    let expired = transfer_for_test();
    assert!(expired.expire_pending());
    assert_eq!(expired.status(), TransferStatus::Cancelled);
    assert!(!expired.claim_pending(), "作废后不能被认领");
    assert!(!expired.expire_pending());
}

/// 计划字节：只累计文件，目录条目不计。
#[test]
fn plan_bytes_counts_files_only() {
    let items = vec![
        item("b.txt", false, 3),
        item("甲", true, 9),
        item("a.txt", false, 1),
    ];
    let mut entries = Vec::new();
    append_children(&items, "/目录", "", &mut entries);
    let plan = Plan {
        zip_name: None,
        entries,
        problems: Vec::new(),
    };
    assert_eq!(plan_bytes_of(&plan), 4);
}

/// 多选落盘的记账（与 `run_local_download` 的循环同样的步骤）：整批预登记后，
/// 逐个条目开工不再改总量；被跳过的条目立即退回它那份额度；结束时总量 = 已传。
#[test]
fn batch_plan_is_settled_per_entry() {
    let transfer = transfer_for_test();
    // 三个条目：文件 10、会被跳过的目录 20、目录（两个文件 5 + 25）。
    let plans = [10u64, 20, 30];
    transfer.plan_bytes(plans.iter().sum::<u64>() as i64);
    assert_eq!(transfer.snapshot().total, 60, "总量从开工起就是整批的量");

    // 条目一：库为它建进度对象时从额度里领走 10，传完。
    let left = transfer.planned_left();
    assert_eq!(transfer.claim_planned(10), 0, "预登记过的文件不再计入总量");
    transfer.add_processed(10);
    transfer.release_planned(unused_plan(
        plans[0],
        (left - transfer.planned_left()) as u64,
    ));
    let snapshot = transfer.snapshot();
    assert_eq!((snapshot.total, snapshot.processed), (60, 10));

    // 条目二：同名跳过，一个文件都没开工 → 它的 20 立即退回。
    let left = transfer.planned_left();
    transfer.release_planned(unused_plan(
        plans[1],
        (left - transfer.planned_left()) as u64,
    ));
    let snapshot = transfer.snapshot();
    assert_eq!(
        (snapshot.total, snapshot.processed),
        (40, 10),
        "跳过的条目从总量里退回"
    );

    // 条目三：两个文件 5 + 25，库建进度对象时从额度里领走。
    let left = transfer.planned_left();
    for size in [5i64, 25] {
        assert_eq!(transfer.claim_planned(size), 0);
        transfer.add_processed(size);
    }
    transfer.release_planned(unused_plan(
        plans[2],
        (left - transfer.planned_left()) as u64,
    ));
    let snapshot = transfer.snapshot();
    assert_eq!(
        (snapshot.total, snapshot.processed),
        (40, 40),
        "结束时总量 = 已传"
    );
    assert_eq!(transfer.settle_planned(), 0);
}

/// 统计后云端内容变了：条目比预登记的大，超出的部分由进度工厂照常计入总量，
/// 结算时不退任何额度。
#[test]
fn entry_larger_than_planned_keeps_the_excess() {
    let transfer = transfer_for_test();
    transfer.plan_bytes(10);
    let left = transfer.planned_left();
    // 库为一个 13 字节的文件建进度对象：额度里核销 10，超出的 3 计入总量。
    assert_eq!(transfer.claim_planned(13), 3);
    transfer.add_total(3);
    transfer.add_processed(13);
    let consumed = (left - transfer.planned_left()) as u64;
    assert_eq!(unused_plan(10, consumed), 0, "领走的不比预登记的多时才退");
    assert_eq!(transfer.release_planned(unused_plan(10, consumed)), 0);
    let snapshot = transfer.snapshot();
    assert_eq!((snapshot.total, snapshot.processed), (13, 13));
}
