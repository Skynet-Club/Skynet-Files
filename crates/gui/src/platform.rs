//! 跨平台的文件操作与系统集成。
//!
//! 为什么要有这一层：原来直接调 `cp -a` / `mv` / `rm -rf` / `gio trash`。
//! 这些都是 Unix 命令，Windows 上一个都不存在——不抽出这一层，
//! 交叉编译出来的 exe 能打开、能浏览，但复制/移动/删除会全部静默失败
//! （`Command::new("mv")` 在 Windows 上只会返回「找不到文件」）。
//!
//! 这里全部用 `std::fs` 实现，只有「回收站」和「用默认程序打开」
//! 真的需要平台分支——那两件事没有标准库等价物。

use std::path::Path;

/// 复制引擎在独立的 `skyarchive-transfer` crate 里。
///
/// 这里保留一层薄包装，原因是界面层已经在很多地方用 `platform::Phase` /
/// `platform::copy_path_paced`；把引擎抽出去之后，只需要换实现，不动调用点。
pub use skyarchive_transfer::{auto_parallelism, CopyMode, Phase};
#[cfg(test)]
pub use skyarchive_transfer::PACED_ABOVE;

static DONT_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 复制一个文件或整个目录。默认快速模式：只核对大小，不逐字节比较。
#[allow(dead_code)]
pub fn copy_path(src: &Path, dst: &Path) -> std::io::Result<()> {
    copy_path_paced(src, dst, CopyMode::Fast, &|_| {}, &|_| {}, &|_| {}, &DONT_CANCEL)
}

/// 带进度、取消和模式选择的复制。真正的实现见 `skyarchive-transfer`。
#[allow(clippy::too_many_arguments)]
pub fn copy_path_paced(
    src: &Path,
    dst: &Path,
    mode: CopyMode,
    phase: &(dyn Fn(Phase) + Sync),
    progress: &(dyn Fn(u64) + Sync),
    verify_progress: &(dyn Fn(u64) + Sync),
    cancel: &std::sync::atomic::AtomicBool,
) -> std::io::Result<()> {
    let parallelism = std::env::var("SKYARC_COPY_THREADS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .clamp(0, 64);
    let opts = skyarchive_transfer::Options {
        mode,
        parallelism,
        ..Default::default()
    };
    let is_dir = std::fs::symlink_metadata(src)
        .map(|m| m.is_dir())
        .unwrap_or(false);
    if is_dir {
        skyarchive_transfer::copy_path_parallel(
            src,
            dst,
            opts,
            cancel,
            phase,
            progress,
            verify_progress,
        )
    } else {
        skyarchive_transfer::copy_path(
            src,
            dst,
            opts,
            cancel,
            phase,
            progress,
            verify_progress,
        )
    }
}

/// 移动一个文件或目录。同卷改名，跨卷复制 + 删除。
pub fn move_path(src: &Path, dst: &Path) -> std::io::Result<()> {
    skyarchive_transfer::move_path(
        src,
        dst,
        skyarchive_transfer::Options::fast(),
        &DONT_CANCEL,
        &|_| {},
        &|_| {},
        &|_| {},
    )
}

/// 删除文件或整个目录。
pub fn remove_path(p: &Path) -> std::io::Result<()> {
    skyarchive_transfer::remove_path(p)
}

/// 把一个文件读完算 sha256。保留在界面层，给测试和以后需要内容指纹的地方用。
#[allow(dead_code)]
pub fn hash_file(
    path: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &dyn Fn(u64),
) -> std::io::Result<(String, u64)> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::sync::atomic::Ordering;

    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "已取消",
            ));
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
        progress(n as u64);
    }
    Ok((format!("{:x}", h.finalize()), total))
}
/// 移入系统回收站。
///
/// Linux 走 `gio trash`：它会按 XDG 规范写 `.trashinfo`，将来「从回收站恢复」
/// 要靠那份元数据，自己手写容易漏字段。
///
/// Windows 走 PowerShell 的 `Microsoft.VisualBasic.FileIO` —— 这是不用引 COM
/// 依赖就能调到系统回收站的唯一简单途径。慢（要起一个 PowerShell），
/// 但删除本来就是低频操作，宁可慢也不要「删了找不回来」。
#[cfg(target_os = "linux")]
pub fn trash(p: &Path) -> std::io::Result<()> {
    let st = std::process::Command::new("gio")
        .arg("trash")
        .arg("--")
        .arg(p)
        .status()?;
    if st.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("gio trash 退出码 {:?}", st.code())))
    }
}

#[cfg(target_os = "windows")]
pub fn trash(p: &Path) -> std::io::Result<()> {
    // 用 IFileOperation（trash crate 内部实现），不调 PowerShell。
    //
    // 之前那版是 `powershell -Command "...Microsoft.VisualBasic.FileIO..."`，
    // 功能上没问题，但**一个文件管理器去起 PowerShell** 在国产杀软的启发式里
    // 是很高的风险信号（勒索软件、挖矿木马常用这招落地）。换成 COM 调用之后，
    // 行为就是普通的文件操作，不再有「莫名启动解释器」这一条。
    trash::delete(p).map_err(|e| std::io::Error::other(e.to_string()))
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn trash(p: &Path) -> std::io::Result<()> {
    // 其它平台没有统一入口：先用 `trash` 命令试一下，没有就直接报错，
    // 不要静默退化成「永久删除」——那是最不该猜的地方。
    let st = std::process::Command::new("trash").arg(p).status()?;
    if st.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("这台机器上没有可用的回收站命令"))
    }
}

