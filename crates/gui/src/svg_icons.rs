//! 图标：来自 Lucide（github.com/lucide-icons/lucide，MIT/ISC）。
//!
//! 为什么用整套开源图标而不是继续手画：
//!
//! 1. **几何是同一套**。24×24 视图框、描边 2、圆头圆角接头。缩到 16px 时
//!    线宽正好 1.33，和我们原先手画的 1.25 几乎一样，所以换过来版式不用动。
//! 2. **文件类型图标齐全**。`file-text` / `file-spreadsheet` / `file-image` /
//!    `file-audio` / `file-video` / `file-code` / `file-archive` / `presentation`
//!    是同一支笔画出来的，不是我一个个凑的——凑的必然有的粗有的细。
//! 3. **14px 下还能认**。Lucide 的形状极简，Tabler 那种细节更多的在小尺寸下会糊。
//!
//! 渲染方式：内嵌 SVG 源码 → resvg 光栅化到目标像素 → 染成纯白 + 原 alpha →
//! 交给 egui 的 tint 上色。**颜色在渲染之后加**，所以同一张图能给任意颜色，
//! 缓存只需要按（图标, 像素尺寸）做键，不用按颜色。
//!
//! 缓存键里的像素尺寸是「物理像素」：这块屏 1.33 倍缩放，16 点位的图标实际
//! 要 22 像素，按逻辑尺寸缓存会糊。

use std::collections::HashMap;

use egui::{Color32, Context, Painter, Rect, TextureHandle, pos2};

/// 图标源码表。加图标就在这儿加一行，别去别处硬编码路径。
const SOURCES: &[(&str, &str)] = &[
    // —— 文件与目录 ——
    ("folder", include_str!("../assets/icons/folder.svg")),
    ("file-text", include_str!("../assets/icons/file-text.svg")),
    (
        "file-spreadsheet",
        include_str!("../assets/icons/file-spreadsheet.svg"),
    ),
    ("file-image", include_str!("../assets/icons/file-image.svg")),
    ("file-audio", include_str!("../assets/icons/file-audio.svg")),
    ("file-video", include_str!("../assets/icons/file-video.svg")),
    ("file-code", include_str!("../assets/icons/file-code.svg")),
    (
        "file-archive",
        include_str!("../assets/icons/file-archive.svg"),
    ),
    ("file", include_str!("../assets/icons/file.svg")),
    ("presentation", include_str!("../assets/icons/presentation.svg")),
    // —— 工具栏 ——
    ("undo-2", include_str!("../assets/icons/undo-2.svg")),
    ("copy", include_str!("../assets/icons/copy.svg")),
    ("scissors", include_str!("../assets/icons/scissors.svg")),
    (
        "clipboard-paste",
        include_str!("../assets/icons/clipboard-paste.svg"),
    ),
    ("trash-2", include_str!("../assets/icons/trash-2.svg")),
    ("folder-plus", include_str!("../assets/icons/folder-plus.svg")),
    ("terminal", include_str!("../assets/icons/terminal.svg")),
    ("link", include_str!("../assets/icons/link.svg")),
    ("lock", include_str!("../assets/icons/lock.svg")),
    ("refresh-cw", include_str!("../assets/icons/refresh-cw.svg")),
    ("layout-grid", include_str!("../assets/icons/layout-grid.svg")),
    ("list", include_str!("../assets/icons/list.svg")),
    ("search", include_str!("../assets/icons/search.svg")),
    ("eye", include_str!("../assets/icons/eye.svg")),
    ("x", include_str!("../assets/icons/x.svg")),
    ("activity", include_str!("../assets/icons/activity.svg")),
    (
        "chevrons-up-down",
        include_str!("../assets/icons/chevrons-up-down.svg"),
    ),
    ("clock", include_str!("../assets/icons/clock.svg")),
    // —— 布局：单栏 / 左右 / 左中右（田字用的是 grid，原本就有）——
    ("square", include_str!("../assets/icons/square.svg")),
    ("columns-2", include_str!("../assets/icons/columns-2.svg")),
    ("columns-3", include_str!("../assets/icons/columns-3.svg")),
    ("chevron-left", include_str!("../assets/icons/chevron-left.svg")),
    (
        "chevron-right",
        include_str!("../assets/icons/chevron-right.svg"),
    ),
    ("chevron-up", include_str!("../assets/icons/chevron-up.svg")),
    (
        "chevron-down",
        include_str!("../assets/icons/chevron-down.svg"),
    ),
];

