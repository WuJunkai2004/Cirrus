//! `gallery` 域的接口形态（请求 / 响应）。

use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct GalleryQuery {
    /// 起点目录，缺省为根目录。
    #[serde(default)]
    pub path: Option<String>,
}

/// 媒体类型（`GET /api/gallery` 的 `media`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Media {
    /// 图片。
    Image,
    /// 视频。
    Video,
}

/// 汇总结果里的单个媒体条目（`GET /api/gallery` 的 `items` 元素）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct GalleryItem {
    /// 条目的完整路径。
    pub path: String,
    /// 所在目录。
    pub parent: String,
    /// 文件名，不含父路径。
    pub name: String,
    /// 文件大小（字节）。
    pub size: u64,
    /// 修改时间（东八区墙钟）。
    pub modified: String,
    /// 媒体类型：图片或视频。
    pub media: Media,
}

/// `GET /api/gallery` 的响应：按修改时间倒序的媒体时间线。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct GalleryResult {
    /// 媒体条目（已按修改时间倒序）。
    pub items: Vec<GalleryItem>,
    /// 成功取得列表的目录数（拉取失败的不计）。
    pub dirs: usize,
    /// 目录数超过上限，遍历提前停止，结果不完整。
    pub truncated: bool,
}
