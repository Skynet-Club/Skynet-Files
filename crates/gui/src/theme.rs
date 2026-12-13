//! 视觉 token：**照抄 PhotoCraft 的 Pro (Dark) 调色板与度量**，只裁掉它的多主题。
//!
//! 来源：PhotoCraft `crates/ui-egui/src/theme.rs` 的 `Tokens::for_kind(Pro)`。
//! 抄的不是一组好看的颜色，是它的**两层层级结构**：
//!
//! ```text
//!   dock  #1e1e1e  ← 卡片背后的停靠区（最深）：窗口底、卡片之间的缝
//!   card  #323232  ← 卡片：面板、工具栏、标题栏、窗格
//!   field #242424  ← 输入框：比卡片更暗，所以看起来是凹进去的
//! ```
//!
//! 四条从 PhotoCraft 学来的规矩：
//! 1. **卡片比停靠区亮 20，卡片边框色等于停靠区色**——边框其实是「缝」不是描边。
//!    所以卡片之间不需要另画分割线：缝本身就是分割线。
//! 2. **输入框一律比所在卡片暗**（#24 vs #32）。凹 = 可以打字；
//!    比卡片亮的方块看起来像按钮，会让人不敢点。
//! 3. **圆角只有三档**：3（小控件 / 输入框）、4（卡片 / 菜单）、6（大卡片 / 窗口）。
//!    档位再多只会让人犹豫该用哪个。
//! 4. **控件高度 24**（`interact_size`），左右内边距 10，行距 6。
//!    一排控件对不齐，多半是某一处用了 22 或 26 而不是 24。
#![allow(dead_code)]

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke,
    TextStyle, Visuals,
};

// —— 两层层级 ——
pub const DOCK: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
pub const CARD: Color32 = Color32::from_rgb(0x32, 0x32, 0x32);
pub const CARD_BORDER: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
/// 面板页签条的底色：比卡片暗、比 dock 亮，看起来像卡片上挖出的一道槽。
pub const TAB_STRIP: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);

// —— 输入与交互态 ——
pub const FIELD: Color32 = Color32::from_rgb(0x24, 0x24, 0x24);
pub const FIELD_BORDER: Color32 = Color32::from_rgb(0x4a, 0x4a, 0x4a);
pub const HOVER: Color32 = Color32::from_rgb(0x42, 0x42, 0x42);
pub const PRESSED: Color32 = Color32::from_rgb(0x4e, 0x4e, 0x4e);
pub const ROW_SELECTED: Color32 = Color32::from_rgb(0x52, 0x52, 0x52);
pub const SEPARATOR: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);

/// 所有分割线：外圈、窗格之间、面板之间。
///
/// **往暗里走**——缝就是缝，它该比两边的底都深。
///
/// 曾经用过 #4a4a4a（比底亮）。那是把线当「描边」在做：
/// 描边要浮在面之上，所以要比面亮一档。可这套界面里没有描边，
/// 只有缝——两条底之间露出来的一道暗线。亮线画上去，
/// 看着像用荧光笔在卡片之间划了一道，和「全直角、六条缝」的整体调子相反。
///
/// 0x0a 而不是纯黑：比任何一块底色都深（CARD #32 / DOCK #1e），
/// 但不到 0，边缘在深色屏上不会硬成一圈塑料。
pub const SEAM: Color32 = Color32::from_rgb(0x1a, 0x1a, 0x1a);

/// 窗口最外圈。
///
/// 比 SEAM 再深一档，差 16 个灰阶——刚好能分出「框」和「缝」，
/// 又不至于让外圈变成一条黑边压在界面上。
/// 反过来（外圈亮、内部暗）也试过：那样看着像窗口外面套了个壳。
pub const FRAME: Color32 = Color32::from_rgb(0x0a, 0x0a, 0x0a);

// —— 文字 ——
pub const TEXT: Color32 = Color32::from_rgb(0xde, 0xde, 0xde);
pub const DIM: Color32 = Color32::from_rgb(0xb2, 0xb2, 0xb2);
pub const FAINT: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);
pub const ICON: Color32 = Color32::from_rgb(0xc8, 0xc8, 0xc8);

