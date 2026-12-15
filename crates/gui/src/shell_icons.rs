//! Windows 系统图标。
//!
//! 文件/文件夹图标不再自己画：交给 Shell，取系统为这个扩展名注册的图标。
//! 好处是 DOCX 就是 Office 的 DOCX、HTML 就是浏览器的 HTML、文件夹就是
//! 资源管理器里那个文件夹——用户不用重新学一套图标语言。
//!
//! 非 Windows 平台返回 false，调用方回退到原来的 Lucide。

use std::path::Path;

/// 成功画了系统图标返回 true；没取到返回 false，调用方回退。
#[cfg(windows)]
pub fn paint(
    painter: &egui::Painter,
    ctx: &egui::Context,
    path: &Path,
    is_dir: bool,
    rect: egui::Rect,
) -> bool {
    let ppp = ctx.pixels_per_point();
    let px = (rect.width().min(rect.height()) * ppp).round().clamp(16.0, 128.0) as u32;
    let Some(tex) = texture(ctx, path, is_dir, px) else {
        return false;
    };
    painter.image(
        tex.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    true
}

#[cfg(windows)]
pub fn display_name(path: &Path) -> Option<String> {

    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_DISPLAYNAME};

    let w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut info: SHFILEINFOW = unsafe { zeroed() };
    let got = unsafe {
        SHGetFileInfoW(
            w.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME,
        )
    };
    if got == 0 {
        return None;
    }
    let len = info
        .szDisplayName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDisplayName.len());
    let s = String::from_utf16_lossy(&info.szDisplayName[..len]);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(not(windows))]
pub fn display_name(_path: &Path) -> Option<String> {
    None
}

#[cfg(not(windows))]
pub fn paint(
    _painter: &egui::Painter,
    _ctx: &egui::Context,
    _path: &Path,
    _is_dir: bool,
    _rect: egui::Rect,
) -> bool {
    false
}

/// 图标纹理缓存：文件/目录的系统图标和 Shell 命名空间位置的图标共用一份。
#[cfg(windows)]
fn cached_texture(
    ctx: &egui::Context,
    key: String,
    px: u32,
    load: impl FnOnce() -> Option<egui::ColorImage>,
) -> Option<egui::TextureHandle> {
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};

    type Key = (String, u32);
    const CACHE_MAX: usize = 384;

    struct IconCache {
        map: HashMap<Key, egui::TextureHandle>,
        order: VecDeque<Key>,
    }

    impl IconCache {
        fn get(&mut self, key: &Key) -> Option<egui::TextureHandle> {
            let tex = self.map.get(key).cloned()?;
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.clone());
            Some(tex)
        }

        fn insert(&mut self, key: Key, tex: egui::TextureHandle) {
            while self.map.len() >= CACHE_MAX {
                let Some(old) = self.order.pop_front() else {
                    break;
                };
                self.map.remove(&old);
            }
            self.map.insert(key.clone(), tex);
            self.order.push_back(key);
        }
    }

    thread_local! {
        static CACHE: RefCell<IconCache> = RefCell::new(IconCache {
            map: HashMap::new(),
            order: VecDeque::new(),
        });
    }

    if let Some(tex) = CACHE.with(|c| c.borrow_mut().get(&(key.clone(), px))) {
        return Some(tex);
    }
    let img = load()?;
    let tex = ctx.load_texture(
        format!("shell/{key}/{px}"),
        img,
        egui::TextureOptions::LINEAR,
    );
    CACHE.with(|c| c.borrow_mut().insert((key, px), tex.clone()));
    Some(tex)
}

#[cfg(windows)]
fn texture(
    ctx: &egui::Context,
    path: &Path,
    is_dir: bool,
    px: u32,
) -> Option<egui::TextureHandle> {
    // 普通文件按扩展名共享图标；只有 .exe / .lnk 这类
    // 每个文件自带图标的类型才按完整路径缓存。
    // 目录按路径（可能有自定义图标），并用 LRU 限制总量。
    let key = if is_dir {
        format!("dir:{}", path.to_string_lossy().to_lowercase())
    } else {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if matches!(
            ext.as_str(),
            "exe" | "lnk" | "ico" | "msi" | "url" | "appref-ms" | "cpl" | "scr"
        ) {
            format!("file:{}", path.to_string_lossy().to_lowercase())
        } else {
            format!("ext:{ext}")
        }
    };
    cached_texture(ctx, key, px, || load_image(path, is_dir, px))
}

