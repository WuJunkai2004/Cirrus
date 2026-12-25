use super::*;

/// 错误响应体的形态锁死为 `{code, message}`（与旧 `json!` 写法逐字节一致）。
#[tokio::test]
async fn error_body_shape_is_locked() {
    let response = ApiError::bad_request("x").into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("读取响应体");
    let value: serde_json::Value = serde_json::from_slice(&bytes).expect("响应体应为 JSON");
    assert_eq!(
        value,
        serde_json::json!({"code": "bad_request", "message": "x"})
    );
}
