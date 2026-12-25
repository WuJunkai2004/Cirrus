use super::*;
use serde_json::json;
use tokio::io::AsyncReadExt;

/// 一个合法的 64 位十六进制 SHA-256（sha256("abc")），给带哈希的清单项用。
const SHA256_FOR_TEST: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

/// begin 响应的两种形态锁死：有要传的时是任务 id 与名字；全部跳过时
/// `task_id` / `name` 为 null、键不缺。旧 `json!` 形态。
#[test]
fn begin_upload_result_shape_is_locked() {
    let begun = BeginUploadResult {
        task_id: Some("019876ea-1".to_string()),
        name: Some("上传 2 个文件".to_string()),
        skip: vec!["子/传过的.jpg".to_string()],
    };
    assert_eq!(
        serde_json::to_value(&begun).unwrap(),
        json!({
            "task_id": "019876ea-1",
            "name": "上传 2 个文件",
            "skip": ["子/传过的.jpg"],
        })
    );
    let all_skipped = BeginUploadResult {
        task_id: None,
        name: None,
        skip: begun.skip,
    };
    let value = serde_json::to_value(&all_skipped).unwrap();
    assert_eq!(value.get("task_id"), Some(&json!(null)));
    assert_eq!(value.get("name"), Some(&json!(null)));
    assert_eq!(
        value.get("skip"),
        Some(&json!(["子/传过的.jpg"])),
        "键恒在，可为空数组"
    );
}

/// 请求体形态锁死：begin 清单的 `sha256` 可省略；local 直传的 `force` 可省略。
#[test]
fn upload_request_dtos_parse() {
    let begin: BeginUploadRequest = serde_json::from_value(json!({
        "path": "/相册",
        "force": true,
        "files": [
            {"name": "a.txt", "size": 3, "sha256": SHA256_FOR_TEST},
            {"name": "子/b.txt", "size": 5},
        ],
    }))
    .expect("begin 请求体应可解析");
    assert_eq!(begin.path, "/相册");
    assert!(begin.force);
    assert_eq!(begin.files.len(), 2);
    assert_eq!(begin.files[0].name, "a.txt");
    assert_eq!(begin.files[0].size, 3);
    assert_eq!(begin.files[0].sha256.as_deref(), Some(SHA256_FOR_TEST));
    assert_eq!(begin.files[1].sha256, None, "sha256 可省略");

    let local: LocalUploadRequest =
        serde_json::from_value(json!({"local_path": "C:\\照片", "remote_dir": "/备份"}))
            .expect("local 请求体应可解析");
    assert_eq!(local.local_path, "C:\\照片");
    assert_eq!(local.remote_dir, "/备份");
    assert!(!local.force, "force 缺省为 false");
}

/// [`pump_stream`] 的脱网来源：按需产出 `count` 块、每块 `len` 字节的同一模板
/// 克隆，取走一块记一笔（数到 `served`）——大文件的块不必真的物化出来。
struct QueueSource {
    template: Vec<u8>,
    remaining: usize,
    served: Arc<AtomicU64>,
}

impl QueueSource {
    fn repeat(served: &Arc<AtomicU64>, count: usize, len: usize) -> Self {
        Self {
            template: vec![0u8; len],
            remaining: count,
            served: Arc::clone(served),
        }
    }
}

impl ChunkSource for QueueSource {
    fn next_chunk(&mut self) -> ChunkFuture<'_> {
        let chunk = if self.remaining > 0 {
            self.remaining -= 1;
            self.served.fetch_add(1, Ordering::Relaxed);
            Some(self.template.clone())
        } else {
            None
        };
        Box::pin(async move { Ok(chunk) })
    }
}

/// 按给定内容逐块产出的来源（在线读端的按序断言用）。
struct ChunkList {
    chunks: VecDeque<Vec<u8>>,
    served: Arc<AtomicU64>,
}

impl ChunkList {
    fn new(served: &Arc<AtomicU64>, chunks: Vec<Vec<u8>>) -> Self {
        Self {
            chunks: chunks.into(),
            served: Arc::clone(served),
        }
    }
}

impl ChunkSource for ChunkList {
    fn next_chunk(&mut self) -> ChunkFuture<'_> {
        let next = self.chunks.pop_front();
        let served = Arc::clone(&self.served);
        Box::pin(async move {
            if let Some(chunk) = next {
                served.fetch_add(1, Ordering::Relaxed);
                Ok(Some(chunk))
            } else {
                Ok(None)
            }
        })
    }
}

/// 账号会话下的相对子路径校验：普通相对路径放行；绝对路径、点段、
/// 反斜杠分隔、空串都拒绝。
#[test]
fn sub_path_scope_rules() {
    assert!(sub_path_in_scope("a.txt"));
    assert!(sub_path_in_scope("sub/a.txt"));
    assert!(sub_path_in_scope("sub/dir/a.txt"));
    assert!(sub_path_in_scope("子 目录/图 片.jpg"));
    assert!(!sub_path_in_scope(""), "空子路径");
    assert!(!sub_path_in_scope("/a.txt"), "绝对路径");
    assert!(!sub_path_in_scope("/abs/a.txt"), "绝对路径");
    assert!(!sub_path_in_scope("../a.txt"), "点段爬出目标目录");
    assert!(!sub_path_in_scope("sub/../a.txt"), "中途点段");
    assert!(!sub_path_in_scope("./a.txt"), "当前目录段");
    assert!(!sub_path_in_scope("a/.."), "尾随点段");
    assert!(!sub_path_in_scope("sub\\a.txt"), "反斜杠分隔");
    assert!(!sub_path_in_scope("..\\a.txt"), "反斜杠 + 点段");
}

