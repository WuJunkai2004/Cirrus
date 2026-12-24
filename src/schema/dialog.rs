//! `dialog` 域的接口形态：本机文件 / 文件夹选择器。

use serde::{Deserialize, Serialize};

/// `POST /api/dialog/pick` 的请求体。
#[derive(Deserialize, schemars::JsonSchema)]
pub struct PickRequest {
    /// `"files"`（选文件）或 `"folder"`（选文件夹）。
    pub kind: String,
    /// 仅 `kind == "files"` 时有意义：允许一次选多个文件；缺省 false。
    #[serde(default)]
    pub multiple: bool,
    /// 对话框初始目录（本机路径）。
    pub dir: Option<String>,
    /// 对话框标题。
    pub title: Option<String>,
}

/// `POST /api/dialog/pick` 的响应：所选的本机路径。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct PickResult {
    /// 选中的路径（原样的本机路径）；用户取消时为空数组。
    pub paths: Vec<String>,
}
