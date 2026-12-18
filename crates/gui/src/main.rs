// Windows 上必须声明 GUI 子系统，否则双击 exe 会先弹一个黑色控制台窗口，
// 关掉它才退出程序。release 才加：debug 时留着控制台方便看 eprintln。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! 天网·文件管理器 —— 界面。
//!
//! 风格与天网机库 / 天网哨兵同一套：自绘标题栏 34px（CHROME 底）、工具栏（DOCK 底）、
//! 定宽列、手画图标与窗口按钮、SEP 细描边、字号 10.5 / 12 / 12.5 / 13.5。
//! 这三个工具的并排看着应该像一家人，而不是三个风格。
//!
//! 布局规格（涛哥定的）：
//!
//! ```text
//! ┌ 标题栏 34 ─────────────────────────────────────────────────┐
//! │ [图标] 天网·文件管理器 · Skynet.Club               —  □  ×        │
//! ├ 工具栏 44 ─────────────────────────────────────────────────┤
//! │ 复制 剪切 粘贴 │ 删除 新建目录 终端 路径 │ 显示: □隐藏 □系统 │
//! │                □个人 □软件包 □最近                          │
//! ├────────────────────────────┬───────────────────────────────┤
//! │ .. [地址]                  │ .. [地址]                     │
//! │  名称  大小  修改          │  名称  大小  修改             │
//! ├ 底部 30 ────────────────────────────────────────────────────┤
//! │ 名称 · 类型 · 大小 · 修改 · 来源 · 读过 N 次（谁）· 改过 N 次 │
//! └─────────────────────────────────────────────────────────────┘
//! ```
//!
//! 五条纪律：
//! 1. 两个窗格是对等的浏览器，各有地址栏与选中项；键盘作用于激活窗格，Tab 切换。
//! 2. 记账在底部一行，与大小、类型同字号——它是属性，不是一栏。
//! 3. 颜色只分来源（系统/个人/软件包），由勾选决定开不开；不勾就是全白。
//! 4. 所有写操作都要能失败得体面：失败就明说，绝不静默吞掉。
//! 5. 界面上不出现「账本」「事件」「哈希链」这类内部词。

mod bg;

/// 单实例：Windows 上用命名互斥量。已经有实例在跑就把它的窗口叫出来，自己直接退出，
/// 不再起第二个同类进程。
#[cfg(windows)]
mod single_instance {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject,
    };

    const MUTEX_NAME: &str = "Local\\SkynetFiles.SingleInstance";
    const SHOW_EVENT: &str = "Local\\SkynetFiles.ShowWindow";

    /// 第二个实例已经请求过「把窗口亮出来」，界面下一帧消费。
    pub static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 拿到单实例锁返回 true；已有实例在跑返回 false（并已经叫它显示窗口）。
    pub fn acquire() -> bool {
        acquire_named(MUTEX_NAME, SHOW_EVENT)
    }

    pub fn acquire_named(mutex: &str, event: &str) -> bool {
        let name = wide(mutex);
        let h = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
        if h.is_null() {
            // 互斥量都建不出来（极少见）：不拦着用户用，最坏情况只是允许多开。
            return true;
        }
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already {
            // 通知已经在跑的那个实例：把窗口亮出来、抢到前台。
            let ev_name = wide(event);
            let ev = unsafe { CreateEventW(std::ptr::null(), 0, 0, ev_name.as_ptr()) };
            if !ev.is_null() {
                unsafe {
                    SetEvent(ev);
                    CloseHandle(ev);
                }
            }
            unsafe { CloseHandle(h) };
            return false;
        }
        // 成功拿到锁：句柄要活到进程结束，这里故意不关。
        true
    }

    /// 起一条守候线程：第二个实例 SetEvent 之后，叫醒界面（哪怕窗口正缩在托盘里）。
    pub fn watch(ctx: egui::Context) {
        let ev_name = wide(SHOW_EVENT);
        let ev = unsafe { CreateEventW(std::ptr::null(), 0, 0, ev_name.as_ptr()) };
        if ev.is_null() {
            return;
        }
        // HANDLE 是指针，不能直接进线程闭包；转成 usize 传进去。
        let ev_addr = ev as usize;
        std::thread::spawn(move || loop {
            let r = unsafe { WaitForSingleObject(ev_addr as _, u32::MAX) };
            if r != WAIT_OBJECT_0 {
                break;
            }
            SHOW_REQUESTED.store(true, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }
}mod platform;
mod shell_icons;
mod shell_menu;
mod svg_icons;
mod term;
mod tray;
mod theme;
mod thumbs;
mod transfer;

use std::path::{Path, PathBuf};
use std::time::Instant;

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, RichText, Sense, Stroke, StrokeKind,
    Ui, pos2, vec2,
};

use thumbs::{ThumbState, Thumbs};

const ROW_H: f32 = 26.0;
const COL_SIZE: f32 = 76.0;
const COL_TIME: f32 = 92.0;
const NAME_INDENT: f32 = 26.0;
const TITLE_H: f32 = 34.0;
/// 工具栏高度必须固定成整数：内容算出来的高度带小数时，它下面的那条缝会落在
/// 半像素上，被抗锯齿糊成 2px——比标杆（标题栏下面那 1px）粗。
const TOOLS_H: f32 = 44.0;
const FOOT_H: f32 = 30.0;

// ——————————————————————————— 来源分类 ———————————————————————————

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Origin {
    System,
    Personal,
    Software,
}

impl Origin {
    fn color(self) -> Color32 {
        match self {
            Origin::System => theme::WARN,
            Origin::Personal => theme::OK,
            Origin::Software => theme::ACCENT,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Origin::System => "系统",
            Origin::Personal => "个人",
            Origin::Software => "软件包",
        }
    }
}

/// 按路径判断来源。
///
/// 启发式，不是真相：/opt 下既可能是包管理器装的，也可能是你手动解压的。
///
/// **主目录一律不猜**。以前这里对 `/home/*` 返回「个人」，界面就把用户名写上——
/// 路径只能可靠说明「这是系统/软件包目录」；是不是用户亲手建的，路径答不出来。
/// 真正可靠要查 dpkg -S / rpm -qf / flatpak 清单，但那要对每个文件起进程，
/// 一个目录几百个文件就会卡住界面。先用路径规则，把局限写在这里而不是藏着。
#[cfg(windows)]
fn classify_windows(path: &Path) -> Origin {
    let raw = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    let eq_under = |prefix: &str| {
        let p = prefix.trim_end_matches('\\').to_ascii_lowercase();
        raw == p || raw.starts_with(&(p + "\\"))
    };
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    let pf86 = std::env::var("ProgramFiles(x86)")
        .unwrap_or_else(|_| "C:\\Program Files (x86)".into());
    let pd = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());

    // 非系统盘上的常见安装目录：D:\\Programs、D:\\Program Files 等。
    // 只认根目录下的这一层，避免把用户自己的 \\Projects\\Programs 误判成软件。
    let drive_root_install = {
        let mut parts = raw.splitn(3, '\\');
        let drive = parts.next().unwrap_or("");
        let first = parts.next().unwrap_or("");
        drive.len() == 2
            && drive.ends_with(':')
            && matches!(
                first,
                "programs" | "program files" | "program files (x86)" | "apps" | "applications" | "software"
            )
    };
    if drive_root_install {
        return Origin::Software;
    }
    let software = [
        pf.as_str(),
        pf86.as_str(),
        &format!("{local}\\Programs"),
        &format!("{local}\\Microsoft\\WindowsApps"),
    ];
    for p in software {
        if !p.is_empty() && eq_under(p) {
            return Origin::Software;
        }
    }
    let system = [
        sys_root.as_str(),
        pd.as_str(),
        &format!("{drive}\\$Recycle.Bin"),
        &format!("{drive}\\System Volume Information"),
        &format!("{drive}\\Recovery"),
        &format!("{drive}\\PerfLogs"),
        &format!("{drive}\\Boot"),
        &format!("{drive}\\EFI"),
    ];
    for p in system {
        if !p.is_empty() && eq_under(p) {
            return Origin::System;
        }
    }
    Origin::Personal
}
#[allow(unreachable_code)]
fn classify(path: &Path) -> Origin {
    #[cfg(windows)]
    {
        return classify_windows(path);
    }
    // 用 Path::starts_with 而不是字符串前缀：后者是字节比较，
    // `/boot` 会匹配上 `/bootlog`，`/var` 会匹配上 `/varnish`。
    // 路径比较必须按组件走。
    //
    // 旧列表漏了 /bin /lib /lib64 /sbin /usr /tmp /media /mnt /lost+found，
    // 于是根目录下这些目录全被归成「个人」——涛哥看到的「/ 下基本都是系统
    // 文件夹，可黄色没出来」就是这一条。
    const SOFTWARE: &[&str] = &[
        "/usr/bin",
        "/usr/sbin",
        "/usr/lib",
        "/usr/lib64",
        "/usr/share",
        "/usr/include",
        "/usr/local",
        "/usr/libexec",
        "/snap",
        "/var/lib/flatpak",
        "/var/lib/snapd",
        "/opt",
    ];
    const SYSTEM: &[&str] = &[
        "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32",
        "/etc", "/boot", "/root", "/var", "/sys", "/proc", "/dev", "/run", "/srv",
        "/tmp", "/media", "/mnt", "/lost+found", "/swapfile", "/snap",
    ];
    for s in SOFTWARE {
        if path.starts_with(s) {
            return Origin::Software;
        }
    }
    for s in SYSTEM {
        if path.starts_with(s) {
            return Origin::System;
        }
    }
    // 主目录：算「个人文件」，但**不声称是谁创建的**。
    //
    // 「个人」这个标签说的是「它在一个个人目录里」，是路径能支撑的事实；
    // 「谁创建的」路径答不出来，那是账本的问题。
    Origin::Personal
}

// ——————————————————————————— 数据 ———————————————————————————

/// 一步可以撤回去的原子操作。
///
/// 只收「确定能还原」的：搬走的搬回来、新建的删掉。
/// 覆盖收不进来——它发生时原内容已经没了，除非事先备份。
/// 所以产品里根本不做覆盖（同名自动加「副本」），这一条才不会成为窟窿。
enum UndoStep {
    /// 移动的撤销：把 `now` 搬回 `was`。
    MoveBack { was: PathBuf, now: PathBuf },
    /// 复制 / 新建目录的撤销：删掉当时创建出来的那个东西。
    Remove(PathBuf),
}

/// 一次操作（可能包含多个文件）的完整撤销记录。
struct UndoOp {
    /// 给 tooltip 用：「撤销：移动 2 项」。
    label: String,
    steps: Vec<UndoStep>,
}

/// 正在拖的东西。
///
/// 只记「哪些路径」和「从哪个窗格拖出来的」——落点靠释放时的鼠标位置判断，
/// 不预存目标，因为目标可能在拖的过程中变（鼠标移过别的窗格）。
struct Drag {
    paths: Vec<PathBuf>,
    from: usize,
}

struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    is_link: bool,
    size: u64,
    modified: Option<std::time::SystemTime>,
    /// 文件类型（按扩展名）。构造目录列表时算一次，不每帧重算。
    origin: Origin,
    hidden: bool,
}

struct Pane {
    cwd: PathBuf,
    input: String,
    entries: Vec<Entry>,
    /// 上次扫描这个目录时被权限拒绝了（读不了）。空目录里要说清原因，不能只留白。
    denied: bool,
    /// 光标：我在看哪一行。键盘移动、右键、双击都作用于它。
    cursor: Option<usize>,
    /// 标记：我要对哪些文件下手。空 = 没专门标记，操作就作用于光标那一个。
    ///
    /// 为什么和光标分开（Total Commander 系的核心范式）：
    /// 光标是「位置」，标记是「选择」。合成一个字段，就只能操作单个文件，
    /// 双面板立刻退化成「带缩略图的目录浏览器」——批量删除、跨目录收集、
    /// 一次拖十个文件全都无从谈起。
    ///
    /// 用 BTreeSet 不是 HashSet：批量操作按行序执行，顺序可预测。
    /// 同名冲突时谁先到、撤销时谁先回，才不会每次不一样。
    marks: std::collections::BTreeSet<usize>,
    id: &'static str,
    /// 地址栏上一帧有没有焦点。边框颜色要在绘制之前定，而焦点是绘制之后才知道的，
    /// 所以用上一帧的状态——差一帧肉眼看不出来（哨兵的外链图标也是这么做的）。
    addr_focus: bool,
    /// 刚按 F4 / Ctrl+L 进地址栏：第一帧把整段路径选中（和资源管理器一样，直接敲就替换）。
    addr_fresh: bool,
    /// 刚按 Ctrl+D：这一帧强制展开地址栏下拉（写进 memory，之后点外部/Esc/选中项照常关闭）。
    addr_drop_open: bool,
    /// 浏览器式的历史：走过的目录按顺序记下来，前进/后退就是移动游标。
    /// 这是每个窗格各自独立的，跟另一个窗格无关。
    history: Vec<PathBuf>,
    hist_pos: usize,
    /// 每个窗格各自的视图。左边看缩略图、右边看列表是很正常的用法，
    /// 一个全局开关会把另一边也改掉。
    view: ViewMode,
    /// 正在框选：起点 / 当前点（内容坐标）。空 = 没在框。
    ///
    /// 放在窗格里而不是 App 上，是因为每个窗格各框各的——
    /// 左边框着的时候右边还在正常浏览。
    marquee: Option<(egui::Pos2, egui::Pos2)>,
    /// 排序键：名称 / 大小 / 修改时间。目录始终在文件前面。
    sort: SortKey,
    sort_desc: bool,
    /// 测试用：上一帧每个条目在屏幕上的矩形，测试据此点得准。
    #[cfg(test)]
    test_rects: Vec<(usize, egui::Rect)>,
}

impl Pane {
    fn new(cwd: PathBuf, id: &'static str) -> Self {
        let input = cwd.to_string_lossy().into_owned();
        let hist0 = cwd.clone();
        Self {
            cwd,
            input,
            entries: Vec::new(),
            denied: false,
            cursor: None,
            marks: std::collections::BTreeSet::new(),
            id,
            addr_focus: false,
            addr_fresh: false,
            addr_drop_open: false,
            history: vec![hist0],
            hist_pos: 0,
            view: ViewMode::Grid,
            marquee: None,
            sort: SortKey::Name,
            sort_desc: false,
            #[cfg(test)]
            test_rects: Vec::new(),
        }
    }
    /// 按当前排序键重排。目录始终在文件前面，
    /// 和资源管理器一致；同值时按名称。
    fn sort_entries(&mut self) {
        let key = self.sort;
        let desc = self.sort_desc;
        self.entries.sort_by(|a, b| {
            let dir = b.is_dir.cmp(&a.is_dir);
            if dir != std::cmp::Ordering::Equal {
                return dir;
            }
            let ord = match key {
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::Size => a
                    .size
                    .cmp(&b.size)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
                SortKey::Modified => a
                    .modified
                    .cmp(&b.modified)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            };
            if desc {
                ord.reverse()
            } else {
                ord
            }
        });
    }

    /// 记一条历史。走新路径时，把游标后面的「未来」截掉——
    /// 跟浏览器一样：后退两次再点一个新目录，原来的「前进」就没了。
    fn push_hist(&mut self, p: PathBuf) {
        self.history.truncate(self.hist_pos + 1);
        if self.history.last() != Some(&p) {
            self.history.push(p);
        }
        self.hist_pos = self.history.len().saturating_sub(1);
    }

    fn can_back(&self) -> bool {
        self.hist_pos > 0
    }

    fn can_fwd(&self) -> bool {
        self.hist_pos + 1 < self.history.len()
    }

    /// 这次要动的文件。有标记就动标记的，没标记就动光标那一个。
    ///
    /// 判据统一放在这里，不要让每个操作自己判断「该用 marks 还是 cursor」——
    /// 那样迟早有一处忘了，于是删除删一个、复制复制十个。
    fn targets(&self) -> Vec<PathBuf> {
        if !self.marks.is_empty() {
            self.marks
                .iter()
                .filter_map(|&i| self.entries.get(i))
                .map(|e| e.path.clone())
                .collect()
        } else {
            self.cursor
                .and_then(|i| self.entries.get(i))
                .map(|e| vec![e.path.clone()])
                .unwrap_or_default()
        }
    }

    /// 有没有东西可操作（光标或标记）。
    fn has_target(&self) -> bool {
        !self.marks.is_empty()
            || self
                .cursor
                .and_then(|i| self.entries.get(i))
                .is_some()
    }

    /// 点了某一行的第 i 项，带修饰键。
    ///
    /// 语义照 OFM 的老约定，别自己发明：
    ///   单击   → 光标移过去，清空标记（「我就看这一个」）
    ///   Ctrl   → 光标移过去，这一项标记取反（「这一个加上/拿掉」）
    ///   Shift  → 从光标到这一项整段标记（「这一段都要」）
    /// 只借 `cursor` 和 `marks` 两个字段，不借整个 Pane。
    ///
    /// 写成 `&mut self` 编译不过：调用点在遍历 `pane.entries` 的循环里，
    /// 那一行的 `&pane.entries[i]` 一直活着（要拿名字、类型、大小去画），
    /// 整个 Pane 的可变借用就撞上了。字段级借用是 Rust 明明白白允许的，
    /// 只要不写成方法——这就是为什么它是个关联函数。
    fn click_select(
        cursor: &mut Option<usize>,
        marks: &mut std::collections::BTreeSet<usize>,
        i: usize,
        mods: egui::Modifiers,
    ) {
        if mods.shift {
            // 起点是光标；没有光标就当从这一项开始
            let from = cursor.unwrap_or(i);
            let (lo, hi) = if from <= i { (from, i) } else { (i, from) };
            for k in lo..=hi {
                marks.insert(k);
            }
            *cursor = Some(i);
        } else if mods.command || mods.ctrl {
            if !marks.remove(&i) {
                marks.insert(i);
            }
            *cursor = Some(i);
        } else {
            marks.clear();
            *cursor = Some(i);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    List,
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Size,
    Modified,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Zh,
    En,
}

impl Lang {
    fn toggle(self) -> Self {
        match self {
            Lang::Zh => Lang::En,
            Lang::En => Lang::Zh,
        }
    }

    fn t<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Lang::Zh => zh,
            Lang::En => en,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Lang::Zh => "天网·文件管理器 · Skynet.Club",
            Lang::En => "Skynet Files · Skynet.Club",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Lang::Zh => "zh",
            Lang::En => "en",
        }
    }

    fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("en") {
            Lang::En
        } else {
            Lang::Zh
        }
    }
}

struct ShortcutItem {
    keys: &'static str,
    zh: &'static str,
    en: &'static str,
}

struct ShortcutGroup {
    zh: &'static str,
    en: &'static str,
    items: &'static [ShortcutItem],
}

static SHORTCUT_GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        zh: "文件操作",
        en: "Files",
        items: &[
            ShortcutItem { keys: "Ctrl+C", zh: "复制", en: "Copy" },
            ShortcutItem { keys: "Ctrl+X", zh: "剪切", en: "Cut" },
            ShortcutItem { keys: "Ctrl+V", zh: "粘贴", en: "Paste" },
            ShortcutItem { keys: "Ctrl+A", zh: "全选", en: "Select all" },
            ShortcutItem { keys: "Ctrl+Z", zh: "撤销", en: "Undo" },
            ShortcutItem { keys: "Delete", zh: "移入回收站", en: "Move to Recycle Bin" },
            ShortcutItem { keys: "Shift+Delete", zh: "永久删除", en: "Delete permanently" },
            ShortcutItem { keys: "F2", zh: "重命名", en: "Rename" },
            ShortcutItem { keys: "Ctrl+Shift+N", zh: "新建文件夹", en: "New folder" },
            ShortcutItem { keys: "Alt+Enter", zh: "属性", en: "Properties" },
        ],
    },
    ShortcutGroup {
        zh: "导航",
        en: "Navigation",
        items: &[
            ShortcutItem { keys: "Enter", zh: "打开 / 进入目录", en: "Open / enter folder" },
            ShortcutItem { keys: "Backspace / Alt+↑", zh: "上一级", en: "Up one level" },
            ShortcutItem { keys: "Alt+← / Alt+→", zh: "后退 / 前进", en: "Back / forward" },
            ShortcutItem { keys: "F4", zh: "聚焦地址栏", en: "Focus address bar" },
            ShortcutItem { keys: "Ctrl+L / Alt+D", zh: "编辑地址栏", en: "Edit address bar" },
            ShortcutItem { keys: "Ctrl+D", zh: "下拉地址栏", en: "Drop down address bar" },
            ShortcutItem { keys: "Home / End", zh: "第一项 / 最后一项", en: "First / last item" },
            ShortcutItem { keys: "PageUp / PageDown", zh: "翻页", en: "Page up / down" },
            ShortcutItem { keys: "A-Z", zh: "直接输入字母跳到匹配项", en: "Type to jump to a name" },
        ],
    },
    ShortcutGroup {
        zh: "视图",
        en: "View",
        items: &[
            ShortcutItem { keys: "F5 / Ctrl+R", zh: "刷新", en: "Refresh" },
            ShortcutItem { keys: "F6", zh: "切换窗格", en: "Switch pane" },
            ShortcutItem { keys: "F11", zh: "全屏", en: "Fullscreen" },
            ShortcutItem { keys: "F1", zh: "快捷键帮助", en: "Shortcut help" },
            ShortcutItem { keys: "点击列头", zh: "按名称 / 大小 / 修改时间排序", en: "Click a column header to sort" },
        ],
    },
    ShortcutGroup {
        zh: "窗格搬运",
        en: "Pane transfer",
        items: &[
            ShortcutItem { keys: "Ctrl+F5", zh: "复制到下一栏", en: "Copy to next pane" },
            ShortcutItem { keys: "Ctrl+F6", zh: "移动到下一栏", en: "Move to next pane" },
        ],
    },
    ShortcutGroup {
        zh: "终端",
        en: "Terminal",
        items: &[
            ShortcutItem { keys: "Ctrl+`", zh: "内嵌终端", en: "Embedded terminal" },
            ShortcutItem { keys: "Ctrl+Shift+T", zh: "管理员终端", en: "Administrator terminal" },
        ],
    },
];


#[derive(Clone, Copy, PartialEq, Eq)]
struct Filters {
    show_hidden: bool,
    tint_system: bool,
    tint_personal: bool,
    tint_software: bool,
    only_recent: bool,
}

/// 三种路径来源着色**默认全开**。
///
/// 曾经是 `#[derive(Default)]`（全是 false），于是每次启动文件名一律灰白——
/// 用户看着一整屏灰文件问「为什么没有颜色」。
/// 着色是这个产品回答「这文件从哪来」的唯一手段，默认关着等于默认关掉主功能；
/// 想关的人点一下就是了，想开的人得先知道那里有四个开关。
///
/// 隐藏文件和「只看 24 小时」仍然默认关：那是筛选（会少显示东西），
/// 和着色（只改颜色、不藏内容）不是一类。
impl Default for Filters {
    fn default() -> Self {
        Self {
            show_hidden: false,
            tint_system: true,
            tint_personal: true,
            tint_software: true,
            only_recent: false,
        }
    }
}

/// 显示几栏。
///
/// 1/2/3 = 单栏 / 左右 / 左中右。
/// 窗格本身固定四个，`Layout` 只决定显示前几个、摆在哪儿——
/// 这样从两栏切到三栏时，已经打开的目录不会丢。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PaneLayout {
    One,
    Two,
    Three,
}

impl PaneLayout {
    fn as_str(self) -> &'static str {
        match self {
            PaneLayout::One => "one",
            PaneLayout::Two => "two",
            PaneLayout::Three => "three",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "one" => PaneLayout::One,
            "two" => PaneLayout::Two,
            "three" => PaneLayout::Three,
            _ => return None,
        })
    }

    fn count(self) -> usize {
        match self {
            PaneLayout::One => 1,
            PaneLayout::Two => 2,
            PaneLayout::Three => 3,
        }
    }
}

/// 文件剪贴板。与系统剪贴板无关——系统剪贴板装不下「剪切」这件事。
struct Clip {
    paths: Vec<PathBuf>,
    cut: bool,
}

/// 行内重命名状态。
struct Renaming {
    side: usize,
    idx: usize,
    text: String,
    /// 刚进入改名：第一帧要把文件名主干选中（和资源管理器一样，直接敲字替换）。
    fresh: bool,
}

/// 权限对话框。
struct PermDialog {
    path: PathBuf,
    mode: u32,
    owner: String,
    group: String,
}

/// 过滤结果的失效判据：搜索词 + 三个筛选开关。
/// 任何一样变了，缓存就作废。
#[derive(Clone, PartialEq)]
struct VisKey {
    query: String,
    hidden: bool,
    recent: bool,
    sort: SortKey,
    sort_desc: bool,
    /// 目录内容版本号。换目录、刷新、搬完文件都会 +1——
    /// 只比条目数不行：从一个目录换到另一个「恰好也是 47 项」的目录，
    /// 搜索词又没变，缓存会给出上一个目录的结果。
    ver: u64,
}

/// 右键点在空白处（而不是某个文件上）。用一个哨兵下标表示，
/// 免得为「文件夹菜单」再造一个几乎一样的结构。
const CTX_BLANK: usize = usize::MAX;


struct App {
    /// 固定四个窗格，`layout` 决定显示前几个。
    ///
    /// 不做「按需创建」：切栏时目录、历史、视图模式都还在原位，
    /// 从三栏切回两栏再切回来，刚才看的目录不会变成主目录。
    panes: [Pane; 4],
    layout: PaneLayout,
    active: usize,
    filters: Filters,
    /// 模糊搜索词。空 = 不过滤。作用于两个窗格（工具栏是通栏的，语义就该是全局）。
    query: String,
    /// 资源管理器式 type-ahead：连续敲字母跳到匹配的文件。
    type_ahead: String,
    type_ahead_at: std::time::Instant,
    lang: Lang,
    /// 快捷键帮助弹窗。
    shortcuts_open: bool,
    /// 搬运遇到权限拒绝时，提醒是否以管理员身份重启。
    elevate_prompt: bool,
    /// 内嵌终端。None = 从没开过；Some 但 open=false = 收起来了，pty 还活着。
    term: Option<term::Term>,
    /// 第二个终端（2 窗模式）。None = 单窗。
    ///
    /// 为什么是两个独立 pty 而不是在一个终端里分屏：分屏要靠 tmux，
    /// 那是让用户先学一个工具才能用我们的功能。两个 pty 各起各的 shell，
    /// 各自 cd 到各自的地方，谁退出都不影响对方。
    term2: Option<term::Term>,
    /// 有活干的时候点了关闭：先问一句，而不是直接退。
    confirm_close: bool,
    /// QA：帧计数
    qa_frames: u64,
    /// QA：SKYARC_TRAY_HIDE 只跑一次
    qa_hid: bool,
    /// 托盘建成了没有。
    ///
    /// **这个值决定「点关闭」去哪里**：建成 → 收进托盘；没建成 → 正常关闭。
    /// 没建成就藏窗口是绝对不能做的——藏了又没有托盘，用户只能去任务管理器
    /// 杀进程，那比直接退出糟得多。
    tray_ok: bool,
    /// 用户选的 shell。None = 按平台默认（Unix 用 $SHELL，Windows 用 cmd）。
    ///
    /// 为什么要给界面入口：自动探测再准也有猜错的时候（一台机器装了三个
    /// PowerShell、或者 shell 在非常规位置）。让人自己选，比让他去设环境变量现实。
    term_shell: Option<String>,
    /// 终端起不来时的原因。`term` 是 None 但它有值时，
    /// 面板照常出现、里面写清楚为什么——否则用户按 Ctrl+` 什么都看不见，
    /// 只能得出「这个功能没做」。
    term_err: Option<String>,
    /// 2 窗时左栏占的宽度比例（0.15~0.85）。
    term_split: f32,
    /// 终端面板这一帧占的矩形。用来在所有 panel 画完之后补顶边那条线。
    term_rect: Option<egui::Rect>,
    thumbs: Thumbs,
    /// 第一道竖线位置（0.15~0.85）。两栏就是它；三栏是左边那道的右界。
    split: f32,
    /// 三栏时第二道竖线的位置。
    split2: f32,
    /// 标题栏那个应用图标。第一次画的时候才解码，失败就不画。
    icon_tex: Option<egui::TextureHandle>,
    /// 程序启动时刻。用来挡掉窗口刚出现那几帧的假拖动事件——
    /// 实测过一次：启动瞬间 egui 送来一对 start/release，把右窗的
    /// favicon.png 直接搬到了左窗。用户什么都没做。
    started_at: std::time::Instant,
    /// Lucide 图标的纹理缓存。第一次画某个尺寸时才光栅化，之后直接复用。
    icons: svg_icons::Icons,
    /// 后台搬运。复制/移动都在工作线程上跑，界面不冻。
    tx: transfer::Tx,
    /// 后台目录扫描 / 删除 / 撤销。
    bg: bg::Bg,
    /// 每个窗格的目录扫描代号：旧扫描回来时直接丢掉。
    scan_gen: [u64; 4],
    /// 这次搬运完成后要不要清空剪贴板（剪切成功才清）。
    pending_cut_clear: bool,
    /// 首帧已经画完了吗。窗口一出现就置真，然后补做那些「不着急但费时」的事。
    booted: bool,
    /// 过滤结果缓存：每栏一份。
    ///
    /// 每帧遍历全部条目只为算出「哪些可见」，而搜索词和筛选开关不动的时候
    /// 这个结果根本不会变。实测 5 万个文件时这一项占掉 27ms 里的绝大部分
    /// （37 fps，滚动明显发涩）；1 万以内察觉不到。
    ///
    /// 用 Arc 而不是 Vec：命中缓存时只加一次引用计数，不用把几万个下标
    /// 再挪一遍——否则「优化」本身就变成新的开销。
    vis_cache: [Option<(VisKey, std::sync::Arc<Vec<usize>>)>; 4],
    /// 目录内容每变一次 +1，用来让过滤缓存失效
    entries_ver: u64,
    /// 上一帧看到的窗口内部尺寸，关的时候要存下来
    win_size: egui::Vec2,
    /// 上次写出去的界面状态。一样就不重写——每帧写盘会把磁盘吵醒。
    last_state: String,
    /// 上次写状态的时间，节流用
    state_at: std::time::Instant,
    /// 撤销栈。只往上压，不做重做——重做要维护两条栈和游标，
    /// 在文件系统上还容易和外部改动打架，不值得。
    undo: std::collections::VecDeque<UndoOp>,
    /// 正在拖的文件。None = 没在拖。
    drag: Option<Drag>,
    /// 两个窗格当前占的矩形，用来判断拖拽落在哪一边。
    pane_rects: Vec<egui::Rect>,
    /// 上一帧 Skynet.Club 是不是被悬停着。
    /// 颜色必须在绘制前定，而悬停结果绘制后才有——用上一帧的状态决定这一帧的颜色，
    /// 差一帧肉眼看不出来，比「这帧不改颜色、下帧才亮」的闪烁好。
    link_hot: bool,
    clip: Clip,
    /// 写入系统剪贴板时的序号。剪切搬完后只清自己写的那一份。
    clip_seq: Option<u32>,
    renaming: Option<Renaming>,
    /// 重新扫描后要重新选中的条目（改名之后光标不能丢）。
    pending_select: Option<(usize, PathBuf)>,
    perm: Option<PermDialog>,
    /// 操作结果提示：文字 + 是否出错 + 出现时刻。几秒后自己消失。
    notice: Option<(String, bool, Instant)>,
    shot_path: Option<String>,
    shot_state: ShotState,
    frames: u32,
}

#[derive(PartialEq)]
enum ShotState {
    Idle,
    Requested,
    Done,
}


/// 用户主目录。
///
/// Windows 上是 `%USERPROFILE%`（`C:\Users\skynet`），Unix 上是 `$HOME`。
/// 只认 `$HOME` 的话，Windows 上取不到就退回 `/`——那是个不存在的盘符，
/// 界面一启动就停在一个空目录上。
fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return PathBuf::from(h);
    }
    // 兜底不能写 "/"：Windows 上那是「当前驱动器的根」，
    // 而 %USERPROFILE% 拿不到的机器（服务账户、精简镜像）上
    // 打开一个不存在的盘根，界面上是空目录，看不出错在哪。
    // 按平台给一个一定存在的目录。
    #[cfg(windows)]
    {
        // 用 MAIN_SEPARATOR 拼盘符，不写反斜杠字面量——
        // 这一处被编辑工具的反斜杠转义坑过两次，改成拼字符就不会再错。
        let sep = std::path::MAIN_SEPARATOR;
        // 有 SystemDrive 就用它（几乎总有）；没有就试 C:，再没有就当前目录
        if let Ok(d) = std::env::var("SystemDrive") {
            let p = PathBuf::from(format!("{d}{sep}"));
            if p.is_dir() {
                return p;
            }
        }
        let c = PathBuf::from(format!("C:{sep}"));
        if c.is_dir() {
            return c;
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/")
    }
}

