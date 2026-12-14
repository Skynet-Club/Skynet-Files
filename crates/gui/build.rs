//! 把图标和版本信息嵌进 Windows 的 PE 资源段。
//!
//! 为什么需要这一步：`ViewportBuilder::with_icon` 只设置**窗口**图标，
//! 而 Windows 的任务栏、Alt-Tab、文件资源管理器里显示的是 **exe 文件自身的
//! 资源图标**。没有这一段，exe 不管在哪儿都是一个白纸图标。
//!
//! 只在目标平台是 Windows 时才做——build.rs 本身在宿主上编译运行，
//! 所以判断的是 `CARGO_CFG_TARGET_OS` 而不是 `cfg!(windows)`。
//! 用 `cfg!(windows)` 判断的话，交叉编译时宿主是 Linux，这一段会被整个跳过，
//! exe 出来还是没有图标。

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    // 清单：声明 asInvoker（永不请求提权）+ 按显示器 DPI 缩放。
    // 没有它，高分屏上界面会被系统拉伸成模糊的，安全软件也会更警惕。
    res.set_manifest_file("assets/app.manifest");
    // 资源管理器「属性 → 详细信息」里显示的东西
    res.set("ProductName", "Skynet · Files");
    res.set("CompanyName", "Skynet.Club");
    res.set("InternalName", "skynet-files");
    res.set("OriginalFilename", "skynet-files.exe");
    res.set("FileDescription", "Skynet · Files");
    res.set("LegalCopyright", "skynet.club");
    if let Err(e) = res.compile() {
        // 嵌失败要让构建失败，不能悄悄出一个没图标的 exe
        panic!("嵌入 Windows 图标失败：{e}");
    }
}
