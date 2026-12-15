//! Windows 资源管理器原生右键菜单。
//!
//! 文件关联、7-Zip、Git、OneDrive、发送到、属性这些项目由 Shell 决定，
//! 自己画一份永远追不上系统，所以这里直接弹原生 `IContextMenu`。
//!
//! 只有两件事我们自己做：
//!
//! 1. **粘贴**：文件系统文件夹的 `IContextMenu` 不带粘贴（那是资源管理器
//!    视图自己加的），补一条走应用内的复制引擎，才有进度和撤销。
//! 2. **新建**：Shell 的 New 处理器依赖资源管理器自己的视图/浏览器站点，
//!    在第三方宿主里初始化后只会渲染出一个「(空)」。所以按注册表里
//!    `ShellNew` 模板自己建子菜单——数据源和资源管理器是同一份。
//!
//! 弹菜单期间还必须装 `WH_MSGFILTER` 钩子，把菜单消息转给
//! `IContextMenu2/3`，否则「发送到」这类延迟填充的子菜单也是空的。

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MenuAction {
    /// 没选、取消，或菜单没弹出来。
    None,
    /// 选了应用自己的「粘贴」。
    Paste,
    /// 选了应用自己的「打开」。
    Open,
    /// 选了某个原生命令，Shell 已经执行；调用方只需刷新。
    Shell,
    /// 新建成功，返回新条目的文件名：调用方选中它并直接进入改名，
    /// 和资源管理器新建完就让你敲名字是一样的。
    Created(String),
}

#[cfg(not(windows))]
pub fn show(
    _paths: &[std::path::PathBuf],
    _background: bool,
    _can_paste: bool,
    _en: bool,
) -> Result<MenuAction, String> {
    Ok(MenuAction::None)
}

/// Shell 菜单项的 id 从 1 开始，最多到 0x7fff。应用自己的命令放在这之外。
#[cfg(windows)]
const PASTE_CMD: u32 = 0xd000;
#[cfg(windows)]
const OPEN_CMD: u32 = 0xd001;
/// 新建菜单项：0xe000 起，最多 64 项。
#[cfg(windows)]
const NEW_CMD_BASE: u32 = 0xe000;

#[cfg(windows)]
pub fn show(
    paths: &[std::path::PathBuf],
    background: bool,
    can_paste: bool,
    en: bool,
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

    let added_paste = if background {
        add_paste_item(hmenu, can_paste)?
    } else {
        false
    };
    // 只有真没有默认关联（Windows 指向 OpenWith.exe）时才补自己的「打开」。
    let added_open = if background || !crate::platform::needs_open_with(path) {
        false
    } else {
        add_open_item(hmenu)?
    };
    // 「新建」：删掉 Shell 那个空壳，换成按 ShellNew 模板生成的子菜单。
    let new_items = if background {
        add_new_menu(hmenu, en)?
    } else {
        Vec::new()
    };
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    if count <= 0 {
        return Ok(MenuAction::None);
    }

    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.map_err(|e| format!("取鼠标位置失败：{e}"))?;
    let flags = TPM_RETURNCMD.0 | TPM_LEFTALIGN.0 | TPM_TOPALIGN.0 | TPM_RIGHTBUTTON.0;
    unsafe { let _ = SetForegroundWindow(hwnd); }
    // 钩子只活到菜单关闭；Drop 一定摘掉。
    let forward = MenuMsgForwarder::install(&ctx);
    let cmd = unsafe { TrackPopupMenuEx(hmenu, flags, pt.x, pt.y, hwnd, None) }.0;
    drop(forward);
    if !hwnd.0.is_null() {
        // 菜单关掉后补一条空消息，避免焦点还挂在已消失的菜单上。
        unsafe { let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)); }
    }
    if cmd == 0 {
        return Ok(MenuAction::None);
    }
    if added_paste && cmd as u32 == PASTE_CMD {
        return Ok(MenuAction::Paste);
    }
    if added_open && cmd as u32 == OPEN_CMD {
        return Ok(MenuAction::Open);
    }
    let new_idx = cmd as u32;
    if new_idx >= NEW_CMD_BASE && (new_idx - NEW_CMD_BASE) < new_items.len() as u32 {
        let t = &new_items[(new_idx - NEW_CMD_BASE) as usize];
        return create_new_item(path, t, en);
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

// ───────────────────────────── 新建 ─────────────────────────────

/// 一个 `ShellNew` 模板。
#[cfg(windows)]
#[derive(Clone)]
struct NewTemplate {
    /// 菜单上显示的名字（已按系统语言本地化）。
    label: String,
    /// 扩展名，含点；文件夹为空。
    ext: String,
    kind: NewKind,
}

#[cfg(windows)]
#[derive(Clone)]
enum NewKind {
    Dir,
    /// 空文件。
    Empty,
    /// 从 ShellNew 模板文件复制。
    Copy(std::path::PathBuf),
    /// 跑注册表里的命令（比如联系人）。参数里的 `%1` 换成新文件路径。
    Command(String),
}

/// 读出「新建」子菜单的全部条目。结果按语言缓存一次：注册表模板不会每秒钟变。
#[cfg(windows)]
fn new_templates(en: bool) -> &'static [NewTemplate] {
    static ZH: std::sync::OnceLock<Vec<NewTemplate>> = std::sync::OnceLock::new();
    static EN: std::sync::OnceLock<Vec<NewTemplate>> = std::sync::OnceLock::new();
    let cell = if en { &EN } else { &ZH };
    cell.get_or_init(|| enumerate_new_templates(en))
}