// —— 语义色 ——
pub const ACCENT: Color32 = Color32::from_rgb(0x37, 0x8e, 0xf0);
/// 「个人文件」和「成功提示」共用这个绿。
///
/// 原来的 0x9ec9a7 太淡：在 #32 的卡片底上几乎认成灰白，
/// 「个人 / 软件包 / 系统」三色摆在一起时分不出个人那一档——
/// 那着色就白着了。提到这个饱和度，仍然不是刺眼的荧光绿。
pub const OK: Color32 = Color32::from_rgb(0x6f, 0xc4, 0x7f);
pub const WARN: Color32 = Color32::from_rgb(0xe8, 0xb0, 0x46);
pub const DANGER: Color32 = Color32::from_rgb(0xec, 0x5b, 0x62);
// —— 文件类型色 ——
//
// 和来源色（系统/个人/软件包/AI）不是一套东西，也不冲突：
//   来源色说的是「这文件从哪来」，画在名字上；
//   类型色说的是「这文件是什么」，画在图标上。
// 两套都低饱和——深色底上要一眼能分，但不能比内容还抢眼。
pub const TYPE_WORD: Color32 = Color32::from_rgb(0x6a, 0x96, 0xcf);
pub const TYPE_EXCEL: Color32 = Color32::from_rgb(0x5e, 0x9e, 0x74);
pub const TYPE_PPT: Color32 = Color32::from_rgb(0xc9, 0x7c, 0x55);
pub const TYPE_PDF: Color32 = Color32::from_rgb(0xc4, 0x63, 0x5e);
pub const TYPE_TEXT: Color32 = Color32::from_rgb(0x9a, 0x9a, 0x9a);
pub const TYPE_CODE: Color32 = Color32::from_rgb(0x7f, 0xa8, 0xc9);
pub const TYPE_ARCHIVE: Color32 = Color32::from_rgb(0xb3, 0x95, 0x5a);
pub const TYPE_IMAGE: Color32 = Color32::from_rgb(0x8f, 0xa8, 0xb8);
pub const TYPE_AUDIO: Color32 = Color32::from_rgb(0xa8, 0x8f, 0xc0);
pub const TYPE_VIDEO: Color32 = Color32::from_rgb(0xb0, 0x86, 0x9a);

/// AI 文件：agent 创建的。淡紫——和琥珀（系统）、绿（个人）、蓝（软件包）
/// 在深色底上都分得开，又不像荧光色那样抢眼。
pub const AI: Color32 = Color32::from_rgb(0xa9, 0x8b, 0xe8);

// —— 终端 ANSI 调色板 ——
//
// 为什么不用 `Color32::RED` 那种纯色：纯红纯绿在 #1e 底上是荧光，
// 一行 `ls --color` 出来像警报。这组取 Tokyo Night 的色相但压了饱和度，
// 和界面其它部分（AI 紫、系统琥珀）同处一个亮度区间，
// 终端有颜色，但不抢内容的注意力。
//
// 顺序是 ANSI 规定的，不能改：0-7 是基本色，8-15 是它们的「亮」版。
pub const TERM_PALETTE: [Color32; 16] = [
    Color32::from_rgb(0x15, 0x16, 0x1e), // 0 黑
    Color32::from_rgb(0xdb, 0x6b, 0x7d), // 1 红
    Color32::from_rgb(0x8f, 0xc0, 0x6e), // 2 绿
    Color32::from_rgb(0xd4, 0xa5, 0x62), // 3 黄
    Color32::from_rgb(0x73, 0x99, 0xe0), // 4 蓝
    Color32::from_rgb(0xa8, 0x8c, 0xd8), // 5 品红
    Color32::from_rgb(0x6f, 0xbf, 0xcf), // 6 青
    Color32::from_rgb(0xa9, 0xb1, 0xd6), // 7 白
    Color32::from_rgb(0x41, 0x48, 0x68), // 8 亮黑（注释灰）
    Color32::from_rgb(0xf0, 0x7d, 0x8f), // 9 亮红
    Color32::from_rgb(0xa6, 0xd4, 0x7f), // 10 亮绿
    Color32::from_rgb(0xe8, 0xbb, 0x77), // 11 亮黄
    Color32::from_rgb(0x8b, 0xae, 0xf0), // 12 亮蓝
    Color32::from_rgb(0xba, 0x9e, 0xe8), // 13 亮品红
    Color32::from_rgb(0x86, 0xd4, 0xe2), // 14 亮青
    Color32::from_rgb(0xc6, 0xcc, 0xe4), // 15 亮白
];

