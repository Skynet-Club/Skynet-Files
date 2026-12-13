//! `skyarc-mcp` —— 天网档案的 MCP 服务。
//!
//! 给 agent 用的那一面。**只读**，一个写操作都没有。
//!
//! ## 为什么只给「知情」不给「操作」
//!
//! agent 已经会用 bash、read_file、write_file 动文件了，它不缺操作能力——
//! 给它一个「复制文件」的封装工具，它不会用，因为 `cp` 更灵活。
//!
//! 它真正缺的是记忆：这个文件之前被谁改过？别处还有没有同一份？
//! 我上次会话动过它吗？这次改会不会覆盖掉别人的？
//!
//! 而且只读有个好处：工具可以随便调，错了只是答案不对，不会毁数据。
//!
//! ## 协议
//!
//! MCP = JSON-RPC 2.0 over stdio，一行一条。不需要任何 SDK：
//! `initialize` → `tools/list` → `tools/call`，三个方法就够跑起来。
//!
//! 用 stdin/stdout 而不是 HTTP：agent 拉起这个进程、说话、等回答，
//! 进程死了就是死了，没有端口、没有守护、没有鉴权问题。

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use skyarchive::Action;
use skyarchive_ledger::Body;

const PROTOCOL: &str = "2024-11-05";

fn main() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                // 解析不了也要回一条错误：静默丢弃会让对端一直等
                let _ = writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc":"2.0","id":null,
                           "error":{"code":-32700,"message":format!("解析失败：{e}")}})
                );
                let _ = out.flush();
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");

        // 通知（没有 id）不需要回复
        let Some(id) = id else { continue };

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": PROTOCOL,
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "skynet-archive",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tools() }
            }),
            "tools/call" => {
                let name = req
                    .pointer("/params/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let args = req
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match call(name, &args) {
                    Ok(text) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [ { "type": "text", "text": text } ] }
                    }),
                    // 工具本身出错要放在 result 里带 isError，
                    // 而不是 JSON-RPC 的 error——后者是协议层故障，
                    // agent 会当成「服务坏了」而不是「这个文件查不到」。
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "isError": true,
                            "content": [ { "type": "text", "text": e } ]
                        }
                    }),
                }
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("不支持的方法：{other}") }
            }),
        };

        let _ = writeln!(out, "{resp}");
        let _ = out.flush();
    }
}

