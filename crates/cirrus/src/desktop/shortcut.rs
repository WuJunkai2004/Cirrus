//! 快捷方式（`.lnk`）的查找与创建：PWA 安装检测与「开机自启」。
//!
//! 「是否已安装为应用」以开始菜单里名为 `Cirrus.lnk`、且目标是浏览器
//! 应用模式启动器的快捷方式为准。判定从严：「开机自启」的快捷方式
//! （`Startup` 目录下、目标 = 本程序 exe）与 PWA 快捷方式同名、且落点
//! 就在搜索根内，绝不能算数——单实例逻辑依赖这一判定，认错了会把自启
//! 项当 PWA 反复启动，陷入「互相拉起」的循环（曾真机复现）。
//! 「开机自启」则是在「启动」文件夹里放一个带 `--hidden` 参数的快捷方式。

use std::path::{Path, PathBuf};

use walkdir::WalkDir;

/// 快捷方式文件名（开始菜单与启动项同名；大小写不敏感比较）。
const SHORTCUT_NAME: &str = "cirrus.lnk";

/// 「启动」文件夹名：自启快捷方式的落点，路径里出现即不算 PWA。
const STARTUP_DIR: &str = "startup";

/// 递归搜索深度上限：Programs 下的浏览器子目录一般只有一两层。
const MAX_DEPTH: usize = 6;

