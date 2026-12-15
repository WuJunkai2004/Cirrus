//! 快捷方式（`.lnk`）的查找与创建：PWA 安装检测与「开机自启」。
//!
//! 「是否已安装为应用」以开始菜单里能找到 `Cirrus.lnk` 为准；
//! 「开机自启」是在「启动」文件夹里放一个带 `--hidden` 参数的快捷方式。

use std::path::PathBuf;

use walkdir::WalkDir;

/// 快捷方式文件名（开始菜单与启动项同名；大小写不敏感比较）。
const SHORTCUT_NAME: &str = "cirrus.lnk";

/// 递归搜索深度上限：Programs 下的浏览器子目录一般只有一两层。
const MAX_DEPTH: usize = 6;

/// 快捷方式的搜索根目录：当前用户与所有用户的「开始菜单\程序」。
pub(crate) fn search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(appdata) = dirs::data_dir() {
        roots.push(appdata.join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(program_data) = std::env::var_os("ProgramData") {
        roots.push(
            PathBuf::from(program_data).join(r"Microsoft\Windows\Start Menu\Programs"),
        );
    }
    roots
}

/// 在根目录下递归查找 `Cirrus.lnk`（纯函数，根目录作参数便于单测）。
pub(crate) fn find_app_shortcut(roots: &[PathBuf]) -> Option<PathBuf> {
    for root in roots {
        for entry in WalkDir::new(root).max_depth(MAX_DEPTH) {
            let Ok(entry) = entry else { continue };
            if entry.file_type().is_file()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(SHORTCUT_NAME)
            {
                return Some(entry.into_path());
            }
        }
    }
    None
}

/// 更新「开机自启」快捷方式（阻塞式 COM / 磁盘 IO，放入后台线程执行）。
pub(crate) async fn set_autostart(enable: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let result: Result<(), String> =
            tokio::task::spawn_blocking(move || windows::set_autostart_shortcut(enable))
                .await
                .map_err(|e| format!("后台任务失败：{e}"))?;
        result
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enable;
        if enable {
            Err("当前平台不支持开机自启".into())
        } else {
            Ok(())
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::path::{Path, PathBuf};

    use windows::core::{HSTRING, Interface};
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, IPersistFile,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    /// 「开机自启」快捷方式的落点：`<APPDATA>\...\Startup\Cirrus.lnk`。
    fn autostart_shortcut_path() -> Option<PathBuf> {
        dirs::data_dir().map(|d| {
            d.join(r"Microsoft\Windows\Start Menu\Programs\Startup\Cirrus.lnk")
        })
    }

    /// 创建 / 删除「开机自启」快捷方式。
    pub(super) fn set_autostart_shortcut(enable: bool) -> Result<(), String> {
        let target = autostart_shortcut_path().ok_or("无法定位启动文件夹")?;
        if !enable {
            // 文件不存在即视为已关闭（幂等）。
            return match std::fs::remove_file(&target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("删除启动项失败：{e}")),
            };
        }
        let exe = std::env::current_exe().map_err(|e| format!("获取程序路径失败：{e}"))?;
        create_shortcut(&target, &exe)
    }

    /// 用 `IShellLinkW` + `IPersistFile` 创建自启快捷方式
    /// （目标 = 当前 exe，参数 `--hidden`，工作目录 = exe 所在目录）。
    fn create_shortcut(target: &Path, exe: &Path) -> Result<(), String> {
        // COM 初始化与线程绑定：成功（S_OK / S_FALSE）后须配对 CoUninitialize；
        // RPC_E_CHANGED_MODE 表示线程已是其他套间模型，直接复用且不释放。
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return Err(format!("COM 初始化失败：{hr:?}"));
            }
            let result = create_shortcut_inner(target, exe);
            if hr.is_ok() {
                CoUninitialize();
            }
            result
        }
    }

    fn create_shortcut_inner(target: &Path, exe: &Path) -> Result<(), String> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("创建 ShellLink 失败：{e}"))?;
            link.SetPath(&HSTRING::from(exe))
                .map_err(|e| format!("设置快捷方式目标失败：{e}"))?;
            link.SetArguments(&HSTRING::from("--hidden"))
                .map_err(|e| format!("设置快捷方式参数失败：{e}"))?;
            let work_dir = exe.parent().unwrap_or(exe);
            link.SetWorkingDirectory(&HSTRING::from(work_dir))
                .map_err(|e| format!("设置工作目录失败：{e}"))?;
            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("获取 IPersistFile 失败：{e}"))?;
            persist
                .Save(&HSTRING::from(target), true)
                .map_err(|e| format!("保存启动项失败：{e}"))?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// 建一个临时的「开始菜单」目录树，测试结束后尽力清理。
    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cirrus-test-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).expect("创建临时目录失败");
        dir
    }

    #[test]
    fn finds_shortcut_in_subdirectory() {
        let root = temp_root("find");
        let subdir = root.join("Chrome 应用");
        fs::create_dir_all(&subdir).unwrap();
        fs::write(subdir.join("Cirrus.lnk"), "stub").unwrap();
        let found = find_app_shortcut(std::slice::from_ref(&root)).expect("应能找到快捷方式");
        assert!(found.ends_with("Cirrus.lnk"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_shortcut_returns_none() {
        let root = temp_root("missing");
        fs::create_dir_all(root.join("其他")).unwrap();
        fs::write(root.join("其他").join("Other.lnk"), "stub").unwrap();
        assert_eq!(find_app_shortcut(std::slice::from_ref(&root)), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_roots_return_none() {
        assert_eq!(find_app_shortcut(&[]), None);
    }
}