/// 各个盘符。Windows 才有意义；其它平台返回空。
///
/// 靠「A: 到 Z: 逐个试 exists()」而不是查 API：枚举磁盘要调
/// GetLogicalDrives（要额外依赖），而 26 次 stat 在本地盘上不到 1ms。
/// 网络驱动器、U 盘、虚拟光驱都能列出来。
fn drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        // 同样用 MAIN_SEPARATOR 拼，不写反斜杠字面量。
        let sep = std::path::MAIN_SEPARATOR;
        (b'A'..=b'Z')
            .map(|c| PathBuf::from(format!("{}:{sep}", c as char)))
            .filter(|p| p.exists())
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// 这个目录不仅要存在，还要真的能读。
///
/// `Path::is_dir()` 只回答「目录项存在」，ACL 拒绝访问时它仍然返回 true。
/// 启动恢复如果只看 `is_dir()`，就会先恢复到一个无权读取的目录，再在底栏
/// 弹「读目录失败 … 拒绝访问」。用户要的是能用的窗口，不是启动即报错。
fn readable_dir(p: &Path) -> bool {
    p.is_dir() && std::fs::read_dir(p).is_ok()
}

/// 新窗体的默认目录。Windows 与资源管理器一致：左 C、右 D；
/// 没有 D 就退到第一个可用盘。Unix 仍然开在主目录。
fn default_start(side: usize) -> PathBuf {
    #[cfg(windows)]
    {
        let ds = drives();
        if !ds.is_empty() {
            let want = if side % 2 == 0 { 'C' } else { 'D' };
            if let Some(p) = ds.iter().find(|p| {
                p.to_string_lossy()
                    .chars()
                    .next()
                    .map(|c| c.eq_ignore_ascii_case(&want))
                    .unwrap_or(false)
            }) {
                return p.clone();
            }
            return ds[side % ds.len()].clone();
        }
    }
    home()
}

/// 界面状态（布局、各栏目录、分割比例、窗口大小）存在账本旁边。
///
/// 和账本分开两个文件：账本是 append-only 的证据链，不许随便改写；
/// 这份是可覆盖的偏好设置。混在一起的话，改个窗口大小就得动账本。
fn state_path() -> PathBuf {
    data_dir().join("state.json")
}

/// 读回来的界面状态。读不到 / 坏了就当没有——不能让一个坏配置文件
/// 把程序卡在启动。
fn load_state() -> Option<serde_json::Value> {
    let s = std::fs::read_to_string(state_path()).ok()?;
    serde_json::from_str(&s).ok()
}

/// 程序数据目录：界面状态、终端日志放这里。
///
/// 不再有账本目录。这个路径只存可覆盖的偏好和日志。
fn data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(d) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(d).join("skynet-files");
        }
    }
    if let Ok(d) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(d).join("skynet-files");
    }
    if let Some(h) = std::env::var("HOME").ok().or_else(|| std::env::var("USERPROFILE").ok()) {
        return PathBuf::from(h).join(".local/share/skynet-files");
    }
    PathBuf::from("skynet-files")
}

impl App {
    /// 最小可运行状态：不碰托盘、不读 state.json。真正启动和单元测试共用。
    fn base(ctx: &egui::Context, start_left: PathBuf, start_right: PathBuf) -> Self {
        theme::install(ctx);
        let extra_left = default_start(0);
        let extra_right = default_start(1);
        let app = Self {
            panes: [
                Pane::new(start_left, "pane_0"),
                Pane::new(start_right, "pane_1"),
                Pane::new(extra_left, "pane_2"),
                Pane::new(extra_right, "pane_3"),
            ],
            layout: PaneLayout::Two,
            active: 0,
            filters: Filters::default(),
            query: String::new(),
            type_ahead: String::new(),
            type_ahead_at: std::time::Instant::now(),
            lang: Lang::Zh,
            shortcuts_open: false,
            elevate_prompt: false,
            term: None,
            term2: None,
            confirm_close: false,
            qa_hid: false,
            qa_frames: 0,
            tray_ok: false,
            term_shell: None,
            term_err: None,
            term_split: 0.5,
            term_rect: None,
            thumbs: Thumbs::new(),
            split: 0.5,
            split2: 0.66,
            icon_tex: None,
            icons: svg_icons::Icons::new(),
            tx: transfer::Tx::new(),
            bg: bg::Bg::new(),
            scan_gen: [0; 4],
            pending_cut_clear: false,
            booted: false,
            vis_cache: [None, None, None, None],
            entries_ver: 0,
            win_size: egui::vec2(1280.0, 800.0),
            last_state: String::new(),
            state_at: std::time::Instant::now(),
            undo: std::collections::VecDeque::new(),
            started_at: std::time::Instant::now(),
            drag: None,
            pane_rects: Vec::new(),
            link_hot: false,
            clip: Clip {
                paths: Vec::new(),
                cut: false,
            },
            clip_seq: None,
            renaming: None,
            pending_select: None,
            perm: None,
            notice: None,
            shot_path: None,
            shot_state: ShotState::Idle,
            frames: 0,
        };
        app
    }
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install(&cc.egui_ctx);
        // 第二个实例双击时，它 SetEvent 的那个事件由这里接住，转成「把窗口亮出来」。
        #[cfg(windows)]
        single_instance::watch(cc.egui_ctx.clone());
        let start_left = std::env::var("SKYARC_START")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_start(0));
        let start_right = std::env::var("SKYARC_START_RIGHT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_start(1));

        let mut app = Self::base(&cc.egui_ctx, start_left, start_right);
        app.tray_ok = {
            // 把 egui 的 Context 交出去：托盘事件回来时要靠它叫醒主循环
            let ok = tray::init(cc.egui_ctx.clone());
            term::log(&format!("托盘：{}", if ok { "已就绪，点关闭会收进来" } else { "不可用，点关闭按正常退出" }));
            ok
        };
        app.shot_path = std::env::var("SKYARC_SCREENSHOT").ok();
        // 这里只放「窗口出现必须的东西」：两栏的目录列表。
        //
        // 账本**不在这儿读**。它是启动路径上唯一会随数据量增长的一步——
        // 空账本 8 微秒，几十万条就是几百毫秒，而它只影响状态条上
        // 那行小字。为了这行字让窗口晚半秒出现，不值。
        // 挪到首帧画完之后补（见 `boot_rest`）。
        // 先把上次的样子摆回来，再读目录——这样读的就是上次那个目录
        app.restore_state();
        // 但**显式指定的启动目录优先**：SKYARC_START / SKYARC_START_RIGHT
        // 是「我这次就要打开这里」，比「上次的样子」优先级高。
        // 不这么排的话，脚本和 QA 指定的目录会被上次的状态静默覆盖——
        // 表现出来就是「文件搬到了某个我没指定的地方」。
        if let Ok(v) = std::env::var("SKYARC_START") {
            let p = PathBuf::from(v);
            if p.is_dir() {
                app.panes[0].cwd = p.clone();
                app.panes[0].input = p.to_string_lossy().into_owned();
                app.panes[0].history = vec![p];
                app.panes[0].hist_pos = 0;
            }
        }
        if let Ok(v) = std::env::var("SKYARC_START_RIGHT") {
            let p = PathBuf::from(v);
            if p.is_dir() {
                app.panes[1].cwd = p.clone();
                app.panes[1].input = p.to_string_lossy().into_owned();
                app.panes[1].history = vec![p];
                app.panes[1].hist_pos = 0;
            }
        }
        let boot = std::time::Instant::now();
        // 按恢复后的栏数加载：三栏时只加载前三栏，
        // 第三栏会显示成空的（项数 0），看着像目录读失败了
        app.reload();
        if std::env::var("SKYARC_DEBUG_BOOT").is_ok() {
            eprintln!("[boot] 两栏目录 {:?}", boot.elapsed());
        }

        // QA 旋钮：SKYARC_VIEW=grid,list —— 左窗、右窗各自的视图
        if let Ok(v) = std::env::var("SKYARC_VIEW") {
            let mut it = v.split(',');
            if let Some(a) = it.next() {
                app.panes[0].view = match a.trim() {
                    "list" => ViewMode::List,
                    _ => ViewMode::Grid,
                };
            }
            if let Some(b) = it.next() {
                app.panes[1].view = match b.trim() {
                    "list" => ViewMode::List,
                    _ => ViewMode::Grid,
                };
            }
        }
        // QA 旋钮：SKYARC_FILTER=hidden,system,personal,software,recent
        if let Ok(s) = std::env::var("SKYARC_FILTER") {
            for part in s.split(',') {
                match part.trim() {
                    "hidden" => app.filters.show_hidden = true,
                    "system" => app.filters.tint_system = true,
                    "personal" => app.filters.tint_personal = true,
                    "software" => app.filters.tint_software = true,
                    "recent" => app.filters.only_recent = true,
                    _ => {}
                }
            }
        }
        // QA 旋钮：SKYARC_LANG=en / SKYARC_SHORTCUTS=1。
        if let Ok(v) = std::env::var("SKYARC_LANG") {
            app.lang = Lang::from_str(&v);
        }
        if std::env::var("SKYARC_SHORTCUTS").is_ok() {
            app.shortcuts_open = true;
        }
        if std::env::var("SKYARC_ELEVATE").is_ok() {
            app.elevate_prompt = true;
        }
        if std::env::var("SKYARC_RENAME").is_ok() {
            app.load_all_sync();
            if let Some(e) = app.panes[0].entries.first() {
                app.panes[0].cursor = Some(0);
                app.renaming = Some(Renaming {
                    side: 0,
                    idx: 0,
                    text: e.name.clone(),
                    fresh: true,
                });
            }
        }
        if std::env::var("SKYARC_PERM").is_ok() {
            app.load_all_sync();
            app.perm = Some(PermDialog {
                path: app.panes[0].cwd.clone(),
                mode: 0,
                owner: "Windows ACL".into(),
                group: "不使用 rwx".into(),
            });
        }
        // QA 旋钮：SKYARC_TERM=1 启动就开内嵌终端；SKYARC_TERM_CMD="ls" 再敲一条命令。
        // QA 旋钮：SKYARC_CONFIRM_CLOSE=1 直接把「有活干时关窗」那个框摆出来。
        // 它本来只在搬运进行中才出现，而搬运是一瞬间的事，截图流程等不到。
        if std::env::var("SKYARC_CONFIRM_CLOSE").is_ok() {
            app.confirm_close = true;
        }
        if std::env::var("SKYARC_TERM").is_ok() {
            app.toggle_term();
        }
        // QA 旋钮：SKYARC_TERM_2=1 连第二只终端一起开（2 窗模式），
        // SKYARC_TERM_SPLIT=0.35 指定左栏比例——悬停/拖动没法自动化，只能靠这个冻住
        if std::env::var("SKYARC_TERM_2").is_ok() {
            let dir = app.pane_ref(app.active).cwd.clone();
            match term::Term::spawn(&dir, 24, 45) {
                Ok(mut x) => {
                    // 跑到另一个目录，好确认两条面包屑各说各的
                    if let Ok(d) = std::env::var("SKYARC_TERM_2_DIR") {
                        if !d.is_empty() {
                            x.cd(Path::new(&d));
                        }
                    }
                    app.term2 = Some(x);
                }
                Err(_) => {}
            }
        }
        if let Ok(v) = std::env::var("SKYARC_TERM_SPLIT") {
            if let Ok(f) = v.parse::<f32>() {
                app.term_split = f.clamp(0.15, 0.85);
            }
        }
        if let Ok(n) = std::env::var("SKYARC_SELECT") {
            if let Ok(i) = n.parse::<usize>() {
                if i < app.panes[0].entries.len() {
                    app.panes[0].cursor = Some(i);
                }
            }
        }
        // 搜索性能：SKYARC_QUERY=xxx（启动就带上搜索词，测 fuzzy 的成本）
        if let Ok(q) = std::env::var("SKYARC_QUERY") {
            app.query = q;
        }
        // 功能键也得能验：SKYARC_QA_KEY=f5|f6|f8（在启动后按一次）
        if let Ok(k) = std::env::var("SKYARC_QA_KEY") {
            app.panes[0].cursor = Some(0);
            match k.trim().to_ascii_lowercase().as_str() {
                "f5" => app.do_transfer_to_next(transfer::Kind::Copy),
                "f6" => app.do_transfer_to_next(transfer::Kind::Move),
                "f8" => app.do_delete(false),
                _ => {}
            }
        }
        // 框选是鼠标拖出来的，自截图流程里没人拖：SKYARC_MARQUEE="x1,y1,x2,y2"
        if let Ok(spec) = std::env::var("SKYARC_MARQUEE") {
            let v: Vec<f32> = spec
                .split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect();
            if v.len() == 4 {
                app.panes[0].marquee = Some((pos2(v[0], v[1]), pos2(v[2], v[3])));
            }
        }
        // 搬运进度也得能截图：SKYARC_QA_XFER="/某个大文件|目标栏号"
        if let Ok(spec) = std::env::var("SKYARC_QA_XFER") {
            if let Some((src, pane)) = spec.rsplit_once('|') {
                let pi: usize = pane.trim().parse().unwrap_or(1);
                let dest = app.pane_ref(pi).cwd.clone();
                app.transfer(vec![PathBuf::from(src.trim())], &dest, false, pi, transfer::Via::Paste);
            }
        }
        // 布局也得能在截图里验：SKYARC_LAYOUT=1..4
        if let Ok(n) = std::env::var("SKYARC_LAYOUT") {
            app.layout = match n.trim() {
                "1" => PaneLayout::One,
                "3" => {
                    app.split = 1.0 / 3.0;
                    app.split2 = 2.0 / 3.0;
                    PaneLayout::Three
                }
                _ => PaneLayout::Two,
            };
            app.reload();
        }
        // 多选也得能在截图里验：Ctrl+点、Shift+范围都是鼠标活儿，
        // 自截图的流程里没人点。SKYARC_MARKS="0,2,3" 直接把标记摆好。
        if let Ok(spec) = std::env::var("SKYARC_MARKS") {
            for part in spec.split(',') {
                if let Ok(i) = part.trim().parse::<usize>() {
                    if i < app.panes[0].entries.len() {
                        app.panes[0].marks.insert(i);
                    }
                }
            }
        }
        app
    }

    // ———————————————————————— 载入 ————————————————————————

    fn handle_drag(&mut self, ctx: &egui::Context) {
        let Some(d) = self.drag.as_ref() else { return };

        // 小牌子：跟着鼠标，写清楚拖的是什么
        if let Some(p) = ctx.pointer_latest_pos() {
            let label = if d.paths.len() == 1 {
                d.paths[0]
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                format!("{} 项", d.paths.len())
            };
            let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("drag-ghost"));
            let painter = ctx.layer_painter(layer);
            let galley = painter.layout_no_wrap(
                label,
                egui::FontId::proportional(11.5),
                theme::TEXT,
            );
            let pad = vec2(8.0, 4.0);
            let r = egui::Rect::from_min_size(p + vec2(14.0, 10.0), galley.size() + pad * 2.0);
            painter.rect_filled(r, 0.0, theme::CARD);
            painter.rect_stroke(
                r,
                0.0,
                Stroke::new(1.0, theme::FIELD_BORDER),
                StrokeKind::Inside,
            );
            painter.galley(r.min + pad, galley, theme::TEXT);
        }

        // 落点提示：鼠标压在哪一栏，那一栏描一圈。
        // 没有这个提示，用户松手前不知道会落到哪——拖拽最怕的就是"猜"。
        if let Some(p) = ctx.pointer_latest_pos() {
            for (i, r) in self.pane_rects.iter().enumerate() {
                let side = if i == 0 { 0 } else { 1 };
                if side != d.from && r.contains(p) {
                    let layer =
                        egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drag-target"));
                    ctx.layer_painter(layer).rect_stroke(
                        *r,
                        0.0,
                        Stroke::new(1.0, theme::ACCENT),
                        StrokeKind::Inside,
                    );
                }
            }
        }

        if !ctx.input(|i| i.pointer.any_released()) {
            return;
        }
        let pos = ctx.pointer_latest_pos();
        let (paths, from) = (d.paths.clone(), d.from);
        if std::env::var("SKYARC_DEBUG_DRAG").is_ok() {
            eprintln!(
                "[drag] release 在 {:?}，{} 项，从 {:?}",
                pos,
                paths.len(),
                from
            );
        }
        self.drag = None;

        let Some(p) = pos else { return };
        let Some(to) = drop_target(p, &self.pane_rects, from) else {
            // 拖到两个窗格之外：不搬文件，改成把文件放进剪贴板。
            //
            // 这是「拖到微信」的替代路径：winit 没有「把文件拖出应用」的能力
            // （它只实现接收），所以真拖放做不到。但剪贴板里的 text/uri-list
            // 是微信能读的格式——松手后去微信里 Ctrl+V，等于完成同一件事。
            let alive: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
            if alive.is_empty() {
                return;
            }
            match platform::copy_files_to_clipboard(&alive, false) {
                // 单个文件就把名字说出来：用户刚点的是那一个，
                // 「已复制 1 项」回答不了「我复制的是不是它」
                Ok(()) => {
                    self.clip_seq = platform::clipboard_sequence();
                    self.clip = Clip { paths: alive.clone(), cut: false };
                    self.note_ok(clipboard_note(&alive));
                }
                Err(e) => self.note_err(format!("复制到剪贴板失败：{e}")),
            }
            return;
        };

        // 源文件可能已经不在了（拖之前被别的程序删/改了名）。
        // 这种时候什么都不做，别让 mv 报一堆错吓人。
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
        if paths.is_empty() {
            return;
        }
        let dest = self.pane_ref(to).cwd.clone();
        let copy = ctx.input(|i| i.modifiers.ctrl);
        // 交给后台线程：大文件不会把窗口冻住。结果由 drain_transfer 下一帧取回，
        // 撤销也在那时才记——中途按 Ctrl+Z 不该能撤一个还在飞的东西。
        self.transfer(paths, &dest, !copy, to, transfer::Via::Drag);
    }


    fn pane(&mut self, side: usize) -> &mut Pane {
        match side {
            i => &mut self.panes[i],
        }
    }

    fn pane_ref(&self, side: usize) -> &Pane {
        match side {
            i => &self.panes[i],
        }
    }

    /// 刷新所有显示中的窗格。
    /// QA/截图需要「这一帧就有条目」；普通启动走异步，别让大目录卡住首帧。
    fn reload(&mut self) {
        let qa = std::env::var_os("SKYARC_SELECT").is_some()
            || std::env::var_os("SKYARC_MARKS").is_some()
            || std::env::var_os("SKYARC_SCREENSHOT").is_some();
        if qa {
            self.load_all_sync();
        } else {
            self.load_all();
        }
    }

    fn load_all_sync(&mut self) {
        for i in 0..self.layout.count() {
            self.load_pane_sync(i);
        }
    }

    fn load_pane_sync(&mut self, side: usize) {
        let cwd = self.pane_ref(side).cwd.clone();
        self.scan_gen[side] = self.scan_gen[side].wrapping_add(1);
        let gen = self.scan_gen[side];
        if let bg::Msg::Dir(d) = bg::scan_dir(side, gen, cwd) {
            self.apply_dir_scan(d);
        }
    }
    fn load_all(&mut self) {
        for i in 0..self.layout.count() {
            self.load_pane(i);
        }
    }

    /// 发起一次后台目录扫描。旧结果靠 `scan_gen` 丢弃。
    fn load_pane(&mut self, side: usize) {
        let cwd = self.pane_ref(side).cwd.clone();
        self.scan_gen[side] = self.scan_gen[side].wrapping_add(1);
        let gen = self.scan_gen[side];
        self.bg.submit(move || bg::scan_dir(side, gen, cwd));
    }

    /// 后台扫描回来：换掉窗格内容。
    fn apply_dir_scan(&mut self, d: bg::DirScan) {
        if d.gen != self.scan_gen[d.side] {
            return;
        }
        if self.pane_ref(d.side).cwd != d.cwd {
            return;
        }
        let mut out = Vec::with_capacity(d.entries.len());
        for r in d.entries {
            let origin = classify(&r.path);
            out.push(Entry {
                hidden: r.hidden,
                origin,
                is_link: r.is_link,
                name: r.name,
                path: r.path,
                is_dir: r.is_dir,
                size: r.size,
                modified: r.modified,
            });
        }
        if let Some(e) = d.err {
            self.note_err(e);
        }
        self.entries_ver = self.entries_ver.wrapping_add(1);
        // 重新扫描后光标留在原来那个条目上；改名换了路径的，用 pending_select 指回来。
        let prev_path = self
            .pane_ref(d.side)
            .cursor
            .and_then(|i| self.pane_ref(d.side).entries.get(i))
            .map(|e| e.path.clone());
        let mut want = prev_path;
        if let Some((ps, pp)) = &self.pending_select {
            if *ps == d.side {
                want = Some(pp.clone());
            }
        }
        let side = d.side;
        let pane = self.pane(side);
        pane.entries = out;
        pane.denied = d.denied;
        pane.sort_entries();
        pane.cursor = want.and_then(|p| pane.entries.iter().position(|e| e.path == p));
        pane.marks.clear();
        if self.pending_select.as_ref().map(|(s, _)| *s == side).unwrap_or(false) {
            self.pending_select = None;
        }
    }
    fn poll_bg(&mut self, ctx: &egui::Context) {
        while let Some(msg) = self.bg.poll() {
            match msg {
                bg::Msg::Dir(d) => {
                    self.apply_dir_scan(d);
                    ctx.request_repaint();
                }
                bg::Msg::Notice {
                    text,
                    error,
                    refresh,
                } => {
                    if error {
                        self.note_err(text);
                    } else {
                        self.note_ok(text);
                    }
                    if refresh {
                        self.load_all();
                    }
                    ctx.request_repaint();
                }
            }
        }
    }
    fn nav(&mut self, side: usize, p: PathBuf) {
        for s in [side] {
            let pane = self.pane(s);
            pane.cwd = p.clone();
            pane.input = pane.cwd.to_string_lossy().into_owned();
            pane.push_hist(p.clone());
            pane.entries.clear();
            pane.cursor = None;
            pane.marks.clear();
        }
        // 条目清空了，过滤缓存必须作废，否则下一帧还会拿旧下标去索引空列表。
        self.entries_ver = self.entries_ver.wrapping_add(1);
        self.load_pane(side);
        // 内嵌终端跟着走：在左边进到哪个目录，终端就在哪个目录。
        // 只跟随界面导航，不跟随终端里手打的 cd——那会把人自己敲的路径抢回去。
        if let Some(t) = &mut self.term {
            if t.open && t.alive() {
                t.cd(&p);
            }
        }
    }

    /// 后退（-1）或前进（+1）。移动游标，不写历史。
    fn go_hist(&mut self, side: usize, delta: isize) {
        let target = {
            let pane = self.pane_ref(side);
            let n = pane.hist_pos as isize + delta;
            if n < 0 || n as usize >= pane.history.len() {
                return;
            }
            pane.history[n as usize].clone()
        };
        {
            let pane = self.pane(side);
            pane.hist_pos = (pane.hist_pos as isize + delta) as usize;
            pane.cwd = target.clone();
            pane.input = pane.cwd.to_string_lossy().into_owned();
            pane.entries.clear();
            pane.cursor = None;
            pane.marks.clear();
        }
        // 条目清空了，过滤缓存必须作废，否则下一帧还会拿旧下标去索引空列表。
        self.entries_ver = self.entries_ver.wrapping_add(1);
        self.load_pane(side);
        if let Some(t) = &mut self.term {
            if t.open && t.alive() {
                t.cd(&target);
            }
        }
    }

    fn note_ok(&mut self, s: impl Into<String>) {
        self.notice = Some((s.into(), false, Instant::now()));
    }
    fn note_err(&mut self, s: impl Into<String>) {
        self.notice = Some((s.into(), true, Instant::now()));
    }

    // ———————————————————————— 操作 ————————————————————————
    //
    // 全部走 Command 而不是 shell 字符串：路径里有空格、引号、$ 都很常见，
    // 拼 shell 迟早出事。Command::arg 不经过 shell，这条路没有注入面。

    /// 切换激活窗格。**必须走这个函数，不要直接赋值 `self.active`。**
    ///
    /// 选中态在全窗口是唯一的：切到哪一边，另一边就必须放下选中。
    /// 否则会同时出现两块高亮，而 foot 只显示得了一边——
    /// 用户看到的是「两边都选中了，底下却只写了一个」。
    /// 切到某一栏。
    ///
    /// 不再清另一栏的选择：状态条已经下放到每一栏、各自显示自己的选中，
    /// 那就没有「同屏只能有一个选中」这回事了。点右边看属性、左边那堆标记
    /// 还留着等会儿一起复制，这才是双面板该有的用法。
    fn set_active(&mut self, side: usize) {
        self.active = side;
    }

    fn sel_paths(&self) -> Vec<PathBuf> {
        self.pane_ref(self.active).targets()
    }

    fn do_copy(&mut self) {
        let p = self.sel_paths();
        if p.is_empty() {
            self.note_err("先选一个文件");
            return;
        }
        let n = p.len();
        match platform::copy_files_to_clipboard(&p, false) {
            Ok(()) => {
                self.clip_seq = platform::clipboard_sequence();
                self.clip = Clip { paths: p, cut: false };
                self.note_ok(format!("已复制 {n} 项"));
            }
            Err(e) => {
                // 系统剪贴板写不进去时，应用内粘贴仍然可用。
                self.clip_seq = None;
                self.clip = Clip { paths: p, cut: false };
                self.note_err(format!("已复制 {n} 项，但写入系统剪贴板失败：{e}"));
            }
        }
    }

    fn do_cut(&mut self) {
        let p = self.sel_paths();
        if p.is_empty() {
            self.note_err("先选一个文件");
            return;
        }
        let n = p.len();
        match platform::copy_files_to_clipboard(&p, true) {
            Ok(()) => {
                self.clip_seq = platform::clipboard_sequence();
                self.clip = Clip { paths: p, cut: true };
                self.note_ok(format!("已剪切 {n} 项"));
            }
            Err(e) => {
                self.clip_seq = None;
                self.clip = Clip { paths: p, cut: true };
                self.note_err(format!("已剪切 {n} 项，但写入系统剪贴板失败：{e}"));
            }
        }
    }

    fn do_paste(&mut self) {
        // 优先读系统剪贴板：这样在资源管理器里 Ctrl+C 的文件也能粘进来。
        let from_os = platform::clipboard_files();
        let (paths, cut) = match from_os {
            Some((paths, cut)) if !paths.is_empty() => {
                self.clip_seq = platform::clipboard_sequence();
                (paths, cut)
            }
            _ => (self.clip.paths.clone(), self.clip.cut),
        };
        if paths.is_empty() {
            self.note_err("剪贴板是空的");
            return;
        }
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
        if paths.is_empty() {
            self.note_err("剪贴板里的文件已不存在");
            return;
        }
        let dest = self.pane_ref(self.active).cwd.clone();
        let pane = self.active;
        // 剪切成功后才清剪贴板——现在就清的话，搬运失败用户的「剪切」就白丢了。
        // 所以清空放到 drain_transfer 里按结果做。
        self.pending_cut_clear = cut;
        self.transfer(paths, &dest, cut, pane, transfer::Via::Paste);
    }

    /// 粘贴和拖拽都走 [`transfer_paths`]，这里只是调用方的语法糖。
    /// Ctrl+F5 / Ctrl+F6：把当前栏选中的东西送到**下一个**窗格。
    ///
    /// 两栏时「下一个」就是对面，跟 Total Commander 一致。
    /// 三栏四栏时按顺序轮，比固定「右边」更符合「这两栏是一对」的直觉——
    /// 在第三栏按 Ctrl+F5，东西应该去第四栏，而不是绕回第一栏。
    fn do_transfer_to_next(&mut self, kind: transfer::Kind) {
        let from = self.active;
        let n = self.layout.count();
        if n < 2 {
            self.note_err("单栏没有「对面」——切到两栏以上再用 Ctrl+F5 / Ctrl+F6");
            return;
        }
        let to = (from + 1) % n;
        let paths = self.pane_ref(from).targets();
        if paths.is_empty() {
            self.note_err("没选中东西");
            return;
        }
        let dest = self.pane_ref(to).cwd.clone();
        let cut = kind == transfer::Kind::Move;
        self.transfer(paths, &dest, cut, to, transfer::Via::Drag);
        self.set_active(to);
    }

    /// 把一次复制/移动交给后台线程。
    ///
    /// 立刻返回，界面继续响应。搬完的结果由 `drain_transfer` 在下一帧取回，
    /// 那时才压撤销栈——中途按 Ctrl+Z 不该能撤一个还在飞的东西。
    fn transfer(
        &mut self,
        paths: Vec<PathBuf>,
        dest: &Path,
        cut: bool,
        dest_pane: usize,
        via: transfer::Via,
    ) {
        if paths.is_empty() {
            return;
        }
        let kind = if cut { transfer::Kind::Move } else { transfer::Kind::Copy };
        self.tx.submit(transfer::Job {
            paths,
            dest: dest.to_path_buf(),
            dest_pane,
            kind,
            mode: platform::CopyMode::from_env(),
            via,
        });
    }

    /// 取回已经搬完的结果：压撤销栈、报问题、刷新目标栏。
    ///
    /// 一次取一件（worker 是串行的，同一时刻只有一件在跑）。
    fn drain_transfer(&mut self) {
        let Some(out) = self.tx.take_outcome() else { return };
        let verb = out.kind.verb();
        if !out.moved.is_empty() {
            if out.kind == transfer::Kind::Move && self.pending_cut_clear {
                // 剪切搬成功了，剪贴板才敢清。搬失败还留着，用户能再试一次。
                self.clip.paths.clear();
                platform::clear_files_clipboard_if_sequence(self.clip_seq);
                self.clip_seq = None;
                self.pending_cut_clear = false;
            }
            self.push_undo(verb, out.moved, out.kind == transfer::Kind::Move);
            self.load_all();
        }
        if out.cancelled {
            self.note_err(format!("{verb}已取消"));
            return;
        }
        if let Some(first) = out.problems.first() {
            if out.permission_denied && !platform::is_elevated() {
                // 权限拒绝时不再在底栏刷一条红字：
                // 只弹窗问是否以管理员身份重启，避免“报错 + 弹窗”双重打扰。
                self.elevate_prompt = true;
            } else {
                self.note_err(format!("{verb}失败：{first}"));
            }
        }
    }

    /// 把一次成功的搬运记进撤销栈。
    ///
    /// 搬（cut）→ 记「搬回来」；拷 → 记「删掉新建的」。两种都只依赖
    /// transfer_paths 返回的那张配对表，不猜路径。
    fn push_undo(&mut self, verb: &str, moved: Vec<(PathBuf, PathBuf)>, cut: bool) {
        if moved.is_empty() {
            return;
        }
        let steps: Vec<UndoStep> = if cut {
            moved
                .into_iter()
                .map(|(was, now)| UndoStep::MoveBack { was, now })
                .collect()
        } else {
            moved.into_iter().map(|(_, now)| UndoStep::Remove(now)).collect()
        };
        self.undo.push_back(UndoOp {
            label: format!("{verb} {} 项", steps.len()),
            steps,
        });
        // 栈深 50：够撤回一阵子手滑，又不至于一直攥着几百个路径不放
        while self.undo.len() > 50 {
            self.undo.pop_front();
        }
    }

    /// 撤销最近一次操作。反向执行：最后动的东西先还原。
    ///
    /// 任何一步失败都要说出来，不能悄悄跳过——「撤销了」但文件没回去，
    /// 比直接报错危险得多。
    fn do_undo(&mut self) {
        let Some(op) = self.undo.pop_back() else {
            self.note_err("没有可撤销的操作");
            return;
        };
        let label = op.label.clone();
        let steps = op.steps;
        self.note_ok(format!("正在撤销：{label}…"));
        self.bg.submit(move || {
            let (done, problems) = apply_undo(steps);
            let (text, error) = match problems.first() {
                None => (format!("已撤销：{label}"), false),
                Some(first) => (
                    format!("撤销 {done} 项，但有问题：{first}（共 {} 处）", problems.len()),
                    true,
                ),
            };
            bg::Msg::Notice {
                text,
                error,
                refresh: true,
            }
        });
    }
    fn _unused_marker(&mut self) {}

    fn do_delete(&mut self, permanent: bool) {
        let paths = self.sel_paths();
        if paths.is_empty() {
            self.note_err("先选一个文件");
            return;
        }
        let n = paths.len();
        let verb = if permanent { "永久删除" } else { "移入回收站" };
        self.bg.submit(move || bg::delete_paths(paths, permanent));
        self.note_ok(format!("正在{verb} {n} 项…"));
    }
    fn do_new_dir(&mut self) {
        let cwd = self.pane_ref(self.active).cwd.clone();
        let mut target = cwd.join("新建文件夹");
        let mut n = 2;
        while target.exists() {
            target = cwd.join(format!("新建文件夹 {n}"));
            n += 1;
        }
        match std::fs::create_dir(&target) {
            Ok(()) => {
                let side = self.active;
                // 目录扫描现在是异步的；新建这一项直接插进当前列表，
                // 用户按完 F7 就能立刻改名，不用等后台扫完。
                let name = target
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "新建文件夹".into());
                let entry = Entry {
                    path: target.clone(),
                    origin: classify(&target),
                    name,
                    is_dir: true,
                    is_link: false,
                    size: 0,
                    modified: Some(std::time::SystemTime::now()),
                    hidden: false,
                };
                self.entries_ver = self.entries_ver.wrapping_add(1);
                let pane = self.pane(side);
                pane.entries.push(entry);
                pane.sort_entries();
                if let Some(idx) = pane.entries.iter().position(|e| e.path == target) {
                    pane.cursor = Some(idx);
                    let text = pane.entries[idx].name.clone();
                    self.renaming = Some(Renaming {
                        side,
                        idx,
                        text,
                        fresh: true,
                    });
                }
                self.undo.push_back(UndoOp {
                    label: "新建文件夹".into(),
                    steps: vec![UndoStep::Remove(target.clone())],
                });
                while self.undo.len() > 50 {
                    self.undo.pop_front();
                }
                self.note_ok("已新建文件夹");
            }
            Err(e) => self.note_err(format!("新建失败：{e}")),
        }
    }

    /// 右键「新建」成功后：同步刷新这一栏，选中新条目并直接进入内联改名
    /// —— 资源管理器新建完就是这个手感。
    fn after_new_item(&mut self, side: usize, name: String) {
        self.load_pane_sync(side);
        let pane = self.pane(side);
        if let Some(idx) = pane.entries.iter().position(|e| e.name == name) {
            pane.cursor = Some(idx);
            let text = pane.entries[idx].name.clone();
            self.renaming = Some(Renaming { side, idx, text, fresh: true });
        }
        let msg = self.lang.t("已新建", "Created").to_string();
        self.note_ok(msg);
    }

    fn do_rename_commit(&mut self, r: Renaming) {
        let path = {
            let pane = self.pane_ref(r.side);
            match pane.entries.get(r.idx) {
                Some(e) => e.path.clone(),
                None => return,
            }
        };
        let new_name = r.text.trim();
        if new_name.is_empty() {
            self.note_err("名字不能为空");
            return;
        }
        if let Some(parent) = path.parent() {
            let target = parent.join(new_name);
            if target == path {
                return;
            }
            if target.exists() {
                self.note_err("同名的已经存在");
                return;
            }
            match std::fs::rename(&path, &target) {
                Ok(()) => {
                    self.pending_select = Some((r.side, target.clone()));
                    self.load_all();
                    self.note_ok("已改名");
                }
                Err(e) => self.note_err(format!("改名失败：{e}")),
            }
        }
    }

    fn do_copy_path(&mut self, ctx: &egui::Context) {
        let p = self.sel_paths();
        if p.is_empty() {
            self.note_err("先选一个文件");
            return;
        }
        let s = p[0].to_string_lossy().into_owned();
        ctx.copy_text(s.clone());
        self.note_ok(format!("已复制路径 {s}"));
    }

    /// 在当前目录开终端。
    ///
    /// 用 x-terminal-emulator（Debian 系的标准入口，指向用户装的终端），
    /// 没有就退到几个常见的。参数统一用 `-e sh -c "cd ...; exec $SHELL"`：
    /// 不同终端自己的 --working-directory 参数名不一样，这条对所有都成立。
    /// 切换内嵌终端。没有就起一个，起了就收放。
    fn toggle_term(&mut self) {
        let dir = self.pane_ref(self.active).cwd.clone();
        match &mut self.term {
            Some(t) => {
                if !t.alive() {
                    // shell 已经退出了（用户敲了 exit），重新起一个。
                    self.term = None;
                } else {
                    t.open = !t.open;
                    return;
                }
            }
            None => {}
        }
        self.term_err = None;
        match term::Term::spawn_with(&dir, 24, 90, self.term_shell.clone()) {
            Ok(t) => {
                self.term = Some(t);
                self.note_ok(format!("终端已开在 {}", dir.display()));
            }
            Err(e) => {
                // 起不来时**也要有东西出现在屏幕上**。
                //
                // 之前只 note_err（底栏四秒就没了），self.term 还是 None，
                // 于是 term_panel 直接 return——用户按 Ctrl+` 什么也没发生，
                // 只能得出「终端没做」。而真实原因可能是「这台机器上没有
                // 可用的 shell」或者「那个目录不存在」，都是能修的。
                self.term_err = Some(e);
            }
        }
    }

    fn do_terminal(&mut self, sudo: bool) {
        let dir = self.pane_ref(self.active).cwd.clone();

        // Windows 上没有 x-terminal-emulator 那一串。用 start 开一个
        // 独立窗口的 PowerShell，并 cd 到当前目录。
        // 注意用 Set-Location -LiteralPath：`cd 'a''b'` 里的引号规则和
        // POSIX 完全不同，-LiteralPath 直接把整串当路径，不用转义通配符。
        #[cfg(windows)]
        {
            let _ = sudo; // UAC 提权要另起 runas，v1 先不支持
            let escaped = dir.display().to_string().replace('\'', "''");
            let ok = std::process::Command::new("cmd")
                .args(["/C", "start", "powershell", "-NoExit", "-Command"])
                .arg(format!("Set-Location -LiteralPath '{escaped}'"))
                .spawn()
                .is_ok();
            if ok {
                self.note_ok(format!("已开 PowerShell（{}）", dir.display()));
            } else {
                self.note_err("开不了外部终端");
            }
        }

        #[cfg(not(windows))]
        {
            let inner = if sudo {
                format!("cd {} && exec sudo -i", shell_quote(&dir))
            } else {
                format!("cd {} && exec \"$SHELL\"", shell_quote(&dir))
            };
            let terms = [
                "x-terminal-emulator",
                "ptyxis",
                "kgx",
                "konsole",
                "xfce4-terminal",
                "xterm",
            ];
            for t in terms {
                let ok = std::process::Command::new(t)
                    .arg("-e")
                    .arg("sh")
                    .arg("-c")
                    .arg(&inner)
                    .spawn()
                    .is_ok();
                if ok {
                    self.note_ok(format!("已开终端（{}）", dir.display()));
                    return;
                }
            }
            self.note_err("找不到可用的终端程序");
        }
    }

    /// 双击 / 回车 / 右键「打开」都走这里：目录进入，
    /// 文件交给系统默认程序。
    fn open_one(&mut self, path: PathBuf) {
        if path.is_dir() {
            let side = self.active;
            self.nav(side, path);
        } else {
            match platform::open_path(&path) {
                Ok(()) => self.note_ok(format!("已打开 {}", path.display())),
                Err(e) => self.note_err(format!("打开失败：{e}")),
            }
        }
    }

    fn open_perm(&mut self) {
        let p = self.sel_paths();
        let Some(path) = p.first() else {
            self.note_err("先选一个文件");
            return;
        };
        match std::fs::metadata(path) {
            Ok(md) => {
                // Windows 没有 rwx 这套权限模型（它有 ACL），
                // 所以那边读不出 mode：显示为 0，面板会给一句说明。
                #[cfg(unix)]
                let (mode, owner, group) = {
                    use std::os::unix::fs::MetadataExt;
                    (
                        md.mode() & 0o777,
                        format!("uid {}", md.uid()),
                        format!("gid {}", md.gid()),
                    )
                };
                #[cfg(not(unix))]
                let (mode, owner, group) = {
                    let _ = &md;
                    (
                        0u32,
                        "Windows ACL".to_string(),
                        "不使用 rwx".to_string(),
                    )
                };
                self.perm = Some(PermDialog {
                    path: path.clone(),
                    mode,
                    owner,
                    group,
                });
            }
            Err(e) => self.note_err(format!("读不到属性：{e}")),
        }
    }

}