#[cfg(windows)]
fn enumerate_new_templates(en: bool) -> Vec<NewTemplate> {
    let mut out: Vec<NewTemplate> = Vec::new();

    // 「文件夹」永远排第一：资源管理器如此，而且哪怕注册表被精简过也得有。
    let folder_label = reg_open(HKEY_CLASSES_ROOT, "Folder\\ShellNew")
        .and_then(|h| {
            let v = reg_sz(h, "MenuText")
                .or_else(|| reg_sz(h, "ItemName"))
                .and_then(|s| indirect(&s));
            unsafe { let _ = RegCloseKey(h); }
            v
        })
        .unwrap_or_else(|| if en { "Folder".into() } else { "文件夹".into() });
    out.push(NewTemplate { label: folder_label, ext: String::new(), kind: NewKind::Dir });

    let mut idx = 0u32;
    let mut added = 0usize;
    loop {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                HKEY_CLASSES_ROOT,
                idx,
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if rc.is_err() {
            break;
        }
        idx += 1;
        if idx > 20000 {
            break;
        }
        let key = String::from_utf16_lossy(&name[..len as usize]);
        if key.eq_ignore_ascii_case("Folder") {
            continue;
        }
        let Some(sn) = reg_open(HKEY_CLASSES_ROOT, &format!("{key}\\ShellNew")) else {
            continue;
        };
        let command = reg_sz(sn, "command");
        let file_name = reg_sz(sn, "FileName");
        let handler = reg_sz(sn, "Handler");
        let is_dir = reg_sz(sn, "Directory").is_some() || reg_open(sn, "Config").is_some();
        let null_file = reg_value(sn, "NullFile").is_some();
        let menu_text = reg_sz(sn, "MenuText").and_then(|s| indirect(&s));
        let item_name = reg_sz(sn, "ItemName").and_then(|s| indirect(&s));
        unsafe { let _ = RegCloseKey(sn); }
        // 只给 CLSID 的模板（快捷方式、库）走的是私有接口，这里跳过而不是建个坏文件。
        if handler.is_some() && command.is_none() {
            continue;
        }
        let ext = if key.starts_with('.') {
            key.clone()
        } else if key == "*" {
            String::new()
        } else {
            reg_default_str(&key, "DefaultExtension").unwrap_or_default()
        };
        let label = menu_text
            .or(item_name)
            .or_else(|| class_label(&ext, &key))
            .unwrap_or_else(|| if ext.is_empty() { key.clone() } else { ext.clone() });
        let label = label.trim().to_string();
        if label.is_empty() {
            continue;
        }
        let kind = if is_dir {
            NewKind::Dir
        } else if let Some(c) = command {
            // 命令指向的程序没了（比如精简系统删了 Windows Mail），
            // 这种模板点了只会弹错，干脆不列出来。
            if !command_program_exists(&c) {
                continue;
            }
            NewKind::Command(c)
        } else if let Some(f) = file_name {
            let src = template_file(&f);
            if !src.exists() {
                continue;
            }
            NewKind::Copy(src)
        } else if null_file {
            NewKind::Empty
        } else {
            NewKind::Empty
        };
        if out.iter().any(|t| t.label == label && t.ext == ext) {
            continue;
        }
        out.push(NewTemplate { label, ext, kind });
        added += 1;
        if added >= 48 {
            break;
        }
    }

    // 精简过的系统经常缺 .txt 的 ShellNew；资源管理器在新系统上是有「文本文档」的，
    // 这里补一个兜底，免得「新建」里只剩一个文件夹。
    if !out.iter().any(|t| t.ext.eq_ignore_ascii_case(".txt")) {
        out.push(NewTemplate {
            label: if en { "Text Document".into() } else { "文本文档".into() },
            ext: ".txt".into(),
            kind: NewKind::Empty,
        });
    }

    out[1..].sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    out
}

