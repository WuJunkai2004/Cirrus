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
