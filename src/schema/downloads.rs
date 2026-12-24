//! `downloads` 域的接口形态（请求 / 响应）。

use serde::Deserialize;

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CreateDownloadRequest {
    /// 要下发的云端路径（文件或目录）。
    pub remote_path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct LocalDownloadRequest {
    /// 云端路径（文件或目录）。
    pub paths: Vec<String>,
    /// 已存在的本机目标目录。
    pub local_dir: String,
    /// 覆盖同名目标；缺省跳过。
    #[serde(default)]
    pub overwrite: bool,
}