/// 从 `"C:\\Program Files\\...\\Wab.exe" /CreateContact "%1"` 里取出程序路径并确认它还在。
#[cfg(windows)]
fn command_program_exists(cmd: &str) -> bool {
    let cmd = cmd.trim();
    let exe = if let Some(rest) = cmd.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        cmd.split_whitespace().next().unwrap_or("")
    };
    if exe.is_empty() {
        return false;
    }
    let exe = expand_env(exe);
    let p = std::path::Path::new(&exe);
    if p.is_absolute() {
        p.is_file()
    } else {
        // 只给了程序名：交给系统解析，不替它判死刑。
        true
    }
}

/// `%SystemRoot%\ShellNew\xxx` 这种相对模板变成绝对路径。
#[cfg(windows)]
fn template_file(name: &str) -> std::path::PathBuf {
    let p = std::path::PathBuf::from(name);
    if p.is_absolute() {
        return p;
    }
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::PathBuf::from(root).join("ShellNew").join(name)
}

#[cfg(windows)]
fn indirect(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if !s.starts_with('@') {
        return Some(s.to_string());
    }
    let w: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 512];
    unsafe { SHLoadIndirectString(PCWSTR(w.as_ptr()), &mut buf, None) }.ok()?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let out = String::from_utf16_lossy(&buf[..end]);
    if out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

/// 文件类型的本地化名字：`HKCR\.txt` -> ProgID -> `HKCR\<ProgID>` 的默认值。
#[cfg(windows)]
fn class_label(ext: &str, key: &str) -> Option<String> {
    if !ext.is_empty() {
        if let Some(progid) = reg_default_str(ext, "") {
            if let Some(label) = reg_default_str(&progid, "").and_then(|s| indirect(&s)) {
                return Some(label);
            }
        }
    }
    reg_default_str(key, "").and_then(|s| indirect(&s))
}

