//! 开机自启：Windows 沿用开始菜单启动项（`shortcut`），Linux/macOS 用 `auto-launch`
//! 写 XDG autostart / LaunchAgent。

#[cfg(target_os = "windows")]
pub async fn set(enable: bool) -> Result<(), String> {
    super::shortcut::set_autostart(enable).await
}

#[cfg(not(target_os = "windows"))]
pub async fn set(enable: bool) -> Result<(), String> {
    tokio::task::spawn_blocking(move || set_blocking(enable))
        .await
        .map_err(|e| format!("开机自启任务失败：{e}"))?
}

#[cfg(not(target_os = "windows"))]
fn set_blocking(enable: bool) -> Result<(), String> {
    use auto_launch::AutoLaunchBuilder;

    let exe = std::env::current_exe().map_err(|e| format!("获取程序路径失败：{e}"))?;
    let exe = exe.to_string_lossy().into_owned();
    let auto = AutoLaunchBuilder::new()
        .set_app_name("Cirrus")
        .set_app_path(&exe)
        .set_args(&["--hidden"])
        .build()
        .map_err(|e| format!("初始化开机自启失败：{e}"))?;
    if enable {
        auto.enable().map_err(|e| format!("开启开机自启失败：{e}"))
    } else {
        auto.disable().map_err(|e| format!("关闭开机自启失败：{e}"))
    }
}
