use super::*;

#[test]
fn shows_upload_progress_percent() {
    let mut p = TrayProgress::default();
    p.apply(r#"{"id":"a","kind":"upload","status":"running","processed":45,"total":100}"#);
    assert_eq!(p.tooltip(), "Cirrus · 上传中 45%");
}

#[test]
fn shows_label_without_total() {
    let mut p = TrayProgress::default();
    p.apply(r#"{"id":"a","kind":"sync","status":"pending","processed":0,"total":0}"#);
    assert_eq!(p.tooltip(), "Cirrus · 同步中");
}

#[test]
fn returns_to_idle_after_terminal_status() {
    let mut p = TrayProgress::default();
    p.apply(r#"{"id":"a","kind":"download","status":"running","processed":10,"total":0}"#);
    assert_eq!(p.tooltip(), "Cirrus · 下载中");
    p.apply(r#"{"id":"a","kind":"download","status":"cancelled","processed":10,"total":0}"#);
    assert_eq!(p.tooltip(), "Cirrus");
}

#[test]
fn aggregates_mixed_kinds() {
    let mut p = TrayProgress::default();
    p.apply(r#"{"id":"a","kind":"upload","status":"running","processed":10,"total":100}"#);
    p.apply(r#"{"id":"b","kind":"download","status":"running","processed":25,"total":50}"#);
    // (10 + 25) / (100 + 50) = 23.3% → 23%
    assert_eq!(p.tooltip(), "Cirrus · 传输中 23%");
}

#[test]
fn aggregates_same_kind_and_clamps_percent() {
    let mut p = TrayProgress::default();
    p.apply(r#"{"id":"a","kind":"upload","status":"running","processed":90,"total":100}"#);
    p.apply(r#"{"id":"b","kind":"upload","status":"running","processed":30,"total":20}"#);
    // 同类任务共用标签；processed 超过 total 时按 100% 封顶。
    assert_eq!(p.tooltip(), "Cirrus · 上传中 100%");
}

#[test]
fn ignores_malformed_snapshots() {
    let mut p = TrayProgress::default();
    p.apply("not json");
    p.apply(r#"{"kind":"upload","status":"running"}"#);
    assert_eq!(p.tooltip(), "Cirrus");
}
