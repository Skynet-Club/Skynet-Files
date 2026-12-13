#!/usr/bin/env bash
# 启动天网档案界面。
#
# 存在的理由：从非图形上下文（ssh、systemd、我的工具会话）启动时，
# DISPLAY 和 WAYLAND_DISPLAY 往往是空的，程序会直接报
# "neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set" 然后退出。
# 你自己在桌面终端里跑不需要这个脚本，但从别处跑就需要它把环境补齐。
#
# 用法：
#   scripts/run-gui.sh                       # 用默认账本
#   SKYARC_LEDGER=/path/ledger.ndjson scripts/run-gui.sh
#   SKYARC_START=/some/dir scripts/run-gui.sh
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# 默认用 release。
#
# 这里曾经默认 debug，结果是：改完代码只编 release（或者只编 debug），
# 截图验证的和用户实际启动的不是同一个二进制——「你说做好了，我看不到」
# 查了半天才知道是两个程序。默认值和用户实际入口必须是同一个东西。
#
# 需要 debug 就显式给：SKYARC_BIN=target/debug/skynet-archive
BIN="${SKYARC_BIN:-$ROOT/target/release/skynet-archive}"

if [ ! -x "$BIN" ]; then
  echo "还没构建：cd $ROOT && cargo build -p skynet-archive" >&2
  exit 1
fi

# 补图形环境：优先 Wayland，其次 X11。
if [ -z "${XDG_RUNTIME_DIR:-}" ]; then
  export XDG_RUNTIME_DIR="/run/user/$(id -u)"
fi
# 有 wayland socket 就用它：原生 Wayland 窗口在这个桌面上比 XWayland 稳
# （XWayland 窗口用外部工具抓屏是全黑，排查起来白费时间）。
if [ -z "${WAYLAND_DISPLAY:-}" ] && [ -S "$XDG_RUNTIME_DIR/wayland-0" ]; then
  export WAYLAND_DISPLAY=wayland-0
fi
if [ -z "${WAYLAND_DISPLAY:-}" ] && [ -z "${DISPLAY:-}" ] && [ -S "/tmp/.X11-unix/X0" ]; then
  export DISPLAY=:0
fi

echo "图形环境：WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-无} DISPLAY=${DISPLAY:-无}" >&2
exec "$BIN" "$@"