/// POSIX shell 单引号转义。内部单引号变成 `'\''`。
///
/// 只在 Unix 用：Windows 那边路径交给 `Set-Location -LiteralPath`，
/// 引号规则完全不同（两个单引号转义一个），混用会出错。
#[cfg(not(windows))]
fn shell_quote(p: &Path) -> String {
    let s = p.to_string_lossy();
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// 同名不覆盖：`a.txt` → `a (副本).txt` → `a (副本 2).txt`。
fn unique_path(target: &Path) -> PathBuf {
    let parent = target.parent().unwrap_or(Path::new("."));
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = target
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..1000 {
        let cand = if n == 1 {
            parent.join(format!("{stem} (副本){ext}"))
        } else {
            parent.join(format!("{stem} (副本 {n}){ext}"))
        };
        if !cand.exists() {
            return cand;
        }
    }
    parent.join(format!("{stem}-{}", std::process::id()))
}

fn truncate_to_width(s: &str, max_px: f32) -> String {
    let mut w = 0.0f32;
    let mut out = String::new();
    for c in s.chars() {
        let cw = if (c as u32) > 0x2E80 { 12.0 } else { 6.4 };
        if w + cw > max_px {
            out.push('…');
            return out;
        }
        w += cw;
        out.push(c);
    }
    out
}

fn human_size(n: u64) -> String {
    const K: u64 = 1024;
    if n < K {
        format!("{n} B")
    } else if n < K * K {
        format!("{:.1} KB", n as f64 / K as f64)
    } else if n < K * K * K {
        format!("{:.1} MB", n as f64 / (K * K) as f64)
    } else {
        format!("{:.1} GB", n as f64 / (K * K * K) as f64)
    }
}

fn fmt_eta(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "—".into();
    }
    let s = secs.round() as u64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m{}s", s / 60, s % 60)
    } else {
        format!("{}h{}m", s / 3600, (s % 3600) / 60)
    }
}

fn human_time(t: Option<std::time::SystemTime>) -> String {
    let Some(t) = t else {
        return "—".into();
    };
    let Ok(now) = std::time::SystemTime::now().duration_since(t) else {
        return "刚刚".into();
    };
    let s = now.as_secs();
    match s {
        0..=59 => "刚刚".into(),
        60..=3599 => format!("{} 分钟前", s / 60),
        3600..=86399 => format!("{} 小时前", s / 3600),
        _ => format!("{} 天前", s / 86400),
    }
}

fn kind_of(name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "文件夹";
    }
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "md" | "log" => "文本",
        "rs" | "py" | "js" | "ts" | "go" | "c" | "h" | "toml" | "json" | "yaml" | "yml" => "代码",
        "png" | "jpg" | "jpeg" | "svg" | "webp" | "gif" => "图片",
        "mp4" | "mkv" | "webm" | "mov" => "视频",
        "mp3" | "wav" | "flac" | "ogg" => "音频",
        "pdf" => "PDF",
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" => "压缩包",
        "docx" | "doc" | "xlsx" | "pptx" | "odt" => "文档",
        "bin" | "so" | "exe" => "二进制",
        _ => "文件",
    }
}


/// 模糊匹配：needle 的字符按顺序出现在 hay 里就算命中（忽略大小写、跳过空格）。
///
/// 为什么不要求连续子串：`skyarc` 要能命中 `skynet-files`，`arc` 也要。
/// 管文件的人通常只记得几个字母，记不住完整名字。
fn fuzzy_match(needle: &str, hay: &str) -> bool {
    // 子序列匹配：needle 的字符按顺序出现在 hay 里就算命中。
    //
    // 这里每个字符用 `to_ascii_lowercase()`（返回 char，不分配），
    // 不用 `to_lowercase()`（返回 String，每字符一次堆分配）。
    // 差别不是一点点：1 万个文件名 × 平均 20 字符 = 每帧 20 万次分配，
    // 敲一个搜索键就卡。文件名里出现需要 Unicode 大小写折叠的字母极少，
    // ASCII 折叠够用，中文本来就是原样。
    let mut chars = needle
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .peekable();
    if chars.peek().is_none() {
        return true;
    }
    for h in hay.chars().map(|c| c.to_ascii_lowercase()) {
        match chars.peek() {
            Some(&want) if want == h => {
                chars.next();
                if chars.peek().is_none() {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn visible_indices(pane: &Pane, f: Filters, query: &str) -> Vec<usize> {
    let now = std::time::SystemTime::now();
    pane.entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            if !f.show_hidden && e.hidden {
                return false;
            }
            if !query.is_empty() && !fuzzy_match(query, &e.name) {
                return false;
            }
            if f.only_recent {
                let recent = e
                    .modified
                    .and_then(|m| now.duration_since(m).ok())
                    .map(|d| d.as_secs() < 86400)
                    .unwrap_or(false);
                if !recent {
                    return false;
                }
            }
            true
        })
        .map(|(i, _)| i)
        .collect()
}

fn tint(e: &Entry, f: Filters) -> Color32 {
    match e.origin {
        Origin::System if f.tint_system => Origin::System.color(),
        Origin::Personal if f.tint_personal => Origin::Personal.color(),
        Origin::Software if f.tint_software => Origin::Software.color(),
        _ => theme::TEXT,
    }
}
/// 解码内置的应用图标。
///
/// 图和哨兵一样走「SVG 导出 PNG → include_bytes! 嵌进二进制」：
/// 运行时不去翻文件系统，单文件拷到别的机器上也带着自己的脸。
fn load_app_icon(ctx: &egui::Context) -> egui::TextureHandle {
    const PNG: &[u8] = include_bytes!("../assets/icon-128.png");

    let img = (|| {
        let mut reader = png::Decoder::new(PNG).read_info().ok()?;
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).ok()?;
        Some(egui::ColorImage::from_rgba_unmultiplied(
            [info.width as usize, info.height as usize],
            &buf[..info.buffer_size()],
        ))
    })();

    // 解码失败不能让界面起不来：给一张透明图，标题栏就是空的。
    let img = img.unwrap_or_else(|| egui::ColorImage::filled([128, 128], Color32::TRANSPARENT));
    ctx.load_texture("app-icon", img, egui::TextureOptions::LINEAR)
}

/// 一张卡片。PhotoCraft 的面板就是这个形状：
/// `fill(card) + margin 8`。
///
/// 不画边框、不留圆角：产品整体是直角的，卡片之间、卡片与工具栏/状态条之间
/// 的那条缝由上层手画的 1 物理像素线承担——画边框会在缝的两侧各多一条。
fn pane_card_frame(active: bool) -> Frame {
    // 非当前栏整体压暗一档。
    //
    // 只让地址栏边框亮一点是不够的——截图里那种差别几乎看不出来，
    // 而「Ctrl+V 会粘到哪一边」是每次操作都要判断的事。
    // 用整块底色差最容易读到，又不会像描边那样抢眼：
    // 眼睛扫过去就知道哪一半是「活的」。
    let fill = if active {
        theme::CARD
    } else {
        Color32::from_rgb(0x2a, 0x2a, 0x2a)
    };
    Frame::NONE.fill(fill).inner_margin(Margin::same(8))
}

/// 色块开关：选中 = 该来源的颜色，未选 = 灰。
/// 用颜色本身当状态，比「勾选框 + 色块」省一个控件、也少一列宽度。
fn swatch_toggle(ui: &mut Ui, origin: Origin, selected: bool, hint: &str) -> bool {
    swatch_toggle_resp(ui, origin, selected, hint).1
}

/// 同上，但把 `Response` 交回来——AI 那个色块要兼做记账面板的入口，
/// 需要能判断右键。
fn swatch_toggle_resp(
    ui: &mut Ui,
    origin: Origin,
    selected: bool,
    hint: &str,
) -> (egui::Response, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_SM),
            Stroke::new(1.0, theme::FIELD_BORDER),
            StrokeKind::Inside,
        );
    } else if resp.hovered() {
        p.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_SM),
            theme::HOVER.gamma_multiply(0.6),
        );
    }
    let c = if selected {
        origin.color()
    } else {
        Color32::from_rgb(0x66, 0x66, 0x66)
    };
    p.rect_filled(
        egui::Rect::from_center_size(rect.center(), vec2(10.0, 10.0)),
        CornerRadius::same(0),
        c,
    );
    resp.clone().on_hover_text(hint);
    let clicked = resp.clicked();
    (resp, clicked)
}

fn sep(ui: &mut Ui) {
    ui.label(RichText::new("·").small().color(theme::SEP));
}

// ———————————————————————— 窗口部件（照抄哨兵） ————————————————————————

#[derive(PartialEq, Clone, Copy)]
enum WinBtn {
    Min,
    Max,
    Close,
}

/// 窗口按钮：手画的三条线，不依赖字体里的符号。
fn win_button(ui: &mut Ui, kind: WinBtn) -> bool {
    // 与机库 / 哨兵同一套：28×26 点击区、悬停才出底色、关闭悬停红。
    //
    // 悬停底色这一处**故意保留 2px 圆角**，不走本项目的「全直角」——
    // 这个方块只在鼠标压上去时出现，它是「一个按钮的底」，不是卡片/输入框。
    // 三个产品摆在一起时，这一点差异最容易被看出来，所以按共同的那版走。
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
    let bg = if resp.hovered() {
        if kind == WinBtn::Close {
            Color32::from_rgb(0xc0, 0x3a, 0x3a)
        } else {
            theme::ROW_HOVER
        }
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(2), bg);
    }
    let c = if resp.hovered() { theme::TEXT } else { theme::DIM };
    let stroke = Stroke::new(1.2, c);
    let r = rect.shrink(9.0);
    match kind {
        WinBtn::Min => {
            p.line_segment([pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)], stroke);
        }
        WinBtn::Max => {
            p.rect_stroke(r, CornerRadius::same(0), stroke, StrokeKind::Inside);
        }
        WinBtn::Close => {
            p.line_segment([r.left_top(), r.right_bottom()], stroke);
            p.line_segment([r.right_top(), r.left_bottom()], stroke);
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// 中/En 语言切换：当前语言亮，另一个暗。
fn lang_button(ui: &mut Ui, lang: Lang, hint: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(52.0, 26.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(2), theme::ROW_HOVER);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let f = egui::FontId::proportional(10.5);
    let zh = if lang == Lang::Zh { theme::TEXT } else { theme::FAINT };
    let en = if lang == Lang::En { theme::TEXT } else { theme::FAINT };
    let c = rect.center();
    let p = ui.painter();
    p.text(
        pos2(c.x - 11.0, c.y),
        egui::Align2::CENTER_CENTER,
        "中",
        f.clone(),
        zh,
    );
    p.text(
        pos2(c.x, c.y),
        egui::Align2::CENTER_CENTER,
        "/",
        f.clone(),
        theme::FAINT,
    );
    p.text(
        pos2(c.x + 12.0, c.y),
        egui::Align2::CENTER_CENTER,
        "En",
        f,
        en,
    );
    resp.clone().on_hover_text(hint);
    resp.clicked()
}

/// 分隔用的细竖线。
fn vsep(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 22.0), Sense::hover());
    let x = rect.center().x;
    ui.painter().line_segment(
        [pos2(x, rect.top() + 3.0), pos2(x, rect.bottom() - 3.0)],
        Stroke::new(1.0, theme::SEP),
    );
}

// ——————————————————————————— 主界面 ———————————————————————————

impl Drop for App {
    /// 退出时无条件写一次。
    ///
    /// 节流是一秒一次，用户完全可能拖完分割线三秒内就关窗口——
    /// 那一下就不能靠节流赌运气了。
    fn drop(&mut self) {
        // 测试里不落盘，别把真实用户的 state.json 覆盖掉。
        if cfg!(test) {
            return;
        }
        let j = self.state_json();
        self.write_state(&j);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.ui_impl(ui);
    }
}

