use super::*;

#[test]
fn limit_defaults_and_bounds() {
    assert_eq!(normalize_limit(None).unwrap(), DEFAULT_LIMIT);
    assert_eq!(normalize_limit(Some(1)).unwrap(), 1);
    assert_eq!(normalize_limit(Some(MAX_LIMIT)).unwrap(), MAX_LIMIT);
    for bad in [0, -1, MAX_LIMIT + 1] {
        let err = normalize_limit(Some(bad)).unwrap_err();
        assert!(err.contains("limit"), "实际消息：{err}");
    }
}

#[test]
fn ids_must_be_non_empty_and_within_cap() {
    assert!(validate_ids(&["a".to_string()]).is_ok());
    // 数量正好达到上限。
    let cap: Vec<String> = (0..MAX_IDS).map(|i| format!("id-{i}")).collect();
    assert!(validate_ids(&cap).is_ok());
    // 超上限。
    let over: Vec<String> = (0..=MAX_IDS).map(|i| format!("id-{i}")).collect();
    let err = validate_ids(&over).unwrap_err();
    assert!(err.contains("100"), "实际消息：{err}");
    // 空列表。
    assert!(validate_ids(&[]).is_err());
    // 含空字符串（含纯空白）。
    assert!(validate_ids(&["a".to_string(), String::new()]).is_err());
    let err = validate_ids(&["  ".to_string()]).unwrap_err();
    assert!(err.contains("空字符串"), "实际消息：{err}");
}