/// 把某项插进菜单：先删掉 Shell 给的空壳「新建」，再在原位置放我们的子菜单。
#[cfg(windows)]
fn add_new_menu(hmenu: HMENU, en: bool) -> Result<Vec<NewTemplate>, String> {
    let templates = new_templates(en).to_vec();
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    let mut native_pos = None;
    for i in 0..count.max(0) as u32 {
        if let Some(text) = item_text(hmenu, i) {
            let t = text.replace('&', "").to_lowercase();
            if t.contains("新建") || t == "new" || t.starts_with("new ") || t == "new(w)" {
                native_pos = Some(i);
                break;
            }
        }
    }
    if let Some(p) = native_pos {
        unsafe { let _ = DeleteMenu(hmenu, p, MF_BYPOSITION); }
    }

    let sub = unsafe { CreatePopupMenu() }.map_err(|e| format!("创建新建菜单失败：{e}"))?;
    for (i, t) in templates.iter().enumerate() {
        let text: Vec<u16> = format!("{}\0", t.label).encode_utf16().collect();
        unsafe {
            InsertMenuW(
                sub,
                i as u32,
                MF_BYPOSITION | MF_STRING,
                (NEW_CMD_BASE as usize) + i,
                PCWSTR(text.as_ptr()),
            )
        }
        .map_err(|e| format!("插入新建项失败：{e}"))?;
    }
    let title: Vec<u16> = if en {
        "New(&W)\0".encode_utf16().collect()
    } else {
        "新建(&W)\0".encode_utf16().collect()
    };
    let at = native_pos.unwrap_or_else(|| 1.min(count.max(0) as u32));
    unsafe {
        InsertMenuW(
            hmenu,
            at,
            MF_BYPOSITION | MF_POPUP,
            sub.0 as usize,
            PCWSTR(title.as_ptr()),
        )
    }
    .map_err(|e| format!("插入新建菜单失败：{e}"))?;
    Ok(templates)
}

/// 真正建文件/文件夹。重名就按资源管理器那样加「 (2)」。
#[cfg(windows)]
fn create_new_item(dir: &std::path::Path, t: &NewTemplate, en: bool) -> Result<MenuAction, String> {
    let is_dir = matches!(t.kind, NewKind::Dir);
    let base = if is_dir {
        if en { "New folder".to_string() } else { "新建文件夹".to_string() }
    } else {
        format!("{}{}{}", if en { "New " } else { "新建" }, t.label, t.ext)
    };
    let target = unique_path(dir, &base, if is_dir { "" } else { &t.ext });
    let res = match &t.kind {
        NewKind::Dir => std::fs::create_dir(&target),
        NewKind::Empty => std::fs::File::create(&target).map(|_| ()),
        NewKind::Copy(src) => std::fs::copy(src, &target).map(|_| ()),
        NewKind::Command(cmd) => {
            let line = fill_command(cmd, &target);
            spawn_detached(&line)?;
            return Ok(MenuAction::Shell);
        }
    };
    res.map_err(|e| format!("新建失败：{e}"))?;
    let name = target
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(MenuAction::Created(name))
}

#[cfg(windows)]
fn unique_path(dir: &std::path::Path, base: &str, ext: &str) -> std::path::PathBuf {
    let mut name = base.to_string();
    let mut n = 2;
    loop {
        let candidate = dir.join(&name);
        if !candidate.exists() {
            return candidate;
        }
        name = if ext.is_empty() || !base.ends_with(ext) {
            let stem = base.strip_suffix(ext).unwrap_or(base);
            format!("{stem} ({n}){ext}")
        } else {
            format!("{base} ({n})")
        };
        n += 1;
        if n > 999 {
            return dir.join(&name);
        }
    }
}

#[cfg(windows)]
fn fill_command(cmd: &str, path: &std::path::Path) -> String {
    let quoted = format!("\"{}\"", path.display());
    if cmd.contains("%1") {
        cmd.replace("%1", &quoted)
    } else {
        format!("{cmd} {quoted}")
    }
}

#[cfg(windows)]
fn spawn_detached(line: &str) -> Result<(), String> {
    let mut buf: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
    let mut si = STARTUPINFOW::default();
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            None,
            Some(PWSTR(buf.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        )
        .map_err(|e| format!("启动命令失败：{e}"))?;
        let _ = CloseHandle(pi.hProcess);
        let _ = CloseHandle(pi.hThread);
    }
    Ok(())
}