/// 临时落盘路径：文件名保留原始 basename（即云端名）；不同字段即使同名也各占一个槽位。
#[test]
fn temp_path_keeps_cloud_name_and_never_collides() {
    let dir = Path::new("C:/tmp/req");
    let a = temp_path_for(dir, "slot-1", "甲/图.jpg");
    let b = temp_path_for(dir, "slot-2", "乙/图.jpg");
    assert_ne!(a, b, "不同子目录的同名文件不能落到同一个临时路径");
    assert_eq!(a.file_name().and_then(|n| n.to_str()), Some("图.jpg"));
    assert_eq!(b.file_name().and_then(|n| n.to_str()), Some("图.jpg"));
    assert!(a.starts_with(dir.join("slot-1")));
    // 没有 basename 的字段（如 `/`）：给一个 .bin 名字，仍在自己的槽位里。
    let odd = temp_path_for(dir, "slot-3", "/");
    assert!(odd.starts_with(dir.join("slot-3")));
    assert!(odd.file_name().unwrap().to_string_lossy().ends_with(".bin"));
}

/// 本地上传计划：单个文件取自身大小；目录递归求和（子目录、更深层都要算到，
/// 空目录不影响）；不存在的路径按 0 计。
#[test]
fn local_upload_plan_sums_files_recursively() {
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir =
        Temp(std::env::temp_dir().join(format!("cirrus-upload-plan-{}", Uuid::new_v4().simple())));
    std::fs::create_dir_all(dir.0.join("子/更深")).unwrap();
    std::fs::write(dir.0.join("a.txt"), [0u8; 11]).unwrap();
    std::fs::write(dir.0.join("子/b.txt"), [0u8; 7]).unwrap();
    std::fs::write(dir.0.join("子/更深/c.txt"), [0u8; 2]).unwrap();
    std::fs::create_dir_all(dir.0.join("空目录")).unwrap();

    assert_eq!(local_upload_plan(&dir.0), 20, "目录 = 所有文件之和");
    assert_eq!(
        local_upload_plan(&dir.0.join("子/b.txt")),
        7,
        "单文件取自身大小"
    );
    assert_eq!(local_upload_plan(&dir.0.join("不存在")), 0);
}

fn item(temp_name: &str, sub_path: &str) -> UploadItem {
    UploadItem {
        temp: PathBuf::from(temp_name),
        sub_path: sub_path.to_string(),
    }
}

/// 目标落点：子路径的父目录部分决定云端父目录，临时文件名就是落地名。
#[test]
fn upload_targets_split_by_sub_path() {
    let targets = upload_targets(
        "/目标",
        &[
            item("a.txt", "a.txt"),
            item("b.txt", "sub/b.txt"),
            item("c.txt", "sub/dir/c.txt"),
        ],
    );
    assert_eq!(
        targets,
        vec![
            ("/目标".to_string(), "a.txt".to_string()),
            ("/目标/sub".to_string(), "b.txt".to_string()),
            ("/目标/sub/dir".to_string(), "c.txt".to_string()),
        ]
    );
}

/// 落点目录：没有子路径的文件就在目标目录；带子路径的归到父目录；
/// 子路径以 `/` 开头（父目录为空）时也按目标目录处理。
#[test]
fn target_dir_follows_sub_path() {
    assert_eq!(target_dir_of("/目标", "a.txt"), "/目标");
    assert_eq!(target_dir_of("/目标", "sub/b.txt"), "/目标/sub");
    assert_eq!(target_dir_of("/目标", "sub/dir/c.txt"), "/目标/sub/dir");
    assert_eq!(target_dir_of("/目标", "/a.txt"), "/目标");
    assert_eq!(target_dir_of("/目标", ""), "/目标");
}

/// 撞名判定只看落地目录的条目名：同名拒、不同名放；顶层文件夹已存在
/// 不影响它里面新名字的文件；子路径同名照拒。
#[test]
fn first_conflict_checks_exact_name_in_target_dir() {
    let mut existing: HashMap<String, HashSet<String>> = HashMap::new();
    existing.insert(
        "/目标".to_string(),
        ["旧.txt".to_string(), "目录".to_string()].into(),
    );
    existing.insert("/目标/目录".to_string(), HashSet::new());
    // 普通文件同名 → 拒。
    let targets = vec![("/目标".to_string(), "旧.txt".to_string())];
    assert_eq!(
        first_conflict(&targets, &existing).as_deref(),
        Some("/目标/旧.txt")
    );
    // 不同名 → 放。
    let targets = vec![("/目标".to_string(), "新.txt".to_string())];
    assert_eq!(first_conflict(&targets, &existing), None);
    // 顶层「目录」已存在，但里面的文件是新名字 → 放。
    let targets = vec![("/目标/目录".to_string(), "新.txt".to_string())];
    assert_eq!(first_conflict(&targets, &existing), None);
    // 子路径同名 → 拒。
    existing
        .get_mut("/目标/目录")
        .expect("子目录条目")
        .insert("旧.txt".to_string());
    let targets = vec![("/目标/目录".to_string(), "旧.txt".to_string())];
    assert_eq!(
        first_conflict(&targets, &existing).as_deref(),
        Some("/目标/目录/旧.txt")
    );
    // 多个文件里有一个撞名就拒（整个请求拒绝，返回第一个撞上的）。
    let targets = vec![
        ("/目标".to_string(), "新.txt".to_string()),
        ("/目标".to_string(), "旧.txt".to_string()),
    ];
    assert!(first_conflict(&targets, &existing).is_some());
    // 表里没有的目录不误报。生产路径上走不到这里：overwrite_conflict 先把每个
    // 目标目录都查一遍（目录不存在 = 空集；拉取失败则整个请求被拒，不放行）。
    let targets = vec![("/没查过的目录".to_string(), "旧.txt".to_string())];
    assert_eq!(first_conflict(&targets, &existing), None);
}

/// 覆盖闸只对没有「覆盖改」的账号会话生效：本机、主人、带覆盖改的账号都不受限。
#[tokio::test]
async fn no_overwrite_gate_applies_to_upload_only_accounts() {
    assert!(!needs_no_overwrite_gate(&Session::local()));
    assert!(!needs_no_overwrite_gate(&Session::owner_remote()));
    let over = crate::test_support::account_session_for_test(
        "/",
        &[Permission::Read, Permission::Write, Permission::Overwrite],
    )
    .await;
    assert!(!needs_no_overwrite_gate(&over));
    let uploader =
        crate::test_support::account_session_for_test("/", &[Permission::Read, Permission::Write])
            .await;
    assert!(needs_no_overwrite_gate(&uploader));
}

