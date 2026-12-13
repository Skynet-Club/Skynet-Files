# 按内容看文件（命令行）

三条命令，和 MCP 那三个工具是**同一份实现**（`skyarchive-scan`）。

为什么强调同一份：如果命令行和 MCP 各写一遍，同一个问题会给出两个答案。
这个产品全部的信用都建立在「答案是可复算的」上面，两套实现等于两个真相。

## `skyarc copies <文件>` — 这份内容还在哪儿

不看名字，看 SHA-256。

```console
$ skyarc copies ~/文档/xwechat_files/.../45/459279aa491c...
/home/skynet/文档/.../45/459279aa491c...  48.4 KB  指纹 5f642fb05833f988
  逐字节相同的 1 处：
    /home/skynet/文档/.../business/emoticon/Persist/45/459279aa491c...
  检查 1636 个文件
```

```console
$ skyarc copies <文件> --plain | xargs -d '\n' rm
```

`--plain` 只输出路径，一行一个。想批量处理的时候，用户要的是干净的列表，
不是一段带缩进的说明文字。

**先按大小分组再算哈希**：内容相同必然大小相同，只有大小相同的才值得读。
这一条把要读的数据量砍掉 99%。

## `skyarc versions <文件>` — 哪些是同一份的旧稿

内容重合但不是同一份（改过一版、从模板抄的）。

```console
$ skyarc versions ~/项目/方案.md --in ~/项目 --min-similarity 0.5
方案.md  12.1 KB  取样 256 个特征
  内容相似（≥ 50%）：
    73.0%  /home/skynet/项目/方案-v2.md  11.4 KB
  注意：相似度是估计值，不是血缘证明
```

3 字节窗口切 n-gram，各算一个哈希，只留最小的 256 个（bottom-k 取样）。
内存是常数，1 MB 的文档也不会爆。

**这是估计，不是证明。** 两个不相干的文件也可能用词相近
（同一个人写的两份周报）。只有 > 90% 且大小接近，才比较可能是版本关系。

## `skyarc junk` — agent 造过、很久没人碰的东西

```console
$ skyarc junk --idle-days 30
agent 造的、30 天以上没碰过：7 个，共 184.2 MB
   88.1 MB  /home/skynet/项目/archive/dump.json  建于 61 天前，45 天没动
    2.1 MB  /home/skynet/项目/tmp/report.md      建于 40 天前，40 天没动
  检查 115534 个文件，114903 个账本里没有记录（不参与判断）
  这些是候选，不是判决：账本只说明谁建的、多久没动，不说明还有没有用
```

只用两个**可观测**事实：谁建的（账本）、多久没被碰过（mtime 与账本事件）。
不猜内容、不猜重要性——猜错一次，用户就会永久关掉这个功能。

「账本里没有记录」的计数要显示出来：那些文件不是垃圾，只是**没有依据去判断**。
把「没记录」和「不是垃圾」混为一谈，是这个功能最容易犯的错。

## 共同选项

```
--in a:b:c         在哪些目录里找（冒号分隔，可重复）
--plain            只输出路径，一行一个
--max-files N      最多检查多少个文件
--min-similarity   仅 versions，默认 0.5
--idle-days N      仅 junk，默认 30
--min-bytes N      仅 junk，默认 1024
--ledger <目录>    账本目录（默认 ~/.local/share/skynet-archive）
```

## 跳过的目录

`.git` `node_modules` `target` `.cache` `__pycache__` `.venv` `.cargo` `.rustup`
`.npm` `.gradle` `.m2` `.tox` `Trash` `snap` `.thumbnails`

这些不是用户的「文件」，是机器的工作现场。算进来一次查询要跑几分钟，
答案里还全是噪音。

## 不跟随符号链接

跟了会掉进环，同一个文件还会被算两次。
