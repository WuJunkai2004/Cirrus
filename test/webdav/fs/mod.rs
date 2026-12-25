use super::*;

#[test]
fn maps_api_errors_to_fs_errors_by_status() {
    assert_eq!(fs_err_of_api(ApiError::not_found("x")), FsError::NotFound);
    assert_eq!(fs_err_of_api(ApiError::conflict("x")), FsError::Exists);
    assert_eq!(fs_err_of_api(ApiError::forbidden("x")), FsError::Forbidden);
    assert_eq!(
        fs_err_of_api(ApiError::unauthorized("x")),
        FsError::Forbidden
    );
    assert_eq!(
        fs_err_of_api(ApiError::internal("x")),
        FsError::GeneralFailure
    );
    assert_eq!(
        fs_err_of_api(ApiError::bad_request("x")),
        FsError::GeneralFailure
    );
}

#[test]
fn fs_is_cloneable_and_send_sync() {
    // dav-server 的 blanket impl（DavFileSystem + Clone + Send + Sync
    // → GuardedFileSystem<()>）依赖这三个自动 trait，编译期守住。
    fn assert_ok<T: Clone + Send + Sync>() {}
    assert_ok::<CloudFs>();
}

// ---------- join_root：子用户根目录前缀的拼接 ----------

#[test]
fn join_root_maps_whole_cloud() {
    // 根目录是 `/`：相对路径原样返回，不能拼出 `//a`。
    assert_eq!(join_root("/", "/"), "/");
    assert_eq!(join_root("/", "/a/b"), "/a/b");
    assert_eq!(join_root("/", "a/b"), "/a/b");
    // 输入带首尾斜杠也归一化。
    assert_eq!(join_root("///", "/a/"), "/a");
    assert_eq!(join_root("/", ""), "/");
}

#[test]
fn join_root_prefixes_sub_user_root() {
    assert_eq!(join_root("/相册", "/"), "/相册");
    assert_eq!(join_root("/相册", "/旅行/2026"), "/相册/旅行/2026");
    // root 带尾部斜杠、relative 带首尾斜杠都不产生 `//`。
    assert_eq!(join_root("/相册/", "/旅行/"), "/相册/旅行");
    assert_eq!(join_root("/相册", ""), "/相册");
}

#[test]
fn join_root_never_climbs_above_root() {
    // 锁住拼接的不变量：对 realistic 的相对路径（`remote_path_of` 的输出形态），
    // 结果要么是根目录本身、要么在根目录之下。含 `..` 的输入到不了这里
    // （dav-server 已归一化，见下一条测试）。
    for root in ["/", "/相册", "/相册/旅行"] {
        let prefix = format!("{}/", root.trim_end_matches('/'));
        for relative in ["/", "/a", "/a/b", "/中文/文件.txt"] {
            let joined = join_root(root, relative);
            assert!(
                joined == root || joined.starts_with(&prefix),
                "root={root:?} relative={relative:?} 越出了根目录：{joined:?}"
            );
        }
    }
}

#[test]
fn join_root_via_davpath_stays_inside_root() {
    // 走真实解析链：dav-server 归一化点段之后经 remote_path_of，再拼根目录。
    // 爬回根目录的 `..`（`/../..`、`/a/../..`）在 `DavPath::new` 就被拒绝
    // （ForbiddenPath → 400），到不了文件系统。注意 dav-server 的原始输入
    // 只接受可打印 ASCII，真实请求里的中文是百分号编码。
    assert!(DavPath::new("/../..").is_err());
    assert!(DavPath::new("/a/../..").is_err());
    // 解码后再判定：`/%2e%2e` 与 `..` 同罪，爬回根直接拒绝。
    assert!(DavPath::new("/%2e%2e").is_err());
    for raw in [
        "/",
        "/a/..",
        "/%E6%97%85%E8%A1%8C/../%E6%97%85%E8%A1%8C/a.txt",
    ] {
        let dav = DavPath::new(raw).expect("DavPath");
        let joined = join_root("/相册", &remote_path_of(&dav));
        assert!(
            joined == "/相册" || joined.starts_with("/相册/"),
            "raw={raw:?} 越出了根目录：{joined:?}"
        );
    }
    // 点段被合并，结果可达子目录（`/a/..` 归一化成根）。
    let dav = DavPath::new("/a/..").expect("DavPath");
    assert_eq!(remote_path_of(&dav), "/");
    assert_eq!(join_root("/相册", &remote_path_of(&dav)), "/相册");
    let dav = DavPath::new("/%E6%97%85%E8%A1%8C/a.txt").expect("DavPath");
    assert_eq!(remote_path_of(&dav), "/旅行/a.txt");
    assert_eq!(
        join_root("/相册", &remote_path_of(&dav)),
        "/相册/旅行/a.txt"
    );
}

#[test]
fn copy_needs_staging_only_when_names_differ() {
    assert!(!needs_staged_copy("hello.txt", "hello.txt"));
    assert!(needs_staged_copy("hello.txt", "copy.txt"));
    // 大小写不同也算不同名（云端名区分大小写）。
    assert!(needs_staged_copy("a", "A"));
}

#[test]
fn rename_plan_goes_direct_when_name_is_free() {
    let plan = plan_cross_dir_rename(&["x.txt", "z"], "y.txt");
    assert_eq!(plan.first_name, "y.txt");
    assert!(!plan.needs_final_rename);
}

#[test]
fn rename_plan_uses_temp_name_when_taken() {
    let existing = ["y.txt", "z"];
    let plan = plan_cross_dir_rename(&existing, "y.txt");
    assert_ne!(plan.first_name, "y.txt");
    assert!(plan.first_name.starts_with("y.txt.webdav-"));
    assert!(!existing.contains(&plan.first_name.as_str()));
    assert!(plan.needs_final_rename);
}

#[test]
fn temp_names_are_unique_and_prefixed() {
    let first = unique_name(&["a.txt.webdav-00000000"], "a.txt");
    let second = unique_name(&[first.as_str()], "a.txt");
    assert!(first.starts_with("a.txt.webdav-"));
    assert!(second.starts_with("a.txt.webdav-"));
    assert_ne!(first, second);
}

#[test]
fn rename_plan_paths_cover_rollback() {
    // 回滚只在「第一步改过名」时发生：直接方案 first_name == final_name，
    // 临时名方案 first_name != final_name —— move 失败时按此判断是否回滚。
    let direct = plan_cross_dir_rename(&[], "b.txt");
    assert_eq!(direct.first_name, "b.txt");
    let staged = plan_cross_dir_rename(&["b.txt"], "b.txt");
    assert_ne!(staged.first_name, "b.txt");
}
