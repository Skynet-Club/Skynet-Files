# 图标来源

这些 SVG 来自 **Lucide**（<https://github.com/lucide-icons/lucide>），
ISC 许可，可商用、可修改、可再分发。

    Lucide   60k+ stars   24×24 视图框   描边 2   圆头圆角接头

## 为什么是这一套

1. **几何统一**：全部 24×24、描边 2、同一套圆头。缩到 16px 时线宽 1.33，
   和界面原先的 1.25 几乎一致，换过来版式不用动。
2. **文件类型图标齐全**：`file-text` / `file-spreadsheet` / `file-image` /
   `file-audio` / `file-video` / `file-code` / `file-archive` / `presentation`
   是同一支笔画出来的，不是一个个凑的。
3. **14px 下还能认**：形状极简。细节更多的套系（如 Tabler）在小尺寸会糊。
4. **MIT / ISC**：可以内嵌进二进制，不用带许可证文件到用户机器上。

## 怎么用

`crates/gui/src/svg_icons.rs` 里 `include_str!` 内嵌，运行时用 resvg 光栅化，
染成纯白 + 原 alpha 后交给 egui 的 tint 上色。**颜色在渲染之后加**，
所以同一张图能给任意颜色，缓存只需要按（图标名, 物理像素）做键。

## 加新图标

```bash
curl -sSf -o crates/gui/assets/icons/<name>.svg \
  https://cdn.jsdelivr.net/npm/lucide-static@latest/icons/<name>.svg
```

然后在 `svg_icons.rs` 的 `SOURCES` 表里加一行。测试
`every_icon_renders_visible_pixels` 会检查每个图标都能画出东西——
名字拼错时界面只会静默画空白，那种坏法比 panic 难查得多。

## 注意

SVG 里的颜色写的是 `currentColor`，usvg 会解析成黑色。直接渲染再 tint 会得到黑图，
所以 `render()` 里把 RGB 全置 255、只保留 alpha。改渲染逻辑时别把这步去掉。
