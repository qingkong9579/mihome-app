//! 把应用图标（icons/icon.ico，小米 MI 图标）嵌入 Windows 可执行文件资源（任务栏 / Alt+Tab / 资源管理器）。
#[cfg(windows)]
fn main() {
    println!("cargo:rerun-if-changed=../icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let icon = std::path::Path::new(&manifest)
        .join("..")
        .join("icons")
        .join("icon.ico");
    let icon = icon
        .to_string_lossy()
        .replace('\\', "/");
    let mut res = tauri_winres::WindowsResource::new();
    res.set_icon(&icon);
    res.set("ProductName", "MiHome Device");
    res.set("FileDescription", "MiHome Device - Native Instrument");
    res.set("OriginalFilename", "mihome-gpui.exe");
    if let Err(e) = res.compile() {
        // 资源编译失败不应让所有构建都挂掉；打印原因，让 cargo 继续生成无图标的 exe。
        println!("cargo:warning=Windows icon resource failed: {e}");
    }
}

#[cfg(not(windows))]
fn main() {
    println!("cargo:rerun-if-changed=../icons/icon.ico");
}