/// 工具清单。
///
/// 描述要写清「什么时候该用我」，因为 agent 是靠这句话决定要不要调的。
/// 写得含糊，它要么不用，要么在不该用的时候用。
fn tools() -> Value {
    json!([
        {
            "name": "who_touched",
            "description": "查一个文件/目录在账本里的历史：谁创建的、被谁改过几次、被读过几次。\
                            在覆盖或删除别人可能动过的文件之前，先用它确认一下。\
                            没有记录不代表没人动过——只代表采集器当时没在跑。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "绝对路径" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "recent_changes",
            "description": "查最近一段时间内的文件改动，可以只查某个 agent 干的。\
                            典型用法：新会话开始时问「我上次动过哪些文件」，避免重复劳动或覆盖。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since_hours": { "type": "number", "description": "往前追溯多少小时，默认 24" },
                    "actor": { "type": "string", "description": "只列这个 actor（如 hermes、claude）碰过的" },
                    "under": { "type": "string", "description": "只看这个目录下的" },
                    "limit": { "type": "number", "description": "最多返回几条，默认 50" }
                }
            }
        },
        {
            "name": "find_copies",
            "description": "找同一份内容还存在于哪些位置（逐字节相同，靠 SHA-256 比对，不是看名字）。\
                            顺带列出「同名但内容不同」的文件——它们很可能是同一个文件的旧版本或改过的版本。\
                            回答「我改了这一处，别处是不是还留着旧的」。\
                            需要读文件内容，大目录会慢，用 max_files 限制规模。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "要查的文件绝对路径" },
                    "in": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "在哪些目录里找，默认主目录"
                    },
                    "max_files": {
                        "type": "number",
                        "description": "最多检查多少个文件，默认 200000"
                    }
                },
                "required": ["path"]
            }
        },
        {
            "name": "find_versions",
            "description": "找「像是从这份文件改出来的」其他文件——不是完全相同，而是内容有相当比例重合。\
                            回答「这个报告有几版、哪个是旧稿」「这份代码是不是从那个模板抄来的」。\
                            只处理文本文件（代码、Markdown、配置、纯文本）；\
                            给的是相似度估计，不是血缘证明——两个无关文件也可能用词相近。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "要查的文件绝对路径" },
                    "in": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "在哪些目录里找，默认文件所在目录"
                    },
                    "min_similarity": {
                        "type": "number",
                        "description": "相似度下限 0~1，默认 0.5"
                    },
                    "max_files": { "type": "number", "description": "最多检查多少个文件，默认 20000" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "junk_scan",
            "description": "盘一盘「agent 造的、很久没人碰过」的文件占了多少地方。\
                            只用两个可观测事实：谁建的（来自账本）、多久没被碰过。\
                            不猜内容和重要性——给的是**候选**，不是判决，删之前要人看一眼。\
                            需要账本；没有采集器时无法判断。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "in": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "扫哪些目录，默认主目录"
                    },
                    "min_idle_days": { "type": "number", "description": "至少多少天没被碰过，默认 30" },
                    "min_bytes": { "type": "number", "description": "小于多少字节不算，默认 1024" },
                    "max_files": { "type": "number", "description": "最多检查多少个文件，默认 200000" }
                }
            }
        },
        {
            "name": "preview_move",
            "description": "把一批文件搬到目标目录之前，先问会发生什么：有没有同名冲突、\
                            会不会生成「副本」、源和目标是否同一目录。不改动任何东西。\
                            这个工具不需要账本，任何机器上都能用。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sources": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "要搬的文件绝对路径列表"
                    },
                    "dest": { "type": "string", "description": "目标目录绝对路径" }
                },
                "required": ["sources", "dest"]
            }
        }
    ])
}

fn call(name: &str, args: &Value) -> Result<String, String> {
    match name {
        "who_touched" => who_touched(args),
        "recent_changes" => recent_changes(args),
        "find_copies" => find_copies(args),
        "find_versions" => find_versions(args),
        "junk_scan" => junk_scan(args),
        "preview_move" => preview_move(args),
        other => Err(format!("没有这个工具：{other}")),
    }
}

// ——————————————————————— 账本 ———————————————————————

/// 账本目录。和界面用同一套约定，两边的路径必须一致，
/// 否则 agent 问的和人看到的是两本账。
fn ledger_dir() -> PathBuf {
    if let Ok(p) = std::env::var("SKYARC_LEDGER_DIR") {
        return PathBuf::from(p);
    }
    if let Ok(p) = std::env::var("SKYARC_LEDGER") {
        let p = PathBuf::from(p);
        return p.parent().map(Path::to_path_buf).unwrap_or(p);
    }
    #[cfg(windows)]
    {
        if let Ok(d) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(d).join("skynet-archive");
        }
    }
    if let Ok(d) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(d).join("skynet-archive");
    }
    if let Some(h) = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
    {
        return PathBuf::from(h).join(".local/share/skynet-archive");
    }
    PathBuf::from("skynet-archive")
}

/// 所有分卷，按日期升序。读不到就是空——「没有账本」不是错误。
fn volumes() -> Vec<PathBuf> {
    let dir = ledger_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("ledger") && n.ends_with(".ndjson"))
                .unwrap_or(false)
        })
        .collect();
    v.sort();
    v
}

