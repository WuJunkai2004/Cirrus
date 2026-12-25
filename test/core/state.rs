use super::*;

/// 启动时清空上传暂存目录：上次进程被杀留下的半截文件不占磁盘；
/// 目录本身保留，别的缓存目录不动。
#[test]
fn build_clears_leftover_upload_staging() {
    let root = std::env::temp_dir().join(format!("cirrus-state-{}", Uuid::new_v4().simple()));
    let cache = root.join("cache");
    std::fs::create_dir_all(cache.join("uploads/旧任务/槽位")).unwrap();
    std::fs::write(cache.join("uploads/旧任务/槽位/半截.bin"), [0u8; 16]).unwrap();
    std::fs::write(cache.join("uploads/散落的文件"), [0u8; 4]).unwrap();
    std::fs::create_dir_all(cache.join("thumbs")).unwrap();
    std::fs::write(cache.join("thumbs/保留.png"), [0u8; 3]).unwrap();
    std::fs::create_dir_all(root.join("config")).unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let state = AppState::build(
        0,
        config::AppSettings::default(),
        root.join("config"),
        cache.clone(),
        tx,
    );
    assert!(state.uploads_dir.is_dir(), "暂存目录本身保留");
    assert!(
        std::fs::read_dir(&state.uploads_dir)
            .unwrap()
            .next()
            .is_none(),
        "暂存目录里的残留全部清掉"
    );
    assert!(cache.join("thumbs/保留.png").is_file(), "别的缓存目录不动");
    let _ = std::fs::remove_dir_all(&root);
}
