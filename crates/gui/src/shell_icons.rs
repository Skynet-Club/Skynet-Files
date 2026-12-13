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
    let px = (rect.width().min(rect.height()) * ppp).round().clamp(16.0, 64.0) as u32;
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

#[cfg(windows)]
fn texture(
    ctx: &egui::Context,
    path: &Path,
    is_dir: bool,
    px: u32,
) -> Option<egui::TextureHandle> {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static CACHE: RefCell<HashMap<(String, bool, u32), egui::TextureHandle>> =
            RefCell::new(HashMap::new());
    }

    let key = if is_dir {
        path.to_string_lossy().to_lowercase()
    } else {
        path.extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "<none>".into())
    };
    if let Some(tex) = CACHE.with(|c| c.borrow().get(&(key.clone(), is_dir, px)).cloned()) {
        return Some(tex);
    }

    let img = load_image(path, is_dir, px)?;
    let tex = ctx.load_texture(
        format!("shell/{key}/{px}"),
        img,
        egui::TextureOptions::LINEAR,
    );
    CACHE.with(|c| {
        c.borrow_mut().insert((key, is_dir, px), tex.clone());
    });
    Some(tex)
}

#[cfg(windows)]
fn load_image(path: &Path, is_dir: bool, px: u32) -> Option<egui::ColorImage> {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::Once;


    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    };
    use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Shell::{
        SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SMALLICON,
        SHGFI_USEFILEATTRIBUTES,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, DrawIconEx, DI_NORMAL, HICON,
    };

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

    fn query(path: &Path, is_dir: bool, px: u32) -> HICON {
        let mut info: SHFILEINFOW = unsafe { zeroed() };
        let flags = SHGFI_ICON | if px > 24 { SHGFI_LARGEICON } else { SHGFI_SMALLICON };
        let w = wide(path);
        let attrs = if is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_NORMAL
        };
        let got = unsafe {
            SHGetFileInfoW(
                w.as_ptr(),
                attrs,
                &mut info,
                size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };
        if got != 0 && !info.hIcon.is_null() {
            return info.hIcon;
        }
        // 文件已不存在时，用扩展名 + USEFILEATTRIBUTES 让 Shell 按关联给图标。
        let fake = path
            .file_name()
            .map(Path::new)
            .unwrap_or_else(|| Path::new("file"));
        let w = wide(fake);
        let got = unsafe {
            SHGetFileInfoW(
                w.as_ptr(),
                attrs,
                &mut info,
                size_of::<SHFILEINFOW>() as u32,
                flags | SHGFI_USEFILEATTRIBUTES,
            )
        };
        if got != 0 && !info.hIcon.is_null() {
            info.hIcon
        } else {
            std::ptr::null_mut()
        }
    }

    let hicon = query(path, is_dir, px);
    if hicon.is_null() {
        return None;
    }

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
        for name in ["a.docx", "a.html", "a.png", "a.pdf", "a.zip"] {
            std::fs::write(d.join(name), b"x").unwrap();
        }
        for (path, is_dir) in [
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
