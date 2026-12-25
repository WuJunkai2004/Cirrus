//! `files` 域的接口形态：目录列表、下载直链与目录写操作。

use serde::{Deserialize, Serialize};

use cloud139::EntryKind;

/// `GET /api/files/list` 的查询参数。
#[derive(Deserialize)]
pub struct ListQuery {
    pub path: Option<String>,
    pub page: Option<i32>,
    pub page_size: Option<i32>,
}

/// 目录条目的种类（`GET /api/files/list` 的 `kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// 普通文件。
    File,
    /// 目录。
    Dir,
}

impl From<&EntryKind> for ItemKind {
    fn from(kind: &EntryKind) -> Self {
        match kind {
            EntryKind::File => Self::File,
            EntryKind::Folder => Self::Dir,
            // EntryKind 标了 non_exhaustive，跨 crate 匹配要留兜底。
            _ => Self::File,
        }
    }
}

/// 目录列表的单个条目（`GET /api/files/list` 的 `items` 元素）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FileItem {
    /// 条目名称，不含父路径。
    pub name: String,
    /// 条目的种类：文件或目录。
    pub kind: ItemKind,
    /// 文件大小（字节）；云端没给时按 0。
    pub size: u64,
    /// 修改时间（东八区墙钟）。
    pub modified: String,
    /// 服务端提供的内容摘要；云端没给时为 null。
    pub content_hash: Option<String>,
    /// 内容摘要使用的算法；云端没给时为 null。
    pub content_hash_algorithm: Option<String>,
    /// 官方 CDN 缩略图直链（预签名有时效，每次列目录刷新）；没有时为 null。
    pub thumb_url: Option<String>,
}

/// `GET /api/files/list` 的响应：一页目录缓存切片。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FileListResult {
    /// 归一化后的目录路径。
    pub path: String,
    /// 目录条目总数（分页只切 `items`）。
    pub total: usize,
    /// 本页条目。
    pub items: Vec<FileItem>,
}

/// `GET /api/files/download` 的响应。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DownloadLink {
    /// 对象存储的预签名直链（约 15 分钟有效，不绑定 IP / UA）。
    pub url: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PathRequest {
    pub path: String,
}

/// `GET /api/files/download` 的查询参数。
#[derive(Deserialize)]
pub struct DownloadQuery {
    pub path: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct RenameRequest {
    pub source: String,
    pub target_name: String,
    /// 新名字已被别的文件占用时放行；涉及目录的冲突照旧报错。缺省 false。
    #[serde(default)]
    pub force: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct MoveRequest {
    pub sources: Vec<String>,
    pub target_dir: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CopyRequest {
    pub sources: Vec<String>,
    pub target_dir: String,
    /// 目标目录里已有同名文件时放行；涉及目录的冲突照旧报错。缺省 false。
    #[serde(default)]
    pub allow_file_conflict: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct DeleteRequest {
    pub path: String,
    /// 目录连同内容一并移入回收站；缺省 false。
    #[serde(default)]
    pub recursive: bool,
}

#[cfg(test)]
#[path = "../../test/schema/files.rs"]
mod tests;
