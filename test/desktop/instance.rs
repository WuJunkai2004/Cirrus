use super::*;

#[test]
fn recognizes_cirrus_info() {
    assert!(info_is_cirrus(
        r#"{"name":"Cirrus","version":"0.1.0","port":13900}"#
    ));
}

#[test]
fn rejects_other_service_and_garbage() {
    assert!(!info_is_cirrus(r#"{"name":"Other"}"#));
    assert!(!info_is_cirrus(r#"{"version":"0.1.0"}"#));
    assert!(!info_is_cirrus("not json"));
    assert!(!info_is_cirrus(""));
}