/// 读全部事件。某一卷坏了就跳过它并在结果里留一句提示，
/// 不因为一天坏了就答「什么都没有」。
fn all_events() -> (Vec<(String, skyarchive::Observed)>, Vec<String>) {
    let mut evs = Vec::new();
    let mut warn = Vec::new();
    for v in volumes() {
        match skyarchive_ledger::read_all(&v) {
            Ok(recs) => {
                for r in recs {
                    if let Body::Event { event } = r.body {
                        evs.push((r.hash, *event));
                    }
                }
            }
            Err(e) => warn.push(format!("跳过 {}：{e}", v.display())),
        }
    }
    (evs, warn)
}

// ——————————————————————— 三个工具 ———————————————————————

fn str_arg(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("缺少参数 {key}"))
}

fn who_touched(args: &Value) -> Result<String, String> {
    let path = str_arg(args, "path")?;
    let (evs, warn) = all_events();
    if evs.is_empty() {
        return Ok(format!(
            "账本里还没有任何记录（采集器没在跑过）。\n\
             所以无法回答「{}」的历史。\n\
             这不代表没人动过它——只代表当时没有人在记。",
            path
        ));
    }

    let hits: Vec<&skyarchive::Observed> = evs
        .iter()
        .filter(|(_, e)| e.path.as_deref() == Some(path.as_str()))
        .map(|(_, e)| e)
        .collect();

    if hits.is_empty() {
        let mut s = format!("账本里没有 {} 的记录。", path);
        if !warn.is_empty() {
            s.push_str(&format!("\n（注意：{}）", warn.join("；")));
        }
        return Ok(s);
    }

    let mut created: Option<&skyarchive::Observed> = None;
    let mut writes = 0;
    let mut reads = 0;
    let mut actors: Vec<String> = Vec::new();

    for e in &hits {
        if created.is_none() && matches!(e.action, Action::Create) {
            created = Some(e);
        }
        match e.action {
            Action::Write | Action::Create => writes += 1,
            Action::Read => reads += 1,
            _ => {}
        }
        let who = actor_name(e);
        if !actors.contains(&who) {
            actors.push(who);
        }
    }

    let mut s = String::new();
    if let Some(c) = created {
        s.push_str(&format!(
            "创建：{} @ {}\n",
            actor_name(c),
            fmt_time(&c.at)
        ));
    } else {
        s.push_str("创建：账本里没有 Create 事件（可能记录开始之前就存在了）\n");
    }
    s.push_str(&format!("改动次数：{writes}\n读取次数：{reads}\n"));
    s.push_str(&format!("涉及的程序：{}\n", actors.join("、")));

    // 最近 5 条，倒序
    s.push_str("\n最近的动作：\n");
    let mut tail: Vec<&&skyarchive::Observed> = hits.iter().rev().take(5).collect();
    tail.reverse();
    for e in tail {
        s.push_str(&format!(
            "  {}  {}  {}\n",
            fmt_time(&e.at),
            actor_name(e),
            action_name(e.action)
        ));
    }
    if !warn.is_empty() {
        s.push_str(&format!("\n（{}）", warn.join("；")));
    }
    Ok(s)
}

