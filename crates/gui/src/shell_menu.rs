//! Windows 资源管理器原生右键菜单。
//!
//! 不再自绘文件操作菜单：文件关联、7-Zip、Git、OneDrive、发送到、属性
//! 这些项目由 Shell 扩展决定，自己画一份永远追不上系统。这里只做三件事：
//! 取路径对应的 `IContextMenu`、在鼠标位置弹出、把选中的命令交回 Shell。

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuAction {
    /// 没选、取消，或菜单没弹出来。
    None,
    /// 选了应用自己的「粘贴」。
    Paste,
    /// 选了应用自己的「打开」。
    Open,
    /// 选了某个原生命令，Shell 已经执行；调用方只需刷新。
    Shell,
}

#[cfg(not(windows))]
pub fn show(
    _paths: &[std::path::PathBuf],
    _background: bool,
    _can_paste: bool,
) -> Result<MenuAction, String> {
    Ok(MenuAction::None)
}

/// Shell 菜单项的 id 从 1 开始，最多到 0x7fff。应用自己的命令放在这之外。
#[cfg(windows)]
const PASTE_CMD: u32 = 0xd000;
#[cfg(windows)]
const OPEN_CMD: u32 = 0xd001;

#[cfg(windows)]
pub fn show(
    paths: &[std::path::PathBuf],
    background: bool,
    can_paste: bool,
) -> Result<MenuAction, String> {
    let Some(path) = paths.first() else {
        return Ok(MenuAction::None);
    };
    let _com = ComInit::new();
    let hwnd = app_hwnd();
    let ctx = context_menu_for(path, background)?;
    let hmenu = unsafe { CreatePopupMenu() }.map_err(|e| format!("创建系统菜单失败：{e}"))?;
    let _menu = MenuGuard(hmenu);

    let hr = unsafe { ctx.QueryContextMenu(hmenu, 0, 1, 0x7fff, CMF_NORMAL) };
    if hr.0 < 0 {
        return Err(format!("系统菜单构建失败：{hr:?}"));
    }

    // 文件系统文件夹的 IContextMenu 不带「粘贴」，那是 Explorer 视图自己加的。
    // 背景菜单由我们自己补一条，选中后走应用内的复制引擎（有进度、撤销）。
    let added_paste = if background {
        add_paste_item(hmenu, can_paste)?
    } else {
        false
    };
    // 只有真没有默认关联（Windows 指向 OpenWith.exe）时才补自己的「打开」。
    // 有正常关联时就用原生菜单，避免两个「打开」并排。
    let added_open = if background || !crate::platform::needs_open_with(path) {
        false
    } else {
        add_open_item(hmenu)?
    };
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    if count <= 0 {
        return Ok(MenuAction::None);
    }

    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.map_err(|e| format!("取鼠标位置失败：{e}"))?;
    let flags = TPM_RETURNCMD.0 | TPM_LEFTALIGN.0 | TPM_TOPALIGN.0 | TPM_RIGHTBUTTON.0;
    unsafe { let _ = SetForegroundWindow(hwnd); }
    let cmd = unsafe { TrackPopupMenuEx(hmenu, flags, pt.x, pt.y, hwnd, None) }.0;
    if cmd == 0 {
        return Ok(MenuAction::None);
    }
    if added_paste && cmd as u32 == PASTE_CMD {
        return Ok(MenuAction::Paste);
    }
    if added_open && cmd as u32 == OPEN_CMD {
        return Ok(MenuAction::Open);
    }

    // QueryContextMenu 的 id 从 1 开始；InvokeCommand 要的是相对编号。
    let offset = (cmd - 1) as usize;
    let info = CMINVOKECOMMANDINFO {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
        hwnd,
        lpVerb: PCSTR(offset as *const u8),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ctx.InvokeCommand(&info) }
        .map_err(|e| format!("执行系统菜单命令失败：{e}"))?;
    Ok(MenuAction::Shell)
}

/// 在文件菜单最上面补一条「用默认程序打开」。
/// 这条走应用自己的 ShellExecute，不经 IContextMenu::InvokeCommand，
/// 避免部分关联在沙箱/权限不足时返回 0x80070005。
#[cfg(windows)]
fn add_open_item(hmenu: HMENU) -> Result<bool, String> {
    let text: Vec<u16> = "用默认程序打开(&O)\0".encode_utf16().collect();
    unsafe { InsertMenuW(hmenu, 0, MF_BYPOSITION | MF_STRING, OPEN_CMD as usize, PCWSTR(text.as_ptr())) }
        .map_err(|e| format!("插入打开菜单失败：{e}"))?;
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    if count > 1 {
        unsafe { InsertMenuW(hmenu, 1, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null()) }
            .map_err(|e| format!("插入菜单分隔线失败：{e}"))?;
    }
    Ok(true)
}

/// 在背景菜单最上面补一条「粘贴」。原生命令里已经有就不再重复加。
#[cfg(windows)]
fn add_paste_item(hmenu: HMENU, can_paste: bool) -> Result<bool, String> {
    if menu_has_paste(hmenu) {
        return Ok(false);
    }
    let text: Vec<u16> = "粘贴(&P)\0".encode_utf16().collect();
    let mut flags = MF_BYPOSITION | MF_STRING;
    if !can_paste {
        flags |= MF_GRAYED;
    }
    unsafe { InsertMenuW(hmenu, 0, flags, PASTE_CMD as usize, PCWSTR(text.as_ptr())) }
        .map_err(|e| format!("插入粘贴菜单失败：{e}"))?;
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    if count > 1 {
        unsafe { InsertMenuW(hmenu, 1, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null()) }
            .map_err(|e| format!("插入菜单分隔线失败：{e}"))?;
    }
    Ok(true)
}

