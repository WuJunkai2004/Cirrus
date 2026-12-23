//! 本机文件 / 文件夹选择器（系统原生对话框）。
//!
//! 前端拿不到所选文件的完整路径（浏览器只给 `File` 对象），而后端直读本机路径上传、
//! 下载落盘、同步任务都需要路径，所以由后端弹出系统对话框。对话框是模态阻塞的，
//! 请求会挂起直到用户选择或取消；全进程同一时刻只允许打开一个，第二个请求直接 409。

use std::sync::Arc;

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// 对话框互斥锁：不排队，第二个请求 `try_lock` 失败立即返回冲突。
static DIALOG_LOCK: AsyncMutex<()> = AsyncMutex::const_new(());

pub fn router() -> Router<Arc<AppState>> {
    Router::new().route("/api/dialog/pick", post(pick))
}

#[derive(Deserialize)]
struct PickDto {
    /// `"files"` 或 `"folder"`。
    kind: String,
    /// 仅 `kind == "files"` 时有意义。
    #[serde(default)]
    multiple: bool,
    /// 对话框初始目录（本机路径）。
    dir: Option<String>,
    /// 对话框标题。
    title: Option<String>,
}

/// `POST /api/dialog/pick`：`{kind: "files"|"folder", multiple?, dir?, title?}`
/// → `{paths: [...]}`；取消返回空数组。
async fn pick(
    State(_state): State<Arc<AppState>>,
    Json(dto): Json<PickDto>,
) -> ApiResult<Json<Value>> {
    match dto.kind.as_str() {
        "files" | "folder" => {}
        _ => return Err(ApiError::bad_request("kind 仅支持 files 或 folder")),
    }
    let _guard = match DIALOG_LOCK.try_lock() {
        Ok(guard) => guard,
        Err(_) => return Err(ApiError::conflict("已有打开的选择对话框")),
    };
    let multiple = dto.multiple;
    // 对话框是阻塞调用，移入独立线程，不占用异步运行时。
    let paths =
        tokio::task::spawn_blocking(move || show_dialog(&dto.kind, multiple, dto.dir, dto.title))
            .await
            .map_err(|e| ApiError::internal(format!("对话框线程异常：{e}")))?
            .unwrap_or_default();
    Ok(Json(json!({ "paths": paths })))
}

/// 阻塞弹出系统对话框并返回所选路径（原样的 Windows 路径）；取消返回 `None`。
fn show_dialog(
    kind: &str,
    multiple: bool,
    dir: Option<String>,
    title: Option<String>,
) -> Option<Vec<String>> {
    let mut dialog = rfd::FileDialog::new();
    if let Some(d) = dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        dialog = dialog.set_directory(d);
    }
    if let Some(t) = title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        dialog = dialog.set_title(t);
    }
    dialog = with_owner(dialog);
    let picked = match kind {
        "folder" => dialog.pick_folder().map(|p| vec![p]),
        _ if multiple => dialog.pick_files(),
        _ => dialog.pick_file().map(|p| vec![p]),
    };
    picked.map(|list| {
        list.into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    })
}

/// 尝试把对话框挂到应用主窗口上，避免后台进程弹出的对话框被其他窗口挡住；
/// 找不到主窗口就不设 owner。
#[cfg(target_os = "windows")]
fn with_owner(dialog: rfd::FileDialog) -> rfd::FileDialog {
    match find_main_window() {
        Some(owner) => dialog.set_parent(&owner),
        None => dialog,
    }
}

#[cfg(not(target_os = "windows"))]
fn with_owner(dialog: rfd::FileDialog) -> rfd::FileDialog {
    dialog
}

/// 把 Win32 窗口句柄包装成 rfd `set_parent` 要求的窗口句柄提供者。
#[cfg(target_os = "windows")]
struct WindowOwner(raw_window_handle::Win32WindowHandle);

#[cfg(target_os = "windows")]
impl WindowOwner {
    /// 句柄为空（窗口恰已销毁的竞态）时返回 `None`。
    fn from_hwnd(hwnd: windows::Win32::Foundation::HWND) -> Option<Self> {
        let hwnd = std::num::NonZeroIsize::new(hwnd.0 as isize)?;
        Some(Self(raw_window_handle::Win32WindowHandle::new(hwnd)))
    }
}

#[cfg(target_os = "windows")]
impl raw_window_handle::HasWindowHandle for WindowOwner {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        // SAFETY：句柄指向的主窗口随应用进程存活，覆盖对话框的整个使用期；
        // owner 结构体也活在 `spawn_blocking` 闭包里，直到对话框返回。
        Ok(unsafe {
            raw_window_handle::WindowHandle::borrow_raw(raw_window_handle::RawWindowHandle::Win32(
                self.0,
            ))
        })
    }
}

#[cfg(target_os = "windows")]
impl raw_window_handle::HasDisplayHandle for WindowOwner {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        // Windows 显示句柄不携带任何数据，可安全构造。
        Ok(raw_window_handle::DisplayHandle::windows())
    }
}

/// 按标题查找应用主窗口（PWA 窗口标题固定是「Cirrus」）。
#[cfg(target_os = "windows")]
fn find_main_window() -> Option<WindowOwner> {
    use windows::core::{PCWSTR, w};
    let hwnd = unsafe {
        windows::Win32::UI::WindowsAndMessaging::FindWindowW(PCWSTR::null(), w!("Cirrus"))
    }
    .ok()?;
    WindowOwner::from_hwnd(hwnd)
}

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(_c: &mut crate::api::contract::Contract) {}