fn recent_changes(args: &Value) -> Result<String, String> {
    let hours = args
        .get("since_hours")
        .and_then(|v| v.as_f64())
        .unwrap_or(24.0);
    let actor_filter = args.get("actor").and_then(|v| v.as_str());
    let under = args.get("under").and_then(|v| v.as_str());
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;

    let (evs, warn) = all_events();
    if evs.is_empty() {
        return Ok("账本里还没有任何记录（采集器没在跑过）。".into());
    }

    let cutoff = now_unix() - (hours * 3600.0) as i64;

    let mut rows: Vec<(String, String)> = Vec::new();
    for (_, e) in &evs {
        if !matches!(e.action, Action::Write | Action::Create) {
            continue; // 只列「改了东西」，读不改状态
        }
        let who = actor_name(e);
        if let Some(f) = actor_filter {
            if !who.to_ascii_lowercase().contains(&f.to_ascii_lowercase()) {
                continue;
            }
        }
        let Some(p) = &e.path else { continue };
        if let Some(u) = under {
            if !Path::new(p).starts_with(u) {
                continue;
            }
        }
        if e.at.wall_ns / 1_000_000_000 < cutoff {
            continue;
        }
        rows.push((p.clone(), format!("{}  {}  {}", fmt_time(&e.at), who, action_name(e.action))));
    }

    if rows.is_empty() {
        return Ok(format!("最近 {hours:.0} 小时没有符合条件（采集器可能在跑但没记录到改动）。"));
    }

    // 同一个文件多条就合并成一条，标上次数——agent 要的是「动过哪些」，
    // 不是「每一次动作」。50 条同一个文件的行会把列表淹没。
    let mut merged: Vec<(String, usize, String)> = Vec::new();
    for (path, desc) in rows {
        if let Some(slot) = merged.iter_mut().find(|m| m.0 == path) {
            slot.1 += 1;
            slot.2 = desc; // 最新的描述
        } else {
            merged.push((path, 1, desc));
        }
    }
    merged.sort_by(|a, b| b.2.cmp(&a.2));
    let total = merged.len();

    let mut s = format!("最近 {hours:.0} 小时有改动的文件：{total} 个\n\n");
    for (p, n, desc) in merged.iter().take(limit) {
        if *n > 1 {
            s.push_str(&format!("{p}\n    {desc}  …共 {n} 次\n"));
        } else {
            s.push_str(&format!("{p}\n    {desc}\n"));
        }
    }
    if total > limit {
        s.push_str(&format!("\n（还有 {} 个没列出来）", total - limit));
    }
    if !warn.is_empty() {
        s.push_str(&format!("\n（{}）", warn.join("；")));
    }
    Ok(s)
}

// ——————————————————————— 副本与旧稿 ———————————————————————
//
// 扫描逻辑在 skyarchive-scan 里，命令行和这里用同一份实现。
// 各写一遍的话，同一个问题会给出两个答案——而这个产品全部的信用
// 都建立在「答案是可复算的」上面。

fn default_roots() -> Vec<PathBuf> {
    std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
        .map(|h| vec![PathBuf::from(h)])
        .unwrap_or_default()
}

fn arg_roots(args: &Value, fallback: &Path) -> Vec<PathBuf> {
    args.get("in")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).map(PathBuf::from).collect())
        .unwrap_or_else(|| vec![fallback.to_path_buf()])
}

fn find_copies(args: &Value) -> Result<String, String> {
    let target = PathBuf::from(str_arg(args, "path")?);
    if !target.is_file() {
        return Err(format!("不是文件：{}", target.display()));
    }
    let roots = args
        .get("in")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).map(PathBuf::from).collect())
        .unwrap_or_else(default_roots);
    let max_files = args.get("max_files").and_then(|v| v.as_u64()).unwrap_or(200_000) as usize;

    let r = skyarchive_scan::find_copies(&target, &roots, max_files)
        .map_err(|e| format!("扫描失败：{e}"))?;

    let mut s = format!(
        "{}\n    {} · 内容指纹 {}\n\n",
        r.target.display(),
        skyarchive_scan::human_size(r.size),
        &r.hash[..16]
    );
    if r.identical.is_empty() {
        s.push_str("没有找到内容完全相同的副本。\n");
    } else {
        s.push_str(&format!("内容完全相同的有 {} 处：\n", r.identical.len()));
        for p in &r.identical {
            s.push_str(&format!("    {}\n", p.display()));
        }
        s.push_str("\n这些文件目前是一致的——改其中一处，其余几处就会变成旧的。\n");
    }
    if !r.same_name.is_empty() {
        let mut sn = r.same_name.clone();
        sn.sort_by_key(|(_, n)| *n);
        s.push_str(&format!(
            "\n同名但内容不同的还有 {} 个（可能是改过的版本，也可能只是重名，不能证明有亲缘）：\n",
            sn.len()
        ));
        for (p, n) in sn.iter().take(10) {
            s.push_str(&format!("    {}  · {}\n", p.display(), skyarchive_scan::human_size(*n)));
        }
        if sn.len() > 10 {
            s.push_str(&format!("    ……还有 {} 个\n", sn.len() - 10));
        }
    }
    s.push_str(&format!(
        "\n检查了 {} 个文件，搜索范围：{}",
        r.scanned,
        roots.iter().map(|x| x.display().to_string()).collect::<Vec<_>>().join("、")
    ));
    if r.truncated {
        s.push_str("\n（到上限就停了，结果可能不全；调大 max_files 或缩小 in 的范围）");
    }
    Ok(s)
}