impl App {
    /// 真正的界面绘制。抽出来是为了让测试能脱离 eframe 直接喂输入事件。
    fn ui_impl(&mut self, ui: &mut Ui) {
        // 首帧耗时：图标光栅化、字体、第一张缩略图都在这一帧里。
        // 它决定窗口「出来」的那一下顺不顺。
        let t_frame = std::time::Instant::now();
        // 第二个实例请求过「把窗口亮出来」：从托盘/最小化里恢复并置前。
        #[cfg(windows)]
        if single_instance::SHOW_REQUESTED.swap(false, std::sync::atomic::Ordering::SeqCst) {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.poll_bg(ui.ctx());

        // Alt+F4、任务栏右键关闭、系统退出——这些都不经过标题栏那个按钮，
        // 所以它们也要过同一道关。否则「有活干时别直接退」只挡了一半入口，
        // 而用户最常用的恰恰是这个（Alt+F4 比点那颗小叉子快）。
        if ui.ctx().input(|i| i.viewport().close_requested()) && self.tx.snapshot().active {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }

        // 托盘菜单：显示 / 退出。
        //
        // 收进托盘之后，这是唯一能回来的路，所以「显示」要先 Visible(true)
        // 再抢焦点——只置可见的话，窗口会出现在底下而用户不知道。
        // QA 旋钮：SKYARC_TRAY_HIDE=1 —— 第一帧就走「收进托盘」那条路。
        // 要验的是**进程还在**：点 X 只藏窗口、不退进程，这是这个功能的全部意义。
        // 诊断：SKYARC_FRAME_LOG=<N> 每 N 帧往 term.log 写一行（N=1 每帧）。
        //
        // 它回答一个不好从外面看的问题：**这个窗口还在被重绘吗**。
        // 收进托盘后 update() 会停（实测静置时一帧不跑），而托盘的
        // 「显示主窗口」要靠一条线程 request_repaint 把它叫醒——出问题时
        // 先看这个心跳有没有在跳，能直接区分「界面卡死」和「没人叫它」。
        if let Ok(v) = std::env::var("SKYARC_FRAME_LOG") {
            // 值可以当间隔用：SKYARC_FRAME_LOG=1 每帧都记
            let every: u64 = v.trim().parse().unwrap_or(60).max(1);
            self.qa_frames += 1;
            if self.qa_frames % every == 0 {
                term::log(&format!("[frame] 第 {} 帧", self.qa_frames));
            }
        }
        if !self.qa_hid && std::env::var("SKYARC_TRAY_HIDE").is_ok() {
            self.qa_hid = true;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        for cmd in tray::poll() {
            match cmd {
                tray::TrayCmd::Show => {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                tray::TrayCmd::Quit => {
                    // 退出走和关闭同一道关：有活干就先问
                    if self.tx.snapshot().active {
                        self.confirm_close = true;
                    } else {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }
        // 窗口已经画出来了，现在才去读账本。用户看到的是一张完整的界面，
        // 状态条上的记账信息晚一帧补上——肉眼分不出来，但启动快了半秒。
        if !self.booted {
            self.booted = true;
            self.reload();

            // QA 选中的旋钮要在这里再设一次。
            //
            // 初始化时设过一次，但首帧这里又 load_all() 了一遍（要带上账本的
            // 本身是对的，代价是截图旋钮白设。实测症状是「设了 SKYARC_SELECT，
            // 状态条还是只显示 N 项」，查了一圈时序才发现。
            if let Ok(n) = std::env::var("SKYARC_SELECT") {
                if let Ok(i) = n.parse::<usize>() {
                    if i < self.panes[0].entries.len() {
                        self.panes[0].cursor = Some(i);
                    }
                }
            }


            ui.ctx().request_repaint();
        }
        self.screenshot_tick(ui.ctx());
        // 先收一下后台搬运的结果：搬完了要压撤销栈、刷列表、报问题
        self.drain_transfer();
        // 有东西在搬就保持重绘，否则进度条会定格在最后一次鼠标移动时的样子
        if self.tx.snapshot().active {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }
        self.handle_keys(ui);

        self.title_bar(ui);
        self.toolbar(ui);
        self.term_panel(ui);

        // 标题栏和工具栏之间那道缝。
        //
        // 它不是我们画的：egui 在两个相邻 Panel 之间永远留 1px，
        // 露出底下的 dock 色。试过让 titlebar 多吃一像素——缝跟着下移，
        // 因为那是 Panel 的固有间隙，不是高度算错。
        // 也试过在 tools 的 painter 里往回画——panel 的 painter 被
        // GPU scissor 裁在 panel 矩形内，`with_clip_rect` 也绕不过去。
        //
        // 只能等所有 panel 画完，用 layer 补这一条。
        // 既然消不掉，就让它成为规矩的一部分：2 物理像素 + SEAM，
        // 和窗格外框、窗格分割线、终端顶边完全一样。
        // 统一的标准不是「都没线」，是「有线的地方长一个样」。
        {
            let ppp = ui.ctx().pixels_per_point();
            let scr = ui.ctx().content_rect();
            // 1 **物理**像素。全套只用这一个粗细：
            // 写 2.0 会在 1.33 缩放下画成 3 个物理像素，和别处的 1px 差一倍。
            let seam = 1.0 / ppp;
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Middle,
                egui::Id::new("seam_frame"),
            ));
            // 起点吸附到物理像素格点：不吸附的话 2px 的线会被浮点误差
            // 糊成 1px 或 3px（实测两种都出现过）。
            let snap = |v: f32| (v * ppp).round() / ppp;
            let (x0, y0) = (snap(scr.min.x), snap(scr.min.y));
            let (x1, y1) = (snap(scr.max.x), snap(scr.max.y));
            let (w, h) = (x1 - x0, y1 - y0);

            // **整个窗口一圈**。
            //
            // 之前只有中间那块文件区有外框：左右两条只画了 body 那一段，
            // topbar / 工具栏 / 终端三段是漏出去的（实测 y=10 的 x=0-1 是
            // CARD 50、y=800 的 x=0-1 是 BG 30，都没有线）。
            // 一圈框才是「一个整体」——四段各自有边，看着像四块拼起来的。
            let bar = |x: f32, y: f32, bw: f32, bh: f32, c: Color32| {
                painter.rect_filled(egui::Rect::from_min_size(pos2(x, y), vec2(bw, bh)), 0.0, c);
            };
            // 外圈比内部分隔深一档：差 16 个灰阶，看得出「框」和「缝」的层级，
            // 又不至于让外圈变成一条黑边压在界面上。
            bar(x0, y0, w, seam, theme::FRAME);            // 上
            bar(x0, y1 - seam, w, seam, theme::FRAME);     // 下
            bar(x0, y0, seam, h, theme::FRAME);            // 左（贯穿四段）
            bar(x1 - seam, y0, seam, h, theme::FRAME);     // 右（贯穿四段）

            // 标题栏/工具栏上下两条黑线已删除：
            // 它们画在 Middle 层、又晚于权限窗口，会压在弹层上面，
            // 看着像两道黑分隔线横穿对话框。面板自带的 1px 缝已经够用。
        }

        self.draw_close_confirm(ui.ctx());


        // 栏数不再固定，出口按 (栏号, 值) 收集，闭包外统一执行
        let mut navs: Vec<(usize, PathBuf)> = Vec::new();
        let mut hists: Vec<(usize, isize)> = Vec::new();
        let mut rename_req: Option<(usize, usize)> = None;
        let mut rename_commit_req = false;
        let mut rename_cancel_req = false;
        let mut ctx_req: Option<(usize, usize, Pos2)> = None;
        let mut open_req: Option<PathBuf> = None;

        // 中间区 = dock（停靠区），两张卡片浮在上面。
        // 卡片之间的 6px 缝就是分割线——PhotoCraft 的 card_border 就等于 dock 色，
        // 边框本身是缝不是描边，所以不用再往中间画一条线。
        egui::CentralPanel::no_frame()
            .frame(Frame::NONE.fill(theme::DOCK))
            .show(ui, |ui| {
            let f = self.filters;
            let active = self.active;
            let lang = self.lang;
            let query = self.query.clone();
            // 状态条的东西先拍下来：下面把窗格 take 走了，闭包里再拿不到 &self 查账本
            let n = self.layout.count();
            let foots: Vec<FootInfo> = (0..n).map(|i| self.foot_info(i)).collect();
            // 过滤结果在 take 之前算好并缓存：它只跟搜索词和筛选开关有关，
            // 和窗格的其它状态无关。这一步在 take 之后做不了——
            // 那时 self.panes 里只剩占位值。
            let vis_all: Vec<std::sync::Arc<Vec<usize>>> =
                (0..n).map(|i| self.visible_cached(i, f, &query)).collect();
            // 四个窗格全拿走，画完放回。绘制期间 self.panes 里只有占位值。
            let mut panes: [Pane; 4] = [
                // 占位用 home()，不要 "/"——Windows 上 "/" 是「当前驱动器根」，
                // 是个真目录。占位期间万一被读一次，就会列出 C:\ 的内容。
                std::mem::replace(&mut self.panes[0], Pane::new(home(), "tmp")),
                std::mem::replace(&mut self.panes[1], Pane::new(home(), "tmp")),
                std::mem::replace(&mut self.panes[2], Pane::new(home(), "tmp")),
                std::mem::replace(&mut self.panes[3], Pane::new(home(), "tmp")),
            ];
            let thumbs = &mut self.thumbs;
            let icons = &mut self.icons;

            // 标杆是标题栏和工具栏之间那条线：1 个**物理**像素。
            // 所以这里不写 1.0（那是 1 个逻辑像素，在 2 倍屏上是 2 物理像素，比标杆粗），
            // 而是按当前缩放反算出 1 物理像素对应的逻辑长度。换屏幕、改缩放都还是那么细。
            let ppp = ui.ctx().pixels_per_point();
            // 缝不再靠「留白露出底色」来画。分数缩放下（这块屏 1.3333 倍），
            // 留白的边界总落在半个物理像素上，抗锯齿会把它摊成 2px——
            // 不管留白设多窄都是 2px。所以卡片之间不留白，改成画完卡片再
            // 手画五条线，坐标对齐到物理像素，宽度就是精确的 1px。
            let one = 1.0 / ppp;
            // 窗格之间的分割线用 2 个物理像素（涛哥定的）。外框、内部缝、
            // 卡片之间的留白全是这个宽度；状态条内部那条发丝线仍是 1px——
            // 它不是窗格分割，是同一栏里列表和状态条之间的分隔。
            let splitter = 2.0 * one;
            let body_h = ui.available_height().max(80.0);
            // 按**物理**像素取整：数量级只有 1 个物理像素，边缘落在半像素上会被
            // 抗锯齿糊成 2px 的灰线，比标杆粗——那就不叫「精细」了。
            let snap = |v: f32| (v * ppp).round() / ppp;

            // 每栏一个出口结构，下标就是栏号
            let mut outs: Vec<Option<PaneOut>> = (0..n).map(|_| None).collect();
            let mut pane_rects: Vec<egui::Rect> = vec![egui::Rect::NOTHING; n];
            let mut new_split = self.split;
            let mut new_split2 = self.split2;
            let mut want_cancel = false;

            let area = egui::Rect::from_min_size(
                ui.cursor().min,
                egui::vec2(ui.available_width(), body_h),
            );
            let rects = layout_rects(
                self.layout,
                area,
                self.split,
                self.split2,
                splitter,
                &snap,
            );

            // 逐栏画。位置用 scope_builder 钉死：allocate_ui_with_layout 是
            // 顺序流式分配的，只能摆「一排」。
            for (i, r) in rects.iter().enumerate() {
                let mut out: Option<PaneOut> = None;
                ui.scope_builder(egui::UiBuilder::new().max_rect(*r), |ui| {
                    pane_card_frame(active == i).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(ui.available_height());
                        let w = ui.available_width();
                        let list_h = (ui.available_height() - FOOT_H).max(40.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(w, list_h),
                            egui::Layout::top_down(Align::Min),
                            |ui| {
                                out = Some(pane_ui(
                                    i,
                                    &mut panes[i],
                                    &vis_all[i],
                                    f,
                                    active == i,
                                    lang,
                                    &mut self.renaming,
                                    thumbs,
                                    icons,
                                    ui,
                                ));
                            },
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(w, FOOT_H),
                            egui::Layout::top_down(Align::Min),
                            |ui| {
                                if draw_foot(ui, &foots[i], ppp, lang) {
                                    want_cancel = true;
                                }
                            },
                        );
                    });
                });
                pane_rects[i] = *r;
                outs[i] = out;
            }

            // ——— 缝：全部手画，宽 1 个物理像素 ———
            //
            // 留白在分数缩放下必然糊成 2px（边界落在半物理像素上），
            // 所以缝不靠留白表达，靠画线。每栏的相邻边画一条。
            let snapf = |v: f32| (v * ppp).round() / ppp;
            let (y0, y1) = (area.min.y, area.max.y);


            // 这里**不画**那四条外框。
            //
            // 以前每一栏都画自己的左右边框，加上窗口外圈，同一处叠了两条线：
            // 外圈是贯穿 topbar→工具栏→文件区→终端的一整条，
            // 栏的左右边框只覆盖文件区那一段，两条相邻的线各自抗锯齿，
            // 看起来就是「窗格两边比别处粗一点」。
            // 外圈交给 update 末尾统一画（draw frame），这里只管栏与栏之间。

            // 内部缝 + 可拖动的分割线（常态就画，不然紧贴深色输入框时看不见）
            //   两栏：1 条竖线   三栏：2 条竖线
            //   三栏：2 条竖线
                        #[derive(Clone, Copy, PartialEq)]
            enum SeamKind {
                Split,
                Split2,
            }
            let mut seams: Vec<(egui::Rect, SeamKind)> = Vec::new();
            let half = splitter * 0.5;
            match self.layout {
                PaneLayout::One => {}
                PaneLayout::Two => {
                    let cx = snapf(rects[0].max.x + half);
                    seams.push((
                        egui::Rect::from_min_size(pos2(cx, y0), egui::vec2(splitter, y1 - y0)),
                        SeamKind::Split,
                    ));
                }
                PaneLayout::Three => {
                    for (k, kind) in [(0usize, SeamKind::Split), (1, SeamKind::Split2)] {
                        let cx = snapf(rects[k].max.x + half);
                        seams.push((
                            egui::Rect::from_min_size(pos2(cx, y0), egui::vec2(splitter, y1 - y0)),
                            kind,
                        ));
                    }
                }
            }

            for (k, (s, kind)) in seams.iter().enumerate() {
                let hot = s.expand2(egui::vec2(4.0, 0.0));
                let resp = ui.interact(hot, ui.id().with(("seam", k)), Sense::drag());
                if resp.hovered() || resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if resp.dragged() {
                    let d = resp.drag_delta();
                    match kind {
                        SeamKind::Split => {
                            let cw = (area.width() - splitter).max(1.0);
                            new_split = (new_split + d.x / cw).clamp(0.15, 0.85);
                        }
                        SeamKind::Split2 => {
                            let cw = (area.width() - splitter * 2.0).max(1.0);
                            new_split2 = (new_split2 + d.x / cw).clamp(0.15, 0.9);
                        }
                    }
                }
                let col = if resp.dragged() {
                    theme::ACCENT
                } else if resp.hovered() {
                    Color32::from_rgb(0x5c, 0x5c, 0x5c)
                } else {
                    theme::SEAM
                };
                ui.painter().rect_filled(*s, 0.0, col);
            }

            self.split = new_split;
            self.split2 = new_split2;
            self.pane_rects = pane_rects;
            if want_cancel {
                self.tx.cancel();
            }

            // 点在这一栏的**任何地方**（地址栏、按钮、空白、滚动条）都把它
            // 变成当前栏。只靠「点了文件才算」不够：剪切之后点右边空白想粘贴，
            // 那一栏还是没被选中，Ctrl+V 就粘到左边去了——用户看到的是
            // 「点了没反应」。
            //
            // 工具栏不在 pane_rects 里，所以点全局工具栏不会改变当前栏。
            if let Some(pos) = ui.ctx().pointer_interact_pos() {
                if ui.ctx().input(|i| i.pointer.any_pressed()) {
                    for (i, r) in self.pane_rects.iter().enumerate() {
                        if r.contains(pos) {
                            self.set_active(i);
                            break;
                        }
                    }
                }
            }

            // 点了哪一栏就切到哪一栏
            for (i, o) in outs.iter().enumerate() {
                if o.as_ref().map(|x| x.wants_active).unwrap_or(false) {
                    self.set_active(i);
                }
            }
            // 拖动索引要先抄出来：outs 下面会被消费掉
            let drag_idx: Vec<(usize, usize)> = outs
                .iter()
                .enumerate()
                .filter_map(|(i, o)| o.as_ref().and_then(|x| x.drag_start).map(|d| (i, d)))
                .collect();

            for (i, o) in outs.iter_mut().enumerate() {
                let Some(o) = o.take() else { continue };
                if let Some(p) = o.nav {
                    navs.push((i, p));
                }
                if o.back {
                    hists.push((i, -1));
                } else if o.fwd {
                    hists.push((i, 1));
                }
                if let Some(r) = o.rename {
                    rename_req = Some((i, r));
                }
                if o.rename_commit {
                    rename_commit_req = true;
                }
                if o.rename_cancel {
                    rename_cancel_req = true;
                }
                if let Some((idx, p)) = o.ctx {
                    ctx_req = Some((i, idx, p));
                }
                if let Some(p) = o.ctx_blank {
                    ctx_req = Some((i, CTX_BLANK, p));
                }
                if let Some(p) = o.open {
                    open_req = Some(p);
                }
            }

            self.panes = panes;

            // 拖动起点必须在两个 pane **放回 self 之后**再读。
            // 上面是 take 出来的局部变量，那段时间 self.panes[0] 只是个占位 Pane
            // （cwd="/"、entries 空），这时候查 entries 永远是 None——
            // 于是 drag 永远设不上，表现出来就是「怎么拖都没反应」。
            //
            // 索引要在 take 之前就取出来（left_out 下面会被 move 走），
            // 路径等 pane 归位之后再查。
            // 窗口刚出现的前 800ms 不认拖动。这一条是被真实事故逼出来的：
            // 启动瞬间收到一对假的 start/release，直接把一个用户的 PNG 搬走了。
            // 真拖动一定发生在窗口出来、用户看清内容之后。
            let warm = self.started_at.elapsed().as_millis() >= 800;
            for (side, idx) in drag_idx {
                if !warm {
                    if std::env::var("SKYARC_DEBUG_DRAG").is_ok() {
                        eprintln!("[drag] 忽略启动期的假拖动 {side:?} #{idx}");
                    }
                    continue;
                }
                // 拖的是「已标记的一堆」就整组一起走；拖的是没标记的那一项才只拖它。
                let paths: Vec<PathBuf> = {
                    let pane = self.pane_ref(side);
                    if pane.marks.contains(&idx) {
                        pane.targets()
                    } else {
                        pane.entries
                            .get(idx)
                            .map(|e| vec![e.path.clone()])
                            .unwrap_or_default()
                    }
                };
                if !paths.is_empty() {
                    if std::env::var("SKYARC_DEBUG_DRAG").is_ok() {
                        eprintln!("[drag] start {:?} {} 项（{}）", side, paths.len(), paths[0].display());
                    }
                    self.drag = Some(Drag { paths, from: side });
                }
            }
        });

        for (side, d) in hists {
            self.set_active(side);
            self.go_hist(side, d);
        }
        for (side, p) in navs {
            self.set_active(side);
            self.nav(side, p);
        }
        if let Some((side, idx)) = rename_req {
            if let Some(name) = self
                .pane_ref(side)
                .entries
                .get(idx)
                .map(|e| e.name.clone())
            {
                self.set_active(side);
                self.renaming = Some(Renaming {
                    side,
                    idx,
                    text: name,
                    fresh: true,
                });
            }
        }
        if let Some(p) = open_req {
            self.open_one(p);
        }
        if rename_cancel_req {
            self.renaming = None;
        }
        if rename_commit_req {
            if let Some(r) = self.renaming.take() {
                self.do_rename_commit(r);
            }
        }

        if let Some((side, idx, _pos)) = ctx_req {
            self.set_active(side);
            if idx != CTX_BLANK {
                self.pane(side).cursor = Some(idx);
            }
            let (paths, background) = {
                let pane = self.pane_ref(side);
                if idx == CTX_BLANK {
                    (vec![pane.cwd.clone()], true)
                } else {
                    (pane.targets(), false)
                }
            };
            let can_paste = !self.clip.paths.is_empty() || platform::clipboard_has_files();
            let en = matches!(self.lang, Lang::En);
            match shell_menu::show(&paths, background, can_paste, en) {
                Ok(shell_menu::MenuAction::Paste) => self.do_paste(),
                Ok(shell_menu::MenuAction::Open) => {
                    if let Some(p) = paths.first() {
                        self.open_one(p.clone());
                    }
                }
                Ok(shell_menu::MenuAction::Shell) => self.load_all(),
                Ok(shell_menu::MenuAction::Created(name)) => self.after_new_item(side, name),
                Ok(shell_menu::MenuAction::None) => {}
                Err(e) => {
                    // 新建/菜单命令失败如果是权限问题，和搬运一样给「以管理员身份重启」，
                    // 不要只在底栏刷一行红字。
                    let denied = e.contains("拒绝访问")
                        || e.contains("Access is denied")
                        || e.contains("os error 5");
                    if denied && !platform::is_elevated() {
                        self.elevate_prompt = true;
                    } else {
                        self.note_err(e);
                    }
                }
            }
        }

        if self.frames < 4 && std::env::var("SKYARC_DEBUG_BOOT").is_ok() {
            eprintln!("[boot] 第 {} 帧 {:?}", self.frames, t_frame.elapsed());
        }

        // 窗口大小 + 界面状态：有变化就存（一秒最多一次）
        // 最大化 / 全屏时跳过：那是临时的全屏尺寸，不该覆盖用户手动调的窗口尺寸，
        // 否则「最大化 → 还原」后窗口就回不到原来的大小了。
        let max = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let full = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
        if !max && !full {
            if let Some(r) = ui.ctx().input(|i| i.viewport().inner_rect) {
                self.win_size = r.size();
            }
        }
        self.persist_maybe();

        self.perm_dialog(ui.ctx());
        self.shortcuts_dialog(ui.ctx());
        self.elevate_dialog(ui.ctx());

        self.handle_drag(ui.ctx());

        // 放在最后：光标是「最后设置的那个生效」，早点调会被控件覆盖掉
        window_resize(ui.ctx());
    }
}

struct PaneOut {
    /// 用户在这个窗格里点了东西——它该成为激活窗格。
    /// 选中态全局唯一，所以「点了哪边」和「哪边是激活的」必须一起改。
    wants_active: bool,
    /// 用户在这个窗格里开始拖动第 N 行。
    drag_start: Option<usize>,
    nav: Option<PathBuf>,
    back: bool,
    fwd: bool,
    rename: Option<usize>,
    ctx: Option<(usize, Pos2)>,
    /// 右键点在空白处（＝在这一栏这个文件夹上）
    ctx_blank: Option<Pos2>,
    /// 双击要打开的项（目录或文件）。
    open: Option<PathBuf>,
    /// 就地重命名：回车/失焦确认，Esc 取消。
    rename_commit: bool,
    rename_cancel: bool,
}

/// 某个窗格状态条要显示的东西。
///
/// 为什么先算好再画：画窗格的时候 `self.left` / `self.right` 已经被 take 出去了
/// （thumbs / icons 也借成了 &mut），闭包里再也拿不到 `&self` 去查账本。
/// 与其在闭包里跟借用检查器绕圈子，不如把这一帧要显示的东西提前拍成快照——
/// 反正它一帧只有一份，也不会有第二个读者。
struct FootInfo {
    n_entries: usize,
    /// 标记了几项（>1 才当多选显示）
    n_marks: usize,
    /// 标记里文件的总大小（目录不计）
    marks_bytes: u64,
    marks_files: usize,
    /// 光标停在哪一项的详情。没光标就是 None。
    sel: Option<SelInfo>,
    /// 操作结果提示，只挂在激活窗格那一条上——不然左右两条同时闪同一句话。
    notice: Option<(String, bool)>,
    /// 正在往这一栏搬东西的话，状态条改说搬运动作。
    tx: Option<transfer::Snapshot>,
}

struct SelInfo {
    name: String,
    is_dir: bool,
    is_link: bool,
    size: u64,
    mt: Option<std::time::SystemTime>,
    origin: Origin,
}

/// 一条状态条。高度由调用方给（FOOT_H），这里只负责内容。
///
/// 每条状态条只说自己那一栏的事：切到哪个窗格、哪一栏有框，都不影响另一条。
fn draw_foot(ui: &mut Ui, f: &FootInfo, ppp: f32, lang: Lang) -> bool {
    let l = lang;
    // 列表和状态条之间那条发丝线，和窗口里其它缝同宽同色。
    //
    // 正在搬运时，这条线本身就是进度条：底色照旧是 DOCK（所以缝的宽度不变），
    // 已完成的百分比那段换成 ACCENT 压在上面。不额外占一行高度——
    // 状态条只有 30px，多一条进度条就得从列表里抠。
    let one = 1.0 / ppp;
    let r = ui.max_rect();
    let seamed = egui::Rect::from_min_size(r.left_top(), egui::vec2(r.width(), one));
    ui.painter().rect_filled(seamed, 0.0, theme::DOCK);

    let mut cancel = false;
    ui.horizontal_centered(|ui| {
        // 正在往这一栏搬东西：说的是进度，不是选中项。
        // 那一刻用户唯一关心的是「还有多久」，别的信息都是噪音。
        if let Some(t) = &f.tx {
            // 两个阶段分开算：写入阶段看 bytes_done，校验阶段看 verify_done。
            // 混在一起的话，「写 4 GB + 读回核 4 GB」会让百分比冲到 200%。
            let verifying = t.phase == platform::Phase::Verifying;
            let done = if verifying { t.verify_done } else { t.bytes_done };
            let pct = if t.bytes_total > 0 {
                (done as f32 / t.bytes_total as f32).clamp(0.0, 1.0)
            } else if t.items_total > 0 {
                (t.items_done as f32 / t.items_total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            // 左半边说「在做什么」：拖过去的是迁移，粘贴的是写入。
            // 这两个词比「复制中」准——用户拖过去的那一刻，他心里的动作是「搬」。
            // 校验要单说：那时界面「不动了」，用户有权知道不是在卡。
            let what = if verifying {
                l.t("校验中", "Verifying")
            } else {
                match t.via {
                    Some(transfer::Via::Drag) => l.t("文件迁移中", "Moving files"),
                    Some(transfer::Via::Paste) => l.t("文件写入中", "Writing files"),
                    None => l.t("文件搬运中", "Transferring files"),
                }
            };
            ui.label(RichText::new(what).small().color(theme::TEXT));
            if !t.cur_name.is_empty() {
                sep(ui);
                // 文件名截短：状态条一行放不下长名字，而进度条不能被挤没
                let mut short = t.cur_name.clone();
                if short.chars().count() > 22 {
                    short = short.chars().take(21).collect::<String>() + "…";
                }
                ui.label(RichText::new(short).small().color(theme::FAINT));
            }
            if t.items_total > 1 {
                sep(ui);
                ui.label(
                    RichText::new(format!("{}/{}", t.items_done + 1, t.items_total))
                        .small()
                        .monospace()
                        .color(theme::FAINT),
                );
            }
            if t.speed > 0.0 && !verifying {
                sep(ui);
                let remain = t.bytes_total.saturating_sub(t.bytes_done);
                let eta = if t.speed > 0.0 {
                    remain as f64 / t.speed
                } else {
                    0.0
                };
                ui.label(
                    RichText::new(format!(
                        "{}/s · 剩 {} · {}",
                        human_size(t.speed as u64),
                        human_size(remain),
                        fmt_eta(eta)
                    ))
                    .small()
                    .monospace()
                    .color(theme::FAINT),
                );
            }

            // 右半边：一个细条 + 百分比 + 取消。
            // 不从右边往左排三个控件，是因为那样百分比的位数一变
            // 进度条就会左右跳；定宽 96px 的条 + 定宽百分比，位置永远不动。
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("取消").size(10.5).color(theme::DIM))
                            .frame(false),
                    )
                    .clicked()
                {
                    cancel = true;
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{:>3.0}%", pct * 100.0))
                        .small()
                        .monospace()
                        .color(theme::DIM),
                );
                ui.add_space(6.0);
                // 细条：3px 高、直角、底是输入框的深色、已完成段用强调色。
                // 刻意做得很窄——它是状态条上的一个注脚，不是要抢视线的控件。
                let (bar, _) = ui.allocate_exact_size(egui::vec2(120.0, 2.0), Sense::hover());
                let pn = ui.painter();
                pn.rect_filled(bar, 0.0, theme::FIELD_BORDER);
                if pct > 0.0 {
                    pn.rect_filled(
                        egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * pct, bar.height())),
                        0.0,
                        theme::OK,
                    );
                }
            });
        } else if f.n_marks > 1 {
            ui.label(
                RichText::new(match lang {
                    Lang::Zh => format!("已选 {} 项", f.n_marks),
                    Lang::En => format!("{} selected", f.n_marks),
                })
                    .small()
                    .color(theme::TEXT),
            );
            if f.marks_files > 0 {
                sep(ui);
                ui.label(
                    RichText::new(match lang {
                        Lang::Zh => format!("{} 个文件", f.marks_files),
                        Lang::En => format!("{} files", f.marks_files),
                    })
                        .small()
                        .color(theme::FAINT),
                );
                sep(ui);
                ui.label(
                    RichText::new(human_size(f.marks_bytes))
                        .small()
                        .monospace()
                        .color(theme::FAINT),
                );
            }
        } else if let Some(s) = &f.sel {
            // —— 定宽列 ——
            //
            // 以前是流式排（`名字 · 类型 · 大小 · 时间 · 来源 · xxx 创建 · 读过 …`），
            // 每段宽度随内容变，于是点不同文件时后面那几段集体左右窜，
            // 眼睛定不住位置，一栏一个样。
            //
            // 现在名字吃掉剩余宽度、其余全部定宽：名字再怎么长，
            // 类型/大小/时间/来源/行为这五段的起点永远在同一个 x 上。
            // 用 max_rect 而不是 available_width()：这一行左侧已经排过别的东西
            // （搬运态的进度那一段），available 会少给一截——实测少了 147px，
            // 名字列只剩 82，长文件名全被截掉。
            let full = ui.max_rect().width() - 16.0;
            // 这些数是在「左栏 ≈640 逻辑像素」这个真实宽度下配出来的：
            // 五列 + 间距一共 446，剩下的约 184 留给名字。
            // 第一版按 52/68/82/128/170 + 10 间距给了 550，名字只剩 80，
            // 长一点的文件名整个被截成「记录系统测试-2026…」。
            const C_TYPE: f32 = 44.0;
            const C_SIZE: f32 = 56.0;
            const C_TIME: f32 = 70.0;
            const C_SRC: f32 = 104.0;
            const GAP: f32 = 8.0;
            ui.spacing_mut().item_spacing.x = GAP;
            let name_w =
                (full - C_TYPE - C_SIZE - C_TIME - C_SRC - GAP * 4.0).max(80.0);

            let dbg_cols = std::env::var("SKYARC_DEBUG_FOOT").is_ok();
            let cell = |ui: &mut Ui, w: f32, txt: &str, col: Color32, mono: bool| {
                let mut rt = RichText::new(txt).small().color(col);
                if mono {
                    rt = rt.monospace();
                }
                let r = ui.add_sized([w, 16.0], egui::Label::new(rt).truncate());
                if dbg_cols {
                    eprintln!("[foot] x={:7.2} w={:5.1} {:?}", r.rect.min.x, w, txt);
                }
                r
            };

            cell(ui, name_w, &s.name, theme::TEXT, false);
            let kind = if s.is_link {
                l.t("链接", "Link")
            } else {
                kind_of(&s.name, s.is_dir)
            };
            cell(ui, C_TYPE, kind, theme::FAINT, false);
            // 目录没有大小，留空占位——有和没有都不能让后面那几列位移
            let size_txt = if s.is_dir {
                String::new()
            } else {
                human_size(s.size)
            };
            cell(ui, C_SIZE, &size_txt, theme::FAINT, true);
            cell(ui, C_TIME, &human_time(s.mt), theme::FAINT, false);

            let (src_txt, src_col) = match s.origin {
                Origin::Personal => (
                    match lang {
                        Lang::Zh => format!("个人：{}", user_name()),
                        Lang::En => format!("Personal: {}", user_name()),
                    },
                    Origin::Personal.color(),
                ),
                _ => (s.origin.label().to_string(), s.origin.color()),
            };
            cell(ui, C_SRC, &src_txt, src_col, false);

        } else {
            ui.label(
                RichText::new(match lang {
                    Lang::Zh => format!("{} 项", f.n_entries),
                    Lang::En => format!("{} items", f.n_entries),
                })
                    .small()
                    .color(theme::FAINT),
            );
        }

        if let Some((msg, is_err)) = &f.notice {
            // 提示四秒后自己消失，靠的是到点重绘一次
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(400));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(msg)
                        .small()
                        .color(if *is_err { theme::DANGER } else { theme::OK }),
                );
            });
        }
    });
    cancel
}