// —— 圆角三档 ——
// 全直角。PhotoCraft 那套 3/4/6 的圆角是给「浮起来的卡片」用的，
// 这一版要的是「一张桌面被线条切开」的观感——圆角会把这个意思磨掉。
pub const RADIUS_SM: u8 = 0;
pub const RADIUS: u8 = 0;
pub const RADIUS_LG: u8 = 0;

// —— 兼容旧名：内部代码还在用这些名字，含义已经换成上面这套 ——
pub const BG: Color32 = DOCK;
pub const CHROME: Color32 = CARD;
pub const SURFACE: Color32 = CARD;
pub const ROW: Color32 = CARD;
pub const ROW_ALT: Color32 = Color32::from_rgb(0x38, 0x38, 0x38);
pub const ROW_HOVER: Color32 = HOVER;
pub const ROW_SEL: Color32 = ROW_SELECTED;
pub const SEP: Color32 = SEPARATOR;

const CJK_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    "/System/Library/Fonts/PingFang.ttc",
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\msyh.ttf",
];

/// 小标题字（PhotoCraft 用 13.5 / 15）。egui 没有字重，位置留给将来换字体文件。
pub fn semibold(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn medium(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn install(ctx: &Context) {
    install_fonts(ctx);

    ctx.all_styles_mut(|style| {
        // 与 PhotoCraft 的 apply() 逐项对齐。
        let mut v = Visuals::dark();
        v.panel_fill = DOCK;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0, CARD_BORDER);
        v.extreme_bg_color = FIELD;
        v.faint_bg_color = CARD;
        v.code_bg_color = FIELD;
        v.override_text_color = Some(TEXT);
        v.hyperlink_color = ACCENT;
        v.warn_fg_color = WARN;
        v.error_fg_color = DANGER;
        v.window_corner_radius = CornerRadius::same(RADIUS_LG);
        v.menu_corner_radius = CornerRadius::same(RADIUS);
        v.window_shadow = egui::Shadow {
            offset: [0, 10],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(150),
        };
        v.popup_shadow = egui::Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(150),
        };
        v.selection.bg_fill = ROW_SELECTED;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.striped = false;

        let r = CornerRadius::same(RADIUS_SM);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = CARD;
        w.noninteractive.weak_bg_fill = CARD;
        w.noninteractive.bg_stroke = Stroke::new(1.0, SEPARATOR);
        w.noninteractive.fg_stroke = Stroke::new(1.0, DIM);
        w.noninteractive.corner_radius = r;
        for (wv, bg, stroke) in [
            (&mut w.inactive, FIELD, FIELD_BORDER),
            (&mut w.hovered, HOVER, FIELD_BORDER),
            (&mut w.active, PRESSED, ACCENT),
            (&mut w.open, HOVER, FIELD_BORDER),
        ] {
            wv.bg_fill = bg;
            wv.weak_bg_fill = bg;
            wv.bg_stroke = Stroke::new(1.0, stroke);
            wv.fg_stroke = Stroke::new(1.0, TEXT);
            wv.corner_radius = r;
            wv.expansion = 0.0;
        }

        style.visuals = v;
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(10.5)),
            (TextStyle::Body, FontId::proportional(12.0)),
            (TextStyle::Button, FontId::proportional(12.0)),
            (TextStyle::Heading, semibold(15.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        style.spacing.interact_size = egui::vec2(24.0, 24.0);
        style.spacing.icon_width = 14.0;
        style.spacing.menu_margin = egui::Margin::same(6);
        style.spacing.window_margin = egui::Margin::same(16);
        style.visuals.indent_has_left_vline = false;
        style.interaction.tooltip_delay = 0.35;
        // 细滚动条：平时很淡，指针移上去才明显——Photoshop / macOS 的做法。
        let mut scroll = egui::style::ScrollStyle::thin();
        if scroll.floating {
            scroll.interact_handle_opacity = 1.0;
            scroll.interact_background_opacity = 0.4;
            scroll.floating_width = 4.0;
        }
        style.spacing.scroll = scroll;
    });
}

fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    for path in CJK_CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let name = "cjk".to_owned();
        fonts
            .font_data
            .insert(name.clone(), std::sync::Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, name.clone());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(name);
        break;
    }
    const LATIN_FALLBACK: &str = "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf";
    if let Ok(bytes) = std::fs::read(LATIN_FALLBACK) {
        let name = "latin_fallback".to_owned();
        fonts
            .font_data
            .insert(name.clone(), std::sync::Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push(name.clone());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(name);
    }
    ctx.set_fonts(fonts);
}