fn find_versions(args: &Value) -> Result<String, String> {
    let target = PathBuf::from(str_arg(args, "path")?);
    if !target.is_file() {
        return Err(format!("不是文件：{}", target.display()));
    }
    let fallback = target.parent().unwrap_or(Path::new(".")).to_path_buf();
    let roots = arg_roots(args, &fallback);
    let min_sim = args
        .get("min_similarity")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.5)
        .clamp(0.05, 0.99);
    let max_files = args.get("max_files").and_then(|v| v.as_u64()).unwrap_or(20_000) as usize;

    let r = skyarchive_scan::find_versions(&target, &roots, min_sim, max_files)
        .map_err(|e| format!("{}：{e}", target.display()))?;

    let mut s = format!(
        "{}\n    {} · 取样 {} 个特征\n\n",
        r.target.display(),
        skyarchive_scan::human_size(r.size),
        r.features
    );
    if r.hits.is_empty() {
        s.push_str(&format!("没有找到相似度 ≥ {:.0}% 的文本文件。\n", min_sim * 100.0));
    } else {
        s.push_str(&format!(
            "有 {} 个文件内容相似（≥ {:.0}%）：\n\n",
            r.hits.len(),
            min_sim * 100.0
        ));
        for h in r.hits.iter().take(15) {
            s.push_str(&format!(
                "  {:>5.1}%  {}  · {}\n",
                h.similarity * 100.0,
                h.path.display(),
                skyarchive_scan::human_size(h.size)
            ));
        }
        if r.hits.len() > 15 {
            s.push_str(&format!("  ……还有 {} 个\n", r.hits.len() - 15));
        }
        s.push_str(
            "\n注意：相似度是估计值，不是血缘证明。\n\
             两个不相干的文件也可能用词相近（比如同一个人写的两份周报）。\n\
             百分数很高（> 90%）且大小接近时，才比较可能是同一份文件的版本。\n",
        );
    }
    s.push_str(&format!("\n检查了 {} 个文本文件", r.scanned));
    if r.truncated {
        s.push_str("（到上限就停了，结果可能不全）");
    }
    Ok(s)
}

// ——————————————————————— 垃圾盘点 —————————————————————