/// 每栏在内容区里的矩形。顺序固定：
///   单栏 → [0]
///   两栏 → [左, 右]
///   三栏 → [左, 中, 右]
///
/// 缝从总量里先扣掉再分。不扣的话最后一栏会被缝挤出内容区，
/// 「右侧窗体超出软件界面」就是这么来的。
fn layout_rects(
    layout: PaneLayout,
    area: egui::Rect,
    split: f32,
    split2: f32,
    gap: f32,
    snap: &dyn Fn(f32) -> f32,
) -> Vec<egui::Rect> {
    let h = area.height();
    let mk = |x: f32, y: f32, w: f32, ht: f32| {
        egui::Rect::from_min_size(area.min + egui::vec2(x, y), egui::vec2(w, ht))
    };
    match layout {
        PaneLayout::One => vec![area],
        PaneLayout::Two => {
            let cw = area.width() - gap;
            let lw = snap(cw * split);
            vec![mk(0.0, 0.0, lw, h), mk(lw + gap, 0.0, cw - lw, h)]
        }
        PaneLayout::Three => {
            let cw = area.width() - gap * 2.0;
            let w0 = snap(cw * split.min(split2 - 0.05).max(0.08));
            let w1 = snap(cw * split2.max(split + 0.05).min(0.92)) - w0;
            let w1 = w1.max(60.0);
            let w2 = (cw - w0 - w1).max(60.0);
            vec![
                mk(0.0, 0.0, w0, h),
                mk(w0 + gap, 0.0, w1, h),
                mk(w0 + gap * 2.0 + w1, 0.0, w2, h),
            ]
        }
    }
}
impl App {
    /// 自绘标题栏：与哨兵同一套（34px / CHROME 底 / 手画窗口按钮）。
    fn title_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        // 有没有活干：搬运 / 校验进行中就为真。
        // 这个值决定「点关闭」是直接退还是先问一句。
        let busy = self.tx.snapshot().active;
        let tray_ok = self.tray_ok;
        let mut confirm_close = false;
        let mut hide_to_tray = false;
        // 高度必须按**物理**像素取整。
        // TITLE_H=34 逻辑 × 1.333 = 45.33 物理，底边落在半像素上，
        // frame 那一行被抗锯齿糊成 47/30 两行——看上去像「标题栏下面有条线」，
        // 而那条线在规矩里不该存在（标题栏和工具栏是同一层 chrome）。
        let ppp_top = ctx.pixels_per_point();
        let title_h = ((TITLE_H * ppp_top).round() / ppp_top).max(TITLE_H);
        // 再多要 1 个物理像素。
        //
        // 两个 Panel::top 相邻时，egui 会在中间留一道 1px 的缝，露出底下的 DOCK。
        // 那条缝在规矩里不存在——标题栏和工具栏是同一层 chrome，
        // PhotoCraft 那种「靠缝分层」说的是卡片之间，不是同一层内部。
        // 可是它就在那儿：实测 y=43 是 47(抗锯齿)、y=44 是 30(DOCK)。
        // 让标题栏多吃一像素把缝盖住，比在它下面补一条假线干净。
        let title_h = title_h + 1.0 / ppp_top;
        egui::Panel::top("titlebar")
            .exact_size(title_h)
            .frame(
                Frame::NONE
                    .fill(theme::CARD)
                    .inner_margin(Margin::symmetric(10, 4)),
            )
            .show(ui, |ui| {
                // 和 tools、term 同一个坑：frame 只填内容高度，
                // 底部会漏一行 dock 色，被当成「标题栏下面有条分隔线」。
                // 这条空间里不该有线——标题栏和工具栏是同一层 chrome，
                // PhotoCraft 的规矩是靠缝分层，不是靠描边。
                let mr = ui.max_rect();
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        pos2(mr.min.x - 10.0, mr.min.y - 4.0),
                        pos2(mr.max.x + 10.0, mr.max.y + 4.0),
                    ),
                    0.0,
                    theme::CARD,
                );
                let full = ui.available_rect_before_wrap();
                // 先注册拖动区（底层），再放控件（上层）——反过来的话按钮点不动。
                let drag = ui.interact(full, ui.id().with("title_drag"), Sense::click_and_drag());
                if drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                }

                ui.horizontal_centered(|ui| {
                    // 应用图标：跟托盘/桌面用的是同一张图（assets/icon-128.png，
                    // 由 Skynet-Club-files-logo.svg 用 rsvg-convert 导出）。
                    // 这里用 128 的图而不是 34 的：这块屏是 1.5~2 倍缩放，
                    // 17 个点的位置实际要 26~34 像素，图小了会糊。
                    let tex = self
                        .icon_tex
                        .get_or_insert_with(|| load_app_icon(ui.ctx()))
                        .clone();
                    ui.add(egui::Image::new((tex.id(), vec2(17.0, 17.0))));

                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(self.lang.t("天网·文件管理器", "Skynet Files"))
                            .size(12.5)
                            .color(theme::TEXT),
                    );

                    // 域名就是入口：平时和副标题同灰度，悬停提亮、光标变手型。
                    // 不用下划线、不加颜色——涛哥的规矩，状态由控件本身承担。
                    let hot = self.link_hot;
                    let link = ui
                        .add(
                            egui::Label::new(
                                RichText::new("· Skynet.Club")
                                    .size(10.5)
                                    .color(if hot { theme::TEXT } else { theme::FAINT }),
                            )
                            .sense(Sense::click()),
                        )
                        .on_hover_text("打开 skynet.club");
                    if link.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if link.hovered() != self.link_hot {
                        self.link_hot = link.hovered();
                        ui.ctx().request_repaint();
                    }
                    if link.clicked() {
                        platform::open_url("https://skynet.club");
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if win_button(ui, WinBtn::Close) {
                            // 三种情况，顺序不能乱：
                            //
                            //   1. 有活干 → 先问（搬运中途被杀会留下 .part）
                            //   2. 有托盘 → 收进托盘（这是他点 X 期待的结果，
                            //      文件管理器关掉就不该退进程）
                            //   3. 没托盘 → 老实关闭（不能藏，藏了就找不回来）
                            if busy {
                                confirm_close = true;
                            } else if tray_ok {
                                hide_to_tray = true;
                            } else {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                        if win_button(ui, WinBtn::Max) {
                            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                        }
                        if win_button(ui, WinBtn::Min) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        vsep(ui);
                        let lang_hint = self.lang.t("切换语言 / Switch language", "Switch language / 切换语言");
                        if lang_button(ui, self.lang, lang_hint) {
                            self.lang = self.lang.toggle();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                                self.lang.title().to_string(),
                            ));
                        }
                    });
                });
            });

        // 点关闭那一刻只置标记，真正决定在下面：有活就弹确认框，
        // 没活就直接退（在 update 末尾统一处理）。
        if confirm_close {
            self.confirm_close = true;
        }
        if hide_to_tray {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            // 第一次收进托盘时提一句，免得人以为程序被关掉了
            self.note_ok("已收进托盘，点托盘图标可以回来");
        }
    }

    /// 通栏工具栏：文件操作 + 显示开关。
    fn toolbar(&mut self, ui: &mut Ui) {
        let l = self.lang;
        // 与哨兵的 top_bar 同一套：DOCK 底 + SEP 描边 + 左右 14 内边距。
        // 三个工具并排放着要像一家人，差一层底色就会显得不是一套。
        // 标题栏 + 工具栏的总高必须落在**物理**像素的整数边界上。
        // 只把工具栏设成整数逻辑像素还不够：这块屏是分数缩放（1.29 倍），
        // 34 + 44 = 78 逻辑 × 1.29 = 100.6 物理，缝的起点就在半像素上，
        // 无论缝多窄都会被抗锯齿糊成 2px。
        let ppp_top = ui.ctx().pixels_per_point();
        let chrome_top = ((TITLE_H + TOOLS_H) * ppp_top).round() / ppp_top;
        // 和 titlebar 里同一个取整：两处必须算出同一个 title_h，
        // 否则工具栏会重叠或漏一条缝。
        let title_h = ((TITLE_H * ppp_top).round() / ppp_top).max(TITLE_H);
        let tools_h = chrome_top - title_h;
        if std::env::var("SKYARC_DEBUG_DPI").is_ok() {
            eprintln!(
                "PPP={ppp_top} TITLE_H={TITLE_H} TOOLS_H={TOOLS_H} chrome_top={chrome_top} tools_h={tools_h}"
            );
        }
        egui::Panel::top("tools")
            .exact_size(tools_h)
            .frame(
                // chrome == card（#32）：PhotoCraft 里工具栏和面板是同色的，
                // 靠的是「边框 = dock 色」这条缝来分层，不是靠不同灰度。
                // 不画描边：描边占 1px，会让这一条缝比两栏之间的分割线宽一像素。
                Frame::NONE
                    .fill(theme::CARD)
                    .inner_margin(Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
            // 先把整块铺满：Panel 的 frame 只填到内容底部，内容比 exact_size
            // 矮的时候下面会漏一条 dock 色空带，那条空带会被当成缝。
            let full = ui.max_rect();
            ui.painter().rect_filled(full, 0.0, theme::CARD);
            ui.add_space(4.0);
            // 一条通栏：全图标。图标之间 2px，分组之间一条发丝线。
            // 混着文字按钮会让这一排高低不齐——文字按钮有 4px 纵向内边距，
            // 图标按钮没有，两者并排必然错位。
            ui.horizontal(|ui| {
                // 图标之间 4px：2px 时一排图标糊成一串，分不清是几个按钮
                ui.spacing_mut().item_spacing.x = 4.0;
                let has_sel = self.pane_ref(self.active).has_target();
                let has_clip = !self.clip.paths.is_empty() || platform::clipboard_has_files();

                // 撤销放最左：它是「对刚才那一步」的动作，不属于选中项
                let undo_hint = match self.undo.back() {
                    Some(op) => format!("{}: {}  Ctrl+Z", l.t("撤销", "Undo"), op.label),
                    None => l.t("没有可撤销的操作", "Nothing to undo").to_string(),
                };
                if svg_icons::button(ui, &mut self.icons, "undo-2", !self.undo.is_empty(), &undo_hint) {
                    self.do_undo();
                }
                vsep(ui);

                if svg_icons::button(ui, &mut self.icons, "copy", has_sel, l.t("复制  Ctrl+C", "Copy  Ctrl+C")) {
                    self.do_copy();
                }
                if svg_icons::button(ui, &mut self.icons, "scissors", has_sel, l.t("剪切  Ctrl+X", "Cut  Ctrl+X")) {
                    self.do_cut();
                }
                if svg_icons::button(ui, &mut self.icons, "clipboard-paste", has_clip, l.t("粘贴  Ctrl+V", "Paste  Ctrl+V")) {
                    self.do_paste();
                }
                vsep(ui);
                if svg_icons::button(
                    ui,
                    &mut self.icons,
                    "trash-2",
                    has_sel,
                    l.t("删除  Delete 移入回收站 / Shift+Delete 永久删除", "Delete  Delete to Recycle Bin / Shift+Delete permanently"),
                ) {
                    self.do_delete(false);
                }
                if svg_icons::button(ui, &mut self.icons, "folder-plus", true, l.t("新建目录  Ctrl+Shift+N / F7", "New folder  Ctrl+Shift+N / F7")) {
                    self.do_new_dir();
                }
                vsep(ui);
                let term_on = self.term.as_ref().map(|t| t.open).unwrap_or(false);
                if svg_icons::toggle(
                    ui,
                    &mut self.icons,
                    "terminal",
                    term_on,
                    l.t("终端  Ctrl+`（内嵌，跟着窗格走）", "Terminal  Ctrl+` (embedded, follows active pane)"),
                ) {
                    self.toggle_term();
                }
                if svg_icons::button(ui, &mut self.icons, "link", has_sel, l.t("复制完整路径  Ctrl+Shift+C", "Copy full path  Ctrl+Shift+C")) {
                    let ctx = ui.ctx().clone();
                    self.do_copy_path(&ctx);
                }
                if svg_icons::button(ui, &mut self.icons, "lock", has_sel, l.t("权限  chmod", "Permissions  chmod")) {
                    self.open_perm();
                }
                vsep(ui);

                // 显示开关：也全是图标。勾选框是唯一还带文字的地方，
                // 而文字会把这一排撑高——所以改成图标 toggle + tooltip。
                if svg_icons::toggle(
                    ui,
                    &mut self.icons,
                    "eye",
                    self.filters.show_hidden,
                    l.t("显示隐藏文件", "Show hidden files"),
                ) {
                    self.filters.show_hidden = !self.filters.show_hidden;
                }
                if svg_icons::toggle(
                    ui,
                    &mut self.icons,
                    "clock",
                    self.filters.only_recent,
                    l.t("只看 24 小时内改过的", "Modified in last 24 hours"),
                ) {
                    self.filters.only_recent = !self.filters.only_recent;
                }
                // 时钟右边加一条竖线：「显示/筛选」这一组到这里结束，
                // 后面四个色块是「着色」的另一组。
                vsep(ui);
                if swatch_toggle(ui, Origin::System, self.filters.tint_system, l.t("系统文件着色", "Color system files")) {
                    self.filters.tint_system = !self.filters.tint_system;
                }
                if swatch_toggle(ui, Origin::Personal, self.filters.tint_personal, l.t("个人文件着色", "Color personal files")) {
                    self.filters.tint_personal = !self.filters.tint_personal;
                }
                if swatch_toggle(ui, Origin::Software, self.filters.tint_software, l.t("软件包文件着色", "Color software files")) {
                    self.filters.tint_software = !self.filters.tint_software;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // 最右是刷新，搜索紧挨着它左边
                    if svg_icons::button(
                        ui,
                        &mut self.icons,
                        "keyboard",
                        true,
                        l.t("查看快捷键  F1", "Keyboard shortcuts  F1"),
                    ) {
                        self.shortcuts_open = true;
                    }
                    if svg_icons::button(ui, &mut self.icons, "refresh-cw", true, l.t("刷新  F5", "Refresh  F5")) {
                        self.load_all();
                    }
                    ui.add_space(8.0);

                // 布局：单栏 / 左右 / 左中右。
                // 用 toggle 而不是普通按钮——「现在是几栏」得能一眼看出来，
                // 四个一样的按钮并排，不标出当前那个就等于要用户自己数。
                let mut want: Option<PaneLayout> = None;
                // 这一串现在排在 right_to_left 里（刷新和搜索之间），
                // 布局是从右往左摆的，所以数组要反着给，视觉上才是
                // 单栏 → 两栏 → 三栏 从左到右。正着给会打成
                // 「田 / 三 / 二 / 单」，看着像排错了。
                for (lay, icon, hint) in [
                    (PaneLayout::Three, "columns-3", l.t("三栏（左中右）", "Three panes (left/center/right)")),
                    (PaneLayout::Two, "columns-2", l.t("两栏（左右）", "Two panes (left/right)")),
                    (PaneLayout::One, "square", l.t("单栏", "One pane")),
                ] {
                    if svg_icons::toggle(ui, &mut self.icons, icon, self.layout == lay, hint) {
                        want = Some(lay);
                    }
                }
                if let Some(lay) = want {
                    // 三栏默认三等分：两栏留下的 0.5 会让中间那栏只剩一条缝，
                    // 看着像「三栏坏了」，其实只是比例还是上一次的
                    if lay == PaneLayout::Three && self.layout != PaneLayout::Three {
                        self.split = 1.0 / 3.0;
                        self.split2 = 2.0 / 3.0;
                    }
                    self.layout = lay;
                    // 换布局不动目录：新增的窗格保留它原来的位置，
                    // 已经打开的目录不会因为切一次布局就丢掉
                    self.load_all();
                }
                    ui.add_space(8.0);

                    // 搜索：与地址栏同一套控件语言（凹底、直角、图标）
                    let qw = 200.0;
                    ui.allocate_ui_with_layout(
                        vec2(qw, 22.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            Frame::NONE
                                .fill(theme::FIELD)
                                .stroke(Stroke::new(1.0, theme::FIELD_BORDER))
                                .corner_radius(CornerRadius::same(theme::RADIUS_SM))
                                .inner_margin(Margin::symmetric(7, 2))
                                .show(ui, |ui| {
                                    ui.horizontal_centered(|ui| {
                                        let (ir, _) = ui
                                            .allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                                        svg_icons::paint(
                                            ui.painter(),
                                            ui.ctx(),
                                            &mut self.icons,
                                            "search",
                                            ir,
                                            theme::FAINT,
                                        );
                                        ui.add_space(3.0);
                                        let _ = ui.add_sized(
                                            [qw - 56.0, 18.0],
                                            egui::TextEdit::singleline(&mut self.query)
                                                .frame(Frame::NONE)
                                                .hint_text(l.t("模糊搜索", "Search")),
                                        );
                                        if !self.query.is_empty() {
                                            let (cr, r) = ui.allocate_exact_size(
                                                vec2(14.0, 14.0),
                                                Sense::click(),
                                            );
                                            let p = ui.painter();
                                            let c = cr.center();
                                            let col = if r.hovered() {
                                                theme::TEXT
                                            } else {
                                                theme::FAINT
                                            };
                                            let st = Stroke::new(1.1, col);
                                            p.line_segment(
                                                [c + vec2(-3.0, -3.0), c + vec2(3.0, 3.0)],
                                                st,
                                            );
                                            p.line_segment(
                                                [c + vec2(3.0, -3.0), c + vec2(-3.0, 3.0)],
                                                st,
                                            );
                                            if r.clicked() {
                                                self.query.clear();
                                            }
                                        }
                                    });
                                });
                        },
                    );
                });
            });
            ui.add_space(4.0);
            // 把剩下的高度吃掉。Panel 的 frame 只填到内容底部，内容比
            // exact_size 矮一截时，下面会漏出一条 dock 色的空带——
            // 那条空带会被当成「缝」，于是这条缝比别处宽 1px。
            let rest = ui.available_height();
            if rest > 0.0 {
                ui.add_space(rest);
            }
        });
    }

    /// 这一栏当前可见的下标。命中缓存时只复制一个 Arc。
    fn visible_cached(
        &mut self,
        i: usize,
        f: Filters,
        query: &str,
    ) -> std::sync::Arc<Vec<usize>> {
        let key = VisKey {
            query: query.to_string(),
            hidden: f.show_hidden,
            recent: f.only_recent,
            sort: self.panes[i].sort,
            sort_desc: self.panes[i].sort_desc,
            ver: self.entries_ver,
        };
        if let Some((k, v)) = &self.vis_cache[i] {
            if *k == key {
                return std::sync::Arc::clone(v);
            }
        }
        let v = std::sync::Arc::new(visible_indices(&self.panes[i], f, query));
        self.vis_cache[i] = Some((key, std::sync::Arc::clone(&v)));
        v
    }

    /// 当前界面长什么样，序列化成一行 JSON。
    fn state_json(&self) -> String {
        let panes: Vec<serde_json::Value> = self
            .panes
            .iter()
            .map(|p| {
                serde_json::json!({
                    "cwd": p.cwd.to_string_lossy(),
                    "view": match p.view {
                        ViewMode::List => "list",
                        ViewMode::Grid => "grid",
                    },
                })
            })
            .collect();
        let v = serde_json::json!({
            "layout": self.layout.as_str(),
            "panes": panes,
            "split": self.split,
            "split2": self.split2,
            "window": [self.win_size.x, self.win_size.y],
            "lang": self.lang.as_str(),
        });
        serde_json::to_string(&v).unwrap_or_default()
    }

    /// 有变化就存，但最快一秒一次。
    ///
    /// 拖动分割线时状态每帧都在变，每帧写盘等于让磁盘一直转；
    /// 而完全不节流又会丢最后一次。所以：变了才写、最多一秒一次，
    /// 再加上退出时无条件写一次（见 Drop）。
    fn persist_maybe(&mut self) {
        // 测试里不落盘。
        if cfg!(test) {
            return;
        }
        let now = self.state_json();
        if now == self.last_state {
            return;
        }
        if self.state_at.elapsed().as_millis() < 1000 {
            return;
        }
        self.write_state(&now);
    }

    fn write_state(&mut self, json: &str) {
        let path = state_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::write(&path, json).is_ok() {
            self.last_state = json.to_string();
            self.state_at = std::time::Instant::now();
        }
    }

    /// 启动时把上次的样子摆回来。
    ///
    /// 目录不在了就退回主目录——用户可能刚把那个盘拔了、或者删了那个文件夹。
    /// 这里不报错、不弹窗：启动时弹一个「上次的目录不在了」只会让人困惑。
    fn restore_state(&mut self) {
        let Some(st) = load_state() else {
            // 从来没有过 state.json = 第一次跑这个程序
            return;
        };

        if let Some(s) = st.get("lang").and_then(|v| v.as_str()) {
            self.lang = Lang::from_str(s);
        }
        if let Some(s) = st.get("layout").and_then(|v| v.as_str()) {
            if let Some(l) = PaneLayout::from_str(s) {
                self.layout = l;
            }
        }
        if let Some(panes) = st.get("panes").and_then(|v| v.as_array()) {
            for (i, p) in panes.iter().enumerate() {
                if i >= 4 {
                    break;
                }
                let Some(cwd) = p.get("cwd").and_then(|v| v.as_str()) else {
                    continue;
                };
                // 只恢复「存在且可读」的目录。旧状态里可能留着 ACL 拒绝访问的
                // 主目录；照单全收的话，窗口一出现底栏就是一条红色权限错误。
                let path = PathBuf::from(cwd);
                if !readable_dir(&path) {
                    continue;
                }
                let pane = &mut self.panes[i];
                pane.cwd = path.clone();
                pane.input = path.to_string_lossy().into_owned();
                pane.history = vec![path];
                pane.hist_pos = 0;
                if let Some(v) = p.get("view").and_then(|v| v.as_str()) {
                    pane.view = if v == "list" {
                        ViewMode::List
                    } else {
                        ViewMode::Grid
                    };
                }
            }
        }
        let f = |k: &str, d: f32| st.get(k).and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(d);
        self.split = f("split", self.split).clamp(0.15, 0.85);
        self.split2 = f("split2", self.split2).clamp(0.15, 0.9);
    }

    /// 拍一份状态条快照。必须在 take 拿窗格之前调用。
    fn foot_info(&self, side: usize) -> FootInfo {
        let pane = self.pane_ref(side);
        let (mut marks_bytes, mut marks_files) = (0u64, 0usize);
        for &i in &pane.marks {
            if let Some(e) = pane.entries.get(i) {
                if !e.is_dir {
                    marks_bytes += e.size;
                    marks_files += 1;
                }
            }
        }
        let sel = pane.cursor.and_then(|i| pane.entries.get(i)).map(|e| SelInfo {
            name: e.name.clone(),
            is_dir: e.is_dir,
            is_link: e.is_link,
            size: e.size,
            mt: e.modified,
            origin: e.origin,
        });
        // 提示只挂激活窗格那一条，否则左右两条同时闪同一句话
        let notice = if side == self.active {
            self.notice
                .as_ref()
                .filter(|(_, _, at)| at.elapsed().as_secs() < 4)
                .map(|(m, e, _)| (m.clone(), *e))
        } else {
            None
        };
        // 正在往这一栏写东西时，状态条改说搬运——那一刻用户关心的是进度，
        // 不是光标停在哪一行
        let snap = self.tx.snapshot();
        let tx = if snap.active && snap.dest_pane == side {
            Some(snap)
        } else {
            None
        };
        FootInfo {
            n_entries: pane.entries.len(),
            n_marks: pane.marks.len(),
            marks_bytes,
            marks_files,
            sel,
            notice,
            tx,
        }
    }

    /// 内嵌终端面板。
    ///
    /// 用 take 把 Term 挪出来画，避免和 self 的其它字段同时可变借用；
    /// 画完放回去。这是本文件里第三次用这个手法（窗格也一样）。
    fn term_panel(&mut self, ui: &mut Ui) {
        let Some(mut t) = self.term.take() else {
            // 起不来的时候也要有一块东西出现，写清楚为什么。
            //
            // 之前这里直接 return，用户按 Ctrl+` 屏幕毫无变化 —— 他能得出的
            // 唯一结论是「终端功能没做」。而真实原因（这台机器上没有可用
            // shell / 那个目录不存在）本来是可以自己修的。
            if let Some(err) = self.term_err.clone() {
                self.term_error_panel(ui, &err);
            }
            return;
        };
        if !t.open {
            self.term = Some(t);
            return;
        }
        t.pump();

        let mut t2 = self.term2.take();
        if let Some(x) = &mut t2 {
            x.pump();
            if !x.open || !x.alive() {
                t2 = None;
            }
        }

        let mut close = false;
        let mut toggle_second = false;
        let mut split = self.term_split;
        // 面包屑点到的目标。闭包里不能直接 cd（借的是 t.dir），先存下来。
        let mut nav1: Option<PathBuf> = None;
        let mut nav2: Option<PathBuf> = None;
        let icons = &mut self.icons;
        let two = t2.is_some();
        // X 和两窗钮占的宽度。单窗和两窗都要留出来，
        // 否则面包屑会画到按钮底下——面包屑是「放不下就截断」，
        // 于是最后一级莫名消失，看着像路径错了。
        const BTNS_W: f32 = 62.0;

        let term_resp = egui::Panel::bottom("term")
            .resizable(true)
            .default_size(250.0)
            .min_size(90.0)
            .frame(
                Frame::NONE
                    .fill(theme::BG)
                    .inner_margin(Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                // Panel 的 frame 只填到内容底部，内容比 default_size 矮时
                // 上半截会露出底层卡片色——实测标题行那 42px 是 CARD(#32)，
                // 只有下面终端内容才是 BG(#1e)。纵向于是变成
                // CARD → 深线 → CARD → BG 三段，和文件区外框根本不是一套。
                // 先整块铺满，再画顶边。
                let full = ui.max_rect();
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        pos2(full.min.x - 12.0, full.min.y - 6.0),
                        pos2(full.max.x + 12.0, full.max.y + 6.0),
                    ),
                    0.0,
                    theme::BG,
                );
                // 顶边一条：和窗格之间的分割线同色同宽（SEAM / 2 物理像素）。
                // 整套界面的「分割」只有一种样子，这条不能例外。
                // 顶边那条线不在这里画。
                //
                // 试过在 panel 内画：`Panel::bottom` 的 rect 从 734 起，
                // 往上的 2px 属于 central panel 的地盘，而 body 是后画的，
                // 一画就把线盖掉了——截图里 y=732/733 是干净的 CARD。
                // 统一挪到 update 末尾用 layer 画，见 draw_seams()。

                // 一排按钮：X 最右，两窗钮在它左边。
                // 单窗和两窗共用这一段，只是在哪一行调用的问题。
                let buttons = |ui: &mut Ui,
                               icons: &mut svg_icons::Icons,
                               close: &mut bool,
                               toggle: &mut bool,
                               two: bool| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // 15 而不是 24：这一行本来就矮，24 的按钮把路径挤得没地方，
                        // 视觉重量也和旁边那行小字不搭。缩到 15（-37.5%）刚好精致，
                        // 热区仍然是 24 见方（button_resp_sized 里单独扩的）。
                        const S: f32 = 15.0;
                        if svg_icons::button_resp_sized(ui, icons, "x", true, "关闭终端", S).1 {
                            *close = true;
                        }
                        let hint = if two { "回到单窗" } else { "两个终端并排" };
                        if svg_icons::button_resp_sized(ui, icons, "columns-2", true, hint, S).1 {
                            *toggle = true;
                        }
                    });
                };

                if let Some(x) = &mut t2 {
                    // —— 左右两只，中间一条能拖的分割线 ——
                    //
                    // 没有独立的标题行：每个终端自己头顶上就一行
                    // 「终端 1  路径」，关掉面板的按钮放在最后一格的右端。
                    // 以前是「一行总标题 + 每格一行路径条」，空着一整行只写「终端」两个字。
                    let avail = ui.available_rect_before_wrap();
                    let bar_w = 6.0;
                    let usable = (avail.width() - bar_w).max(200.0);
                    let left_w = (usable * split).clamp(120.0, usable - 120.0);
                    let lrect =
                        egui::Rect::from_min_size(avail.min, vec2(left_w, avail.height()));
                    let brect = egui::Rect::from_min_size(
                        pos2(avail.min.x + left_w, avail.min.y),
                        vec2(bar_w, avail.height()),
                    );
                    let rrect = egui::Rect::from_min_size(
                        pos2(brect.max.x, avail.min.y),
                        vec2(usable - left_w, avail.height()),
                    );
                    ui.allocate_exact_size(
                        vec2(avail.width(), avail.height()),
                        Sense::hover(),
                    );

                    ui.scope_builder(egui::UiBuilder::new().max_rect(lrect), |ui| {
                        ui.horizontal(|ui| {
                            // 8px 是 draw_term 里文字距面板左沿的偏移。
                            // 不补这一段，「终端」会比下面的提示符左出一截，
                            // 一眼就能看出两行不是一个坐标系。
                            ui.add_space(8.0);
                            ui.label(RichText::new("终端 1").small().color(theme::FAINT));
                            let w = (ui.available_width() - 6.0).max(60.0);
                            nav1 = crumb_bar(ui, &t.dir, w, 15.0);
                        });
                        draw_term(&mut t, ui);
                    });
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rrect), |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            ui.label(RichText::new("终端 2").small().color(theme::FAINT));
                            let w = (ui.available_width() - BTNS_W).max(60.0);
                            nav2 = crumb_bar(ui, &x.dir, w, 15.0);
                            buttons(ui, icons, &mut close, &mut toggle_second, two);
                        });
                        draw_term(x, ui);
                    });

                    // 拖动条：平时 2 物理像素的发丝线，悬停/拖动提亮。
                    // 第一版非悬停用 theme::SEP(#1e1e1e)，而底色就是 #1e1e1e——
                    // 线等于不存在，用户不知道往哪拖。
                    let resp = ui.interact(brect, ui.id().with("term_split"), Sense::drag());
                    let hot = resp.hovered() || resp.dragged();
                    if hot {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }
                    let mid = brect.center().x;
                    // 1 **物理**像素：2.0 逻辑像素在 1.33 缩放下会画成 3 个物理像素，
                    // 比文件区那两道竖线粗一倍。除以 ppp 才是真的 1px。
                    let hair = 1.0 / ui.ctx().pixels_per_point();
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(
                            pos2(mid, brect.min.y),
                            vec2(hair, brect.height()),
                        ),
                        0.0,
                        if hot { theme::DIM } else { theme::SEAM },
                    );
                    if resp.dragged() {
                        split = ((left_w + resp.drag_delta().x) / usable).clamp(0.15, 0.85);
                    }
                } else {
                    // 单窗：整个宽度就一行「终端  路径 ………… ⧉ ✕」
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new("终端").small().color(theme::FAINT));
                        let w = (ui.available_width() - BTNS_W).max(60.0);
                        nav1 = crumb_bar(ui, &t.dir, w, 15.0);
                        buttons(ui, icons, &mut close, &mut toggle_second, two);
                    });
                    draw_term(&mut t, ui);
                }
            });

        if close {
            // 真正关闭：t、t2 都不放回 self.term，函数结束就地 drop（Drop 里会 kill shell）。
            // 之前只设 open=false 是「收起」——界面没了，PowerShell 进程还挂在任务管理器里。
            self.term = None;
            self.term2 = None;
        } else {
            if let Some(p) = nav1 {
                t.cd(&p);
            }
            if let Some(p) = nav2 {
                if let Some(x) = &mut t2 {
                    x.cd(&p);
                }
            }
            self.term = Some(t);
            self.term2 = t2;
        }
        self.term_split = split;
        self.term_rect = Some(term_resp.response.rect);

        if toggle_second {
            if self.term2.is_some() {
                self.term2 = None;
            } else {
                let dir = self.pane_ref(self.active).cwd.clone();
                match term::Term::spawn(&dir, 24, 45) {
                    Ok(x) => self.term2 = Some(x),
                    Err(e) => self.note_err(e),
                }
            }
        }
    }

    /// 终端起不来时显示的那块。给原因、给一条能走的路，不要只写「失败」。
    fn term_error_panel(&mut self, ui: &mut Ui, err: &str) {
        let mut dismiss = false;
        egui::Panel::bottom("term_err")
            .resizable(false)
            .default_size(120.0)
            .frame(
                Frame::NONE
                    .fill(theme::BG)
                    .inner_margin(Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                let full = ui.max_rect();
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        pos2(full.min.x - 12.0, full.min.y - 6.0),
                        pos2(full.max.x + 12.0, full.max.y + 6.0),
                    ),
                    0.0,
                    theme::BG,
                );
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new("终端起不来").small().color(theme::WARN));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("知道了").size(11.0),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            dismiss = true;
                        }
                    });
                });
                ui.add_space(4.0);
                // 原始错误原样显示：它里面有 shell 路径和目录，
                // 这两个正是排查要的全部信息。别做二次加工。
                ui.label(
                    RichText::new(err)
                        .size(11.0)
                        .monospace()
                        .color(theme::DIM),
                );
                ui.add_space(4.0);
                #[cfg(windows)]
                ui.label(
                    RichText::new(
                        "Windows 上会依次找：PowerShell 7（安装版 / Store 版）\
                         → 系统自带 PowerShell 5.1 → PATH 里的 pwsh → cmd.exe。\
                         一个都没找到的话，装一个 PowerShell 7 再按 Ctrl+` 重试。",
                    )
                    .size(10.5)
                    .color(theme::FAINT),
                );
                ui.add_space(4.0);
                // 日志入口做成按钮，不让用户去猜路径。
                //
                // 这个程序在 Windows 上是 GUI 子系统，没有控制台——
                // 也就是说所有 eprintln! 都无处可去。结论是：出问题时
                // 唯一能拿到的证据就是这个文件，那它必须一键可达。
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("打开日志").size(11.0),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        let _ = platform::open_path(std::path::Path::new(&term::log_path()));
                    }
                    ui.label(
                        RichText::new(term::log_path())
                            .size(10.0)
                            .monospace()
                            .color(theme::FAINT),
                    );
                });
                #[cfg(not(windows))]
                ui.label(
                    RichText::new("会按 $SHELL 起；没有就退回 /bin/bash。")
                        .size(10.5)
                        .color(theme::FAINT),
                );
            });
        if dismiss {
            self.term_err = None;
        }
    }

    /// 有活干时点关闭，先问一句。
    ///
    /// 问的不是「确定关闭吗」——那种框用户会条件反射地点掉。要说清楚的是
    /// **关掉会发生什么**：还剩多少项没搬、关掉之后那些文件在哪。
    fn draw_close_confirm(&mut self, ctx: &egui::Context) {
        if !self.confirm_close {
            return;
        }
        let snap = self.tx.snapshot();
        egui::Modal::new(egui::Id::new("close_confirm")).show(ctx, |ui| {
            ui.set_max_width(340.0);
            ui.label(RichText::new("还有文件没搬完").size(13.0).color(theme::TEXT));
            ui.add_space(6.0);

            let doing = match snap.phase {
                platform::Phase::Verifying => "正在校验",
                _ => match snap.via {
                    Some(transfer::Via::Drag) => "正在搬运",
                    Some(transfer::Via::Paste) => "正在写入",
                    None => "正在搬运",
                },
            };
            // 数字只在真有数字时才写。
            // 单项搬运时 items_total 是 0 或 1，写「还剩 0 项」既没信息又像出错。
            let left = snap.items_total.saturating_sub(snap.items_done);
            let line = if snap.cur_name.is_empty() {
                doing.to_string()
            } else if snap.items_total > 1 {
                format!("{doing}：{} · 还剩 {left} 项", snap.cur_name)
            } else {
                format!("{doing}：{}", snap.cur_name)
            };
            ui.label(RichText::new(line).size(11.5).color(theme::DIM));
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "现在关掉，搬家会停在中途——目标目录里会留下写了一半的文件（.part）。\
                     源文件不会丢。",
                )
                .size(11.0)
                .color(theme::FAINT),
            );

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(RichText::new("继续搬").size(11.5)))
                    .clicked()
                {
                    self.confirm_close = false;
                }
                if ui
                    .add(egui::Button::new(RichText::new("仍然关闭").size(11.5)))
                    .clicked()
                {
                    self.confirm_close = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }

    /// 改名用小窗口，不做行内编辑。
    ///
    /// 行内编辑在 egui 里要自己抢焦点、自己处理「点别处算不算取消」，
    /// 一不小心就变成"改了一半没提交"。一个小窗口把这些都交给框架，行为可预期。
    /// 权限对话框：九个 rwx 勾选。系统管理员天天改权限，藏在命令行里不合适。
    fn perm_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.perm.take() else {
            return;
        };
        let l = self.lang;
        let mut apply = false;
        let mut cancel = false;
        let frame = egui::Frame::NONE
            .fill(theme::CARD)
            .stroke(egui::Stroke::new(1.0, theme::CARD_BORDER))
            .inner_margin(egui::Margin::symmetric(20, 18))
            .corner_radius(egui::CornerRadius::same(6));

        let resp = egui::Modal::new(egui::Id::new("perm_modal"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(l.t("权限", "Permissions"))
                            .size(15.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(l.t("关闭", "Close")).size(10.5),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });
                ui.add_space(2.0);
                ui.label(
                    RichText::new(d.path.to_string_lossy())
                        .size(10.5)
                        .monospace()
                        .color(theme::FAINT),
                );
                ui.add_space(10.0);
                egui::Grid::new("permgrid")
                    .num_columns(4)
                    .spacing([18.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("").small());
                        for h in [l.t("读", "Read"), l.t("写", "Write"), l.t("执行", "Execute")] {
                            ui.label(RichText::new(h).size(10.0).color(theme::FAINT));
                        }
                        ui.end_row();

                        // 0o400/0o200/0o100 依次是 属主/组/其他 的 rwx
                        for (who, shift) in [
                            (l.t("属主", "Owner"), 6u32),
                            (l.t("所属组", "Group"), 3),
                            (l.t("其他人", "Others"), 0),
                        ] {
                            ui.label(RichText::new(who).size(11.0));
                            for bit in [2u32, 1, 0] {
                                let flag = d.mode & (bit << shift) != 0;
                                let mut f = flag;
                                if ui.checkbox(&mut f, "").changed() {
                                    if f {
                                        d.mode |= bit << shift;
                                    } else {
                                        d.mode &= !(bit << shift);
                                    }
                                }
                            }
                            ui.end_row();
                        }
                    });
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!("{} · {} · {:o}", d.owner, d.group, d.mode))
                        .size(10.0)
                        .color(theme::FAINT),
                );
                #[cfg(not(unix))]
                {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(l.t(
                            "Windows 使用 ACL；此面板不会修改权限。",
                            "Windows uses ACL; this panel does not change permissions.",
                        ))
                        .size(10.0)
                        .color(theme::WARN),
                    );
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(l.t("应用", "Apply")).size(11.0),
                            )
                            .min_size(vec2(76.0, 26.0)),
                        )
                        .clicked()
                    {
                        apply = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(l.t("取消", "Cancel")).size(11.0),
                            )
                            .min_size(vec2(76.0, 26.0)),
                        )
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });

        if resp.backdrop_response.clicked()
            || ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            cancel = true;
        }

        if apply {
            let path = d.path.clone();
            let mode = d.mode;
            // Windows 没有 chmod。这里不假装成功——直接说清为什么，
            // 比静默什么都不做好（用户会以为改了）。
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                match std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)) {
                    Ok(()) => {
                        self.load_all();
                        self.note_ok(format!("权限已改为 {mode:o}"));
                    }
                    Err(e) => self.note_err(format!("改权限失败：{e}")),
                }
            }
            #[cfg(not(unix))]
            {
                let _ = (path, mode);
                self.note_err(l.t(
                    "Windows 使用 ACL 而不是 rwx，这一项在 Windows 上不生效",
                    "Windows uses ACL instead of rwx; this option has no effect on Windows.",
                ));
            }
            return;
        }
        if !cancel {
            self.perm = Some(d);
        }
    }

    /// F1 / 工具栏键盘图标：弹出快捷键说明。
    fn shortcuts_dialog(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            return;
        }
        const DIALOG_W: f32 = 520.0;
        const KEY_W: f32 = 142.0;
        const DESC_W: f32 = DIALOG_W - 40.0 - KEY_W - 14.0;
        let l = self.lang;
        let mut open = true;
        let frame = egui::Frame::NONE
            .fill(theme::CARD)
            .stroke(egui::Stroke::new(1.0, theme::CARD_BORDER))
            .inner_margin(egui::Margin::symmetric(20, 18))
            .corner_radius(egui::CornerRadius::same(6));

        let resp = egui::Modal::new(egui::Id::new("shortcuts_modal"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(DIALOG_W);
                ui.spacing_mut().item_spacing.y = 2.0;

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(l.t("快捷键", "Keyboard shortcuts"))
                            .size(16.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(l.t("关闭", "Close")).size(11.0),
                                )
                                .min_size(vec2(48.0, 24.0)),
                            )
                            .clicked()
                        {
                            open = false;
                        }
                    });
                });
                ui.add_space(2.0);
                ui.label(
                    RichText::new(l.t(
                        "作用于当前窗格。系统原生菜单跟随 Windows 语言。",
                        "Applies to the active pane. Native menus follow the Windows language.",
                    ))
                    .size(10.5)
                    .color(theme::FAINT),
                );
                ui.add_space(10.0);

                egui::ScrollArea::vertical()
                    .max_height(520.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(DIALOG_W - 8.0);
                        for (idx, g) in SHORTCUT_GROUPS.iter().enumerate() {
                            if idx > 0 {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(8.0);
                            }
                            ui.label(
                                RichText::new(l.t(g.zh, g.en))
                                    .size(11.0)
                                    .strong()
                                    .color(theme::DIM),
                            );
                            ui.add_space(3.0);
                            let row_w = DIALOG_W - 8.0;
                            for it in g.items {
                                let (row, _) = ui.allocate_exact_size(
                                    vec2(row_w, 20.0),
                                    Sense::hover(),
                                );
                                let p = ui.painter();
                                let key = truncate_to_width(it.keys, KEY_W - 8.0);
                                p.text(
                                    row.left_center(),
                                    egui::Align2::LEFT_CENTER,
                                    key,
                                    egui::FontId::monospace(10.5),
                                    theme::ACCENT,
                                );
                                let desc = truncate_to_width(l.t(it.zh, it.en), DESC_W);
                                p.text(
                                    row.left_center() + vec2(KEY_W + 14.0, 0.0),
                                    egui::Align2::LEFT_CENTER,
                                    desc,
                                    egui::FontId::proportional(11.5),
                                    theme::TEXT,
                                );
                            }
                        }
                    });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(
                    RichText::new(l.t(
                        "Esc 关闭 · F1 再次打开",
                        "Esc to close · F1 to reopen",
                    ))
                    .size(10.0)
                    .color(theme::FAINT),
                );
            });

        if resp.backdrop_response.clicked()
            || ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            open = false;
        }
        self.shortcuts_open = open;
    }

    /// 权限拒绝时提醒：是否以管理员身份重启。
    /// 选“否”不改变任何状态，下次拖动失败会再次提醒。
    fn elevate_dialog(&mut self, ctx: &egui::Context) {
        if !self.elevate_prompt {
            return;
        }
        let l = self.lang;
        let mut choice = 0u8; // 0 none, 1 yes, 2 no
        let frame = egui::Frame::NONE
            .fill(theme::CARD)
            .stroke(egui::Stroke::new(1.0, theme::CARD_BORDER))
            .inner_margin(egui::Margin::symmetric(20, 18))
            .corner_radius(egui::CornerRadius::same(6));

        let resp = egui::Modal::new(egui::Id::new("elevate_modal"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(500.0);
                ui.heading(l.t(
                    "需要管理员权限",
                    "Administrator permission required",
                ));
                ui.add_space(8.0);
                ui.label(l.t(
                    "当前操作被系统拒绝访问。
是否以管理员身份重新启动 Skynet · Files？
重启后请再执行一次拖拽。",
                    "Access was denied.
Restart Skynet · Files as administrator?
You will need to repeat the drag after restart.",
                ));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(l.t(
                                "是，以管理员身份重启",
                                "Yes, restart as administrator",
                            ))
                            .min_size(vec2(190.0, 26.0)),
                        )
                        .clicked()
                    {
                        choice = 1;
                    }
                    if ui
                        .add(
                            egui::Button::new(l.t(
                                "否，保持当前状态",
                                "No, keep current state",
                            ))
                            .min_size(vec2(160.0, 26.0)),
                        )
                        .clicked()
                    {
                        choice = 2;
                    }
                });
            });

        if resp.backdrop_response.clicked() {
            choice = 2;
        }
        if choice == 1 {
            match platform::relaunch_elevated() {
                Ok(()) => {
                    let state = self.state_json();
                    self.write_state(&state);
                    std::process::exit(0);
                }
                Err(e) => self.note_err(e),
            }
        }
        if choice != 0 {
            self.elevate_prompt = false;
        }
    }

    /// 键盘：作用于激活窗格。
    fn handle_keys(&mut self, ui: &mut Ui) {
        // F1：快捷键帮助。弹窗打开时先把键盘交给它。
        if ui.input(|i| i.key_pressed(egui::Key::F1)) {
            self.shortcuts_open = !self.shortcuts_open;
            return;
        }
        if self.shortcuts_open {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.shortcuts_open = false;
            }
            return;
        }
        // Tab 切窗格必须在「输入框有焦点就不抢键」之前处理：
        // egui 会把 Tab 当成焦点切换（跳到搜索框），那样第二次 Tab 就不生效了。
        if ui.input(|i| i.key_pressed(egui::Key::Tab))
            && !self.pane_ref(self.active).addr_focus
            && self.renaming.is_none()
        {
            if let Some(id) = ui.memory(|m| m.focused()) {
                ui.memory_mut(|m| m.surrender_focus(id));
            }
            let next = match self.active {
                1 => 0,
                _ => 1,
            };
            self.set_active(next);
            return;
        }
        // 有输入框（地址栏、重命名、权限窗）有焦点时不抢键。
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let m = ui.input(|i| i.modifiers);
        let key = |k: egui::Key| ui.input(|i| i.key_pressed(k));

        if key(egui::Key::Escape) {
            self.renaming = None;
            return;
        }
        // 刷新：F5（资源管理器）和 Ctrl+R（浏览器习惯）都行。
        if key(egui::Key::F5) || (m.command && key(egui::Key::R)) {
            self.load_all();
            return;
        }
        // F6 在窗格间循环，和资源管理器一致；
        // 「复制/移动到下一栏」改到 Ctrl+F5 / Ctrl+F6。
        if m.command && key(egui::Key::F5) {
            self.do_transfer_to_next(transfer::Kind::Copy);
            return;
        }
        if m.command && key(egui::Key::F6) {
            self.do_transfer_to_next(transfer::Kind::Move);
            return;
        }
        if key(egui::Key::F6) {
            let n = self.layout.count();
            if n > 1 {
                self.set_active((self.active + 1) % n);
            }
            return;
        }
        // F11：全屏（资源管理器同款）。
        if key(egui::Key::F11) {
            let full = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            return;
        }
        if key(egui::Key::F8) {
            self.do_delete(m.shift);
            return;
        }
        if m.command && key(egui::Key::Z) {
            self.do_undo();
            return;
        }

        // Ctrl+L / Alt+D：资源管理器同一套，直接编辑地址栏。
        if (m.command && key(egui::Key::L)) || (m.alt && key(egui::Key::D)) {
            let pane = self.pane(self.active);
            pane.addr_focus = true;
            pane.addr_fresh = true;
            pane.input = pane.cwd.display().to_string();
            return;
        }
        // Ctrl+D：下拉地址栏（盘符 + 常用文件夹，同地址栏右侧的箭头）。
        if m.command && key(egui::Key::D) {
            self.pane(self.active).addr_drop_open = true;
            return;
        }        // Alt+← / Alt+→：跟浏览器同一套（Linux 桌面上这个组合也被文件管理器通用）
        if m.alt && key(egui::Key::ArrowLeft) {
            let s = self.active;
            self.go_hist(s, -1);
            return;
        }
        if m.alt && key(egui::Key::ArrowRight) {
            let s = self.active;
            self.go_hist(s, 1);
            return;
        }
        // Alt+↑：上一级（资源管理器标准键）。
        if m.alt && key(egui::Key::ArrowUp) {
            let side = self.active;
            if let Some(p) = self.pane_ref(side).cwd.parent().map(|p| p.to_path_buf()) {
                self.nav(side, p);
            }
            return;
        }
        // F4：资源管理器同款——聚焦地址栏。
        if key(egui::Key::F4) {
            let pane = self.pane(self.active);
            pane.addr_focus = true;
            pane.addr_fresh = true;
            pane.input = pane.cwd.display().to_string();
            return;
        }
        // 内嵌终端：Ctrl+`（和 VS Code 同一个习惯）。
        if m.command && key(egui::Key::Backtick) {
            self.toggle_term();
            return;
        }
        // Ctrl+Shift+N：新建文件夹（资源管理器标准键）。
        if m.command && m.shift && key(egui::Key::N) {
            self.do_new_dir();
            return;
        }
        if key(egui::Key::F7) {
            self.do_new_dir();
            return;
        }
        if key(egui::Key::F2) {
            let side = self.active;
            if let Some(idx) = self.pane_ref(side).cursor {
                if let Some(name) = self.pane_ref(side).entries.get(idx).map(|e| e.name.clone()) {
                    self.renaming = Some(Renaming { side, idx, text: name, fresh: true });
                }
            }
            return;
        }
        // Alt+Enter：属性（和资源管理器一致）。
        if m.alt && key(egui::Key::Enter) {
            if let Some(p) = self.sel_paths().into_iter().next() {
                if let Err(e) = platform::show_properties(&p) {
                    self.note_err(e);
                }
            }
            return;
        }
        if key(egui::Key::Delete) {
            self.do_delete(m.shift);
            return;
        }
        if m.command && m.shift && key(egui::Key::C) {
            let c = ui.ctx().clone();
            self.do_copy_path(&c);
            return;
        }
        if m.command && m.shift && key(egui::Key::T) {
            self.do_terminal(true);
            return;
        }
        if m.command && key(egui::Key::C) {
            self.do_copy();
            return;
        }
        if m.command && key(egui::Key::X) {
            self.do_cut();
            return;
        }
        if m.command && key(egui::Key::V) {
            self.do_paste();
            return;
        }
        if m.command && key(egui::Key::A) {
            let side = self.active;
            let vis = visible_indices(self.pane_ref(side), self.filters, &self.query);
            let pane = self.pane(side);
            pane.marks = vis.iter().copied().collect();
            pane.cursor = vis.first().copied().or(pane.cursor);
            let n = pane.marks.len();
            if n == 0 {
                self.note_err("当前没有可选中的项");
            } else {
                self.note_ok(format!("已选中 {n} 项"));
            }
            return;
        }

        // 资源管理器式 type-ahead：直接敲字母跳到匹配项。
        // 终端开着时键盘归终端，不抢。
        if !self.term.as_ref().map(|t| t.open).unwrap_or(false) {
            let typed: String = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Text(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect()
            });
            if !typed.is_empty() && !m.command && !m.alt {
                if self.type_ahead_at.elapsed() > std::time::Duration::from_millis(800) {
                    self.type_ahead.clear();
                }
                self.type_ahead.push_str(&typed);
                self.type_ahead_at = std::time::Instant::now();
                let needle = self.type_ahead.to_lowercase();
                let side = self.active;
                let vis = visible_indices(self.pane_ref(side), self.filters, &self.query);
                let hit = vis.iter().copied().find(|&i| {
                    self.pane_ref(side).entries[i]
                        .name
                        .to_lowercase()
                        .starts_with(&needle)
                });
                if let Some(i) = hit {
                    self.pane(side).cursor = Some(i);
                }
                return;
            }
        }

        let side = self.active;
        let vis = visible_indices(self.pane_ref(side), self.filters, &self.query);
        let mut nav_to: Option<PathBuf> = None;
        let mut open_file: Option<PathBuf> = None;
        {
            let pane = self.pane(side);
            let cur = pane.cursor.and_then(|s| vis.iter().position(|&x| x == s));
            if key(egui::Key::ArrowDown) {
                let next = match cur {
                    None => vis.first().copied(),
                    Some(p) => vis.get(p + 1).copied(),
                };
                if let Some(n) = next {
                    pane.cursor = Some(n);
                }
            }
            if key(egui::Key::ArrowUp) {
                let next = match cur {
                    None => vis.last().copied(),
                    Some(0) => vis.first().copied(),
                    Some(p) => vis.get(p - 1).copied(),
                };
                if let Some(n) = next {
                    pane.cursor = Some(n);
                }
            }
            if key(egui::Key::Home) {
                pane.cursor = vis.first().copied();
            }
            if key(egui::Key::End) {
                pane.cursor = vis.last().copied();
            }
            if key(egui::Key::PageDown) {
                let next = match cur {
                    None => vis.first().copied(),
                    Some(p) => vis
                        .get((p + 10).min(vis.len().saturating_sub(1)))
                        .copied(),
                };
                if let Some(n) = next {
                    pane.cursor = Some(n);
                }
            }
            if key(egui::Key::PageUp) {
                let next = match cur {
                    None => vis.last().copied(),
                    Some(p) => vis.get(p.saturating_sub(10)).copied(),
                };
                if let Some(n) = next {
                    pane.cursor = Some(n);
                }
            }
            if key(egui::Key::Enter) {
                if let Some(s) = pane.cursor {
                    if let Some(e) = pane.entries.get(s) {
                        if e.is_dir {
                            nav_to = Some(e.path.clone());
                        } else {
                            // 借用还没结束，不能在块里调 self.open_one()，先记下路径。
                            open_file = Some(e.path.clone());
                        }
                    }
                }
            }
            if key(egui::Key::Backspace) {
                if let Some(p) = pane.cwd.parent().map(|p| p.to_path_buf()) {
                    nav_to = Some(p);
                }
            }
        }
        if let Some(p) = nav_to {
            self.nav(side, p);
        }
        if let Some(p) = open_file {
            self.open_one(p);
        }
    }

    fn screenshot_tick(&mut self, ctx: &egui::Context) {
        let Some(path) = self.shot_path.clone() else {
            return;
        };
        match self.shot_state {
            ShotState::Idle => {
                self.frames += 1;
                ctx.request_repaint();
                // 第 20 帧（约 0.3 秒）时把 QA 命令敲进终端：shell 起来要时间，
                // 第一帧就写进去会被 shell 的初始化清掉。
                if self.frames == 20 {
                    if let Ok(cmd) = std::env::var("SKYARC_TERM_CMD") {
                        if let Some(t) = &mut self.term {
                            t.send(format!("{cmd}\r").as_bytes());
                        }
                    }
                }
                // 帧数可配：默认 140 帧（约两秒）够窗口稳定下来。
                // 要截「搬运进行中」这种一瞬间的状态，就得早一点——
                // 晚于传输完成，截到的只是一张「已经搬完了」的图。
                let shot_at: u64 = std::env::var("SKYARC_SHOT_FRAMES")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(140);
                if u64::from(self.frames) >= shot_at {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                        egui::UserData::default(),
                    ));
                    self.shot_state = ShotState::Requested;
                }
            }
            ShotState::Requested => {
                let img = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                if let Some(img) = img {
                    match save_png(&path, &img) {
                        Ok(()) => eprintln!("已截图：{path}（{}×{}）", img.width(), img.height()),
                        Err(e) => eprintln!("截图保存失败：{e}"),
                    }
                    self.shot_state = ShotState::Done;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ctx.request_repaint();
            }
            ShotState::Done => {}
        }
    }
}

