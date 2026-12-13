#!/usr/bin/env python3
"""漏采率：造已知数量的操作，看账本记到几成。

为什么这个数重要：没有它，「这个文件谁碰过」就是自我声明。
测出来 99% 和 70% 的产品是两个东西——前者可以说「谁碰过」，
后者只能说「有人碰过，可能」。

方法：每个动作做 N 遍，真值 = N，账本里的条数 = 记到的。
不做 strace（ptrace 会拖慢时序，反而测不准），而是用「数量已知」这个更硬的真值。
"""

import json
import os
import subprocess
import sys
import time

N = 100
D = "/home/skynet/项目/fidtest"
LEDGER = os.path.expanduser("~/.local/share/skynet-archive")
VOL = os.path.join(LEDGER, "ledger-%s.ndjson" % time.strftime("%Y-%m-%d"))


def count(before):
    """数这次测试目录里、本次运行产生的账本条目。"""
    seen = {}
    try:
        fh = open(VOL, encoding="utf-8", errors="ignore")
    except OSError:
        return {}
    for line in fh:
        try:
            d = json.loads(line)
        except Exception:
            continue
        b = d.get("body") or {}
        if b.get("kind") != "event":
            continue
        e = b["event"]
        p = e.get("path") or ""
        if not p.startswith(D):
            continue
        if before and e.get("at", {}).get("wall_ns", 0) <= before:
            continue
        seen[e["action"]] = seen.get(e["action"], 0) + 1
    fh.close()
    return seen


def now_ns():
    return time.time_ns()


def main():
    subprocess.run(["mkdir", "-p", D], check=True)
    for f in os.listdir(D):
        os.unlink(os.path.join(D, f))
    time.sleep(3)

    t0 = now_ns()

    # 1. 创建
    for i in range(N):
        open(os.path.join(D, "c%03d.txt" % i), "w").close()
    time.sleep(3)
    r = count(t0)
    print("创建   %3d 次  账本 create=%d  召回 %s"
          % (N, r.get("create", 0), pct(r.get("create", 0), N)))

    # 2. 写
    t1 = now_ns()
    for i in range(N):
        with open(os.path.join(D, "c%03d.txt" % i), "w") as f:
            f.write("x")
    time.sleep(3)
    r = count(t1)
    print("写入   %3d 次  账本 write =%d  召回 %s"
          % (N, r.get("write", 0), pct(r.get("write", 0), N)))

    # 3. 改名
    t2 = now_ns()
    for i in range(N):
        os.rename(os.path.join(D, "c%03d.txt" % i), os.path.join(D, "r%03d.txt" % i))
    time.sleep(3)
    r = count(t2)
    # 一次 rename 产生 moved_from + moved_to 两条，都记成 rename
    n = r.get("rename", 0)
    print("改名   %3d 次  账本 rename=%d  召回 %s（每次应出 2 条：原名 + 新名）"
          % (N, n, pct(n, N * 2)))

    # 4. 读
    t3 = now_ns()
    for i in range(N):
        with open(os.path.join(D, "r%03d.txt" % i)) as f:
            f.read()
    time.sleep(3)
    r = count(t3)
    print("读取   %3d 次  账本 open  =%d  召回 %s  （--open 没开，读取不记属预期）"
          % (N, r.get("open", 0), pct(r.get("open", 0), N)))

    # 5. 删除
    t4 = now_ns()
    for i in range(N):
        os.unlink(os.path.join(D, "r%03d.txt" % i))
    time.sleep(3)
    r = count(t4)
    print("删除   %3d 次  账本 unlink=%d  召回 %s"
          % (N, r.get("unlink", 0), pct(r.get("unlink", 0), N)))

    print()
    print("完整记录：", r)

    subprocess.run(["rmdir", D], check=False)


def pct(got, want):
    if want == 0:
        return "—"
    p = got / want * 100
    mark = "" if p >= 99 else ("  ← 漏" if p >= 90 else "  ← 明显漏")
    return "%.1f%%%s" % (p, mark)


if __name__ == "__main__":
    main()