/// 纹理缓存。键是（图标名, 物理像素边长）。
pub struct Icons {
    cache: HashMap<(&'static str, u32), TextureHandle>,
}

/// 图库里有没有这个图标。给测试用——图标名拼错时界面会静默画空白，
/// 那种坏法比 panic 难查得多。
#[cfg(test)]
pub fn has_icon(name: &str) -> bool {
    SOURCES.iter().any(|(n, _)| *n == name)
}

impl Icons {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
        }
    }

    fn texture(&mut self, ctx: &Context, name: &'static str, px: u32) -> Option<&TextureHandle> {
        if !self.cache.contains_key(&(name, px)) {
            let img = render(name, px)?;
            let tex = ctx.load_texture(
                format!("lucide/{name}/{px}"),
                img,
                egui::TextureOptions::LINEAR,
            );
            self.cache.insert((name, px), tex);
        }
        self.cache.get(&(name, px))
    }
}

impl Default for Icons {
    fn default() -> Self {
        Self::new()
    }
}

/// 在 `rect` 里画一个图标，用 `color` 上色。
///
/// 图标按 `rect` 的短边等比缩放并居中——Lucide 全是正方形视图框，
/// 给个长方形也不会变形。
pub fn paint(
    painter: &Painter,
    ctx: &Context,
    icons: &mut Icons,
    name: &'static str,
    rect: Rect,
    color: Color32,
) {
    let side = rect.width().min(rect.height());
    if side < 1.0 {
        return;
    }
    // 按**物理**像素光栅化（side × ppp 取整），再用**同一个物理尺寸**贴回去。
    //
    // 以前是：光栅化按 21 物理像素，贴图按 16 逻辑像素，
    // 最终又被映射到 21.33 物理像素——中间插值了一次，边缘发虚。
    // 尺寸越小，这 0.33 像素的误差占比越大，所以小图标看着最糊。
    //
    // 现在把两边钉在同一个整数物理像素格上：光栅化 px，显示正好 px，
    // 左上角也落到整数物理像素，避免整体偏半像素。
    let ppp = ctx.pixels_per_point();
    let px_f = (side * ppp).round().clamp(8.0, 256.0);
    let px = px_f as u32;
    let Some(tex) = icons.texture(ctx, name, px) else {
        return;
    };
    let id = tex.id();
    let side_phys = px_f / ppp; // 正好等于 px 个物理像素的逻辑长度
    let snap = |v: f32| (v * ppp).round() / ppp;
    let x0 = snap(rect.center().x - side_phys * 0.5);
    let y0 = snap(rect.center().y - side_phys * 0.5);
    let dst = Rect::from_min_size(pos2(x0, y0), egui::vec2(side_phys, side_phys));
    painter.image(
        id,
        dst,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        color,
    );
}

/// 24×24 图标按钮：hover 有底，图标居中。工具栏统一用它，不要混文字按钮。
/// 图标在按钮里的逻辑边长。
///
/// 24 的控件留 3 的边距 → 18 逻辑像素 → ×1.33 缩放 = **正好 24 物理像素**，
/// 也就是 Lucide 图标的原生绘制尺寸。小一号（16 逻辑 = 21 物理）时，
/// chevron 那种 2 单位线宽的斜线落不到整像素上，会退成 1px 实心 + 一圈灰。
///
/// 所有按钮图标都从这里取，不许各处自己写 shrink 数字——
/// 写散了就会出现「下拉比箭头小一号」这种问题。
const ICON_SIDE: f32 = 18.0;