/// ANSI 前景色 → 主题色。
///
/// `Default` 落到 `theme::DIM`，和界面其它文字同一个亮度：
/// 终端里大部分文字是默认色，如果它跟别的面板不一样白，
/// 一开终端就觉得这块是「另一个软件」。
fn ansi_fg(c: vt100::Color, bold: bool) -> Color32 {
    match c {
        vt100::Color::Default => theme::DIM,
        vt100::Color::Idx(i) => {
            // 终端惯例：加粗时 0-7 提亮成 8-15。
            // 不这么做的话 `tput bold` + 红字 和 普通红字 长得一样，
            // 而很多 CLI 正是靠这个区分「警告」和「错误」。
            let i = if bold && i < 8 { i + 8 } else { i };
            ansi_idx(i)
        }
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// 背景色。`Default` 返回 None —— 不画，露出面板底色。
fn ansi_bg(c: vt100::Color) -> Option<Color32> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(ansi_idx(i)),
        vt100::Color::Rgb(r, g, b) => Some(Color32::from_rgb(r, g, b)),
    }
}

/// xterm 256 色索引 → RGB。
///
/// 三段，不要混：0-15 是基本色（用主题调色板），
/// 16-231 是 6×6×6 色立方，232-255 是 24 级灰阶。
fn ansi_idx(i: u8) -> Color32 {
    if (i as usize) < theme::TERM_PALETTE.len() {
        return theme::TERM_PALETTE[i as usize];
    }
    if i < 232 {
        let n = (i - 16) as u32;
        // xterm 的色立方不是 0/51/102…而是 0 和 95+40n，
        // 第一个格子特别暗，这是标准如此，不是笔误
        let lv = |v: u32| if v == 0 { 0u8 } else { (40 + v * 15) as u8 };
        Color32::from_rgb(lv(n / 36 % 6), lv(n / 6 % 6), lv(n % 6))
    } else {
        let v = 8 + (i - 232) * 10;
        Color32::from_rgb(v, v, v)
    }
}

/// 面包屑里一段的显示文本。
///
/// **根那一级直接用路径本身**，不要写死 "/"：
///   POSIX    `/`
///   Windows  `C:\`、`D:\`——那边没有「根目录」，每个盘各自是一棵树的根
///
/// 写死 "/" 的话，Windows 上面包屑第一段显示 "/"、点下去却跳到 C:\，
/// 用户会以为这一段是坏的。分隔符也跟着平台走（Windows 用反斜杠），
/// 虽然 Windows 两种都认，但显示成 C:\Users\x 才是那边人习惯的样子。
fn crumb_text(p: &Path, is_root: bool) -> String {
    if is_root {
        // 根那一级直接用路径本身：POSIX 是 `/`，Windows 是 `C:\` / `D:\`。
        // 写死 "/" 的话，Windows 上面包屑第一段写着 "/"，点下去却跳到 C:\，
        // 用户会以为这一段是坏的（v0.7.1 那个包就是这个毛病）。
        return p.display().to_string();
    }
    let name = p
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string());
    // 分隔符跟平台走，但**不用 cfg**：
    //   - cfg 分支在另一个平台上编译不到，等于这段逻辑永远没被验过
    //   - MAIN_SEPARATOR 是编译期常量，两个平台都走同一行代码，
    //     Linux 上跑测试就能覆盖到「拼出来的段是不是以分隔符结尾」
    format!("{name}{}", std::path::MAIN_SEPARATOR)
}

/// 一段可点的路径面包屑。返回被点到的祖先路径（没点返回 None）。
///
/// 从地址栏那段抽出来的：终端每个窗格也要一条，各自显示自己在哪。
/// 抽出来不只是避免重复代码，是因为「点一级跳一级」的手感必须处处一样——
/// 照抄数字可以，照抄行为迟早不一样。
///
/// 三层灰度照旧：普通 FAINT / 当前级 DIM / 悬停 TEXT + 下划线。
fn crumb_bar(ui: &mut Ui, cwd: &Path, width: f32, height: f32) -> Option<PathBuf> {
    let (row, row_resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let font = egui::FontId::monospace(11.0);
    let mut x = row.left();
    let mut hit: Option<PathBuf> = None;
    let mut chain: Vec<PathBuf> = cwd.ancestors().map(|p| p.to_path_buf()).collect();
    chain.reverse();
    for (i, seg_path) in chain.iter().enumerate() {
        let txt = crumb_text(seg_path, i == 0);
        let is_cur = *seg_path == cwd;
        let galley = ui
            .painter()
            .layout_no_wrap(txt.clone(), font.clone(), theme::FAINT);
        let w = galley.size().x;
        if x + w > row.right() - 2.0 {
            break;
        }
        let seg = egui::Rect::from_min_size(pos2(x, row.top()), vec2(w, row.height()));
        let hovered = ui
            .ctx()
            .pointer_hover_pos()
            .map(|p| seg.contains(p))
            .unwrap_or(false);
        let col = if hovered {
            theme::TEXT
        } else if is_cur {
            theme::DIM
        } else {
            theme::FAINT
        };
        let galley = ui.painter().layout_no_wrap(txt, font.clone(), col);
        let ty = row.center().y - galley.size().y * 0.5;
        ui.painter().galley(pos2(x, ty), galley.clone(), col);
        if hovered {
            let uy = ty + galley.size().y - 1.0;
            ui.painter().line_segment(
                [pos2(x, uy), pos2(x + w - 1.0, uy)],
                egui::Stroke::new(1.0, theme::TEXT),
            );
            if !is_cur {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if row_resp.clicked() {
                    hit = Some(seg_path.clone());
                }
            }
        }
        x += w;
    }
    hit
}

fn crumb_label(p: &Path, is_root: bool) -> String {
    if is_root {
        return shell_icons::display_name(p).unwrap_or_else(|| p.display().to_string());
    }
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

/// 资源管理器风格的地址栏面包屑：每一级带系统图标，级间是 chevron，
/// 悬停给浅色底，点空白处进入编辑。
fn explorer_crumb_bar(
    ui: &mut Ui,
    cwd: &Path,
    width: f32,
    height: f32,
    icons: &mut svg_icons::Icons,
) -> (Option<PathBuf>, bool) {
    const ICON: f32 = 14.0;
    const CHEV: f32 = 8.0;
    const GAP: f32 = 4.0;
    let (row, row_resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let font = egui::FontId::proportional(12.0);
    let mut x = row.left();
    let mut hit: Option<PathBuf> = None;
    let forced = std::env::var("SKYARC_CRUMB_HOVER")
        .ok()
        .and_then(|s| s.parse::<usize>().ok());

    let mut chain: Vec<PathBuf> = cwd.ancestors().map(|p| p.to_path_buf()).collect();
    chain.reverse();
    for (i, seg_path) in chain.iter().enumerate() {
        let label = crumb_label(seg_path, i == 0);
        let galley = ui
            .painter()
            .layout_no_wrap(label.clone(), font.clone(), theme::DIM);
        let item_w = ICON + GAP + galley.size().x;
        let has_next = i + 1 < chain.len();
        let chev_w = if has_next { CHEV + GAP * 2.0 } else { 0.0 };
        if x + item_w + chev_w > row.right() - 2.0 {
            break;
        }
        let item = egui::Rect::from_min_size(pos2(x, row.top()), vec2(item_w, row.height()));
        let hovered = forced == Some(i)
            || ui
                .ctx()
                .pointer_hover_pos()
                .map(|p| item.contains(p))
                .unwrap_or(false);
        if hovered {
            ui.painter().rect_filled(
                item.expand2(vec2(3.0, 1.0)),
                egui::CornerRadius::same(3),
                theme::HOVER,
            );
        }
        let icon_rect = egui::Rect::from_center_size(
            pos2(x + ICON * 0.5, row.center().y),
            vec2(ICON, ICON),
        );
        let _ = shell_icons::paint(ui.painter(), ui.ctx(), seg_path, true, icon_rect);
        let col = if hovered { theme::TEXT } else { theme::DIM };
        let galley = ui.painter().layout_no_wrap(label, font.clone(), col);
        let ty = row.center().y - galley.size().y * 0.5;
        ui.painter()
            .galley(pos2(x + ICON + GAP, ty), galley, col);
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if row_resp.clicked() {
                hit = Some(seg_path.clone());
            }
        }
        x += item_w;
        if has_next {
            let chev_rect = egui::Rect::from_center_size(
                pos2(x + GAP + CHEV * 0.5, row.center().y),
                vec2(CHEV, CHEV),
            );
            svg_icons::paint(
                ui.painter(),
                ui.ctx(),
                icons,
                "chevron-right",
                chev_rect,
                theme::FAINT,
            );
            x += GAP * 2.0 + CHEV;
        }
    }

    let edit = row_resp.clicked() && hit.is_none();
    (hit, edit)
}
/// 下拉菜单里的一行位置：系统图标 + 资源管理器风格文字。
/// 下拉菜单里的一行位置：系统图标 + 资源管理器风格文字。
///
/// 下拉列表里不挂悬停提示——资源管理器这里也没有 Tips，路径已经在地址栏上了。
fn menu_location_row(
    ui: &mut Ui,
    _icons: &mut svg_icons::Icons,
    path: &Path,
    current: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink2(vec2(2.0, 1.0)),
            egui::CornerRadius::same(3),
            theme::HOVER,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let icon_rect = egui::Rect::from_center_size(
        pos2(rect.left() + 16.0, rect.center().y),
        vec2(16.0, 16.0),
    );
    let _ = shell_icons::paint(ui.painter(), ui.ctx(), path, true, icon_rect);
    let label = shell_icons::display_name(path)
        .unwrap_or_else(|| path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string()));
    ui.painter().text(
        pos2(rect.left() + 32.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.0),
        if current { theme::TEXT } else { theme::DIM },
    );
    resp.clicked()
}

/// 地址栏下拉里的一行导航位置。
struct NavEntry {
    /// 点下去实际跳到哪个目录。
    path: PathBuf,
    /// 系统图标：主文件夹/图库这类虚拟位置走 Shell 命名空间路径取图标，
    /// 普通文件夹直接用真实路径取。
    shell_icon: Option<&'static str>,
    label: String,
    /// 虚拟位置不参与「当前目录」高亮：在「图片」里不该把「图库」也点亮。
    is_virtual: bool,
}

/// 和 Windows 11 资源管理器导航窗格同序：
/// 主文件夹、图库、视频、图片、文档、下载、音乐、桌面、<用户>。
fn nav_entries(lang: Lang) -> Vec<NavEntry> {
    const HOME: &str = "shell:::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}";
    const GALLERY: &str = "shell:::{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}";
    const F_VIDEOS: u128 = 0x18989b1d_99b5_455b_841c_ab7c74e4ddfc;
    const F_PICTURES: u128 = 0x33e28130_4e1e_4676_835a_98395c3bc3bb;
    const F_DOCUMENTS: u128 = 0xfdd39ad0_238f_46af_adb4_6c85480369c7;
    const F_DOWNLOADS: u128 = 0x374de290_123f_4565_9164_39c4925e467b;
    const F_MUSIC: u128 = 0x4bd8d571_6d19_48d3_be97_422220080e43;
    const F_DESKTOP: u128 = 0xb4bfcc3a_db2c_424c_b029_7fe99a87c641;

    // 用户在资源管理器里就是 %USERPROFILE% 这个目录，名字取目录名。
    let profile = home();
    let mut out = Vec::new();
    if shell_icons::shell_path_ok(HOME) {
        out.push(NavEntry {
            path: profile.clone(),
            shell_icon: Some(HOME),
            label: lang.t("主文件夹", "Home").to_string(),
            is_virtual: true,
        });
    }
    let pictures = platform::known_folder(F_PICTURES).filter(|p| p.is_dir());
    if let Some(pics) = &pictures {
        if shell_icons::shell_path_ok(GALLERY) {
            out.push(NavEntry {
                path: pics.clone(),
                shell_icon: Some(GALLERY),
                label: lang.t("图库", "Gallery").to_string(),
                is_virtual: true,
            });
        }
    }
    let quick: [(u128, &str, &str); 6] = [
        (F_VIDEOS, "视频", "Videos"),
        (F_PICTURES, "图片", "Pictures"),
        (F_DOCUMENTS, "文档", "Documents"),
        (F_DOWNLOADS, "下载", "Downloads"),
        (F_MUSIC, "音乐", "Music"),
        (F_DESKTOP, "桌面", "Desktop"),
    ];
    for (id, zh, en) in quick {
        if let Some(p) = platform::known_folder(id).filter(|p| p.is_dir()) {
            let label = shell_icons::display_name(&p).unwrap_or_else(|| lang.t(zh, en).to_string());
            out.push(NavEntry { path: p, shell_icon: None, label, is_virtual: false });
        }
    }
    if profile.is_dir() {
        let label =
            shell_icons::display_name(&profile).unwrap_or_else(|| lang.t("用户", "User").to_string());
        out.push(NavEntry { path: profile, shell_icon: None, label, is_virtual: false });
    }
    out
}

/// 导航行：图标可以是 Shell 命名空间图标（主文件夹/图库），也可以是目录图标。
fn menu_nav_row(ui: &mut Ui, entry: &NavEntry, current: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink2(vec2(2.0, 1.0)),
            egui::CornerRadius::same(3),
            theme::HOVER,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let icon_rect = egui::Rect::from_center_size(
        pos2(rect.left() + 16.0, rect.center().y),
        vec2(16.0, 16.0),
    );
    let ok = entry
        .shell_icon
        .map(|sp| shell_icons::paint_shell(ui.painter(), ui.ctx(), sp, icon_rect))
        .unwrap_or(false);
    if !ok {
        let _ = shell_icons::paint(ui.painter(), ui.ctx(), &entry.path, true, icon_rect);
    }
    ui.painter().text(
        pos2(rect.left() + 32.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        &entry.label,
        egui::FontId::proportional(12.0),
        if current { theme::TEXT } else { theme::DIM },
    );
    resp.clicked()
}

/// 先把屏幕快照成若干行再绘制：`screen()` 借的是 parser，
/// 而后面发键盘输入要 `&mut Term`，两者不能同时持有。
fn draw_term(t: &mut term::Term, ui: &mut Ui) {
    let font = egui::FontId::monospace(11.5);
    let char_w = ui
        .fonts_mut(|f| f.layout_no_wrap("M".to_string(), font.clone(), theme::DIM).size().x)
        .max(6.0);
    let line_h = 15.5;

    let avail = ui.available_size();
    let (rect, resp) = ui.allocate_exact_size(avail, Sense::click());

    let cols = (((rect.width() - 16.0) / char_w).floor() as i64).clamp(20, 400) as u16;
    let rows = (((rect.height() - 12.0) / line_h).floor() as i64).clamp(3, 200) as u16;
    t.resize(rows, cols);

    // 取屏幕内容：按「同色连续段」切，而不是整行一个颜色。
    //
    // 一行 `ls --color` 会输出六七种颜色，整行同色等于把颜色丢了。
    // 切段还顺带省了绘制调用：默认色的一长串只画一次。
    let (rows_out, cursor) = {
        let screen = t.parser.screen();
        let (sr, sc) = screen.size();
        let cols = cols.min(sc);
        let rows = rows.min(sr);
        let mut out: Vec<Vec<(u16, String, Color32, Option<Color32>)>> =
            Vec::with_capacity(rows as usize);

        for r in 0..rows {
            let mut line: Vec<(u16, String, Color32, Option<Color32>)> = Vec::new();
            let mut cur: Option<(u16, String, Color32, Option<Color32>)> = None;
            for c in 0..cols {
                let Some(cell) = screen.cell(r, c) else { continue };
                let ch = cell.contents().chars().next().unwrap_or(' ');
                let fg = ansi_fg(cell.fgcolor(), cell.bold());
                let bg = ansi_bg(cell.bgcolor());
                match &mut cur {
                    Some(run) if run.2 == fg && run.3 == bg => run.1.push(ch),
                    _ => {
                        if let Some(run) = cur.take() {
                            line.push(run);
                        }
                        cur = Some((c, ch.to_string(), fg, bg));
                    }
                }
            }
            if let Some(mut run) = cur.take() {
                // 行尾空格不画：省绘制，也避开「选中一整行后面拖一条底色」
                let trimmed = run.1.trim_end();
                if !trimmed.is_empty() {
                    run.1 = trimmed.to_string();
                    line.push(run);
                }
            }
            out.push(line);
        }

        let cur = if !screen.hide_cursor() {
            Some(screen.cursor_position())
        } else {
            None
        };
        (out, cur)
    };

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::BG);

    for (r, line) in rows_out.iter().enumerate() {
        let y = rect.top() + 6.0 + r as f32 * line_h;
        if y + line_h > rect.bottom() {
            break;
        }
        for (col, text, fg, bg) in line {
            let x = rect.left() + 8.0 + *col as f32 * char_w;
            if let Some(bg) = bg {
                let w = text.chars().count() as f32 * char_w;
                painter.rect_filled(
                    egui::Rect::from_min_size(pos2(x, y), vec2(w, line_h)),
                    0.0,
                    *bg,
                );
            }
            painter.text(
                pos2(x, y),
                egui::Align2::LEFT_TOP,
                text,
                font.clone(),
                *fg,
            );
        }
    }

    if let Some((cr, cc)) = cursor {
        let x = rect.left() + 8.0 + cc as f32 * char_w;
        let y = rect.top() + 6.0 + cr as f32 * line_h;
        if y + line_h <= rect.bottom() {
            painter.rect_filled(
                egui::Rect::from_min_size(pos2(x, y), vec2(char_w, line_h)),
                1.0,
                theme::ACCENT.gamma_multiply(0.45),
            );
        }
    }

    // 点击进入输入态。终端的焦点必须显式拿，否则键盘全被外面的快捷键吃掉。
    if resp.clicked() {
        ui.memory_mut(|m| m.request_focus(resp.id));
    }
    let focused = ui.memory(|m| m.has_focus(resp.id));
    if !focused {
        return;
    }
    let events = ui.ctx().input(|i| i.events.clone());
    for ev in events {
        match ev {
            egui::Event::Text(txt) => t.send(txt.as_bytes()),
            egui::Event::Paste(txt) => t.send(txt.as_bytes()),
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                if modifiers.ctrl {
                    match key {
                        egui::Key::C => t.send(&[0x03]),
                        egui::Key::D => t.send(&[0x04]),
                        egui::Key::L => t.send(&[0x0c]),
                        egui::Key::A => t.send(&[0x01]),
                        egui::Key::E => t.send(&[0x05]),
                        egui::Key::U => t.send(&[0x15]),
                        egui::Key::K => t.send(&[0x0b]),
                        egui::Key::W => t.send(&[0x17]),
                        _ => {}
                    }
                } else {
                    match key {
                        egui::Key::Enter => t.send(b"\r"),
                        egui::Key::Backspace => t.send(&[0x7f]),
                        egui::Key::Tab => t.send(b"\t"),
                        egui::Key::Escape => t.send(&[0x1b]),
                        egui::Key::ArrowUp => t.send(b"\x1b[A"),
                        egui::Key::ArrowDown => t.send(b"\x1b[B"),
                        egui::Key::ArrowRight => t.send(b"\x1b[C"),
                        egui::Key::ArrowLeft => t.send(b"\x1b[D"),
                        egui::Key::Home => t.send(b"\x1b[H"),
                        egui::Key::End => t.send(b"\x1b[F"),
                        egui::Key::Delete => t.send(b"\x1b[3~"),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// 就地重命名：把输入框直接放在文件名位置，和资源管理器一致。
fn inline_rename(
    ui: &mut Ui,
    rect: egui::Rect,
    side: usize,
    idx: usize,
    r: &mut Renaming,
    out: &mut PaneOut,
) {
    let id = ui.make_persistent_id(("inline_rename", side, idx));
    let resp = ui.put(
        rect,
        egui::TextEdit::singleline(&mut r.text)
            .id(id)
            .font(egui::FontId::proportional(12.0))
            .margin(egui::Margin::symmetric(3, 1))
            .desired_width(rect.width())
            .frame(
                egui::Frame::NONE
                    .fill(theme::FIELD)
                    .stroke(egui::Stroke::new(1.0, theme::ACCENT))
                    .corner_radius(egui::CornerRadius::same(2)),
            ),
    );
    if !resp.has_focus() {
        resp.request_focus();
    }
    if r.fresh {
        r.fresh = false;
        // 资源管理器进改名时会选中文件名主干（不含扩展名），直接敲字就替换；
        // 新建出来的条目还没有扩展名，等于全选。
        let chars: Vec<char> = r.text.chars().collect();
        let end = chars
            .iter()
            .rposition(|&c| c == '.')
            .filter(|&dot| dot > 0)
            .unwrap_or(chars.len());
        if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
            st.cursor.set_char_range(Some(egui::text_selection::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(end),
            )));
            egui::TextEdit::store_state(ui.ctx(), id, st);
        }
    }
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
    if esc {
        out.rename_cancel = true;
    } else if enter || resp.lost_focus() {
        out.rename_commit = true;
    }
    if out.rename_commit || out.rename_cancel {
        ui.memory_mut(|m| m.surrender_focus(id));
    }
}

/// 画一个窗格。
fn pane_ui(
    side: usize,
    pane: &mut Pane,
    vis: &[usize],
    f: Filters,
    active: bool,
    lang: Lang,
    renaming: &mut Option<Renaming>,
    thumbs: &mut thumbs::Thumbs,
    icons: &mut svg_icons::Icons,
    ui: &mut Ui,
) -> PaneOut {
    let mut out = PaneOut {
        wants_active: false,
        drag_start: None,
        nav: None,
        back: false,
        fwd: false,
        rename: None,
        ctx: None,
        ctx_blank: None,
        open: None,
        rename_commit: false,
        rename_cancel: false,
    };

    // —— 地址栏：一个「看起来像可以打字的地方」的控件，不是裸输入框 ——
    // 三层细节：凹下去的底色（比主区域暗）、圆角、有焦点时描边变成强调色。
    ui.horizontal(|ui| {
        // 全部间距手动控制。默认 item_spacing 会在三个箭头之间再加 8px，
        // 那 16px 加上右侧控件的宽度就会挤出可见区——表现是「最右边的按钮
        // 和下面的列表右边缘对不齐」。
        ui.spacing_mut().item_spacing.x = 0.0;

        // 三个箭头：后退 / 前进 / 上一级。语义分开——
        // 前进后退是「走历史」（有方向），上一级是「往上走」（有层级），
        // 两者用同一个图标会让人分不清「退回去」和「上一层」。
        if svg_icons::button(ui, icons, "chevron-left", pane.can_back(), "后退  Alt+←") {
            out.back = true;
            out.wants_active = true;
        }
        ui.add_space(2.0);
        if svg_icons::button(ui, icons, "chevron-right", pane.can_fwd(), "前进  Alt+→") {
            out.fwd = true;
            out.wants_active = true;
        }
        ui.add_space(2.0);
        let has_parent = pane.cwd.parent().is_some();
        if svg_icons::button(ui, icons, "chevron-up", has_parent, "上一级  Backspace") {
            if let Some(p) = pane.cwd.parent().map(|p| p.to_path_buf()) {
                out.nav = Some(p);
                out.wants_active = true;
            }
        }
        let view = pane.view;
        // 边框三层状态：
        //   正在输入地址 → 强调蓝
        //   这一栏是「当前栏」（操作会作用在这里）→ 亮一档的灰
        //   不是当前栏 → 暗下去
        // 没有这个区别，用户不知道 Ctrl+V 会粘到哪一边——
        // 而两栏长得一模一样时，唯一的线索就是这一点明暗。
        let stroke_col = if pane.addr_focus {
            theme::ACCENT
        } else if active {
            Color32::from_rgb(0x62, 0x62, 0x62)
        } else {
            Color32::from_rgb(0x33, 0x33, 0x33)
        };

        // 右侧这一串用 right_to_left 排，从右往左依次是：
        //   [列表][2][网格][3][下拉][2][地址栏——填满剩下的]
        // 为什么不再手算宽度：算过一次，漏了 item_spacing 和 Frame 的描边，
        // 最右端比下面列表右边缘短了 10px。布局方向对了就不用算。
        // 输入框内下拉的点击响应。在 Frame 里算出来、带到外面开 Popup：
        // Popup 里要 &mut out / &mut pane，和 Frame 闭包里的借用会打架。
        let mut drop_resp: Option<egui::Response> = None;
        let mut bar_resp: Option<egui::Response> = None;

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if svg_icons::toggle(ui, icons, "list", view == ViewMode::List, "列表") {
                pane.view = ViewMode::List;
            }
            ui.add_space(2.0);
            if svg_icons::toggle(ui, icons, "layout-grid", view == ViewMode::Grid, "缩略图") {
                pane.view = ViewMode::Grid;
            }
            ui.add_space(2.0);

            // 地址栏吃掉剩下的全部宽度，右端自然就贴着这一行的右边缘
            let fw = ui.available_width();
            let bar = Frame::NONE
                .fill(theme::FIELD)
                .stroke(Stroke::new(1.0, stroke_col))
                .corner_radius(CornerRadius::same(theme::RADIUS_SM))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    // 父布局是 right_to_left，这里必须显式翻回来，
                    // 否则图标会跑到输入框右边、整组变成镜像。
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        // Frame 内有 8+8 内边距；右侧给下拉留 18。
                        let field_w = (fw - 16.0 - 18.0).max(40.0);
                        let te_id = ui.make_persistent_id("addr_edit");
                        let mut want_edit = false;

                        if pane.addr_focus {
                            if !ui.memory(|m| m.has_focus(te_id)) {
                                ui.memory_mut(|m| m.request_focus(te_id));
                            }
                            let resp = ui.add_sized(
                                [field_w, 18.0],
                                egui::TextEdit::singleline(&mut pane.input)
                                    .id(te_id)
                                    .frame(Frame::NONE)
                                    .font(egui::TextStyle::Monospace),
                            );
                            if pane.addr_fresh {
                                pane.addr_fresh = false;
                                let n = pane.input.chars().count();
                                if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), te_id) {
                                    st.cursor.set_char_range(Some(
                                        egui::text_selection::CCursorRange::two(
                                            egui::text::CCursor::new(0),
                                            egui::text::CCursor::new(n),
                                        ),
                                    ));
                                    egui::TextEdit::store_state(ui.ctx(), te_id, st);
                                }
                            }
                            // 失焦就退回面包屑；Esc 也退（不导航）
                            if resp.lost_focus() {
                                pane.addr_focus = false;
                            }
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                let p = PathBuf::from(pane.input.trim());
                                if p.is_dir() {
                                    out.nav = Some(p);
                                    // 地址栏回车跳转也算「我在用这一栏」——激活它，
                                    // 否则 Ctrl+` / 终端会开在别的栏。
                                    out.wants_active = true;
                                }
                            }
                            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                pane.addr_focus = false;
                            }
                        } else {
                            let (nav, edit) =
                                explorer_crumb_bar(ui, &pane.cwd, field_w, 18.0, icons);
                            if let Some(p) = nav {
                                out.nav = Some(p);
                                // 点面包屑跳转也算「用这一栏」，激活它。
                                out.wants_active = true;
                            }
                            if edit {
                                want_edit = true;
                            }
                        }
                        if want_edit {
                            pane.addr_focus = true;
                            pane.addr_fresh = true;
                            pane.input = pane.cwd.display().to_string();
                            ui.memory_mut(|m| m.request_focus(te_id));
                        }

                        // —— 输入框内的下拉 ——
                        // 放进框里而不是摆在切换按钮旁边，是为了让它彻底退出
                        // 「和 grid/list 比大小」这件事：它属于这个输入框，
                        // 不属于那一排工具。浏览器地址栏也是这个做法。
                        //
                        // 所以这里用手画的 18×18，而不是 24×24 的 button——
                        // 框内高度只有 18，24 的控件会把整个输入框撑高。
                        let (drect, dresp) = ui.allocate_exact_size(
                            vec2(18.0, 18.0),
                            Sense::click(),
                        );
                        if dresp.hovered() {
                            ui.painter().rect_filled(drect, 0.0, theme::HOVER);
                        }
                        svg_icons::paint(
                            ui.painter(),
                            ui.ctx(),
                            icons,
                            "chevron-down",
                            drect.shrink(4.0),
                            if dresp.hovered() { theme::TEXT } else { theme::FAINT },
                        );
                        dresp.clone().on_hover_text("跳到路径的任意一级");
                        drop_resp = Some(dresp);
                    });
                });
            bar_resp = Some(bar.response);

            if let Some(dresp) = drop_resp.clone() {
            // QA 旋钮：SKYARC_ADDR_DROP=1 时强制展开，用来截图验证。
            // 平时走点击切换，不开这个。
            // 下拉跟地址栏本身同宽，左右边缘对齐。
            // 锚点从下拉箭头换成整个地址栏矩形，但开关仍然跟随箭头的点击。
            let popup_w = bar_resp.as_ref().map(|r| r.rect.width()).unwrap_or(fw);
            let mut anchor = dresp.clone();
            if let Some(bar) = &bar_resp {
                anchor.rect = bar.rect;
                anchor.interact_rect = bar.rect;
            }
            let mut popup = egui::Popup::menu(&anchor)
                .width(popup_w)
                .frame(
                    Frame::NONE
                        .fill(theme::CARD)
                        .stroke(Stroke::new(1.0, theme::FIELD_BORDER))
                        .inner_margin(Margin::symmetric(6, 4))
                        .corner_radius(CornerRadius::same(theme::RADIUS_SM)),
                );
            if std::env::var("SKYARC_ADDR_DROP").is_ok() {
                popup = popup.open(true);
            }
            // Ctrl+D：快捷键下拉地址栏。用 open_memory 把打开状态写进 memory，
            // 之后点外部 / Esc / 选中项照常关闭（和点箭头同一套）。
            if pane.addr_drop_open {
                pane.addr_drop_open = false;
                popup = popup.open_memory(Some(egui::SetOpenCommand::Bool(true)));
            }
            popup.show(|ui| {
                ui.set_width((popup_w - 12.0).max(120.0));
                let mut picked: Option<PathBuf> = None;
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| {
                        // 盘符放最上面：C/D 盘是最高频的落点，伸手就到。
                        let ds = drives();
                        if !ds.is_empty() {
                            for d in ds {
                                if menu_location_row(ui, icons, &d, pane.cwd.starts_with(&d)) {
                                    picked = Some(d);
                                }
                            }
                            ui.add_space(3.0);
                            let (line, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 1.0),
                                Sense::hover(),
                            );
                            ui.painter().hline(
                                line.x_range(),
                                line.center().y,
                                Stroke::new(1.0, theme::FIELD_BORDER),
                            );
                            ui.add_space(2.0);
                        }
                        // 分隔线下面是常用文件夹：主文件夹、图库、视频、图片、
                        // 文档、下载、音乐、桌面、<用户>（和资源管理器导航窗格同序）。
                        for e in nav_entries(lang) {
                            let current = !e.is_virtual && e.path == pane.cwd;
                            if menu_nav_row(ui, &e, current) {
                                picked = Some(e.path.clone());
                            }
                        }
                    });
                if let Some(p) = picked {
                    out.nav = Some(p);
                    ui.close();
                }
            });

                
            }
        });
    });
    let view = pane.view;
    ui.add_space(5.0);

    // —— 列头。激活窗格亮一档，这是「键盘作用在哪边」的唯一提示。
    // 缩略图视图没有列，所以不画列头 —— 画了反而是空一行。
    if view == ViewMode::List {
        let hdr = if active { theme::DIM } else { theme::FAINT };
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());

        let name_right = (rect.right() - (COL_SIZE + COL_TIME + 28.0)).max(rect.left() + 40.0);
        let size_right = (rect.right() - (COL_TIME + 20.0)).max(name_right + 1.0);
        let zones = [
            (
                SortKey::Name,
                egui::Rect::from_min_max(rect.left_top(), pos2(name_right, rect.bottom())),
                rect.left_center() + vec2(NAME_INDENT, 0.0),
                egui::Align2::LEFT_CENTER,
                lang.t("名称", "Name"),
            ),
            (
                SortKey::Size,
                egui::Rect::from_min_max(
                    pos2(name_right, rect.top()),
                    pos2(size_right, rect.bottom()),
                ),
                rect.right_center() - vec2(COL_TIME + 8.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                lang.t("大小", "Size"),
            ),
            (
                SortKey::Modified,
                egui::Rect::from_min_max(pos2(size_right, rect.top()), rect.right_bottom()),
                rect.right_center() - vec2(6.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                lang.t("修改", "Modified"),
            ),
        ];
        let mut clicked = None;
        for (key, zone, pos, align, label) in zones {
            let resp = ui.interact(
                zone,
                ui.id().with(("list_hdr", pane.id, key as u8)),
                Sense::click(),
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let mut text = label.to_string();
            if pane.sort == key {
                text.push_str(if pane.sort_desc { " ↓" } else { " ↑" });
            }
            ui.painter().text(
                pos,
                align,
                text,
                egui::FontId::proportional(10.5),
                if resp.hovered() { theme::TEXT } else { hdr },
            );
            if resp.clicked() {
                clicked = Some(key);
            }
        }
        if let Some(key) = clicked {
            if pane.sort == key {
                pane.sort_desc = !pane.sort_desc;
            } else {
                pane.sort = key;
                pane.sort_desc = false;
            }
            pane.sort_entries();
            pane.cursor = None;
            pane.marks.clear();
        }
        ui.separator();
    } else {
        ui.add_space(4.0);
    }

    #[cfg(test)]
    pane.test_rects.clear();

    // —— 文件列表 ——
    egui::ScrollArea::vertical()
        .id_salt(pane.id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // ——— 框选 ———
            //
            // 在**空白处**按住拖才是框选；在文件上按住拖是拖文件。
            // 这两个动作共用左键，靠「按在什么上面」分开——资源管理器和
            // Total Commander 都是这么分的，用户不用学新规则。
            //
            // 实现靠注册顺序：这一层先注册，行/tile 后注册，egui 的命中测试
            // 取最上层那个，所以压在文件上时这一层收不到拖动。
            let bounds = ui.max_rect();
            // ID 必须带上窗格自己：ScrollArea 不改变 ui.id()，
            // 两栏直接拿 ui.id().with("marquee_bg") 会撞成同一个 id，
            // 表现是整栏被 egui 画成红框警告。
            let bg = ui.interact(
                bounds,
                ui.id().with(("marquee_bg", pane.id)),
                Sense::click_and_drag(),
            );
            if bg.drag_started() {
                if let Some(p) = bg.interact_pointer_pos() {
                    pane.marks.clear(); // 框选是替换，不是追加
                    pane.marquee = Some((p, p));
                }
            }
            if bg.dragged() {
                if let Some(p) = bg.interact_pointer_pos() {
                    if let Some(m) = &mut pane.marquee {
                        m.1 = p;
                    }
                }
            }
            if bg.drag_stopped() {
                pane.marquee = None;
            }
            if bg.secondary_clicked() {
                // 在空白处右键 = 在这个文件夹上右键，和系统行为一致
                if let Some(p) = bg.interact_pointer_pos() {
                    out.ctx_blank = Some(p);
                    out.wants_active = true;
                }
            }
            if bg.clicked() {
                // 点空白 = 取消选择。这是「我点到别处去了」的自然表达。
                pane.marks.clear();
                pane.cursor = None;
                // 但这一栏必须变成「当前栏」：点空白之后按 Ctrl+V，
                // 用户的意思是「粘到这栏」。不置激活的话粘贴会落到另一栏——
                // 表现出来就是「点了没反应，非得点个文件才行」。
                out.wants_active = true;
            }

            if view == ViewMode::Grid {
                grid_rows(side, pane, vis, f, renaming, thumbs, icons, &mut out, ui);
            } else {
            // 先把整块内容区一次性占下来，再逐行定位。
            //
            // 原来是对每一行调 allocate_exact_size：5 万个文件就是每帧
            // 注册 5 万个交互对象，27ms 全耗在这儿，滚动明显发涩。
            // 高度由行数算得出来，不需要逐行累加；看不见的行连 interact
            // 都不注册——只有可见的那三十来行才值得花时间。
            let width = ui.available_width();
            let (area, _) = ui.allocate_exact_size(
                vec2(width, (vis.len() as f32 * ROW_H).max(ROW_H)),
                Sense::hover(),
            );
            for (row, &i) in vis.iter().enumerate() {
                let rect = egui::Rect::from_min_size(
                    area.min + vec2(0.0, row as f32 * ROW_H),
                    vec2(width, ROW_H),
                );
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                if i >= pane.entries.len() {
                    continue;
                }
                #[cfg(test)]
                pane.test_rects.push((i, rect));
                let e = &pane.entries[i];
                let marked = pane.marks.contains(&i);
                let focused = pane.cursor == Some(i);
                let resp = ui.interact(
                    rect,
                    ui.id().with(("row", pane.id, i)),
                    Sense::click_and_drag(),
                );

                // 被框碰到就标记（拖动过程中实时生效，能看到扫过哪些）
                if let Some((a, b)) = pane.marquee {
                    if egui::Rect::from_two_pos(a, b).intersects(rect) {
                        pane.marks.insert(i);
                        out.wants_active = true;
                    }
                }

                {
                    let editing = renaming
                        .as_ref()
                        .map(|r| r.side == side && r.idx == i)
                        .unwrap_or(false);
                    let painter = ui.painter().clone();
                    // 选中就是底色，不另加记号。光标和标记共用同一种「选中」外观——
                    // 用户要判断的只有「这一行是不是我要动的」，两种记号反而要学。
                    if marked || focused {
                        painter.rect_filled(rect, 2.0, theme::ROW_SEL);
                    } else if resp.hovered() {
                        painter.rect_filled(rect, 2.0, theme::ROW_HOVER);
                    }
                    // 文件/文件夹用 Windows 系统图标；取不到才回退 Lucide
                    let icon_rect = egui::Rect::from_center_size(
                        rect.left_center() + vec2(13.0, 0.0),
                        vec2(14.0, 14.0),
                    );
                    paint_kind(ui.painter(), ui.ctx(), icon_rect, &e.path, e.is_dir);
                    let name_max = (width - COL_SIZE - COL_TIME - 40.0).max(50.0);
                    if editing {
                        if let Some(r) = renaming.as_mut() {
                            let nr = egui::Rect::from_min_size(
                                rect.left_top() + vec2(NAME_INDENT, (ROW_H - 20.0) * 0.5),
                                vec2(name_max.max(80.0), 20.0),
                            );
                            inline_rename(ui, nr, side, i, r, &mut out);
                        }
                    } else {
                        painter.text(
                            rect.left_center() + vec2(NAME_INDENT, 0.0),
                            egui::Align2::LEFT_CENTER,
                            truncate_to_width(&e.name, name_max),
                            egui::FontId::proportional(12.0),
                            tint(e, f),
                        );
                    }
                    painter.text(
                        rect.right_center() - vec2(COL_TIME + 8.0, 0.0),
                        egui::Align2::RIGHT_CENTER,
                        if e.is_dir { String::new() } else { human_size(e.size) },
                        egui::FontId::monospace(10.5),
                        theme::FAINT,
                    );
                    painter.text(
                        rect.right_center() - vec2(6.0, 0.0),
                        egui::Align2::RIGHT_CENTER,
                        human_time(e.modified),
                        egui::FontId::proportional(10.5),
                        theme::FAINT,
                    );
                }
                if resp.clicked() {
                    // 修饰键在这一帧内读一次就够（Shift 范围、Ctrl 加选）
                    let mods = ui.input(|inp| inp.modifiers);
                    Pane::click_select(&mut pane.cursor, &mut pane.marks, i, mods);
                    out.wants_active = true;
                }
                if resp.drag_started() {
                    // 拖的是「已标记的一堆」就原样保留；拖的是没标记的，
                    // 才把选择收成这一个——不然拖一次就把攒了半天的选择冲掉了
                    if !pane.marks.contains(&i) {
                        pane.marks.clear();
                        pane.cursor = Some(i);
                    }
                    out.drag_start = Some(i);
                    out.wants_active = true;
                }
                if resp.double_clicked() {
                    out.open = Some(e.path.clone());
                }
                if resp.secondary_clicked() {
                    // 右键菜单说的是「这一个文件」，所以清掉标记收成单选，
                    // 否则菜单里的「删除」会删掉一堆你没看着的东西
                    pane.marks.clear();
                    pane.cursor = Some(i);
                    out.wants_active = true;
                    out.ctx = Some((i, resp.interact_pointer_pos().unwrap_or(rect.center())));
                }
            }
            }

            // 框选的那个框：画在最上层，压在文件上面。
            // 半透明填充 + 1px 边——只用边框的话，扫过白底缩略图时会看不清范围。
            if let Some((a, b)) = pane.marquee {
                let m = egui::Rect::from_two_pos(a, b);
                let pn = ui.painter();
                pn.rect_filled(m, 0.0, theme::ACCENT.gamma_multiply(0.12));
                pn.rect_stroke(
                    m,
                    0.0,
                    Stroke::new(1.0, theme::ACCENT),
                    egui::StrokeKind::Inside,
                );
            }

            // 目录读不了（权限拒绝）时说清楚，不要只留一片空白。
            // 资源管理器这里会写「你当前无权访问该文件夹」。
            if pane.entries.is_empty() && pane.denied && pane.marquee.is_none() {
                ui.add_space(36.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(lang.t(
                            "无法读取此文件夹：拒绝访问",
                            "You don't have permission to view this folder",
                        ))
                        .size(12.0)
                        .color(theme::DIM),
                    );
                });
            }
        });

    out
}