// ---- begin：数据请求的任务 id ----

/// `?task=` 的解析：没有参数、空值、名字相近的参数都不算；取第一个 `task=`。
#[test]
fn task_id_comes_from_the_query_string() {
    assert_eq!(task_of_query(None), None);
    assert_eq!(task_of_query(Some("")), None);
    assert_eq!(task_of_query(Some("task=")), None, "空值不算");
    assert_eq!(task_of_query(Some("xtask=abc")), None, "只是前缀相同不算");
    assert_eq!(task_of_query(Some("task=abc")), Some("abc"));
    assert_eq!(task_of_query(Some("a=1&task=abc&b=2")), Some("abc"));
}

// ---- begin：清单自检 ----

fn planned(name: &str, size: u64) -> PlannedFile {
    PlannedFile {
        name: name.to_string(),
        size,
        sha256: None,
    }
}

/// 带内容哈希的清单项（走流式直传）。
fn hashed(name: &str, size: u64, sha256: &str) -> PlannedFile {
    PlannedFile {
        name: name.to_string(),
        size,
        sha256: Some(sha256.to_string()),
    }
}

/// 清单非空、文件名非空、不重复；账号会话的子路径必须落在根文件夹内
/// （点段爬不出去），本机 / 主人不查子路径。
#[tokio::test]
async fn manifest_must_be_non_empty_unique_and_scoped() {
    assert!(
        validate_manifest(&mut [], &Session::local()).is_err(),
        "空清单"
    );
    assert!(
        validate_manifest(&mut [planned("  ", 1)], &Session::local()).is_err(),
        "空文件名"
    );
    assert!(
        validate_manifest(
            &mut [planned("a.txt", 1), planned("a.txt", 2)],
            &Session::local()
        )
        .is_err(),
        "重复的文件"
    );
    assert!(
        validate_manifest(
            &mut [planned("a.txt", 1), planned("b/a.txt", 2)],
            &Session::local()
        )
        .is_ok()
    );
    // 本机 / 主人：带 `..` 的子路径沿用旧行为，不在这里拒。
    assert!(validate_manifest(&mut [planned("../a.txt", 1)], &Session::local()).is_ok());
    assert!(validate_manifest(&mut [planned("../a.txt", 1)], &Session::owner_remote()).is_ok());
    // 账号会话：点段、绝对路径都是越界。
    let account = crate::test_support::account_session_for_test(
        "/相册",
        &[Permission::Read, Permission::Write],
    )
    .await;
    let error = validate_manifest(&mut [planned("../a.txt", 1)], &account).unwrap_err();
    assert_eq!(
        (error.status, error.code),
        (StatusCode::FORBIDDEN, "out_of_scope")
    );
    let error = validate_manifest(&mut [planned("/abs/a.txt", 1)], &account).unwrap_err();
    assert_eq!(error.code, "out_of_scope");
    assert!(validate_manifest(&mut [planned("子/a.txt", 1)], &account).is_ok());
}

/// 任务名：单个文件用文件名，多个是「上传 N 个文件」。
#[test]
fn task_name_follows_the_manifest() {
    assert_eq!(task_name(&[planned("相册/甲.jpg", 1)]), "甲.jpg");
    assert_eq!(
        task_name(&[planned("a.jpg", 1), planned("b.jpg", 2)]),
        "上传 2 个文件"
    );
}

// ---- begin：预检 ----

fn cloud(name: &str, size: Option<u64>) -> Entry {
    let mut item = Entry::new("t", name, EntryKind::File);
    item.size = size;
    item
}

fn cloud_dir(name: &str) -> Entry {
    Entry::new("t", name, EntryKind::Folder)
}

/// 预检的三种判定：没有同名 → 传；同名同大小 → 跳过（上次传上去的）；
/// 同名不同大小 → 冲突。子路径按它的落地目录判，顺序保持清单顺序。
#[test]
fn classify_skips_identical_and_flags_different() {
    let mut existing = HashMap::new();
    existing.insert(
        "/目标".to_string(),
        vec![cloud("传过的.jpg", Some(10)), cloud("旧的.jpg", Some(9))],
    );
    existing.insert("/目标/子".to_string(), vec![cloud("传过的.jpg", Some(10))]);
    let files = [
        planned("新的.jpg", 5),
        planned("传过的.jpg", 10),
        planned("旧的.jpg", 10),
        planned("子/传过的.jpg", 10),
        planned("子/新的.jpg", 7),
        planned("没查过的目录/新的.jpg", 7),
    ];
    let pre = classify(&files, "/目标", &existing, false);
    let names: Vec<&str> = pre.upload.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["新的.jpg", "子/新的.jpg", "没查过的目录/新的.jpg"]);
    assert_eq!(pre.skip, ["传过的.jpg", "子/传过的.jpg"]);
    assert_eq!(pre.conflicts, [("/目标/旧的.jpg".to_string(), false)]);
    assert_eq!(pre.conflict_path(false), Some("/目标/旧的.jpg"));
    assert_eq!(pre.conflict_path(true), None, "没有撞上目录");
}

/// 同名目录是冲突，`force` 也救不了；云端没给大小的同名文件判不了是否同一个，按冲突。
#[test]
fn classify_treats_folders_and_unknown_sizes_as_conflicts() {
    let mut existing = HashMap::new();
    existing.insert(
        "/目标".to_string(),
        vec![cloud_dir("照片"), cloud("大小未知.bin", None)],
    );
    let files = [planned("照片", 3), planned("大小未知.bin", 3)];
    let pre = classify(&files, "/目标", &existing, false);
    assert!(pre.upload.is_empty());
    assert!(pre.skip.is_empty());
    assert_eq!(pre.conflict_path(true), Some("/目标/照片"));
    assert_eq!(pre.conflict_path(false), Some("/目标/大小未知.bin"));
    // force：同名文件放行（进上传清单，仍按清单顺序）；同名目录照样不传。
    let pre = classify(&files, "/目标", &existing, true);
    let names: Vec<&str> = pre.upload.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["大小未知.bin"], "只有撞上文件的那个进了上传清单");
    assert_eq!(
        pre.conflict_path(true),
        Some("/目标/照片"),
        "冲突记录照旧，供调用方拒绝"
    );
}