pub fn button(
    ui: &mut egui::Ui,
    icons: &mut Icons,
    name: &'static str,
    enabled: bool,
    hint: &str,
) -> bool {
    button_resp(ui, icons, name, enabled, hint).1
}

/// 和 [`button`] 完全一样，但把 `Response` 也交回来。
///
/// 给「点了要弹菜单」的那类按钮用（地址栏右侧的分级下拉）。
/// 这类按钮以前是手画的，于是尺寸 18、图标 shrink 2.0、颜色 FAINT，
/// 和旁边 24 / shrink 4.0 / DIM 的箭头并排看着就不是一套，
/// 而且 14 逻辑像素 × 1.33 缩放 = 18.67 物理像素，光栅化后必出锯齿。
///
/// 要一致，就得走同一段代码——不是照着抄一遍数字。
pub fn button_resp(
    ui: &mut egui::Ui,
    icons: &mut Icons,
    name: &'static str,
    enabled: bool,
    hint: &str,
) -> (egui::Response, bool) {
    button_resp_sized(ui, icons, name, enabled, hint, 24.0)
}

/// 小一号的图标按钮。`side` 是控件边长（逻辑像素）。
///
/// 为什么需要它：终端标题行那一对（两窗 / 关闭）按 24 画出来太粗犷——
/// 那一行本来就矮，24 的按钮把「终端 / 路径」压得没地方，视觉重量也不对。
///
/// **图标按比例缩，热区不缩。** `side` 只决定画多大：
/// 点击热区固定外扩到 `min(24, side + 8)`，否则 14px 的按钮得瞄准着点。
/// 这两个数分开，才有「看着精致、点着不费劲」。
pub fn button_resp_sized(
    ui: &mut egui::Ui,
    icons: &mut Icons,
    name: &'static str,
    enabled: bool,
    hint: &str,
    side: f32,
) -> (egui::Response, bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    // 热区：至少 24 见方，居中套在可见区域外面
    let hit = egui::Rect::from_center_size(
        rect.center(),
        egui::vec2(24.0_f32.max(side + 8.0), 24.0_f32.max(side + 8.0)),
    );
    let resp = ui.interact(hit, ui.id().with(("iconbtn", name, rect.min.x as i32)), egui::Sense::click());
    let hot = enabled && resp.hovered();
    if hot {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(crate::theme::RADIUS_SM),
            crate::theme::HOVER,
        );
    }
    let color = if !enabled {
        Color32::from_rgb(0x55, 0x55, 0x55)
    } else if hot {
        crate::theme::TEXT
    } else {
        crate::theme::DIM
    };
    // ICON_SIDE 是在 24 见方的控件里定的，换尺寸时按比例跟着走
    let icon = ICON_SIDE * (side / 24.0);
    paint(
        ui.painter(),
        ui.ctx(),
        icons,
        name,
        rect.shrink((side - icon) * 0.5),
        color,
    );
    if enabled && !hint.is_empty() {
        resp.clone().on_hover_text(hint);
    }
    let clicked = enabled && resp.clicked();
    (resp, clicked)
}

/// 开关型图标按钮：选中 = hover 底 + field_border 描边。
pub fn toggle(
    ui: &mut egui::Ui,
    icons: &mut Icons,
    name: &'static str,
    selected: bool,
    hint: &str,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(
            rect,
            egui::CornerRadius::same(crate::theme::RADIUS_SM),
            crate::theme::HOVER,
        );
        p.rect_stroke(
            rect,
            egui::CornerRadius::same(crate::theme::RADIUS_SM),
            egui::Stroke::new(1.0, crate::theme::FIELD_BORDER),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        p.rect_filled(
            rect,
            egui::CornerRadius::same(crate::theme::RADIUS_SM),
            crate::theme::HOVER.gamma_multiply(0.6),
        );
    }
    let color = if selected || resp.hovered() {
        crate::theme::TEXT
    } else {
        crate::theme::DIM
    };
    paint(
        ui.painter(),
        ui.ctx(),
        icons,
        name,
        rect.shrink((rect.width() - ICON_SIDE) * 0.5),
        color,
    );
    if !hint.is_empty() {
        resp.clone().on_hover_text(hint);
    }
    resp.clicked()
}

