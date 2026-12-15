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
/// Windows 已知文件夹（文档、下载、桌面……）的真实路径。
///
/// 不能自己拼 `%USERPROFILE%\Documents`：用户可能把文档挪到了 D 盘，
/// 也可能被 OneDrive 接管，只有 `SHGetKnownFolderPath` 知道真实位置。
#[cfg(windows)]
pub fn known_folder(id: u128) -> Option<std::path::PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

    let guid = windows_sys::core::GUID::from_u128(id);
    let mut ptr: *mut u16 = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&guid, 0, std::ptr::null_mut(), &mut ptr) };
    if hr < 0 || ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
    }
    let s = unsafe { std::slice::from_raw_parts(ptr, len) };
    let path = std::path::PathBuf::from(String::from_utf16_lossy(s));
    unsafe { CoTaskMemFree(ptr as *const std::ffi::c_void) };
    Some(path)
}

#[cfg(not(windows))]
pub fn known_folder(_id: u128) -> Option<std::path::PathBuf> {
    None
}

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

/// 把一组文件放进系统剪贴板。
///
/// Windows 写 `CF_HDROP`：资源管理器、微信、聊天工具都认这个格式，
/// 右键菜单也会因为剪贴板里有文件而出现「粘贴」。
/// Linux 仍然写 `text/uri-list`，给 wl-copy / xclip 用。
///
/// `cut` 只对 Windows 有意义：用 `Preferred DropEffect` 告诉资源管理器
/// 这次是移动而不是复制。应用内的剪切状态仍然由界面层自己维护。
pub fn copy_files_to_clipboard(paths: &[std::path::PathBuf], cut: bool) -> Result<(), String> {
    if paths.is_empty() {
        return Err("没有文件".into());
    }

    #[cfg(target_os = "linux")]
    {
        let _ = cut;
        // uri-list 的规范要求 CRLF，每行一个绝对 file:// URI
        let list: String = paths
            .iter()
            .map(|p| format!("file://{}\r\n", p.display()))
            .collect();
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
        let _ = cut;
        return Err("macOS 版还没做".into());
    }

    #[cfg(target_os = "windows")]
    {
        windows_clipboard::write_files(paths, cut)
    }
}

