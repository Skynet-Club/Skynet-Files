#!/usr/bin/env bash
# 交叉编译 Windows 版并打包。
#
# 前提（只需做一次）：
#   sudo apt install mingw-w64
#   rustup target add x86_64-pc-windows-gnu
#
# 为什么用 -gnu 而不是 -msvc：msvc 需要 Windows SDK，在 Linux 上搞不定；
# gnu 只要 mingw-w64 链接器。代价是 exe 依赖 libgcc/libwinpthread 的静态副本
# （Rust 默认静态链接这两个，所以拷单个 exe 就行）。
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
cd "$here"

target="x86_64-pc-windows-gnu"
out="$here/dist/windows"
exe="target/$target/release/skynet-archive.exe"

echo "编译 $target …"
cargo build --release --target "$target" -p skynet-archive

[ -f "$exe" ] || {
    echo "没生成 exe：$exe" >&2
    exit 1
}

mkdir -p "$out"
cp "$exe" "$out/"
# 说明文档也一起带上，测试的人不用回来问
[ -f "$here/dist/windows/README-测试版.md" ] && cp "$here/dist/windows/README-测试版.md" "$out/README.md"

zip_name="skynet-archive-windows-v$(grep '^version' Cargo.toml | head -1 | cut -d'"' -f2).zip"
rm -f "$here/dist/$zip_name"
(cd "$out" && zip -q -r "$here/dist/$zip_name" .)

echo
echo "产物："
ls -lh "$here/dist/$zip_name" | awk '{print "  " $9 "  " $5}'
echo "  exe 大小：$(du -h "$out/skynet-archive.exe" | cut -f1)"
echo
echo "拷到 Windows 上解压，双击 skynet-archive.exe 即可。"