/// force 下同名同大小的仍然是跳过（上次传的没变，没有理由再传一遍），
/// 新名字与放行的冲突条目一起按清单顺序进上传清单。
#[test]
fn classify_with_force_keeps_skips_and_orders_uploads() {
    let mut existing = HashMap::new();
    existing.insert(
        "/目标".to_string(),
        vec![cloud("传过的.jpg", Some(10)), cloud("旧的.jpg", Some(9))],
    );
    let files = [
        planned("传过的.jpg", 10),
        planned("旧的.jpg", 10),
        planned("新的.jpg", 4),
    ];
    let pre = classify(&files, "/目标", &existing, true);
    let names: Vec<&str> = pre.upload.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["旧的.jpg", "新的.jpg"]);
    assert_eq!(pre.skip, ["传过的.jpg"]);
}

// ---- 流式接收的暂存中转站 ----

/// 额度：排队的 + 接收中的不超过预算，传完一个让出额度后等待者才拿得到；
/// 单个比预算还大的文件在什么都没占时放行，之后其它文件得等它传完。
#[tokio::test]
async fn staging_budget_blocks_until_released() {
    let staging = Arc::new(Staging::default());
    let transfer = Arc::new(Transfer::new(TransferKind::Upload, "任务", "/目标"));
    let half = STAGING_BUDGET / 2;
    staging.reserve(half, &transfer).await.unwrap();
    staging.reserve(half, &transfer).await.unwrap();
    // 预算用完：第三个文件卡在等额度。
    let waiter = {
        let staging = Arc::clone(&staging);
        let transfer = Arc::clone(&transfer);
        tokio::spawn(async move { staging.reserve(1, &transfer).await })
    };
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!waiter.is_finished(), "额度没让出来之前不该放行");
    staging.release(half);
    waiter.await.unwrap().unwrap();
    assert_eq!(staging.inner.lock().unwrap().staged, half + 1);
    // 单个超大文件：还有东西占着额度时照样等。
    let huge = STAGING_BUDGET * 4;
    let waiter = {
        let staging = Arc::clone(&staging);
        let transfer = Arc::clone(&transfer);
        tokio::spawn(async move { staging.reserve(huge, &transfer).await })
    };
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!waiter.is_finished());
    staging.release(half);
    staging.release(1);
    waiter.await.unwrap().unwrap();
    assert_eq!(
        staging.inner.lock().unwrap().staged,
        huge,
        "什么都没占时超大文件放行"
    );
}

/// 消费者：队列空时等生产者；生产者收尾（带中断原因）后排空队列即返回 `None`。
#[tokio::test]
async fn staging_queue_drains_after_close() {
    let staging = Arc::new(Staging::default());
    let transfer = Arc::new(Transfer::new(TransferKind::Upload, "任务", "/目标"));
    let consumer = {
        let staging = Arc::clone(&staging);
        let transfer = Arc::clone(&transfer);
        tokio::spawn(async move {
            let mut got: Vec<String> = Vec::new();
            while let Some(staged) = staging.next(&transfer).await {
                got.push(staged.sub_path().to_string());
            }
            got
        })
    };
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!consumer.is_finished(), "生产者没收尾，队列空也该等");
    for (name, size) in [("a", 3u64), ("b", 5)] {
        staging.push(Staged::Disk {
            item: item("t", name),
            size,
        });
    }
    staging.close(Some(ApiError::partial("连接断开")));
    assert_eq!(consumer.await.unwrap(), ["a", "b"]);
    assert_eq!(
        staging.take_producer_error().map(|e| e.message),
        Some("连接断开".to_string())
    );
    assert!(staging.take_producer_error().is_none(), "只取一次");
}

/// 停止条件：任务取消、后台上传已停都会让等额度的生产者立刻返回原因，
/// 消费者的 `next` 在任务取消后返回 `None`。
#[tokio::test]
async fn staging_stops_on_cancel_and_worker_failure() {
    let staging = Arc::new(Staging::default());
    let transfer = Arc::new(Transfer::new(TransferKind::Upload, "任务", "/目标"));
    let full = STAGING_BUDGET;
    staging.reserve(full, &transfer).await.unwrap();

    // 后台上传失败：等额度的生产者带着原因返回。
    let waiter = {
        let staging = Arc::clone(&staging);
        let transfer = Arc::clone(&transfer);
        tokio::spawn(async move { staging.reserve(1, &transfer).await })
    };
    tokio::time::sleep(Duration::from_millis(30)).await;
    staging.stop_worker(ApiError::partial("云端拒绝写入"));
    let error = waiter.await.unwrap().unwrap_err();
    assert_eq!(error.message, "云端拒绝写入");
    assert!(staging.worker_stopped());

    // 任务取消：即使额度空着也不再接收。
    let staging = Arc::new(Staging::default());
    transfer.cancel.cancel();
    let error = staging.reserve(1, &transfer).await.unwrap_err();
    assert_eq!(
        (error.status, error.code),
        (StatusCode::BAD_REQUEST, "cancelled")
    );
    assert!(staging.next(&transfer).await.is_none());
}

/// 流式条目测试助手：自带结论槽（调用方留一份给泵 / 落账用）。
fn stream_item(slot: &OutcomeSlot, sub_path: &str, size: u64, reader: DuplexStream) -> Staged {
    Staged::Stream {
        sub_path: sub_path.to_string(),
        size,
        sha256: SHA256_FOR_TEST.to_string(),
        reader,
        slot: Arc::clone(slot),
    }
}