/// 从系统剪贴板读回文件列表，以及这次是不是剪切。
///
/// 读不到、不是文件剪贴板都返回 None。Windows 上这条路径让
/// 资源管理器里 Ctrl+C 的文件能直接在我们的窗口里 Ctrl+V。
pub fn clipboard_files() -> Option<(Vec<std::path::PathBuf>, bool)> {
    #[cfg(target_os = "windows")]
    {
        return windows_clipboard::read_files();
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// 系统剪贴板里现在有没有文件。工具栏用它点亮「粘贴」。
pub fn clipboard_has_files() -> bool {
    #[cfg(target_os = "windows")]
    {
        return windows_clipboard::has_files();
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// 剪贴板序号。写剪贴板时记下来，剪切搬完后只清自己写的那一份，
/// 不误删用户在别的程序里刚复制的东西。
pub fn clipboard_sequence() -> Option<u32> {
    #[cfg(target_os = "windows")]
    {
        return windows_clipboard::sequence();
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// 如果剪贴板还是我们写的那一份（序号没变），就清空它。
pub fn clear_files_clipboard_if_sequence(expected: Option<u32>) {
    #[cfg(target_os = "windows")]
    {
        windows_clipboard::clear_if_sequence(expected);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = expected;
    }
}

#[cfg(target_os = "windows")]
mod windows_clipboard {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;

    use windows::core::{BOOL, PCWSTR};
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, POINT};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_MOVE};
    use windows::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};

    pub(super) fn write_files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
        let hdrop = hdrop_bytes(paths);
        let _clip = ClipboardOpen::new()?;
        unsafe { EmptyClipboard() }.map_err(|e| format!("清空剪贴板失败：{e}"))?;
        set_bytes(CF_HDROP.0 as u32, &hdrop)?;

        // Preferred DropEffect：剪切要明确告诉资源管理器「这是移动」。
        if let Ok(fmt) = preferred_drop_effect_format() {
            if fmt != 0 {
                let effect = if cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 };
                set_bytes(fmt, &effect.to_ne_bytes())?;
            }
        }

        // 路径文本作为附加格式：粘到记事本、聊天框里也能看到路径。
        // 失败不影响 CF_HDROP 本身，所以忽略。
        let text = path_text_bytes(paths);
        let _ = set_bytes(CF_UNICODETEXT.0 as u32, &text);
        Ok(())
    }

    pub(super) fn read_files() -> Option<(Vec<PathBuf>, bool)> {
        if unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_err() {
            return None;
        }
        let clip = ClipboardOpen::new().ok()?;
        let handle = unsafe { GetClipboardData(CF_HDROP.0 as u32) }.ok()?;
        let hdrop = HDROP(handle.0);
        let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
        if count == 0 {
            return None;
        }

        let mut paths = Vec::with_capacity(count as usize);
        for i in 0..count {
            let len = unsafe { DragQueryFileW(hdrop, i, None) };
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let got = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) };
            if got == 0 {
                continue;
            }
            buf.truncate(got as usize);
            paths.push(PathBuf::from(std::ffi::OsString::from_wide(&buf)));
        }

        let cut = read_drop_effect(&clip).unwrap_or(false);
        if paths.is_empty() {
            None
        } else {
            Some((paths, cut))
        }
    }

    pub(super) fn has_files() -> bool {
        unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_ok()
    }

    pub(super) fn sequence() -> Option<u32> {
        Some(unsafe { GetClipboardSequenceNumber() })
    }

    pub(super) fn clear_if_sequence(expected: Option<u32>) {
        let Some(expected) = expected else { return };
        if sequence() != Some(expected) {
            return;
        }
        if let Ok(_clip) = ClipboardOpen::new() {
            let _ = unsafe { EmptyClipboard() };
        }
    }

    fn read_drop_effect(_clip: &ClipboardOpen) -> Option<bool> {
        let fmt = preferred_drop_effect_format().ok()?;
        if fmt == 0 {
            return None;
        }
        let handle = unsafe { GetClipboardData(fmt) }.ok()?;
        let mem = HGLOBAL(handle.0);
        let ptr = unsafe { GlobalLock(mem) } as *const u32;
        if ptr.is_null() {
            return None;
        }
        let effect = unsafe { ptr.read_unaligned() };
        let _ = unsafe { GlobalUnlock(mem) };
        Some(effect & DROPEFFECT_MOVE.0 != 0)
    }

    fn preferred_drop_effect_format() -> Result<u32, String> {
        let name: Vec<u16> = "Preferred DropEffect\0".encode_utf16().collect();
        let fmt = unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) };
        if fmt == 0 {
            Err("注册 Preferred DropEffect 格式失败".into())
        } else {
            Ok(fmt)
        }
    }

    fn hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
        let mut wide: Vec<u16> = Vec::new();
        for p in paths {
            wide.extend(p.as_os_str().encode_wide());
            wide.push(0);
        }
        wide.push(0); // DROPFILES 的路径列表以双 NUL 结尾

        let header = DROPFILES {
            pFiles: std::mem::size_of::<DROPFILES>() as u32,
            pt: POINT::default(),
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        let offset = std::mem::size_of::<DROPFILES>();
        let mut bytes = vec![0u8; offset + wide.len() * 2];
        unsafe {
            std::ptr::write_unaligned(bytes.as_mut_ptr() as *mut DROPFILES, header);
        }
        for (i, w) in wide.iter().enumerate() {
            let at = offset + i * 2;
            bytes[at..at + 2].copy_from_slice(&w.to_ne_bytes());
        }
        bytes
    }

    fn path_text_bytes(paths: &[PathBuf]) -> Vec<u8> {
        let mut wide: Vec<u16> = Vec::new();
        for (i, p) in paths.iter().enumerate() {
            if i > 0 {
                wide.push(b'\r' as u16);
                wide.push(b'\n' as u16);
            }
            wide.extend(p.as_os_str().encode_wide());
        }
        wide.push(0);
        let mut bytes = Vec::with_capacity(wide.len() * 2);
        for w in wide {
            bytes.extend_from_slice(&w.to_ne_bytes());
        }
        bytes
    }

    fn set_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
        let mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
            .map_err(|e| format!("分配剪贴板内存失败：{e}"))?;
        let ptr = unsafe { GlobalLock(mem) } as *mut u8;
        if ptr.is_null() {
            let _ = unsafe { GlobalFree(Some(mem)) };
            return Err("锁定剪贴板内存失败".into());
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            let _ = GlobalUnlock(mem);
        }
        if let Err(e) = unsafe { SetClipboardData(format, Some(HANDLE(mem.0))) } {
            let _ = unsafe { GlobalFree(Some(mem)) };
            return Err(format!("写入剪贴板失败：{e}"));
        }
        Ok(())
    }

    struct ClipboardOpen;

    impl ClipboardOpen {
        fn new() -> Result<Self, String> {
            let mut last = None;
            for _ in 0..10 {
                match unsafe { OpenClipboard(None) } {
                    Ok(()) => return Ok(Self),
                    Err(e) => {
                        last = Some(e);
                        std::thread::sleep(std::time::Duration::from_millis(15));
                    }
                }
            }
            Err(format!(
                "剪贴板被其他程序占用：{}",
                last.map(|e| e.to_string()).unwrap_or_default()
            ))
        }
    }

    impl Drop for ClipboardOpen {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }
}
/// 用系统默认程序打开一个路径（文件或目录）。
#[cfg(windows)]
pub fn show_properties(p: &Path) -> Result<(), String> {
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb: Vec<u16> = "properties\0".encode_utf16().collect();
    let file: Vec<u16> = p
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut info: SHELLEXECUTEINFOW = unsafe { zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_INVOKEIDLIST;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        Err(format!(
            "打开属性失败：{}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
pub fn show_properties(_p: &Path) -> Result<(), String> {
    Err("当前平台不支持属性面板".into())
}

#[cfg(windows)]
pub fn is_elevated() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    true
}

/// 以管理员身份重新启动当前 exe。
#[cfg(windows)]
pub fn relaunch_elevated() -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe = std::env::current_exe().map_err(|e| format!("取不到当前 exe：{e}"))?;
    let op: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = exe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let h = (unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    }) as isize;
    if h > 32 {
        Ok(())
    } else {
        Err(format!("无法以管理员身份启动（ShellExecute {h}）"))
    }
}

#[cfg(not(windows))]
pub fn relaunch_elevated() -> Result<(), String> {
    Err("仅 Windows 支持管理员重启".into())
}

/// 用系统默认程序打开一个文件。/// 用系统默认程序打开一个文件。
///
/// Windows 上直接走 `ShellExecuteW("open")`，和 Explorer 双击同一条路。
/// 不用 `cmd /C start`：那个路径在部分杀软/沙箱里会被拦，
/// 而且失败也拿不到真正的错误码。
#[cfg(windows)]
pub fn assoc_executable(p: &Path) -> Option<String> {
    use windows_sys::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE};

    let ext = format!(".{}", p.extension()?.to_string_lossy());
    let ext_w: Vec<u16> = ext.encode_utf16().chain(std::iter::once(0)).collect();
    let verb_w: Vec<u16> = "open\0".encode_utf16().collect();
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            ext_w.as_ptr(),
            verb_w.as_ptr(),
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if hr < 0 {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

#[cfg(windows)]
pub fn needs_open_with(p: &Path) -> bool {
    let exe = assoc_executable(p).unwrap_or_default().to_ascii_lowercase();
    exe.is_empty() || exe.ends_with("openwith.exe")
}

#[cfg(not(windows))]
pub fn needs_open_with(_p: &Path) -> bool {
    true
}

#[cfg(windows)]
fn open_with_dialog(p: &Path) -> Result<(), String> {
    std::process::Command::new("rundll32.exe")
        .arg("shell32.dll,OpenAs_RunDLL")
        .arg(p)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打开方式对话框起不来：{e}"))
}

/// 用系统默认程序打开一个文件。
///
/// Windows 上直接走 `ShellExecuteW("open")`，和 Explorer 双击同一条路。
/// 没有默认关联（系统会把执行文件指向 OpenWith.exe）时，
/// 直接弹「打开方式」对话框，而不是报一个看不懂的 0x80070005。
#[cfg(windows)]
pub fn open_path(p: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe = assoc_executable(p).unwrap_or_default();
    let lower = exe.to_ascii_lowercase();
    if exe.is_empty() || lower.ends_with("openwith.exe") {
        return open_with_dialog(p);
    }

    let file: Vec<u16> = p
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let run = |verb: &str| -> isize {
        let op: Vec<u16> = verb.encode_utf16().chain(std::iter::once(0)).collect();
        (unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        }) as isize
    };

    let first = run("open");
    if first > 32 {
        return Ok(());
    }
    let second = run("openas");
    if second > 32 {
        return Ok(());
    }
    open_with_dialog(p).map_err(|e| {
        let why = match first {
            0 => "内存不足",
            2 => "文件不存在",
            3 => "路径不存在",
            5 => "拒绝访问（系统或安全软件拦截）",
            26 => "文件被占用",
            27 | 28 | 29 | 30 => "文件关联不完整或等待超时",
            31 => "没有关联程序",
            32 => "关联程序的 DLL 找不到",
            _ => "未知错误",
        };
        format!("打开失败：{why}（ShellExecute {first}）；{e}")
    })
}

#[cfg(not(windows))]
pub fn open_path(p: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let prog = "xdg-open";
    #[cfg(target_os = "macos")]
    let prog = "open";
    std::process::Command::new(prog)
        .arg(p)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("起不来 {prog}：{e}"))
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