/// 把一个图标渲染成「纯白 + 原 alpha」的位图。
///
/// 染白这一步是关键：Lucide 的颜色写的是 `currentColor`，usvg 会解析成黑色。
/// 若直接把黑图交给 egui 的 tint，乘法之后永远是黑的。所以这里丢掉颜色、
/// 只保留 alpha，再让 egui 按 tint 上色——同一张图就能有任意颜色。
fn render(name: &str, px: u32) -> Option<egui::ColorImage> {
    let src = SOURCES.iter().find(|(n, _)| *n == name)?.1;
    let tree = usvg::Tree::from_str(src, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    if !(longest > 0.0) {
        return None;
    }
    let scale = px as f32 / longest;
    let mut pm = resvg::tiny_skia::Pixmap::new(px, px)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pm.as_mut(),
    );

    // tiny-skia 给的是预乘 alpha。这里只需要 alpha 通道，
    // 颜色一律写成 255，交给 tint 去乘。
    let mut rgba = Vec::with_capacity((px * px * 4) as usize);
    for chunk in pm.data().chunks(4) {
        rgba.extend_from_slice(&[255, 255, 255, chunk[3]]);
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [px as usize, px as usize],
        &rgba,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个内嵌的 SVG 都必须能渲染出东西。
    /// 只断言「解析成功」不够——解析成功但画出来是全透明的图，
    /// 界面上就是一块空白，比报错更难发现。
    #[test]
    fn every_icon_renders_visible_pixels() {
        for (name, _) in SOURCES {
            let img = render(name, 32).unwrap_or_else(|| panic!("{name} 渲染失败"));
            assert_eq!(img.size, [32, 32], "{name} 尺寸不对");
            let visible = img.pixels.iter().filter(|p| p.a() > 8).count();
            assert!(visible > 10, "{name} 几乎是全透明的（只有 {visible} 个可见像素）");
        }
    }

    /// 界面里用到的每个图标名都必须在 SOURCES 里。
    ///
    /// 这条是被真事逼出来的：`chevron-down` 的 SVG 下载了、加了文件，
    /// 但忘了在 SOURCES 里登记，结果下拉箭头的按钮在界面上是一片空白——
    /// 不报错、不 panic，只是什么都没画。这种坏法只能靠清单对账。
    #[test]
    fn every_name_used_by_the_ui_exists() {
        // 与 main.rs 里的调用一一对应，加新图标时两边都要改
        const USED: &[&str] = &[
            "folder",
            "file-text",
            "file-spreadsheet",
            "file-image",
            "file-audio",
            "file-video",
            "file-code",
            "file-archive",
            "file",
            "presentation",
            "undo-2",
            "copy",
            "scissors",
            "clipboard-paste",
            "trash-2",
            "folder-plus",
            "terminal",
            "link",
            "lock",
            "refresh-cw",
            "layout-grid",
            "list",
            "search",
            "eye",
            "clock",
            "chevron-left",
            "chevron-right",
            "chevron-up",
            "chevron-down",
        ];
        for n in USED {
            assert!(has_icon(n), "{n} 不在 SOURCES 里——界面上会是一块空白");
        }
    }

    /// 图标必须是「白 + alpha」，一个彩色像素都不能有。
    ///
    /// 注意是**预乘**白色：egui 的 ColorImage 内部按预乘 alpha 存，
    /// 所以判据是 `r == g == b == a`，不是 `r == 255`。
    /// 混进任何其他颜色，tint 之后都会出现偏暗的边，且很难查到源头。
    #[test]
    fn rendered_icons_are_white() {
        let img = render("folder", 16).unwrap();
        for p in &img.pixels {
            assert_eq!(
                (p.r(), p.g(), p.b(), p.a()),
                (p.a(), p.a(), p.a(), p.a()),
                "渲染结果里混进了颜色（不是纯白+alpha）"
            );
        }
    }
}
