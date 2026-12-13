#!/usr/bin/env bash
# 从真实 strace 输出抄夹具。
#
# 铁律：解析器的测试夹具必须从真实输出里抄，不能凭记忆手写。
# 手写的夹具测的是「我猜的内核行为」跟「我写的解析器」自洽，两边一起错就全绿。
#
# 产物：
#   fixtures/<trap>.strace   原始 strace 输出（标准答案，不许改）
#   fixtures/summary.tsv     每个陷阱的关键计数，供人工核
#
# 两条口径上的讲究，都是被实测逼出来的：
#
# 1. `-e trace=` 必须显式列出 mmap 和 sendfile：`%file` 不含这两个。
#    第一次跑时 mmap/sendfile 数出来是 0，看着像陷阱没执行，实际是没追踪。
#
# 2. 对账要**按目标文件过滤**，不能数整个进程的 read。进程启动本身就在读：
#    加载依赖库、读 locale、读 /proc——seq 陷阱只读 3 次，全进程却是 11 次。
#    产品的采集器最终也是按 FileKey 归属的，对账口径必须跟产品一致，
#    否则等于用两把不同的尺子量同一件事。
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${BIN:-$ROOT/target/debug/skyarchive-traps}"
WORK="${WORK:-$ROOT/target/fixture-work}"
FIX="$ROOT/fixtures"

TRAPS=(seq mmap sendfile iouring fork nested hard soft openonly opath)

mkdir -p "$FIX" "$WORK"
echo "夹具目录 $FIX"

printf '%-10s %6s %6s %6s %8s\n' 陷阱 open read write 事件行 > "$FIX/summary.tsv"

for t in "${TRAPS[@]}"; do
  rm -rf "$WORK/trap-$t"
  # -y 让 fd 后面带上路径，这是「能按目标文件过滤」的前提。
  strace -f -qq -y -o "$FIX/$t.strace" \
    -e trace=%file,read,write,pread64,mmap,sendfile,io_uring_setup,io_uring_enter \
    "$BIN" "$t" "$WORK" >/dev/null 2>&1 || true

  opens=$(grep -c  -E '(openat|open)\(' "$FIX/$t.strace" 2>/dev/null || true)
  reads=$(grep -c  -E '(^|[^a-z_])read\(' "$FIX/$t.strace" 2>/dev/null || true)
  writes=$(grep -c -E '(^|[^a-z_])write\(' "$FIX/$t.strace" 2>/dev/null || true)
  lines=$(wc -l < "$FIX/$t.strace" 2>/dev/null || echo 0)

  printf '%-10s %6s %6s %6s %8s\n' "$t" "$opens" "$reads" "$writes" "$lines" >> "$FIX/summary.tsv"
done

echo
cat "$FIX/summary.tsv"

# —— 对账：陷阱自述的事实，必须能在 strace 里按目标文件数出来 ——
echo
echo "对账（只数落在目标文件上的调用，与产品口径一致）："
fail=0

# count_on <strace 名> <系统调用正则> <目标文件名片段>
count_on() {
  grep -E "$2" "$FIX/$1.strace" 2>/dev/null | grep -cF "$3" || true
}

check() {
  local name="$1" got="$2" want="$3" what="$4"
  if [ "$got" = "$want" ]; then
    echo "  通过  $name  $what = $got"
  else
    echo "  不符  $name  $what = $got（期望 $want）"
    fail=1
  fi
}

# seq 期望 6 而不是 3：fs::read 每读一次文件会多发一次 EOF 探测（读返回 0），
# 所以「3 次读文件」= 6 次 read 系统调用。夹具里就是这么记的，注释写清来源，
# 不是凭印象填的期望值。
check seq      "$(count_on seq      '(^|[^a-z_])read\('      payload.txt)"   6 "读次数（3 次 fs_read + 3 次 EOF 探测）"
check openonly "$(count_on openonly '(^|[^a-z_])read\('      opened.txt)"    0 "读次数（应恰好 0）"
check sendfile "$(count_on sendfile 'sendfile\('             src.bin)"       1 "sendfile 调用"
check mmap     "$(count_on mmap     'mmap\('                 mapped.bin)"    1 "mmap 调用"
check hard     "$(count_on hard     '(^|[^a-z_])read\('      hardlink.txt)"  2 "经硬链接读（1 次 fs_read + 1 次 EOF 探测）"

if [ "$fail" -ne 0 ]; then
  echo "对账不通过：夹具与陷阱自述不一致，先别往下做采集器。"
  exit 1
fi
echo "对账通过。"