/// 快捷方式的搜索根目录：当前用户与所有用户的「开始菜单\程序」。
pub(crate) fn search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(appdata) = dirs::data_dir() {
        roots.push(appdata.join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(program_data) = std::env::var_os("ProgramData") {
        roots.push(PathBuf::from(program_data).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    roots
}

/// 在根目录下递归查找 PWA 的 `Cirrus.lnk`
/// （阻塞式磁盘 IO + COM 读取，调用方须放入后台线程）。
pub(crate) fn find_app_shortcut(roots: &[PathBuf]) -> Option<PathBuf> {
    find_app_shortcut_with(roots, is_pwa_shortcut)
}

/// 按「路径候选 → 目标校验」查找；校验器作参数便于单测替换。
fn find_app_shortcut_with<F>(roots: &[PathBuf], mut valid: F) -> Option<PathBuf>
where
    F: FnMut(&Path) -> bool,
{
    for root in roots {
        for entry in WalkDir::new(root).max_depth(MAX_DEPTH) {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.into_path();
            if is_app_shortcut_path(&path) && valid(&path) {
                return Some(path);
            }
        }
    }
    None
}

/// 路径层面的候选判定：名为 `Cirrus.lnk`，且不在任何 `Startup` 目录下。
///
/// 「开机自启」快捷方式与此同名、落点 `<Programs>\Startup\Cirrus.lnk`
/// 在搜索根内，必须先在路径层面排除。
fn is_app_shortcut_path(path: &Path) -> bool {
    let named = path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(SHORTCUT_NAME));
    let in_startup = path.components().any(|c| {
        matches!(c, std::path::Component::Normal(s) if s.to_string_lossy().eq_ignore_ascii_case(STARTUP_DIR))
    });
    named && !in_startup
}

/// 目标层面的判定（Windows）：解析 `.lnk`，目标须是仍然存在的浏览器
/// 应用模式启动器。解析失败一律不算——误判成「没装」的代价只是改用
/// 浏览器打开，方向是安全的。
#[cfg(target_os = "windows")]
fn is_pwa_shortcut(path: &Path) -> bool {
    let Some((target, args)) = windows::read_shortcut(path) else {
        return false;
    };
    // 防循环的最后一道闸：指向本程序 exe 的快捷方式（如「开机自启」项）
    // 绝不能当 PWA 启动——那会再拉起一个本进程，与单实例逻辑互相触发。
    !windows::is_own_exe(&target) && target.exists() && is_pwa_target(&target, &args)
}

/// 非 Windows 没有 `.lnk` 与 COM，目标层面不设卡（沿用按名匹配行为）。
#[cfg(not(target_os = "windows"))]
fn is_pwa_shortcut(_path: &Path) -> bool {
    true
}

/// 判断「目标程序 + 参数」是否是浏览器的应用模式启动器（纯函数，便于单测）。
///
/// 认三类：
/// - `chrome_proxy.exe` / `msedge_proxy.exe`：浏览器专设的应用模式启动器，
///   无需看参数；
/// - 浏览器 exe 带 `--app-id=` / `--app=` 参数（Chromium 系的应用模式；
///   不核对程序名，因为带这类参数的非浏览器程序实际上不存在）；
/// - `explorer.exe shell:AppsFolder\...`：商店应用的启动入口。
fn is_pwa_target(target: &Path, args: &str) -> bool {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name == "chrome_proxy.exe" || name == "msedge_proxy.exe" {
        return true;
    }
    if name == "explorer.exe" {
        return args.to_ascii_lowercase().starts_with("shell:appsfolder\\");
    }
    let args = args.to_ascii_lowercase();
    args.contains("--app-id=") || args.contains("--app=")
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

    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
    use windows::core::{HSTRING, Interface};

    /// 「开机自启」快捷方式的落点：`<APPDATA>\...\Startup\Cirrus.lnk`。
    fn autostart_shortcut_path() -> Option<PathBuf> {
        dirs::data_dir()
            .map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\Startup\Cirrus.lnk"))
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
        create_shortcut(&target, &exe, "--hidden")
    }

    /// 用 `IShellLinkW` + `IPersistFile` 创建快捷方式
    /// （目标 = `exe`，参数 `args`，工作目录 = exe 所在目录）。
    pub(super) fn create_shortcut(target: &Path, exe: &Path, args: &str) -> Result<(), String> {
        with_com(|| create_shortcut_inner(target, exe, args))
    }

    fn create_shortcut_inner(target: &Path, exe: &Path, args: &str) -> Result<(), String> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("创建 ShellLink 失败：{e}"))?;
            link.SetPath(&HSTRING::from(exe))
                .map_err(|e| format!("设置快捷方式目标失败：{e}"))?;
            link.SetArguments(&HSTRING::from(args))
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

    /// 读取快捷方式的目标与参数（阻塞式 COM，放入后台线程调用）。
    pub(super) fn read_shortcut(path: &Path) -> Option<(PathBuf, String)> {
        with_com(|| read_shortcut_inner(path)).ok()
    }

    fn read_shortcut_inner(path: &Path) -> Result<(PathBuf, String), String> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("创建 ShellLink 失败：{e}"))?;
            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("获取 IPersistFile 失败：{e}"))?;
            persist
                .Load(&HSTRING::from(path), STGM_READ)
                .map_err(|e| format!("读取快捷方式失败：{e}"))?;
            // 原始目标路径与参数各留 1024 个 UTF-16 单元，覆盖常规安装路径。
            let mut path_buf = [0u16; 1024];
            link.GetPath(&mut path_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
                .map_err(|e| format!("读取快捷方式目标失败：{e}"))?;
            let target = wide_to_string(&path_buf);
            if target.is_empty() {
                return Err("快捷方式没有目标".into());
            }
            let mut args_buf = [0u16; 1024];
            link.GetArguments(&mut args_buf)
                .map_err(|e| format!("读取快捷方式参数失败：{e}"))?;
            Ok((PathBuf::from(target), wide_to_string(&args_buf)))
        }
    }

    /// 目标是否就是本程序的 exe（各自规范化后比较，大小写差异已消除）。
    pub(super) fn is_own_exe(target: &Path) -> bool {
        let Ok(exe) = std::env::current_exe().and_then(|e| e.canonicalize()) else {
            return false;
        };
        target.canonicalize().is_ok_and(|t| t == exe)
    }

    /// 以 NUL 截断的 UTF-16 缓冲区转 String。
    fn wide_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    /// 初始化 COM 后执行 `f`：成功（S_OK / S_FALSE）时配对 CoUninitialize；
    /// RPC_E_CHANGED_MODE 表示线程已是其他套间模型，直接复用且不释放。
    fn with_com<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return Err(format!("COM 初始化失败：{hr:?}"));
            }
            let result = f();
            if hr.is_ok() {
                CoUninitialize();
            }
            result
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

    /// 路径层面的用例用「全通过」校验器，只考察目录与命名规则。
    fn find_path_only(roots: &[PathBuf]) -> Option<PathBuf> {
        find_app_shortcut_with(roots, |_| true)
    }

    #[test]
    fn finds_shortcut_in_subdirectory() {
        let root = temp_root("find");
        let subdir = root.join("Chrome 应用");
        fs::create_dir_all(&subdir).unwrap();
        fs::write(subdir.join("Cirrus.lnk"), "stub").unwrap();
        let found = find_path_only(std::slice::from_ref(&root)).expect("应能找到快捷方式");
        assert!(found.ends_with("Cirrus.lnk"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_shortcut_returns_none() {
        let root = temp_root("missing");
        fs::create_dir_all(root.join("其他")).unwrap();
        fs::write(root.join("其他").join("Other.lnk"), "stub").unwrap();
        assert_eq!(find_path_only(std::slice::from_ref(&root)), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_roots_return_none() {
        assert_eq!(find_path_only(&[]), None);
    }

    /// 「开机自启」的快捷方式同名且落点在搜索根内，不算 PWA。
    #[test]
    fn startup_shortcut_is_not_app() {
        let root = temp_root("startup");
        let startup = root.join("Startup");
        fs::create_dir_all(&startup).unwrap();
        fs::write(startup.join("Cirrus.lnk"), "stub").unwrap();
        assert_eq!(find_path_only(std::slice::from_ref(&root)), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// 名字不完全是 `Cirrus.lnk` 的不算（大小写不敏感由上层保证）。
    #[test]
    fn differently_named_shortcut_is_not_app() {
        let root = temp_root("name");
        fs::write(root.join("Cirrus 2.lnk"), "stub").unwrap();
        fs::write(root.join("cirrus.lnk.txt"), "stub").unwrap();
        assert_eq!(find_path_only(std::slice::from_ref(&root)), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// 目标判定（纯函数）：三类应用模式启动器与各类否决。
    #[test]
    fn pwa_target_rules() {
        // 专用启动器，无需看参数。
        assert!(is_pwa_target(
            Path::new(r"C:\Program Files\Google\Chrome\Application\chrome_proxy.exe"),
            ""
        ));
        assert!(is_pwa_target(
            Path::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge_proxy.exe"),
            "--profile-directory=Default"
        ));
        // 浏览器 exe 带应用模式参数。
        assert!(is_pwa_target(
            Path::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            "--app-id=abcdef --profile-directory=Default"
        ));
        assert!(is_pwa_target(
            Path::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            "--app=https://example.com/"
        ));
        // 商店应用。
        assert!(is_pwa_target(
            Path::new(r"C:\Windows\explorer.exe"),
            r"shell:AppsFolder\12345App!App"
        ));
        // 本程序（自启快捷方式的形态）不算。
        assert!(!is_pwa_target(
            Path::new(r"C:\tools\cirrus.exe"),
            "--hidden"
        ));
        // 浏览器不带应用模式参数、explorer 不带 shell:AppsFolder 不算。
        assert!(!is_pwa_target(
            Path::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            ""
        ));
        assert!(!is_pwa_target(
            Path::new(r"C:\Windows\explorer.exe"),
            r"C:\folder"
        ));
        // 没有目标不算。
        assert!(!is_pwa_target(Path::new(""), ""));
    }

    /// 目标判定对大小写不敏感。
    #[test]
    fn pwa_target_rules_are_case_insensitive() {
        assert!(is_pwa_target(Path::new(r"C:\x\CHROME_PROXY.EXE"), ""));
        assert!(is_pwa_target(Path::new(r"C:\x\chrome.exe"), "--APP-ID=xyz"));
    }
}

/// 真实 `.lnk` 的读写用例（走 COM），仅 Windows。
#[cfg(all(test, target_os = "windows"))]
mod win_tests {
    use super::*;
    use std::fs;

    /// 建一个临时目录，测试结束后尽力清理。
    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cirrus-test-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).expect("创建临时目录失败");
        dir
    }

    /// 建一个真实 `.lnk`（SetPath 不检查目标存在性，可指向任意路径）。
    fn make_lnk(lnk: &Path, target: &Path, args: &str) {
        windows::create_shortcut(lnk, target, args).expect("创建测试快捷方式失败");
    }

    /// PWA 形态的快捷方式（专用启动器）应被认可。
    #[test]
    fn real_pwa_shortcut_is_accepted() {
        let root = temp_root("pwa");
        let lnk = root.join("Cirrus.lnk");
        let proxy = temp_root("proxy").join("chrome_proxy.exe");
        fs::write(&proxy, "stub").unwrap();
        make_lnk(&lnk, &proxy, "--profile-directory=Default");
        assert!(is_pwa_shortcut(&lnk));
        assert!(find_app_shortcut(std::slice::from_ref(&root)).is_some());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(proxy.parent().unwrap());
    }

    /// 浏览器 exe 不带应用模式参数不算。
    #[test]
    fn plain_browser_shortcut_is_rejected() {
        let root = temp_root("plain");
        let lnk = root.join("Cirrus.lnk");
        let exe = temp_root("browser").join("chrome.exe");
        fs::write(&exe, "stub").unwrap();
        make_lnk(&lnk, &exe, "");
        assert!(!is_pwa_shortcut(&lnk));
        assert_eq!(find_app_shortcut(std::slice::from_ref(&root)), None);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(exe.parent().unwrap());
    }

    /// 目标是本程序 exe 的快捷方式（自启项的形态）绝不算 PWA——这是
    /// 防循环的关键：启动它会再拉起一个本进程。
    #[test]
    fn own_exe_shortcut_is_rejected() {
        let root = temp_root("own");
        let lnk = root.join("Cirrus.lnk");
        let exe = std::env::current_exe().unwrap();
        make_lnk(&lnk, &exe, "--hidden");
        assert!(!is_pwa_shortcut(&lnk));
        assert_eq!(find_app_shortcut(std::slice::from_ref(&root)), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// 目标已不存在（PWA 卸载后残留的失效快捷方式）不算。
    #[test]
    fn broken_target_shortcut_is_rejected() {
        let root = temp_root("broken");
        let lnk = root.join("Cirrus.lnk");
        make_lnk(&lnk, &root.join("gone").join("chrome_proxy.exe"), "");
        assert!(!is_pwa_shortcut(&lnk));
        assert_eq!(find_app_shortcut(std::slice::from_ref(&root)), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// 解析不了的内容（不是 `.lnk`）不算。
    #[test]
    fn unparsable_file_is_rejected() {
        let root = temp_root("garbage");
        let lnk = root.join("Cirrus.lnk");
        fs::write(&lnk, "stub").unwrap();
        assert!(!is_pwa_shortcut(&lnk));
        assert_eq!(find_app_shortcut(std::slice::from_ref(&root)), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// 端到端：Startup 里的自启项 + Chrome 应用目录里的真 PWA，只认后者。
    #[test]
    fn end_to_end_prefers_real_pwa_over_autostart() {
        let root = temp_root("e2e");
        let apps = root.join("Chrome 应用");
        fs::create_dir_all(&apps).unwrap();
        let proxy = temp_root("proxy2").join("msedge_proxy.exe");
        fs::write(&proxy, "stub").unwrap();
        make_lnk(&apps.join("Cirrus.lnk"), &proxy, "");
        let startup = root.join("Startup");
        fs::create_dir_all(&startup).unwrap();
        make_lnk(
            &startup.join("Cirrus.lnk"),
            &std::env::current_exe().unwrap(),
            "--hidden",
        );
        let found = find_app_shortcut(std::slice::from_ref(&root)).expect("应找到 PWA 快捷方式");
        assert!(found.starts_with(&apps));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(proxy.parent().unwrap());
    }
}
