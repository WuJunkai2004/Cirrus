//! 把应用图标与版本信息嵌进 exe：资源管理器、开机自启的快捷方式、文件属性里显示的都是它。
//!
//! 资源脚本按 `Cargo.toml` 的版本号在编译期生成到 `OUT_DIR`，改版本不用手动同步。
//! 仅 Windows 生效，其它平台什么都不做。

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=assets/cirrus.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    // rc 脚本的引号字符串里反斜杠是转义符（`\a` 会被吃掉），路径必须写成双反斜杠。
    let ico = Path::new(&manifest_dir)
        .join("assets")
        .join("cirrus.ico")
        .display()
        .to_string()
        .replace('\\', "\\\\");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    // "0.1.0" → "0,1,0,0"：不足四段补零，预发布后缀忽略（rc.exe 只认四段数字）。
    let mut nums: Vec<String> = version
        .split(['.', '-', '+'])
        .filter_map(|s| s.parse::<u32>().ok())
        .map(|n| n.to_string())
        .collect();
    nums.resize(4, "0".into());
    let quad = nums.join(",");

    // 脚本里只用 ASCII：rc.exe 按系统代码页读脚本，非 ASCII 会乱码。
    let script = format!(
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {quad}
PRODUCTVERSION {quad}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "080404B0"
        BEGIN
            VALUE "FileDescription", "Cirrus"
            VALUE "ProductName", "Cirrus"
            VALUE "FileVersion", "{version}"
            VALUE "ProductVersion", "{version}"
            VALUE "OriginalFilename", "cirrus.exe"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0804, 1200
    END
END
"#
    );

    let rc_path = Path::new(&std::env::var("OUT_DIR").unwrap()).join("cirrus.rc");
    if let Err(e) = std::fs::write(&rc_path, script) {
        println!("cargo:warning=无法写出资源脚本，exe 将不带图标：{e}");
        return;
    }
    embed(&rc_path);
}

/// 图标是锦上添花：嵌不上也不该让构建失败，只告警。
#[cfg(target_os = "windows")]
fn embed(rc_path: &Path) {
    let embedded = embed_resource::compile(rc_path, embed_resource::NONE).manifest_optional();
    if let Err(e) = embedded {
        println!("cargo:warning=exe 未能嵌入图标资源：{e:?}");
    }
}

/// `embed-resource` 是 Windows 专属的 build 依赖，别的平台上那个 crate 不存在；
/// 构建脚本对所有平台都要编得过，调用点跟着门控。
#[cfg(not(target_os = "windows"))]
fn embed(_rc_path: &Path) {}