/// 用 Shell 命名空间路径（`shell:::{GUID}`）画系统图标。
/// 主文件夹、图库、此电脑这类没有文件系统路径的位置，也要用系统给的图标。
#[cfg(windows)]
pub fn paint_shell(
    painter: &egui::Painter,
    ctx: &egui::Context,
    shell_path: &str,
    rect: egui::Rect,
) -> bool {
    let ppp = ctx.pixels_per_point();
    let px = (rect.width().min(rect.height()) * ppp).round().clamp(16.0, 128.0) as u32;
    let Some(tex) = cached_texture(
        ctx,
        format!("shell:{}", shell_path.to_lowercase()),
        px,
        || {
            let index = shell_icon_index(shell_path)?;
            let hicon = list_icon(index, px);
            if hicon.is_null() {
                return None;
            }
            icon_to_image(hicon, px)
        },
    ) else {
        return false;
    };
    painter.image(
        tex.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    true
}

#[cfg(not(windows))]
pub fn paint_shell(
    _painter: &egui::Painter,
    _ctx: &egui::Context,
    _shell_path: &str,
    _rect: egui::Rect,
) -> bool {
    false
}

/// 这个 Shell 命名空间位置在当前系统上存在吗？
/// Win10 没有「主文件夹」「图库」，解析不出 PIDL，这里就返回 false。
pub fn shell_path_ok(shell_path: &str) -> bool {
    #[cfg(windows)]
    {
        shell_icon_index(shell_path).is_some()
    }
    #[cfg(not(windows))]
    {
        let _ = shell_path;
        false
    }
}
/// 系统 image list 里取图标，按目标尺寸选最接近的一档（和资源管理器一样）。
#[cfg(windows)]
fn list_icon(index: i32, px: u32) -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    use std::ffi::c_void;
    use windows_sys::Win32::UI::Controls::{ImageList_GetIcon, ILD_TRANSPARENT};
    use windows_sys::Win32::UI::Shell::{
        SHGetImageList, SHIL_EXTRALARGE, SHIL_JUMBO, SHIL_LARGE, SHIL_SMALL,
    };
    const IID_IIMAGELIST: windows_sys::core::GUID =
        windows_sys::core::GUID::from_u128(0x46eb5926_582e_4017_9fdf_e8998daa0950);
    let shil = if px <= 20 {
        SHIL_SMALL
    } else if px <= 40 {
        SHIL_LARGE
    } else if px <= 64 {
        SHIL_EXTRALARGE
    } else {
        SHIL_JUMBO
    };
    let mut himl: *mut c_void = std::ptr::null_mut();
    let hr = unsafe { SHGetImageList(shil as i32, &IID_IIMAGELIST, &mut himl) };
    if hr < 0 || himl.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { ImageList_GetIcon(himl as isize, index, ILD_TRANSPARENT) }
}

/// 把 `shell:::{GUID}` 这种命名空间路径解析成 PIDL，再取它的系统图标索引。
#[cfg(windows)]
fn shell_icon_index(shell_path: &str) -> Option<i32> {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{
        SHGetFileInfoW, SHParseDisplayName, SHFILEINFOW, SHGFI_PIDL, SHGFI_SYSICONINDEX,
    };
    let w: Vec<u16> = shell_path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    let hr = unsafe {
        SHParseDisplayName(
            w.as_ptr(),
            std::ptr::null_mut(),
            &mut pidl,
            0,
            std::ptr::null_mut(),
        )
    };
    if hr < 0 || pidl.is_null() {
        return None;
    }
    let mut info: SHFILEINFOW = unsafe { zeroed() };
    let got = unsafe {
        SHGetFileInfoW(
            pidl as *const u16,
            0,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_SYSICONINDEX,
        )
    };
    unsafe { CoTaskMemFree(pidl as *const std::ffi::c_void) };
    if got != 0 {
        Some(info.iIcon)
    } else {
        None
    }
}
#[cfg(windows)]
fn load_image(path: &Path, is_dir: bool, px: u32) -> Option<egui::ColorImage> {
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::Once;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    };
    use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Shell::{
        SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SMALLICON,
        SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::HICON;

    static COM: Once = Once::new();
    COM.call_once(|| unsafe {
        let _ = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED as u32);
    });

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn file_attrs(is_dir: bool) -> u32 {
        if is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_NORMAL
        }
    }

    fn icon_index(path: &Path, is_dir: bool) -> Option<i32> {
        let mut info: SHFILEINFOW = unsafe { zeroed() };
        let w = wide(path);
        let got = unsafe {
            SHGetFileInfoW(
                w.as_ptr(),
                file_attrs(is_dir),
                &mut info,
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_SYSICONINDEX,
            )
        };
        if got != 0 {
            return Some(info.iIcon);
        }
        let fake = path
            .file_name()
            .map(Path::new)
            .unwrap_or_else(|| Path::new("file"));
        let w = wide(fake);
        let got = unsafe {
            SHGetFileInfoW(
                w.as_ptr(),
                file_attrs(is_dir),
                &mut info,
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
            )
        };
        if got != 0 {
            Some(info.iIcon)
        } else {
            None
        }
    }


    /// 旧的 32×32 路径，JUMBO 不可用时的后备。仍然是系统图标。
    fn small_icon(path: &Path, is_dir: bool, px: u32) -> HICON {
        let mut info: SHFILEINFOW = unsafe { zeroed() };
        let size = if px > 24 {
            SHGFI_LARGEICON
        } else {
            SHGFI_SMALLICON
        };
        let w = wide(path);
        let got = unsafe {
            SHGetFileInfoW(
                w.as_ptr(),
                file_attrs(is_dir),
                &mut info,
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | size,
            )
        };
        if got != 0 && !info.hIcon.is_null() {
            return info.hIcon;
        }
        let fake = path
            .file_name()
            .map(Path::new)
            .unwrap_or_else(|| Path::new("file"));
        let w = wide(fake);
        let got = unsafe {
            SHGetFileInfoW(
                w.as_ptr(),
                file_attrs(is_dir),
                &mut info,
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | size | SHGFI_USEFILEATTRIBUTES,
            )
        };
        if got != 0 && !info.hIcon.is_null() {
            info.hIcon
        } else {
            std::ptr::null_mut()
        }
    }

    let hicon = match icon_index(path, is_dir) {
        Some(index) => {
            let h = list_icon(index, px);
            if h.is_null() {
                small_icon(path, is_dir, px)
            } else {
                h
            }
        }
        None => small_icon(path, is_dir, px),
    };
    if hicon.is_null() {
        return None;
    }
    icon_to_image(hicon, px)
}