/// 流式直传的读端与落盘文件走同一个先进先出的队列；额度只记落盘的。
#[tokio::test]
async fn staging_queue_keeps_stream_and_disk_in_order() {
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let slot: OutcomeSlot = Arc::default();
    let (reader, _writer) = tokio::io::duplex(16);
    staging.push(Staged::Disk {
        item: item("t1", "落盘.txt"),
        size: 1,
    });
    staging
        .push_stream(stream_item(&slot, "直传.bin", 2, reader), &transfer)
        .expect("后台还在跑，入队应当放行");
    staging.close(None);
    let first = staging.next(&transfer).await.expect("第一个条目");
    assert_eq!(first.sub_path(), "落盘.txt");
    assert_eq!(first.reserved(), 1, "落盘文件占暂存额度");
    let second = staging.next(&transfer).await.expect("第二个条目");
    assert_eq!(second.sub_path(), "直传.bin");
    assert_eq!(second.reserved(), 0, "流式直传不占暂存额度");
    assert!(second.temp_path().is_none(), "流式直传没有落盘文件");
    assert!(staging.next(&transfer).await.is_none(), "队列已排空");
}

// ---- 流式直传 ----

/// 数据请求的路由表：带哈希的字段走流式直传，没带的落盘暂存；大小原样。
#[test]
fn declared_map_routes_hashed_files_to_stream() {
    let files = [
        planned("落盘.txt", 3),
        hashed("直传/直传.bin", 5, SHA256_FOR_TEST),
    ];
    let map = declared_map(&files);
    let disk = map.get("落盘.txt").expect("落盘条目");
    assert_eq!(disk.size, 3);
    assert_eq!(disk.sha256, None, "没带哈希 → 落盘暂存");
    let stream = map.get("直传/直传.bin").expect("直传条目");
    assert_eq!(stream.size, 5);
    assert_eq!(
        stream.sha256.as_deref(),
        Some(SHA256_FOR_TEST),
        "带哈希 → 直传"
    );
}

/// sha256：合法（大小写都行）就放行并统一按小写存；长度不对、非十六进制、
/// 空串都 400、不建任务。没带哈希的条目不受影响。
#[tokio::test]
async fn manifest_sha256_must_be_hex64_and_is_lowercased() {
    let mut files = [hashed("a.txt", 1, SHA256_FOR_TEST)];
    assert!(validate_manifest(&mut files, &Session::local()).is_ok());
    assert_eq!(files[0].sha256.as_deref(), Some(SHA256_FOR_TEST));
    let upper = SHA256_FOR_TEST.to_ascii_uppercase();
    let mut files = [hashed("a.txt", 1, &upper)];
    assert!(validate_manifest(&mut files, &Session::local()).is_ok());
    assert_eq!(
        files[0].sha256.as_deref(),
        Some(SHA256_FOR_TEST),
        "统一按小写存"
    );
    for bad in [
        "",
        "ba7816bf",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad00",
        "zz7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    ] {
        let mut files = [hashed("a.txt", 1, bad)];
        let error = validate_manifest(&mut files, &Session::local()).unwrap_err();
        assert_eq!(error.status, StatusCode::BAD_REQUEST, "sha256 = {bad:?}");
    }
    let mut files = [planned("a.txt", 1)];
    assert!(validate_manifest(&mut files, &Session::local()).is_ok());
    assert_eq!(files[0].sha256, None, "没带哈希的条目原样放行");
}

/// 秒传命中判定：上传成功且库一个字节都没读走才算；空文件没有可读的东西，不算。
#[test]
fn instant_hit_requires_success_without_reads() {
    assert!(!instant_hit(0, 0), "空文件走的是普通创建");
    assert!(instant_hit(10, 0), "没读过输入 = 云端按哈希直接秒传");
    assert!(!instant_hit(10, 10), "正常上传读走了全部字节");
    assert!(!instant_hit(10, 3), "读过一部分说明分片上传已启动");
}

/// 收尾备注：秒传与 begin 时的同名跳过合并成一句，为零的段不出现。
#[test]
fn instant_note_merges_skip_and_instant_counts() {
    assert_eq!(instant_note(0, 2), "2 项秒传");
    assert_eq!(instant_note(3, 1), "3 项已存在，已跳过，1 项秒传");
}

/// 计数读端：只统计真正被读走的字节；写端关闭后读到 EOF（0 字节）不计数。
#[tokio::test]
async fn counting_reader_tracks_consumed_bytes() {
    let (reader, mut writer) = tokio::io::duplex(64);
    writer.write_all([1u8; 6].as_slice()).await.unwrap();
    let consumed = Arc::new(AtomicU64::new(0));
    let mut reader = CountingReader {
        inner: reader,
        consumed: Arc::clone(&consumed),
    };
    let mut buf = [0u8; 3];
    reader.read_exact(&mut buf).await.unwrap();
    assert_eq!(consumed.load(Ordering::Relaxed), 3);
    reader.read_exact(&mut buf).await.unwrap();
    assert_eq!(consumed.load(Ordering::Relaxed), 6, "写端一共写了 6 个字节");
    // 写端关闭后（duplex 的 Drop 关闭两个方向）再读是 EOF（0 字节），不计数。
    drop(writer);
    let eof = reader.read(&mut [0u8; 8]).await.unwrap();
    assert_eq!(eof, 0);
    assert_eq!(consumed.load(Ordering::Relaxed), 6);
}

/// 泵测试的统一超时：挂死必须表现为失败，不能卡住整个测试进程。
const PUMP_TIMEOUT: Duration = Duration::from_secs(5);

/// 泵循环的停止条件：任务取消或后台上传已停，取第一块之前就带原因返回。
#[tokio::test]
async fn pump_stops_on_cancel_and_worker_failure() {
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let served = Arc::new(AtomicU64::new(0));

    // 后台上传已停：第一块还没取就带原因返回。
    let staging = Arc::new(Staging::default());
    staging.stop_worker(ApiError::partial("云端拒绝写入"));
    let slot: OutcomeSlot = Arc::default();
    let (_, writer) = tokio::io::duplex(64);
    let mut source = QueueSource::repeat(&served, 1, 4);
    let error = tokio::time::timeout(
        PUMP_TIMEOUT,
        pump_stream(
            Arc::clone(&transfer),
            Arc::clone(&staging),
            writer,
            &mut source,
            "文件.bin",
            4,
            &slot,
        ),
    )
    .await
    .expect("泵应当立即返回")
    .unwrap_err();
    assert_eq!(error.message, "云端拒绝写入");
    assert_eq!(served.load(Ordering::Relaxed), 0, "停止后不再取块");

    // 任务取消：同样带原因返回。
    let staging = Arc::new(Staging::default());
    transfer.cancel.cancel();
    let slot: OutcomeSlot = Arc::default();
    let (_, writer) = tokio::io::duplex(64);
    let mut source = QueueSource::repeat(&served, 1, 4);
    let error = tokio::time::timeout(
        PUMP_TIMEOUT,
        pump_stream(
            Arc::clone(&transfer),
            Arc::clone(&staging),
            writer,
            &mut source,
            "文件.bin",
            4,
            &slot,
        ),
    )
    .await
    .expect("泵应当立即返回")
    .unwrap_err();
    assert_eq!(
        (error.status, error.code),
        (StatusCode::BAD_REQUEST, "cancelled")
    );
    assert_eq!(served.load(Ordering::Relaxed), 0);
}

