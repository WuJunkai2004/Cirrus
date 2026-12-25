use super::*;

/// 模板匹配：字面段精确、`{id}` 吃掉一个非空段、段数必须一致。
#[test]
fn path_template_matching() {
    assert!(path_matches("/api/files/list", "/api/files/list"));
    assert!(!path_matches("/api/files/list", "/api/files/download"));
    assert!(path_matches("/api/downloads/{id}", "/api/downloads/abc"));
    assert!(!path_matches("/api/downloads/{id}", "/api/downloads"));
    assert!(!path_matches("/api/downloads/{id}", "/api/downloads/a/b"));
    assert!(path_matches(
        "/api/sync/tasks/{id}/run",
        "/api/sync/tasks/abc/run"
    ));
    assert!(!path_matches(
        "/api/sync/tasks/{id}/run",
        "/api/sync/tasks/abc/execute"
    ));
}

/// 方法匹配：GET 认 HEAD。
#[test]
fn method_matching() {
    assert!(method_matches("GET", &Method::GET));
    assert!(method_matches("GET", &Method::HEAD));
    assert!(!method_matches("POST", &Method::GET));
    assert!(method_matches("PUT", &Method::PUT));
    assert!(method_matches("DELETE", &Method::DELETE));
}
