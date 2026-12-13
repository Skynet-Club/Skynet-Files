#!/usr/bin/env bash
# 采集器自检：一条命令跑完，不需要你在旁边配合时机。
#
# 用法：
#     cd /home/skynet/skynet-archive
#     sudo scripts/collect-demo.sh
#
# 它做的事：
#   1. 起 skyarc-collect 盯住 / （FAN_MARK_MOUNT 只认挂载点，给普通目录
#      会「看起来在采集、其实什么都没收到」）
#   2. 用**你自己的身份**（不是 root）创建 / 读 / 改 / 删一个文件
#   3. 停采集器，打印结果，落一份到 /tmp/collect-demo.out
#
# 每一步都写 /tmp/collect-demo.log —— 包括失败退出前。
# 之前有一版失败时什么都不写，从外面看就是「跑了但没有任何结果」，
# 只能靠猜。诊断用的脚本必须自己留证据。
set -uo pipefail

LOG=/tmp/collect-demo.log
OUT=/tmp/collect-demo.out
RAW=/tmp/collect-demo.ndjson
ERR=/tmp/collect-demo.err

: > "$LOG" 2>/dev/null || true
say() { echo "$@" 2>&1 | tee -a "$LOG"; }
die() { say "!! $*"; say "!! 中止。把 $LOG 发给我。"; exit 1; }

# 版本戳：跑完一看日志就知道跑的是不是最新那版，
# 不用靠「输出里是 8s 还是 15s」去反推。
VER="v2-2026-10-26-文档目录"
say "== collect-demo $VER $(date '+%F %T') =="
say "uid=$(id -u) user=$(id -un) SUDO_USER=${SUDO_USER:-<空>}"

[ "$(id -u)" -eq 0 ] || die "要以 root 跑（fanotify 需要 CAP_SYS_ADMIN）。用法：sudo $0"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COLLECT="$ROOT/target/release/skyarc-collect"
say "ROOT=$ROOT"
say "COLLECT=$COLLECT"
[ -x "$COLLECT" ] || die "采集器没构建或不可执行：cargo build --release --bin skyarc-collect"

WHO="${SUDO_USER:-}"
if [ -z "$WHO" ] || [ "$WHO" = "root" ]; then
  die "没拿到普通用户名（SUDO_USER 为空）。必须用 sudo 调用，不要 su -c 或 root 直接跑"
fi
say "以 $WHO 的身份制造操作"

# 在「文档」目录里造文件，而且**不删**：
# 跑完你要能在界面里找到它们、点开看属性。放在 .cache 里等于看不见。
WORK="/home/$WHO/文档"
sudo -u "$WHO" mkdir -p "$WORK" || die "建不了工作目录 $WORK"

# 账本就写在界面认的那个位置：跑完打开天网档案就能看到记录。
# 采集器以 root 跑，这里写的文件属主是 root——最后要 chown 回去，
# 否则界面（以 $WHO 身份跑）读不了自己的账本。
LEDGER="/home/$WHO/.local/share/skynet-archive/ledger.ndjson"
LEDGER_DIR="$(dirname "$LEDGER")"
sudo -u "$WHO" mkdir -p "$LEDGER_DIR" || die "建不了账本目录 $LEDGER_DIR"
rm -f "$RAW" "$OUT" "$ERR"

# 8 秒而不是 15：FAN_ACCESS 是「每读一次报一条」，盯着 / 全盘跑，
# 时间越长事件越多。验证链路够用就行，不是采集久就好。
say "== 采集 8 秒，直接写账本：$LEDGER =="
"$COLLECT" / --seconds 8 --ledger "$LEDGER" > "$RAW" 2>"$ERR" &
CPID=$!

sleep 2
F="$WORK/demo-$(date +%s).txt"
sudo -u "$WHO" sh -c "echo hello > '$F'" || say "  写失败"
say "  创建 $F"
sleep 1
sudo -u "$WHO" sh -c "cat '$F' > /dev/null" || say "  读失败"
say "  读 $F"
sleep 1
sudo -u "$WHO" sh -c "echo more >> '$F'" || say "  追加失败"
say "  追加 $F"
sleep 1
# 不删这个文件：留着让你在界面里点开看「谁创建的」。
# 删掉的那种事件这一版采集不到（FAN_DELETE 要 FAN_REPORT_FID）。
say "  保留 $F（跑完去界面里点它）"

wait $CPID 2>/dev/null

# 账本是 root 写的，交还给调用者——界面用 $WHO 的身份读它
CHOWNED=0
if [ -f "$LEDGER" ]; then
  chown -R "$WHO" "$LEDGER_DIR" 2>/dev/null && CHOWNED=1
fi

N=$(wc -l < "$RAW" 2>/dev/null || echo 0)
say "== 收到 $N 条事件 =="
if [ -s "$ERR" ]; then
  say "== 采集器 stderr（前 5 行）=="
  head -5 "$ERR" | tee -a "$LOG"
fi

{
  echo "=== 采集器：skyarc-collect / 15s"
  echo "=== 操作者：$WHO"
  echo "=== 事件总数：$N"
  echo "=== 账本：$LEDGER"
  if [ -f "$LEDGER" ]; then
    echo "=== 账本行数：$(wc -l < "$LEDGER")（属主已交还给 $WHO：$CHOWNED）"
  else
    echo "=== 账本文件没有生成"
  fi
  echo
  echo "--- 账本前 3 行 ---"
  head -3 "$LEDGER" 2>/dev/null
  echo
  echo "--- stdout 前 20 条原始事件 ---"
  head -20 "$RAW" 2>/dev/null
} > "$OUT"

say "结果已存：$OUT"
say "日志：$LOG"
if [ "$N" -eq 0 ]; then
  say "!! 0 条事件——不是脚本的问题，是采集在这台机器/这个挂载点上没收到东西"
fi
