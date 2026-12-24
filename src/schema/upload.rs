//! `upload` 域的接口形态（请求 / 响应）。

use serde::{Deserialize, Serialize};

/// 清单里的一个文件：相对路径（即 multipart 的 `filename`）、浏览器给出的大小，
/// 以及可选的内容 SHA-256（64 位十六进制，begin 时统一按小写存）。
///
/// 带哈希的文件走流式直传（`stream_field`）：不落盘、不占暂存额度，云端秒传时
/// 库不读输入；没带哈希的走落盘暂存的旧路径，行为不变。
#[derive(Deserialize, Clone, PartialEq, Eq, schemars::JsonSchema)]
pub struct PlannedFile {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub sha256: Option<String>,
}

/// `POST /api/upload/begin` 的请求体：上传清单。
#[derive(Deserialize, schemars::JsonSchema)]
pub struct BeginUploadRequest {
    /// 云端目标目录（即数据的落点）。
    pub path: String,
    /// 同名冲突时放行（云端给新文件另分配名字）；缺省 false。
    #[serde(default)]
    pub force: bool,
    /// 要上传的文件清单。
    pub files: Vec<PlannedFile>,
}

/// `POST /api/upload/local` 的请求体：后端直读本机路径上传。
#[derive(Deserialize, schemars::JsonSchema)]
pub struct LocalUploadRequest {
    /// 本机的文件或目录路径。
    pub local_path: String,
    /// 云端目标目录。
    pub remote_dir: String,
    /// 同名冲突时放行；缺省 false。
    #[serde(default)]
    pub force: bool,
}

/// `POST /api/upload/begin` 的响应：登记结果。全部条目都已在云端（同名同大小、
/// 被跳过）时 `task_id` / `name` 为 null——没有要传的，不建任务。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct BeginUploadResult {
    /// 新建上传任务的 id；数据请求（`POST /api/upload?task=<id>`）要带上它。
    /// 全部条目都已在云端时为 null。
    pub task_id: Option<String>,
    /// 任务名；`task_id` 为 null 时同为 null。
    pub name: Option<String>,
    /// 被跳过的条目（云端已有同名同大小的文件），相对路径。
    pub skip: Vec<String>,
}
