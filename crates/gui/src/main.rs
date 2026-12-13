// Windows 上必须声明 GUI 子系统，否则双击 exe 会先弹一个黑色控制台窗口，
// 关掉它才退出程序。release 才加：debug 时留着控制台方便看 eprintln。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! 天网档案 —— 界面。
//!
//! 风格与天网机库 / 天网哨兵同一套：自绘标题栏 34px（CHROME 底）、工具栏（DOCK 底）、
//! 定宽列、手画图标与窗口按钮、SEP 细描边、字号 10.5 / 12 / 12.5 / 13.5。
//! 这三个工具的并排看着应该像一家人，而不是三个风格。
//!
//! 布局规格（涛哥定的）：
//!
//! ```text
//! ┌ 标题栏 34 ─────────────────────────────────────────────────┐
//! │ [图标] 天网档案 · Skynet.Club               —  □  ×        │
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

mod agents;
mod bg;
mod icons;
mod platform;
mod shell_icons;
mod svg_icons;
mod term;
mod tray;
mod theme;
mod thumbs;
mod transfer;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, RichText, Sense, Stroke, StrokeKind,
    Ui, pos2, vec2,
};
use skyarchive::model::Action;
use skyarchive_ledger::{read_all, verify_full, Body, Record};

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    System,
    Personal,
    Software,
    /// agent 创建的。这一类的判据不是路径，是账本里的创建者——
    /// 同一个目录下，人存的和 agent 存的要能一眼分开。
    Ai,
}

impl Origin {
    fn color(self) -> Color32 {
        match self {
            Origin::System => theme::WARN,
            Origin::Personal => theme::OK,
            Origin::Software => theme::ACCENT,
            Origin::Ai => theme::AI,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Origin::System => "系统",
            Origin::Personal => "个人",
            Origin::Software => "软件包",
            Origin::Ai => "AI",
        }
    }
}

/// 按路径判断来源。
///
/// 启发式，不是真相：/opt 下既可能是包管理器装的，也可能是你手动解压的。
///
/// **主目录一律不猜**。以前这里对 `/home/*` 返回「个人」，界面就把用户名写上——
/// 于是 agent 建的文件也顶着用户的名字。而账本里根本没有这些文件的记录，
/// 我们其实什么都不知道。路径能可靠说明的只有「这是系统/软件包目录」，
/// 一个文件是不是用户亲手建的，路径永远答不出来。
/// 真正可靠要查 dpkg -S / rpm -qf / flatpak 清单，但那要对每个文件起进程，
/// 一个目录几百个文件就会卡住界面。先用路径规则，把局限写在这里而不是藏着。
fn classify(path: &Path) -> Origin {
    // 用 `Path::starts_with` 而不是字符串前缀：后者是字节比较，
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
    // 之前这两件事混在一个位置上：来源显示成用户名，于是 agent 建的文件
    // 也顶着用户的名字——用户看到「skynet」就以为是自己建的了。
    // 现在来源只说「个人」，创建者由账本那一行单独说（有记录才说）。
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

/// 一个路径从账本里能读出来的事实。
///
/// 只留「能证明的」：次数来自事件条数，创建者来自 Create 事件（没有就退到
/// 最早那条 Write）。账本里没有的东西一律 None，不拿猜测填。
#[derive(Default, Clone)]
struct Facts {
    touches: usize,
    /// 已知 agent 的名字（Hermes / OpenCode / …）。认不出是 None——
    /// 这个字段决定它算不算 AI 文件，所以宁缺勿滥。
    agent: Option<&'static str>,
    /// 创建者的显示名：agent 名，或者退而求其次的 exe 文件名（python3 / cp）。
    creator: Option<String>,
}

struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    is_link: bool,
    size: u64,
    modified: Option<std::time::SystemTime>,
    /// 记账里这个路径的事件数。0 = 没被碰到过。
    touches: usize,
    /// 文件类型（按扩展名）。构造目录列表时算一次，不每帧重算。
    kind: icons::FileKind,
    /// 谁创建的（账本里的话）。认不出就是 None。
    creator: Option<String>,
    /// 是被已知 agent 创建的吗——决定它算不算「AI 文件」。
    by_agent: bool,
    /// 没有记录，而且修改时间早于账本的第一条记录。
    /// 这种「不知道」和「记录期间没被碰过」是两件事，界面上要能分开。
    predates_ledger: bool,
    origin: Origin,
    hidden: bool,
}

struct Pane {
    cwd: PathBuf,
    input: String,
    entries: Vec<Entry>,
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
}

impl Pane {
    fn new(cwd: PathBuf, id: &'static str) -> Self {
        let input = cwd.to_string_lossy().into_owned();
        let hist0 = cwd.clone();
        Self {
            cwd,
            input,
            entries: Vec::new(),
            cursor: None,
            marks: std::collections::BTreeSet::new(),
            id,
            addr_focus: false,
            history: vec![hist0],
            hist_pos: 0,
            view: ViewMode::Grid,
            marquee: None,
        }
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
        !self.marks.is_empty() || self.cursor.is_some()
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
struct Filters {
    show_hidden: bool,
    tint_system: bool,
    tint_personal: bool,
    tint_software: bool,
    tint_ai: bool,
    only_recent: bool,
}

/// 四种来源着色**默认全开**。
///
/// 曾经是 `#[derive(Default)]`（全是 false），于是每次启动文件名一律灰白——
/// 用户看着一整屏灰文件问「这些明明都是 agent 写的，为什么不是紫色」。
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
            tint_ai: true,
            only_recent: false,
        }
    }
}

/// 显示几栏。
///
/// 1/2/3/4 = 单栏 / 左右 / 左中右 / 田字（左上左下、右上右下）。
/// 窗格本身固定四个，`Layout` 只决定显示前几个、摆在哪儿——
/// 这样从两栏切到四栏时，已经打开的目录不会丢。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PaneLayout {
    One,
    Two,
    Three,
    Four,
}

impl PaneLayout {
    fn as_str(self) -> &'static str {
        match self {
            PaneLayout::One => "one",
            PaneLayout::Two => "two",
            PaneLayout::Three => "three",
            PaneLayout::Four => "four",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "one" => PaneLayout::One,
            "two" => PaneLayout::Two,
            "three" => PaneLayout::Three,
            "four" => PaneLayout::Four,
            _ => return None,
        })
    }

    fn count(self) -> usize {
        match self {
            PaneLayout::One => 1,
            PaneLayout::Two => 2,
            PaneLayout::Three => 3,
            PaneLayout::Four => 4,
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
}

/// 权限对话框。
struct PermDialog {
    path: PathBuf,
    mode: u32,
    owner: String,
    group: String,
}

/// 右键菜单。
/// 过滤结果的失效判据：搜索词 + 三个筛选开关。
/// 任何一样变了，缓存就作废。
#[derive(Clone, PartialEq)]
struct VisKey {
    query: String,
    hidden: bool,
    recent: bool,
    /// 目录内容版本号。换目录、刷新、搬完文件都会 +1——
    /// 只比条目数不行：从一个目录换到另一个「恰好也是 47 项」的目录，
    /// 搜索词又没变，缓存会给出上一个目录的结果。
    ver: u64,
}

/// 右键点在空白处（而不是某个文件上）。用一个哨兵下标表示，
/// 免得为「文件夹菜单」再造一个几乎一样的结构。
const CTX_BLANK: usize = usize::MAX;

struct CtxMenu {
    side: usize,
    idx: usize,
    pos: Pos2,
}

struct App {
    /// 固定四个窗格，`layout` 决定显示前几个。
    ///
    /// 不做「按需创建」：切栏时目录、历史、视图模式都还在原位，
    /// 从四栏切回两栏再切回来，刚才看的目录不会变成主目录。
    panes: [Pane; 4],
    layout: PaneLayout,
    active: usize,
    filters: Filters,
    /// 模糊搜索词。空 = 不过滤。作用于两个窗格（工具栏是通栏的，语义就该是全局）。
    query: String,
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
    /// 面板照常出现、里面写清楚为什么——否则用户按 F4 什么都看不见，
    /// 只能得出「这个功能没做」。
    term_err: Option<String>,
    /// 2 窗时左栏占的宽度比例（0.15~0.85）。
    term_split: f32,
    /// 终端面板这一帧占的矩形。用来在所有 panel 画完之后补顶边那条线。
    term_rect: Option<egui::Rect>,
    thumbs: Thumbs,
    /// 第一道竖线位置（0.15~0.85）。两栏就是它；三栏是左边那道的右界；田字是左右分界。
    split: f32,
    /// 三栏时第二道竖线的位置。两栏/田字用不到。
    split2: f32,
    /// 田字的横线位置——**左右两列各有一条，互不相干**。
    ///
    /// 做成一条贯穿的线看着像「田字」，但拖左边那一格的上沿会把右上那格
    /// 也一起推下去。左边在整理下载目录、右边在对照两个文件时，
    /// 这两列需要的高度根本不是一回事。
    hsplit_l: f32,
    hsplit_r: f32,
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
    renaming: Option<Renaming>,
    perm: Option<PermDialog>,
    ctx: Option<CtxMenu>,
    records: Vec<Record>,
    /// 每个路径的全部「事实」：被碰过几次、谁创建的。
    facts: HashMap<String, Facts>,
    ledger_dir: PathBuf,
    /// 最新一卷的 mtime。界面靠它判断「采集器现在还在不在记账」——
    /// 比任何自报状态都可靠：进程活着但没写盘，等于没在记。
    ledger_last_write: Option<std::time::SystemTime>,
    /// 账本里最早那条记录的时间。
    ///
    /// 用来回答一个无法回避的问题：一个文件没有记录，是「没人动过」，
    /// 还是「记录开始之前就那样了」？前者是线索，后者只是无知。
    /// 没有这个分界，两者在界面上长得一模一样，用户会以为工具漏了。
    ledger_start: Option<std::time::SystemTime>,
    /// 记账面板开着没有。
    rec_panel: bool,
    /// 「清空账本」按了一次，等第二次确认。3 秒内不点就自动失效——
    /// 一个一直举着的扳机比没有扳机更危险。
    rec_confirm_clear: Option<Instant>,
    /// 面板是不是「这一帧才打开的」。
    ///
    /// 没有这个标记，点开关打开面板的同一帧，「点外面就关」那条逻辑会立刻
    /// 把它关掉——用户看到的是「点了没反应」。同一个点击既是「打开」又是
    /// 「点在面板外面」，这两件事必须分开处理。
    rec_panel_fresh: bool,
    /// 首次启动的引导只出现一次。用户看过、关掉了，就不再自动弹——
    /// 每次启动都弹一个「你还没开启记账」，那不是在提醒，是在骚扰。
    ledger_asked: bool,
    /// 「记录范围」正在编辑时的草稿。None = 没在编辑。
    rec_scope_edit: Option<String>,
    ledger_lines: u64,
    chain: ChainState,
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

enum ChainState {
    Ok,
    Broken(u64, String),
    Missing,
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

/// 界面状态（布局、各栏目录、分割比例、窗口大小）存在账本旁边。
///
/// 和账本分开两个文件：账本是 append-only 的证据链，不许随便改写；
/// 这份是可覆盖的偏好设置。混在一起的话，改个窗口大小就得动账本。
fn state_path() -> PathBuf {
    ledger_dir().join("state.json")
}

/// 读回来的界面状态。读不到 / 坏了就当没有——不能让一个坏配置文件
/// 把程序卡在启动。
fn load_state() -> Option<serde_json::Value> {
    let s = std::fs::read_to_string(state_path()).ok()?;
    serde_json::from_str(&s).ok()
}

/// 账本**目录**。里面是 `ledger-YYYY-MM-DD.ndjson` 一份一天。
///
/// 为什么不是单个文件：一年下来一个文件会到 1 GB，而每次打开它都要先验
/// 完整条链才能追加——启动会越来越慢。按天分卷之后，每个文件自己是一条
/// 独立的链：打开快、删一天不伤别的天、坏一天也只坏一天。
/// 默认记录范围：用户自己的东西。不记系统目录——那些一秒几百条。
fn default_scope() -> Vec<String> {
    let h = home();
    let mut v = Vec::new();
    for name in ["文档", "项目", "下载", "桌面", "Documents", "Downloads", "Desktop"] {
        let p = h.join(name);
        if p.is_dir() {
            v.push(p.to_string_lossy().into_owned());
        }
    }
    // 不再默认包含 ~/.hermes。
    //
    // 实测：9300 条记录里 99.8% 来自这个目录——agent 自己的 .env、state.db-wal、
    // install-stamp.json，同一个进程反复 open 同一个文件上千次。
    // 那是「监控工具在监控自己」：真正的用户文件被淹在噪音里，
    // 而 .hermes/.env 是存密钥的地方，它的路径还反复被写进账本本身。
    v
}

fn ledger_dir() -> PathBuf {
    if let Ok(p) = std::env::var("SKYARC_LEDGER_DIR") {
        return PathBuf::from(p);
    }
    if let Ok(p) = std::env::var("SKYARC_LEDGER") {
        // 兼容旧用法：给了文件路径就当它的目录
        let p = PathBuf::from(p);
        return p.parent().map(Path::to_path_buf).unwrap_or(p);
    }
    #[cfg(windows)]
    {
        if let Ok(d) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(d).join("skynet-archive");
        }
    }
    if let Ok(d) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(d).join("skynet-archive");
    }
    if let Some(h) = std::env::var("HOME").ok().or_else(|| std::env::var("USERPROFILE").ok()) {
        return PathBuf::from(h).join(".local/share/skynet-archive");
    }
    PathBuf::from("skynet-archive")
}

/// 目录里所有分卷，按名字（= 日期）升序。
fn ledger_volumes(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                // 旧卷按天压成 .ndjson.zst，两样都要认——否则压过的历史
                // 在界面上等于不存在（查不到半年前的记录，还不报错）。
                .map(|n| {
                    n.starts_with("ledger") && (n.ends_with(".ndjson") || n.ends_with(".ndjson.zst"))
                })
                .unwrap_or(false)
        })
        .collect();
    v.sort();
    v
}


impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install(&cc.egui_ctx);
        let start_left = std::env::var("SKYARC_START")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home());
        let start_right = std::env::var("SKYARC_START_RIGHT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| start_left.clone());

        let mut app = Self {
            panes: [
                Pane::new(start_left, "pane_0"),
                Pane::new(start_right, "pane_1"),
                Pane::new(home(), "pane_2"),
                Pane::new(home(), "pane_3"),
            ],
            layout: PaneLayout::Two,
            active: 0,
            filters: Filters::default(),
            query: String::new(),
            term: None,
            term2: None,
            confirm_close: false,
            qa_hid: false,
            qa_frames: 0,
            tray_ok: {
                // 把 egui 的 Context 交出去：托盘事件回来时要靠它叫醒主循环
                let ok = tray::init(cc.egui_ctx.clone());
                term::log(&format!("托盘：{}", if ok { "已就绪，点关闭会收进来" } else { "不可用，点关闭按正常退出" }));
                ok
            },
            term_shell: None,
            term_err: None,
            term_split: 0.5,
            term_rect: None,
            thumbs: Thumbs::new(),
            split: 0.5,
            split2: 0.66,
            hsplit_l: 0.5,
            hsplit_r: 0.5,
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
            renaming: None,
            perm: None,
            ctx: None,
            records: Vec::new(),
            facts: HashMap::new(),
            ledger_dir: ledger_dir(),
            ledger_last_write: None,
            ledger_start: None,
            rec_panel: std::env::var("SKYARC_REC_PANEL").is_ok(),
            ledger_asked: false,
            rec_scope_edit: if std::env::var("SKYARC_REC_SCOPE_EDIT").is_ok() {
                Some(default_scope().join("\n"))
            } else {
                None
            },
            rec_confirm_clear: None,
            rec_panel_fresh: false,
            ledger_lines: 0,
            chain: ChainState::Missing,
            notice: None,
            shot_path: std::env::var("SKYARC_SCREENSHOT").ok(),
            shot_state: ShotState::Idle,
            frames: 0,
        };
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
        // 按恢复后的栏数加载：三栏/四栏时只加载前两栏，
        // 第三第四栏会显示成空的（项数 0），看着像目录读失败了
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
                    "ai" => app.filters.tint_ai = true,
                    "recent" => app.filters.only_recent = true,
                    _ => {}
                }
            }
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
        // 右键菜单也是鼠标活儿：SKYARC_CTX="x,y[,blank]"（第三个参数 blank = 空白处右键）
        if let Ok(spec) = std::env::var("SKYARC_CTX") {
            let parts: Vec<&str> = spec.split(',').collect();
            if parts.len() >= 2 {
                let x: f32 = parts[0].trim().parse().unwrap_or(200.0);
                let y: f32 = parts[1].trim().parse().unwrap_or(200.0);
                let blank = parts.get(2).map(|s| s.trim() == "blank").unwrap_or(false);
                app.ctx = Some(CtxMenu {
                    side: 0,
                    idx: if blank { CTX_BLANK } else { 0 },
                    pos: pos2(x, y),
                });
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
                "4" => {
                    app.split = 0.5;
                    app.hsplit_l = 0.5;
                    app.hsplit_r = 0.5;
                    PaneLayout::Four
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

    fn load_ledger(&mut self) {
        self.facts.clear();
        self.records.clear();
        self.ledger_lines = 0;

        // 按天分卷：一卷一天，逐卷验、逐卷读，全部合并成一份视图。
        let vols = ledger_volumes(&self.ledger_dir);
        if vols.is_empty() {
            self.chain = ChainState::Missing;
            self.ledger_last_write = None;
            self.ledger_start = None;
            return;
        }

        let mut broken: Option<(u64, String)> = None;
        let mut lines_total = 0u64;
        let mut newest_mtime: Option<std::time::SystemTime> = None;
        let mut earliest_event: Option<i64> = None;

        for v in &vols {
            // 「最后写入时间」取最新那卷的 mtime——界面靠它判断
            // 「采集器现在还在不在记账」，比任何自报状态都可靠。
            if let Ok(md) = std::fs::metadata(v) {
                if let Ok(t) = md.modified() {
                    if newest_mtime.map(|n| t > n).unwrap_or(true) {
                        newest_mtime = Some(t);
                    }
                }
            }
            // 某一卷坏了不影响别的卷：坏的那卷记下位置，其余照读。
            // 一整批记录全丢，比「知道某一天坏了」糟糕得多。
            match verify_full(v) {
                Ok(rep) => {
                    lines_total += rep.lines;
                    if let Some((at, why)) = rep.broken_at {
                        if broken.is_none() {
                            broken = Some((at, why));
                        }
                    }
                    match read_all(v) {
                        Ok(r) => {
                            // seq 是每卷各自从 1 开始的，合并时要给个全局序号，
                            // 否则 Broken(at) 里的 at 指不明白是哪一卷的第几条
                            for rec in &r {
                                if let Body::Event { event } = &rec.body {
                                    // 账本的起点：最早那条事件的墙钟。
                                    // 「没有记录」和「记录开始前就这样了」靠它分开。
                                    let secs = event.at.wall_ns / 1_000_000_000;
                                    if earliest_event.map(|e| secs < e).unwrap_or(true) {
                                        earliest_event = Some(secs);
                                    }
                                    let Some(path) = &event.path else { continue };
                                    let f = self.facts.entry(path.clone()).or_default();
                                    f.touches += 1;
                                    // 创建者：Create 说了算；没有 Create 就退到最早那条
                                    // Rename 或 Write。
                                    //
                                    // **Rename 必须算进去。** 大量工具保存文件走的是
                                    // 「写临时文件 + rename」——本项目的 write_file、
                                    // vim、sed -i 都是。只认 Create/Write 的话，
                                    // 这类改动在账本里有记录，却永远认不出是谁干的，
                                    // 界面上就一直是灰的（这个坑真踩过：整个
                                    // skynet-archive 仓库都以为是「未记账」）。
                                    //
                                    // 顺序仍是 Create > Rename > Write：Create 可以覆盖
                                    // 后面一堆 Write（agent 建完立刻写），但后两者
                                    // 不能覆盖已有结论——否则最后那个编辑者会冒充创建者。
                                    let is_create = matches!(event.action, Action::Create);
                                    let is_rename = matches!(event.action, Action::Rename);
                                    let is_write = matches!(event.action, Action::Write);
                                    if is_create
                                        || ((is_rename || is_write) && f.creator.is_none())
                                    {
                                        let cg = event.actor.cgroup.as_deref();
                                        let exe = event.actor.exe.as_deref();
                                        f.agent = agents::identify(cg, exe);
                                        f.creator = agents::actor_label(cg, exe);
                                    }
                                }
                            }
                            self.records.extend(r);
                        }
                        Err(e) => {
                            if broken.is_none() {
                                broken = Some((0, format!("读不了 {}：{e}", v.display())));
                            }
                        }
                    }
                }
                Err(e) => {
                    if broken.is_none() {
                        broken = Some((0, format!("验不了 {}：{e}", v.display())));
                    }
                }
            }
        }

        self.ledger_lines = lines_total;
        self.ledger_last_write = newest_mtime;
        self.ledger_start = earliest_event.and_then(|s| {
            std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(s as u64))
        });
        self.chain = match broken {
            None => ChainState::Ok,
            Some((at, why)) => ChainState::Broken(at, why),
        };
    }

    /// 拖拽的每一帧：画跟随鼠标的小牌子；松手时决定落到哪个窗格。
    ///
    /// 落点用「鼠标在哪个窗格的矩形里」判断，不用 egui 的 dnd payload——
    /// payload 需要两边都改成 dnd_drop_zone，会把整块列表包一层，
    /// 反而干扰滚动和行内的拖动手感。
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
            match platform::copy_files_to_clipboard(&alive) {
                // 单个文件就把名字说出来：用户刚点的是那一个，
                // 「已复制 1 项」回答不了「我复制的是不是它」
                Ok(()) => self.note_ok(clipboard_note(&alive)),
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

    fn event_count(&self) -> usize {
        self.records
            .iter()
            .filter(|r| matches!(r.body, Body::Event { .. }))
            .count()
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

    /// 后台扫描回来：在 UI 线程补账本 facts，再换掉窗格内容。
    fn apply_dir_scan(&mut self, d: bg::DirScan) {
        if d.gen != self.scan_gen[d.side] {
            return;
        }
        if self.pane_ref(d.side).cwd != d.cwd {
            return;
        }
        let mut out = Vec::with_capacity(d.entries.len());
        for r in d.entries {
            let key = r.path.to_string_lossy().into_owned();
            let facts = self.facts.get(&key).cloned().unwrap_or_default();
            let by_agent = facts.agent.is_some();
            let predates_ledger = facts.touches == 0
                && match (r.modified, self.ledger_start) {
                    (Some(m), Some(s)) => m < s,
                    _ => false,
                };
            let origin = if by_agent {
                Origin::Ai
            } else if facts.creator.is_some() {
                Origin::Personal
            } else {
                classify(&r.path)
            };
            out.push(Entry {
                hidden: r.hidden,
                kind: icons::kind_of(&r.name, r.is_dir),
                origin,
                is_link: r.is_link,
                name: r.name,
                path: r.path,
                is_dir: r.is_dir,
                size: r.size,
                modified: r.modified,
                touches: facts.touches,
                creator: facts.creator.clone(),
                by_agent,
                predates_ledger,
            });
        }
        if let Some(e) = d.err {
            self.note_err(e);
        }
        out.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.entries_ver = self.entries_ver.wrapping_add(1);
        let pane = self.pane(d.side);
        pane.entries = out;
        pane.cursor = None;
        pane.marks.clear();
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
        self.load_pane(side);
        if let Some(t) = &mut self.term {
            if t.open && t.alive() {
                t.cd(&target);
            }
        }
    }

    fn records_for(&self, path: &Path) -> Vec<&Record> {
        let needle = path.to_string_lossy();
        self.records
            .iter()
            .filter(|r| match &r.body {
                Body::Event { event } => event.path.as_deref() == Some(needle.as_ref()),
                _ => false,
            })
            .collect()
    }

    /// 状态条上那行「记账怎么样」。
    ///
    /// 光说「有 N 条记录」是不够的——采集器挂掉之后账本不会变小，
    /// 界面照样显示 N 条，用户会以为一切正常。真正的判据是**最后一条记录
    /// 是什么时候写的**：90 秒没动就说明没人在记了。
    ///
    /// 这条比颜色重要：不知道自己被记录，和没被记录一样糟。
/// 记账面板。
    ///
    /// 这个面板存在的理由只有一条：用户必须能**随时停、随时清**。
    /// 记录「谁在什么时候碰了哪个文件」是在攒一份行为档案，
    /// 没有这两颗按钮，前面所有「数据只在本机」的承诺都像空话。
    fn draw_rec_panel(&mut self, ctx: &egui::Context) {
        if !self.rec_panel {
            return;
        }
        let paused = self.ledger_dir.join("paused");
        let is_paused = paused.exists();
        let live = self.chain_state_live();
        let mut close = false;

        // 面板锚在右上角，工具栏下方
        egui::Area::new(egui::Id::new("recpanel"))
            // 锚在右上角、工具栏下方。用 anchor 而不是算坐标：
            // 屏幕尺寸、缩放、任务栏有没有占位，都不用自己管。
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-14.0, TITLE_H + TOOLS_H + 6.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let rect = Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(288.0);
                    ui.set_max_width(288.0);

                    // —— 状态 ——
                    let (label, color) = if is_paused {
                        ("记录已暂停".to_string(), theme::WARN)
                    } else {
                        match &self.chain {
                            ChainState::Missing => ("记录未启用".to_string(), theme::FAINT),
                            ChainState::Broken(..) => (self.fmt_chain(), theme::DANGER),
                            ChainState::Ok => (self.fmt_chain(), if live { theme::OK } else { theme::WARN }),
                        }
                    };
                    ui.label(RichText::new("记录").size(11.0).color(theme::FAINT));
                    ui.add_space(2.0);
                    ui.label(RichText::new(label).size(12.5).color(color));
                    ui.add_space(8.0);

                    // —— 未启用：给一条能走通的路 ——
                    if matches!(self.chain, ChainState::Missing) {
                        // Windows 上没有采集后端（见 crates/probe/src/etw.rs，
                        // 现在只有探测模式），也就没有 skyarc-setup。
                        // 照 Linux 那样让用户去跑一条不存在的命令，
                        // 他会以为装漏了，然后反复试——比不说更糟。
                        #[cfg(unix)]
                        {
                            ui.label(
                                RichText::new(
                                    "要记录「谁在什么时候碰了哪个文件」，需要装一次后台采集器。\n\
                                     装的时候会问一次系统密码，之后不再问。",
                                )
                                .size(11.0)
                                .color(theme::DIM),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("在终端执行一次（会问一次密码）：")
                                    .size(11.0)
                                    .color(theme::FAINT),
                            );
                            // 一条短命令，不是一长串路径：面板只有 288 宽，
                            // 路径会在中间断成两行，看着像命令有错。
                            let cmd = "skyarc-setup";
                            ui.label(
                                RichText::new(cmd)
                                    .size(12.0)
                                    .color(theme::TEXT)
                                    .monospace(),
                            );
                            ui.add_space(6.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("复制这条命令").size(11.5),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                ctx.copy_text(cmd.to_string());
                                self.note_ok("命令已复制，粘到终端里执行");
                                close = true;
                            }
                        }
                        #[cfg(not(unix))]
                        {
                            ui.label(
                                RichText::new(
                                    "这个版本的记录功能还没做。\n\
                                     浏览、移动、复制、撤销、校验都正常，\
                                     但「谁碰过这个文件」暂时查不到——\
                                     不假装有，也不给你一条跑不通的命令。",
                                )
                                .size(11.0)
                                .color(theme::DIM),
                            );
                        }
                        ui.add_space(4.0);
                    } else {
                        // —— 暂停 / 恢复 ——
                        ui.horizontal(|ui| {
                            let label = if is_paused { "恢复记录" } else { "暂停记录" };
                            if ui
                                .add(egui::Button::new(RichText::new(label).size(11.5)).frame(false))
                                .clicked()
                            {
                                if is_paused {
                                    let _ = std::fs::remove_file(&paused);
                                    self.note_ok("已恢复记录");
                                } else {
                                    match std::fs::write(&paused, b"") {
                                        Ok(_) => self.note_ok("已暂停；恢复后这段时间会记作「暂停过」"),
                                        Err(e) => self.note_err(format!("暂停失败：{e}")),
                                    }
                                }
                            }
                            ui.add_space(12.0);

                            // —— 清空：两步。第一步之后 3 秒内不点就失效 ——
                            let armed = self
                                .rec_confirm_clear
                                .map(|t| t.elapsed() < std::time::Duration::from_secs(3))
                                .unwrap_or(false);
                            let label = if armed { "确认清空？" } else { "清空账本" };
                            let color = if armed { theme::DANGER } else { theme::DIM };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(label).size(11.5).color(color))
                                        .frame(false),
                                )
                                .clicked()
                            {
                                if armed {
                                    self.wipe_ledger();
                                    self.rec_confirm_clear = None;
                                    close = true;
                                } else {
                                    self.rec_confirm_clear = Some(Instant::now());
                                }
                            }
                        });
                        if self.rec_confirm_clear.is_some() {
                            ctx.request_repaint_after(std::time::Duration::from_millis(500));
                        }
                        ui.add_space(8.0);
                    }

                    // 这里要横线。sep() 是工具栏用的竖线，放进垂直布局里
                    // 会缩成一个小点，看着像渲染坏了。
                    let w = ui.available_width();
                    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 0.0, theme::SEPARATOR);
                    ui.add_space(6.0);

                    // —— 记录范围 ——
                    if !matches!(self.chain, ChainState::Missing) {
                        ui.label(RichText::new("记录范围").size(11.0).color(theme::FAINT));
                        if let Some(draft) = &self.rec_scope_edit {
                            let mut d = draft.clone();
                            let r = ui.add(
                                egui::TextEdit::multiline(&mut d)
                                    .desired_rows(4)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY),
                            );
                            if r.changed() {
                                self.rec_scope_edit = Some(d);
                            }
                            ui.horizontal(|ui| {
                                if ui
                                    .add(egui::Button::new(RichText::new("保存").size(11.5)).frame(false))
                                    .clicked()
                                {
                                    if let Some(txt) = self.rec_scope_edit.clone() {
                                        self.save_scope(&txt);
                                    }
                                    self.rec_scope_edit = None;
                                }
                                ui.add_space(10.0);
                                if ui
                                    .add(egui::Button::new(RichText::new("取消").size(11.5)).frame(false))
                                    .clicked()
                                {
                                    self.rec_scope_edit = None;
                                }
                            });
                        } else {
                            let sc = self.scope_now();
                            if sc.is_empty() {
                                ui.label(
                                    RichText::new("未设置（默认整个主目录）")
                                        .size(10.5)
                                        .color(theme::FAINT),
                                );
                            } else {
                                ui.label(
                                    RichText::new(sc.join("\n"))
                                        .size(10.5)
                                        .color(theme::DIM)
                                        .monospace(),
                                );
                            }
                            if ui
                                .add(egui::Button::new(RichText::new("编辑范围").size(11.5)).frame(false))
                                .clicked()
                            {
                                self.rec_scope_edit = Some(self.scope_now().join("\n"));
                            }
                        }
                        ui.add_space(6.0);
                        let w2 = ui.available_width();
                        let (r2, _) = ui.allocate_exact_size(egui::vec2(w2, 1.0), egui::Sense::hover());
                        ui.painter().rect_filled(r2, 0.0, theme::SEPARATOR);
                        ui.add_space(6.0);
                    }

                    // —— 现状：记了什么、记在哪、多大 ——
                    ui.label(
                        RichText::new(format!(
                            "{} 条 · {}",
                            self.ledger_lines,
                            human_size(self.ledger_bytes())
                        ))
                        .size(11.0)
                        .color(theme::DIM),
                    );
                    // 只在「真的在记」的时候留一句边界说明。
                    //
                    // 未启用时那三句全删：用户正看着一条命令准备去跑，
                    // 这时候讲「只存路径不存内容」既不解决问题也不是决策依据，
                    // 只是挡在命令后面的一堆字。面板是操作面板，不是说明书；
                    // 完整边界在 README 和 docs/collector.md 里。
                    //
                    // 已启用时留最要紧的那一句——用户此刻确实在被记录，
                    // 他有权知道记录里到底有什么。
                    if !matches!(self.chain, ChainState::Missing) {
                        ui.label(
                            RichText::new("只存路径与内容指纹前几位，不存文件内容，不联网")
                                .size(10.5)
                                .color(theme::FAINT),
                        );
                    }
                });
                let _ = rect;

                // 点面板外面就关掉。
                // 刚打开的那一帧跳过：那一下点击既是「打开开关」又落在
                // 面板外，不跳过就会开了立刻关，表现为「点了没反应」。
                if self.rec_panel_fresh {
                    self.rec_panel_fresh = false;
                } else if ctx.input(|i| i.pointer.primary_clicked()) {
                    if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                        if !rect.response.rect.contains(pos) {
                            close = true;
                        }
                    }
                }
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });

        if close {
            self.rec_panel = false;
            self.rec_confirm_clear = None;
        }
    }


    /// 当前的记录范围：优先读 scope 文件，没有就给默认的那几个目录。
    fn scope_now(&self) -> Vec<String> {
        let f = self.ledger_dir.join("scope");
        if let Ok(t) = std::fs::read_to_string(&f) {
            let v: Vec<String> = t
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(str::to_string)
                .collect();
            if !v.is_empty() {
                return v;
            }
        }
        default_scope()
    }

    /// 存范围。**不碰 systemd**，只写一个文件，然后请服务重起一遍。
    ///
    /// 采集器启动时读这个文件。改单元文件要 daemon-reload，
    /// 而「记哪些目录」是日常会改的偏好，不是部署配置。
    fn save_scope(&mut self, text: &str) {
        let clean: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect();
        if clean.is_empty() {
            self.note_err("至少要留一个目录，否则什么都没记");
            return;
        }
        // 不存在的目录直接拒：写进去只会让采集器静默少记一块
        let missing: Vec<&str> = clean
            .iter()
            .map(|s| s.as_str())
            .filter(|s| !std::path::Path::new(s).is_dir())
            .collect();
        if !missing.is_empty() {
            self.note_err(format!("这些不是目录：{}", missing.join("、")));
            return;
        }
        let _ = std::fs::create_dir_all(&self.ledger_dir);
        match std::fs::write(self.ledger_dir.join("scope"), clean.join("\n") + "\n") {
            Ok(_) => {
                // 让服务重起一遍读新范围。
                //
                // 两处以前是错的：
                //   一、用的是 `--user`，可服务装在 /etc/systemd/system（system 级），
                //       用户级那套根本没有这个单元，重起永远失败——而失败被吞成
                //       「采集器没在跑」，看着像正常降级。实际上范围一直没生效。
                //   二、没有 cfg 保护，Windows 上没有 systemctl，这段要么报错
                //       要么静默什么都不做。
                //
                // system 级重起要 root，走 pkexec 弹一次授权。
                // 用户不授权也没关系：范围文件已经写下去了，下次服务重启会读到。
                #[cfg(unix)]
                {
                    let ok = std::process::Command::new("pkexec")
                        .args(["systemctl", "restart", "skyarc-collect"])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if ok {
                        self.note_ok("范围已保存，采集器已重起");
                    } else {
                        self.note_ok("范围已保存；采集器下次启动时生效");
                    }
                }
                #[cfg(not(unix))]
                {
                    // Windows 上的采集后端还没接（见 crates/probe/src/etw.rs，
                    // 现在只有探测模式），所以这里没有「重起采集器」这回事。
                    // 说清楚，不要假装保存完就生效了。
                    self.note_ok("范围已保存（本平台暂未实现采集）");
                }
            }
            Err(e) => self.note_err(format!("写不进去：{e}")),
        }
    }

    /// 最新那条记录距今多久，用来判断采集器还在不在。
    fn chain_state_live(&self) -> bool {
        self.ledger_last_write
            .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
            .map(|d| d.as_secs() < 90)
            .unwrap_or(false)
    }

    fn ledger_bytes(&self) -> u64 {
        ledger_volumes(&self.ledger_dir)
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .sum()
    }

    /// 清空账本。**这不是「覆盖成空」，是删文件。**
    ///
    /// 想清楚这件事：账本是证据，删了就没了。所以它必须是一个
    /// 明确、显眼、要两次点击的动作，而不是藏在某个「重置」里。
    /// 反过来，不给这个按钮更糟——用户会自己去 rm，还以为是 bug。
    fn wipe_ledger(&mut self) {
        let vols = ledger_volumes(&self.ledger_dir);
        let mut n = 0;
        for v in &vols {
            if std::fs::remove_file(v).is_ok() {
                n += 1;
            }
        }
        self.chain = ChainState::Missing;
        self.ledger_lines = 0;
        self.ledger_last_write = None;
        self.facts.clear();
        self.records.clear();
        self.note_ok(format!("已清空 {n} 份账本"));
        self.load_all();
    }

    fn fmt_chain(&self) -> String {
        // 用户按了暂停：账本还在、mtime 还新，但那之后不会再有记录。
        // 不说这一句，界面会一直显示「记账中」，而实际上没在记。
        if self.ledger_dir.join("paused").exists() {
            return "记录已暂停".to_string();
        }
        match &self.chain {
            ChainState::Ok => {
                let idle = self
                    .ledger_last_write
                    .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
                    .map(|d| d.as_secs());
                match idle {
                    Some(s) if s < 90 => {
                        if s < 10 {
                            "记录中".to_string()
                        } else {
                            format!("记录中 · {}前有记录", human_time(self.ledger_last_write))
                        }
                    }
                    Some(_) => format!(
                        "记录已停 · {}没记录",
                        human_time(self.ledger_last_write)
                    ),
                    None => format!("记录 {} 条", self.event_count()),
                }
            }
            ChainState::Broken(at, why) => format!("记录第 {at} 处断链（{why}）"),
            ChainState::Missing => "记录未启用".to_string(),
        }
    }

    // ———————————————————————— 提示 ————————————————————————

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
        self.clip = Clip { paths: p, cut: false };
        self.note_ok(format!("已复制 {n} 项"));
    }

    fn do_cut(&mut self) {
        let p = self.sel_paths();
        if p.is_empty() {
            self.note_err("先选一个文件");
            return;
        }
        let n = p.len();
        self.clip = Clip { paths: p, cut: true };
        self.note_ok(format!("已剪切 {n} 项"));
    }

    fn do_paste(&mut self) {
        if self.clip.paths.is_empty() {
            self.note_err("剪贴板是空的");
            return;
        }
        let dest = self.pane_ref(self.active).cwd.clone();
        let cut = self.clip.cut;
        let paths = self.clip.paths.clone();
        let pane = self.active;
        // 剪切成功后才清剪贴板——现在就清的话，搬运失败用户的「剪切」就白丢了。
        // 所以清空放到 drain_transfer 里按结果做。
        self.pending_cut_clear = cut;
        self.transfer(paths, &dest, cut, pane, transfer::Via::Paste);
    }

    /// 粘贴和拖拽都走 [`transfer_paths`]，这里只是调用方的语法糖。
    /// F5 / F6：把当前栏选中的东西送到**下一个**窗格。
    ///
    /// 两栏时「下一个」就是对面，跟 Total Commander 一致。
    /// 三栏四栏时按顺序轮，比固定「右边」更符合「这两栏是一对」的直觉——
    /// 在第三栏按 F5，东西应该去第四栏，而不是绕回第一栏。
    fn do_transfer_to_next(&mut self, kind: transfer::Kind) {
        let from = self.active;
        let n = self.layout.count();
        if n < 2 {
            self.note_err("单栏没有「对面」——切到两栏以上再用 F5/F6");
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
            self.note_err(format!("{verb}失败：{first}"));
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
                    kind: icons::kind_of(&name, true),
                    origin: classify(&target),
                    name,
                    is_dir: true,
                    is_link: false,
                    size: 0,
                    modified: Some(std::time::SystemTime::now()),
                    touches: 0,
                    creator: None,
                    by_agent: false,
                    predates_ledger: false,
                    hidden: false,
                };
                self.entries_ver = self.entries_ver.wrapping_add(1);
                let pane = self.pane(side);
                pane.entries.push(entry);
                pane.entries.sort_by(|a, b| {
                    b.is_dir
                        .cmp(&a.is_dir)
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                if let Some(idx) = pane.entries.iter().position(|e| e.path == target) {
                    pane.cursor = Some(idx);
                    let text = pane.entries[idx].name.clone();
                    self.renaming = Some(Renaming {
                        side,
                        idx,
                        text,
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
                // 于是 term_panel 直接 return——用户按 F4 什么也没发生，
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

    fn do_open(&mut self) {
        let p = self.sel_paths();
        if let Some(path) = p.first() {
            if path.is_dir() {
                let side = self.active;
                self.nav(side, path.clone());
            } else {
                // 用系统默认程序打开
                platform::open_path(&path);
                self.note_ok("已打开");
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

struct Behavior {
    /// 真正的读：Read / Mmap / Sendfile。不含 open——
    /// 「打开」只是碰过，「读」才是数据流出去。
    reads: u64,
    readers: Vec<String>,
    opens: u64,
    writes: u64,
    writers: Vec<String>,
    removes: u64,
}

fn behavior_of(recs: &[&Record]) -> Behavior {
    let mut b = Behavior {
        reads: 0,
        readers: Vec::new(),
        opens: 0,
        writes: 0,
        writers: Vec::new(),
        removes: 0,
    };
    for r in recs {
        let Body::Event { event } = &r.body else {
            continue;
        };
        // 认得出 agent 就用 agent 名，否则退回 exe 文件名。
        // 不这么做的话，foot 会写成「Claude Code 创建 · 读过 1 次 (claude)」——
        // 同一件事说两遍，而且一遍是人话一遍是二进制名。
        let exe = agents::actor_label(
            event.actor.cgroup.as_deref(),
            event.actor.exe.as_deref(),
        )
        .unwrap_or_else(|| "?".into());
        match event.action {
            skyarchive::Action::Open => b.opens += 1,
            skyarchive::Action::Unlink => b.removes += 1,
            a if !a.is_mutation() => {
                b.reads += 1;
                if !b.readers.iter().any(|x| x == &exe) {
                    b.readers.push(exe);
                }
            }
            _ => {
                b.writes += 1;
                if !b.writers.iter().any(|x| x == &exe) {
                    b.writers.push(exe);
                }
            }
        }
    }
    b
}

/// 模糊匹配：needle 的字符按顺序出现在 hay 里就算命中（忽略大小写、跳过空格）。
///
/// 为什么不要求连续子串：`skyarc` 要能命中 `skynet-archive`，`arc` 也要。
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
    let base = match e.origin {
        Origin::System if f.tint_system => Origin::System.color(),
        Origin::Personal if f.tint_personal => Origin::Personal.color(),
        Origin::Software if f.tint_software => Origin::Software.color(),
        Origin::Ai if f.tint_ai => Origin::Ai.color(),
        _ => theme::TEXT,
    };
    // 「早于账本、又没有记录」压暗一档——**只对路径也答不出分类的文件**。
    //
    // 关键是这个顺序。第一版把它放在 match 前面直接 return，结果 `/bin`、`/boot`
    // 这些路径明明能确定是系统目录，却因为「早于账本」被压成灰的，
    // 涛哥看到的「/ 下基本都是系统文件夹，可黄色没出来」就是它。
    //
    // 路径能确定的事不受账本影响：`/etc` 是不是系统目录，跟有没有记录无关。
    // 只有在 Personal（主目录里的东西）这种「路径只能说是谁的，说不出谁建的」
    // 的情况下，「账本还没开始」才是一条真实的无知。
    if e.predates_ledger && e.touches == 0 && matches!(e.origin, Origin::Personal) {
        return base.gamma_multiply(0.55);
    }
    base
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
        let j = self.state_json();
        self.write_state(&j);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // 首帧耗时：图标光栅化、字体、第一张缩略图都在这一帧里。
        // 它决定窗口「出来」的那一下顺不顺。
        let t_frame = std::time::Instant::now();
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
            self.load_ledger();
            // 账本读完之后**必须重扫一遍目录**。
            //
            // 目录条目里的 by_agent / origin 是 load_pane 时算的，那一刻
            // facts 还是空的（账本延到首帧之后才读），于是所有文件都是
            // 「不是 agent 建的」。facts 到手了却不重算，界面就永远不变紫——
            // 这一条是「启动瘦身」那次改动带进来的回归，靠演示账本才照出来。
            self.reload();

            // QA 选中的旋钮要在这里再设一次。
            //
            // 初始化时设过一次，但首帧这里又 load_all() 了一遍（要带上账本的
            // by_agent 重算来源），而 load_pane 会清 cursor——「换了目录就清选择」
            // 本身是对的，代价是截图旋钮白设。实测症状是「设了 SKYARC_SELECT，
            // 状态条还是只显示 N 项」，查了一圈时序才发现。
            if let Ok(n) = std::env::var("SKYARC_SELECT") {
                if let Ok(i) = n.parse::<usize>() {
                    if i < self.panes[0].entries.len() {
                        self.panes[0].cursor = Some(i);
                    }
                }
            }

            // 第一次跑这个程序、而且还没有账本：把记账面板打开一次。
            //
            // 记账是这个产品的本体。把它藏在一颗图标后面等人自己发现，
            // 等于默认它不会被发现——用户会看到一堆「未记账」的颜色，
            // 却不知道那本来可以是什么。
            //
            // 只弹一次：看过、关掉了就写进 state.json，以后不再自动出现。
            // 每次启动都提醒「你还没开启记账」，那不是提醒，是骚扰。
            if !self.ledger_asked && matches!(self.chain, ChainState::Missing) {
                self.rec_panel = true;
                self.ledger_asked = true;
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
        // 记账状态要随时间变化：「记账中 · 12 秒前」→「3 分钟前」→「记账已停」。
        // 界面完全静止时也该走这三次转换，所以每 30 秒醒一次。
        // 代价可以忽略：一次重绘是几毫秒的 CPU。
        if self.booted {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(30));
        }
        self.handle_keys(ui);

        self.title_bar(ui);
        self.toolbar(ui);
        let ctx_rec = ui.ctx().clone();
        self.draw_rec_panel(&ctx_rec);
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
            let title_h = ((TITLE_H * ppp).round() / ppp).max(TITLE_H);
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

            // 标题栏和工具栏之间、工具栏和文件区之间，各有一道
            // egui 在相邻 Panel 之间留的 1px 缝，露出的都是 DOCK(#1e)，
            // 和别处 SEAM(#4a) 的线差一个灰阶——摆在一起看就是两种颜色的线。
            // 两条都盖成 SEAM。
            bar(x0, snap(scr.min.y + title_h), w, seam, theme::SEAM);
            let chrome_bottom =
                snap(scr.min.y + ((TITLE_H + TOOLS_H) * ppp).round() / ppp);
            bar(x0, chrome_bottom, w, seam, theme::SEAM);
        }

        self.draw_close_confirm(ui.ctx());

        // 栏数不再固定，出口按 (栏号, 值) 收集，闭包外统一执行
        let mut navs: Vec<(usize, PathBuf)> = Vec::new();
        let mut hists: Vec<(usize, isize)> = Vec::new();
        let mut rename_req: Option<(usize, usize)> = None;
        let mut ctx_req: Option<(usize, usize, Pos2)> = None;

        // 中间区 = dock（停靠区），两张卡片浮在上面。
        // 卡片之间的 6px 缝就是分割线——PhotoCraft 的 card_border 就等于 dock 色，
        // 边框本身是缝不是描边，所以不用再往中间画一条线。
        egui::CentralPanel::no_frame()
            .frame(Frame::NONE.fill(theme::DOCK))
            .show(ui, |ui| {
            let f = self.filters;
            let active = self.active;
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
            let mut new_hsplit_l = self.hsplit_l;
            let mut new_hsplit_r = self.hsplit_r;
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
                self.hsplit_l,
                self.hsplit_r,
                splitter,
                &snap,
            );

            // 逐栏画。位置用 scope_builder 钉死：allocate_ui_with_layout 是
            // 顺序流式分配的，只能摆「一排」，摆不出田字。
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
                                    &mut panes[i],
                                    &vis_all[i],
                                    f,
                                    active == i,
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
                                if draw_foot(ui, &foots[i], ppp) {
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
            let (x0, y0) = (area.min.x, area.min.y);
            let (x1, y1) = (area.max.x, area.max.y);

            // 这里**不画**那四条外框。
            //
            // 以前每一栏都画自己的左右边框，加上窗口外圈，同一处叠了两条线：
            // 外圈是贯穿 topbar→工具栏→文件区→终端的一整条，
            // 栏的左右边框只覆盖文件区那一段，两条相邻的线各自抗锯齿，
            // 看起来就是「窗格两边比别处粗一点」。
            // 外圈交给 update 末尾统一画（draw frame），这里只管栏与栏之间。

            // 内部缝 + 可拖动的分割线（常态就画，不然紧贴深色输入框时看不见）
            //   两栏：1 条竖线   三栏：2 条竖线
            //   田字：1 条竖线 + **两条横线**（左右两列各一条，各拖各的）
            #[derive(Clone, Copy, PartialEq)]
            enum SeamKind {
                Split,
                Split2,
                /// 左列那条横线
                HLeft,
                /// 右列那条横线
                HRight,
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
                PaneLayout::Four => {
                    let cx = snapf(rects[0].max.x + half);
                    seams.push((
                        egui::Rect::from_min_size(pos2(cx, y0), egui::vec2(splitter, y1 - y0)),
                        SeamKind::Split,
                    ));
                    // 左列的横线只横跨左列，右列的同理——两条能停在不同高度，
                    // 这正是「各拖各的」看得见的地方
                    let cyl = snapf(rects[0].max.y + half);
                    seams.push((
                        egui::Rect::from_min_size(
                            pos2(x0, cyl),
                            egui::vec2(rects[0].max.x - x0, splitter),
                        ),
                        SeamKind::HLeft,
                    ));
                    let cyr = snapf(rects[2].max.y + half);
                    seams.push((
                        egui::Rect::from_min_size(
                            pos2(rects[2].min.x, cyr),
                            egui::vec2(x1 - rects[2].min.x, splitter),
                        ),
                        SeamKind::HRight,
                    ));
                }
            }

            for (k, (s, kind)) in seams.iter().enumerate() {
                let vertical = matches!(kind, SeamKind::Split | SeamKind::Split2);
                let hot = if vertical {
                    s.expand2(egui::vec2(4.0, 0.0))
                } else {
                    s.expand2(egui::vec2(0.0, 4.0))
                };
                let resp = ui.interact(hot, ui.id().with(("seam", k)), Sense::drag());
                if resp.hovered() || resp.dragged() {
                    ui.ctx().set_cursor_icon(if vertical {
                        egui::CursorIcon::ResizeHorizontal
                    } else {
                        egui::CursorIcon::ResizeVertical
                    });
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
                        SeamKind::HLeft => {
                            let ch = (area.height() - splitter).max(1.0);
                            new_hsplit_l = (new_hsplit_l + d.y / ch).clamp(0.15, 0.85);
                        }
                        SeamKind::HRight => {
                            let ch = (area.height() - splitter).max(1.0);
                            new_hsplit_r = (new_hsplit_r + d.y / ch).clamp(0.15, 0.85);
                        }
                    }
                }
                // 常态就画一条：缝的两侧常常紧贴着深色输入框（地址栏 #24），
                // 「靠留白露底色」在这里等于没画。悬停再亮一档、拖动时用强调色。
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
            self.hsplit_l = new_hsplit_l;
            self.hsplit_r = new_hsplit_r;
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
                if let Some((idx, p)) = o.ctx {
                    ctx_req = Some((i, idx, p));
                }
                if let Some(p) = o.ctx_blank {
                    ctx_req = Some((i, CTX_BLANK, p));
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
                let path = self.pane_ref(side).entries.get(idx).map(|e| e.path.clone());
                if let Some(path) = path {
                    if std::env::var("SKYARC_DEBUG_DRAG").is_ok() {
                        eprintln!("[drag] start {:?} {}", side, path.display());
                    }
                    self.drag = Some(Drag { paths: vec![path], from: side });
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
                });
            }
        }
        if let Some((side, idx, pos)) = ctx_req {
            self.set_active(side);
            // 点空白不清当前选择：用户可能是想「在这个文件夹里做点什么」，
            // 而不是「取消我刚才选的」。系统的文件夹菜单也是这个行为。
            if idx != CTX_BLANK {
                self.pane(side).cursor = Some(idx);
            }
            self.ctx = Some(CtxMenu { side, idx, pos });
        }

        if self.frames < 4 && std::env::var("SKYARC_DEBUG_BOOT").is_ok() {
            eprintln!("[boot] 第 {} 帧 {:?}", self.frames, t_frame.elapsed());
        }

        // 窗口大小 + 界面状态：有变化就存（一秒最多一次）
        if let Some(r) = ui.ctx().input(|i| i.viewport().inner_rect) {
            self.win_size = r.size();
        }
        self.persist_maybe();

        self.ctx_menu(ui.ctx());
        self.perm_dialog(ui.ctx());
        self.rename_dialog(ui.ctx());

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
    chain: String,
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
    creator: Option<String>,
    by_agent: bool,
    beh: Behavior,
}

/// 一条状态条。高度由调用方给（FOOT_H），这里只负责内容。
///
/// 每条状态条只说自己那一栏的事：切到哪个窗格、哪一栏有框，都不影响另一条。
fn draw_foot(ui: &mut Ui, f: &FootInfo, ppp: f32) -> bool {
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
                "校验中"
            } else {
                match t.via {
                    Some(transfer::Via::Drag) => "文件迁移中",
                    Some(transfer::Via::Paste) => "文件写入中",
                    None => "文件搬运中",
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
                ui.label(
                    RichText::new(format!("{}/s", human_size(t.speed as u64)))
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
                let (bar, _) = ui.allocate_exact_size(egui::vec2(96.0, 3.0), Sense::hover());
                let pn = ui.painter();
                pn.rect_filled(bar, 0.0, theme::FIELD_BORDER);
                if pct > 0.0 {
                    pn.rect_filled(
                        egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * pct, bar.height())),
                        0.0,
                        theme::ACCENT,
                    );
                }
            });
        } else if f.n_marks > 1 {
            ui.label(
                RichText::new(format!("已选 {} 项", f.n_marks))
                    .small()
                    .color(theme::TEXT),
            );
            if f.marks_files > 0 {
                sep(ui);
                ui.label(
                    RichText::new(format!("{} 个文件", f.marks_files))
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
            const C_BEH: f32 = 132.0;
            const GAP: f32 = 8.0;
            ui.spacing_mut().item_spacing.x = GAP;
            let name_w =
                (full - C_TYPE - C_SIZE - C_TIME - C_SRC - C_BEH - GAP * 5.0).max(80.0);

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
                "链接"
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

            // 来源和创建者合成一段。
            //
            // 以前是两段：「AI」+「Hermes 创建」。同一件事说两遍，而且合起来
            // 占的宽度随名字变——现在写成 `分类：具体是谁`，一段说完：
            //   Agent：Hermes     账本里有 agent 记录
            //   个人：skynet      在个人目录下（skynet 是用户名，不是猜的创建者）
            //   系统 / 软件包      路径能确定的那两类
            let (src_txt, src_col) = match (s.by_agent, s.creator.as_deref()) {
                (true, Some(c)) => (format!("Agent：{c}"), theme::AI),
                (false, Some(c)) => {
                    (format!("{}：{c}", s.origin.label()), s.origin.color())
                }
                _ => match s.origin {
                    Origin::Personal => (format!("个人：{}", user_name()), theme::OK),
                    _ => (s.origin.label().to_string(), s.origin.color()),
                },
            };
            cell(ui, C_SRC, &src_txt, src_col, false);

            // 行为也压成一段定宽。三段各自出现/消失的话，
            // 「有没有读过」会让「改过几次」左右跳。
            // 这一列只放次数，不放「谁读的 / 谁改的」。
            //
            // 带名字会撑到 200+，定宽 132 里必然截成「改过 2 次（H…」——
            // 截一半的括号比不写更难看，而且读者会以为内容坏了。
            // 谁碰过这件事，鼠标点开那一项时在同一个状态条上按需要展开更好；
            // 这里只要回答「这个文件被碰过几次」。
            let b = &s.beh;
            let mut parts: Vec<String> = Vec::new();
            if b.reads > 0 {
                parts.push(format!("读过 {} 次", b.reads));
            } else if b.opens > 0 {
                // 打开不等于读：没订阅 FAN_ACCESS，不知道读没读。
                // 把不知道说成「没」，是这个产品最不该犯的错。
                parts.push(format!("打开过 {} 次", b.opens));
            }
            if b.writes > 0 {
                parts.push(format!("改过 {} 次", b.writes));
            }
            if b.removes > 0 {
                parts.push(format!("删过 {} 次", b.removes));
            }
            let beh_resp = cell(ui, C_BEH, &parts.join("  "), theme::DIM, false);
            // 谁碰过的明细走 tooltip：需要的人悬停就能看全，不需要的人不受干扰。
            // 名字放在这一列里必然被截成「（H…」，那比不写更糟。
            let mut tip = String::new();
            if !b.readers.is_empty() {
                tip.push_str(&format!("读过：{}\n", b.readers.join("、")));
            }
            if !b.writers.is_empty() {
                tip.push_str(&format!("改过：{}", b.writers.join("、")));
            }
            if !tip.is_empty() {
                beh_resp.on_hover_text(tip.trim_end().to_string());
            }
        } else {
            ui.label(
                RichText::new(format!("{} 项 · {}", f.n_entries, f.chain))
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
///   田字 → [左上, 左下, 右上, 右下]（按涛哥说的顺序）
///
/// 缝从总量里先扣掉再分。不扣的话最后一栏会被缝挤出内容区，
/// 「右侧窗体超出软件界面」就是这么来的。
fn layout_rects(
    layout: PaneLayout,
    area: egui::Rect,
    split: f32,
    split2: f32,
    hsplit_l: f32,
    hsplit_r: f32,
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
            // 第二道线永远在第一道右边：拖第一道越过第二道时把第二道推着走，
            // 不允许出现宽度为负的栏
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
        PaneLayout::Four => {
            let cw = area.width() - gap;
            let ch = area.height() - gap;
            let lw = snap(cw * split);
            // 两列各有自己的横线：左边拉多高不影响右边
            let thl = snap(ch * hsplit_l).clamp(60.0, ch - 60.0);
            let thr = snap(ch * hsplit_r).clamp(60.0, ch - 60.0);
            vec![
                mk(0.0, 0.0, lw, thl),
                mk(0.0, thl + gap, lw, ch - thl),
                mk(lw + gap, 0.0, cw - lw, thr),
                mk(lw + gap, thr + gap, cw - lw, ch - thr),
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
                    ui.label(RichText::new("天网档案").size(12.5).color(theme::TEXT));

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
                let has_clip = !self.clip.paths.is_empty();

                // 撤销放最左：它是「对刚才那一步」的动作，不属于选中项
                let undo_hint = match self.undo.back() {
                    Some(op) => format!("撤销：{}  Ctrl+Z", op.label),
                    None => "没有可撤销的操作".to_string(),
                };
                if svg_icons::button(ui, &mut self.icons, "undo-2", !self.undo.is_empty(), &undo_hint) {
                    self.do_undo();
                }
                vsep(ui);

                if svg_icons::button(ui, &mut self.icons, "copy", has_sel, "复制  Ctrl+C") {
                    self.do_copy();
                }
                if svg_icons::button(ui, &mut self.icons, "scissors", has_sel, "剪切  Ctrl+X") {
                    self.do_cut();
                }
                if svg_icons::button(ui, &mut self.icons, "clipboard-paste", has_clip, "粘贴  Ctrl+V") {
                    self.do_paste();
                }
                vsep(ui);
                if svg_icons::button(
                    ui,
                    &mut self.icons,
                    "trash-2",
                    has_sel,
                    "删除  Delete 移入回收站 / Shift+Delete 永久删除",
                ) {
                    self.do_delete(false);
                }
                if svg_icons::button(ui, &mut self.icons, "folder-plus", true, "新建目录  F7") {
                    self.do_new_dir();
                }
                vsep(ui);
                let term_on = self.term.as_ref().map(|t| t.open).unwrap_or(false);
                if svg_icons::toggle(
                    ui,
                    &mut self.icons,
                    "terminal",
                    term_on,
                    "终端  F4（内嵌，跟着窗格走）",
                ) {
                    self.toggle_term();
                }
                if svg_icons::button(ui, &mut self.icons, "link", has_sel, "复制完整路径  Ctrl+Shift+C") {
                    let ctx = ui.ctx().clone();
                    self.do_copy_path(&ctx);
                }
                if svg_icons::button(ui, &mut self.icons, "lock", has_sel, "权限  chmod") {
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
                    "显示隐藏文件",
                ) {
                    self.filters.show_hidden = !self.filters.show_hidden;
                }
                if svg_icons::toggle(
                    ui,
                    &mut self.icons,
                    "clock",
                    self.filters.only_recent,
                    "只看 24 小时内改过的",
                ) {
                    self.filters.only_recent = !self.filters.only_recent;
                }
                // 时钟右边加一条竖线：「显示/筛选」这一组到这里结束，
                // 后面四个色块是「着色」的另一组。
                vsep(ui);
                if swatch_toggle(ui, Origin::System, self.filters.tint_system, "系统文件着色") {
                    self.filters.tint_system = !self.filters.tint_system;
                }
                if swatch_toggle(ui, Origin::Personal, self.filters.tint_personal, "个人文件着色") {
                    self.filters.tint_personal = !self.filters.tint_personal;
                }
                if swatch_toggle(ui, Origin::Software, self.filters.tint_software, "软件包文件着色") {
                    self.filters.tint_software = !self.filters.tint_software;
                }
                // AI 色块兼做记账的入口。
                //
                // 以前刷新左边还有一颗 activity 图标，管「开没开记账」。
                // 那颗是多余的：用户看到「AI 创建」这个色块，心里的问题就是
                // 「谁建的」，那正是记账在回答的——两个开关说的是同一件事。
                // 一个功能两个入口，用户会以为它们各管各的。
                //
                // 现在只留这一个，但分情况：
                //   账本为空（未启用）→ 点它直接把记账面板打开，别让用户
                //     面对一个「点了没反应」的色块。他想看 AI 颜色却没有数据，
                //     唯一有意义的下一步就是把采集器装上。
                //   已经在记 → 正常切换着色
                //   任何时候右键 → 打开面板（暂停 / 清空 / 记录范围都在那里）
                // AI 这一组和前三个色块分开放：
                // 前三个是「路径属于哪一类」，AI 是「谁建的」——判据不同源，
                // 摆成一排会让人以为四个是同一层级的过滤条件。
                //
                // 用 vsep（竖线）不用 sep（那是 foot 里的小圆点）：
                // 工具栏的分组记号一直是竖线，混用会让这一处看着像漏了东西。
                vsep(ui);

                let missing = matches!(self.chain, ChainState::Missing);
                let ai_hint = if missing {
                    "Agent 创建/使用的文件（还没开启记录，点一下去开）"
                } else {
                    "Agent 创建/使用的文件  ·  右键：记录设置"
                };
                let (ai_resp, ai_clicked) =
                    swatch_toggle_resp(ui, Origin::Ai, self.filters.tint_ai, ai_hint);

                // 色块后面跟一句人话 + 一个勾。
                //
                // 四个色块在未选中时都是同一个灰，光看方块分不出哪个是 Agent。
                // 文字把这件事说破，勾表示「现在开着」——不用去猜那块紫是不是活的。
                let txt_col = if missing {
                    theme::FAINT
                } else if self.filters.tint_ai {
                    theme::DIM
                } else {
                    theme::FAINT
                };
                // 文字自己说状态：
                //   没开  → 「开启记录Agent创建/使用的文件」
                //   开了  → 「已开启记录Agent创建/使用的文件」
                // 账本为空时一律显示「开启记录」——那时开了也记不到东西，
                // 说「已开启」是撒谎。
                let on_now = !missing && self.filters.tint_ai;
                let label_text = if on_now {
                    "已开启记录Agent创建/使用的文件"
                } else {
                    "开启记录Agent创建/使用的文件"
                };
                let lab = ui.add(
                    egui::Label::new(RichText::new(label_text).size(11.0).color(txt_col))
                        .sense(egui::Sense::click()),
                );
                if lab.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let label_clicked = lab.clicked();
                if ai_clicked || label_clicked {
                    // 先切换，再考虑要不要开面板。
                    // 以前是「空账本就只开面板、不切换」，结果用户点了一下
                    // 开关纹丝不动——因为他要的是「把这个开关打开」，
                    // 而不是「跟我讲一段道理」。开关得先动，道理随后说。
                    self.filters.tint_ai = !self.filters.tint_ai;
                    // 弹面板是打断。用户点开关是想切开关，不是想听一段说明——
                    // 而且底栏一直写着「记录未启用」，他并不是不知道。
                    // 要说的那句话走底栏提示（四秒自己消失），不抢走注意力。
                    if matches!(self.chain, ChainState::Missing) {
                        if self.filters.tint_ai {
                            // 底栏一行放不下太多字，而且这里要说的只有一件事
                            self.note_err("记录未启用——装了采集器才有东西可变色");
                        }
                    } else if self.filters.tint_ai
                        && self.facts.values().all(|f| f.agent.is_none())
                    {
                        self.note_err("账本是空的——采集器没在跑，这个开关现在不会改变任何东西");
                    }
                }
                if ai_resp.secondary_clicked() {
                    self.rec_panel = true;
                    self.rec_confirm_clear = None;
                }


                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // 最右是刷新，搜索紧挨着它左边
                    if svg_icons::button(ui, &mut self.icons, "refresh-cw", true, "刷新  Ctrl+R") {
                        self.load_ledger();
                        self.load_all();
                    }
                    ui.add_space(8.0);

                // 布局：单栏 / 左右 / 左中右 / 田字。
                // 用 toggle 而不是普通按钮——「现在是几栏」得能一眼看出来，
                // 四个一样的按钮并排，不标出当前那个就等于要用户自己数。
                let mut want: Option<PaneLayout> = None;
                // 这一串现在排在 right_to_left 里（刷新和搜索之间），
                // 布局是从右往左摆的，所以数组要反着给，视觉上才是
                // 单栏 → 两栏 → 三栏 → 田字 从左到右。正着给会打成
                // 「田 / 三 / 二 / 单」，看着像排错了。
                for (lay, icon, hint) in [
                    (PaneLayout::Four, "layout-grid", "四栏（田字）"),
                    (PaneLayout::Three, "columns-3", "三栏（左中右）"),
                    (PaneLayout::Two, "columns-2", "两栏（左右）"),
                    (PaneLayout::One, "square", "单栏"),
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
                    // 四栏默认正中：左右 0.5、上下各 0.5。
                    // 切到田字时如果还留着上一轮拖过的比例，四块会大小不一——
                    // 「田字」这个词本身就意味着四等分，先给正中间，
                    // 用户想不平均自己拖。
                    if lay == PaneLayout::Four && self.layout != PaneLayout::Four {
                        self.split = 0.5;
                        self.hsplit_l = 0.5;
                        self.hsplit_r = 0.5;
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
                                                .hint_text("模糊搜索"),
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
            "hsplit_l": self.hsplit_l,
            "hsplit_r": self.hsplit_r,
            "window": [self.win_size.x, self.win_size.y],
            "ledger_asked": self.ledger_asked,
        });
        serde_json::to_string(&v).unwrap_or_default()
    }

    /// 有变化就存，但最快一秒一次。
    ///
    /// 拖动分割线时状态每帧都在变，每帧写盘等于让磁盘一直转；
    /// 而完全不节流又会丢最后一次。所以：变了才写、最多一秒一次，
    /// 再加上退出时无条件写一次（见 Drop）。
    fn persist_maybe(&mut self) {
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
            self.ledger_asked = false;
            return;
        };
        self.ledger_asked = st
            .get("ledger_asked")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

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
                let path = PathBuf::from(cwd);
                if !path.is_dir() {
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
        self.hsplit_l = f("hsplit_l", self.hsplit_l).clamp(0.15, 0.85);
        self.hsplit_r = f("hsplit_r", self.hsplit_r).clamp(0.15, 0.85);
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
        let sel = pane.cursor.and_then(|i| pane.entries.get(i)).map(|e| {
            let recs = self.records_for(&e.path);
            let beh = behavior_of(&recs);
            SelInfo {
                name: e.name.clone(),
                is_dir: e.is_dir,
                is_link: e.is_link,
                size: e.size,
                mt: e.modified,
                origin: e.origin,
                creator: e.creator.clone(),
                by_agent: e.by_agent,
                beh,
            }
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
            chain: self.fmt_chain(),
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
            // 之前这里直接 return，用户按 F4 屏幕毫无变化 —— 他能得出的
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
            t.open = false;
            t2 = None;
        }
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
                         一个都没找到的话，装一个 PowerShell 7 再按 F4 重试。",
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
                        platform::open_path(std::path::Path::new(&term::log_path()));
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

    /// 右键菜单：全部操作都在这里，工具栏只放最常用的那几个。
    fn ctx_menu(&mut self, ctx: &egui::Context) {
        let Some(m) = self.ctx.take() else { return };
        // 后面要把 m 放回 self.ctx，所以先把用到的字段取出来，避免 move 之后又读。
        let (m_side, m_idx, m_pos) = (m.side, m.idx, m.pos);
        let m = CtxMenu { side: m_side, idx: m_idx, pos: m_pos };
        let mut action: Option<&'static str> = None;
        let mut keep = true;
        // 菜单这一帧实际占的矩形：用来判断「点的是不是外面」
        let mut menu_rect = egui::Rect::NOTHING;

        egui::Area::new(egui::Id::new("ctxmenu"))
            .fixed_pos(m.pos)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                menu_rect = Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(180.0);
                    let has_clip = !self.clip.paths.is_empty();
                    let mut item = |ui: &mut Ui, label: &str, hint: &str, ok: bool| -> bool {
                        let r = ui.add_enabled(
                            ok,
                            egui::Button::new(RichText::new(label).size(11.5)).frame(false),
                        );
                        if !hint.is_empty() {
                            r.clone().on_hover_text(hint);
                        }
                        if r.clicked() {
                            keep = false;
                            true
                        } else {
                            false
                        }
                    };

                    // ——— 在空白处右键：这是「在当前这个文件夹上做什么」———
                    // 项目对齐系统文件管理器的文件夹菜单：新建、粘贴、全选、
                    // 刷新、显示隐藏项、在这里开终端。不搬「属性」——
                    // 我们没有文件夹属性面板，摆一个空对话框比不摆更差。
                    if m_idx == CTX_BLANK {
                        if item(ui, "新建文件夹", "F7", true) {
                            action = Some("newdir");
                        }
                        if item(ui, "粘贴", "Ctrl+V", has_clip) {
                            action = Some("paste");
                        }
                        ui.separator();
                        if item(ui, "全选", "Ctrl+A", true) {
                            action = Some("select_all");
                        }
                        if item(ui, "刷新", "Ctrl+R", true) {
                            action = Some("refresh");
                        }
                        let hide_label = if self.filters.show_hidden {
                            "隐藏隐藏文件  ✓"
                        } else {
                            "显示隐藏文件"
                        };
                        if item(ui, hide_label, "以 . 开头的文件", true) {
                            action = Some("toggle_hidden");
                        }
                        ui.separator();
                        if item(ui, "在终端中打开", "F4", true) {
                            action = Some("iterm");
                        }
                        if item(ui, "外部终端", "另开一个窗口", true) {
                            action = Some("terminal");
                        }
                    } else {
                    if item(ui, "打开", "Enter / 双击", true) {
                        action = Some("open");
                    }
                    if item(ui, "重命名", "F2", true) {
                        action = Some("rename");
                    }
                    ui.separator();
                    if item(ui, "复制", "Ctrl+C", true) {
                        action = Some("copy");
                    }
                    if item(ui, "剪切", "Ctrl+X", true) {
                        action = Some("cut");
                    }
                    if item(ui, "粘贴到此", "Ctrl+V", has_clip) {
                        action = Some("paste");
                    }
                    ui.separator();
                    if item(ui, "复制完整路径", "Ctrl+Shift+C", true) {
                        action = Some("path");
                    }
                    if item(
                        ui,
                        "复制文件",
                        "放进剪贴板，可直接粘到微信等应用",
                        true,
                    ) {
                        action = Some("files");
                    }
                    if item(ui, "权限…", "chmod", true) {
                        action = Some("perm");
                    }
                    ui.separator();
                    if item(ui, "内嵌终端", "F4，跟着窗格走", true) {
                        action = Some("iterm");
                    }
                    if item(ui, "外部终端", "另开一个终端窗口", true) {
                        action = Some("terminal");
                    }
                    if item(ui, "管理员终端", "Ctrl+Shift+T（会要 sudo 密码）", true) {
                        action = Some("sudo_terminal");
                    }
                    if item(ui, "新建目录", "F7", true) {
                        action = Some("newdir");
                    }
                    ui.separator();
                    if item(ui, "移到回收站", "Delete", true) {
                        action = Some("trash");
                    }
                    if item(ui, "永久删除", "Shift+Delete", true) {
                        action = Some("rm");
                    }
                    }
                })
                .response
                .rect;
            });

        // 左键点在菜单外面 → 关掉。
        //
        // 只看**左键**：右键点在别处会重新弹一个菜单（那条路径走 ctx_req），
        // 不该先关一次；菜单项本身也是左键，但位置落在 menu_rect 里，不会误判。
        // 之前没有这一条，菜单弹出来就再也点不掉了，只能按 Esc 或者
        // 选一个菜单项——像个粘住的贴纸。
        if keep
            && ctx.input(|i| i.pointer.primary_clicked())
            && ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .map(|p| !menu_rect.contains(p))
                    .unwrap_or(false)
            })
        {
            keep = false;
        }

        if keep {
            self.ctx = Some(CtxMenu { side: m_side, idx: m_idx, pos: m_pos });
        }
        if let Some(a) = action {
            self.set_active(m_side);
            // 空白菜单里没有「针对某个文件」的动作，写 cursor 会越界
            if m_idx != CTX_BLANK {
                self.pane(m_side).cursor = Some(m_idx);
            }
            match a {
                "open" => self.do_open(),
                "rename" => {
                    if let Some(name) = self
                        .pane_ref(m_side)
                        .entries
                        .get(m_idx)
                        .map(|e| e.name.clone())
                    {
                        self.renaming = Some(Renaming {
                            side: m_side,
                            idx: m_idx,
                            text: name,
                        });
                    }
                }
                "copy" => self.do_copy(),
                "cut" => self.do_cut(),
                "paste" => self.do_paste(),
                "path" => {
                    let c = ctx.clone();
                    self.do_copy_path(&c);
                }
                "files" => {
                    let paths = self.pane_ref(m_side).targets();
                    let alive: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
                    match platform::copy_files_to_clipboard(&alive) {
                        Ok(()) => self.note_ok(clipboard_note(&alive)),
                        Err(e) => self.note_err(format!("复制到剪贴板失败：{e}")),
                    }
                }
                "perm" => self.open_perm(),
                "iterm" => self.toggle_term(),
                "terminal" => self.do_terminal(false),
                "sudo_terminal" => self.do_terminal(true),
                "newdir" => self.do_new_dir(),
                "select_all" => {
                    // 全选 = 把可见的都标记上，光标留在第一项
                    let pane = self.pane(m_side);
                    pane.marks = (0..pane.entries.len()).collect();
                    if pane.cursor.is_none() && !pane.entries.is_empty() {
                        pane.cursor = Some(0);
                    }
                }
                "refresh" => {
                    self.load_ledger();
                    self.load_all();
                }
                "toggle_hidden" => {
                    self.filters.show_hidden = !self.filters.show_hidden;
                    self.load_all();
                }
                "trash" => self.do_delete(false),
                "rm" => self.do_delete(true),
                _ => {}
            }
        }
    }

    /// 改名用小窗口，不做行内编辑。
    ///
    /// 行内编辑在 egui 里要自己抢焦点、自己处理「点别处算不算取消」，
    /// 一不小心就变成"改了一半没提交"。一个小窗口把这些都交给框架，行为可预期。
    fn rename_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut r) = self.renaming.take() else { return };
        let mut open = true;
        let mut commit = false;
        // 闭包里不能改 open（与 .open(&mut open) 借用冲突），用独立的取消标志。
        let mut cancel = false;

        egui::Window::new("重命名")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                let resp = ui.add_sized(
                    [320.0, 24.0],
                    egui::TextEdit::singleline(&mut r.text).font(egui::FontId::proportional(12.5)),
                );
                if resp.changed() || !resp.has_focus() {
                    resp.request_focus();
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    commit = true;
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("确定").clicked() {
                        commit = true;
                    }
                    if ui.button("取消").clicked() {
                        cancel = true;
                    }
                });
            });

        if commit {
            self.do_rename_commit(r);
        } else if open && !cancel {
            self.renaming = Some(r);
        }
    }

    /// 权限对话框：九个 rwx 勾选。系统管理员天天改权限，藏在命令行里不合适。
    fn perm_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.perm.take() else { return };
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;

        egui::Window::new("权限")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(d.path.to_string_lossy())
                        .small()
                        .monospace()
                        .color(theme::FAINT),
                );
                ui.add_space(6.0);
                egui::Grid::new("permgrid").num_columns(4).spacing([14.0, 6.0]).show(
                    ui,
                    |ui| {
                        ui.label(RichText::new("").small());
                        ui.label(RichText::new("读").small().color(theme::FAINT));
                        ui.label(RichText::new("写").small().color(theme::FAINT));
                        ui.label(RichText::new("执行").small().color(theme::FAINT));
                        ui.end_row();

                        // 0o400/0o200/0o100 依次是 属主/组/其他 的 rwx
                        for (who, shift) in [("属主", 6u32), ("所属组", 3), ("其他人", 0)] {
                            ui.label(RichText::new(who).small());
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
                    },
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("{} · {} · {:o}", d.owner, d.group, d.mode))
                        .small()
                        .color(theme::FAINT),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("应用").clicked() {
                        apply = true;
                    }
                    if ui.button("取消").clicked() {
                        cancel = true;
                    }
                });
            });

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
                self.note_err("Windows 用 ACL 而不是 rwx，这一项在 Windows 上不生效");
            }
            return;
        }
        if open && !cancel {
            self.perm = Some(d);
        }
    }

    /// 键盘：作用于激活窗格。
    fn handle_keys(&mut self, ui: &mut Ui) {
        // 有输入框（地址栏、重命名、权限窗）有焦点时不抢键。
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let m = ui.input(|i| i.modifiers);
        let key = |k: egui::Key| ui.input(|i| i.key_pressed(k));

        if key(egui::Key::Escape) {
            self.ctx = None;
            self.renaming = None;
            return;
        }
        // 刷新：Ctrl+R。F5 留给「复制到对面」——那是 OFM 三十年没变的约定，
        // 习惯 Total Commander 的人按 F5 是想复制，得到一个刷新会以为复制没成功。
        if m.command && key(egui::Key::R) {
            self.load_ledger();
            self.load_all();
            return;
        }
        // —— OFM 的四个功能键 ——
        // 这里只放已经真做出来的：F5 复制、F6 移动、F8 删除。
        // F3 查看要有内置预览面板才有意义，现在给一个「打开外部程序」的 F3
        // 是另一种假快捷键，先不给。
        if key(egui::Key::F5) {
            self.do_transfer_to_next(transfer::Kind::Copy);
            return;
        }
        if key(egui::Key::F6) {
            self.do_transfer_to_next(transfer::Kind::Move);
            return;
        }
        if key(egui::Key::F8) {
            self.do_delete(false);
            return;
        }
        if m.command && key(egui::Key::Z) {
            self.do_undo();
            return;
        }
        if key(egui::Key::Tab) {
            let next = match self.active {
                1 => 0,
                _ => 1,
            };
            self.set_active(next);
            return;
        }
        // Alt+← / Alt+→：跟浏览器同一套（Linux 桌面上这个组合也被文件管理器通用）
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
        if key(egui::Key::F4) {
            self.toggle_term();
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
                    self.renaming = Some(Renaming { side, idx, text: name });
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
            // 多选还没做，先只说清楚，不假装支持。
            self.note_err("多选还没做");
            return;
        }

        let side = self.active;
        let vis = visible_indices(self.pane_ref(side), self.filters, &self.query);
        let mut nav_to: Option<PathBuf> = None;
        let mut open_file = false;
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
            if key(egui::Key::Enter) {
                if let Some(s) = pane.cursor {
                    if let Some(e) = pane.entries.get(s) {
                        if e.is_dir {
                            nav_to = Some(e.path.clone());
                        } else {
                            // 借用还没结束，不能在块里调 self.do_open()，先记个标志。
                            open_file = true;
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
        if open_file {
            self.do_open();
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

/// 画终端内容并处理键盘。
///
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

/// 画一个窗格。
fn pane_ui(
    pane: &mut Pane,
    vis: &[usize],
    f: Filters,
    active: bool,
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
        }
        ui.add_space(2.0);
        if svg_icons::button(ui, icons, "chevron-right", pane.can_fwd(), "前进  Alt+→") {
            out.fwd = true;
        }
        ui.add_space(2.0);
        let has_parent = pane.cwd.parent().is_some();
        if svg_icons::button(ui, icons, "chevron-up", has_parent, "上一级  Backspace") {
            if let Some(p) = pane.cwd.parent().map(|p| p.to_path_buf()) {
                out.nav = Some(p);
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
            Frame::NONE
                .fill(theme::FIELD)
                .stroke(Stroke::new(1.0, stroke_col))
                .corner_radius(CornerRadius::same(theme::RADIUS_SM))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    // 父布局是 right_to_left，这里必须显式翻回来，
                    // 否则图标会跑到输入框右边、整组变成镜像。
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let (ir, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        svg_icons::paint(
                            ui.painter(),
                            ui.ctx(),
                            icons,
                            "folder",
                            ir,
                            theme::FAINT,
                        );
                        ui.add_space(3.0);
                        // Frame 内有 8+8 内边距，加图标 14 与间隙 3
                        // 给下拉留出 18：它现在是输入框内部的一部分，
                        // 不再是旁边的一个独立按钮。
                        let field_w = (fw - 33.0 - 18.0).max(40.0);
                        let te_id = ui.make_persistent_id("addr_edit");
                        let mut want_edit = false;

                        if pane.addr_focus {
                            let resp = ui.add_sized(
                                [field_w, 18.0],
                                egui::TextEdit::singleline(&mut pane.input)
                                    .id(te_id)
                                    .frame(Frame::NONE)
                                    .font(egui::TextStyle::Monospace),
                            );
                            // 失焦就退回面包屑；Esc 也退（不导航）
                            if resp.lost_focus() {
                                pane.addr_focus = false;
                            }
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                let p = PathBuf::from(pane.input.trim());
                                if p.is_dir() {
                                    out.nav = Some(p);
                                }
                            }
                            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                pane.addr_focus = false;
                            }
                        } else {
                            // —— 面包屑：每一级都能点 ——
                            //
                            // 不聚焦时把路径画成分段可点的样子，聚焦时才是输入框。
                            // 浏览器地址栏就是这么做的：读的时候它是「位置」，
                            // 点一下才变成「可编辑的字符串」。
                            //
                            // 以前整条永远是个输入框：想跳到上两级，只能去按「上一级」
                            // 按两下，或者手动删掉路径尾巴——两件都比点一下麻烦。
                            let (row, row_resp) =
                                ui.allocate_exact_size(vec2(field_w, 18.0), Sense::click());
                            let font = egui::FontId::monospace(11.5);
                            let mut x = row.left();
                            let mut chain: Vec<PathBuf> =
                                pane.cwd.ancestors().map(|p| p.to_path_buf()).collect();
                            chain.reverse();
                            for (i, seg_path) in chain.iter().enumerate() {
                                let is_cur = *seg_path == pane.cwd;
                                let txt = crumb_text(seg_path, i == 0);
                                let galley = ui.painter().layout_no_wrap(
                                    txt.clone(),
                                    font.clone(),
                                    theme::DIM,
                                );
                                let w = galley.size().x;
                                // 放不下就截断：宁可少显示几级，也不要溢出到下拉箭头下面
                                if x + w > row.right() - 4.0 {
                                    break;
                                }
                                let seg = egui::Rect::from_min_size(
                                    pos2(x, row.top()),
                                    vec2(w, row.height()),
                                );
                                // 命中测试自己做：这一段要不要被点，取决于指针在不在它上面
                                // SKYARC_CRUMB_HOVER=2 把第 2 段冻成悬停态：
                                // 悬停效果没法靠鼠标自动截，得有个能让它常驻的旋钮。
                                let forced = std::env::var("SKYARC_CRUMB_HOVER")
                                    .ok()
                                    .and_then(|s| s.parse::<usize>().ok());
                                let hovered = forced == Some(i)
                                    || ui
                                        .ctx()
                                        .pointer_hover_pos()
                                        .map(|p| seg.contains(p))
                                        .unwrap_or(false);
                                // 灰度三层，不用底色：
                                //   普通级 FAINT  —— 路径是参照物，不该抢视线
                                //   当前级 DIM    —— 比普通级亮一档，不用悬停就知道自己在哪
                                //   悬停   TEXT   —— 只有指针真的在它上面才亮，加一条下划线
                                //
                                // 以前悬停是整块底色。底色在深色主题里是一团比文字宽两圈的方块，
                                // 一排字里突然出现一块，看着像选中而不是「可点」。
                                // 下划线只占文字宽度，和字贴在一起，更像「这是个链接」。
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
                                    // 贴在文字下沿两像素处，宽度就是这一段的宽度
                                    let uy = ty + galley.size().y - 1.0;
                                    ui.painter().line_segment(
                                        [pos2(x, uy), pos2(x + w - 1.0, uy)],
                                        egui::Stroke::new(1.0, theme::TEXT),
                                    );
                                }
                                if hovered && !is_cur {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    if row_resp.clicked() {
                                        out.nav = Some(seg_path.clone());
                                    }
                                }
                                x += w;
                            }

                            // 点在面包屑的空白处 = 想改地址
                            if row_resp.clicked() {
                                let on_seg = ui
                                    .ctx()
                                    .pointer_hover_pos()
                                    .map(|p| p.x < x && p.y >= row.top() && p.y <= row.bottom())
                                    .unwrap_or(false);
                                if !on_seg {
                                    want_edit = true;
                                }
                            }
                        }
                        if want_edit {
                            pane.addr_focus = true;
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

            if let Some(dresp) = drop_resp.clone() {
            // QA 旋钮：SKYARC_ADDR_DROP=1 时强制展开，用来截图验证。
            // 平时走点击切换，不开这个。
            let mut popup = egui::Popup::menu(&dresp);
            if std::env::var("SKYARC_ADDR_DROP").is_ok() {
                popup = popup.open(true);
            }
            popup.show(|ui| {
                ui.set_min_width(220.0);

                // Windows 上先列别的磁盘：父级链最多到 C:\ 就停了，
                // 没有这一栏就永远切不到 D 盘。
                let others: Vec<PathBuf> = drives()
                    .into_iter()
                    .filter(|d| !pane.cwd.starts_with(d))
                    .collect();
                if !others.is_empty() {
                    ui.label(
                        RichText::new("其它磁盘")
                            .size(10.0)
                            .color(theme::FAINT),
                    );
                    for d in others {
                        let label = d.display().to_string();
                        let r = ui.add(
                            egui::Button::new(
                                RichText::new(&label).size(11.5).color(theme::DIM),
                            )
                            .frame(false),
                        );
                        if r.clicked() {
                            out.nav = Some(d);
                            ui.close();
                        }
                    }
                    ui.separator();
                }

                let mut chain: Vec<PathBuf> =
                    pane.cwd.ancestors().map(|p| p.to_path_buf()).collect();
                chain.reverse();
                for (i, p) in chain.into_iter().enumerate() {
                    // 根目录没有文件名，直接写 /；其余写名字，tooltip 给完整路径
                    let label = p
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.display().to_string());
                    // 缩进一级 = 深一层，一眼看得出层级
                    let text = format!("{}{}", "    ".repeat(i), label);
                    let cur = p == pane.cwd;
                    let r = ui.add(
                        egui::Button::new(RichText::new(text).size(11.5).color(if cur {
                            theme::TEXT
                        } else {
                            theme::DIM
                        }))
                        .frame(false)
                        .selected(cur),
                    );
                    if r.on_hover_text(p.display().to_string()).clicked() && !cur {
                        out.nav = Some(p);
                        ui.close();
                    }
                }

                // —— 此目录下的文件夹 ——
                //
                // 规矩（和终端里 ll 的口径一致）：
                //   只列**目录**，不列文件——这是导航，不是文件列表
                //   只列直接子项，不递归
                //   按名字升序，大小写不敏感（和主列表同一套）
                //   遵循「显示隐藏文件」那个开关
                //   封顶 200 条：/usr 底下几百个目录，不封顶就把弹窗撑成一整屏
                //
                // 为什么必须有这一栏：在 `/` 上点下拉，如果只列祖先链，
                // 那链就只有它自己一条——点了个寂寞。下拉的价值一半在「往回跳」，
                // 另一半在「往旁边走」，后者以前是缺的。
                let mut subs: Vec<PathBuf> = std::fs::read_dir(&pane.cwd)
                    .map(|rd| {
                        rd.flatten()
                            // 用 path().is_dir() 而不是 file_type().is_dir()：
                            // 后者对符号链接返回 false，于是 /bin → /usr/bin、
                            // /lib → /usr/lib 这些在根目录的下拉里会消失，
                            // 而主列表里明明有。两处不一致，用户会以为下拉漏了东西。
                            // 只列直接子项、不递归，所以跟链接没有环的风险。
                            .filter(|e| e.path().is_dir())
                            .map(|e| e.path())
                            .filter(|p| {
                                f.show_hidden
                                    || !p
                                        .file_name()
                                        .map(|n| n.to_string_lossy().starts_with('.'))
                                        .unwrap_or(false)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                subs.sort_by_key(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().to_lowercase())
                        .unwrap_or_default()
                });

                if !subs.is_empty() {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("此目录下的文件夹 · {}", subs.len()))
                            .size(10.0)
                            .color(theme::FAINT),
                    );
                    const SUB_LIMIT: usize = 200;
                    for sp in subs.iter().take(SUB_LIMIT) {
                        let name = sp
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let r = ui.add(
                            egui::Button::new(
                                RichText::new(format!("    {name}"))
                                    .size(11.5)
                                    .color(theme::DIM),
                            )
                            .frame(false),
                        );
                        if r.on_hover_text(sp.display().to_string()).clicked() {
                            out.nav = Some(sp.clone());
                            ui.close();
                        }
                    }
                    if subs.len() > SUB_LIMIT {
                        ui.label(
                            RichText::new(format!(
                                "    ……还有 {} 个（在地址栏里打字更快）",
                                subs.len() - SUB_LIMIT
                            ))
                            .size(10.5)
                            .color(theme::FAINT),
                        );
                    }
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

        let p = ui.painter();
        p.text(
            rect.left_center() + vec2(NAME_INDENT, 0.0),
            egui::Align2::LEFT_CENTER,
            "名称",
            egui::FontId::proportional(10.5),
            hdr,
        );
        p.text(
            rect.right_center() - vec2(COL_TIME + 8.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            "大小",
            egui::FontId::proportional(10.5),
            hdr,
        );
        p.text(
            rect.right_center() - vec2(6.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            "修改",
            egui::FontId::proportional(10.5),
            hdr,
        );
        ui.separator();
    } else {
        ui.add_space(4.0);
    }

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
                grid_rows(pane, vis, f, thumbs, icons, &mut out, ui);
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
                    let painter = ui.painter();
                    // 选中就是底色，不另加记号。光标和标记共用同一种「选中」外观——
                    // 用户要判断的只有「这一行是不是我要动的」，两种记号反而要学。
                    if marked || focused {
                        painter.rect_filled(rect, 2.0, theme::ROW_SEL);
                    } else if resp.hovered() {
                        painter.rect_filled(rect, 2.0, theme::ROW_HOVER);
                    }
                    // 与工具栏同一套 Lucide 图标；类型决定画哪个，类型色决定什么颜色
                    let icon_rect = egui::Rect::from_center_size(
                        rect.left_center() + vec2(13.0, 0.0),
                        vec2(14.0, 14.0),
                    );
                    paint_kind(ui.painter(), ui.ctx(), icons, icon_rect, &e.path, e.is_dir, e.kind);
                    // 被记账碰过的，在图标右上角点一个小点（不占位、不用颜色）
                    if e.touches > 0 && !e.is_dir {
                        painter.circle_filled(
                            icon_rect.right_top() + vec2(0.0, 0.0),
                            2.0,
                            theme::FAINT,
                        );
                    }
                    let name_max = (width - COL_SIZE - COL_TIME - 40.0).max(50.0);
                    painter.text(
                        rect.left_center() + vec2(NAME_INDENT, 0.0),
                        egui::Align2::LEFT_CENTER,
                        truncate_to_width(&e.name, name_max),
                        egui::FontId::proportional(12.0),
                        tint(e, f),
                    );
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
                    if e.is_dir {
                        out.nav = Some(e.path.clone());
                    }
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
        });

    out
}

/// 缩略图视图。
///
/// 一格 = 图标区（92px）+ 文件名。目录画文件夹，图片放真实缩略图（后台解码），
/// 其余文件画带折角的纸。格子尺寸写死：窗口缩放时只有列数变，格子本身不变——
/// 跟表格列定宽是同一个道理，不能让内容一动就整片重排。
fn grid_rows(
    pane: &mut Pane,
    vis: &[usize],
    f: Filters,
    thumbs: &mut thumbs::Thumbs,
    icons: &mut svg_icons::Icons,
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
        let painter = ui.painter();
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
                painter,
                &ctx,
                icons,
                thumb_box.shrink(thumb_box.width() * 0.22),
                &path,
                true,
                icons::FileKind::Folder,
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
                ThumbState::Ready(tex) => draw_thumb(painter, thumb_box, &tex),
                // 还没解出来 / 解不出来，都退回类型图标——
                // 包括「扩展名说是图片、但内容不是」这种坏文件。
                // 这里原本用的是通用折角纸，于是 .png 会显示成一张文本样子的纸，
                // 看着像类型判断坏了。
                _ => paint_kind(
                    painter,
                    &ctx,
                    icons,
                    thumb_box.shrink(thumb_box.width() * 0.22),
                    &path,
                    is_dir,
                    icons::kind_of(&name, is_dir),
                ),
            }
        } else {
            // 不是图片：按类型画（同一套 Lucide 图标，只是更大）
            paint_kind(
                painter,
                &ctx,
                icons,
                thumb_box.shrink(thumb_box.width() * 0.22),
                &path,
                is_dir,
                icons::kind_of(&name, is_dir),
            );
        }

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
        if resp.double_clicked() && is_dir {
            out.nav = Some(path.clone());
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
            (PaneLayout::Four, 4),
        ] {
            let rs = layout_rects(layout, area, 0.42, 0.66, 0.5, 0.5, gap, &snap);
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

        // 田字：左右两列宽度相同、上下两行高度相同，且加起来正好铺满
        let rs = layout_rects(PaneLayout::Four, area, 0.5, 0.5, 0.5, 0.5, gap, &snap);
        assert!((rs[0].width() - rs[2].width()).abs() < 0.01, "左右两列不等宽");
        assert!((rs[0].height() - rs[1].height()).abs() < 0.01, "上下两行不等高");
        let total_w: f32 = rs[0].width() + rs[2].width() + gap;
        assert!((total_w - area.width()).abs() < 0.01, "四栏没铺满宽度");

        // 左右两列的横线各自独立：左边拉到 0.3、右边留在 0.7，
        // 上格高度就该各不相同，而两列的总高仍然一样（都铺满）
        let rs2 = layout_rects(PaneLayout::Four, area, 0.5, 0.5, 0.3, 0.7, gap, &snap);
        assert!(
            (rs2[0].height() - rs2[2].height()).abs() > 1.0,
            "左右两列的横线停在了同一高度——那就是一条线，不是各拖各的"
        );
        assert!(
            (rs2[0].height() + rs2[1].height() - (rs2[2].height() + rs2[3].height())).abs() < 0.01,
            "两列总高不一样，有一列没铺满"
        );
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
    fn classify_by_path() {
        assert!(matches!(classify(Path::new("/usr/bin/ls")), Origin::Software));
        assert!(matches!(classify(Path::new("/etc/hosts")), Origin::System));
        // 主目录不猜：账本里没有记录时，界面该说「未记账」而不是写用户名
        // 主目录算「个人」，但界面只说标签、不说「谁创建」——
        // 创建者必须来自账本，路径答不出来
        assert!(matches!(classify(Path::new("/home/u/x")), Origin::Personal));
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

fn main() -> eframe::Result<()> {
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

    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // 启动就是最小尺寸：先给一个够用但不占地方的小窗，
            // 需要更大自己拉——不要一上来就铺满别人的桌面。
            .with_inner_size([saved_size.x, saved_size.y])
            .with_min_inner_size([980.0, 600.0])
            .with_title("天网档案 · Skynet.Club")
            // 与 .desktop 的 StartupWMClass 一致，Dock 里才归并成同一个应用
            .with_app_id("skynet-archive")
            // 自己画标题栏：只有自绘才能把「· Skynet.Club」放进标题行
            .with_decorations(false)
            // 窗口图标：X11 下 WM 用 _NET_WM_ICON 画 Dock/Alt-Tab；
            // Wayland 下 GNOME 走的是 app_id 找 .desktop，这条路不生效，
            // 两条都得有（scripts/install-desktop.sh 装的是另一条）。
            .with_icon(app_icon_data()),
        ..Default::default()
    };
    eframe::run_native(
        "天网档案 · Skynet.Club",
        opts,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}


/// 按文件类型画图标：形状来自 Lucide，颜色来自类型。
fn paint_kind(
    painter: &egui::Painter,
    ctx: &egui::Context,
    icons: &mut svg_icons::Icons,
    rect: egui::Rect,
    path: &Path,
    is_dir: bool,
    kind: icons::FileKind,
) {
    // Windows 上优先用系统为这个扩展名注册的图标；取不到才回退到 Lucide。
    if shell_icons::paint(painter, ctx, path, is_dir, rect) {
        return;
    }
    svg_icons::paint(
        painter,
        ctx,
        icons,
        icons::file_icon(kind),
        rect,
        kind.color(),
    );
}

/// 松手时落点算哪一栏。
///
/// 三条规则：拖到窗口外取消（不做「拖出去删除」，太容易误操作）；
/// 拖回自己那栏取消（同目录移动没有意义，只会生出「副本」）；
/// 其余按指针在哪块矩形里算。
fn drop_target(pos: egui::Pos2, rects: &[egui::Rect], from: usize) -> Option<usize> {
    // 落在哪一栏就是哪一栏。写死两个分支的话，三栏、田字里
    // 第三第四栏永远接不到文件——拖过去会静默什么都不发生。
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
        transfer::run_job(&paths, dest, kind, platform::CopyMode::from_env(), &|_| {}, &|_| {}, &|_| {}, &cancel, |_, _| {});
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