/// agent 造过、很久没人碰的东西。
///
/// 只用了两个可观测事实：谁建的、多久没被碰过。
/// 不猜内容、不猜重要性——猜错一次，用户就会永久关掉这个功能。
fn junk_scan(args: &Value) -> Result<String, String> {
    let roots = args
        .get("in")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).map(PathBuf::from).collect())
        .unwrap_or_else(default_roots);
    let min_idle = args.get("min_idle_days").and_then(|v| v.as_u64()).unwrap_or(30);
    let min_bytes = args.get("min_bytes").and_then(|v| v.as_u64()).unwrap_or(1024);
    let max_files = args.get("max_files").and_then(|v| v.as_u64()).unwrap_or(200_000) as usize;

    let (facts, warn) = facts_by_path();
    if facts.is_empty() {
        return Ok("账本里还没有任何记录，无法判断哪些文件是谁建的。\n\
                  这不代表没有垃圾——只代表现在没有依据去判断。"
            .to_string());
    }

    let now = now_unix();
    let r = skyarchive_scan::junk(&roots, &facts, min_idle, min_bytes, max_files, now);

    let mut s = format!(
        "agent 造的、{} 天以上没被碰过的文件：{} 个，共 {}\n\n",
        min_idle,
        r.items.len(),
        skyarchive_scan::human_size(r.total_bytes)
    );
    if r.items.is_empty() {
        s.push_str("没有符合条件的东西。\n");
    }
    for it in r.items.iter().take(25) {
        s.push_str(&format!(
            "{:>9}  {}  · 建于 {} 天前，{} 天没动过\n",
            skyarchive_scan::human_size(it.size),
            it.path.display(),
            it.age_days,
            it.idle_days
        ));
    }
    if r.items.len() > 25 {
        s.push_str(&format!("……还有 {} 个\n", r.items.len() - 25));
    }
    s.push_str(&format!(
        "\n检查了 {} 个文件，其中 {} 个账本里没有记录（不参与判断）。\n",
        r.scanned, r.unrecorded
    ));
    s.push_str(
        "这些是**候选**，不是判决：账本只说明「谁建的、多久没动」，\n\
         不说明「还有没有用」。删之前自己看一眼。\n",
    );
    if r.truncated {
        s.push_str("（到上限就停了，可能还有更多）\n");
    }
    if !warn.is_empty() {
        s.push_str(&format!("（{}）", warn.join("；")));
    }
    Ok(s)
}

/// 从账本聚合出「路径 → (创建者, 最后触及秒, 创建秒)」。
fn facts_by_path() -> (std::collections::HashMap<String, (String, i64, i64)>, Vec<String>) {
    let (evs, warn) = all_events();
    let mut m: std::collections::HashMap<String, (String, i64, i64)> =
        std::collections::HashMap::new();
    for (_, e) in &evs {
        let Some(p) = &e.path else { continue };
        let t = e.at.wall_ns / 1_000_000_000;
        let who = actor_name(e);
        m.entry(p.clone())
            .and_modify(|v| {
                if t > v.1 {
                    v.1 = t;
                }
                if t < v.2 {
                    v.2 = t;
                }
            })
            .or_insert((who, t, t));
    }
    (m, warn)
}

/// 搬家预演。**不改任何东西**，只回答会发生什么。
///
/// 这个工具不需要账本——它只读两个目录。所以它在没跑过采集器的机器上
/// 也能用，是这套 MCP 里最先能兑现价值的一个。
fn preview_move(args: &Value) -> Result<String, String> {
    let dest = str_arg(args, "dest")?;
    let dest = PathBuf::from(dest);
    let sources = args
        .get("sources")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "缺少参数 sources（数组）".to_string())?;

    if !dest.is_dir() {
        return Err(format!("目标不是一个目录：{}", dest.display()));
    }

    let mut lines = Vec::new();
    let mut conflicts = 0;
    let mut skipped = 0;

    for s in sources {
        let Some(sp) = s.as_str() else { continue };
        let src = PathBuf::from(sp);
        let Some(name) = src.file_name() else {
            lines.push(format!("{sp}\n    没有文件名，跳过"));
            skipped += 1;
            continue;
        };

        if !src.exists() {
            lines.push(format!("{sp}\n    源不存在，跳过"));
            skipped += 1;
            continue;
        }
        if src.parent() == Some(dest.as_path()) {
            lines.push(format!("{sp}\n    已经在目标目录里，不会动"));
            skipped += 1;
            continue;
        }

        let target = dest.join(name);
        if target.exists() {
            conflicts += 1;
            let size = std::fs::metadata(&target)
                .map(|m| m.len())
                .unwrap_or(0);
            // 不覆盖是我们的硬规矩：同名一律另起「(副本)」。
            // agent 需要知道这一点，否则它会以为「搬完名字还是原来的」。
            let alt = unique_preview(&target);
            lines.push(format!(
                "{}\n    目标已有同名 {}（{}）\n    不会覆盖，会写成：{}",
                sp,
                name.to_string_lossy(),
                human_size(size),
                alt.file_name().unwrap_or_default().to_string_lossy()
            ));
        } else {
            lines.push(format!(
                "{}\n    直接搬成 {}",
                sp,
                target.display()
            ));
        }
    }

    let mut s = String::new();
    s.push_str(&format!(
        "将要搬 {} 项到 {}\n其中 {} 项有同名冲突（会另起名字，不覆盖），{} 项不动\n\n",
        sources.len(),
        dest.display(),
        conflicts,
        skipped
    ));
    s.push_str(&lines.join("\n\n"));
    Ok(s)
}