// ─────────────────────── 菜单消息转发 ───────────────────────

/// 弹菜单期间把菜单消息转给 Shell。
///
/// `WH_MSGFILTER` 的回调是 `extern "system"`，抓不了闭包变量，
/// 所以当前正在用的 `IContextMenu2/3` 存在线程局部里。
#[cfg(windows)]
struct MenuHost {
    cm3: Option<IContextMenu3>,
    cm2: Option<IContextMenu2>,
}

#[cfg(windows)]
impl MenuHost {
    /// 把一条菜单消息交给 Shell 处理；Shell 说不认识就返回 `None`。
    fn forward(&self, msg: &MSG) -> Option<LRESULT> {
        match msg.message {
            WM_INITMENUPOPUP | WM_MEASUREITEM | WM_DRAWITEM | WM_MENUCHAR => {}
            _ => return None,
        }
        let mut result = LRESULT(0);
        if let Some(cm3) = &self.cm3 {
            if unsafe {
                cm3.HandleMenuMsg2(msg.message, msg.wParam, msg.lParam, Some(&mut result))
            }
            .is_ok()
            {
                return Some(result);
            }
        }
        if let Some(cm2) = &self.cm2 {
            if unsafe { cm2.HandleMenuMsg(msg.message, msg.wParam, msg.lParam) }.is_ok() {
                return Some(result);
            }
        }
        None
    }
}

#[cfg(windows)]
thread_local! {
    static MENU_HOST: std::cell::RefCell<Option<MenuHost>> = const { std::cell::RefCell::new(None) };
}

#[cfg(windows)]
unsafe extern "system" fn menu_msg_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == MSGF_MENU as i32 {
        let msg = unsafe { &*(lparam.0 as *const MSG) };
        // try_borrow：Shell 在 HandleMenuMsg2 里理论上能再触发菜单消息，
        // 真重入就交给下一个钩子，绝不 panic。
        let hit = MENU_HOST.with(|slot| {
            let Ok(slot) = slot.try_borrow() else {
                return None;
            };
            slot.as_ref()?.forward(msg)
        });
        if let Some(r) = hit {
            return r;
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(windows)]
struct MenuMsgForwarder {
    hook: HHOOK,
}

#[cfg(windows)]
impl MenuMsgForwarder {
    fn install(ctx: &IContextMenu) -> Option<Self> {
        let cm3 = ctx.cast::<IContextMenu3>().ok();
        let cm2 = if cm3.is_some() {
            None
        } else {
            ctx.cast::<IContextMenu2>().ok()
        };
        if cm3.is_none() && cm2.is_none() {
            return None;
        }
        MENU_HOST.with(|slot| *slot.borrow_mut() = Some(MenuHost { cm3, cm2 }));
        // 只钩当前线程：菜单就是这条线程弹的，跨线程钩子又慢又容易被沙箱拦。
        let hook = unsafe {
            SetWindowsHookExW(WH_MSGFILTER, Some(menu_msg_hook), None, GetCurrentThreadId())
        };
        match hook {
            Ok(hook) => Some(Self { hook }),
            Err(_) => {
                MENU_HOST.with(|slot| *slot.borrow_mut() = None);
                None
            }
        }
    }
}

#[cfg(windows)]
impl Drop for MenuMsgForwarder {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.hook);
        }
        MENU_HOST.with(|slot| *slot.borrow_mut() = None);
    }
}

// ───────────────────────── 注册表小工具 ─────────────────────────

#[cfg(windows)]
fn reg_open(root: HKEY, sub: &str) -> Option<HKEY> {
    let w: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
    let mut h = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, KEY_READ, &mut h) };
    if rc.is_ok() && !h.0.is_null() {
        Some(h)
    } else {
        None
    }
}