/// 把一组文件放进剪贴板，格式是 `text/uri-list`
/// （`file:///home/a.txt` 每行一个，CRLF 分隔）。
///
/// 为什么是这条路：真拖放（XDND / Wayland data-source）需要窗口库发起，
/// 而 winit 只实现「接收别人拖进来的文件」，没有「把文件拖出去」。
/// 剪贴板是当前技术栈上唯一能把文件交给别的应用的通道——
/// 用户在微信输入框里 Ctrl+V，等于完成同一件事。
///
/// 用 wl-copy / xclip 而不是在进程内持有剪贴板：剪贴板的数据要由一个
/// 长期存活的进程提供，而我们的窗口不一定一直在。`wl-copy` 会 fork 到后台
/// 继续供给数据，这正是要的行为。
pub fn copy_files_to_clipboard(paths: &[std::path::PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("没有文件".into());
    }
    // uri-list 的规范要求 CRLF，每行一个绝对 file:// URI
    let list: String = paths
        .iter()
        .map(|p| format!("file://{}\r\n", p.display()))
        .collect();

    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let wayland = std::env::var("WAYLAND_DISPLAY").map(|v| !v.is_empty()).unwrap_or(false);
        let (prog, args): (&str, Vec<&str>) = if wayland {
            ("wl-copy", vec!["--type", "text/uri-list"])
        } else {
            (
                "xclip",
                vec!["-selection", "clipboard", "-t", "text/uri-list", "-i"],
            )
        };

        let mut child = Command::new(prog)
            .args(&args)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("起不来 {prog}：{e}"))?;
        {
            let stdin = child.stdin.as_mut().ok_or("拿不到 stdin")?;
            stdin
                .write_all(list.as_bytes())
                .map_err(|e| format!("写入失败：{e}"))?;
        }
        // 关掉 stdin 让 wl-copy 知道写完了；它会 fork 到后台继续供数据。
        child.stdin.take();
        // 必须有人 wait，否则子进程会变成僵尸
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        let _ = &list;
        return Err("macOS 版还没做".into());
    }

    #[cfg(target_os = "windows")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};

        // Windows 的「文件剪贴板」是 CF_HDROP 格式，要自己调 Win32 写——
        // 那条路没做（见 README 的已知限制）。这里退一步写**路径文本**：
        // 粘到记事本、聊天框里能看到路径，比什么都不做强，
        // 但粘到资源管理器里不会变成文件，这一点要老实。
        //
        // 用 clip.exe：Windows 自带，不额外起解释器。
        // 不用 powershell 做同一件事——文件管理器去起 PowerShell
        // 在国产杀软的启发式里是高风险动作（回收站那块已经踩过）。
        // list 是 uri-list 那种格式，Windows 这边不用它（写的是路径文本）
        let _ = &list;
        let text: String = paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\r\n");
        let mut child = Command::new("clip")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("起不来 clip：{e}"))?;
        {
            let stdin = child.stdin.as_mut().ok_or("拿不到 stdin")?;
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("写入失败：{e}"))?;
        }
        child.stdin.take();
        let _ = child.wait();
        return Err("已复制路径文本；Windows 上的「文件剪贴板」还没做".into());
    }
}

/// 用系统默认程序打开一个路径（文件或目录）。
pub fn open_path(p: &Path) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(p).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(p).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(p)
        .spawn();
}

/// 用系统默认浏览器打开网址。
pub fn open_url(url: &str) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("skyarc-plat-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 递归复制必须把子目录里的文件也带过去。
    /// 只测「复制了一个文件」是不够的——用户拖一整个项目目录才是常态。
    #[test]
    fn copy_is_recursive() {
        let d = scratch("copy");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("nested")).unwrap();
        std::fs::write(src.join("a.txt"), b"A").unwrap();
        std::fs::write(src.join("nested/b.txt"), b"B").unwrap();

        let dst = d.join("dst");
        copy_path(&src, &dst).unwrap();

        assert_eq!(std::fs::read(dst.join("a.txt")).unwrap(), b"A");
        assert_eq!(
            std::fs::read(dst.join("nested/b.txt")).unwrap(),
            b"B",
            "子目录里的文件没复制过去"
        );
        assert!(src.exists(), "复制不该动源");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 跨卷移动时 rename 会失败，必须退化成复制+删除，而不是直接报错。
    /// 这里没法真的造一个跨卷场景，但可以确认「rename 成功的那条路」是通的，
    /// 并确认 move 之后源不在了。
    #[test]
    fn move_removes_source() {
        let d = scratch("move");
        let a = d.join("a.txt");
        let b = d.join("b.txt");
        std::fs::write(&a, b"X").unwrap();

        move_path(&a, &b).unwrap();
        assert!(!a.exists(), "移动之后源文件还在");
        assert_eq!(std::fs::read(&b).unwrap(), b"X");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn remove_handles_files_and_dirs() {
        let d = scratch("remove");
        let f = d.join("f.txt");
        std::fs::write(&f, b"1").unwrap();
        remove_path(&f).unwrap();
        assert!(!f.exists());

        let sub = d.join("sub/deep");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("x"), b"2").unwrap();
        remove_path(&d.join("sub")).unwrap();
        assert!(!d.join("sub").exists(), "目录没删干净");
        let _ = std::fs::remove_dir_all(&d);
    }
}