/// 猜一下「(副本)」之后会叫什么。只为如实回答，不创建任何东西。
fn unique_preview(p: &Path) -> PathBuf {
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let parent = p.parent().unwrap_or(Path::new("."));
    let mut cand = parent.join(format!("{stem} (副本){ext}"));
    let mut n = 2;
    while cand.exists() {
        cand = parent.join(format!("{stem} (副本 {n}){ext}"));
        n += 1;
    }
    cand
}

// ——————————————————————— 小工具 ———————————————————————

/// 谁干的。认得出 agent 就说名字，认不出就说 exe 的文件名，
/// 实在都没有就说 pid——**不猜**。
fn actor_name(e: &skyarchive::Observed) -> String {
    let a = &e.actor;
    let cg = a.cgroup.as_deref();
    let exe = a.exe.as_deref();

    // 和界面用同一张表，两边的答案必须一致——
    // 否则「界面说是 Hermes，MCP 说是 python3」，用户会以为有一边在撒谎。
    const KNOWN: &[(&str, &[&str])] = &[
        ("Hermes", &["hermes"]),
        ("OpenCode", &["opencode"]),
        ("Claude Code", &["claude"]),
        ("Codex", &["codex"]),
        ("Pi", &["/.pi/", "pi-agent"]),
        ("Cursor", &["cursor-agent", "/cursor/"]),
        ("Aider", &["aider"]),
        ("Gemini CLI", &["gemini-cli", "/gemini"]),
        ("Qwen Code", &["qwen"]),
        ("Copilot", &["copilot"]),
    ];
    for src in [cg, exe].into_iter().flatten() {
        if src.is_empty() {
            continue;
        }
        let s = src.to_ascii_lowercase();
        for (label, hints) in KNOWN {
            if hints.iter().any(|h| s.contains(h)) {
                return (*label).to_string();
            }
        }
    }
    if let Some(x) = exe {
        if let Some(n) = Path::new(x).file_name() {
            return n.to_string_lossy().into_owned();
        }
    }
    format!("pid {}", a.pid)
}

fn action_name(a: Action) -> &'static str {
    match a {
        Action::Create => "创建",
        Action::Write => "写入",
        Action::Read => "读取",
        Action::Open => "打开",
        Action::Unlink => "删除",
        Action::Rename => "改名",
        Action::Truncate => "清空",
        Action::Chmod => "改权限",
        Action::Chown => "改属主",
        Action::Symlink => "建软链",
        Action::Hardlink => "建硬链",
        Action::Mount => "挂载",
        Action::Mmap => "映射",
        Action::Sendfile => "零拷贝发送",
    }
}

fn fmt_time(t: &skyarchive::Timestamp) -> String {
    // 走共享实现。这里以前自己声明了一个带 tm_gmtoff / tm_zone 的 struct tm
    // 去 extern "C" 调 localtime_r —— 那是 glibc 的形状，
    // Windows 的 struct tm 只有 9 个标准字段，且函数叫 localtime_s、
    // 参数顺序反着。本机编译完全正常，交叉编译才炸。
    skyarchive::time::localtime(t.wall_ns / 1_000_000_000).short()
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn human_size(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n} B")
    } else if f < K * K {
        format!("{:.1} KB", f / K)
    } else if f < K * K * K {
        format!("{:.1} MB", f / (K * K))
    } else {
        format!("{:.1} GB", f / (K * K * K))
    }
}