#[cfg(windows)]
fn reg_value(h: HKEY, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
    let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ty = REG_VALUE_TYPE(0);
    let mut len = 0u32;
    let rc = unsafe {
        RegQueryValueExW(h, PCWSTR(w.as_ptr()), None, Some(&mut ty), None, Some(&mut len))
    };
    if rc.is_err() {
        return None;
    }
    let mut buf = vec![0u8; len.max(2) as usize];
    let mut len2 = len;
    let rc = unsafe {
        RegQueryValueExW(
            h,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut len2),
        )
    };
    if rc.is_err() {
        return None;
    }
    buf.truncate(len2 as usize);
    Some((ty, buf))
}

#[cfg(windows)]
fn reg_sz(h: HKEY, name: &str) -> Option<String> {
    let (ty, bytes) = reg_value(h, name)?;
    if ty != REG_SZ && ty != REG_EXPAND_SZ {
        return None;
    }
    let u: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let end = u.iter().position(|&c| c == 0).unwrap_or(u.len());
    Some(expand_env(&String::from_utf16_lossy(&u[..end])))
}

#[cfg(windows)]
fn reg_default_str(sub: &str, _unused: &str) -> Option<String> {
    let h = reg_open(HKEY_CLASSES_ROOT, sub)?;
    let v = reg_sz(h, "");
    unsafe { let _ = RegCloseKey(h); }
    v.filter(|s| !s.trim().is_empty())
}

#[cfg(windows)]
fn expand_env(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        match tail.find('%') {
            Some(end) => {
                let var = &tail[..end];
                match std::env::var(var) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(var);
                        out.push('%');
                    }
                }
                rest = &tail[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

// ───────────────────────── 菜单杂项 ─────────────────────────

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
fn item_text(hmenu: HMENU, pos: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    let n = unsafe { GetMenuStringW(hmenu, pos, Some(&mut buf), MF_BYPOSITION) };
    if n <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..n as usize]))
}

