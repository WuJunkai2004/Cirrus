//! 统一 API 错误：`{code, message}` JSON + 合理的 HTTP 状态码。

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use cloud139::ClientError;

use crate::schema::base::ErrorBody;

/// API 层错误，可从 [`ClientError`] 转换，最终渲染为 JSON。
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: truncate(message.into()),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", message)
    }

    pub fn partial(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "partial", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", message)
    }

    pub fn not_logged_in() -> Self {
        Self::unauthorized("尚未登录，请先配置 139 凭据")
    }
}

impl From<ClientError> for ApiError {
    fn from(err: ClientError) -> Self {
        let (status, code) = classify(&err);
        Self::new(status, code, err.to_string())
    }
}

impl From<std::io::Error> for ApiError {
    fn from(err: std::io::Error) -> Self {
        Self::internal(format!("本地 IO 错误：{err}"))
    }
}

fn truncate(message: String) -> String {
    const MAX: usize = 600;
    if message.chars().count() <= MAX {
        message
    } else {
        let cut: String = message.chars().take(MAX).collect();
        format!("{cut}…")
    }
}

/// 把 [`ClientError`] 映射为 HTTP 状态码与业务码。
fn classify(err: &ClientError) -> (StatusCode, &'static str) {
    use ClientError as E;
    match err {
        E::NotLoggedIn | E::TokenExpired => (StatusCode::UNAUTHORIZED, "unauthorized"),
        E::ForceRequired | E::DirectoryConflict { .. } => (StatusCode::CONFLICT, "conflict"),
        E::FileNotFound => (StatusCode::NOT_FOUND, "not_found"),
        E::TransferStalled(_) => (StatusCode::GATEWAY_TIMEOUT, "stalled"),
        E::UploadIncomplete(_) => (StatusCode::INTERNAL_SERVER_ERROR, "partial"),
        // 用户请求的下载区间越界（HTTP 416）或区间无效：输入语义错误。
        E::RangeNotSatisfiable { .. } | E::InvalidRange => (StatusCode::BAD_REQUEST, "bad_request"),
        // 云端/网络侧故障
        E::Http(_) | E::Api(_) | E::ApiTransient(_) | E::Retried { .. } => {
            (StatusCode::BAD_GATEWAY, "upstream")
        }
        E::Context { source, .. } => classify(source),
        // 用户可见的输入/语义错误
        E::Other(_)
        | E::InvalidPagination
        | E::InvalidFilePath
        | E::InvalidSourcePath
        | E::CannotOperateOnRoot
        | E::UnsupportedDownloadDirectory
        | E::RecursiveRemoveRequired
        | E::UnsupportedStorage
        | E::InvalidSyncEndpoints { .. }
        | E::VerifyRequiresUpload
        | E::VerifyRequiresSerial
        | E::VerifyDeleteRequiresSourceFile
        | E::DeleteRequiresDirectory
        | E::InvalidSyncJobs { .. }
        | E::NoSourceFiles => (StatusCode::BAD_REQUEST, "bad_request"),
        E::OperationCancelled => (StatusCode::BAD_REQUEST, "cancelled"),
        E::Io(_) => (StatusCode::INTERNAL_SERVER_ERROR, "io_error"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status;
        // 响应体的形态由 `crate::schema::base::ErrorBody` 定（进接口契约）。
        (
            status,
            Json(ErrorBody {
                code: self.code,
                message: self.message,
            }),
        )
            .into_response()
    }
}

/// 业务 handler 的统一返回类型。
pub type ApiResult<T> = Result<T, ApiError>;

#[cfg(test)]
mod tests {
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
}