/// 缩略图视图。
///
/// 一格 = 图标区（92px）+ 文件名。目录画文件夹，图片放真实缩略图（后台解码），
/// 其余文件画系统 Shell 图标。格子尺寸写死：窗口缩放时只有列数变，格子本身不变——
/// 跟表格列定宽是同一个道理，不能让内容一动就整片重排。
fn grid_rows(
    side: usize,
    pane: &mut Pane,
    vis: &[usize],
    f: Filters,
    renaming: &mut Option<Renaming>,
    thumbs: &mut thumbs::Thumbs,
    _icons: &mut svg_icons::Icons,
    out: &mut PaneOut,
    ui: &mut Ui,
) {
    const TW: f32 = 116.0;
    const TH: f32 = 148.0;
    const BOX: f32 = 94.0;

    let avail = ui.available_width().max(TW);
    let cols = ((avail / TW).floor() as usize).max(1);
    let rows = vis.len().div_ceil(cols);
    let total_h = (rows as f32 * TH).max(TH);
    let (area, _) = ui.allocate_exact_size(vec2(avail, total_h), Sense::hover());
    let ctx = ui.ctx().clone();

    for (i, &idx) in vis.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let tile = egui::Rect::from_min_size(
            area.min + vec2(col as f32 * TW, row as f32 * TH),
            vec2(TW, TH),
        );
        // 大目录（几百个文件）只画看得见的那几行：不可见的还去解码缩略图会白烧 CPU。
        if !ui.is_rect_visible(tile) {
            continue;
        }
        if idx >= pane.entries.len() {
            continue;
        }
        #[cfg(test)]
        pane.test_rects.push((idx, tile));
        // 先取副本：下面要改 pane.cursor，不能再持有 entries 的借用。
        let (path, name, is_dir, mt) = {
            let e = &pane.entries[idx];
            (e.path.clone(), e.name.clone(), e.is_dir, e.modified)
        };
        // 框选扫过就标记
        if let Some((a, b)) = pane.marquee {
            if egui::Rect::from_two_pos(a, b).intersects(tile) {
                pane.marks.insert(idx);
                out.wants_active = true;
            }
        }
        let marked = pane.marks.contains(&idx);
        let focused = pane.cursor == Some(idx);
        let resp = ui.interact(
            tile,
            ui.id().with(("tile", pane.id, idx)),
            Sense::click_and_drag(),
        );
        let editing = renaming
            .as_ref()
            .map(|r| r.side == side && r.idx == idx)
            .unwrap_or(false);
        let painter = ui.painter().clone();
        if marked || focused {
            painter.rect_filled(tile.shrink(3.0), 4.0, theme::ROW_SEL);
        } else if resp.hovered() {
            painter.rect_filled(tile.shrink(3.0), 4.0, theme::ROW_HOVER);
        }

        let thumb_box = egui::Rect::from_center_size(
            pos2(tile.center().x, tile.top() + 10.0 + BOX / 2.0),
            vec2(BOX, BOX),
        );
        if is_dir {
            // 和列表、工具栏同一套 Lucide。手画的大文件夹是直角方框 + 顶盖，
            // 线条比 Lucide 硬，混在一屏里能看出是两套东西。
            paint_kind(
                &painter,
                &ctx,
                thumb_box.shrink(thumb_box.width() * 0.22),
                &path,
                true,
            );
        } else if thumbs::is_image(&path) {
            let st = thumbs.get(&ctx, &path, mt);
            if std::env::var("SKYARC_THUMB_DEBUG").is_ok() {
                eprintln!(
                    "[thumb] {name} -> {}",
                    match &st {
                        ThumbState::Ready(_) => "ready",
                        ThumbState::Loading => "loading",
                        ThumbState::Failed => "failed",
                    }
                );
            }
            match st {
                ThumbState::Ready(tex) => draw_thumb(&painter, thumb_box, &tex),
                // 还没解出来 / 解不出来，都退回类型图标——
                // 包括「扩展名说是图片、但内容不是」这种坏文件。
                // 这里原本用的是通用折角纸，于是 .png 会显示成一张文本样子的纸，
                // 看着像类型判断坏了。
                _ => paint_kind(
                    &painter,
                    &ctx,
                    thumb_box.shrink(thumb_box.width() * 0.22),
                    &path,
                    is_dir,
                ),
            }
        } else {
            // 不是图片：统一用系统 Shell 图标（更大尺寸）
            paint_kind(
                &painter,
                &ctx,
                thumb_box.shrink(thumb_box.width() * 0.22),
                &path,
                is_dir,
            );
        }

        if editing {
            if let Some(r) = renaming.as_mut() {
                let nr = egui::Rect::from_min_size(
                    pos2(tile.left() + 6.0, thumb_box.bottom() + 4.0),
                    vec2(TW - 12.0, 20.0),
                );
                inline_rename(ui, nr, side, idx, r, out);
            }
        } else {
            let col_tint = tint(&pane.entries[idx], f);
            // 文件名给两行：一行放不下时单行截断会让「Skynet-Club-icons」和
            // 「Skynet-Club-logo」都变成「Skynet-Club-ico…」，等于没写名字。
            let (l1, l2) = wrap_two(&name, TW - 12.0);
            let font = egui::FontId::proportional(11.5);
            painter.text(
                pos2(tile.center().x, thumb_box.bottom() + 6.0),
                egui::Align2::CENTER_TOP,
                l1,
                font.clone(),
                col_tint,
            );
            if !l2.is_empty() {
                painter.text(
                    pos2(tile.center().x, thumb_box.bottom() + 6.0 + 14.0),
                    egui::Align2::CENTER_TOP,
                    l2,
                    font,
                    col_tint,
                );
            }
        }

        if resp.clicked() {
            Pane::click_select(&mut pane.cursor, &mut pane.marks, idx, ui.input(|i| i.modifiers));
            out.wants_active = true;
        }
        if resp.drag_started() {
            if !pane.marks.contains(&idx) {
                pane.marks.clear();
                pane.cursor = Some(idx);
            }
            out.drag_start = Some(idx);
            out.wants_active = true;
        }
        if resp.double_clicked() {
            out.open = Some(path.clone());
        }
        if resp.secondary_clicked() {
            pane.marks.clear();
            pane.cursor = Some(idx);
            out.ctx = Some((idx, resp.interact_pointer_pos().unwrap_or(tile.center())));
        }
    }
}

/// 按像素宽度把文件名断成两行（11.5px 比例字体的粗估）。
///
/// 不引 unicode 断行库：文件名里几乎不含空格，按宽度硬断反而更可预测——
/// 同一个名字在同一个窗口宽度下永远断在同一处，不会因为字体回退变来变去。
fn wrap_two(name: &str, max_px: f32) -> (String, String) {
    let cw = |c: char| if (c as u32) > 0x2E80 { 11.5 } else { 6.0 };

    let mut w = 0.0f32;
    let mut cut = 0usize;
    // 文件名里最常见的切分点是 - _ . 和空格。硬断会把
    // 「Skynet-Club-Downer-logo.svg」切成 "Skynet-Club-Downe" + "r-logo.svg"，
    // 断在分隔符后面则变成 "Skynet-Club-Downer-" + "logo.svg"，读起来是词。
    let mut sep_cut = 0usize;
    let mut sep_w = 0.0f32;

    for (i, c) in name.char_indices() {
        let nw = w + cw(c);
        if nw > max_px {
            break;
        }
        w = nw;
        cut = i + c.len_utf8();
        if matches!(c, '-' | '_' | '.' | ' ') {
            sep_cut = cut;
            sep_w = w;
        }
    }

    if cut >= name.len() {
        return (name.to_string(), String::new());
    }
    // 分隔点至少占到一半宽度才用它：否则第一行会短得只剩 "Skynet-"，
    // 下面那一行挤着整个名字，反而更难看。
    let use_cut = if sep_cut > 0 && sep_w >= max_px * 0.5 {
        sep_cut
    } else {
        cut
    };

    let l1 = name[..use_cut].to_string();
    let mut l2 = String::new();
    let mut w2 = 0.0f32;
    for c in name[use_cut..].chars() {
        if w2 + cw(c) > max_px {
            l2.push('…');
            break;
        }
        l2.push(c);
        w2 += cw(c);
    }
    // 第二行只剩两三个字符（"Skynet-Club-Logo-" / "svg"）比一行省略号更难看：
    // 那种情况下断行没有换来任何信息，不如老实截断成一行。
    if l2.chars().count() < 4 {
        return (truncate_to_width(name, max_px), String::new());
    }
    (l1, l2)
}
/// 真缩略图：等比缩进 92×92 的框里，不裁切、不拉伸。
fn draw_thumb(painter: &egui::Painter, b: egui::Rect, tex: &egui::TextureHandle) {
    let size = tex.size_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return;
    }
    let scale = (b.width() / size.x).min(b.height() / size.y).min(1.0);
    let draw = size * scale;
    let r = egui::Rect::from_center_size(b.center(), draw);
    painter.image(
        tex.id(),
        r,
        egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    // 细边框：深色缩略图在深色底上会「飘」，一圈描边把它钉住
    painter.rect_stroke(r, 2.0, Stroke::new(1.0, theme::SEP), StrokeKind::Outside);
}

fn save_png(path: &str, img: &egui::ColorImage) -> Result<(), String> {
    let (w, h) = (img.width() as u32, img.height() as u32);
    let bytes: Vec<u8> = img
        .pixels
        .iter()
        .flat_map(|p| [p.r(), p.g(), p.b(), p.a()])
        .collect();
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&bytes).map_err(|e| e.to_string())?;
    Ok(())
}

