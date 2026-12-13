# 天网档案 · MCP 服务

让 AI agent 能问「这块磁盘上发生过什么」。**只读，一个写操作都没有。**

## 为什么只给「知情」，不给「操作」

Agent 已经会用 `bash`、`read_file`、`write_file` 动文件。给它一个「复制文件」的工具，它不会用——`cp` 更灵活。

它缺的是记忆：

| 它不知道 | 后果 |
|---|---|
| 这文件之前被谁改过、改了几次 | 覆盖掉别人的改动，还以为自己是第一个 |
| 这份内容别处还有副本 | 改了一处，另一处留着旧版本，从此不一致 |
| 这文件是我上次会话建的吗 | 重复创建，或者不敢动 |
| 搬之前目标有没有同名 | 撞了才知道 |

所以这三个工具全都是**回答问题**，不改状态。错了只是答案不对，不会毁数据。

## 六个工具

### `find_copies` — 这份内容还在哪儿

不靠名字，靠 **SHA-256 逐字节比对**。

```
/home/skynet/文档/xwechat_files/.../Emoticon/45/459279aa491c9fb482496b09ac4d6da5
    48.4 KB · 内容指纹 5f642fb05833f988

内容完全相同的有 1 处：
    /home/skynet/文档/xwechat_files/.../business/emoticon/Persist/45/459279aa491c9fb482496b09ac4d6da5

这些文件目前是一致的——改其中一处，其余几处就会变成旧的。
```

顺带列出**同名但内容不同**的，并明确标注：

> 可能是改过的版本，也可能只是重名，**不能证明有亲缘**

先按大小分组再算哈希：内容相同必然大小相同，所以只有大小相同的才值得读。这一条把要读的数据量砍掉 99%。

**实测**：11.5 万个文件、0.3 秒（只 stat，不读内容）。

跳过 `.git` / `node_modules` / `target` / `.cache` 这类工作现场——它们不是用户的「文件」。

### `find_versions` — 哪些是同一份的旧稿

不是完全相同，而是**内容有相当比例重合**。只处理文本文件（代码、Markdown、配置）。

做法是 n-gram（3 字节窗口）的 **bottom-k 取样**：把全文切成三元组、各算一个哈希、只留最小的 256 个。内存从「跟文件大小成正比」变成常数，一个 1 MB 的文档也不会爆。

用真实数据验证过——从 git 历史里取出 README 的 6 个版本，查当前版本：

```
100.0%  README-00   最新的那次提交        10.9 KB
 85.5%  README-01                        10.3 KB
 77.2%  README-02                        10.1 KB
 59.5%  README-03                         8.5 KB
 46.3%  README-04                         6.3 KB
 22.8%  README-05   最初那次              3.4 KB
 10.6%  无关文档.md   ← 不相干的基线噪音   4.4 KB
```

**单调递减**——越老的版本差越多，这正是它该有的样子。而完全不相干的文档落在 10% 附近，说明默认阈值 50% 是安全的。

但要说清：**相似度是估计值，不是血缘证明**。两个不相干的文件也可能用词相近（同一个人写的两份周报）。只有百分数很高（> 90%）且大小接近时，才比较可能是同一份文件的版本。

### `junk_scan` — agent 造过、很久没人碰的东西

盘一盘这类文件占了多少地方。只用两个**可观测事实**：谁建的（来自账本）、
多久没被碰过。

不猜内容和重要性——给的是**候选**，不是判决，删之前要人看一眼。

| 参数 | 说明 |
|---|---|
| `in` | 扫哪些目录，默认主目录 |
| `min_idle_days` | 至少多少天没被碰过，默认 30 |
| `min_bytes` | 小于多少字节不算，默认 1024 |
| `max_files` | 最多检查多少个文件，默认 200000 |

需要账本；没有采集器时无法判断。

### `preview_move` — 搬之前先问

**不需要账本。** 任何机器上都能用，哪怕从没跑过采集器。

```
将要搬 3 项到 /home/u/文档
其中 1 项有同名冲突（会另起名字，不覆盖），1 项不动

/home/u/下载/report.txt
    目标已有同名 report.txt（1.5 KB）
    不会覆盖，会写成：report (副本).txt
/home/u/下载/fresh.md
    直接搬成 /home/u/文档/fresh.md
/home/u/下载/nope.txt
    源不存在，跳过
```

agent 现在只能靠撞到冲突才知道有冲突。这个工具让它先问一句。

### `who_touched` — 一个文件的一生

```
创建：Hermes @ 10-26 16:01
改动次数：2
读取次数：1
涉及的程序：Hermes

最近的动作：
  10-26 16:01  Hermes  创建
  10-26 16:01  Hermes  写入
  10-26 16:01  Hermes  读取
```

没有记录时**不编**，直说「账本里没有，这只代表当时没人在记」。

### `recent_changes` — 我最近动过什么

新会话开始时最有用的一句：`recent_changes(actor: "hermes", since_hours: 168)`

同一个文件多条会合并成一条并标次数——agent 要的是「动过哪些」，不是「每一次动作」。50 行同一个文件会把列表淹没。

## 接入

编译产物在 `target/release/skyarc-mcp`，已软链到 `~/.local/bin/skyarc-mcp`。

MCP 走 stdio，一行一条 JSON-RPC。

**Claude Code**

```bash
claude mcp add skynet-archive -- /home/skynet/.local/bin/skyarc-mcp
```

**Hermes**

配置里加一个 stdio server：

```json
{
  "mcpServers": {
    "skynet-archive": {
      "command": "/home/skynet/.local/bin/skyarc-mcp",
      "args": []
    }
  }
}
```

**手工验证**（不需要任何 agent）

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"probe","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
| skyarc-mcp
```

## 账本在哪

和界面同一套约定，两边必须是同一本账：

1. `$SKYARC_LEDGER_DIR`（目录，推荐）
2. `$SKYARC_LEDGER`（旧用法，取它的父目录）
3. `$XDG_DATA_HOME/skynet-archive`
4. `~/.local/share/skynet-archive`

里面是 `ledger-YYYY-MM-DD.ndjson`，按天分卷。

某一卷坏了不影响别的卷：跳过它、留一句提示，不因为一天坏了就答「什么都没有」。

## 边界

- **只读。** 没有 `move_file` / `delete_file`。要做也得先 `preview` 再执行的两步式。
- **不保证完整。** 账本里没有 ≠ 没发生，只代表采集器当时没在跑。所有回答都该这么读。
- **不联网。** 整个进程没有任何网络代码。