/// 问题 1 的回归：后台不再消费队列时（这里模拟初始化失败退出），卡在写管道上的
/// 泵必须被唤醒并带原因返回——stop_worker 清空队列、读端松手、写立刻失败。
#[tokio::test]
async fn worker_exit_releases_blocked_stream_pump() {
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let served = Arc::new(AtomicU64::new(0));
    let chunk: usize = 256 * 1024;
    let size: usize = 8 * 1024 * 1024;

    // 流式条目先入队（后台还在初始化），泵随即开工、写满管道后卡住。
    let slot: OutcomeSlot = Arc::default();
    let (reader, writer) = tokio::io::duplex(STREAM_PIPE_BUFFER);
    staging
        .push_stream(
            stream_item(&slot, "大文件.bin", size as u64, reader),
            &transfer,
        )
        .expect("后台还在初始化，入队应当放行");
    let pump = {
        let transfer = Arc::clone(&transfer);
        let staging = Arc::clone(&staging);
        let served = Arc::clone(&served);
        let slot = Arc::clone(&slot);
        tokio::spawn(async move {
            let mut source = QueueSource::repeat(&served, size / chunk, chunk);
            pump_stream(
                transfer,
                staging,
                writer,
                &mut source,
                "大文件.bin",
                size as u64,
                &slot,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        served.load(Ordering::Relaxed),
        (STREAM_PIPE_BUFFER / chunk + 1) as u64,
        "泵写满管道后卡在下一块上"
    );

    // 后台初始化失败退出：upload_worker 的收尾 stop_worker 会清队列、松开读端。
    staging.stop_worker(ApiError::internal("云端目录建不出来"));
    let error = tokio::time::timeout(PUMP_TIMEOUT, pump)
        .await
        .expect("泵必须在后台退出后被唤醒返回，而不是挂死")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.message, "云端目录建不出来");
    assert_eq!(
        served.load(Ordering::Relaxed),
        (STREAM_PIPE_BUFFER / chunk + 1) as u64,
        "停手后不再取块"
    );
}

/// 问题 1 的回归，取消窗口的两处收口：(a) 已取消后流式条目不再入队（入队与
/// 「worker 已停」在同一把锁里判定，队列里不留没人消费的读端）；(b) 上一个文件
/// 收尾的窗口里已卡在写管道上的泵，被 worker 的收尾（stop_worker 清队列）唤醒、
/// 带取消原因返回。
#[tokio::test]
async fn cancelled_task_refuses_stream_push_and_releases_pump() {
    // (a) 任务已取消：push_stream 拒绝入队。
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    transfer.cancel.cancel();
    let slot: OutcomeSlot = Arc::default();
    let (reader, _writer) = tokio::io::duplex(STREAM_PIPE_BUFFER);
    let error = staging
        .push_stream(stream_item(&slot, "a.bin", 1, reader), &transfer)
        .unwrap_err();
    assert_eq!(
        (error.status, error.code),
        (StatusCode::BAD_REQUEST, "cancelled")
    );
    assert!(
        staging.inner.lock().unwrap().queue.is_empty(),
        "拒绝入队：队列里不留没人消费的读端"
    );

    // (b) 泵已卡在写管道上时任务被取消。
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let served = Arc::new(AtomicU64::new(0));
    let slot: OutcomeSlot = Arc::default();
    let (reader, writer) = tokio::io::duplex(STREAM_PIPE_BUFFER);
    staging
        .push_stream(
            stream_item(&slot, "b.bin", 2 * 1024 * 1024, reader),
            &transfer,
        )
        .expect("还没取消，入队应当放行");
    let pump = {
        let transfer = Arc::clone(&transfer);
        let staging = Arc::clone(&staging);
        let served = Arc::clone(&served);
        let slot = Arc::clone(&slot);
        tokio::spawn(async move {
            let mut source = QueueSource::repeat(&served, 8, 256 * 1024);
            pump_stream(
                transfer,
                staging,
                writer,
                &mut source,
                "b.bin",
                2 * 1024 * 1024,
                &slot,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    transfer.cancel.cancel();
    // upload_worker 在取消后的收尾动作：stop_worker 清队列、松开读端。
    staging.stop_worker(cancelled_error());
    let error = tokio::time::timeout(PUMP_TIMEOUT, pump)
        .await
        .expect("泵必须在取消后被唤醒返回，而不是挂死")
        .unwrap()
        .unwrap_err();
    assert_eq!(
        (error.status, error.code),
        (StatusCode::BAD_REQUEST, "cancelled")
    );
}

/// 问题 2 的回归：流式文件上传失败、剩余超过暂存额度（64 MiB）→ 泵带原因中断，
/// 不把字段剩余的几十 MB 白白读完；读了多少字节有精确断言。
#[tokio::test]
async fn failed_stream_aborts_when_remaining_exceeds_budget() {
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let served = Arc::new(AtomicU64::new(0));
    let chunk: usize = 256 * 1024;
    let size: usize = 3 * (STAGING_BUDGET as usize);

    let slot: OutcomeSlot = Arc::default();
    let (reader, writer) = tokio::io::duplex(STREAM_PIPE_BUFFER);
    staging
        .push_stream(stream_item(&slot, "大.bin", size as u64, reader), &transfer)
        .expect("后台还在跑，入队应当放行");
    let pump = {
        let transfer = Arc::clone(&transfer);
        let staging = Arc::clone(&staging);
        let served = Arc::clone(&served);
        let slot = Arc::clone(&slot);
        tokio::spawn(async move {
            let mut source = QueueSource::repeat(&served, size / chunk + 20, chunk);
            pump_stream(
                transfer,
                staging,
                writer,
                &mut source,
                "大.bin",
                size as u64,
                &slot,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    // 后台在第 3 片上失败、松开读端（worker 处理完这个文件后读端随迭代结束丢弃）；
    // 结论稍后才落账——泵要先等到它。
    let staged = staging
        .inner
        .lock()
        .unwrap()
        .queue
        .pop_front()
        .expect("读端在队列里");
    drop(staged);
    tokio::time::sleep(Duration::from_millis(50)).await;
    staging.record_outcome(&slot, StreamOutcome::Failed);

    let error = tokio::time::timeout(PUMP_TIMEOUT, pump)
        .await
        .expect("泵应当在结论落账后返回")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        error.message.contains("已中止"),
        "中断原因要说清：{}",
        error.message
    );
    assert_eq!(
        served.load(Ordering::Relaxed),
        (STREAM_PIPE_BUFFER / chunk + 1) as u64,
        "中断后不再读字段的剩余部分：只吃满管道 + 卡住的那一块"
    );
}

/// 问题 2 的另一侧：流式文件上传失败、剩余 ≤ 64 MiB → 排空剩余字节后照常返回
/// （整批不停，multipart 的后续字段不错位）。
#[tokio::test]
async fn failed_stream_drains_when_remaining_within_budget() {
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let served = Arc::new(AtomicU64::new(0));

    // 后台在第 3 片上失败、松开读端、落账失败；字段总共 8 KiB，声明的 2 MiB
    // 减去已收的 1 KiB，剩余远在额度之内。
    let slot: OutcomeSlot = Arc::default();
    let (reader, writer) = tokio::io::duplex(STREAM_PIPE_BUFFER);
    drop(reader);
    staging.record_outcome(&slot, StreamOutcome::Failed);
    let mut source = QueueSource::repeat(&served, 8, 1024);
    let result = tokio::time::timeout(
        PUMP_TIMEOUT,
        pump_stream(
            Arc::clone(&transfer),
            Arc::clone(&staging),
            writer,
            &mut source,
            "小.bin",
            2 * 1024 * 1024,
            &slot,
        ),
    )
    .await
    .expect("泵应当返回");
    assert!(result.is_ok(), "剩余在额度内：排空后继续，不是错误");
    assert_eq!(
        served.load(Ordering::Relaxed),
        8,
        "字段的剩余部分被读完丢弃"
    );
}

/// 问题 2 的回归：字段累计字节超过清单声明的大小 → 立即中断，不无限读下去；
/// 读端拿到的字节恰好是声明大小以内的部分。
#[tokio::test]
async fn overlong_field_aborts_without_endless_drain() {
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let served = Arc::new(AtomicU64::new(0));
    let slot: OutcomeSlot = Arc::default();
    let (mut reader, writer) = tokio::io::duplex(1024 * 1024);
    let mut source = QueueSource::repeat(&served, 5, 16);
    let error = tokio::time::timeout(
        PUMP_TIMEOUT,
        pump_stream(
            Arc::clone(&transfer),
            Arc::clone(&staging),
            writer,
            &mut source,
            "超长.bin",
            32,
            &slot,
        ),
    )
    .await
    .expect("泵应当返回")
    .unwrap_err();
    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    assert!(error.message.contains("超过声明"), "{}", error.message);
    assert_eq!(
        served.load(Ordering::Relaxed),
        3,
        "第三块就超出声明大小：后面的块不再读"
    );
    let mut got = vec![0u8; 32];
    reader.read_exact(&mut got).await.unwrap();
}

/// 泵循环的两种收场：读端在线时字节按序到达；秒传（后台没读输入就成功）时读端
/// 被关掉，泵写失败、等结论落账后排空剩余块、照常返回，multipart 的后续字段
/// 不会错位。
#[tokio::test]
async fn pump_drains_on_instant_upload() {
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let served = Arc::new(AtomicU64::new(0));
    let chunks: Vec<Vec<u8>> = vec![vec![7u8; 10], vec![8u8; 10], vec![9u8; 10]];

    // 读端在线：三块按序到达，泵以 Ok 收场（正常上传不需要任何结论）。
    let slot: OutcomeSlot = Arc::default();
    let (mut reader, writer) = tokio::io::duplex(16);
    let pump = {
        let transfer = Arc::clone(&transfer);
        let staging = Arc::clone(&staging);
        let served = Arc::clone(&served);
        let slot = Arc::clone(&slot);
        tokio::spawn(async move {
            let mut source = ChunkList::new(&served, chunks);
            pump_stream(
                transfer,
                staging,
                writer,
                &mut source,
                "在线.bin",
                30,
                &slot,
            )
            .await
        })
    };
    let mut got = vec![0u8; 30];
    tokio::time::timeout(PUMP_TIMEOUT, reader.read_exact(&mut got))
        .await
        .expect("读端在线时字节应当流动")
        .unwrap();
    tokio::time::timeout(PUMP_TIMEOUT, pump)
        .await
        .expect("泵应当收场")
        .unwrap()
        .unwrap();
    assert_eq!(got, [vec![7u8; 10], vec![8u8; 10], vec![9u8; 10]].concat());
    assert_eq!(served.load(Ordering::Relaxed), 3);

    // 秒传：后台没读输入就成功——先松开读端（泵的写失败、转去等结论）、后落账
    // Instant，泵把剩余块读完丢弃、照常返回 Ok。
    let slot: OutcomeSlot = Arc::default();
    let (reader, writer) = tokio::io::duplex(16);
    let pump = {
        let transfer = Arc::clone(&transfer);
        let staging = Arc::clone(&staging);
        let served = Arc::clone(&served);
        let slot = Arc::clone(&slot);
        tokio::spawn(async move {
            let mut source =
                ChunkList::new(&served, vec![vec![7u8; 10], vec![8u8; 10], vec![9u8; 10]]);
            pump_stream(
                transfer,
                staging,
                writer,
                &mut source,
                "秒传.bin",
                30,
                &slot,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(reader);
    tokio::time::sleep(Duration::from_millis(50)).await;
    staging.record_outcome(&slot, StreamOutcome::Instant);
    let result = tokio::time::timeout(PUMP_TIMEOUT, pump)
        .await
        .expect("秒传后泵应当返回，而不是挂死")
        .unwrap();
    assert!(result.is_ok(), "排空不是错误：{:?}", result.err());
    assert_eq!(
        served.load(Ordering::Relaxed),
        6,
        "两轮的块都被取走（排空也把源读完）"
    );
}

/// 结论兜底守卫：处理路径没落账就丢弃条目（建父目录失败、任何早退的等价路径）
/// → 兜底 Failed；处理路径落过账 → 兜底是空操作，不覆盖真结论；落过账且被泵
/// 取走后，守卫丢弃也不再补写（槽保持空）。
/// 落盘条目不挂守卫。
#[test]
fn outcome_guard_falls_back_to_failed_and_respects_real_outcomes() {
    let staging = Arc::new(Staging::default());
    let slot: OutcomeSlot = Arc::default();
    let (reader, _writer) = tokio::io::duplex(16);
    let staged_item = stream_item(&slot, "兜底.bin", 1, reader);
    let guard = outcome_guard_for(&staged_item, &staging).expect("流式条目应当挂守卫");
    assert!(slot.lock().unwrap().outcome.is_none(), "处理路径还没结论");
    drop(guard);
    assert_eq!(
        slot.lock().unwrap().outcome,
        Some(StreamOutcome::Failed),
        "没落账就丢弃：兜底 Failed"
    );

    // 落过账的守卫是空操作。
    let slot: OutcomeSlot = Arc::default();
    let (reader, _writer) = tokio::io::duplex(16);
    let staged_item = stream_item(&slot, "秒传.bin", 1, reader);
    let guard = outcome_guard_for(&staged_item, &staging).expect("流式条目应当挂守卫");
    staging.record_outcome(&slot, StreamOutcome::Instant);
    drop(guard);
    assert_eq!(
        slot.lock().unwrap().outcome,
        Some(StreamOutcome::Instant),
        "真结论不被兜底覆盖"
    );

    // 落过账、被泵取走之后：守卫丢弃不得再补写，槽保持空（解除武装）。
    let slot: OutcomeSlot = Arc::default();
    let (reader, _writer) = tokio::io::duplex(16);
    let staged_item = stream_item(&slot, "取走.bin", 1, reader);
    let guard = outcome_guard_for(&staged_item, &staging).expect("流式条目应当挂守卫");
    staging.record_outcome(&slot, StreamOutcome::Consumed);
    assert_eq!(
        slot.lock().unwrap().outcome.take(),
        Some(StreamOutcome::Consumed),
        "泵取走结论"
    );
    drop(guard);
    assert!(
        slot.lock().unwrap().outcome.is_none(),
        "守卫丢弃后槽仍是空：条目落过账，兜底解除武装"
    );

    // 落盘条目不挂守卫（它们没有等结论的泵）。
    let disk = Staged::Disk {
        item: item("t", "落盘.txt"),
        size: 1,
    };
    assert!(outcome_guard_for(&disk, &staging).is_none());
}

/// 本轮缺陷的回归：流式条目在「进库之前就失败」的等价路径上被丢弃（worker 出队、
/// 挂守卫、不落账、直接丢——对应 run_streamed 里建父目录失败的早退分支）。
/// 卡在写管道上的泵必须被兜底结论（Failed）唤醒、按剩余超过额度中断，不挂死；
/// 结论被泵取走后槽是空的。修复前没有守卫，这个测试以超时失败收场。
#[tokio::test]
async fn item_dropped_before_library_still_settles_pump() {
    let staging = Arc::new(Staging::default());
    let transfer = Transfer::new(TransferKind::Upload, "任务", "/目标");
    let served = Arc::new(AtomicU64::new(0));
    let chunk: usize = 256 * 1024;
    // 192 MiB 的声明大小：泵写满 1 MiB 管道就卡住，剩余 ~191 MiB 超过 64 MiB
    // 额度——兜底 Failed 的定夺应当是中断，而不是排空。
    let size: usize = 3 * (STAGING_BUDGET as usize);
    let slot: OutcomeSlot = Arc::default();

    let (reader, writer) = tokio::io::duplex(STREAM_PIPE_BUFFER);
    staging
        .push_stream(
            stream_item(&slot, "大文件.bin", size as u64, reader),
            &transfer,
        )
        .expect("后台还在跑，入队应当放行");
    let pump = {
        let transfer = Arc::clone(&transfer);
        let staging = Arc::clone(&staging);
        let served = Arc::clone(&served);
        let slot = Arc::clone(&slot);
        tokio::spawn(async move {
            let mut source = QueueSource::repeat(&served, size / chunk, chunk);
            pump_stream(
                transfer,
                staging,
                writer,
                &mut source,
                "大文件.bin",
                size as u64,
                &slot,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;

    // 模拟 worker 出队并走「进库之前就失败」的路径：挂守卫、不落账、条目连同
    // 读端一起丢（先松读端、后丢守卫，刻意覆盖「泵等结论」的路径）。
    let staged = staging.next(&transfer).await.expect("条目在队列里");
    let guard = outcome_guard_for(&staged, &staging).expect("流式条目应当挂守卫");
    drop(staged);
    drop(guard);

    let error = tokio::time::timeout(PUMP_TIMEOUT, pump)
        .await
        .expect("泵必须被兜底结论唤醒返回，而不是与 worker 互相等死")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        error.message.contains("已中止"),
        "兜底 Failed：剩余超过额度 → 中断：{}",
        error.message
    );
    assert!(
        slot.lock().unwrap().outcome.is_none(),
        "结论被泵取走后槽清空，不留下结论账"
    );
}