#[cfg(windows)]
fn menu_has_paste(hmenu: HMENU) -> bool {
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    for i in 0..count.max(0) as u32 {
        if let Some(text) = item_text(hmenu, i) {
            let text = text.replace('&', "").to_lowercase();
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
    context_menu_for_hwnd(path, background, app_hwnd())
}

#[cfg(windows)]
fn context_menu_for_hwnd(
    path: &std::path::Path,
    background: bool,
    hwnd: HWND,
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
            if let Ok(ctx) = unsafe { folder.CreateViewObject::<IContextMenu>(hwnd) } {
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
use windows::core::{BOOL, Interface, PCSTR, PCWSTR, PWSTR};
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, WPARAM};
#[cfg(windows)]
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, IBindCtx, COINIT_APARTMENTTHREADED};
#[cfg(windows)]
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CLASSES_ROOT, KEY_READ,
    REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentThreadId, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
};
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    BHID_SFObject, BHID_SFUIObject, CMINVOKECOMMANDINFO, CMF_NORMAL, IContextMenu, IContextMenu2,
    IContextMenu3, IShellFolder, IShellItem, SHCreateItemFromParsingName, SHLoadIndirectString,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreatePopupMenu, DeleteMenu, DestroyMenu, EnumWindows, GetCursorPos,
    GetForegroundWindow, GetMenuItemCount, GetMenuStringW, GetWindowTextLengthW,
    GetWindowThreadProcessId, InsertMenuW, IsWindowVisible, MF_BYPOSITION, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MSG, MSGF_MENU, PostMessageW, SetForegroundWindow,
    SetWindowsHookExW, TrackPopupMenuEx, UnhookWindowsHookEx, HMENU, HHOOK, SW_SHOWNORMAL,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, WH_MSGFILTER, WM_DRAWITEM,
    WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL,
};

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "skynet-files-shell-menu-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn find_item(hmenu: HMENU, needle: &str) -> Option<u32> {
        let count = unsafe { GetMenuItemCount(Some(hmenu)) };
        let needle = needle.to_lowercase();
        (0..count.max(0) as u32).find(|&i| {
            item_text(hmenu, i)
                .map(|t| t.replace('&', "").to_lowercase().contains(&needle))
                .unwrap_or(false)
        })
    }

    /// 弹菜单期间必须挂上菜单消息钩子，否则「发送到」这类延迟子菜单是空的。
    #[test]
    fn menu_message_forwarder_installs() {
        let dir = temp_dir("fwd");
        let _com = ComInit::new();
        let ctx = context_menu_for(&dir, true).expect("背景菜单");
        let fwd = MenuMsgForwarder::install(&ctx);
        assert!(fwd.is_some(), "IContextMenu2/3 消息转发没装上");
        drop(fwd);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_context_menu_is_populated() {
        let dir = temp_dir("basic");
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

    /// 0.7.12 的线上 bug：右键「新建」点开是空的。
    #[test]
    fn background_menu_has_working_new_submenu() {
        let dir = temp_dir("new");
        let _com = ComInit::new();
        let ctx = context_menu_for(&dir, true).expect("取文件夹背景菜单");
        let hmenu = unsafe { CreatePopupMenu() }.expect("创建菜单");
        let _menu = MenuGuard(hmenu);
        let hr = unsafe { ctx.QueryContextMenu(hmenu, 0, 1, 0x7fff, CMF_NORMAL) };
        assert!(hr.0 >= 0, "QueryContextMenu 失败：{hr:?}");

        let templates = add_new_menu(hmenu, false).expect("构建新建菜单");
        assert!(!templates.is_empty(), "没有可用的新建模板");
        assert!(
            matches!(templates[0].kind, NewKind::Dir),
            "第一项必须是文件夹"
        );

        let new_count = (0..unsafe { GetMenuItemCount(Some(hmenu)) }.max(0) as u32)
            .filter(|&i| {
                item_text(hmenu, i)
                    .map(|t| t.replace('&', "").contains("新建"))
                    .unwrap_or(false)
            })
            .count();
        assert_eq!(new_count, 1, "「新建」应该只有一项（原生空壳必须被替换掉）");
        let pos = find_item(hmenu, "新建").expect("菜单里没有「新建」");
        let sub = unsafe { windows::Win32::UI::WindowsAndMessaging::GetSubMenu(hmenu, pos as i32) };
        assert!(!sub.0.is_null(), "「新建」没有子菜单");
        let n = unsafe { GetMenuItemCount(Some(sub)) };
        assert_eq!(n as usize, templates.len(), "子菜单项数和模板数不一致");
        assert!(n > 0, "「新建」子菜单是空的");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_items_get_unique_names() {
        let dir = temp_dir("unique");
        let tpl = NewTemplate {
            label: "文件夹".into(),
            ext: String::new(),
            kind: NewKind::Dir,
        };
        match create_new_item(&dir, &tpl, false).unwrap() {
            MenuAction::Created(name) => assert_eq!(name, "新建文件夹"),
            other => panic!("unexpected {other:?}"),
        }
        match create_new_item(&dir, &tpl, false).unwrap() {
            MenuAction::Created(name) => assert_eq!(name, "新建文件夹 (2)"),
            other => panic!("unexpected {other:?}"),
        }
        assert!(dir.join("新建文件夹").is_dir());
        assert!(dir.join("新建文件夹 (2)").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_menu_ids_are_unique_per_template() {
        let list = new_templates(false);
        assert!(list.len() < 64, "模板数量超过了 id 区间的容量");
        let uniq: std::collections::HashSet<_> =
            list.iter().map(|t| (t.label.clone(), t.ext.clone())).collect();
        assert_eq!(uniq.len(), list.len(), "新建菜单里有重复项");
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
        let dir = temp_dir("paste");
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