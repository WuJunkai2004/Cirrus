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
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// 条目的键名与可空性锁死（旧 `json!` 形态，各字段样本值互不相同）。
    #[test]
    fn file_item_shape_is_locked() {
        let item = FileItem {
            name: "照片.jpg".to_string(),
            kind: ItemKind::File,
            size: 2048,
            modified: "2026-01-02 03:04:05".to_string(),
            content_hash: Some("md5-abc123".to_string()),
            content_hash_algorithm: Some("MD5".to_string()),
            thumb_url: Some("https://thumb.example/large".to_string()),
        };
        assert_eq!(
            serde_json::to_value(&item).unwrap(),
            json!({
                "name": "照片.jpg",
                "kind": "file",
                "size": 2048,
                "modified": "2026-01-02 03:04:05",
                "content_hash": "md5-abc123",
                "content_hash_algorithm": "MD5",
                "thumb_url": "https://thumb.example/large",
            })
        );
        // 云端没给摘要 / 缩略图时发 null，但键恒在。
        let bare = FileItem {
            name: "备份".to_string(),
            kind: ItemKind::Dir,
            size: 7,
            modified: "2026-03-04 05:06:07".to_string(),
            content_hash: None,
            content_hash_algorithm: None,
            thumb_url: None,
        };
        let value = serde_json::to_value(&bare).unwrap();
        assert_eq!(value.get("content_hash"), Some(&Value::Null));
        assert_eq!(value.get("content_hash_algorithm"), Some(&Value::Null));
        assert_eq!(value.get("thumb_url"), Some(&Value::Null));
        assert_eq!(value.get("kind"), Some(&json!("dir")));
    }

    /// `GET /api/files/list` 的响应形态锁死。
    #[test]
    fn file_list_result_shape_is_locked() {
        let page = FileListResult {
            path: "/手机图片".to_string(),
            total: 2,
            items: vec![
                FileItem {
                    name: "IMG_1.jpg".to_string(),
                    kind: ItemKind::File,
                    size: 123,
                    modified: "2024-05-01 10:00:00".to_string(),
                    content_hash: None,
                    content_hash_algorithm: None,
                    thumb_url: None,
                },
                FileItem {
                    name: "随手拍".to_string(),
                    kind: ItemKind::Dir,
                    size: 0,
                    modified: "2024-05-02 10:00:00".to_string(),
                    content_hash: None,
                    content_hash_algorithm: None,
                    thumb_url: None,
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&page).unwrap(),
            json!({
                "path": "/手机图片",
                "total": 2,
                "items": [
                    {
                        "name": "IMG_1.jpg",
                        "kind": "file",
                        "size": 123,
                        "modified": "2024-05-01 10:00:00",
                        "content_hash": null,
                        "content_hash_algorithm": null,
                        "thumb_url": null,
                    },
                    {
                        "name": "随手拍",
                        "kind": "dir",
                        "size": 0,
                        "modified": "2024-05-02 10:00:00",
                        "content_hash": null,
                        "content_hash_algorithm": null,
                        "thumb_url": null,
                    },
                ],
            })
        );
    }

    /// `GET /api/files/download` 的响应形态锁死。
    #[test]
    fn download_link_shape_is_locked() {
        let link = DownloadLink {
            url: "https://dl.example/file?sig=x".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&link).unwrap(),
            json!({"url": "https://dl.example/file?sig=x"})
        );
    }

    /// cloud139 条目 → 接口种类：文件与目录的映射。
    #[test]
    fn item_kind_maps_cloud_entries() {
        assert_eq!(ItemKind::from(&EntryKind::File), ItemKind::File);
        assert_eq!(ItemKind::from(&EntryKind::Folder), ItemKind::Dir);
        assert_eq!(serde_json::to_value(ItemKind::File).unwrap(), json!("file"));
        assert_eq!(serde_json::to_value(ItemKind::Dir).unwrap(), json!("dir"));
    }

    /// 五个目录操作的请求体形态锁死（后端能接受这些形态）。
    #[test]
    fn write_dtos_accept_expected_shape() {
        let mkdir: PathRequest =
            serde_json::from_value(json!({"path": "/新建文件夹"})).expect("mkdir 请求体应可解析");
        assert_eq!(mkdir.path, "/新建文件夹");

        let rename: RenameRequest = serde_json::from_value(
            json!({"source": "/a/旧名.txt", "target_name": "新名.txt", "force": true}),
        )
        .expect("rename 请求体应可解析");
        assert_eq!(rename.source, "/a/旧名.txt");
        assert_eq!(rename.target_name, "新名.txt");
        assert!(rename.force);
        // force 可省略（按 false）。
        let no_force: RenameRequest =
            serde_json::from_value(json!({"source": "/a", "target_name": "b"}))
                .expect("不带 force 的 rename 请求体应可解析");
        assert!(!no_force.force);

        let mv: MoveRequest = serde_json::from_value(
            json!({"sources": ["/a/1.txt", "/a/2.txt"], "target_dir": "/b"}),
        )
        .expect("move 请求体应可解析");
        assert_eq!(mv.sources, ["/a/1.txt", "/a/2.txt"]);
        assert_eq!(mv.target_dir, "/b");

        let copy: CopyRequest = serde_json::from_value(
            json!({"sources": ["/a/1.txt"], "target_dir": "/b", "allow_file_conflict": true}),
        )
        .expect("copy 请求体应可解析");
        assert_eq!(copy.sources, ["/a/1.txt"]);
        assert_eq!(copy.target_dir, "/b");
        assert!(copy.allow_file_conflict);

        let delete: DeleteRequest =
            serde_json::from_value(json!({"path": "/a/1.txt", "recursive": true}))
                .expect("delete 请求体应可解析");
        assert_eq!(delete.path, "/a/1.txt");
        assert!(delete.recursive);
    }
}
