#!/usr/bin/env bash
# 采集器 vs 真值的第一次对账。
#
# 做法：临时挂一个 tmpfs（fanotify 的 FAN_MARK_MOUNT 只对整个挂载点生效），
# 让采集器盯住它，再在里面跑陷阱，最后拿事件跟 strace 夹具比。
#
# 为什么必须用 tmpfs 而不是普通目录：普通目录挂 mark 只盯目录自身、不含子文件，
# 会得到"采集器在跑但一条事件都收不到"的假象——这正是最容易骗过自己的那种错。
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COLLECT="$ROOT/target/debug/skyarc-collect"
TRAPS="$ROOT/target/debug/skyarchive-traps"
WATCH="$ROOT/target/watch"
OUT="$ROOT/target/events.ndjson"

mkdir -p "$WATCH"
if mountpoint -q "$WATCH"; then
  sudo umount "$WATCH" 2>/dev/null || true
fi
sudo mount -t tmpfs -o size=64m tmpfs "$WATCH" || { echo "挂 tmpfs 失败"; exit 1; }
trap 'sudo umount "$WATCH" 2>/dev/null || true' EXIT

# 挂载点默认归 root，交给当前用户，陷阱才能在里面写东西。
sudo chown "$(id -u):$(id -g)" "$WATCH"

: > "$OUT"
sudo "$COLLECT" "$WATCH" --seconds 10 > "$OUT" 2>"$ROOT/target/collect.log" &
CPID=$!
sleep 1.5   # 等 mark 挂上

"$TRAPS" all "$WATCH" > "$ROOT/target/traps-in-watch.txt" 2>&1
sleep 0.5
wait $CPID 2>/dev/null

echo "=== 采集日志"
cat "$ROOT/target/collect.log"
echo
echo "=== 事件总数 $(wc -l < "$OUT")"
echo
echo "=== 按动作统计"
python3 - "$OUT" <<'PY'
import json, sys, collections
rows = []
for line in open(sys.argv[1], encoding="utf-8"):
    line = line.strip()
    if not line:
        continue
    try:
        rows.append(json.loads(line))
    except json.JSONDecodeError:
        pass
print(f"解析到 {len(rows)} 条")
by_action = collections.Counter(r["action"] for r in rows)
for a, n in by_action.most_common():
    print(f"  {a:<12} {n}")

print()
print("=== 落在陷阱目标文件上的事件")
for name in ("payload.txt", "opened.txt", "hardlink.txt", "symlink.txt", "target.txt",
             "mapped.bin", "src.bin", "opath.txt", "forked.txt", "ns.txt"):
    hits = [r for r in rows if r.get("path") and r["path"].endswith(name)]
    if not hits:
        print(f"  {name:<14} 无事件")
        continue
    acts = collections.Counter(h["action"] for h in hits)
    who = sorted({(h["actor"].get("exe") or "?").split("/")[-1] for h in hits})
    print(f"  {name:<14} {dict(acts)}  执行者={who}")
PY

echo
echo "=== 逐条对账：陷阱自述 vs 采集器"
python3 - "$OUT" "$ROOT" <<'PY'
import json, sys, os, subprocess
out, root = sys.argv[1], sys.argv[2]
rows = [json.loads(l) for l in open(out, encoding="utf-8") if l.strip()]

def opens(name):
    return sum(1 for r in rows if r["action"] in ("open",) and r.get("path") and r["path"].endswith(name))

def muts(name):
    return sum(1 for r in rows if r["action"] in ("create", "write", "unlink", "rename")
               and r.get("path") and r["path"].endswith(name))

fail = 0
def check(label, got, ok, hint=""):
    global fail
    if ok:
        print(f"  通过  {label}  {got}")
    else:
        print(f"  不符  {label}  {got}  {hint}")
        fail = 1

# seq：三次 fs::read → 至少三次 open（fanotify 不认识 read 次数，只认识打开）
n = opens("payload.txt")
check("seq 打开次数 >= 3", n, n >= 3, "少了说明采集器漏了 open")

# openonly：打开但不读 → 有 open、没有写
n_open = opens("opened.txt")
n_mut = muts("opened.txt")
check("openonly 有 open 无改动", f"open={n_open} mut={n_mut}", n_open >= 1 and n_mut == 0)

# hard：路径不同、身份相同 —— 两条事件的 file key 必须一致
keys = {(r["key"]["volume"], r["key"]["id"]) for r in rows if r.get("path") and
        (r["path"].endswith("hardlink.txt") or r["path"].endswith("original.txt"))}
check("hard 两个路径归一为同一个身份", f"{len(keys)} 个 FileKey", len(keys) == 1)

# 每条事件都要带上下文三件套，缺一个就无法归属
bad = [r for r in rows if r["actor"].get("start_time") is None]
check("所有事件都带 start_time", len(bad), len(bad) == 0, "缺 start_time 就无法区分 pid 复用")

sys.exit(1 if fail else 0)
PY
rc=$?
if [ $rc -ne 0 ]; then
  echo
  echo "对账不通过。"
  exit 1
fi
echo
echo "对账通过。"
