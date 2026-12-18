//! 通用工具：Range 文件响应、zip 打包、缩略图、路径与文件名处理。

use std::io;
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::error::{ApiError, ApiResult};

/// 云端路径的最后一段名称（`/a/b/c` → `c`，`/` → 空）。
pub fn basename_of(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string()
}

/// 云端路径的父目录；根目录返回 `None`。
pub fn parent_of(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    let idx = trimmed.rfind('/')?;
    Some(if idx == 0 {
        "/".to_string()
    } else {
        trimmed[..idx].to_string()
    })
}

/// 拼接云端目录与相对子路径。
pub fn join_remote(dir: &str, sub: &str) -> String {
    let d = dir.trim_end_matches('/');
    let s = sub.trim().trim_matches('/');
    if d.is_empty() {
        format!("/{s}")
    } else {
        format!("{d}/{s}")
    }
}

/// 清理文件名中的路径分隔与 Windows 非法字符（用于临时文件名）。
pub fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect()
}

/// 取小写扩展名（含点）；无扩展名返回空串。
pub fn ext_of(path: &str) -> String {
    let name = basename_of(path);
    match name.rfind('.') {
        Some(i) if i > 0 => name[i..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// 是否图片扩展名（缩略图兜底用）。
pub fn is_image_ext(path: &str) -> bool {
    matches!(
        ext_of(path).as_str(),
        ".png"
            | ".jpg"
            | ".jpeg"
            | ".gif"
            | ".webp"
            | ".bmp"
            | ".avif"
            | ".heic"
            | ".heif"
            | ".tif"
            | ".tiff"
            | ".ico"
    )
}

/// 由扩展名推断 MIME 类型。
pub fn mime_of(path: &str) -> String {
    mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string()
}

/// RFC 5987 编码的 Content-Disposition。
pub fn content_disposition(kind: &str, name: &str) -> String {
    format!(
        "{kind}; filename*=UTF-8''{}",
        utf8_percent_encode(name, NON_ALPHANUMERIC)
    )
}

pub fn attachment_disposition(name: &str) -> String {
    content_disposition("attachment", name)
}

pub fn inline_disposition(name: &str) -> String {
    content_disposition("inline", name)
}

/// 解析 `Range` 头为 (start, end) 语义的原始值。
fn parse_range_of(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start = s.trim().parse::<u64>().ok();
    let end = e.trim().parse::<u64>().ok();
    Some((start, end))
}

/// 把解析后的区间落到文件大小内；非法区间返回 `None`（回退 200 全量）。
fn resolve_range(spec: (Option<u64>, Option<u64>), size: u64) -> Option<(u64, u64)> {
    if size == 0 {
        return None;
    }
    let (start, end) = match spec {
        (Some(s), e) => (s, e.unwrap_or(size - 1).min(size - 1)),
        (None, Some(n)) => (size.saturating_sub(n), size - 1),
        (None, None) => return None,
    };
    if start >= size || start > end {
        return None;
    }
    Some((start, end))
}

/// 流式返回本地文件（支持单区间 Range，用于视频 seek / 断点续传）。
pub async fn file_response(
    path: &Path,
    disposition: String,
    mime: String,
    cache_control: &str,
    range: Option<&str>,
) -> ApiResult<Response> {
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|e| ApiError::internal(format!("读取产物失败：{e}")))?;
    let size = meta.len();
    let (status, start, length) = match range
        .and_then(parse_range_of)
        .and_then(|r| resolve_range(r, size))
    {
        Some((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e - s + 1),
        None => (StatusCode::OK, 0, size),
    };
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| ApiError::internal(format!("打开产物失败：{e}")))?;
    if start > 0 {
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(|e| ApiError::internal(format!("定位产物失败：{e}")))?;
    }
    let stream = ReaderStream::with_capacity(file.take(length), 64 * 1024);
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::CONTENT_LENGTH, HeaderValue::from(length));
    if status == StatusCode::PARTIAL_CONTENT {
        let end = start + length - 1;
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    builder
        .body(Body::from_stream(stream))
        .map_err(|e| ApiError::internal(format!("构建响应失败：{e}")))
}

/// 将目录打包为 zip（deflate）；跳过输出文件自身。
pub fn zip_directory(root: &Path, dest: &Path) -> io::Result<()> {
    let file = std::fs::File::create(dest)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for entry in walkdir::WalkDir::new(root).sort_by_file_name() {
        let entry = entry?;
        let path = entry.path();
        if path == dest {
            continue;
        }
        let rel = match path.strip_prefix(root) {
            Ok(r) => r,
            Err(_) => continue,
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let name = rel.to_string_lossy().replace('\\', "/");
        if entry.file_type().is_dir() {
            zip.add_directory(name, options)?;
        } else {
            zip.start_file(name, options)?;
            let mut inner = std::fs::File::open(path)?;
            std::io::copy(&mut inner, &mut zip)?;
        }
    }
    zip.finish()?;
    Ok(())
}

/// 生成 ≤512px 的 JPEG 缩略图；失败时返回 Err，由调用方回退原图。
pub fn make_thumbnail(src: &Path, dst: &Path) -> io::Result<()> {
    let img = image::open(src).map_err(|e| io::Error::other(e.to_string()))?;
    let thumb = img.thumbnail(512, 512);
    let file = std::fs::File::create(dst)?;
    thumb
        .write_to(&mut std::io::BufWriter::new(file), image::ImageFormat::Jpeg)
        .map_err(|e| io::Error::other(e.to_string()))
}

/// 解析路径参数中的 UUID。
pub fn parse_uuid(value: &str) -> ApiResult<uuid::Uuid> {
    uuid::Uuid::parse_str(value).map_err(|_| ApiError::not_found("无效的任务 ID"))
}

/// 确保云端目录存在（根目录跳过；mkdir_all 幂等）。
///
/// 参数取 owned 值，便于在 `tokio::spawn` 的任务体中跨 await 调用。
pub async fn ensure_remote_dir(
    client: Arc<cloud139::Cloud139>,
    dir: String,
) -> Result<(), cloud139::ClientError> {
    let d = dir.trim().to_string();
    if d.is_empty() || d == "/" {
        return Ok(());
    }
    client.personal().mkdir_all(&d).await
}

/// 把库解析出的云端时间格式化为对外契约的 `YYYY-MM-DD HH:MM:SS` 字符串，
/// 一律按东八区墙钟（139 返回的即北京墙钟；带时区数据也换算到 +08:00）。
/// `None`（云端未返回）输出空串，与 4.x 的行为一致。
pub fn format_cloud_time(modified: Option<chrono::DateTime<chrono::Utc>>) -> String {
    let Some(modified) = modified else {
        return String::new();
    };
    let Some(cst) = chrono::FixedOffset::east_opt(8 * 3600) else {
        return String::new();
    };
    modified
        .with_timezone(&cst)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// 仅测试用：把 `YYYY-MM-DD HH:MM:SS` 的东八区墙钟解析为 UTC 时刻
/// （`FileItem::for_test` 的 `modified` 入参是 `DateTime<Utc>`）。
#[cfg(test)]
pub(crate) fn parse_cloud_time_for_test(wall_clock: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let naive = chrono::NaiveDateTime::parse_from_str(wall_clock, "%Y-%m-%d %H:%M:%S").ok()?;
    let cst = chrono::FixedOffset::east_opt(8 * 3600)?;
    use chrono::TimeZone as _;
    cst.from_local_datetime(&naive)
        .single()
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

/// 供展示用的绝对路径字符串。
pub fn display_path(path: &Path) -> String {
    path.display().to_string()
}
