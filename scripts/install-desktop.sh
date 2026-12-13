#!/usr/bin/env bash
# 把「天网档案」装进应用菜单 / Dock / 托盘。
#
# 为什么必须有这一步：GNOME 的 Dock 和顶栏靠 app_id（Wayland）或 WM_CLASS（X11）
# 去 ~/.local/share/applications 里找同名 .desktop，再按里面的 Icon= 去 hicolor 里
# 找图标。二进制里嵌了图标也不够——那只够窗口自己画标题栏。
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
app_id="skynet-archive"
name="天网档案"
icon_src="$here/crates/gui/assets/icon.svg"
apps="$HOME/.local/share/applications"
icons="$HOME/.local/share/icons/hicolor"

command -v rsvg-convert >/dev/null || {
    echo "缺 rsvg-convert：sudo apt install librsvg2-bin" >&2
    exit 1
}
[ -f "$icon_src" ] || {
    echo "缺图标源：$icon_src" >&2
    exit 1
}

# 每个尺寸都放一份，别只放 128：
#   16/24  列表视图、顶栏
#   32/48  Dock
#   128    应用概览
#   256    高分屏 Dock
for s in 16 24 32 48 64 128 256; do
    dir="$icons/${s}x${s}/apps"
    mkdir -p "$dir"
    rsvg-convert -w "$s" -h "$s" "$icon_src" -o "$dir/$app_id.png"
done

# Exec 优先用 release；没编 release 就退回 debug，别装一个点不开的菜单项
bin="$here/target/release/skynet-archive"
[ -x "$bin" ] || bin="$here/target/debug/skynet-archive"
[ -x "$bin" ] || {
    echo "还没编译：先在 $here 跑 cargo build --release" >&2
    exit 1
}

mkdir -p "$apps"
cat >"$apps/$app_id.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=$name
Name[en]=Skynet Archive
GenericName=文件管理
Comment=这台机器上的文件被谁动过：谁读过、谁改过，每一条都能被独立复算。
Exec=$bin
Icon=$app_id
Terminal=false
Categories=System;FileTools;
Keywords=file;ledger;archive;forensics;文件;账本;档案;天网;skynet;
StartupNotify=true
StartupWMClass=$app_id
EOF

# 缓存不刷，改完图标要注销重进才变——这一步不能省
gtk-update-icon-cache -f -t "$icons" >/dev/null 2>&1 || true
update-desktop-database "$apps" >/dev/null 2>&1 || true

echo "已安装：$apps/$app_id.desktop"
echo "图标：$icons/{16,24,32,48,64,128,256}x*/apps/$app_id.png"
echo "Exec：$bin"