/// 「已复制到剪贴板」这句话怎么说。
///
/// 一个文件说名字，多个说数量——刚点完那一刻，用户要确认的是
/// 「我复制的是不是它」，不是「一共有几个」。
fn clipboard_note(paths: &[PathBuf]) -> String {
    match paths {
        [one] => format!(
            "{} 已复制到剪贴板 —— 到微信 / 其他应用里 Ctrl+V",
            one.file_name().unwrap_or_default().to_string_lossy()
        ),
        many => format!(
            "已复制 {} 项到剪贴板 —— 到微信 / 其他应用里 Ctrl+V",
            many.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 面包屑的根那一级必须用**路径自己**，不能写死 "/"。
    ///
    /// 这条是给 Windows 定的：那边没有「根目录」，每个盘是一棵树的根。
    /// 写死 "/" 的话第一段显示 "/"、点下去跳到 C:\\，看着像坏的。
    /// 测试用 MAIN_SEPARATOR 拼期望值，所以在两个平台上都跑得动——
    /// 用 cfg 分支写的逻辑只能在 Windows 上验，而 CI 通常不是 Windows。
    #[test]
    fn crumb_root_uses_the_path_itself() {
        let sep = std::path::MAIN_SEPARATOR;
        let root = PathBuf::from(format!("/{sep}"));
        // 根：原样显示，不加分隔符
        assert_eq!(crumb_text(&root, true), root.display().to_string());

        let p = PathBuf::from(format!("/{sep}home{sep}me{sep}proj"));
        // 非根：名字 + 一个分隔符，不是 name + "/"
        assert_eq!(crumb_text(&p, false), format!("proj{sep}"));
    }

    /// 祖先链拼成面包屑时，段与段不能出现两个分隔符。
    #[test]
    fn crumb_segments_do_not_double_the_separator() {
        let sep = std::path::MAIN_SEPARATOR;
        let p = if cfg!(windows) {
            PathBuf::from(format!("C:{sep}home{sep}me"))
        } else {
            PathBuf::from(format!("/{sep}home{sep}me"))
        };
        let mut chain: Vec<PathBuf> = p.ancestors().map(|x| x.to_path_buf()).collect();
        chain.reverse();
        let joined: String = chain
            .iter()
            .enumerate()
            .map(|(i, seg)| crumb_text(seg, i == 0))
            .collect();
        // 期望 / home/ me/ （分隔符数 = 3，不是 4）
        assert_eq!(joined.matches(sep).count(), 3, "拼出来是 {joined:?}");
        assert!(!joined.contains(&format!("{sep}{sep}")), "出现双分隔符：{joined:?}");
    }

    /// 布局几何的硬约束：四块互不重叠、每块都在内容区里、缝恰好 1px。
    ///
    /// 这条测的不是「看起来对」——重叠 1px 在截图里根本看不出来，
    /// 但拖拽落点会判错栏（文件搬进自己想去的隔壁栏）。
    #[test]
    fn layout_rects_never_overlap_and_stay_inside() {
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 700.0));
        let snap = |v: f32| v;
        let gap = 1.0;

        for (layout, want) in [
            (PaneLayout::One, 1),
            (PaneLayout::Two, 2),
            (PaneLayout::Three, 3),
        ] {
            let rs = layout_rects(layout, area, 0.42, 0.66, gap, &snap);
            assert_eq!(rs.len(), want, "{layout:?} 栏数不对");

            for (i, r) in rs.iter().enumerate() {
                assert!(
                    r.width() > 0.0 && r.height() > 0.0,
                    "{layout:?} 第 {i} 栏没有面积：{r:?}"
                );
                // 每栏都要落在内容区里——超出去就是「右侧窗体超出界面」
                assert!(
                    r.min.x >= area.min.x - 0.01
                        && r.min.y >= area.min.y - 0.01
                        && r.max.x <= area.max.x + 0.01
                        && r.max.y <= area.max.y + 0.01,
                    "{layout:?} 第 {i} 栏出界：{r:?}"
                );
            }
            // 两两不相交
            for i in 0..rs.len() {
                for j in i + 1..rs.len() {
                    let inter = rs[i].intersect(rs[j]);
                    assert!(
                        inter.width() <= 0.01 || inter.height() <= 0.01,
                        "{layout:?} 第 {i} 栏和第 {j} 栏重叠：{inter:?}"
                    );
                }
            }
        }

    }
    /// 拖拽/粘贴共用的搬运逻辑。测的是「文件真的动了吗」，
    /// 不是「函数返回了 1」——返回 1 但文件没动才是最难查的那种坏。
    /// 撤销是危险操作：测「文件真的回去了吗」，不是「返回了 1」。
    #[test]
    fn undo_puts_things_back() {
        let base = std::env::temp_dir().join(format!("skyarc-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();

        // 移动 → 撤销 → 文件回到原处，目标里没有
        let f = a.join("memo.txt");
        std::fs::write(&f, b"keep").unwrap();
        let (moved, _) = transfer_paths(vec![f.clone()], &b, true);
        assert_eq!(moved.len(), 1);
        assert!(b.join("memo.txt").exists());

        let steps = moved
            .into_iter()
            .map(|(was, now)| UndoStep::MoveBack { was, now })
            .collect();
        let (done, problems) = apply_undo(steps);
        assert_eq!(done, 1, "{problems:?}");
        assert!(problems.is_empty(), "{problems:?}");
        assert!(f.exists(), "撤销后源文件没回来");
        assert!(!b.join("memo.txt").exists(), "撤销后目标还留着");

        // 复制 → 撤销 → 只删掉副本，源不动
        let g = a.join("copy.txt");
        std::fs::write(&g, b"c").unwrap();
        let (copied, _) = transfer_paths(vec![g.clone()], &b, false);
        let steps = copied.into_iter().map(|(_, now)| UndoStep::Remove(now)).collect();
        let (done, _) = apply_undo(steps);
        assert_eq!(done, 1);
        assert!(g.exists(), "撤销复制不该删源文件");
        assert!(!b.join("copy.txt").exists(), "副本没删掉");

        // 目标已被别人删掉：撤销要报问题，不能假装成功
        let h = a.join("gone.txt");
        std::fs::write(&h, b"g").unwrap();
        let (moved, _) = transfer_paths(vec![h.clone()], &b, true);
        std::fs::remove_file(b.join("gone.txt")).unwrap();
        let steps = moved
            .into_iter()
            .map(|(was, now)| UndoStep::MoveBack { was, now })
            .collect();
        let (done, problems) = apply_undo(steps);
        assert_eq!(done, 0, "目标已经不在了，不该算成功");
        assert_eq!(problems.len(), 1, "必须报出来，不能静默");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn drop_target_rules() {
        use egui::{pos2, Rect};
        let l = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let r = Rect::from_min_max(pos2(101.0, 0.0), pos2(200.0, 100.0));
        let rects = [l, r];

        // 从左拖到右：有效
        assert_eq!(
            drop_target(pos2(150.0, 50.0), &rects, 0),
            Some(1)
        );
        // 拖回自己那栏：取消
        assert_eq!(drop_target(pos2(50.0, 50.0), &rects, 0), None);
        // 拖到窗口外：取消
        assert_eq!(drop_target(pos2(500.0, 500.0), &rects, 0), None);
    }

    #[test]
    fn transfer_moves_copies_and_never_overwrites() {
        let base = std::env::temp_dir().join(format!("skyarc-mv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();

        let f = a.join("note.txt");
        std::fs::write(&f, b"hello").unwrap();

        // 移动：源没了，目标内容对
        let (moved, err) = transfer_paths(vec![f.clone()], &b, true);
        assert_eq!(moved.len(), 1, "移动失败：{err:?}");
        assert!(!f.exists(), "移动之后源文件应该不在了");
        assert_eq!(std::fs::read(b.join("note.txt")).unwrap(), b"hello");

        // 再送一个同名文件过去：不覆盖，自动加副本
        std::fs::write(&f, b"second").unwrap();
        let (moved, _) = transfer_paths(vec![f.clone()], &b, true);
        assert_eq!(moved.len(), 1);
        assert_eq!(
            std::fs::read(b.join("note.txt")).unwrap(),
            b"hello",
            "同名文件被覆盖了——这是不可逆的，绝不能发生"
        );
        assert!(b.join("note (副本).txt").exists(), "没生成副本");

        // 拖回自己所在的目录：什么都不做，不能凭空生副本
        let (moved, _) = transfer_paths(vec![b.join("note.txt")], &b, true);
        assert_eq!(moved.len(), 0, "同目录移动产生了多余文件");

        // 复制：两边都在
        let g = a.join("copy.txt");
        std::fs::write(&g, b"cc").unwrap();
        let (moved, _) = transfer_paths(vec![g.clone()], &b, false);
        assert_eq!(moved.len(), 1);
        assert!(g.exists(), "复制不该删掉源文件");
        assert_eq!(std::fs::read(b.join("copy.txt")).unwrap(), b"cc");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unique_path_adds_suffix() {
        let dir = std::env::temp_dir().join(format!("skyarc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        std::fs::write(&a, b"x").unwrap();
        let cand = unique_path(&a);
        assert_eq!(cand.file_name().unwrap().to_string_lossy(), "a (副本).txt");
        assert!(!cand.exists());
        std::fs::write(&cand, b"y").unwrap();
        let cand2 = unique_path(&a);
        assert_eq!(cand2.file_name().unwrap().to_string_lossy(), "a (副本 2).txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(not(windows))]
    fn shell_quote_handles_quotes_and_spaces() {
        // 路径里的单引号是这条函数唯一存在的理由
        assert_eq!(
            shell_quote(Path::new("/tmp/a b")),
            "'/tmp/a b'"
        );
        assert_eq!(
            shell_quote(Path::new("/tmp/it's")),
            r"'/tmp/it'\''s'"
        );
    }

    #[test]
    fn wrap_two_breaks_at_separator() {
        // 长名字应该在连字符后断，而不是把单词切成两半
        let (a, b) = wrap_two("Skynet-Club-Downer-logo.svg", 104.0);
        assert!(a.ends_with('-'), "第一行应当以连字符结尾，实际：{a:?}");
        assert!(!b.is_empty(), "第二行不该为空");
        // 短名字一行放得下就不该断
        let (c, d) = wrap_two("favicon.png", 104.0);
        assert_eq!(c, "favicon.png");
        assert!(d.is_empty());
    }

    #[test]
    #[cfg(not(windows))]
    fn classify_by_path() {
        assert!(matches!(classify(Path::new("/usr/bin/ls")), Origin::Software));
        assert!(matches!(classify(Path::new("/etc/hosts")), Origin::System));
        assert!(matches!(classify(Path::new("/home/u/x")), Origin::Personal));
    }

    #[test]
    #[cfg(windows)]
    fn classify_by_path_windows() {
        assert!(matches!(
            classify(Path::new("C:\\Windows\\System32\\notepad.exe")),
            Origin::System
        ));
        assert!(matches!(
            classify(Path::new("C:\\Program Files\\App\\app.exe")),
            Origin::Software
        ));
        assert!(matches!(
            classify(Path::new("C:\\Users\\u\\Documents\\x.txt")),
            Origin::Personal
        ));
    }
}

/// 窗口四边/四角拖拽调整大小。
///
/// 为什么必须自己做：窗口是 `with_decorations(false)`（自绘标题栏），
/// 没了系统边框，也就没了系统给的 resize 热区。X11 下根本拉不动，
/// Wayland 下能不能拉取决于合成器。`BeginResize` 是 eframe 给的正路：
/// 告诉窗口系统「用户抓住了这条边」，之后由它接管，跟系统边框一个效果。
///
/// 只在最外侧 5px 生效，这样卡片里的文件行、滚动条都还能正常点。
fn window_resize(ctx: &egui::Context) {
    use egui::viewport::ResizeDirection as D;

    // 最大化时没有边可拉
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(p) = ctx.pointer_latest_pos() else {
        return;
    };
    let r = ctx.content_rect();
    const E: f32 = 5.0;

    let l = p.x <= r.left() + E;
    let rt = p.x >= r.right() - E;
    let t = p.y <= r.top() + E;
    let b = p.y >= r.bottom() - E;

    let hit = match (l, rt, t, b) {
        (true, _, true, _) => Some((D::NorthWest, egui::CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((D::NorthEast, egui::CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((D::SouthWest, egui::CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((D::SouthEast, egui::CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((D::West, egui::CursorIcon::ResizeHorizontal)),
        (_, true, _, _) => Some((D::East, egui::CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((D::North, egui::CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((D::South, egui::CursorIcon::ResizeVertical)),
        _ => None,
    };
    let Some((dir, icon)) = hit else { return };

    ctx.set_cursor_icon(icon);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
    }
}

/// 窗口图标。和标题栏那张是同一个 PNG，只是这里给的是原始 RGBA 像素。
fn app_icon_data() -> egui::IconData {
    const PNG: &[u8] = include_bytes!("../assets/icon-128.png");
    let fallback = || egui::IconData {
        rgba: vec![0; 128 * 128 * 4],
        width: 128,
        height: 128,
    };
    let Ok(mut reader) = png::Decoder::new(PNG).read_info() else {
        return fallback();
    };
    let mut buf = vec![0; reader.output_buffer_size()];
    let Ok(info) = reader.next_frame(&mut buf) else {
        return fallback();
    };
    egui::IconData {
        rgba: buf[..info.buffer_size()].to_vec(),
        width: info.width,
        height: info.height,
    }
}

fn selected_renderer() -> eframe::Renderer {
    // 默认 glow：OpenGL 薄封装，启动内存远低于 wgpu（实测私有内存 78M vs 485M）。
    // 老显卡 / 虚拟机 / 远程桌面没有可用 OpenGL 时，main 会自动回退 wgpu 兜底，
    // 也可以用 SKYNET_RENDERER=wgpu 显式指定。
    match std::env::var("SKYNET_RENDERER") {
        Ok(v) if v.eq_ignore_ascii_case("wgpu") => eframe::Renderer::Wgpu,
        _ => eframe::Renderer::Glow,
    }
}

fn main() -> eframe::Result<()> {
    term::install_panic_hook();
    // 单实例：已有窗口在跑就把它叫出来，自己直接退出。
    // QA 自动化要并排开两个截图时才用 SKYARC_ALLOW_MULTI=1 放宽。
    #[cfg(windows)]
    if std::env::var_os("SKYARC_ALLOW_MULTI").is_none() && !single_instance::acquire() {
        return Ok(());
    }
    // 接着上次的窗口大小开。第一次启动才用默认的最小尺寸——
    // 「记住了布局和目录，却没记住窗口多大」是最容易露馅的那种不一致。
    let saved_size = load_state()
        .and_then(|v| {
            let a = v.get("window")?.as_array()?;
            Some(egui::vec2(
                a.first()?.as_f64()? as f32,
                a.get(1)?.as_f64()? as f32,
            ))
        })
        .filter(|s| s.x >= 980.0 && s.y >= 600.0)
        .unwrap_or(egui::vec2(980.0, 600.0));

    let renderer = selected_renderer();
    term::log(&format!(
        "启动：renderer={renderer} os={} arch={}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    let result = run_app(renderer, saved_size);
    // glow 起不来（老显卡 / 虚拟机 / 远程桌面没有可用 OpenGL）时自动回退 wgpu：
    // 兼容性兜底，用户无感知，界面不变丑。
    match &result {
        Err(e) if renderer == eframe::Renderer::Glow => {
            term::log(&format!("glow 初始化失败（{e}），自动回退 wgpu"));
            run_app(eframe::Renderer::Wgpu, saved_size)
        }
        _ => result,
    }
}

/// 用指定渲染后端起窗口。glow 初始化失败会返回 Err，由 main 决定是否回退 wgpu。
fn run_app(renderer: eframe::Renderer, saved_size: egui::Vec2) -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        renderer,
        viewport: egui::ViewportBuilder::default()
            // 启动就是最小尺寸：先给一个够用但不占地方的小窗，
            // 需要更大自己拉——不要一上来就铺满别人的桌面。
            .with_inner_size([saved_size.x, saved_size.y])
            .with_min_inner_size([980.0, 600.0])
            .with_title("天网·文件管理器 · Skynet.Club")
            // 与 .desktop 的 StartupWMClass 一致，Dock 里才归并成同一个应用
            .with_app_id("skynet-files")
            // 自己画标题栏：只有自绘才能把「· Skynet.Club」放进标题行
            .with_decorations(false)
            // 窗口图标：X11 下 WM 用 _NET_WM_ICON 画 Dock/Alt-Tab；
            // Wayland 下 GNOME 走的是 app_id 找 .desktop，这条路不生效，
            // 两条都得有（scripts/install-desktop.sh 装的是另一条）。
            .with_icon(app_icon_data()),
        ..Default::default()
    };
    let result = eframe::run_native(
        "天网·文件管理器 · Skynet.Club",
        opts,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    );
    if let Err(e) = &result {
        term::log(&format!("run_native 失败：{e}"));
    }
    result
}


/// 文件图标只从系统 Shell 取；取不到就空着，不再画自定义文件图标。
fn paint_kind(
    painter: &egui::Painter,
    ctx: &egui::Context,
    rect: egui::Rect,
    path: &Path,
    is_dir: bool,
) {
    let _ = shell_icons::paint(painter, ctx, path, is_dir, rect);
}

/// 松手时落点算哪一栏。
///
/// 三条规则：拖到窗口外取消（不做「拖出去删除」，太容易误操作）；
/// 拖回自己那栏取消（同目录移动没有意义，只会生出「副本」）；
/// 其余按指针在哪块矩形里算。
fn drop_target(pos: egui::Pos2, rects: &[egui::Rect], from: usize) -> Option<usize> {
    // 落在哪一栏就是哪一栏。写死两个分支的话，三栏里
    // 第三栏永远接不到文件——拖过去会静默什么都不发生。
    let to = rects.iter().position(|r| r.contains(pos))?;
    if to == from {
        None
    } else {
        Some(to)
    }
}

/// 把一批路径搬（`cut`）或拷到 `dest`，同步执行。
///
/// 只给单测用。界面走的是 `transfer::Tx`（后台线程），但搬运逻辑是同一个
/// `run_job`——不许两边各写一份，那样两边会慢慢长歪，测试一直绿，
/// 而真实操作走的是另一条路。
#[cfg(test)]
fn transfer_paths(
    paths: Vec<PathBuf>,
    dest: &Path,
    cut: bool,
) -> (Vec<(PathBuf, PathBuf)>, Option<String>) {
    // 同步版：只给单测用。界面上走的是 transfer::Tx（后台线程），
    // 但搬运逻辑是同一个 run_job——不许两边各写一份。
    let kind = if cut { transfer::Kind::Move } else { transfer::Kind::Copy };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let (moved, problems, _) =
        transfer::run_job(&paths, dest, kind, transfer::Via::Drag, platform::CopyMode::from_env(), &|_| {}, &|_| {}, &|_| {}, &cancel, |_, _| {});
    (moved, problems.into_iter().next())
}


/// 执行撤销步骤：反向跑，最后动的东西先还原。
///
/// 提成自由函数是为了能单测——撤销是危险操作，测不了就等于没做。
/// 返回（成功数，问题描述）。**任何一步失败都要报出来**：
/// 「撤销了」但文件没回去，比直接报错危险得多。
fn apply_undo(steps: Vec<UndoStep>) -> (usize, Vec<String>) {
    let mut done = 0usize;
    let mut problems: Vec<String> = Vec::new();

    for step in steps.into_iter().rev() {
        match step {
            UndoStep::MoveBack { was, now } => {
                if !now.exists() {
                    problems.push(format!("{} 已经不在了", now.display()));
                    continue;
                }
                if was.exists() {
                    problems.push(format!("{} 已有同名文件", was.display()));
                    continue;
                }
                if let Some(parent) = was.parent() {
                    if !parent.exists() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                match platform::move_path(&now, &was) {
                    Ok(()) => done += 1,
                    Err(_) => problems.push(format!("{} 搬不回去", now.display())),
                }
            }
            UndoStep::Remove(p) => {
                if !p.exists() {
                    // 已经不在了就是已经撤掉了，不算失败
                    done += 1;
                    continue;
                }
                match platform::remove_path(&p) {
                    Ok(()) => done += 1,
                    Err(_) => problems.push(format!("{} 删不掉", p.display())),
                }
            }
        }
    }

    (done, problems)
}

/// `$USER` / `$LOGNAME`。foot 里「个人：xxx」要写具体是谁——
/// 单机单用户下，「个人」两个字等于没说。
///
/// 不查 NSS（`getpwuid`）：接了 LDAP / SSSD 的机器上可能卡几秒，
/// 而 foot 每帧都要用。环境变量在桌面会话里一定有，取不到就写「我」。
fn user_name() -> String {
    // Unix 是 USER / LOGNAME；Windows 是 USERNAME（前两个那边没有）。
    // 漏了 Windows 那个也不会崩，只是 foot 里永远显示「我」——
    // 而这行字存在的意义就是写清楚是谁。
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "我".to_string())
}


#[cfg(test)]
mod filter_qa {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[cfg(windows)]
    #[test]
    fn drive_root_programs_is_software() {
        assert_eq!(
            classify_windows(Path::new("D:\\Programs\\SomeApp\\app.exe")),
            Origin::Software
        );
        assert_eq!(
            classify_windows(Path::new("D:\\Program Files\\SomeApp")),
            Origin::Software
        );
        assert_eq!(
            classify_windows(Path::new("D:\\Users\\me\\Programs\\x")),
            Origin::Personal
        );
    }

    fn ent(name: &str, hidden: bool, origin: Origin, age: Option<Duration>) -> Entry {
        Entry {
            path: PathBuf::from(name),
            name: name.into(),
            is_dir: false,
            is_link: false,
            size: 1,
            modified: age.map(|d| SystemTime::now() - d),
            origin,
            hidden,
        }
    }

    fn pane_with(entries: Vec<Entry>) -> Pane {
        let mut pane = Pane::new(PathBuf::from("."), "qa");
        pane.entries = entries;
        pane
    }

    #[test]
    fn hidden_toggle_changes_visible_set() {
        let pane = pane_with(vec![
            ent("visible.txt", false, Origin::Personal, None),
            ent(".dotfile", true, Origin::Personal, None),
            ent("win-hidden.txt", true, Origin::Personal, None),
        ]);
        let off = Filters {
            show_hidden: false,
            ..Filters::default()
        };
        let on = Filters {
            show_hidden: true,
            ..Filters::default()
        };
        assert_eq!(visible_indices(&pane, off, ""), vec![0]);
        assert_eq!(visible_indices(&pane, on, ""), vec![0, 1, 2]);
    }

    #[test]
    fn recent_toggle_hides_old_entries() {
        let pane = pane_with(vec![
            ent("new.txt", false, Origin::Personal, Some(Duration::from_secs(60))),
            ent("old.txt", false, Origin::Personal, Some(Duration::from_secs(3 * 86400))),
        ]);
        let off = Filters::default();
        let on = Filters {
            only_recent: true,
            ..Filters::default()
        };
        assert_eq!(visible_indices(&pane, off, ""), vec![0, 1]);
        assert_eq!(visible_indices(&pane, on, ""), vec![0]);
    }

    #[test]
    fn sort_dirs_first_and_toggle_direction() {
        let mut a = ent("a.txt", false, Origin::Personal, None);
        a.size = 30;
        let mut b = ent("b.txt", false, Origin::Personal, None);
        b.size = 10;
        let mut d = ent("dir", false, Origin::Personal, None);
        d.is_dir = true;
        d.size = 1;
        let mut pane = pane_with(vec![a, b, d]);

        pane.sort = SortKey::Size;
        pane.sort_desc = false;
        pane.sort_entries();
        let names: Vec<&str> = pane.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["dir", "b.txt", "a.txt"]);

        pane.sort_desc = true;
        pane.sort_entries();
        let names: Vec<&str> = pane.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["dir", "a.txt", "b.txt"]);
    }

    #[test]
    fn tint_switches_change_file_color() {
        let e = ent("system.dll", false, Origin::System, None);
        let on = Filters::default();
        let off = Filters {
            tint_system: false,
            ..Filters::default()
        };
        assert_ne!(tint(&e, on), tint(&e, off));
        assert_eq!(tint(&e, off), theme::TEXT);
    }
}
// ————————————————————— 界面级自动化测试 —————————————————————
//
// 这些测试把真正的 egui 输入事件（指针、键盘、文字）喂给 App::ui_impl，
// 走的是和窗口里一模一样的代码路径：点选、双击、F2/F7、Delete、Ctrl+C/V……
// 不依赖 Windows 桌面，也不弹任何窗口。
#[cfg(test)]
mod ui_tests {
    use super::*;

    struct Ui {
        ctx: egui::Context,
        app: App,
        t: f64,
    }

    impl Ui {
        fn new(left: &Path, right: &Path, view: ViewMode) -> Self {
            let ctx = egui::Context::default();
            let mut app = App::base(&ctx, left.to_path_buf(), right.to_path_buf());
            for (i, dir) in [(0usize, left), (1usize, right)] {
                let p = dir.to_path_buf();
                let pane = &mut app.panes[i];
                pane.cwd = p.clone();
                pane.input = p.to_string_lossy().into_owned();
                pane.history = vec![p];
                pane.hist_pos = 0;
                pane.view = view;
            }
            app.load_all_sync();
            app.booted = true;
            let mut ui = Self { ctx, app, t: 10.0 };
            ui.idle();
            ui
        }

        fn frame(&mut self, events: Vec<egui::Event>, _modifiers: egui::Modifiers) {
            self.t += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 1000.0),
                )),
                events,
                focused: true,
                time: Some(self.t),
                ..Default::default()
            };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(raw, |ui| app.ui_impl(ui));
            // 无头环境没有真正的 GPU 纹理管理器，帧末把纹理增量清掉（否则 Drop 会 panic）。
            out.textures_delta.clear();
        }

        fn idle(&mut self) {
            self.frame(Vec::new(), egui::Modifiers::NONE);
        }

        fn key(&mut self, key: egui::Key, mods: egui::Modifiers) {
            // egui 的 InputState::modifiers 只认 ModifiersChanged 事件（和真窗口一致）。
            self.frame(vec![egui::Event::ModifiersChanged(mods)], mods);
            self.frame(
                vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: mods,
                }],
                mods,
            );
            self.frame(
                vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: false,
                    repeat: false,
                    modifiers: mods,
                }],
                mods,
            );
            self.frame(
                vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
                egui::Modifiers::NONE,
            );
            self.idle();
        }

        fn type_text(&mut self, s: &str) {
            for ch in s.chars() {
                self.frame(
                    vec![egui::Event::Text(ch.to_string())],
                    egui::Modifiers::NONE,
                );
            }
            self.idle();
        }

        fn click_at(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)], egui::Modifiers::NONE);
            self.frame(
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                egui::Modifiers::NONE,
            );
            self.frame(
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                egui::Modifiers::NONE,
            );
            self.idle();
        }

        /// 连点两下（同一位置、间隔一帧），走 egui 自己的双击识别。
        fn double_click_at(&mut self, pos: egui::Pos2) {
            self.click_at(pos);
            self.t += 0.01;
            self.click_at(pos);
        }

        fn rect_of(&self, name: &str) -> egui::Rect {
            let pane = &self.app.panes[0];
            let idx = pane
                .entries
                .iter()
                .position(|e| e.name == name)
                .unwrap_or_else(|| panic!("目录里没有 {name}"));
            pane.test_rects
                .iter()
                .find(|(i, _)| *i == idx)
                .map(|(_, r)| *r)
                .unwrap_or_else(|| panic!("这一帧没画出 {name} 的矩形"))
        }

        fn click_item(&mut self, name: &str) {
            let r = self.rect_of(name);
            self.click_at(r.center());
        }

        /// 让后台任务（搬运、删除、扫描）跑完并回到界面。
        fn pump_until(&mut self, done: impl Fn(&App) -> bool, ms: u64) -> bool {
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < ms as u128 {
                self.idle();
                std::thread::sleep(std::time::Duration::from_millis(30));
                if done(&self.app) {
                    return true;
                }
            }
            false
        }
    }

    fn temp_pair(tag: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("skynet-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let left = base.join("L");
        let right = base.join("R");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        (left, right)
    }

    #[test]
    fn click_selects_the_tile() {
        let (l, r) = temp_pair("click");
        std::fs::write(l.join("a.txt"), b"a").unwrap();
        std::fs::write(l.join("b.txt"), b"b").unwrap();
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        assert_eq!(ui.app.panes[0].cursor, None);
        ui.click_item("b.txt");
        let idx = ui.app.panes[0].entries.iter().position(|e| e.name == "b.txt").unwrap();
        assert_eq!(ui.app.panes[0].cursor, Some(idx), "点格子应该选中它");
        ui.click_item("a.txt");
        let idx_a = ui.app.panes[0].entries.iter().position(|e| e.name == "a.txt").unwrap();
        assert_eq!(ui.app.panes[0].cursor, Some(idx_a), "点另一个应该换选中");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn double_click_enters_folder() {
        let (l, r) = temp_pair("dbl");
        std::fs::create_dir_all(l.join("sub")).unwrap();
        std::fs::write(l.join("sub").join("in.txt"), b"x").unwrap();
        std::fs::write(l.join("a.txt"), b"a").unwrap();
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        let rect = ui.rect_of("sub");
        ui.double_click_at(rect.center());
        assert!(ui.pump_until(|a| a.panes[0].cwd == l.join("sub"), 3000), "双击目录应该进去");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn enter_opens_folder_and_backspace_goes_up() {
        let (l, r) = temp_pair("enter");
        std::fs::create_dir_all(l.join("sub")).unwrap();
        let mut ui = Ui::new(&l, &r, ViewMode::List);
        ui.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(ui.app.panes[0].cursor, Some(0), "↓ 应该选中第一项");
        ui.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(ui.pump_until(|a| a.panes[0].cwd == l.join("sub"), 3000), "回车应该进入目录");
        ui.key(egui::Key::Backspace, egui::Modifiers::NONE);
        assert!(ui.pump_until(|a| a.panes[0].cwd == l, 3000), "Backspace 应该回到上一级");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn f7_creates_folder_and_typing_renames_it() {
        let (l, r) = temp_pair("f7");
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.key(egui::Key::F7, egui::Modifiers::NONE);
        assert!(l.join("新建文件夹").is_dir(), "F7 应该立刻建出目录");
        assert!(ui.app.renaming.is_some(), "新建之后应该直接进入改名");
        ui.type_text("hello");
        ui.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(l.join("hello").is_dir(), "敲完名字回车应该改名成 hello");
        assert!(!l.join("新建文件夹").exists());
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn f2_renames_and_keeps_extension() {
        let (l, r) = temp_pair("f2");
        std::fs::write(l.join("alpha.txt"), b"a").unwrap();
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.click_item("alpha.txt");
        ui.key(egui::Key::F2, egui::Modifiers::NONE);
        assert!(ui.app.renaming.is_some(), "F2 应该进入就地改名");
        // 改名框默认选中主干（alpha），直接敲字应该替换主干、保留 .txt
        ui.type_text("beta");
        ui.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(l.join("beta.txt").exists(), "应该变成 beta.txt（扩展名保留）");
        assert!(!l.join("alpha.txt").exists());
        let idx = ui.app.panes[0].entries.iter().position(|e| e.name == "beta.txt").unwrap();
        assert_eq!(ui.app.panes[0].cursor, Some(idx), "改名后光标应该还停在那一项");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn shift_delete_removes_file() {
        let (l, r) = temp_pair("del");
        std::fs::write(l.join("doomed.txt"), b"x").unwrap();
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.click_item("doomed.txt");
        ui.key(egui::Key::Delete, egui::Modifiers::SHIFT);
        assert!(
            ui.pump_until(|_| !l.join("doomed.txt").exists(), 4000),
            "Shift+Delete 应该永久删除"
        );
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn ctrl_c_ctrl_v_copies_file_in_place() {
        let (l, r) = temp_pair("copy");
        std::fs::write(l.join("a.txt"), b"hello").unwrap();
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.click_item("a.txt");
        ui.key(egui::Key::C, egui::Modifiers::COMMAND);
        ui.key(egui::Key::V, egui::Modifiers::COMMAND);
        let copied = ui.pump_until(
            |_| std::fs::read_dir(&l).map(|d| d.count()).unwrap_or(0) >= 2,
            5000,
        );
        assert!(copied, "Ctrl+C / Ctrl+V 应该在同目录粘出一份副本");
        let names: Vec<String> = std::fs::read_dir(&l)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().any(|n| n != "a.txt"), "应该多出一个副本：{names:?}");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn ctrl_a_selects_all() {
        let (l, r) = temp_pair("selall");
        for n in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(l.join(n), b"x").unwrap();
        }
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.key(egui::Key::A, egui::Modifiers::COMMAND);
        assert_eq!(ui.app.panes[0].marks.len(), 3, "Ctrl+A 应该全选");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn f4_address_bar_selects_path_and_navigates() {
        let (l, r) = temp_pair("addr");
        std::fs::create_dir_all(l.join("deep")).unwrap();
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.key(egui::Key::F4, egui::Modifiers::NONE);
        assert!(ui.app.panes[0].addr_focus, "F4 应该聚焦地址栏");
        let target = l.join("deep");
        // F4 进地址栏时整段路径是选中的：直接敲字应该替换掉，不是接在后面。
        ui.type_text(&target.to_string_lossy());
        assert_eq!(
            ui.app.panes[0].input,
            target.to_string_lossy(),
            "F4 之后直接敲路径应该替换原路径"
        );
        ui.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(ui.pump_until(|a| a.panes[0].cwd == target, 3000), "地址栏输入路径回车应该跳过去");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn ctrl_d_drops_down_address_bar() {
        let (l, r) = temp_pair("addr_drop");
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.key(egui::Key::D, egui::Modifiers::COMMAND);
        // Ctrl+D 应该把地址栏下拉（盘符 + 常用文件夹）展开。
        assert!(
            egui::Popup::is_any_open(&ui.ctx),
            "Ctrl+D 应该展开地址栏下拉"
        );
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn tab_switches_active_pane() {
        let (l, r) = temp_pair("tab");
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        assert_eq!(ui.app.active, 0);
        ui.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert_eq!(ui.app.active, 1, "Tab 应该切到另一栏");
        ui.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert_eq!(ui.app.active, 0, "再按一次切回来（egui 的焦点导航不能抢走 Tab）");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn f1_toggles_shortcut_help_and_esc_closes() {
        let (l, r) = temp_pair("f1");
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.key(egui::Key::F1, egui::Modifiers::NONE);
        assert!(ui.app.shortcuts_open, "F1 应该打开快捷键说明");
        ui.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!ui.app.shortcuts_open, "Esc 应该关掉");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn f5_refresh_keeps_the_selection() {
        let (l, r) = temp_pair("f5");
        std::fs::write(l.join("a.txt"), b"a").unwrap();
        std::fs::write(l.join("b.txt"), b"b").unwrap();
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        ui.click_item("b.txt");
        let idx = ui.app.panes[0].entries.iter().position(|e| e.name == "b.txt").unwrap();
        assert_eq!(ui.app.panes[0].cursor, Some(idx));
        std::fs::write(l.join("c.txt"), b"c").unwrap();
        ui.key(egui::Key::F5, egui::Modifiers::NONE);
        assert!(ui.pump_until(|a| a.panes[0].entries.iter().any(|e| e.name == "c.txt"), 3000));
        let idx2 = ui.app.panes[0].entries.iter().position(|e| e.name == "b.txt").unwrap();
        assert_eq!(ui.app.panes[0].cursor, Some(idx2), "刷新之后光标应该还在原来的文件上");
        let _ = std::fs::remove_dir_all(&l);
    }

    #[test]
    fn drag_moves_all_marked_files_to_other_pane() {
        let (l, r) = temp_pair("dragmulti");
        for n in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(l.join(n), b"x").unwrap();
        }
        let mut ui = Ui::new(&l, &r, ViewMode::Grid);
        // 拖拽有 800ms 启动保护，测试里把开始时间拨回 10 秒前
        ui.app.started_at = std::time::Instant::now() - std::time::Duration::from_secs(10);
        ui.key(egui::Key::A, egui::Modifiers::COMMAND);
        assert_eq!(ui.app.panes[0].marks.len(), 3, "Ctrl+A 应该选中 3 个文件");

        let start = ui.rect_of("a.txt").center();
        let right = ui.app.pane_rects[1].center();
        ui.frame(vec![egui::Event::PointerMoved(start)], egui::Modifiers::NONE);
        ui.frame(
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            egui::Modifiers::NONE,
        );
        ui.frame(
            vec![egui::Event::PointerMoved(start + egui::vec2(12.0, 12.0))],
            egui::Modifiers::NONE,
        );
        ui.frame(
            vec![egui::Event::PointerMoved(start + egui::vec2(40.0, 40.0))],
            egui::Modifiers::NONE,
        );
        let drag = ui.app.drag.as_ref().expect("按住移动应该进入拖动状态");
        assert_eq!(drag.paths.len(), 3, "拖动应该带上全部 3 个标记文件");

        ui.frame(vec![egui::Event::PointerMoved(right)], egui::Modifiers::NONE);
        ui.frame(
            vec![egui::Event::PointerButton {
                pos: right,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            egui::Modifiers::NONE,
        );
        let moved = ui.pump_until(
            |_| ["a.txt", "b.txt", "c.txt"].iter().all(|n| r.join(n).exists()),
            6000,
        );
        assert!(
            moved,
            "松手后三个文件都应该被搬过去（L={:?} 项，R={:?} 项）",
            std::fs::read_dir(&l).map(|d| d.count()).unwrap_or(0),
            std::fs::read_dir(&r).map(|d| d.count()).unwrap_or(0)
        );
        let _ = std::fs::remove_dir_all(&l);
        let _ = std::fs::remove_dir_all(&r);
    }
}

#[cfg(all(test, windows))]
mod single_instance_tests {
    #[test]
    fn second_acquire_detects_existing_instance() {
        let m = "Local\\SkynetFiles.Test.SingleInstance";
        let e = "Local\\SkynetFiles.Test.ShowWindow";
        assert!(
            super::single_instance::acquire_named(m, e),
            "第一个实例应该拿到单实例锁"
        );
        assert!(
            !super::single_instance::acquire_named(m, e),
            "第二个实例应该发现已有实例（并通知它显示窗口）"
        );
    }
}