#[cfg(windows)]
fn menu_has_paste(hmenu: HMENU) -> bool {
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    for i in 0..count.max(0) as u32 {
        let mut buf = [0u16; 128];
        let n = unsafe { GetMenuStringW(hmenu, i, Some(&mut buf), MF_BYPOSITION) };
        if n > 0 {
            let text = String::from_utf16_lossy(&buf[..n as usize])
                .replace('&', "")
                .to_ascii_lowercase();
            if text.contains("粘贴") || text.contains("paste") {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
fn context_menu_for(
    path: &std::path::Path,
    background: bool,
) -> Result<IContextMenu, String> {
    use std::os::windows::ffi::OsStrExt;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let item: IShellItem = unsafe {
        SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>)
    }
    .map_err(|e| format!("取 Shell 项目失败：{e}"))?;

    if background {
        // 文件夹背景菜单由 IShellFolder::CreateViewObject 提供。
        // 失败时退回项目菜单：至少不会因为某个命名空间不支持背景菜单就什么都不弹。
        if let Ok(folder) = unsafe { item.BindToHandler::<_, IShellFolder>(None::<&IBindCtx>, &BHID_SFObject) } {
            if let Ok(ctx) = unsafe { folder.CreateViewObject::<IContextMenu>(app_hwnd()) } {
                return Ok(ctx);
            }
        }
    }

    unsafe { item.BindToHandler::<_, IContextMenu>(None::<&IBindCtx>, &BHID_SFUIObject) }
        .map_err(|e| format!("取系统右键菜单失败：{e}"))
}

#[cfg(windows)]
struct ComInit(bool);

#[cfg(windows)]
impl ComInit {
    fn new() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.0 >= 0)
    }
}

#[cfg(windows)]
impl Drop for ComInit {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}


#[cfg(windows)]
fn app_hwnd() -> HWND {
    unsafe extern "system" fn pick(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam.0 as *mut HWND);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id()
            && IsWindowVisible(hwnd).as_bool()
            && GetWindowTextLengthW(hwnd) > 0
        {
            *out = hwnd;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut out: HWND = HWND(std::ptr::null_mut());
    unsafe {
        let _ = EnumWindows(Some(pick), LPARAM(&mut out as *mut HWND as isize));
    }
    if out.0.is_null() {
        unsafe { GetForegroundWindow() }
    } else {
        out
    }
}
#[cfg(windows)]
struct MenuGuard(HMENU);

#[cfg(windows)]
impl Drop for MenuGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

#[cfg(windows)]
use windows::core::{BOOL, PCSTR, PCWSTR};
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, POINT};
#[cfg(windows)]
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, IBindCtx, COINIT_APARTMENTTHREADED};
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    BHID_SFObject, BHID_SFUIObject, CMINVOKECOMMANDINFO, CMF_NORMAL, IContextMenu, IShellFolder,
    IShellItem, SHCreateItemFromParsingName,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, EnumWindows, GetCursorPos, GetForegroundWindow, GetMenuItemCount,
    GetMenuStringW, GetWindowTextLengthW, GetWindowThreadProcessId, InsertMenuW, IsWindowVisible,
    MF_BYPOSITION, MF_GRAYED, MF_SEPARATOR, MF_STRING, HMENU, SW_SHOWNORMAL, SetForegroundWindow,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn system_context_menu_is_populated() {
        let dir = std::env::temp_dir().join(format!("skynet-files-shell-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("menu-test.txt");
        std::fs::write(&file, b"x").unwrap();

        let _com = ComInit::new();
        for (path, background) in [(&dir, true), (&file, false)] {
            let ctx = context_menu_for(path, background).expect("取系统菜单");
            let hmenu = unsafe { CreatePopupMenu() }.expect("创建菜单");
            let _menu = MenuGuard(hmenu);
            let hr = unsafe { ctx.QueryContextMenu(hmenu, 0, 1, 0x7fff, CMF_NORMAL) };
            assert!(hr.0 >= 0, "QueryContextMenu 失败：{hr:?}");
            assert!(
                unsafe { GetMenuItemCount(Some(hmenu)) } > 0,
                "系统菜单没有项目：{}",
                path.display()
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_menu_gets_own_open_item() {
        let hmenu = unsafe { CreatePopupMenu() }.expect("创建菜单");
        let _menu = MenuGuard(hmenu);
        assert!(add_open_item(hmenu).unwrap(), "open item not inserted");
        assert!(
            unsafe { GetMenuItemCount(Some(hmenu)) } >= 1,
            "open item disappeared"
        );
    }

    #[test]
    fn background_menu_has_paste_item() {
        let dir = std::env::temp_dir().join(format!("skynet-files-paste-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let _com = ComInit::new();
        let ctx = context_menu_for(&dir, true).expect("取文件夹背景菜单");
        let hmenu = unsafe { CreatePopupMenu() }.expect("创建菜单");
        let _menu = MenuGuard(hmenu);
        let hr = unsafe { ctx.QueryContextMenu(hmenu, 0, 1, 0x7fff, CMF_NORMAL) };
        assert!(hr.0 >= 0);
        let added = add_paste_item(hmenu, true).unwrap_or(false);
        assert!(added || menu_has_paste(hmenu), "background menu has no paste item");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