/// HICON -> egui 图像。调用后 hicon 会被销毁。
#[cfg(windows)]
fn icon_to_image(
    hicon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    px: u32,
) -> Option<egui::ColorImage> {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, DrawIconEx, DI_NORMAL};

    let mut bmi: BITMAPINFO = unsafe { zeroed() };
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: px as i32,
        biHeight: -(px as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..unsafe { zeroed() }
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hdc: HDC = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
    let hbm: HBITMAP = unsafe {
        CreateDIBSection(
            hdc,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        )
    };
    if hdc.is_null() || hbm.is_null() || bits.is_null() {
        unsafe {
            DestroyIcon(hicon);
            if !hbm.is_null() {
                DeleteObject(hbm as HGDIOBJ);
            }
            if !hdc.is_null() {
                DeleteDC(hdc);
            }
        }
        return None;
    }
    let old = unsafe { SelectObject(hdc, hbm as HGDIOBJ) };
    unsafe {
        DrawIconEx(
            hdc,
            0,
            0,
            hicon,
            px as i32,
            px as i32,
            0,
            std::ptr::null_mut(),
            DI_NORMAL,
        );
    }
    // 必须在 DeleteObject 之前把 DIB 像素拷出来。
    let len = (px * px * 4) as usize;
    let mut px_data = unsafe { std::slice::from_raw_parts(bits as *const u8, len) }.to_vec();
    unsafe {
        SelectObject(hdc, old);
        DeleteObject(hbm as HGDIOBJ);
        DeleteDC(hdc);
        DestroyIcon(hicon);
    }
    // BGRA -> RGBA
    for c in px_data.chunks_exact_mut(4) {
        c.swap(0, 2);
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [px as usize, px as usize],
        &px_data,
    ))
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn system_icons_load_for_common_types() {
        let d = std::env::temp_dir().join(format!("skyarc-shell-icons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let dir = d.join("folder");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.txt", "a.docx", "a.html", "a.png", "a.pdf", "a.zip"] {
            std::fs::write(d.join(name), b"x").unwrap();
        }
        for (path, is_dir) in [
            (d.join("a.txt"), false),
            (d.join("a.docx"), false),
            (d.join("a.html"), false),
            (d.join("a.png"), false),
            (d.join("a.pdf"), false),
            (d.join("a.zip"), false),
            (dir.clone(), true),
        ] {
            let img = load_image(&path, is_dir, 32)
                .unwrap_or_else(|| panic!("没取到系统图标：{}", path.display()));
            assert!(img.pixels.iter().any(|p| p.a() > 0), "图标全透明：{}", path.display());
            assert!(
                img.pixels.iter().any(|p| p.a() > 0 && (p.r() > 0 || p.g() > 0 || p.b() > 0)),
                "图标是全黑：{}",
                path.display()
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}