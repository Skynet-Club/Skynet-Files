//! Windows 资源管理器原生右键菜单。
//!
//! 不再自绘文件操作菜单：文件关联、7-Zip、Git、OneDrive、发送到、属性
//! 这些项目由 Shell 扩展决定，自己画一份永远追不上系统。这里只做三件事：
//! 取路径对应的 `IContextMenu`、在鼠标位置弹出、把选中的命令交回 Shell。

#[cfg(not(windows))]
pub fn show(_paths: &[std::path::PathBuf], _background: bool) -> Result<bool, String> {
    Ok(false)
}

#[cfg(windows)]
pub fn show(paths: &[std::path::PathBuf], background: bool) -> Result<bool, String> {
    let Some(path) = paths.first() else {
        return Ok(false);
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
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    if count <= 0 {
        return Ok(false);
    }

    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.map_err(|e| format!("取鼠标位置失败：{e}"))?;
    let flags = TPM_RETURNCMD.0 | TPM_LEFTALIGN.0 | TPM_TOPALIGN.0 | TPM_RIGHTBUTTON.0;
    unsafe { let _ = SetForegroundWindow(hwnd); }
    let cmd = unsafe { TrackPopupMenuEx(hmenu, flags, pt.x, pt.y, hwnd, None) }.0;
    if cmd == 0 {
        return Ok(false);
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
    Ok(true)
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
    GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, HMENU, SW_SHOWNORMAL, SetForegroundWindow,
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
}
