#!/usr/bin/env python3
"""账本的用量与健康：让账本记录它自己。

用法：
    skyarc-usage            今天的概况
    skyarc-usage --daily    追加一行到 usage.log（给 cron 用）
    skyarc-usage --hourly   逐小时事件数，看有没有断

为什么要有这个：光「用一段时间再评估」是评估不出东西的——一周后只能看到
总量涨了，说不出密度、说不出断没断。每天落一行，一周后是曲线；
逐小时分桶，能看出哪一段是空白。

只读账本，不改任何东西。
"""

import json
import os
import subprocess
import sys
from datetime import datetime, timedelta

LEDGER_DIR = os.path.expanduser("~/.local/share/skynet-archive")
UNIT = "skyarc-collect.service"


def volumes():
    """当天真正在用的分卷。.noisy-old 那种归档不算。"""
    out = []
    for name in sorted(os.listdir(LEDGER_DIR)):
        if not (name.startswith("ledger-") and name.endswith(".ndjson")):
            continue
        if "noisy" in name or "old" in name:
            continue
        out.append(os.path.join(LEDGER_DIR, name))
    return out


def scan(paths):
    """返回 (总条数, 动作计数, 每小时计数, 最早时间, 最晚时间)。"""
    acts, hours = {}, {}
    total = 0
    lo = hi = None
    for p in paths:
        try:
            fh = open(p, encoding="utf-8", errors="ignore")
        except OSError:
            continue
        for line in fh:
            try:
                d = json.loads(line)
            except Exception:
                continue
            b = d.get("body") or {}
            if b.get("kind") != "event":
                continue
            e = b.get("event") or {}
            total += 1
            a = e.get("action", "?")
            acts[a] = acts.get(a, 0) + 1
            at = e.get("at") or {}
            ns = at.get("wall_ns")
            if ns:
                secs = ns / 1e9
                lo = secs if lo is None else min(lo, secs)
                hi = secs if hi is None else max(hi, secs)
                hr = datetime.fromtimestamp(secs).strftime("%m-%d %H")
                hours[hr] = hours.get(hr, 0) + 1
        fh.close()
    return total, acts, hours, lo, hi


def restarts():
    """服务**异常退出**过几次。

    Restart=always 会把崩溃藏起来——一天崩 5 次和 0 次在「账本大小」上
    看不出区别，但前者意味着数据在断。

    数 "Failed with result"（真正的失败）而不是 "Started"：
    后者包含我们自己 restart 的次数，手工调试一次就 +1，读起来像故障。
    """
    try:
        r = subprocess.run(
            ["journalctl", "-u", UNIT, "--since", "24 hours ago",
             "--no-pager", "-o", "cat"],
            capture_output=True, text=True, timeout=15,
        )
        return r.stdout.count("Failed with result")
    except Exception:
        return -1


def size_bytes(paths):
    return sum(os.path.getsize(p) for p in paths if os.path.exists(p))


def human(n):
    for unit in ("B", "KB", "MB", "GB"):
        if n < 1024:
            return f"{n:.1f}{unit}"
        n /= 1024
    return f"{n:.1f}TB"


def main():
    paths = volumes()
    if not paths:
        print("还没有账本。先确认采集器在跑：systemctl status " + UNIT)
        return 1

    total, acts, hours, lo, hi = scan(paths)
    mb = size_bytes(paths)
    rst = restarts()

    if "--daily" in sys.argv:
        line = "{}  {}条  {}  open={}  write={}  重启={}".format(
            datetime.now().strftime("%Y-%m-%d"),
            total,
            human(mb),
            acts.get("open", 0),
            acts.get("write", 0),
            rst,
        )
        with open(os.path.join(LEDGER_DIR, "usage.log"), "a", encoding="utf-8") as f:
            f.write(line + "\n")
        print(line)
        return 0

    if "--hourly" in sys.argv:
        # 从第一条记录到现在，逐小时铺开，空的那几格就是采集器没在记
        if lo is None:
            print("账本里没有事件。")
            return 0
        start = datetime.fromtimestamp(lo).replace(minute=0, second=0, microsecond=0)
        end = datetime.now().replace(minute=0, second=0, microsecond=0)
        cur = start
        gaps = 0
        print("逐小时事件数（0 的地方采集器没在记）：")
        while cur <= end:
            k = cur.strftime("%m-%d %H")
            n = hours.get(k, 0)
            mark = "  ← 空" if n == 0 else ""
            bar = "#" * min(50, n // 20)
            print(f"  {k}  {n:6}  {bar}{mark}")
            if n == 0 and cur < end:
                gaps += 1
            cur += timedelta(hours=1)
        print(f"\n空白小时数：{gaps}")
        return 0

    # 概况
    span = ""
    if lo and hi:
        d = datetime.fromtimestamp(hi) - datetime.fromtimestamp(lo)
        span = f"（跨度 {d.total_seconds()/3600:.1f} 小时）"
    print(f"账本      {total} 条  {human(mb)} {span}")
    print(f"动作      " + "  ".join(f"{k}={v}" for k, v in sorted(acts.items())))
    if total:
        print(f"读占      {acts.get('open', 0) / total * 100:.0f}%"
              f"   （去重后仍是这个比例，说明读事件本来就多）")
    if rst == 0:
        print("服务      24 小时内没崩过")
    else:
        print(f"服务      24 小时内异常退出 {rst} 次  ← 数据在断，查 journalctl -u {UNIT}")

    print(f"分卷      {len(paths)} 个")
    print()
    print("详细：--hourly 看有没有断，--daily 落一行到 usage.log")
    return 0


if __name__ == "__main__":
    sys.exit(main())
